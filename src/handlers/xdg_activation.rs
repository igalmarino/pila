//! xdg_activation_v1: lets a client bring a window (its own or another app's)
//! to the front, e.g. a browser raising itself when a link is opened.
//!
//! Focus-stealing policy: a token is only issued for user input the client
//! received while it had the keyboard focus, or for a click on it since the
//! keyboard focus last changed (a notification or panel, which take no
//! keyboard; not the pointer only resting on it), and to what Pila starts
//! (`Pila::spawn_token`), which the user asked for. Tokens are single-use and
//! expire after `TOKEN_TIMEOUT`.
//!
//! Each token keeps the workspace active when it was made (`LaunchWorkspace`):
//! a window activated with it before it maps (GTK and Qt activate their first
//! window with their launch's token), or an X11 window bringing it in
//! `_NET_STARTUP_ID`, opens there, unfocused if the user has gone elsewhere
//! meanwhile (`Pila::launch_workspace`), for up to `LAUNCH_TIMEOUT`: a slow
//! app doesn't land where the user went.

use std::time::Duration;

use smithay::{
    input::Seat,
    reexports::wayland_server::{protocol::wl_surface::WlSurface, Resource},
    utils::{Serial, SERIAL_COUNTER},
    wayland::xdg_activation::{
        XdgActivationHandler, XdgActivationState, XdgActivationToken, XdgActivationTokenData,
    },
};
use tracing::debug;

use crate::Pila;

const TOKEN_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a token is kept for its workspace (`LaunchWorkspace`): an app
/// starting slowly (an office suite, a game launcher) still opens where it
/// was launched.
const LAUNCH_TIMEOUT: Duration = Duration::from_secs(60);

/// Tokens with no serial (asking for attention) cost an app nothing to ask
/// for: at most this many alive per app, and in all, and none for an app id
/// longer than any real one.
const URGENCY_TOKENS_PER_APP: usize = 32;
const URGENCY_TOKENS: usize = 256;
const MAX_APP_ID: usize = 512;

/// The workspace active when a token was made.
struct LaunchWorkspace(usize);

/// The workspace a window not mapped yet was activated for
/// (`LaunchWorkspace`), taken when it maps.
#[derive(Default)]
struct OpensOnWorkspace(std::cell::Cell<Option<usize>>);

impl XdgActivationHandler for Pila {
    fn activation_state(&mut self) -> &mut XdgActivationState {
        &mut self.protocols.xdg_activation
    }

    /// Returning `false` makes Smithay drop the token, so `request_activation`
    /// only ever sees tokens that passed this check.
    fn token_created(&mut self, _token: XdgActivationToken, data: XdgActivationTokenData) -> bool {
        // Unused tokens would otherwise pile up. One asking for attention
        // has no launch's workspace to keep: it's gone when it expires.
        self.protocols.xdg_activation.retain_tokens(|_, d| {
            let urgency = d
                .user_data
                .get::<crate::urgency::UrgentOnlyToken>()
                .is_some();
            d.timestamp.elapsed()
                < if urgency {
                    TOKEN_TIMEOUT
                } else {
                    LAUNCH_TIMEOUT
                }
        });
        if data.app_id.as_ref().is_some_and(|id| id.len() > MAX_APP_ID) {
            debug!("activation token with an app id too long: refused");
            return false;
        }

        // No serial: no user input asked for it, so it can only make its
        // window urgent (`urgency.rs`; not specified, but what clients mean).
        if data.serial.is_none() {
            let (mine, all) = self
                .protocols
                .xdg_activation
                .tokens()
                .filter(|(_, d)| {
                    d.user_data
                        .get::<crate::urgency::UrgentOnlyToken>()
                        .is_some()
                })
                .fold((0, 0), |(mine, all), (_, d)| {
                    (mine + usize::from(d.client_id == data.client_id), all + 1)
                });
            if mine >= URGENCY_TOKENS_PER_APP || all >= URGENCY_TOKENS {
                debug!(mine, all, "too many tokens asking for attention: refused");
                return false;
            }
            data.user_data
                .insert_if_missing(|| crate::urgency::UrgentOnlyToken);
            debug!(app_id = ?data.app_id, "urgency token requested");
            return true;
        }
        let valid = self.token_is_valid(&data);
        debug!(valid, app_id = ?data.app_id, "activation token requested");
        let active = self.workspaces.active;
        data.user_data.insert_if_missing(|| LaunchWorkspace(active));
        valid
    }

    fn request_activation(
        &mut self,
        token: XdgActivationToken,
        token_data: XdgActivationTokenData,
        surface: WlSurface,
    ) {
        self.protocols.xdg_activation.remove_token(&token);
        let Some(window) = self.window_for_surface(&surface) else {
            return;
        };
        // Not mapped yet: it opens on its launch's workspace, however long
        // the app took (it maps focused anyway, unless that's elsewhere).
        if self.windows.unmapped.contains(&window) {
            if let Some(LaunchWorkspace(index)) = token_data.user_data.get::<LaunchWorkspace>() {
                window
                    .user_data()
                    .get_or_insert(OpensOnWorkspace::default)
                    .0
                    .set(Some(*index));
            }
        }
        if token_data.timestamp.elapsed() >= TOKEN_TIMEOUT {
            debug!("ignoring expired activation token");
            return;
        }
        if token_data
            .user_data
            .get::<crate::urgency::UrgentOnlyToken>()
            .is_some()
        {
            self.set_urgent(&window, true);
            return;
        }
        self.activate_window(&window);
    }
}

impl Pila {
    /// Bring `window` to the front with the keyboard focus: an activation
    /// that passed the focus-stealing policy (a token, an X11 app's
    /// `_NET_ACTIVE_WINDOW`), a taskbar's, `pila msg focus`, a pick in the
    /// overview or the switcher. A Mod+Tab under way ends first, so the
    /// window it would have picked doesn't take the focus back on release;
    /// then the window's workspace, back from minimized, focused. Nothing
    /// while locked: a request from before the screen locked brings nothing
    /// back.
    pub(crate) fn activate_window(&mut self, window: &smithay::desktop::Window) {
        if self.is_locked() {
            debug!("ignoring an activation while locked");
            return;
        }
        if self.windows.switch.is_some() {
            self.end_switch();
        }
        self.reveal_workspace_of(window);
        if self.is_minimized(window) {
            self.show_window(window);
        }
        // Unmapped windows are focused when they map anyway.
        if self.space.elements().any(|w| w == window) {
            debug!("activating window");
            self.focus_window(Some(window.clone()), SERIAL_COUNTER.next_serial());
        }
        self.queue_redraw_window(window);
    }

    /// A token for a program Pila starts (a binding, the launcher, autostart:
    /// `Pila::spawn`), in its XDG_ACTIVATION_TOKEN: an app already running
    /// that it hands the launch to (a single-instance app) brings its window
    /// to the front with it, as the user asked. Like a client's, it expires
    /// after `TOKEN_TIMEOUT`.
    pub(crate) fn spawn_token(&mut self) -> String {
        let active = self.workspaces.active;
        let state = &mut self.protocols.xdg_activation;
        state.retain_tokens(|_, d| d.timestamp.elapsed() < LAUNCH_TIMEOUT);
        let (token, data) = state.create_external_token(None);
        data.user_data.insert_if_missing(|| LaunchWorkspace(active));
        token.to_string()
    }

    /// The workspace a window that's mapping was launched on, if it brought
    /// its launch's token: activated with it before mapping (taken: a window
    /// mapped again later opens where the user is), or an X11 window's
    /// `_NET_STARTUP_ID`. `None` if that workspace is gone (fewer now).
    pub(crate) fn launch_workspace(&self, window: &smithay::desktop::Window) -> Option<usize> {
        let index = match window.x11_surface() {
            Some(x11) => {
                let token = XdgActivationToken::from(x11.startup_id()?);
                let data = self.protocols.xdg_activation.data_for_token(&token)?;
                (data.timestamp.elapsed() < LAUNCH_TIMEOUT)
                    .then(|| data.user_data.get::<LaunchWorkspace>().map(|l| l.0))
                    .flatten()?
            }
            None => window.user_data().get::<OpensOnWorkspace>()?.0.take()?,
        };
        (index < self.config.workspaces).then_some(index)
    }

    fn token_is_valid(&self, data: &XdgActivationTokenData) -> bool {
        let Some((serial, seat)) = &data.serial else {
            return false;
        };
        if Seat::from_resource(seat).as_ref() != Some(&self.seat) {
            return false;
        }
        data.client_id
            .as_ref()
            .is_some_and(|client| self.serial_from_users_input(client, *serial, true))
    }

    /// The keyboard entered `surface` with `serial`: its client has it since
    /// then, or since before if it came from another surface of its own.
    pub(crate) fn keyboard_entered(&mut self, surface: Option<&WlSurface>, serial: Serial) {
        self.input.keyboard_moved = Some(serial);
        let client = surface
            .and_then(|surface| self.display_handle.get_client(surface.id()).ok())
            .map(|client| client.id());
        let holder = self
            .input
            .keyboard_client
            .as_ref()
            .map(|(client, _)| client);
        if holder != client.as_ref() {
            self.input.keyboard_client = client.map(|client| (client, serial));
        }
    }

    /// Whether `serial` answers the user's latest say to `client`: anything
    /// since it got the keyboard from another client, if it holds it (its
    /// menu's click or key still counts once the menu closed and the
    /// keyboard went back to its window: Nautilus's Rename popover); or a
    /// press on it newer than the keyboard focus's last change, but for a
    /// menu's end giving it back (`InputState::keyboard_moved`; with
    /// `pointer_still_on`, the pointer still on it). For what only the
    /// user's input may ask for: activating a window, a menu's grab.
    pub(crate) fn serial_from_users_input(
        &self,
        client: &smithay::reexports::wayland_server::backend::ClientId,
        serial: Serial,
        pointer_still_on: bool,
    ) -> bool {
        let client_of = |surface: &WlSurface| {
            self.display_handle
                .get_client(surface.id())
                .ok()
                .map(|client| client.id())
        };
        // A key (or anything since it got the keyboard) of the client
        // holding the keyboard focus.
        let keyboard = self
            .input
            .keyboard_client
            .as_ref()
            .is_some_and(|(holder, since)| holder == client && serial.is_no_older_than(since));
        // A click on a surface of the client: a notification or a panel,
        // which take no keyboard. A press, not the pointer's enter: motion
        // isn't the user asking for anything, and an app would take the
        // keyboard whenever the pointer rests on it. The press must be the
        // user's last say, newer than the keyboard focus's last change: a
        // click on an app and then Alt+Tab away, the pointer left on it,
        // doesn't let it take the focus back.
        let pointer = self.input.last_press.as_ref().is_some_and(|press| {
            press.client.as_ref() == Some(client)
                && serial.is_no_older_than(&press.serial)
                && (self.input.keyboard_moved)
                    .is_none_or(|moved| press.serial.is_no_older_than(&moved))
                && (!pointer_still_on
                    || self.seat.get_pointer().is_some_and(|pointer| {
                        pointer
                            .current_focus()
                            .and_then(|focus| focus.surface().and_then(client_of))
                            .as_ref()
                            == Some(client)
                    }))
        });
        keyboard || pointer
    }
}
