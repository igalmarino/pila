use std::time::Duration;

use smithay::{
    backend::input::{
        AbsolutePositionEvent, Axis, AxisSource, ButtonState, Event, InputBackend, InputEvent,
        InputTime, KeyState, KeyboardKeyEvent, PointerAxisEvent, PointerButtonEvent,
        PointerMotionEvent, Switch, SwitchState, SwitchToggleEvent,
    },
    desktop::Window,
    input::{
        keyboard::{FilterResult, Keycode, Keysym},
        pointer::{
            AxisFrame, ButtonEvent, CursorIcon, CursorImageStatus,
            GrabStartData as PointerGrabStartData, MotionEvent, RelativeMotionEvent,
        },
    },
    reexports::calloop::timer::{TimeoutAction, Timer},
    utils::{Logical, Point, Serial, SERIAL_COUNTER},
    wayland::{
        keyboard_shortcuts_inhibit::KeyboardShortcutsInhibitorSeat, shell::wlr_layer::Layer,
    },
};

use crate::{
    config::{Action, Binding, WheelDirection},
    decoration::{Decoration, TitleBarPart},
    fill::fill_state,
    grabs::{move_grab::MoveStart, resize_grab::ResizeEdge},
    pointer_constraints::Constraint,
    scene::{Hit, Under},
    state::{ModTap, Pila, RepeatFiring},
};

// Linux input event codes (linux/input-event-codes.h).
pub(crate) const BTN_LEFT: u32 = 0x110;
pub(crate) const BTN_RIGHT: u32 = 0x111;
const BTN_MIDDLE: u32 = 0x112;
/// The most wheel steps a binding runs for one event: a fast flick of a
/// free-spinning wheel reports a few notches at once, never dozens.
const WHEEL_STEPS_PER_EVENT: f64 = 8.0;

/// A key pressed while a modal panel is shown (`Pila::modal_panel_key`):
/// the keysym it types, the keymap's latin one, and the modifiers.
#[derive(Clone)]
pub(crate) struct ModalKey {
    pub modified: Keysym,
    pub raw: Option<Keysym>,
    pub mods: smithay::input::keyboard::ModifiersState,
}

/// What a held key does again (`Pila::start_repeat`).
enum Repeated {
    /// A key the client got: its repeat (`KeyboardHandle::input_repeat`),
    /// which clients binding wl_seat 10 leave to Pila.
    Key,
    /// A binding with `repeat = true`.
    Binding { action: Action, when_locked: bool },
    /// A key the overview took (`Pila::overview_key`), and what it types.
    OverviewKey(Keysym, Option<char>),
    /// An arrow moving the color picker's pointer or the region selected
    /// (`Pila::panel_arrows_move`).
    PanelArrow(ModalKey),
}

/// What the keyboard filter took a key for (`Pila::on_keyboard`), done once
/// the key was handled.
enum Taken {
    /// Nothing more: it woke the monitors, a program typed it into a modal
    /// panel, an app's shortcut got it, or it's a press's release.
    Nothing,
    /// A key that only hides the shortcuts cheatsheet (`shortcuts_view.rs`).
    HideShortcuts,
    /// A press for the modal panel shown.
    Modal(ModalKey),
    /// A press for the window menu.
    Menu(Keysym),
    /// Escape or an arrow during Mod+Tab (`switcher.rs`).
    Switch(Keysym),
    /// Escape during a move or resize (`Pila::cancel_drag`).
    CancelDrag,
    /// A key for the overview, and what it types for its filter.
    Overview(Keysym, Option<char>),
    /// A binding to run (`Pila::run_binding`), first hiding the cheatsheet if
    /// it's shown and the binding isn't `show-shortcuts`; with `repeat`, run
    /// again while held.
    Binding {
        action: Action,
        when_locked: bool,
        repeat: bool,
        hide_shortcuts: bool,
    },
}

/// A left press on a title bar's drag area (`InputState::title_bar_press`).
pub struct TitleBarPress {
    window: Window,
    time: InputTime,
    location: Point<f64, Logical>,
}

impl TitleBarPress {
    /// The longest a double click takes from one press to the next, and how
    /// far apart they may be, in logical pixels: GTK's defaults.
    const DOUBLE_CLICK_TIME: Duration = Duration::from_millis(400);
    const DOUBLE_CLICK_DISTANCE: f64 = 5.0;

    /// This press, after `previous`, makes a double click: on the same
    /// window's title bar, soon enough and close enough.
    fn doubles(&self, previous: &TitleBarPress) -> bool {
        // Input times may go back a little (libinput doesn't promise them
        // monotonic): that's no time at all.
        let elapsed = self.time.micros().saturating_sub(previous.time.micros());
        let distance = self.location - previous.location;
        self.window == previous.window
            && Duration::from_micros(elapsed) <= Self::DOUBLE_CLICK_TIME
            && distance.x.hypot(distance.y) <= Self::DOUBLE_CLICK_DISTANCE
    }
}

/// See `Pila::motion_watch`.
#[derive(PartialEq)]
struct MotionWatch {
    keyboard_focus: Option<smithay::reexports::wayland_server::protocol::wl_surface::WlSurface>,
    output: Option<smithay::output::Output>,
}

impl Pila {
    pub fn process_input_event<I: InputBackend>(&mut self, event: InputEvent<I>)
    where
        I::Device: 'static,
    {
        // Activity for the idle notifier, told after the events
        // (`after_frames`).
        self.input_activity = true;
        // Whatever the input changed beyond the screen is `after_frames`'.
        // The pointer moving changes little of it, and comes up to a thousand
        // times a second: only if it changes what that looks at
        // (`MotionWatch`). Moving a window draws a frame, which does it.
        let motion = matches!(
            event,
            InputEvent::PointerMotion { .. } | InputEvent::PointerMotionAbsolute { .. }
        );
        let watched = motion.then(|| self.motion_watch());
        if !motion {
            self.housekeeping = true;
        }
        let pointer_from = self.pointer_location();
        // After `power-off-monitors` any input brings them back; a key or a
        // click that does is kept from apps (`on_keyboard`, `pointer_button`).
        let wakes = matches!(
            event,
            InputEvent::PointerMotion { .. }
                | InputEvent::PointerMotionAbsolute { .. }
                | InputEvent::PointerAxis { .. }
                | InputEvent::GestureSwipeBegin { .. }
                | InputEvent::GesturePinchBegin { .. }
                | InputEvent::GestureHoldBegin { .. }
        );
        if wakes && !self.outputs.wake_failed {
            self.wake_monitors();
        }
        // A tap of Mod is Mod alone: a click (Mod+drag), a scroll or a
        // gesture while it's held means it wasn't one. Moving doesn't count.
        if matches!(
            event,
            InputEvent::PointerButton { .. }
                | InputEvent::PointerAxis { .. }
                | InputEvent::GestureSwipeBegin { .. }
                | InputEvent::GesturePinchBegin { .. }
                | InputEvent::GestureHoldBegin { .. }
                | InputEvent::TouchDown { .. }
        ) {
            self.input.mod_tap = None;
        }
        // A gesture's begin and end; its updates come at the touchpad's rate.
        let gesture = matches!(
            event,
            InputEvent::GestureSwipeBegin { .. }
                | InputEvent::GestureSwipeEnd { .. }
                | InputEvent::GesturePinchBegin { .. }
                | InputEvent::GesturePinchEnd { .. }
                | InputEvent::GestureHoldBegin { .. }
                | InputEvent::GestureHoldEnd { .. }
        );
        // Using the pointer shows a cursor hidden while typing or resting
        // (`cursor_hide.rs`), before what it does looks at the cursor.
        if matches!(
            event,
            InputEvent::PointerMotion { .. }
                | InputEvent::PointerMotionAbsolute { .. }
                | InputEvent::PointerButton { .. }
                | InputEvent::PointerAxis { .. }
                | InputEvent::GestureSwipeBegin { .. }
                | InputEvent::GesturePinchBegin { .. }
                | InputEvent::GestureHoldBegin { .. }
        ) {
            self.cursor_pointer_input();
        }
        // What it redraws (`redraw.rs`): a key or a scroll a client gets is
        // the client's to show (it commits), as is a gesture's update; a key
        // Pila acts on, a click, a swipe step Pila acts on or a gesture's
        // begin or end may change anything; the pointer moving, the outputs it
        // was and is on.
        match event {
            InputEvent::Keyboard { event, .. } => {
                if self.on_keyboard::<I>(event) {
                    self.queue_redraw();
                }
            }
            InputEvent::PointerMotion { event, .. } => {
                self.on_pointer_motion::<I>(event);
                self.redraw_pointer_moved(pointer_from);
            }
            InputEvent::PointerMotionAbsolute { event, .. } => {
                self.on_pointer_motion_absolute::<I>(event);
                self.redraw_pointer_moved(pointer_from);
            }
            InputEvent::PointerButton { event, .. } => {
                self.on_pointer_button::<I>(event);
                self.queue_redraw();
            }
            InputEvent::PointerAxis { event, .. } => self.on_pointer_axis::<I>(event),
            // Touchpad gestures (`gestures.rs`).
            InputEvent::GestureSwipeBegin { event, .. } => self.on_gesture_swipe_begin::<I>(event),
            InputEvent::GestureSwipeUpdate { event, .. } => {
                if self.on_gesture_swipe_update::<I>(event) {
                    self.queue_redraw();
                }
            }
            InputEvent::GestureSwipeEnd { event, .. } => self.on_gesture_swipe_end::<I>(event),
            InputEvent::GesturePinchBegin { event, .. } => self.on_gesture_pinch_begin::<I>(event),
            InputEvent::GesturePinchUpdate { event, .. } => {
                self.on_gesture_pinch_update::<I>(event)
            }
            InputEvent::GesturePinchEnd { event, .. } => self.on_gesture_pinch_end::<I>(event),
            InputEvent::GestureHoldBegin { event, .. } => self.on_gesture_hold_begin::<I>(event),
            InputEvent::GestureHoldEnd { event, .. } => self.on_gesture_hold_end::<I>(event),
            // A laptop's lid (`output_management::Outputs::lid_closed`).
            InputEvent::SwitchToggle { event } if event.switch() == Some(Switch::Lid) => {
                self.set_lid_closed(event.state() == SwitchState::On);
            }
            _ => {}
        }
        if gesture {
            self.queue_redraw();
        }
        if let Some(watched) = watched {
            if self.motion_watch() != watched {
                self.housekeeping = true;
            }
        }
    }

    /// What the pointer moving may change of what `after_frames`' housekeeping
    /// looks at: the keyboard focus (taskbars, IPC) and the output under the
    /// pointer (IPC's focused output).
    fn motion_watch(&self) -> MotionWatch {
        MotionWatch {
            keyboard_focus: self.keyboard_focus(),
            output: self
                .space
                .output_under(self.pointer_location())
                .next()
                .cloned(),
        }
    }

    /// The pointer moved from `from` (or didn't): redraw where it was and
    /// is. Something there surely moved if Pila draws the cursor or a drag's
    /// icon; else only a title bar button's highlight may change.
    fn redraw_pointer_moved(&mut self, from: Point<f64, Logical>) {
        let to = self.pointer_location();
        if to == from {
            return;
        }
        let drawn = self.backend.as_ref().is_some_and(|backend| {
            backend.draws_cursor(&self.cursor_status, self.shake_cursor.magnified())
        });
        let content = if drawn || self.dnd_icon.is_some() {
            crate::redraw::Content::Sure
        } else {
            crate::redraw::Content::Maybe
        };
        self.queue_redraw_pointer(from, to, content);
    }

    /// A key: Pila's (a binding, the window menu, ...) or the client's.
    /// Whether Pila acted on it (else the client with focus got it).
    fn on_keyboard<I: InputBackend>(&mut self, event: I::KeyboardKeyEvent) -> bool
    where
        I::Device: 'static,
    {
        let serial = SERIAL_COUNTER.next_serial();
        let time = Event::time(&event);
        let keycode = event.key_code();
        let key_state = event.state();
        let Some(keyboard) = self.seat.get_keyboard() else {
            return false;
        };
        // Keys of a virtual keyboard (`virtual_keyboard.rs`) are tracked apart
        // from the physical ones; a physical key brings the configured keymap
        // back.
        let device = event.device();
        // A program typing on a virtual keyboard mustn't answer Pila's modal
        // panels (allow its own capture, share the screen with itself): they
        // take its keys and do nothing with them.
        let virtual_device = crate::virtual_keyboard::virtual_device(&device);
        let from_program = virtual_device.is_some();
        let source = match virtual_device {
            Some(device) => device.source(),
            None => {
                self.restore_configured_keymap();
                self.release_echoed_modifiers();
                smithay::input::keyboard::KeyboardSource::MAIN
            }
        };
        let inhibited = self.shortcuts_inhibited();

        // A forwarded modifier's tap: its action, run once the client got the
        // release.
        let mut tap_action = None;
        // A key pressed for the client, not a modifier alone: typing
        // (`cursor_hide.rs`).
        let mut typed = false;
        // `input_from_source`, but while locked a key that isn't Pila's goes
        // to the lock surface even if an input method holds the keyboard: it
        // mustn't see what's typed there (`input_method.rs`).
        let intercepted = keyboard.input_intercept::<FilterResult<Taken>, _>(
            source,
            self,
            keycode,
            key_state,
            |state, mods, handle| {
                // A repeating key stops when it's released, or another that
                // repeats is pressed (xkb repeats the last of those pressed;
                // a modifier changes what it types instead).
                if let Some(repeating) = state.input.repeat.as_ref().map(|r| r.keycode) {
                    let pressed = key_state == KeyState::Pressed;
                    if (pressed && repeating != keycode && keyboard.key_repeats(keycode))
                        || (!pressed && repeating == keycode)
                    {
                        state.stop_repeat();
                    }
                }
                // Any other key pressed means a held modifier isn't tapped
                // alone (a repeat of its own press leaves it).
                if key_state == KeyState::Pressed
                    && state
                        .input
                        .mod_tap
                        .is_some_and(|tap| tap.keycode != keycode)
                {
                    state.input.mod_tap = None;
                }
                // A key that wakes the monitors does only that.
                if key_state == KeyState::Pressed && state.wake_monitors() {
                    state.input.suppressed_keys.insert(keycode);
                    return FilterResult::Intercept(Taken::Nothing);
                }
                // Ctrl+Alt+F<N>: the keymap turns it into XF86_Switch_VT_<N>.
                if key_state == KeyState::Pressed {
                    let raw = handle.modified_sym().raw();
                    let first = Keysym::XF86_Switch_VT_1.raw();
                    if (first..=Keysym::XF86_Switch_VT_12.raw()).contains(&raw) {
                        state.input.suppressed_keys.insert(keycode);
                        return FilterResult::Intercept(Taken::Binding {
                            action: Action::ChangeVt((raw - first + 1) as i32),
                            when_locked: false,
                            repeat: false,
                            hide_shortcuts: false,
                        });
                    }
                }
                // Locking closes Pila's panels; were one left open, the
                // lock screen's keys still wouldn't reach it.
                // A modal panel takes every press while it's shown; a
                // program's keys (a virtual keyboard) answer none of them.
                if key_state == KeyState::Pressed && !state.is_locked() && state.modal_panel_open()
                {
                    state.input.suppressed_keys.insert(keycode);
                    if from_program {
                        return FilterResult::Intercept(Taken::Nothing);
                    }
                    return FilterResult::Intercept(Taken::Modal(ModalKey {
                        modified: handle.modified_sym(),
                        raw: handle.raw_latin_sym_or_raw_current_sym(),
                        mods: *mods,
                    }));
                }
                // The window menu takes every press while it's open.
                if key_state == KeyState::Pressed
                    && !state.is_locked()
                    && state.window_menu.is_some()
                {
                    state.input.suppressed_keys.insert(keycode);
                    return FilterResult::Intercept(Taken::Menu(handle.modified_sym()));
                }
                // During Mod+Tab, Escape cancels it and the arrows step.
                if key_state == KeyState::Pressed
                    && !state.is_locked()
                    && state.windows.switch.is_some()
                {
                    let sym = handle.modified_sym();
                    if matches!(
                        sym,
                        Keysym::Escape | Keysym::Left | Keysym::Right | Keysym::Up | Keysym::Down
                    ) {
                        state.input.suppressed_keys.insert(keycode);
                        return FilterResult::Intercept(Taken::Switch(sym));
                    }
                }
                // Escape puts a window being moved or resized back.
                if key_state == KeyState::Pressed
                    && !state.is_locked()
                    && handle.modified_sym() == Keysym::Escape
                    && state.pointer_grab_window().is_some()
                {
                    state.input.suppressed_keys.insert(keycode);
                    return FilterResult::Intercept(Taken::CancelDrag);
                }
                // While locked, everything goes to the locker, and to a
                // client inhibiting shortcuts while it does, but what
                // `may_run` lets through.
                let sym = handle.raw_latin_sym_or_raw_current_sym();
                match key_state {
                    // A modifier alone may be a tap, run on its release; the
                    // client sees it pressed meanwhile, as any modifier.
                    KeyState::Pressed
                        if sym.is_some_and(|sym| crate::config::tap_sym(sym).is_some()) =>
                    {
                        if state.input.mod_tap.is_none() {
                            state.input.mod_tap = sym.map(|sym| ModTap {
                                keycode,
                                sym,
                                mods: *mods,
                            });
                        }
                    }
                    // Any key can be bound (media keys need no Mod), so
                    // every press is looked up.
                    KeyState::Pressed => {
                        // A keypad's key with Num Lock on: first by the digit
                        // it types.
                        let digit = Some(handle.modified_sym()).filter(|sym| sym.is_keypad_key());
                        let syms = [digit, sym];
                        let binding = syms
                            .into_iter()
                            .flatten()
                            .find_map(|sym| state.config.binding_for(sym, mods))
                            .filter(|binding| state.may_run(binding, inhibited));
                        let action = binding.map(|b| b.action.clone());
                        let repeat = binding.is_some_and(|b| b.repeat);
                        let when_locked = binding.is_some_and(|b| state.when_locked(b));
                        // The cheatsheet goes with any key but a modifier;
                        // a binding still runs (`show-shortcuts` hides it
                        // itself), any other key goes nowhere else.
                        let hide_shortcuts =
                            state.shortcuts_shown() && !handle.modified_sym().is_modifier_key();
                        if hide_shortcuts && action.is_none() {
                            state.input.suppressed_keys.insert(keycode);
                            return FilterResult::Intercept(Taken::HideShortcuts);
                        }
                        // The overview takes every key that's no binding
                        // (bindings close it or work in it: `run_action`).
                        if action.is_none()
                            && state.overview_open()
                            && !handle.modified_sym().is_modifier_key()
                        {
                            state.input.suppressed_keys.insert(keycode);
                            // What it types, for its filter: no shortcut's.
                            let typed = handle.modified_sym().key_char().filter(|c| {
                                !c.is_control() && !(mods.ctrl || mods.alt || mods.logo)
                            });
                            return FilterResult::Intercept(Taken::Overview(
                                handle.modified_sym(),
                                typed,
                            ));
                        }
                        if let Some(action) = action {
                            state.input.suppressed_keys.insert(keycode);
                            return FilterResult::Intercept(Taken::Binding {
                                hide_shortcuts: hide_shortcuts && action != Action::ShowShortcuts,
                                action,
                                when_locked,
                                repeat,
                            });
                        }
                        // An app's global shortcut goes to its session, not
                        // to the window with the keyboard; Pila's bindings
                        // came first, and an app inhibiting shortcuts keeps
                        // them (`app_shortcuts.rs`).
                        let shortcut = syms
                            .into_iter()
                            .flatten()
                            .filter(|_| !inhibited)
                            .find_map(|sym| state.app_shortcut_for(sym, mods));
                        if let Some(shortcut) = shortcut {
                            state.input.suppressed_keys.insert(keycode);
                            state.app_shortcut_pressed(keycode.raw(), shortcut);
                            return FilterResult::Intercept(Taken::Nothing);
                        }
                    }
                    // Don't send the client a release for a press it never saw
                    // (an app's shortcut's ends with it).
                    KeyState::Released if state.input.suppressed_keys.remove(&keycode) => {
                        state.app_shortcut_released(keycode.raw());
                        return FilterResult::Intercept(Taken::Nothing);
                    }
                    // A modifier released with nothing since its press: its
                    // tap, after the client gets the release.
                    KeyState::Released
                        if state
                            .input
                            .mod_tap
                            .is_some_and(|tap| tap.keycode == keycode) =>
                    {
                        let tap = state.input.mod_tap.take();
                        tap_action = tap
                            .and_then(|tap| state.config.tap_binding(tap.sym, &tap.mods))
                            .filter(|binding| state.may_run(binding, inhibited))
                            .map(|binding| (binding.action.clone(), state.when_locked(binding)));
                    }
                    _ => {}
                }
                typed = key_state == KeyState::Pressed && !handle.modified_sym().is_modifier_key();
                FilterResult::Forward
            },
        );
        let taken = match intercepted {
            // Absorbed: another source holds the key.
            None => None,
            Some((FilterResult::Intercept(taken), _)) => Some(taken),
            Some((FilterResult::Forward, mods_changed)) => {
                self.forward_key(&keyboard, keycode, key_state, serial, time, mods_changed);
                if typed {
                    self.cursor_typed();
                }
                if key_state == KeyState::Pressed && keyboard.key_repeats(keycode) {
                    self.start_repeat(keycode, Repeated::Key);
                }
                None
            }
        };

        // Intercepted (`Some`), or forwarded to the client.
        let mut acted = taken.is_some();
        match taken.unwrap_or(Taken::Nothing) {
            Taken::Nothing => {}
            Taken::HideShortcuts => self.hide_shortcuts(),
            Taken::Modal(key) => {
                let again = arrow_step(key.modified, &key.mods).map(|_| key.clone());
                self.modal_panel_key(key);
                // Held, an arrow moving the pointer or the region goes on.
                if let Some(key) = again.filter(|_| self.panel_arrows_move()) {
                    self.start_repeat(keycode, Repeated::PanelArrow(key));
                }
            }
            Taken::Menu(sym) => self.window_menu_key(sym),
            Taken::Switch(Keysym::Escape) => self.cancel_switch(serial),
            Taken::Switch(Keysym::Right | Keysym::Down) => self.cycle_focus(true, serial),
            Taken::Switch(_) => self.cycle_focus(false, serial),
            Taken::CancelDrag => self.cancel_drag(),
            Taken::Overview(sym, typed) => {
                self.overview_key(sym, typed);
                // Held, it goes on (the arrows, Backspace, what's typed;
                // Enter closed it, and Escape either closed it or took the
                // text away, which a repeat mustn't take as closing it).
                if self.overview_open() && sym != Keysym::Escape {
                    self.start_repeat(keycode, Repeated::OverviewKey(sym, typed));
                }
            }
            Taken::Binding {
                action,
                when_locked,
                repeat,
                hide_shortcuts,
            } => {
                if hide_shortcuts {
                    self.hide_shortcuts();
                }
                let again = repeat.then(|| Repeated::Binding {
                    action: action.clone(),
                    when_locked,
                });
                self.run_binding(action, serial, when_locked);
                if let Some(repeated) = again {
                    self.start_repeat(keycode, repeated);
                }
            }
        }
        if let Some((action, when_locked)) = tap_action {
            if action != Action::ShowShortcuts {
                self.hide_shortcuts();
            }
            self.run_binding(action, serial, when_locked);
            acted = true;
        }
        // Mod+Tab ends once Ctrl/Alt/Super are all released.
        if self.windows.switch.is_some() {
            let mods = keyboard.modifier_state();
            if !(mods.ctrl || mods.alt || mods.logo) {
                self.end_switch();
                acted = true;
            }
        }
        acted
    }

    /// A key was pressed and has been handled (`Repeated`: sent to the
    /// client, or a binding with `repeat = true` run, or the overview's, or
    /// an arrow in a panel it moves something in):
    /// repeat it while it's held, after the keyboard's repeat delay and at its
    /// rate. Its release, another repeating key's press, `release_all_keys`,
    /// the lock or (the client's) a focus change stop it.
    fn start_repeat(&mut self, keycode: Keycode, repeated: Repeated) {
        self.stop_repeat();
        let kb = &self.config.keyboard;
        // A rate of 0 turns repeat off, as for clients.
        if kb.repeat_rate <= 0 {
            return;
        }
        let delay = Duration::from_millis(kb.repeat_delay.max(0) as u64);
        let every = Duration::from_secs_f64(1.0 / f64::from(kb.repeat_rate));
        let for_client = matches!(repeated, Repeated::Key);
        let timer = Timer::from_duration(delay);
        let inserted = self.loop_handle.insert_source(timer, move |_, _, state| {
            // The checks a press goes through (`on_keyboard`), again.
            let allowed = match &repeated {
                Repeated::Binding {
                    action,
                    when_locked,
                } => {
                    (!state.is_locked() || action.runs_while_locked() || *when_locked)
                        && state.window_menu.is_none()
                        && !state.modal_panel_open()
                        && (!state.shortcuts_inhibited() || action.escapes_inhibitor())
                }
                Repeated::OverviewKey(..) => state.overview_open() && !state.is_locked(),
                Repeated::PanelArrow(_) => state.panel_arrows_move() && !state.is_locked(),
                // What took its press since: the keys go there now.
                Repeated::Key => {
                    state.window_menu.is_none()
                        && !state.modal_panel_open()
                        && !state.overview_open()
                }
            };
            if !allowed {
                state.input.repeat = None;
                return TimeoutAction::Drop;
            }
            // A held key is activity, though it sends nothing more.
            state.input_activity = true;
            state.input.repeat_firing = RepeatFiring::Running;
            match &repeated {
                Repeated::Binding {
                    action,
                    when_locked,
                } => state.run_binding(action.clone(), SERIAL_COUNTER.next_serial(), *when_locked),
                Repeated::OverviewKey(sym, typed) => state.overview_key(*sym, *typed),
                // With the modifiers held now, as an app's key repeats:
                // Shift let go of, the region moves on instead of growing.
                Repeated::PanelArrow(key) => {
                    let mut key = key.clone();
                    if let Some(keyboard) = state.seat.get_keyboard() {
                        key.mods = keyboard.modifier_state();
                    }
                    state.modal_panel_key(key);
                }
                Repeated::Key => state.repeat_key(keycode),
            }
            if std::mem::take(&mut state.input.repeat_firing) == RepeatFiring::Stopped {
                return TimeoutAction::Drop;
            }
            TimeoutAction::ToDuration(every)
        });
        match inserted {
            Ok(timer) => {
                self.input.repeat = Some(crate::state::KeyRepeat {
                    keycode,
                    for_client,
                    timer,
                });
            }
            Err(err) => tracing::warn!(?err, "can't repeat a key"),
        }
    }

    /// A held key's repeat, to the client with keyboard focus: through the
    /// keyboard's grab (a menu's; an input method's repeats keys itself), but
    /// while locked straight to the lock surface, as its press went
    /// (`forward_key`).
    fn repeat_key(&mut self, keycode: Keycode) {
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };
        let serial = SERIAL_COUNTER.next_serial();
        let time = InputTime::now();
        let seat = self.seat.clone();
        keyboard.input_repeat::<(), _>(self, keycode, serial, time, |state, _, key| {
            if !state.is_locked() {
                return FilterResult::Forward;
            }
            if let Some(focus) = keyboard.current_focus() {
                smithay::input::keyboard::KeyboardTarget::key_repeat(
                    &focus, &seat, state, key, serial, time,
                );
            }
            FilterResult::Intercept(())
        });
    }

    /// A focus change: the key repeating for the client that had it stops,
    /// as it would were the client repeating it (a binding's goes on).
    pub(crate) fn stop_client_repeat(&mut self) {
        if self.input.repeat.as_ref().is_some_and(|r| r.for_client) {
            self.stop_repeat();
        }
    }

    /// Whether `binding` may run now. While locked, only what `pila msg` may
    /// run then too (`runs_while_locked`: switching the layout to type a
    /// password) and spawns allowed there (`when_locked`); debug builds keep
    /// Quit to escape a nested session. While a client has shortcuts
    /// `inhibited`, only Quit and the way out of its inhibitor
    /// (`escapes_inhibitor`).
    fn may_run(&self, binding: &Binding, inhibited: bool) -> bool {
        let action = &binding.action;
        (!self.is_locked()
            || action.runs_while_locked()
            || self.when_locked(binding)
            || (cfg!(debug_assertions) && action.quits()))
            && (!inhibited || action.escapes_inhibitor())
    }

    /// Whether `binding` runs on the lock screen: `allow-when-locked`
    /// (volume, brightness), or the one starting a locker that died
    /// (`restarts_dead_locker`).
    fn when_locked(&self, binding: &Binding) -> bool {
        binding.when_locked || self.restarts_dead_locker(&binding.action)
    }

    /// A binding's action. One that runs on the lock screen (`when_locked`,
    /// a spawn) runs while locked too, which `run_action` refuses to
    /// anything else.
    fn run_binding(&mut self, action: Action, serial: Serial, when_locked: bool) {
        match action {
            Action::Spawn(command) if when_locked && self.is_locked() => self.spawn(&command),
            action => self.run_action(action, serial),
        }
    }

    /// End a key's repeat, if one runs.
    pub(crate) fn stop_repeat(&mut self) {
        let Some(repeat) = self.input.repeat.take() else {
            return;
        };
        if self.input.repeat_firing == RepeatFiring::Running {
            // Inside its own timer: it ends itself on return.
            self.input.repeat_firing = RepeatFiring::Stopped;
        } else {
            self.loop_handle.remove(repeat.timer);
        }
    }

    /// Whether the surface with keyboard focus (or the window of a focused
    /// menu) has an active keyboard-shortcuts inhibitor, or its X11 app
    /// grabbed the keyboard (`xwayland::has_keyboard_grab`).
    pub(crate) fn shortcuts_inhibited(&self) -> bool {
        let Some(focus) = self.keyboard_focus() else {
            return false;
        };
        let surface = self.popup_root(&focus).unwrap_or(focus);
        self.seat
            .keyboard_shortcuts_inhibitor_for_surface(&surface)
            .is_some_and(|inhibitor| inhibitor.is_active())
            || crate::xwayland::has_keyboard_grab(&self.seat, &surface)
    }

    /// `toggle-shortcuts-inhibit`: the focused surface's active inhibitor (or
    /// X11 keyboard grab) stops holding Pila's keys; one that doesn't
    /// anymore holds them again. A new inhibitor or grab holds them at once.
    pub(crate) fn toggle_shortcuts_inhibit(&mut self) {
        let Some(focus) = self.keyboard_focus() else {
            return;
        };
        let surface = self.popup_root(&focus).unwrap_or(focus);
        if crate::xwayland::toggle_keyboard_grab(&self.seat, &surface) {
            return;
        }
        if let Some(inhibitor) = self.seat.keyboard_shortcuts_inhibitor_for_surface(&surface) {
            if inhibitor.is_active() {
                tracing::debug!("shortcuts inhibitor escaped");
                inhibitor.inactivate();
            } else {
                tracing::debug!("shortcuts inhibitor restored");
                inhibitor.activate();
            }
        }
    }

    /// Send a key past Pila's filter on to the keyboard's grab, or to the
    /// focus. While locked, straight to the focus, the lock surface: an input
    /// method holding the keyboard mustn't see what's typed there
    /// (`input_method.rs`).
    fn forward_key(
        &mut self,
        keyboard: &smithay::input::keyboard::KeyboardHandle<Self>,
        keycode: smithay::input::keyboard::Keycode,
        key_state: KeyState,
        serial: Serial,
        time: InputTime,
        mods_changed: bool,
    ) {
        if self.is_locked() {
            keyboard.input_forward_bypassing_grab(
                self,
                keycode,
                key_state,
                serial,
                time,
                mods_changed,
            );
        } else {
            keyboard.input_forward(self, keycode, key_state, serial, time, mods_changed);
        }
    }

    /// Release every key pila thinks is held. Nested: when pila's host window
    /// loses focus, the host delivers the releases of keys held at that moment
    /// to whatever got focus instead (and Smithay's winit backend drops winit's
    /// synthetic releases), so e.g. the Alt of a host Alt+Tab would stay
    /// pressed, turning Enter into Alt+Return. Called on `WinitEvent::Focus(false)`.
    pub fn release_all_keys(&mut self) {
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };
        let time = InputTime::now();
        // A modifier held as focus went (the host's Alt+Tab) wasn't tapped.
        self.input.mod_tap = None;
        self.stop_repeat();
        for keycode in keyboard.pressed_keys() {
            self.app_shortcut_released(keycode.raw());
            let serial = SERIAL_COUNTER.next_serial();
            let released = keyboard.input_intercept::<bool, _>(
                smithay::input::keyboard::KeyboardSource::MAIN,
                self,
                keycode,
                KeyState::Released,
                // Like a real release: a key whose press triggered a
                // binding was never seen by the client.
                |state, _, _| !state.input.suppressed_keys.remove(&keycode),
            );
            if let Some((true, mods_changed)) = released {
                self.forward_key(
                    &keyboard,
                    keycode,
                    KeyState::Released,
                    serial,
                    time,
                    mods_changed,
                );
            }
        }
        self.release_all_app_shortcuts();
        self.input.suppressed_keys.clear();
        self.end_switch();
    }

    fn on_pointer_motion_absolute<I: InputBackend>(
        &mut self,
        event: I::PointerMotionAbsoluteEvent,
    ) {
        let Some(output) = self.space.outputs().next() else {
            return;
        };
        let Some(output_geo) = self.space.output_geometry(output) else {
            return;
        };

        let location = event.position_transformed(output_geo.size) + output_geo.loc.to_f64();

        // Nested: relative motion is how far the host pointer moved.
        let delta = self
            .input
            .host_pointer
            .map(|last| location - last)
            .unwrap_or_default();
        self.input.host_pointer = Some(location);
        self.pointer_motion(
            location,
            Point::default(),
            delta,
            delta,
            Event::time(&event),
        );
    }

    /// Relative motion (libinput): move by the delta, staying on the outputs.
    fn on_pointer_motion<I: InputBackend>(&mut self, event: I::PointerMotionEvent) {
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        let current = pointer.current_location();
        let to = current + event.delta();
        let location = self.clamp_to_outputs(current, to);
        self.pointer_motion(
            location,
            to - location,
            event.delta(),
            event.delta_unaccel(),
            Event::time(&event),
        );
    }

    /// Move the pointer `delta` from the keyboard (the color picker's
    /// arrows), as the mouse moves it: kept on the outputs, and redrawn
    /// where it was and is (a held arrow's steps come from a timer, not
    /// `process_input_event`).
    pub(crate) fn nudge_pointer(&mut self, delta: Point<f64, Logical>) {
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        // The cursor, hidden while typing or at rest, shows where it goes.
        self.cursor_pointer_input();
        let current = pointer.current_location();
        let to = current + delta;
        let location = self.clamp_to_outputs(current, to);
        self.pointer_motion(location, to - location, delta, delta, InputTime::now());
        self.redraw_pointer_moved(current);
    }

    /// `to` if it's on an output, else `to` clamped to the output `from` is on.
    fn clamp_to_outputs(
        &self,
        from: Point<f64, Logical>,
        to: Point<f64, Logical>,
    ) -> Point<f64, Logical> {
        if self.space.output_under(to).next().is_some() {
            return to;
        }
        let Some(geo) = self.output_geometry_at(from) else {
            return from;
        };
        clamp_into(to, geo)
    }

    /// Move the pointer to `location` (after relative motion of `delta`,
    /// `pushed` past it where the outputs end), honoring the active pointer
    /// constraint. Shared by both input paths.
    fn pointer_motion(
        &mut self,
        mut location: Point<f64, Logical>,
        pushed: Point<f64, Logical>,
        delta: Point<f64, Logical>,
        delta_unaccel: Point<f64, Logical>,
        time: InputTime,
    ) {
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };

        // Left outside the surface whose constraint holds it (its window
        // shrank away): back inside it first.
        let before = pointer.current_location();
        if let Some(inside) = self.pull_into_constraint(before) {
            let under = self.surface_under(inside);
            pointer.motion(
                self,
                under.map(|(s, at)| (s.into(), at)),
                &MotionEvent {
                    location: inside,
                    serial: SERIAL_COUNTER.next_serial(),
                    time,
                },
            );
            // The motion goes on from there.
            location = inside + (location - before);
        }
        // The constraint of the surface the pointer is on now (none during
        // pila's own move/resize grabs).
        let current = pointer.current_location();
        let under_current = self.surface_under(current);
        let constrained = self.constraint_surface_of(under_current.clone(), current);
        let constraint = match &constrained {
            Some((surface, origin)) if !pointer.is_grabbed() => {
                self.active_constraint(surface, *origin, current)
            }
            _ => Constraint::None,
        };
        pointer.relative_motion(
            self,
            under_current.clone().map(|(s, at)| (s.into(), at)),
            &RelativeMotionEvent {
                delta,
                delta_unaccel,
                time,
            },
        );
        match constraint {
            // Locked: only relative motion; pila's pointer stays put.
            Constraint::Locked => {
                pointer.frame(self);
                return;
            }
            // Confined: motion that would leave the surface or region goes
            // as far as its edge, and slides along it.
            // (A constraint comes from a surface, `constrained`.)
            Constraint::Confined(region) => {
                let Some((surface, origin)) = constrained.as_ref() else {
                    pointer.frame(self);
                    return;
                };
                let confined_to =
                    self.confined_motion(surface, *origin, region.as_ref(), current, location);
                if confined_to == current {
                    pointer.frame(self);
                    return;
                }
                location = confined_to;
            }
            Constraint::None => {}
        }

        let under = self.surface_under(location);
        pointer.motion(
            self,
            under.clone().map(|(s, at)| (s.into(), at)),
            &MotionEvent {
                location,
                serial: SERIAL_COUNTER.next_serial(),
                time,
            },
        );
        pointer.frame(self);
        self.toplevel_drag_motion(location);
        self.shake_cursor_motion(location);
        self.overview_pointer_moved(location);
        self.color_pick_moved();
        self.share_picker_moved(location);
        self.hot_corner(location, pushed);

        if !pointer.is_grabbed() {
            // Over pila's own decorations no client sets the cursor, so pila does.
            self.update_decoration_cursor(location);
            if let Some((surface, origin)) = &under {
                self.maybe_activate_constraint(surface, *origin, location);
            }
        }
    }

    /// Put the pointer at `location` (a binding, not the device), unless a client
    /// holds it where it is. Clients get it as any other motion.
    pub(crate) fn warp_pointer(&mut self, location: Point<f64, Logical>) {
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        let current = pointer.current_location();
        if let Some((surface, origin)) = self.constraint_surface_under(current) {
            if !matches!(
                self.active_constraint(&surface, origin, current),
                Constraint::None
            ) {
                return;
            }
        }
        let under = self.surface_under(location);
        pointer.motion(
            self,
            under.clone().map(|(s, at)| (s.into(), at)),
            &MotionEvent {
                location,
                serial: SERIAL_COUNTER.next_serial(),
                time: InputTime::now(),
            },
        );
        pointer.frame(self);
        // The cursor where it went, if Pila draws it.
        self.queue_redraw_pointer(current, location, crate::redraw::Content::Sure);
        self.update_decoration_cursor(location);
        if let Some((surface, origin)) = &under {
            self.maybe_activate_constraint(surface, *origin, location);
        }
    }

    /// Resize arrows over a window's resize border, the default arrow over a
    /// title bar or the background. Client surfaces set their own.
    pub(crate) fn update_decoration_cursor(&mut self, pos: Point<f64, Logical>) {
        if self.is_locked() {
            return;
        }
        let icon = match self.under(pos) {
            _ if self.color_pick_open() || self.region_selecting() => CursorIcon::Crosshair,
            Some(Under::Window(_, Hit::Surface(..)) | Under::Layer(..) | Under::Lock(..)) => return,
            Some(Under::Window(_, Hit::Decoration(Decoration::Border(edges)))) => {
                edges.cursor_icon()
            }
            _ => CursorIcon::Default,
        };
        let status = CursorImageStatus::Named(icon);
        if self.cursor_status != status {
            self.set_cursor(status);
        }
    }

    /// Escape during a move or resize: its grab puts the window back where
    /// and as it was, at the motion sent here, where the pointer is (a grab
    /// only hears the pointer); the rest of the drag does nothing.
    fn cancel_drag(&mut self) {
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        self.input.cancel_drag = true;
        let location = pointer.current_location();
        pointer.motion(
            self,
            None,
            &MotionEvent {
                location,
                serial: SERIAL_COUNTER.next_serial(),
                time: InputTime::now(),
            },
        );
        pointer.frame(self);
        // Not heard (the grab ended meanwhile): nothing to put back.
        self.input.cancel_drag = false;
    }

    /// A press on a window's decoration: its title bar or resize border. The
    /// window has already been focused and raised; the client gets no pointer
    /// events here. `previous` is the press before it, if that was a left one
    /// on a title bar's drag area.
    fn on_decoration_press(
        &mut self,
        window: Window,
        decoration: Decoration,
        start_data: PointerGrabStartData<Pila>,
        serial: Serial,
        time: InputTime,
        previous: Option<TitleBarPress>,
    ) {
        // A right click on a title bar opens the window menu where it is.
        if start_data.button == BTN_RIGHT && matches!(decoration, Decoration::TitleBar(_)) {
            // Down, so the pointer (between pixels) is inside it.
            let at = start_data.location.to_i32_floor();
            self.open_window_menu(&window, at, start_data, serial);
            return;
        }
        if start_data.button != BTN_LEFT {
            return;
        }
        match decoration {
            Decoration::TitleBar(TitleBarPart::Drag) => {
                let press = TitleBarPress {
                    window: window.clone(),
                    time,
                    location: start_data.location,
                };
                // The second press of a double click maximizes or restores,
                // and starts no drag.
                if previous.is_some_and(|previous| press.doubles(&previous)) {
                    self.title_button_clicked(&window, TitleBarPart::Maximize);
                } else {
                    self.input.title_bar_press = Some(press);
                    self.begin_move(window, start_data, serial, MoveStart::TitleBar);
                }
            }
            // A button acts on the release, if it's still on it.
            Decoration::TitleBar(part) => self.hold_title_button(window, part, start_data, serial),
            Decoration::Border(edges) => self.begin_resize(window, edges, start_data, serial),
        }
    }

    /// A title bar button pressed: held until the button that pressed it is
    /// let go (`grabs::TitleButtonGrab`).
    fn hold_title_button(
        &mut self,
        window: Window,
        part: TitleBarPart,
        start_data: PointerGrabStartData<Pila>,
        serial: Serial,
    ) {
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        self.input.held_title_button = Some((window.clone(), part));
        self.queue_redraw_window(&window);
        let grab = crate::grabs::TitleButtonGrab {
            start_data,
            window,
            part,
            pressed: false,
        };
        pointer.set_grab(self, grab, serial, smithay::input::pointer::Focus::Clear);
        // After set_grab: clearing the focus resets the cursor.
        self.set_cursor(CursorImageStatus::default_named());
    }

    /// The title bar button of a window at `pos`, if one is there.
    pub(crate) fn title_button_at(
        &self,
        pos: Point<f64, Logical>,
    ) -> Option<(Window, TitleBarPart)> {
        self.title_bar_part_at(pos)
            .filter(|(_, part)| *part != TitleBarPart::Drag)
    }

    /// A title bar button clicked: let go over it.
    pub(crate) fn title_button_clicked(&mut self, window: &Window, part: TitleBarPart) {
        if self.is_locked() {
            return;
        }
        match part {
            TitleBarPart::Maximize => {
                let (maximized, fullscreen) = fill_state(window);
                self.set_fill_state(window, !maximized, fullscreen);
            }
            TitleBarPart::Close => self.request_close(window),
            TitleBarPart::Minimize => self.minimize_window(window),
            TitleBarPart::Drag => {}
        }
    }

    fn on_pointer_button<I: InputBackend>(&mut self, event: I::PointerButtonEvent) {
        // A click has only the modifiers held on the keyboard, as a key has
        // (`virtual_keyboard::EchoedModifiers`).
        if event.state() == ButtonState::Pressed {
            self.release_echoed_modifiers();
        }
        self.pointer_button(event.button_code(), event.state(), event.time());
    }

    /// A pointer button pressed or released: focus, pila's decorations and
    /// bindings, then the client. Also replays the right press that closed
    /// the window menu (`window_menu.rs`).
    pub(crate) fn pointer_button(
        &mut self,
        button: u32,
        button_state: ButtonState,
        time: InputTime,
    ) {
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };
        // The release of the press that closed the window menu, before that
        // press is replayed: it follows it.
        if button_state == ButtonState::Released && button == BTN_RIGHT {
            if let Some(released) = &mut self.input.menu_press_replay {
                *released = true;
                return;
            }
        }
        // The release of a press the overview took on a window picks or
        // drops it, and goes nowhere else.
        if button_state == ButtonState::Released
            && self.overview_release(pointer.current_location(), button)
        {
            self.input.suppressed_buttons.remove(&button);
            return;
        }
        // The release of a press the share picker took: a region dragged
        // is let go.
        if button_state == ButtonState::Released
            && self.share_picker_open()
            && self.input.suppressed_buttons.remove(&button)
        {
            self.share_picker_release();
            return;
        }
        // A click that wakes the monitors does only that, release included.
        match button_state {
            ButtonState::Pressed if self.wake_monitors() => {
                self.input.suppressed_buttons.insert(button);
                return;
            }
            ButtonState::Released if self.input.suppressed_buttons.remove(&button) => return,
            _ => {}
        }
        let serial = SERIAL_COUNTER.next_serial();
        if button_state == ButtonState::Pressed {
            let client = pointer
                .current_focus()
                .and_then(|focus| {
                    use smithay::reexports::wayland_server::Resource;
                    self.display_handle.get_client(focus.surface()?.id()).ok()
                })
                .map(|client| client.id());
            self.input.last_press = Some(crate::window_menu::LastPress {
                serial,
                button,
                location: pointer.current_location(),
                client,
                at: std::time::Instant::now(),
            });
        }
        // Any press but the next one on a title bar breaks a double click.
        let previous_title_bar_press = match button_state {
            ButtonState::Pressed => self.input.title_bar_press.take(),
            ButtonState::Released => None,
        };
        // Locking closes Pila's panels; were one left open, clicks on the
        // lock screen still wouldn't reach it.
        // A modal panel takes every press, and its release (the color
        // picker's first picks the color under the pointer).
        if button_state == ButtonState::Pressed && !self.is_locked() && self.modal_panel_open() {
            self.input.suppressed_buttons.insert(button);
            self.modal_panel_press(pointer.current_location());
            return;
        }
        // A click hides the shortcuts cheatsheet: on it, it does nothing else
        // (its release neither).
        if button_state == ButtonState::Pressed && self.shortcuts_shown() {
            let on_it = self.shortcuts_view_covers(pointer.current_location());
            self.hide_shortcuts();
            if on_it {
                self.input.suppressed_buttons.insert(button);
                return;
            }
        }
        // A click on a tile of the switcher ends the switch on that window,
        // and does nothing else (its release neither).
        if button_state == ButtonState::Pressed {
            if let Some(window) = self.switcher_view_window_at(pointer.current_location()) {
                self.input.suppressed_buttons.insert(button);
                self.activate_window(&window);
                return;
            }
        }
        // A click picks the window itself; a Mod+Tab in progress is over.
        if button_state == ButtonState::Pressed {
            self.end_switch();
        }
        // The overview takes a click on a window or beside them, and its
        // release.
        if button_state == ButtonState::Pressed
            && !self.is_locked()
            && !pointer.is_grabbed()
            && self.overview_press(pointer.current_location(), button)
        {
            self.input.suppressed_buttons.insert(button);
            return;
        }

        if button_state == ButtonState::Pressed && self.is_locked() {
            // Clicking an output's lock surface gives it the keyboard.
            self.focus_lock_surface(serial);
        } else if button_state == ButtonState::Pressed && !pointer.is_grabbed() {
            let location = pointer.current_location();

            match self.under(location) {
                // Panels and launchers: focus the ones that take keyboard
                // input. Clicking the wallpaper is like clicking the empty
                // background.
                Some(Under::Layer(layer, ..)) if layer.can_receive_keyboard_focus() => {
                    self.focus_layer(&layer, serial)
                }
                Some(under @ Under::Layer(..)) => {
                    if under.layer() == Some(Layer::Background) {
                        self.focus_window(None, serial);
                    }
                }
                // A middle click on a title bar lowers the window, without
                // focusing it first.
                Some(Under::Window(window, Hit::Decoration(Decoration::TitleBar(_))))
                    if button == BTN_MIDDLE
                        && !self.config.mod_key.is_pressed(&keyboard.modifier_state()) =>
                {
                    self.lower_family(&window);
                }
                Some(Under::Window(window, hit)) => {
                    // Click to focus and raise.
                    self.focus_window(Some(window.clone()), serial);

                    // Mod+Left drag moves, Mod+Right drag resizes. The grab is
                    // installed before the press is delivered, so the client
                    // never sees this click. Not while the window inhibits
                    // shortcuts: Mod+click is the client's then (a virtual
                    // machine's Alt+click).
                    let mods = keyboard.modifier_state();
                    let mod_drag =
                        self.config.mod_key.is_pressed(&mods) && !self.shortcuts_inhibited();
                    let start_data = PointerGrabStartData {
                        focus: None,
                        button,
                        location,
                    };
                    if let (false, Hit::Decoration(decoration)) = (mod_drag, &hit) {
                        self.on_decoration_press(
                            window,
                            *decoration,
                            start_data,
                            serial,
                            time,
                            previous_title_bar_press,
                        );
                    } else if mod_drag {
                        match button {
                            BTN_LEFT => self.begin_move(window, start_data, serial, MoveStart::Mod),
                            BTN_RIGHT => {
                                let edges = self
                                    .space
                                    .element_geometry(&window)
                                    .map(|geo| {
                                        let rel = location - geo.loc.to_f64();
                                        let horizontal = if rel.x < geo.size.w as f64 / 2.0 {
                                            ResizeEdge::LEFT
                                        } else {
                                            ResizeEdge::RIGHT
                                        };
                                        let vertical = if rel.y < geo.size.h as f64 / 2.0 {
                                            ResizeEdge::TOP
                                        } else {
                                            ResizeEdge::BOTTOM
                                        };
                                        horizontal | vertical
                                    })
                                    .unwrap_or(ResizeEdge::BOTTOM_RIGHT);
                                self.begin_resize(window, edges, start_data, serial);
                            }
                            _ => {}
                        }
                    }
                }
                // Locked (handled above, as `under` gives nothing else).
                Some(Under::Lock(..)) => self.focus_lock_surface(serial),
                None => self.focus_window(None, serial),
            }
        }

        let menu = self.pointer_popup_grab();
        pointer.button(
            self,
            &ButtonEvent {
                button,
                state: button_state,
                serial,
                time,
            },
        );
        pointer.frame(self);
        // A click outside a menu ended its pointer grab: end the keyboard's
        // now too, and give the keyboard back if the menu had it
        // (`end_finished_popup_grab`).
        if !pointer.is_grabbed() && (menu || self.keyboard_popup_grab()) {
            self.end_finished_popup_grab();
            // A press that closed a menu landed on a window, which got it:
            // a click there focuses and raises the window, as without a
            // menu (the grab kept the press from doing it above).
            if menu && button_state == ButtonState::Pressed && !self.is_locked() {
                if let Some(Under::Window(window, _)) = self.under(pointer.current_location()) {
                    self.focus_window(Some(window), serial);
                }
            }
        }
    }

    fn on_pointer_axis<I: InputBackend>(&mut self, event: I::PointerAxisEvent) {
        let source = event.source();
        // A modal panel takes the wheel, as it takes clicks: in notches (a
        // wheel's, or 15 px of a touchpad's scroll each).
        if !self.is_locked() && self.modal_panel_open() {
            let notches = event
                .amount_v120(Axis::Vertical)
                .map(|v| v / 120.0)
                .or_else(|| event.amount(Axis::Vertical).map(|v| v / 15.0))
                .unwrap_or(0.0);
            self.modal_panel_scroll(notches);
            return;
        }

        // `scroll-factor`, on what apps get: not on a wheel binding's notches.
        let factor = self.config.input.scroll_factor(source);
        let amount = |axis| {
            factor
                * event
                    .amount(axis)
                    .unwrap_or_else(|| event.amount_v120(axis).unwrap_or(0.0) * 15.0 / 120.0)
        };
        let v120 = |axis| {
            event
                .amount_v120(axis)
                .map(|discrete| (discrete * factor).round() as i32)
        };
        let [bound_horizontal, bound_vertical] = self.wheel_bindings::<I>(&event);
        let horizontal = if bound_horizontal {
            0.0
        } else {
            amount(Axis::Horizontal)
        };
        let vertical = if bound_vertical {
            0.0
        } else {
            amount(Axis::Vertical)
        };
        if (bound_horizontal || bound_vertical) && horizontal == 0.0 && vertical == 0.0 {
            return;
        }

        let mut frame = AxisFrame::new(event.time()).source(source);
        if horizontal != 0.0 {
            frame = frame.value(Axis::Horizontal, horizontal);
            if let Some(discrete) = v120(Axis::Horizontal) {
                frame = frame.v120(Axis::Horizontal, discrete);
            }
        }
        if vertical != 0.0 {
            frame = frame.value(Axis::Vertical, vertical);
            if let Some(discrete) = v120(Axis::Vertical) {
                frame = frame.v120(Axis::Vertical, discrete);
            }
        }
        if source == AxisSource::Finger {
            if event.amount(Axis::Horizontal) == Some(0.0) {
                frame = frame.stop(Axis::Horizontal);
            }
            if event.amount(Axis::Vertical) == Some(0.0) {
                frame = frame.stop(Axis::Vertical);
            }
        }

        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        pointer.axis(self, frame);
        pointer.frame(self);
    }

    /// A mouse wheel's steps bound with the held modifiers
    /// (`Config::wheel_binding`): each notch (`value120` 120, summed for
    /// wheels that send parts of one) runs the action once, unless it comes
    /// within `wheel-binding-cooldown` of the last run on that axis: a quick
    /// turn of the wheel is many notches, and would run through all the
    /// workspaces. Returns which axes (horizontal, vertical) were bound,
    /// which the client doesn't get, dropped notches included.
    /// The same filters as the keyboard's bindings: not while the window menu
    /// is open, and only what `may_run` while locked or shortcuts are
    /// inhibited.
    fn wheel_bindings<I: InputBackend>(&mut self, event: &I::PointerAxisEvent) -> [bool; 2] {
        let mut bound = [false; 2];
        if !matches!(event.source(), AxisSource::Wheel | AxisSource::WheelTilt)
            || self.window_menu.is_some()
        {
            self.input.wheel_v120 = [0.0; 2];
            return bound;
        }
        let Some(keyboard) = self.seat.get_keyboard() else {
            return bound;
        };
        let mods = keyboard.modifier_state();
        let inhibited = self.shortcuts_inhibited();
        let axes = [
            (
                Axis::Horizontal,
                WheelDirection::Left,
                WheelDirection::Right,
            ),
            (Axis::Vertical, WheelDirection::Up, WheelDirection::Down),
        ];
        let now = std::time::Instant::now();
        let cooldown =
            std::time::Duration::from_millis(self.config.input.wheel_binding_cooldown.into());
        let mut actions = Vec::new();
        for (i, (axis, back, forward)) in axes.into_iter().enumerate() {
            let Some(v120) = event.amount_v120(axis).filter(|v| *v != 0.0) else {
                continue;
            };
            let direction = if v120 > 0.0 { forward } else { back };
            let binding = self.config.wheel_binding(direction, &mods);
            let Some(binding) = binding.filter(|b| self.may_run(b, inhibited)) else {
                self.input.wheel_v120[i] = 0.0;
                continue;
            };
            let run = (binding.action.clone(), self.when_locked(binding));
            bound[i] = true;
            let sum = &mut self.input.wheel_v120[i];
            // Turning the other way starts over.
            if *sum * v120 < 0.0 {
                *sum = 0.0;
            }
            *sum += v120;
            // A huge turn in one event (a device's or a nested host's odd
            // value) runs a few steps, not one per notch: the rest is
            // dropped, and the loop is bounded.
            if !sum.is_finite() || sum.abs() >= 120.0 * WHEEL_STEPS_PER_EVENT {
                *sum = (120.0 * WHEEL_STEPS_PER_EVENT).copysign(v120);
            }
            while sum.abs() >= 120.0 {
                *sum -= 120.0f64.copysign(*sum);
                let ran = &mut self.input.wheel_ran[i];
                if ran.is_some_and(|ran| now.duration_since(ran) < cooldown) {
                    continue;
                }
                *ran = Some(now);
                actions.push(run.clone());
            }
        }
        for (action, when_locked) in actions {
            self.run_binding(action, SERIAL_COUNTER.next_serial(), when_locked);
        }
        bound
    }
}

/// How far an arrow moves Pila's crosshair or a region selected, in logical
/// pixels; with Ctrl, one, to place it exactly.
const ARROW_STEP: i32 = 10;

/// The step an arrow key takes in Pila's panels that move something (the
/// color picker's pointer, a region selected): `ARROW_STEP` its way, a
/// pixel with Ctrl; none for another key.
pub(crate) fn arrow_step(
    sym: Keysym,
    mods: &smithay::input::keyboard::ModifiersState,
) -> Option<Point<i32, Logical>> {
    let step = if mods.ctrl { 1 } else { ARROW_STEP };
    let (x, y) = match sym {
        Keysym::Left | Keysym::KP_Left => (-1, 0),
        Keysym::Right | Keysym::KP_Right => (1, 0),
        Keysym::Up | Keysym::KP_Up => (0, -1),
        Keysym::Down | Keysym::KP_Down => (0, 1),
        _ => return None,
    };
    Some(Point::from((x * step, y * step)))
}

/// `to` kept on the output of `geo`, up to its last pixel; at its corner if
/// it has no size (a nested window the host collapsed), where `f64::clamp`
/// would panic.
fn clamp_into(
    to: Point<f64, Logical>,
    geo: smithay::utils::Rectangle<i32, Logical>,
) -> Point<f64, Logical> {
    let min = geo.loc.to_f64();
    let max = (geo.loc + geo.size.to_point()).to_f64() - Point::from((1.0, 1.0));
    Point::from((
        to.x.clamp(min.x, max.x.max(min.x)),
        to.y.clamp(min.y, max.y.max(min.y)),
    ))
}

#[cfg(test)]
mod tests {
    use super::clamp_into;
    use smithay::utils::{Point, Rectangle, Size};

    /// The pointer kept on an output: inside it, up to its last pixel; on
    /// one with no size (a nested window collapsed by the host), at its
    /// corner, not a crash.
    #[test]
    fn the_pointer_is_kept_on_an_output_even_one_of_no_size() {
        let geo = Rectangle::new(Point::from((100, 50)), Size::from((640, 480)));
        assert_eq!(
            clamp_into(Point::from((-5.0, 900.0)), geo),
            Point::from((100.0, 529.0))
        );
        assert_eq!(
            clamp_into(Point::from((300.0, 60.0)), geo),
            Point::from((300.0, 60.0))
        );
        let none = Rectangle::new(Point::from((100, 50)), Size::from((0, 0)));
        assert_eq!(
            clamp_into(Point::from((300.0, 60.0)), none),
            Point::from((100.0, 50.0))
        );
    }
}
