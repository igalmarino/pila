//! zwp_virtual_keyboard_v1: tools like wtype, on-screen keyboards, and shells
//! pasting from a clipboard history type through it.
//!
//! Smithay hands its events in like a device's (`InputEvent<VirtualKeyboardBackend>`),
//! and pila treats it as a keyboard: its keys go through `process_input_event`
//! (bindings, `suppressed_keys`, idle activity), with a key source of their own
//! (`on_keyboard`), so a key the user holds isn't released by a virtual
//! keyboard releasing the same key. As in niri, which this follows:
//!
//! - A device's keycodes are read with its own keymap, which replaces the
//!   seat's (and so every client's) while it types; the next physical key, or
//!   the device going away, brings the configured one back. Swapping resets
//!   xkb's state, so the layout and Caps/Num Lock from before are restored.
//! - The configured keymap is kept as text (`InputState::configured_keymap`):
//!   restoring it doesn't compile the xkb config again on the event loop.
//! - A device with no keymap, or the configured one, types on the seat's state.
//! - Modifiers set with `modifiers` apply to the shared state. The masks are
//!   absolute, so a device going away lets go only of the held and latched
//!   ones it turned on itself, on the seat's keymap (`SetModifiers`): those
//!   another keyboard held before stay; a device's own keymap going resets
//!   xkb's state anyway. Its locks (Caps Lock) stay, as a key's would.
//!   The held ones from the input method's keyboard are different: it echoes those of
//!   the physical keys it got, maybe after their release, and they go with
//!   the keys it hands back then (a quick Ctrl+a is still Ctrl+a). Those no
//!   physical key holds last until the next physical key or button press, or
//!   until its keyboard goes away, which let them go
//!   (an echo late would otherwise hold down a modifier let go: Mod+Tab not
//!   ending, a stuck Ctrl); a key the input method hands back after that
//!   brings them back (`EchoedModifiers`), as if each keyboard had its own.

use crate::sync::Locked;
use std::any::Any;

use smithay::{
    backend::input::{Event, InputEvent, KeyState, KeyboardKeyEvent},
    input::keyboard::{KeymapFile, Layout},
    utils::SERIAL_COUNTER,
    wayland::{
        input_method::InputMethodSeat,
        virtual_keyboard::{
            VirtualKeyboardBackend, VirtualKeyboardDevice, VirtualKeyboardHandler,
            VirtualKeyboardKeyEvent, VirtualKeyboardSpecialEvent,
        },
    },
};
use tracing::{debug, warn};

use crate::Pila;

/// A virtual keyboard's keymap in place of the configured one.
pub struct ActiveKeymap {
    pub device: VirtualKeyboardDevice,
    keymap: KeymapFile,
    saved: SavedKeyboardState,
}

/// What a keymap swap resets, from before the first virtual keymap; and
/// the physical keyboard's layout names then, told while the virtual keymap
/// is in place (`keyboard_layout.rs`).
#[derive(Clone)]
struct SavedKeyboardState {
    layout: Layout,
    layout_names: Vec<String>,
    caps_lock: bool,
    num_lock: bool,
}

/// The held modifiers the input method's keyboard set last
/// (`InputState::echoed_modifiers`).
#[derive(Default)]
pub struct EchoedModifiers {
    /// The keyboard that sent them: they go with it.
    device: Option<VirtualKeyboardDevice>,
    /// As it sent them.
    depressed: u32,
    /// Those of them no physical key held then: what the next physical key
    /// or button press lets go.
    beyond_held: u32,
}

/// The held and latched modifiers a virtual keyboard on the seat's keymap
/// set with `modifiers` that weren't already (`InputState::virtual_modifiers`):
/// what it going away lets go of.
pub struct SetModifiers {
    device: VirtualKeyboardDevice,
    depressed: u32,
    latched: u32,
}

/// The virtual keyboard a key event came from, if it did.
pub fn virtual_device<D: Any>(device: &D) -> Option<&VirtualKeyboardDevice> {
    (device as &dyn Any).downcast_ref::<VirtualKeyboardDevice>()
}

impl VirtualKeyboardHandler for Pila {
    fn process_virtual_keyboard_event(&mut self, event: InputEvent<VirtualKeyboardBackend>) {
        match event {
            InputEvent::Keyboard { event } => {
                let device = event.device();
                let key = (device.clone(), event.key_code());
                let handed_back = self.input.handed_back_keys.iter().position(|k| *k == key);
                let input_method = self.is_input_method_keyboard(&device);
                // While locked, a program types nothing (the password field,
                // a binding allowed there, waking the monitors, a VT
                // switch): only the user's own keyboard does. The release of
                // a key it pressed before still goes, or it would be held.
                if self.is_locked() && event.state() == KeyState::Pressed {
                    return;
                }
                // While a modal panel, the window menu or the overview takes
                // the keys, an input method hands back no new press: it
                // would go past them to the window behind (its release still
                // goes, for a key already handed back).
                if input_method && event.state() == KeyState::Pressed && self.keys_taken_by_pila() {
                    return;
                }
                // And a release goes only for a press that went.
                if input_method && event.state() == KeyState::Released && handed_back.is_none() {
                    return;
                }
                self.activate_virtual_keymap(&device);
                if input_method {
                    // Its held modifiers go with its keys.
                    let depressed = self.input.echoed_modifiers.depressed;
                    self.hold_echoed_modifiers(depressed, None);
                    self.forward_input_method_key(&event);
                    match (event.state(), handed_back) {
                        (KeyState::Pressed, None) => self.input.handed_back_keys.push(key),
                        (KeyState::Released, Some(index)) => {
                            self.input.handed_back_keys.swap_remove(index);
                        }
                        _ => {}
                    }
                } else if let (KeyState::Released, Some(index)) = (event.state(), handed_back) {
                    // A key it handed back while it held the keyboard, released
                    // after it let go of it, or by Smithay as the device goes
                    // (the input method died): to the focus as its press went,
                    // else the app would hold it, repeating, forever. Unless a
                    // keyboard still holds it: its release will reach the focus.
                    self.input.handed_back_keys.swap_remove(index);
                    let held = self
                        .seat
                        .get_keyboard()
                        .is_some_and(|k| k.pressed_keys().contains(&event.key_code()));
                    if !held {
                        self.forward_input_method_key(&event);
                    }
                } else {
                    self.process_input_event(InputEvent::<VirtualKeyboardBackend>::Keyboard {
                        event,
                    });
                }
            }
            InputEvent::Special(VirtualKeyboardSpecialEvent::Modifiers {
                device,
                mods_depressed,
                mods_latched,
                mods_locked,
                group,
            }) => {
                // A modal panel reads the user's own modifiers (a held Ctrl
                // would make its Escape not plain, or go into a shortcut
                // being recorded): no program sets them meanwhile. Nor on
                // the lock screen, but to let go of those it held before.
                if self.modal_panel_open() {
                    return;
                }
                if self.is_locked()
                    && !self.only_lets_go(mods_depressed, mods_latched, mods_locked, group)
                {
                    return;
                }
                // The masks are relative to the device's keymap.
                self.activate_virtual_keymap(&device);
                if self.is_input_method_keyboard(&device) {
                    self.input.echoed_modifiers.depressed = mods_depressed;
                    self.input.echoed_modifiers.device = Some(device.clone());
                    let others = (mods_latched, mods_locked, group);
                    self.hold_echoed_modifiers(mods_depressed, Some(others));
                } else if let Some(keyboard) = self.seat.get_keyboard() {
                    let before = keyboard.modifier_state().serialized;
                    keyboard.with_xkb_state(self, |mut context| {
                        context.set_modifier_mask(mods_depressed, mods_latched, mods_locked, group)
                    });
                    if self.input.virtual_keymap.is_none() {
                        // On the seat's keymap: what it holds is let go when
                        // it goes.
                        let old = self.take_virtual_modifiers(&device);
                        let (depressed, latched) = old.map_or((0, 0), |s| (s.depressed, s.latched));
                        self.input.virtual_modifiers.push(SetModifiers {
                            device,
                            depressed: (depressed | (mods_depressed & !before.depressed))
                                & mods_depressed,
                            latched: (latched | (mods_latched & !before.latched)) & mods_latched,
                        });
                    }
                }
            }
            // A new keymap is activated by the device's next key or modifiers.
            InputEvent::Special(VirtualKeyboardSpecialEvent::KeymapChanged { .. }) => {}
            // Smithay has released its keys already. Not activity, so not
            // through `process_input_event`.
            InputEvent::DeviceRemoved { device } => {
                // Its keys are released (above): none left to track.
                self.input.handed_back_keys.retain(|(d, _)| *d != device);
                let active = self
                    .input
                    .virtual_keymap
                    .as_ref()
                    .is_some_and(|active| active.device == device);
                if active {
                    self.restore_configured_keymap();
                }
                self.release_virtual_modifiers(&device);
                if self.input.echoed_modifiers.device.as_ref() == Some(&device) {
                    self.release_echoed_modifiers();
                    self.input.echoed_modifiers = EchoedModifiers::default();
                }
            }
            _ => {}
        }
    }
}

impl Pila {
    /// Pila's own panels take the keys typed: a modal one, the window menu
    /// or the overview.
    fn keys_taken_by_pila(&self) -> bool {
        self.is_locked()
            || self.modal_panel_open()
            || self.window_menu.is_some()
            || self.overview_open()
    }

    /// Whether a program's modifiers only let go of some the keyboard holds
    /// now: none pressed or latched that isn't, the same locked ones and
    /// layout (on the lock screen, `process_virtual_keyboard_event`).
    fn only_lets_go(&self, depressed: u32, latched: u32, locked: u32, group: u32) -> bool {
        let Some(keyboard) = self.seat.get_keyboard() else {
            return false;
        };
        let now = keyboard.modifier_state().serialized;
        depressed & !now.depressed == 0
            && latched & !now.latched == 0
            && locked == now.locked
            && group == now.layout_effective
    }

    /// Whether `device` is the input method's that holds the keyboard: the
    /// keys it hands back, those it didn't use (`input_method.rs`).
    fn is_input_method_keyboard(&self, device: &VirtualKeyboardDevice) -> bool {
        let grab_client = self.seat.input_method().keyboard_grab_client();
        grab_client.is_some() && grab_client == device.client()
    }

    /// A key the input method hands back goes to the focus as it is: through
    /// the grab it would go back to the input method, forever; the bindings
    /// and the activity were the physical key's, and Smithay's tracking of
    /// held keys would drop it while that key is still down. Its modifiers
    /// went to the input method, so the current ones go with it.
    fn forward_input_method_key(&mut self, event: &VirtualKeyboardKeyEvent) {
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };
        keyboard.input_forward_bypassing_grab(
            self,
            event.key_code(),
            event.state(),
            SERIAL_COUNTER.next_serial(),
            event.time(),
            true,
        );
    }

    /// Hold down the modifiers the input method's keyboard says are, along
    /// with the physical keyboard's, with its latched and locked ones and
    /// layout if it sent them (`others`), and keep which of them no physical
    /// key holds. Nothing to tell clients when nothing changes.
    fn hold_echoed_modifiers(&mut self, depressed: u32, others: Option<(u32, u32, u32)>) {
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };
        let now = keyboard.modifier_state().serialized;
        let held = now.depressed & !self.input.echoed_modifiers.beyond_held;
        self.input.echoed_modifiers.beyond_held = depressed & !held;
        let (latched, locked, group) =
            others.unwrap_or((now.latched, now.locked, now.layout_effective));
        if others.is_none() && held | depressed == now.depressed {
            return;
        }
        keyboard.with_xkb_state(self, |mut context| {
            context.set_modifier_mask(held | depressed, latched, locked, group)
        });
    }

    /// Before a physical key: let go the held modifiers only the input
    /// method's keyboard set, maybe echoed after their key was released
    /// (`EchoedModifiers`).
    pub fn release_echoed_modifiers(&mut self) {
        let beyond_held = std::mem::take(&mut self.input.echoed_modifiers.beyond_held);
        if beyond_held == 0 {
            return;
        }
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };
        let now = keyboard.modifier_state().serialized;
        keyboard.with_xkb_state(self, |mut context| {
            context.set_modifier_mask(
                now.depressed & !beyond_held,
                now.latched,
                now.locked,
                now.layout_effective,
            )
        });
    }

    /// `device` gone: let go of the held and latched modifiers it set on the
    /// seat's keymap that are still set (`SetModifiers`). The masks are
    /// absolute, so only the bits it turned on itself: those another keyboard
    /// held before stay.
    fn release_virtual_modifiers(&mut self, device: &VirtualKeyboardDevice) {
        let Some(set) = self.take_virtual_modifiers(device) else {
            return;
        };
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };
        let now = keyboard.modifier_state().serialized;
        let (depressed, latched) = (now.depressed & !set.depressed, now.latched & !set.latched);
        if (depressed, latched) == (now.depressed, now.latched) {
            return;
        }
        debug!("a virtual keyboard's modifiers let go as it goes");
        keyboard.with_xkb_state(self, |mut context| {
            context.set_modifier_mask(depressed, latched, now.locked, now.layout_effective)
        });
    }

    fn take_virtual_modifiers(&mut self, device: &VirtualKeyboardDevice) -> Option<SetModifiers> {
        let modifiers = &mut self.input.virtual_modifiers;
        let index = modifiers.iter().position(|set| set.device == *device)?;
        Some(modifiers.swap_remove(index))
    }

    /// Give the seat `device`'s keymap, unless it has it already.
    fn activate_virtual_keymap(&mut self, device: &VirtualKeyboardDevice) {
        let Some(keymap) = device.keymap() else {
            // Its keycodes are the configured keymap's.
            return self.restore_configured_keymap();
        };
        if let Some(active) = &mut self.input.virtual_keymap {
            if active.keymap.id() == keymap.id() {
                // Another device's identical keymap: take it over, so that
                // device going away doesn't take it from under this one.
                active.device = device.clone();
                return;
            }
        }
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };
        // An input method passing keys through sends the keymap it got:
        // nothing to swap.
        let configured = self
            .input
            .configured_keymap
            .get_or_insert_with(|| keyboard.keymap_file())
            .clone();
        if configured.id() == keymap.id() {
            return self.restore_configured_keymap();
        }
        let saved = match &self.input.virtual_keymap {
            Some(active) => active.saved.clone(),
            None => self.keyboard_state(),
        };
        if let Err(err) = keyboard.set_keymap_from_keymap_file(self, keymap.clone()) {
            warn!(?err, "failed to apply a virtual keyboard's keymap");
            return;
        }
        debug!("keymap: a virtual keyboard's");
        self.input.virtual_keymap = Some(ActiveKeymap {
            device: device.clone(),
            keymap,
            saved,
        });
    }

    /// Back to the configured keymap and the state from before, if a virtual
    /// keyboard's is in place.
    pub fn restore_configured_keymap(&mut self) {
        let Some(active) = self.input.virtual_keymap.take() else {
            return;
        };
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };
        debug!("keymap: the configured one again");
        let restored = self.input.configured_keymap.clone().is_some_and(|keymap| {
            keyboard
                .set_keymap_from_keymap_file(self, keymap)
                .inspect_err(|err| warn!(?err, "failed to restore the configured keymap"))
                .is_ok()
        });
        if !restored {
            // Compile it from the config instead.
            self.apply_keyboard_config();
        }
        self.restore_keyboard_state(active.saved);
    }

    fn keyboard_state(&mut self) -> SavedKeyboardState {
        // `Pila::new` gives the seat its keyboard, and it's never removed.
        #[expect(
            clippy::expect_used,
            reason = "the seat gets its keyboard at startup and keeps it"
        )]
        let keyboard = self.seat.get_keyboard().expect("a keyboard");
        let mods = keyboard.modifier_state();
        let (layout, names) = keyboard.with_xkb_state(self, |context| {
            let xkb = context.xkb().locked();
            let names: Vec<String> = xkb
                .layouts()
                .map(|layout| xkb.layout_name(layout).to_string())
                .collect();
            (xkb.active_layout(), names)
        });
        SavedKeyboardState {
            layout,
            layout_names: names,
            caps_lock: mods.caps_lock,
            num_lock: mods.num_lock,
        }
    }

    fn restore_keyboard_state(&mut self, saved: SavedKeyboardState) {
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };
        let mut mods = keyboard.modifier_state();
        if (mods.caps_lock, mods.num_lock) != (saved.caps_lock, saved.num_lock) {
            mods.caps_lock = saved.caps_lock;
            mods.num_lock = saved.num_lock;
            keyboard.set_modifier_state(mods);
            // `set_modifier_state` tells neither the client nor the LEDs.
            keyboard.advertise_modifier_state(self);
            if let Some(backend) = &mut self.backend {
                backend.update_leds(keyboard.led_state());
            }
        }
        // `set_modifier_state` can reset the layout: after it.
        keyboard.with_xkb_state(self, |mut context| {
            let (exists, current) = {
                let xkb = context.xkb().locked();
                (
                    xkb.layouts().any(|l| l == saved.layout),
                    xkb.active_layout(),
                )
            };
            if exists && current != saved.layout {
                context.set_layout(saved.layout);
            }
        });
    }
}

impl Pila {
    /// The physical keyboard's layout while a virtual keyboard's keymap is in
    /// place, the one it comes back to, and its layouts' names.
    pub fn saved_layout(&self) -> Option<(Layout, &[String])> {
        let saved = &self.input.virtual_keymap.as_ref()?.saved;
        Some((saved.layout, &saved.layout_names))
    }

    /// Change the layout the physical keyboard comes back to; `false` when no
    /// virtual keymap is in place (the seat's layout is the physical one).
    pub fn set_saved_layout(&mut self, layout: Layout) -> bool {
        match &mut self.input.virtual_keymap {
            Some(active) => {
                active.saved.layout = layout;
                true
            }
            None => false,
        }
    }
}
