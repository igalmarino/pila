//! wlr-output-power-management: lets a client (wlopm, a shell's idle
//! handling) turn an output's display off and back on. Bare metal only
//! (`Backend::set_output_power`: the CRTC is cleared and set up again);
//! nested, every request fails, as the host owns the display.
//!
//! An output that's off keeps its place: windows stay, the pointer can move
//! over it, and the lock screen, if any, counts as shown there. Every object
//! of an output is told its new mode; a removed output fails them.

use smithay::{
    output::Output,
    reexports::{
        wayland_protocols_wlr::output_power_management::v1::server::{
            zwlr_output_power_manager_v1::{self as manager, ZwlrOutputPowerManagerV1},
            zwlr_output_power_v1::{self as power, Mode, ZwlrOutputPowerV1},
        },
        wayland_server::{
            backend::ClientId, Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New,
            Resource, WEnum,
        },
    },
};
use std::sync::atomic::{AtomicBool, Ordering};
use tracing::{debug, warn};

use crate::Pila;

const VERSION: u32 = 1;

/// In an output's user data: its display is off, as its backend reports it
/// (`Pila::output_off`), written by the backend wherever that changes
/// (`set_off`: powered off or on, a CRTC cleared or set up as an output is
/// disabled or enabled, a power-on that waited for the session failing).
/// Read where the output isn't at hand, as frame pacing (`frame.rs`): a
/// surface whose primary output is off is shown nowhere.
#[derive(Default)]
struct Off(AtomicBool);

/// Whether `output`'s display is off; the same as `Pila::output_off`, for
/// where no `Pila` is at hand.
pub fn is_off(output: &Output) -> bool {
    output
        .user_data()
        .get::<Off>()
        .is_some_and(|off| off.0.load(Ordering::Relaxed))
}

/// For the backends: `output`'s display is now off, or on (what their
/// `output_power` reports from then on).
pub fn set_off(output: &Output, off: bool) {
    output
        .user_data()
        .insert_if_missing_threadsafe(Off::default);
    if let Some(flag) = output.user_data().get::<Off>() {
        flag.0.store(off, Ordering::Relaxed);
    }
}

/// The live objects and their outputs (`Pila::outputs.power`).
pub type OutputPowers = Vec<(ZwlrOutputPowerV1, Output)>;

/// Create the global. Called once from `Pila::new`.
pub fn init_global(dh: &DisplayHandle) {
    dh.create_global::<Pila, ZwlrOutputPowerManagerV1, ()>(VERSION, ());
}

fn mode(on: bool) -> Mode {
    if on {
        Mode::On
    } else {
        Mode::Off
    }
}

impl Pila {
    /// Turn an output's display off or back on, as a client asked or an
    /// action (`power-off-monitors`); the power objects of that output hear
    /// its new mode. `false` if the backend couldn't.
    pub fn set_output_power(&mut self, output: &Output, on: bool) -> bool {
        let mode_before = output.current_mode();
        let done = self
            .backend
            .as_mut()
            .is_some_and(|b| b.set_output_power(output, on));
        if !done {
            warn!(
                output = output.name(),
                on, "couldn't set the output's power"
            );
            return false;
        }
        if output.current_mode() != mode_before {
            // Back on with a lighter mode: the one it had didn't fit.
            self.fit_to_outputs();
        }
        if on {
            self.queue_redraw_output(output);
        } else {
            // Nothing draws there until it's back; what's kept for it is big.
            self.blur.forget_output(&output.name());
            self.confirm_lock_if_nothing_shown();
            // A screencopy waiting for its next frame gets none now: copied
            // as one of an output that's off (`process_screencopy`).
            self.capture_due = true;
        }
        for (r, o) in &self.outputs.power {
            if o == output {
                r.mode(mode(on));
            }
        }
        // With every monitor off nothing is drawn, and IPC events wait for
        // frames: subscribers hear of it anyway.
        self.ipc_events_due();
        true
    }

    /// `outputs`, told they came on, didn't after all (the backend's power-on
    /// when the session came back failed): their power objects hear off, and
    /// so do IPC subscribers.
    pub fn output_power_failed(&mut self, outputs: &[Output]) {
        for (r, o) in &self.outputs.power {
            if outputs.contains(o) {
                r.mode(Mode::Off);
            }
        }
        self.ipc_events_due();
    }

    /// Whether `output`'s display is off (it draws no frames until it's on).
    pub fn output_off(&self, output: &Output) -> bool {
        self.backend.as_ref().and_then(|b| b.output_power(output)) == Some(false)
    }

    /// `power-off-monitors`: every display that's on goes off, until any
    /// input (`wake_monitors`) or `power-on-monitors`.
    pub fn power_off_monitors(&mut self) {
        self.outputs.wake_failed = false;
        let outputs: Vec<Output> = self.space.outputs().cloned().collect();
        for output in outputs {
            let on = self.backend.as_ref().and_then(|b| b.output_power(&output));
            if on == Some(true) && self.set_output_power(&output, false) {
                self.outputs.off_until_input.push(output.name());
            }
        }
    }

    /// `power-on-monitors`: every display that's off comes back.
    pub fn power_on_monitors(&mut self) {
        self.outputs.off_until_input.clear();
        self.outputs.wake_failed = false;
        let outputs: Vec<Output> = self.space.outputs().cloned().collect();
        self.power_on(outputs);
    }

    /// Those of `outputs` that are off come back on.
    fn power_on(&mut self, outputs: Vec<Output>) {
        for output in outputs {
            if self.output_off(&output) {
                self.set_output_power(&output, true);
            }
        }
    }

    /// Input after `power-off-monitors`: the displays it turned off come
    /// back (not those a client turned off: that client says when). `true`
    /// if this input did it, so a key or click can be kept from apps (not if
    /// they're all gone, unplugged meanwhile). With none on after that (the
    /// backend couldn't), they wait for the next press.
    pub fn wake_monitors(&mut self) -> bool {
        let names = std::mem::take(&mut self.outputs.off_until_input);
        if names.is_empty() {
            return false;
        }
        let outputs: Vec<Output> = self
            .space
            .outputs()
            .filter(|o| names.contains(&o.name()))
            .cloned()
            .collect();
        let woken = outputs.iter().any(|output| self.output_off(output));
        self.power_on(outputs);
        self.outputs.wake_failed = woken && self.space.outputs().all(|o| self.output_off(o));
        if self.outputs.wake_failed {
            warn!("no monitor came on; trying again at the next press");
            self.outputs.off_until_input = names;
        }
        self.queue_redraw();
        woken
    }

    /// An output went away: its power objects are over. Off until input,
    /// it stays so by name (`keep_off_until_input`).
    pub fn output_power_removed(&mut self, output: &Output) {
        self.outputs.power.retain(|(resource, o)| {
            if o == output {
                resource.failed();
            }
            o != output
        });
    }

    /// An output just connected: if `power-off-monitors` had turned it off
    /// and no input came since, it goes off again (it was unplugged while
    /// off, or dropped off the bus as monitors do once off).
    pub fn keep_off_until_input(&mut self, output: &Output) {
        if !self.outputs.off_until_input.contains(&output.name()) {
            return;
        }
        let on = self.backend.as_ref().and_then(|b| b.output_power(output));
        if on == Some(true) {
            debug!(output = output.name(), "back while off until input: off");
            self.set_output_power(output, false);
        }
    }
}

impl GlobalDispatch<ZwlrOutputPowerManagerV1, ()> for Pila {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<ZwlrOutputPowerManagerV1>,
        _: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }

    crate::clients::privileged_global!();
}

impl Dispatch<ZwlrOutputPowerManagerV1, ()> for Pila {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &ZwlrOutputPowerManagerV1,
        request: manager::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        let manager::Request::GetOutputPower { id, output } = request else {
            return;
        };
        let output = state.live_output(&output);
        let on = output
            .as_ref()
            .and_then(|o| state.backend.as_ref().and_then(|b| b.output_power(o)));
        match (output, on) {
            (Some(output), Some(on)) => {
                let resource = data_init.init(id, Some(output.clone()));
                resource.mode(mode(on));
                state.outputs.power.push((resource, output));
            }
            _ => data_init.init(id, None).failed(),
        }
    }
}

impl Dispatch<ZwlrOutputPowerV1, Option<Output>> for Pila {
    fn request(
        state: &mut Self,
        _: &Client,
        resource: &ZwlrOutputPowerV1,
        request: power::Request,
        output: &Option<Output>,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        let power::Request::SetMode { mode: wanted } = request else {
            return;
        };
        let on = match wanted {
            WEnum::Value(Mode::On) => true,
            WEnum::Value(Mode::Off) => false,
            _ => {
                resource.post_error(power::Error::InvalidMode, "invalid power mode");
                return;
            }
        };
        let Some(output) = output else {
            // Failed at creation.
            return;
        };
        if !state.outputs.power.iter().any(|(r, _)| r == resource) {
            return;
        }
        debug!(output = output.name(), on, "output power request");
        // A client's choice now: input doesn't turn it back on.
        state
            .outputs
            .off_until_input
            .retain(|name| *name != output.name());
        if !state.set_output_power(output, on) {
            resource.failed();
            state.outputs.power.retain(|(r, _)| r != resource);
        }
    }

    fn destroyed(state: &mut Self, _: ClientId, resource: &ZwlrOutputPowerV1, _: &Option<Output>) {
        state.outputs.power.retain(|(r, _)| r != resource);
    }
}
