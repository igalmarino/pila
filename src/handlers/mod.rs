mod compositor;
mod layer_shell;
pub mod protocols;
mod xdg_activation;
mod xdg_shell;

use smithay::{
    input::{
        dnd::{DnDGrab, DndGrabHandler, DndTarget, GrabType, Source},
        keyboard::LedState,
        pointer::{CursorImageStatus, Focus},
        tablet::TabletSeatHandler,
        Seat, SeatHandler, SeatState,
    },
    output::Output,
    reexports::wayland_server::{
        protocol::{wl_data_source::WlDataSource, wl_output::WlOutput, wl_surface::WlSurface},
        Resource,
    },
    utils::{Logical, Point, Serial},
    wayland::{
        output::OutputHandler,
        selection::{
            data_device::{
                set_data_device_focus, DataDeviceHandler, DataDeviceState, WaylandDndGrabHandler,
            },
            primary_selection::{
                set_primary_focus, PrimarySelectionHandler, PrimarySelectionState,
            },
            SelectionHandler, SelectionSource, SelectionTarget,
        },
    },
};

use std::os::fd::OwnedFd;

use tracing::warn;

use crate::{focus::KeyboardFocus, Pila};

// wl_seat

impl SeatHandler for Pila {
    type KeyboardFocus = KeyboardFocus;
    type PointerFocus = crate::focus::PointerFocus;
    type TouchFocus = WlSurface;

    fn seat_state(&mut self) -> &mut SeatState<Pila> {
        &mut self.protocols.seat
    }

    // Stored for the renderer; the backend decides who draws what (nested,
    // the host draws named shapes; see `Backend::cursor_changed`).
    fn cursor_image(&mut self, _seat: &Seat<Self>, image: CursorImageStatus) {
        // Hidden while typing or resting: shown when the pointer moves.
        if self.cursor_hide.keep_while_hidden(&image) {
            return;
        }
        // The same named or hidden cursor again (some clients set it on
        // every motion) changes nothing. A surface may come with a new
        // hotspot, which is in its state, not in `image`.
        let surface = matches!(image, CursorImageStatus::Surface(_));
        if !surface && image == self.cursor_status {
            return;
        }
        if let Some(backend) = &mut self.backend {
            backend.cursor_changed(&image, self.shake_cursor.magnified());
        }
        self.cursor_status = image;
        // Where the pointer is (Pila may draw it there). Smithay calls this
        // with the pointer locked, so its location is asked for after.
        self.loop_handle.insert_idle(|state| {
            let at = state.pointer_location();
            state.queue_redraw_pointer(at, at, crate::redraw::Content::Sure);
        });
        self.wake.ping();
    }

    fn led_state_changed(&mut self, _seat: &Seat<Self>, leds: LedState) {
        if let Some(backend) = &mut self.backend {
            backend.update_leds(leds);
        }
    }

    fn focus_changed(&mut self, seat: &Seat<Self>, focused: Option<&KeyboardFocus>) {
        // Resolve the focused window before dropping `KeyboardFocus` (an X11
        // window may not have its wl_surface associated yet). From `focused`:
        // Smithay calls this with the keyboard locked, so asking it would
        // deadlock.
        let window = focused.and_then(|focus| match focus {
            KeyboardFocus::Surface(surface) => {
                let root = self.popup_root(surface).unwrap_or_else(|| surface.clone());
                self.window_for_surface(&root)
            }
            KeyboardFocus::X11(x11) => self.window_for_x11(x11),
        });
        let on_x11 = matches!(focused, Some(KeyboardFocus::X11(_)));
        let focused = focused.and_then(KeyboardFocus::surface);
        if focused.is_none() {
            self.input.keyboard_client = None;
            self.input.keyboard_moved = None;
        }
        self.stop_client_repeat();
        // A pointer constraint only holds while its window has keyboard focus.
        self.release_constraint_for_focus(focused.as_ref());
        // Clipboard and primary selection offers follow keyboard focus.
        let dh = &self.display_handle;
        let client = focused.as_ref().and_then(|s| dh.get_client(s.id()).ok());
        set_data_device_focus(dh, seat, client.clone());
        set_primary_focus(dh, seat, client);
        if on_x11 {
            self.reoffer_refused_selections();
        }
        // Title bars and shadows show which window has focus: redraw only the
        // window losing focus and the one gaining it (every output while the
        // overview is open, which shows the focus highlight across outputs).
        let previous = std::mem::replace(&mut self.last_focused, window.clone());
        if self.overview_open() {
            self.queue_redraw();
        } else {
            if let Some(prev) = previous.filter(|prev| Some(prev) != window.as_ref()) {
                self.queue_redraw_window(&prev);
            }
            if let Some(window) = &window {
                self.queue_redraw_window(window);
            }
        }
        // The user is looking at it now (`urgency.rs`); a window Mod+Tab only
        // passes over keeps it (`end_switch` clears the pick's).
        if let Some(window) = window.filter(|_| self.windows.switch.is_none()) {
            self.set_urgent(&window, false);
        }
    }
}

impl Pila {
    /// Give the keyboard to `focus`, or to nothing. Smithay calls
    /// `focus_changed` when focus moves to a surface but not when it's
    /// cleared; then this does it, so a pointer constraint is released and
    /// selection offers stop going to the client that had focus.
    pub fn set_keyboard_focus(
        &mut self,
        focus: Option<KeyboardFocus>,
        serial: smithay::utils::Serial,
    ) {
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };
        // While locked, only a lock surface (`focus.rs` refuses the rest
        // again where input reaches clients).
        if let Some(target) = &focus {
            if self.refused_while_locked(target.surface().as_ref(), "keyboard focus") {
                return;
            }
        }
        let cleared = focus.is_none();
        keyboard.set_focus(self, focus, serial);
        if cleared {
            let seat = self.seat.clone();
            self.focus_changed(&seat, None);
        }
    }
}

// wp_cursor_shape_v1 (server-side cursors): shape requests arrive through
// `cursor_image` as `CursorImageStatus::Named`. Smithay requires
// `TabletSeatHandler` for this even without tablet support; the default
// (ignore tablet tool cursors) is fine.

impl TabletSeatHandler for Pila {
    type ToolFocus = WlSurface;
}

// wl_data_device (clipboard, drag and drop)

impl SelectionHandler for Pila {
    type SelectionUserData = ();

    // A Wayland client set (or cleared) a selection: offer it to X11 apps.
    fn new_selection(
        &mut self,
        ty: SelectionTarget,
        source: Option<SelectionSource>,
        _seat: Seat<Self>,
    ) {
        self.wayland_selection_changed(ty, source.map(|s| s.mime_types()));
    }

    // A copy that comes as its app loses the keyboard counts, but for one the
    // lock took it from: the lock screen's is refused to the apps behind it.
    fn allow_selection_after_focus(&mut self, _ty: SelectionTarget, _seat: &Seat<Self>) -> bool {
        !self.is_locked()
    }

    // A Wayland client pastes a selection owned by an X11 app.
    fn send_selection(
        &mut self,
        ty: SelectionTarget,
        mime_type: String,
        fd: OwnedFd,
        _seat: Seat<Self>,
        _user_data: &(),
    ) {
        if let Some(xwm) = self.xwayland.wm.as_mut() {
            if let Err(err) = xwm.send_selection(ty, mime_type, fd) {
                warn!(
                    ?err,
                    ?ty,
                    "failed to send an X11 selection to a Wayland client"
                );
            }
        }
    }
}

impl DataDeviceHandler for Pila {
    fn data_device_state(&mut self) -> &mut DataDeviceState {
        &mut self.protocols.data_device
    }
}

// A client starts a drag (wl_data_device.start_drag) with the button or
// touch point it holds: pila runs Smithay's DnD grab for it and draws its icon
// at the pointer (`Pila::dnd_icon`) until the drop or cancel. Not implementing
// this cancels every drag (Smithay's default).
impl WaylandDndGrabHandler for Pila {
    fn dnd_requested<S: Source>(
        &mut self,
        source: S,
        icon: Option<WlSurface>,
        seat: Seat<Self>,
        serial: Serial,
        type_: GrabType,
    ) {
        // Nothing is dragged behind the lock screen (Smithay's grab check
        // already holds: locking ends the pointer's grab).
        if self.is_locked() {
            return source.cancel();
        }
        let dh = self.display_handle.clone();
        // A drag's source is a `WlDataSource` here, or Xwayland's.
        let wayland_source = (&source as &dyn std::any::Any)
            .downcast_ref::<WlDataSource>()
            .cloned();
        match type_ {
            GrabType::Pointer => {
                let Some(pointer) = seat.get_pointer() else {
                    return source.cancel();
                };
                let Some(start) = pointer.grab_start_data() else {
                    return source.cancel();
                };
                let grab = DnDGrab::new_pointer(&dh, start, source, seat);
                pointer.set_grab(self, grab, serial, Focus::Keep);
                self.dnd_serial = Some(serial);
                self.dnd_source = wayland_source.clone();
            }
            GrabType::Touch => {
                let Some(touch) = seat.get_touch() else {
                    return source.cancel();
                };
                let Some(start) = touch.grab_start_data() else {
                    return source.cancel();
                };
                let grab = DnDGrab::new_touch(&dh, start, source, seat);
                touch.set_grab(self, grab, serial);
            }
        }
        self.dnd_icon = icon.map(|surface| crate::render::DndIcon {
            surface,
            offset: (0, 0).into(),
        });
        self.queue_redraw();
        // An app's window attached to it is carried along (`toplevel_drag.rs`).
        if let Some(source) = wayland_source {
            self.toplevel_drag_started(&source);
        }
        // The drag starts now, not at the pointer's next move: the window it
        // left gets its pointer leave and the surface under it the drag's
        // enter at once. Clients wait for that around a roundtrip, and kitty
        // cancels a drag that sends nothing by then.
        if type_ == GrabType::Pointer {
            self.refresh_pointer_focus();
        }
    }
}

impl DndGrabHandler for Pila {
    fn dropped(
        &mut self,
        _target: Option<DndTarget<'_, Self>>,
        _validated: bool,
        _seat: Seat<Self>,
        _location: Point<f64, Logical>,
    ) {
        self.end_dnd();
    }

    fn cancelled(&mut self, _seat: Seat<Self>, _location: Point<f64, Logical>) {
        self.end_dnd();
    }
}

impl Pila {
    /// A drag ended: its icon goes, and a window it carried stays where it is.
    fn end_dnd(&mut self) {
        self.dnd_source = None;
        self.toplevel_drag_ended();
        if self.dnd_icon.take().is_some() {
            self.queue_redraw();
        }
    }
}

impl Pila {
    /// A pointer drag whose source is gone (destroyed, or its app died)
    /// ends, cancelled: Smithay's grab would go on until the release, the
    /// target offered data nobody can send. The target hears it leave.
    pub fn cancel_orphaned_drag(&mut self) {
        if self
            .dnd_source
            .as_ref()
            .is_none_or(|source| source.is_alive())
        {
            return;
        }
        tracing::debug!("the drag's source is gone: cancelled");
        self.dnd_source = None;
        if let Some(pointer) = self.seat.get_pointer() {
            let time = smithay::backend::input::InputTime::now();
            pointer.unset_grab(self, smithay::utils::SERIAL_COUNTER.next_serial(), time);
        }
    }
}

// zwp_primary_selection (middle-click paste)

impl PrimarySelectionHandler for Pila {
    fn primary_selection_state(&mut self) -> &mut PrimarySelectionState {
        &mut self.protocols.primary_selection
    }
}

// wl_output, xdg_output

impl OutputHandler for Pila {
    // ext-workspace groups list the client's wl_outputs (ext_workspace.rs).
    fn output_bound(&mut self, _output: Output, _wl_output: WlOutput) {
        self.refresh_workspaces();
    }
}
