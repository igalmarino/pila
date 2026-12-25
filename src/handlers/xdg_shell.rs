use crate::sync::Locked;
use smithay::wayland::input_method::InputMethodSeat;
use smithay::{
    desktop::{
        find_popup_root_surface, get_popup_toplevel_coords, layer_map_for_output,
        PopupKeyboardGrab, PopupKind, PopupPointerGrab, PopupUngrabStrategy, Window,
    },
    input::{
        pointer::{Focus, GrabStartData as PointerGrabStartData},
        Seat,
    },
    reexports::{
        wayland_protocols::xdg::{
            decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode as DecorationMode,
            shell::server::xdg_toplevel,
        },
        wayland_protocols_misc::server_decoration::server::org_kde_kwin_server_decoration::{
            Mode as KdeMode, OrgKdeKwinServerDecoration,
        },
        wayland_server::{
            protocol::{wl_output, wl_seat, wl_surface::WlSurface},
            Resource, WEnum,
        },
    },
    utils::{Logical, Point, Serial},
    wayland::shell::{
        kde::decoration::{KdeDecorationHandler, KdeDecorationState},
        xdg::{
            decoration::XdgDecorationHandler, Configure, PopupSurface, PositionerState,
            ToplevelSurface, XdgShellHandler, XdgShellState,
        },
    },
};
use tracing::{debug, warn};

use crate::{fill::fill_state, state::has_buffer, Pila};

impl XdgShellHandler for Pila {
    fn client_pong(&mut self, client: smithay::wayland::shell::xdg::ShellClient) {
        self.shell_client_answered(&client);
    }

    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.protocols.xdg_shell
    }

    fn ack_configure(&mut self, surface: WlSurface, configure: Configure) {
        if let Configure::Toplevel(_) = configure {
            self.resize_acked(&surface);
        }
    }

    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        // Tell the client how much room it has before it picks a size.
        let pointer_location = self.pointer_location();
        if let Some(output_geo) = self.usable_geometry_at(pointer_location) {
            smithay::wayland::compositor::with_states(surface.wl_surface(), |states| {
                states
                    .data_map
                    .insert_if_missing_threadsafe(|| UsableBounds(output_geo.size));
            });
            surface.with_pending_state(|state| {
                state.bounds = Some(output_geo.size);
            });
        }
        crate::animation::watch_unmap(surface.wl_surface());
        // Mapped on its first buffer commit, once we know its size.
        self.windows
            .unmapped
            .push(Window::new_wayland_window(surface));
    }

    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        let wl_surface = surface.wl_surface();
        self.forget_session_toplevel(wl_surface);
        self.windows
            .unmapped
            .retain(|w| w.toplevel().is_some_and(|t| t.wl_surface() != wl_surface));

        let window = self.window_for_surface(wl_surface);
        // Its menu may hold the keyboard: still its window's focus.
        let was_focused = window.is_some() && self.focused_window() == window;
        let parent = window.and_then(|window| self.take_closed_window(&window, true));
        if was_focused {
            self.focus_after_closing(parent);
        }
        // Its menu's grab ends with it, though the app may keep the menu's
        // objects (it destroys its surface after this request): seen to
        // after them, as when a menu goes.
        self.loop_handle
            .insert_idle(|state| state.end_finished_popup_grab());
    }

    // A rule may match the new title or app id (`rules.rs`); the title bar
    // shows the title, and the overview both (its captions, its filter).
    // A title or app id applies as it's set, not at a commit: a window off
    // the screen may not commit for a while.
    fn title_changed(&mut self, surface: ToplevelSurface) {
        if let Some(window) = self.window_for_surface(surface.wl_surface()) {
            self.queue_redraw_window(&window);
            self.overview_committed(&window);
            self.rules_maybe_changed(&window);
        }
        self.update_foreign_toplevel(surface.wl_surface());
    }

    fn app_id_changed(&mut self, surface: ToplevelSurface) {
        if let Some(window) = self.window_for_surface(surface.wl_surface()) {
            self.overview_committed(&window);
            self.rules_maybe_changed(&window);
        }
        self.update_foreign_toplevel(surface.wl_surface());
    }

    fn parent_changed(&mut self, surface: ToplevelSurface) {
        if let Some(window) = self.window_for_surface(surface.wl_surface()) {
            self.transient_parent_changed(&window);
        }
    }

    // A popup's surface may live on, but it shows no more. Rare, and gone
    // from its window's bounds already: every output.
    fn popup_destroyed(&mut self, surface: PopupSurface) {
        crate::state::forget_mapped(surface.wl_surface());
        self.queue_redraw();
        // Inside the client's request: see to the menu's grab after it.
        self.loop_handle
            .insert_idle(|state| state.end_finished_popup_grab());
    }

    fn new_popup(&mut self, surface: PopupSurface, positioner: PositionerState) {
        if let Err(err) = crate::surface_limits::check_positioner(&positioner) {
            crate::surface_limits::refuse(surface.wl_surface(), err);
            return;
        }
        self.unconstrain_popup(&surface);
        if let Err(err) = self.popups.track_popup(PopupKind::Xdg(surface)) {
            warn!(?err, "failed to track popup");
        }
    }

    fn reposition_request(
        &mut self,
        surface: PopupSurface,
        positioner: PositionerState,
        token: u32,
    ) {
        if let Err(err) = crate::surface_limits::check_positioner(&positioner) {
            crate::surface_limits::refuse(surface.wl_surface(), err);
            return;
        }
        surface.with_pending_state(|state| {
            state.geometry = positioner.get_geometry();
            state.positioner = positioner;
        });
        self.unconstrain_popup(&surface);
        surface.send_repositioned(token);
    }

    /// An app that draws its own title bar asks for the window menu (a right
    /// click on it), at `location` relative to its window geometry.
    fn show_window_menu(
        &mut self,
        surface: ToplevelSurface,
        seat: wl_seat::WlSeat,
        serial: Serial,
        location: Point<i32, Logical>,
    ) {
        let Some(seat) = Seat::from_resource(&seat) else {
            return;
        };
        // While the press holds, or just after its release (`recent_press`).
        let Some(start_data) = self
            .check_grab(&seat, surface.wl_surface(), serial)
            .or_else(|| self.recent_press(surface.wl_surface(), serial))
        else {
            return;
        };
        let Some(window) = self.window_for_surface(surface.wl_surface()) else {
            return;
        };
        let Some(origin) = self.space.element_location(&window) else {
            return;
        };
        // `location` is surface-local: its window geometry may start inside
        // it (client-side shadows).
        let at = origin - window.geometry().loc + location;
        self.open_window_menu(&window, at, start_data, serial);
    }

    fn move_request(&mut self, surface: ToplevelSurface, seat: wl_seat::WlSeat, serial: Serial) {
        if let Some((window, start_data)) = self.grab_request(&surface, &seat, serial) {
            self.begin_move(
                window,
                start_data,
                serial,
                crate::grabs::move_grab::MoveStart::Client,
            );
        }
    }

    fn resize_request(
        &mut self,
        surface: ToplevelSurface,
        seat: wl_seat::WlSeat,
        serial: Serial,
        edges: xdg_toplevel::ResizeEdge,
    ) {
        if let Some((window, start_data)) = self.grab_request(&surface, &seat, serial) {
            self.begin_resize(window, edges.into(), start_data, serial);
        }
    }

    fn minimize_request(&mut self, surface: ToplevelSurface) {
        if let Some(window) = self.window_for_surface(surface.wl_surface()) {
            self.minimize_window(&window);
        }
    }

    fn maximize_request(&mut self, surface: ToplevelSurface) {
        self.update_fill(&surface, |_, fullscreen| (true, fullscreen));
    }

    fn unmaximize_request(&mut self, surface: ToplevelSurface) {
        self.update_fill(&surface, |_, fullscreen| (false, fullscreen));
    }

    fn fullscreen_request(
        &mut self,
        surface: ToplevelSurface,
        output: Option<wl_output::WlOutput>,
    ) {
        // The output the client asked for, if any; else the window's own.
        // Asked for before the window maps, it opens there unless a rule
        // says where (`place_new_window_with`).
        let output = output.as_ref().and_then(|o| self.live_output(o));
        match self.window_for_surface(surface.wl_surface()) {
            Some(window) => {
                let (maximized, was_fullscreen) = fill_state(&window);
                self.set_fill_state_on(&window, maximized, true, output.as_ref());
                // Asked for the state it's in: maybe nothing changes (the
                // same output), but the protocol still answers with a
                // configure, as `update_fill` does.
                if was_fullscreen && surface.is_initial_configure_sent() {
                    surface.send_configure();
                }
            }
            None => self.update_fill(&surface, |maximized, _| (maximized, true)),
        }
    }

    fn unfullscreen_request(&mut self, surface: ToplevelSurface) {
        self.update_fill(&surface, |maximized, _| (maximized, false));
    }

    /// Menus: keyboard input goes to the popup, and a click outside the
    /// client dismisses the whole popup chain. Based on anvil.
    fn grab(&mut self, surface: PopupSurface, seat: wl_seat::WlSeat, serial: Serial) {
        let Some(seat) = Seat::<Pila>::from_resource(&seat) else {
            return;
        };
        // Nothing but the lock surface gets input while locked.
        if self.is_locked() {
            return;
        }
        let kind = PopupKind::Xdg(surface.clone());
        let Some(root) = find_popup_root_surface(&kind).ok().filter(|root| {
            self.window_for_surface(root).is_some() || self.layer_for_surface(root).is_some()
        }) else {
            return;
        };
        // A window that shows nowhere (minimized, on another workspace)
        // takes no input: its menu is dismissed, not given a grab nobody
        // could end by clicking outside it.
        if self
            .window_for_surface(&root)
            .is_some_and(|window| self.space.element_location(&window).is_none())
        {
            debug!("popup grab of a window not shown: dismissed");
            surface.send_popup_done();
            return;
        }
        // Another app's menu holds the input: this app has had none since,
        // so its grab answers no fresh press. Its menu is dismissed (the
        // topmost-popup rule, a protocol error, is about an app's own menus).
        let other_app_menu = self
            .input
            .menu_grab
            .as_ref()
            .map(|menu| &menu.grab)
            .filter(|grab| !grab.has_ended())
            .and_then(|grab| grab.current_grab())
            .and_then(|focus| {
                smithay::wayland::seat::WaylandFocus::wl_surface(&focus).and_then(|s| s.client())
            })
            .is_some_and(|client| surface.wl_surface().client().as_ref() != Some(&client));
        if other_app_menu {
            debug!("popup grab while another app's menu has one: dismissed");
            surface.send_popup_done();
            return;
        }
        // Pila's own panels and the overview take the input, and a launcher
        // holding the keyboard (an exclusive layer) keeps it: nothing behind
        // them takes a grab.
        if self.modal_panel_open()
            || self.overview_open()
            || self
                .exclusive_layer()
                .is_some_and(|layer| *layer.wl_surface() != root)
        {
            debug!("popup grab behind a panel, the overview or an exclusive layer: dismissed");
            surface.send_popup_done();
            return;
        }
        // A grab takes the keyboard (and with it the clipboard's offers):
        // only the user's input to this app asks for one, a serial since the
        // app got the keyboard (a submenu's: its menu got it with the menu's
        // serial) or a press on it (a panel's menu). Smithay checks none;
        // else any app with a window shown could take the keyboard whenever
        // it liked.
        let from_input = surface
            .wl_surface()
            .client()
            .is_some_and(|client| self.serial_from_users_input(&client.id(), serial, false));
        if !from_input {
            debug!(
                ?serial,
                "popup grab with no input of the user's behind it: dismissed"
            );
            surface.send_popup_done();
            return;
        }
        let mut grab = match self.popups.grab_popup(root.into(), kind, &seat, serial) {
            Ok(grab) => grab,
            Err(err) => {
                debug!(?err, "popup grab denied");
                return;
            }
        };

        // An input method holding the keyboard keeps it: a device has one
        // grab, and Smithay can't give the input method's back. The menu
        // takes the pointer only and the keyboard stays on the window; the
        // input method passes on the keys it doesn't use (`input_method.rs`).
        let keyboard = seat
            .get_keyboard()
            .filter(|_| !seat.input_method().keyboard_grabbed());
        let pointer = seat.get_pointer();
        // Don't override an unrelated grab (e.g. a window move in progress);
        // a nested menu replacing its parent menu's grab is fine.
        let keyboard_taken = keyboard.as_ref().is_some_and(|keyboard| {
            keyboard.is_grabbed()
                && !(keyboard.has_grab(serial)
                    || keyboard.has_grab(grab.previous_serial().unwrap_or(serial)))
        });
        let pointer_taken = pointer.as_ref().is_some_and(|pointer| {
            pointer.is_grabbed()
                && !(pointer.has_grab(serial)
                    || pointer.has_grab(grab.previous_serial().unwrap_or_else(|| grab.serial())))
        });
        if keyboard_taken || pointer_taken {
            grab.ungrab(PopupUngrabStrategy::All);
            return;
        }
        let pointer_only = keyboard.is_none();
        if let Some(keyboard) = keyboard {
            self.set_keyboard_focus(grab.current_grab(), serial);
            keyboard.set_grab(self, PopupKeyboardGrab::new(&grab), serial);
        }
        if let Some(pointer) = pointer {
            let grab = crate::grabs::MenuPointerGrab::new(PopupPointerGrab::new(&grab));
            pointer.set_grab(self, grab, serial, Focus::Keep);
        }
        self.input.menu_grab = Some(crate::state::MenuGrab { grab, pointer_only });
    }
}

// zxdg_decoration_manager_v1
//
// pila draws title bars (see `decoration.rs`), so it prefers server-side
// decorations but honors a client that asks to draw its own, unless a rule
// puts pila's title bar on it (`title-bar = true`). Clients that bind neither
// it nor KDE's (below) draw their own, and get pila's above it only by that
// rule.

impl XdgDecorationHandler for Pila {
    fn new_decoration(&mut self, toplevel: ToplevelSurface) {
        // Goes out with the initial configure (or the next one if that's already sent).
        set_decoration_mode(&toplevel, DecorationMode::ServerSide);
    }

    fn request_mode(&mut self, toplevel: ToplevelSurface, mode: DecorationMode) {
        self.decoration_requested(&toplevel, mode);
    }

    fn unset_mode(&mut self, toplevel: ToplevelSurface) {
        set_requested_mode(toplevel.wl_surface(), None);
        set_decoration_mode(&toplevel, DecorationMode::ServerSide);
    }

    /// The client destroyed its decoration object: it draws its own from this
    /// commit (Smithay has dropped the mode), and when it maps again too.
    fn decoration_destroyed(&mut self, toplevel: ToplevelSurface) {
        set_chosen_mode(toplevel.wl_surface(), None);
    }
}

// org_kde_kwin_server_decoration_manager
//
// All that GTK knows: with it, a GTK window without a header bar of its own
// leaves the title bar to pila, as xdg-decoration's clients do. It's the same
// negotiation, so a window keeps one mode, whichever protocol it came by.
//
// A client is always answered with the mode it asked for, even one that a
// rule overrides (`title-bar = true`): GTK 3 asks again on any other answer,
// without end.

impl KdeDecorationHandler for Pila {
    fn kde_decoration_state(&self) -> &KdeDecorationState {
        &self.protocols.kde_decoration
    }

    fn new_decoration(&mut self, surface: &WlSurface, decoration: &OrgKdeKwinServerDecoration) {
        self.kde_decoration_mode(surface, DecorationMode::ServerSide);
        decoration.mode(KdeMode::Server);
    }

    fn request_mode(
        &mut self,
        surface: &WlSurface,
        decoration: &OrgKdeKwinServerDecoration,
        mode: WEnum<KdeMode>,
    ) {
        let WEnum::Value(mode) = mode else {
            return;
        };
        self.kde_decoration_mode(
            surface,
            match mode {
                KdeMode::Server => DecorationMode::ServerSide,
                // Neither Client nor None wants a title bar of pila's.
                _ => DecorationMode::ClientSide,
            },
        );
        decoration.mode(mode);
    }

    /// GTK 3 releases it as it hides a window: one still shown keeps its mode.
    fn release(&mut self, _decoration: &OrgKdeKwinServerDecoration, surface: &WlSurface) {
        set_chosen_mode(surface, None);
    }
}

impl Pila {
    /// A client asked for `mode`: it gets it, unless a rule puts pila's title
    /// bar on the window.
    fn decoration_requested(&mut self, toplevel: &ToplevelSurface, mode: DecorationMode) {
        set_requested_mode(toplevel.wl_surface(), Some(mode));
        let forced = self
            .window_for_surface(toplevel.wl_surface())
            .is_some_and(|window| crate::decoration::bar_forced(&window));
        let mode = if forced {
            DecorationMode::ServerSide
        } else {
            mode
        };
        set_decoration_mode(toplevel, mode);
    }

    /// As `decoration_requested`, for a surface that may not be a toplevel yet
    /// (GTK 4 asks before it is): then the mode waits for its initial
    /// configure (`restore_decoration_mode`).
    fn kde_decoration_mode(&mut self, surface: &WlSurface, mode: DecorationMode) {
        let window = self.window_for_surface(surface);
        if let Some(toplevel) = window.as_ref().and_then(|window| window.toplevel()) {
            self.decoration_requested(toplevel, mode);
        } else {
            set_requested_mode(surface, Some(mode));
            set_chosen_mode(surface, Some(mode));
        }
    }
}

/// The decoration mode a toplevel settled on with pila, kept in its surface
/// data: unmapping discards the toplevel's state, decoration mode included,
/// but the decoration object lives on and its client won't ask again, so the
/// mode goes out again with the initial configure of the new mapping. None
/// once the object is destroyed.
struct ChosenDecoration(std::sync::Mutex<Option<DecorationMode>>);

fn set_chosen_mode(surface: &WlSurface, mode: Option<DecorationMode>) {
    smithay::wayland::compositor::with_states(surface, |states| {
        *states
            .data_map
            .get_or_insert_threadsafe(|| ChosenDecoration(std::sync::Mutex::new(None)))
            .0
            .locked() = mode;
    });
}

fn set_decoration_mode(toplevel: &ToplevelSurface, mode: DecorationMode) {
    set_pending_decoration(toplevel, mode);
    set_chosen_mode(toplevel.wl_surface(), Some(mode));
    // The protocol requires a configure in response, even if the mode is unchanged.
    if toplevel.is_initial_configure_sent() {
        toplevel.send_configure();
    }
}

/// Put `mode` in the state the next configure tells.
fn set_pending_decoration(toplevel: &ToplevelSurface, mode: DecorationMode) {
    // With Pila's title bar, the room under it.
    let usable = smithay::wayland::compositor::with_states(toplevel.wl_surface(), |states| {
        states.data_map.get::<UsableBounds>().map(|b| b.0)
    });
    let bar = match mode {
        DecorationMode::ServerSide => crate::decoration::TITLE_BAR_HEIGHT,
        _ => 0,
    };
    toplevel.with_pending_state(|state| {
        state.decoration_mode = Some(mode);
        if let Some(usable) = usable {
            state.bounds = Some((usable.w, (usable.h - bar).max(1)).into());
        }
    });
}

/// The usable area a toplevel was told it has when it was created (its
/// configure's bounds), less Pila's title bar once it draws one
/// (`set_pending_decoration`).
struct UsableBounds(smithay::utils::Size<i32, smithay::utils::Logical>);

/// The mode a client last asked for (`request_mode`; None once it unsets it),
/// to go back to when a rule that overrode it (`title-bar = true`) goes.
struct RequestedDecoration(std::sync::Mutex<Option<DecorationMode>>);

fn set_requested_mode(surface: &WlSurface, mode: Option<DecorationMode>) {
    smithay::wayland::compositor::with_states(surface, |states| {
        *states
            .data_map
            .get_or_insert_threadsafe(|| RequestedDecoration(std::sync::Mutex::new(None)))
            .0
            .locked() = mode;
    });
}

impl Pila {
    /// Give a window that negotiates its decorations the mode its rules want: a
    /// rule's title bar (`title-bar = true`) is server-side whatever it asked
    /// for; without one, what it asked for (server-side if nothing). Before
    /// its initial configure (`apply_initial_rules`: a request comes before
    /// its rules are known) and when its rules change.
    pub(crate) fn apply_title_bar_rule(&mut self, window: &Window) {
        let Some(toplevel) = window.toplevel() else {
            return;
        };
        // None: no decoration object, the rule acts on pila's side alone.
        let Some(current) = toplevel.with_pending_state(|state| state.decoration_mode) else {
            return;
        };
        let wanted = if crate::decoration::bar_forced(window) {
            DecorationMode::ServerSide
        } else {
            smithay::wayland::compositor::with_states(toplevel.wl_surface(), |states| {
                states
                    .data_map
                    .get::<RequestedDecoration>()
                    .and_then(|requested| *requested.0.locked())
            })
            .unwrap_or(DecorationMode::ServerSide)
        };
        if current != wanted {
            set_decoration_mode(toplevel, wanted);
        }
    }
}

/// Before an initial configure: a toplevel mapping again gets the decoration
/// mode it had (`ChosenDecoration`), and a new one what it asked for before it
/// was a toplevel (`Pila::kde_decoration_mode`).
fn restore_decoration_mode(toplevel: &ToplevelSurface) {
    let chosen = smithay::wayland::compositor::with_states(toplevel.wl_surface(), |states| {
        states
            .data_map
            .get::<ChosenDecoration>()
            .and_then(|chosen| *chosen.0.locked())
    });
    let settled = toplevel.with_pending_state(|state| state.decoration_mode.is_some());
    if let Some(mode) = chosen.filter(|_| !settled) {
        set_pending_decoration(toplevel, mode);
    }
}

/// Only start a client-requested move/resize if the client really holds a
/// pointer button press on that surface.
impl Pila {
    /// The window of a move or resize `surface` asks for, and the press it
    /// starts from, if `serial` is that of a press `seat` holds now.
    fn grab_request(
        &self,
        surface: &ToplevelSurface,
        seat: &wl_seat::WlSeat,
        serial: Serial,
    ) -> Option<(Window, PointerGrabStartData<Pila>)> {
        let seat = Seat::from_resource(seat)?;
        let start_data = self.check_grab(&seat, surface.wl_surface(), serial)?;
        let window = self.window_for_surface(surface.wl_surface())?;
        Some((window, start_data))
    }

    /// The press `seat` holds now with `serial` on `surface`'s client. Not a
    /// drag's: its press is the drag's, which GTK still asks to move with
    /// (GTK issue 7113).
    fn check_grab(
        &self,
        seat: &Seat<Pila>,
        surface: &WlSurface,
        serial: Serial,
    ) -> Option<PointerGrabStartData<Pila>> {
        let pointer = seat.get_pointer()?;
        if !pointer.has_grab(serial) || self.dnd_serial == Some(serial) {
            return None;
        }
        let start_data = pointer.grab_start_data()?;
        let (focus, _) = start_data.focus.as_ref()?;
        if !focus.surface()?.id().same_client_as(&surface.id()) {
            return None;
        }
        Some(start_data)
    }
}

impl Pila {
    /// Called on every `wl_surface.commit`.
    pub fn handle_xdg_commit(&mut self, surface: &WlSurface) {
        // The unmapping commit isn't the new initial commit (Smithay has reset
        // the initial configure by now): the client's next commit is.
        if self.unmap_if_buffer_removed(surface) {
            return;
        }
        let unmapped = self
            .windows
            .unmapped
            .iter()
            .enumerate()
            .find_map(|(index, w)| {
                let toplevel = w.toplevel().filter(|t| t.wl_surface() == surface)?;
                Some((index, w.clone(), toplevel.clone()))
            });
        if let Some((index, window, toplevel)) = unmapped {
            let toplevel = &toplevel;
            if !toplevel.is_initial_configure_sent() {
                restore_decoration_mode(toplevel);
                self.begin_session_restore(&window);
                self.apply_initial_rules(&window);
                // After the rules: one may name the output it opens on.
                self.send_initial_scale(surface, self.opening_output(&window));
                toplevel.send_configure();
            } else if has_buffer(surface) {
                self.windows.unmapped.remove(index);
                self.place_new_window(window);
            }
        }

        self.popups.commit(surface);
        match self.popups.find_popup(surface) {
            Some(PopupKind::Xdg(ref xdg)) => {
                // A popup hidden by this commit lost its parent (Smithay
                // resets the role): nothing to configure.
                let hidden =
                    crate::state::commit_map_change(surface) == crate::state::MapChange::Unmapped;
                if !xdg.is_initial_configure_sent() && !hidden {
                    let output = self.output_for_surface(surface);
                    self.send_initial_scale(surface, output);
                    // The initial configure is always allowed: an error (only
                    // for a configure after it) would be Smithay's.
                    if let Err(err) = xdg.send_configure() {
                        warn!(?err, "initial popup configure refused");
                    }
                }
            }
            // An input method's candidate window: its size changes with
            // what's typed (`input_method.rs`).
            Some(PopupKind::InputMethod(ref popup)) => self.place_input_method_popup(popup),
            None => {}
        }
    }

    /// A client unmaps a toplevel by committing a null buffer: it leaves
    /// the screen (and Mod+Tab, taskbars) and maps again like a new window,
    /// after a new initial commit (Smithay resets the initial configure).
    /// A new `Window` waits in `unmapped`, so nothing of the old mapping
    /// (taskbar handle, rules, restore geometry) carries over; the old one's
    /// close animation, started by `watch_unmap`, fades out on its own.
    fn unmap_if_buffer_removed(&mut self, surface: &WlSurface) -> bool {
        let waiting = self
            .windows
            .unmapped
            .iter()
            .any(|w| w.toplevel().is_some_and(|t| t.wl_surface() == surface));
        if has_buffer(surface) || waiting {
            return false;
        }
        let Some(window) = self.window_for_surface(surface) else {
            return false;
        };
        let Some(toplevel) = window
            .toplevel()
            .filter(|t| t.wl_surface() == surface)
            .cloned()
        else {
            return false;
        };
        let app_id = crate::foreign_toplevel::app_id(&window);
        debug!(app_id, "window unmapped by its client");
        let was_focused = self.focused_window().as_ref() == Some(&window);
        let parent = self.take_closed_window(&window, false);
        self.windows
            .unmapped
            .push(Window::new_wayland_window(toplevel));
        if was_focused {
            self.focus_after_closing(parent);
        }
        self.refresh_pointer_focus();
        true
    }

    fn update_fill(
        &mut self,
        surface: &ToplevelSurface,
        f: impl FnOnce(bool, bool) -> (bool, bool),
    ) {
        match self.window_for_surface(surface.wl_surface()) {
            Some(window) => {
                let (maximized, fullscreen) = fill_state(&window);
                let (maximized, fullscreen) = f(maximized, fullscreen);
                // Asked for the state it's in: nothing changes, but the
                // protocol still answers with a configure.
                if !self.request_fill_state(&window, maximized, fullscreen)
                    && surface.is_initial_configure_sent()
                {
                    surface.send_configure();
                }
            }
            None if surface.is_initial_configure_sent() => {
                surface.send_configure();
            }
            None => {}
        }
    }

    /// Keep a popup inside the output it opens on: for a window's, the one
    /// its anchor point is on (a window may be across two), else the one
    /// the window is mostly on, clear of panels' exclusive zones unless the
    /// window is fullscreen; for a layer surface's, all of the layer's.
    pub fn unconstrain_popup(&self, popup: &PopupSurface) {
        let Ok(root) = find_popup_root_surface(&PopupKind::Xdg(popup.clone())) else {
            return;
        };
        // Where the root's geometry origin is, and the output it's on.
        let (parent_loc, output_geo) = if let Some(window) = self.window_for_surface(&root) {
            let Some(window_geo) = self.space.element_geometry(&window) else {
                return;
            };
            // On the anchor rectangle's last pixel, not past it: at its right
            // or bottom edge the point may be the next output's first.
            let anchor = popup.with_pending_state(|state| {
                let point = state.positioner.get_anchor_point();
                let rect = state.positioner.anchor_rect;
                let last = rect.loc + rect.size.to_point() - Point::from((1, 1));
                Point::from((
                    point.x.min(last.x.max(rect.loc.x)),
                    point.y.min(last.y.max(rect.loc.y)),
                ))
            });
            let anchor =
                window_geo.loc + get_popup_toplevel_coords(&PopupKind::Xdg(popup.clone())) + anchor;
            // Clear of panels' exclusive zones (a bottom bar on the Top layer
            // covers windows), but for a fullscreen window, which covers them.
            let usable = !fill_state(&window).1;
            let on_anchor = self
                .space
                .outputs()
                .find(|output| {
                    self.space
                        .output_geometry(output)
                        .is_some_and(|geo| geo.contains(anchor))
                })
                .and_then(|output| self.output_area(output, usable));
            let Some(output_geo) =
                on_anchor.or_else(|| self.output_geometry_for_window(&window, usable))
            else {
                return;
            };
            (window_geo.loc, output_geo)
        } else if let Some((output, layer)) = self.layer_for_surface(&root) {
            let Some(output_geo) = self.space.output_geometry(&output) else {
                return;
            };
            let Some(layer_geo) = layer_map_for_output(&output).layer_geometry(&layer) else {
                return;
            };
            (output_geo.loc + layer_geo.loc, output_geo)
        } else {
            return;
        };

        // The positioner's target rectangle is relative to the parent's geometry.
        let mut target = output_geo;
        target.loc -= get_popup_toplevel_coords(&PopupKind::Xdg(popup.clone()));
        target.loc -= parent_loc;

        popup.with_pending_state(|state| {
            state.geometry = state.positioner.get_unconstrained_geometry(target);
        });
    }
}
