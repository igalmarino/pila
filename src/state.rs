use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    ffi::OsString,
    rc::Rc,
    sync::Arc,
};

use smithay::{
    backend::renderer::{element::solid::SolidColorBuffer, utils::with_renderer_surface_state},
    desktop::{
        find_popup_root_surface, layer_map_for_output, PopupKind, PopupManager,
        PopupUngrabStrategy, Space, Window,
    },
    input::{
        keyboard::{Keycode, XkbConfig},
        pointer::{CursorIcon, CursorImageStatus, Focus, GrabStartData as PointerGrabStartData},
        Seat, SeatHandler, SeatState,
    },
    output::Output,
    reexports::{
        calloop::{
            self, generic::Generic, EventLoop, Interest, LoopHandle, LoopSignal, Mode, PostAction,
        },
        wayland_protocols::xdg::shell::server::xdg_toplevel,
        wayland_protocols_misc::server_decoration::server::org_kde_kwin_server_decoration_manager::Mode as KdeDefaultMode,
        wayland_server::{
            protocol::{wl_output::WlOutput, wl_surface::WlSurface},
            Display, DisplayHandle, Resource,
        },
    },
    utils::{Clock, Logical, Monotonic, Point, Rectangle, Serial},
    wayland::{
        compositor::CompositorState,
        cursor_shape::CursorShapeManagerState,
        dmabuf::DmabufState,
        output::OutputManagerState,
        presentation::PresentationState,
        seat::WaylandFocus,
        selection::{data_device::DataDeviceState, primary_selection::PrimarySelectionState},
        session_lock::SessionLockManagerState,
        shell::{
            kde::decoration::KdeDecorationState,
            wlr_layer::WlrLayerShellState,
            xdg::{decoration::XdgDecorationState, XdgShellState},
        },
        shm::ShmState,
        xdg_activation::XdgActivationState,
        xwayland_shell::XWaylandShellState,
    },
};
use tracing::{debug, error, info, warn};

use crate::{
    backend::Backend,
    clients::{is_privileged, retire_global, ClientState},
    config::{Action, Config},
    decoration,
    fill::{fill_state, is_filled, map_restore_geometry, restore_geometry},
    focus::KeyboardFocus,
    grabs::{move_grab::MoveStart, resize_grab::ResizeEdge, MoveSurfaceGrab, ResizeSurfaceGrab},
    handlers::protocols::{self, Globals},
    idle::IdleInhibitors,
    placement::{centered_location, CASCADE_STEP},
    session_lock::SessionLock,
    switcher::Switch,
};

pub struct Pila {
    /// The clock presentation-time timestamps use (CLOCK_MONOTONIC).
    pub clock: Clock<Monotonic>,
    pub socket_name: OsString,
    /// Where `pila msg` finds this pila (`ipc.rs`).
    pub ipc_socket: Option<std::path::PathBuf>,
    /// Clients of `pila msg` subscribed to events (`ipc.rs`).
    pub ipc_events: crate::ipc::Subscribers,
    pub display_handle: DisplayHandle,
    pub loop_signal: LoopSignal,
    pub loop_handle: LoopHandle<'static, Pila>,
    /// Wakes the event loop: calloop doesn't for pending idle callbacks, so
    /// one inserted outside an event source (e.g. from `after_frames`)
    /// would otherwise wait for the next unrelated event (`queue_redraw`).
    pub wake: smithay::reexports::calloop::ping::Ping,
    /// Clients killed outside a dispatch of their requests, to finish
    /// (`force_close::KilledClients`).
    pub killed_clients: crate::force_close::KilledClients,
    /// Wakes the loop when the first hidden window is due to be suspended
    /// (`suspend.rs`).
    pub suspend_timer: crate::suspend::SuspendTimer,
    /// Pinged by the thread reading the cursor theme when it's done
    /// (`CursorTheme::load`): the pointer's outputs are redrawn with it.
    pub cursor_loaded: smithay::reexports::calloop::ping::Ping,
    pub config: Config,

    /// Xwayland and its window manager (`xwayland.rs`).
    pub xwayland: crate::xwayland::XwaylandState,
    /// `autostart`'s commands, held back until the session bus has pila's
    /// environment (`export_environment`; `start_session`).
    pub pending_startup: Vec<String>,
    /// `-c`'s command, held back with them and started after them: the one
    /// `--quit-with-command` quits with (`run_pending_startup`).
    pub pending_command: Option<String>,
    /// What the startup commands still wait for: the environment's export,
    /// the portal's bus name (`start_session`).
    pub startup_waits: u8,
    /// Programs pila started, reaped on SIGCHLD (`reap_children`), with
    /// the shell command of those `spawn` started.
    pub children: Vec<(std::process::Child, Option<String>)>,
    /// `--quit-with-command`: where `-c`'s command is (`spawn::QuitWith`).
    pub quit_with: crate::spawn::QuitWith,
    /// The shell commands run in: `/bin/sh`, but for the headless tests'
    /// `PILA_HEADLESS_SHELL` (`main.rs`), one that isn't there.
    pub shell: std::ffi::OsString,
    /// Programs that commands needed and weren't installed, each told once
    /// (`missing_program.rs`).
    pub missing_programs: std::collections::HashSet<String>,
    /// Where Pila's configurations for the default tools are, once written
    /// (`tool_configs::prepare_for_session`): at startup with `tool-configs`,
    /// else the first time a reload turns it on; `None` inside if that
    /// failed (not tried again).
    pub tool_configs_dir: std::cell::OnceCell<Option<std::path::PathBuf>>,
    /// Desktop notifications, sent from a thread (`notifications.rs`).
    pub notifier: crate::notifications::Notifier,
    /// The capture icon in the system tray, served from a thread (`tray.rs`).
    pub tray: crate::tray::Tray,

    /// Where a dragged window would snap to, shown above the windows
    /// (`snap.rs`), and the buffer it's drawn with.
    pub snap_preview: Option<Rectangle<i32, Logical>>,
    pub snap_preview_buffer: SolidColorBuffer,
    /// The config file, watched for changes (`config_reload.rs`).
    pub config_path: Option<std::path::PathBuf>,
    /// Why the config file isn't the one in use (it couldn't be read at
    /// startup, or a reload failed), for `pila msg config` (`ipc.rs`).
    pub config_error: Option<String>,
    /// A reload is scheduled (changes are coalesced).
    pub config_reload_pending: bool,
    /// The scheduled reload's changes touched the config file itself (or
    /// may have), not only what it includes: it says it reloaded.
    pub config_reload_loud: bool,
    /// What the watch on the config follows (`config_reload.rs`).
    pub(crate) config_watch: Option<crate::config_reload::ConfigWatch>,
    /// Frames drawn, on any output (`post_render`): a client's buffer is
    /// uploaded at its commit once between them (`upload.rs`).
    pub frames_drawn: u64,
    /// Commits whose shm buffers were uploaded right away (`upload.rs`), for
    /// the tests.
    pub early_uploads: u64,
    /// Clients or input were handled this iteration: `after_frames` does its
    /// housekeeping even if no output was drawn (the change may show on
    /// none: a minimized window's title for the taskbar, a capture's window).
    pub housekeeping: bool,
    /// Input came this iteration: `after_frames` tells the idle notifier,
    /// once however many events (`Pila::notify_activity`).
    pub input_activity: bool,
    /// Captures may have something to do this iteration, and so does
    /// `after_frames`' housekeeping: an output was drawn (`post_render`), a
    /// commit showed on no output (a hidden window's, which may be captured;
    /// `redraw_committed`), a capture client asked for a frame.
    pub capture_due: bool,
    /// Redraws held back by `defer_redraws` (`redraw.rs`), while it runs.
    pub deferred_redraws: Option<Vec<crate::redraw::Deferred>>,
    /// The idle callbacks `defer_redraws` inserted that haven't run yet:
    /// redraws asked for and not yet queued, which the tests' state
    /// (`redraw_pending`) and redraw check count as asked.
    pub deferred_redraw_idles: usize,
    /// A redraw is scheduled for hidden surfaces waiting for a frame
    /// callback (`frame.rs`, `schedule_hidden_frames`).
    pub hidden_frame_timer: bool,
    /// A surface may have become hidden with frame callbacks waiting
    /// (`schedule_hidden_frames`): checked only when dirty.
    pub hidden_frames_dirty: bool,
    /// What's under the pointer may have changed (the `Space`'s windows, a
    /// window's size or title bar, a layer surface; `pointer_focus.rs`):
    /// checked once the iteration is over (`refresh_stale_pointer_focus`).
    pub pointer_focus_stale: bool,
    /// Whether a panel of Pila's was over the pointer
    /// (`Pila::panel_over_pointer_changed`).
    pub panel_over_pointer: bool,
    /// The window that last had keyboard focus (`SeatHandler::focus_changed`),
    /// so a focus change redraws only the window losing focus and the one
    /// gaining it.
    pub last_focused: Option<Window>,
    /// Commits held back for a refresh (wp-fifo barriers) or a timestamp
    /// (wp-commit-timing) (`commit_pacing.rs`).
    pub commit_pacing: crate::commit_pacing::CommitPacing,
    /// Screen capture: ext-image-copy-capture and wlr-screencopy. Its copy
    /// thread's jobs read the renderer's GL mappings: `Pila`'s `Drop` waits
    /// for it before the backend goes (`copy_thread.rs`).
    pub capture: crate::capture::Captures,
    /// What's capturing the screen, and the monitors' lights
    /// (`capture_indicator.rs`).
    pub capture_indicator: crate::capture_indicator::CaptureIndicator,
    /// Screen sharing through the portal Pila serves (`screencast.rs`).
    pub screencast: crate::screencast::ScreenCasts,
    /// The picker that asks which screen to share (`share_picker.rs`).
    pub share_picker: crate::share_picker::SharePicker,
    /// The portal's color picker, while it's on (`color_pick.rs`).
    pub color_pick: crate::color_pick::ColorPick,
    /// Apps' global shortcuts and the panel that confirms them
    /// (`app_shortcuts.rs`).
    pub app_shortcuts: crate::app_shortcuts::AppShortcuts,
    /// Screen capture permissions for direct Wayland capture protocols
    /// (`permissions.rs`).
    pub capture_permissions: crate::permissions::CapturePermissions,
    pub quit_dialog: crate::quit_dialog::QuitDialog,
    /// Taskbar listeners of wlr-foreign-toplevel-management (`toplevel_management.rs`).
    pub toplevel_management: crate::toplevel_management::ToplevelManagement,
    /// Workspaces (`workspaces.rs`) and their ext-workspace listeners
    /// (`ext_workspace.rs`).
    pub workspaces: crate::workspaces::Workspaces,
    pub ext_workspaces: crate::ext_workspace::ExtWorkspaces,
    /// Saved window states of clients' sessions (`session_management.rs`).
    pub session_management: crate::session_management::SessionManagement,
    /// Windows carried by apps' drags (`toplevel_drag.rs`).
    pub toplevel_drags: crate::toplevel_drag::ToplevelDrags,
    /// Blurred backdrops of layer surfaces and windows (`blur.rs`).
    pub blur: crate::blur::BlurCache,
    /// What's known and set about outputs beyond the `Space`: monitors,
    /// display tools' settings, gamma and power.
    pub outputs: crate::output_management::Outputs,
    /// Animations in progress (`animation.rs`), and the workspace switch's
    /// (`workspace_slide.rs`).
    pub animations: crate::animation::Animations,
    pub workspace_slide: Option<crate::workspace_slide::WorkspaceSlide>,
    /// The cursor grown by shaking it (`shake_cursor.rs`).
    pub shake_cursor: crate::shake_cursor::ShakeCursor,
    /// Named cursor images, for backends that draw them (`cursor.rs`).
    pub cursor_theme: crate::cursor::CursorTheme,
    /// The textures slides draw into, kept between them (`SlidePool`).
    pub slide_pool: crate::workspace_slide::SlidePool,
    /// Each output's frame statistics, by name (`frame_stats.rs`).
    pub frame_stats: HashMap<String, crate::frame_stats::FrameStats>,
    /// When a window or layer surface last appeared or a window drew itself
    /// at a new size (`Pila::start_settling`; monotonic): frames aren't held
    /// to render late while its app settles.
    pub settling_since: Option<std::time::Duration>,
    /// The screen captures' frames (`frame_stats.rs`, `Pila::record_capture`).
    pub capture_stats: crate::frame_stats::FrameStats,
    /// The uploads of clients' buffers at their commits (`upload.rs`,
    /// `Pila::record_upload`).
    pub upload_stats: crate::frame_stats::FrameStats,
    /// Captures' copies finished once the GPU was done (`copies`).
    pub copy_stats: crate::frame_stats::FrameStats,
    /// The event loop's own work after each iteration (`frame_stats.rs`,
    /// `Pila::record_loop`).
    pub loop_stats: crate::frame_stats::LoopStats,

    /// The mapped windows of the active workspace and those on every
    /// workspace, in stacking order (back to front); the others are
    /// `off_space_windows()` (`workspaces.rs`, `minimize.rs`).
    pub space: Space<Window>,
    /// Windows off the `Space`, and the order they were used in.
    pub windows: Windows,
    /// Input state of pila's own beyond the seat's.
    pub input: InputState,

    /// The state of Smithay's protocols that handlers hand back.
    pub protocols: Protocols,
    pub popups: PopupManager,
    /// Whether the screen is locked, and by whom (`session_lock.rs`).
    pub session_lock: SessionLock,
    /// State of the simpler protocols (`handlers/protocols.rs`).
    pub globals: Globals,
    pub idle_inhibitors: IdleInhibitors,
    /// The window switcher Pila draws (`switcher_view.rs`).
    pub switcher_view: crate::switcher_view::SwitcherView,
    /// The shortcuts cheatsheet Pila draws (`shortcuts_view.rs`).
    pub shortcuts_view: crate::shortcuts_view::ShortcutsView,
    /// The overview Pila draws (`overview.rs`).
    pub overview: crate::overview::Overview,

    pub seat: Seat<Self>,
    /// The cursor shown: the last the client under the pointer asked for, or
    /// Pila's own (a grab's, over a resize border; `set_cursor`).
    pub cursor_status: CursorImageStatus,
    /// The cursor hidden while typing or resting (`cursor_hide.rs`).
    pub cursor_hide: crate::cursor_hide::CursorHide,
    /// The icon of the drag in progress (`handlers/mod.rs`), drawn at the
    /// pointer plus its offset.
    pub dnd_icon: Option<crate::render::DndIcon>,
    /// The serial of the press the last pointer drag started from: a move or
    /// resize asked for with it isn't a press to start from (GTK asks for a
    /// move with it; `handlers/xdg_shell.rs`). Serials aren't reused, so it
    /// stays after the drag.
    pub dnd_serial: Option<Serial>,
    /// The pointer drag's source, if a Wayland client's: the drag ends if
    /// it goes (`cancel_orphaned_drag`).
    pub dnd_source:
        Option<smithay::reexports::wayland_server::protocol::wl_data_source::WlDataSource>,
    /// The window menu, while open (`window_menu.rs`).
    pub window_menu: Option<crate::window_menu::WindowMenu>,

    /// What Pila runs on (`backend.rs`): nested, bare metal or headless, set by
    /// `init_winit`, `init_udev` or `init_headless`; `None` only before. Here,
    /// not in a backend's own loop, so everything else reaches it through its
    /// methods (the renderer for imports and captures, redraws, cursors, gamma,
    /// power).
    pub backend: Option<Backend>,
}

// Every Smithay protocol's `Dispatch`, through its user data (`Dispatch2`):
// the one macro that replaced the per-protocol `delegate_*!`.
smithay::delegate_dispatch2!(Pila);

/// Windows off the `Space`, and the order they were used in (`Pila::windows`).
#[derive(Default)]
pub struct Windows {
    /// Toplevels that exist but haven't committed a buffer yet.
    pub unmapped: Vec<Window>,
    /// Minimized windows (`minimize.rs`).
    pub minimized: Vec<Window>,
    /// Windows most recently focused first, and the Mod+Tab in progress
    /// (`switcher.rs`).
    pub focus_history: Vec<Window>,
    pub switch: Option<Switch>,
    /// What `show-desktop` minimized, to bring back (`minimize.rs`).
    pub desktop_shown: Option<crate::minimize::DesktopShown>,
}

/// pila's own input state, beyond the seat's (`Pila::input`).
#[derive(Default)]
pub struct InputState {
    /// Keys whose press triggered a binding; their release is swallowed too.
    pub suppressed_keys: HashSet<Keycode>,
    /// The surface whose pointer constraint pila activated, if any.
    pub constrained: Option<WlSurface>,
    /// Nested-only: the last absolute pointer position from the host, to
    /// derive relative motion (it differs from pila's pointer while locked).
    pub host_pointer: Option<Point<f64, Logical>>,
    /// A touchpad swipe pila is handling itself (`gestures.rs`).
    pub swipe: Option<crate::gestures::Swipe>,
    /// A virtual keyboard's keymap the seat has now, in place of the
    /// configured one (`virtual_keyboard.rs`).
    pub virtual_keymap: Option<crate::virtual_keyboard::ActiveKeymap>,
    /// The last ping sent to a window's app, and the last timestamp an X11
    /// one got (`not_responding.rs`).
    pub next_ping: u64,
    pub next_x11_ping: u32,
    /// The held modifiers the input method's keyboard set last, and those of
    /// them no physical key holds (`virtual_keyboard.rs`).
    pub echoed_modifiers: crate::virtual_keyboard::EchoedModifiers,
    /// The modifiers each virtual keyboard on the seat's keymap set, to let
    /// go of when it goes (`virtual_keyboard.rs`).
    pub virtual_modifiers: Vec<crate::virtual_keyboard::SetModifiers>,
    /// The keys the input method's keyboard handed back pressed and hasn't
    /// released yet, by device: their release goes the same way, even once
    /// it no longer holds the keyboard (`virtual_keyboard.rs`).
    pub handed_back_keys: Vec<(
        smithay::wayland::virtual_keyboard::VirtualKeyboardDevice,
        smithay::input::keyboard::Keycode,
    )>,
    /// The configured keymap as text, kept while a virtual keyboard's is in
    /// place; reset when the keyboard config is applied.
    pub configured_keymap: Option<smithay::input::keyboard::KeymapFile>,
    /// Pointer buttons held whose press Pila took (it woke the monitors, or
    /// went to a panel or the overview): their release isn't forwarded
    /// either.
    pub suppressed_buttons: HashSet<u32>,
    /// A right press that closed the window menu, waiting to be replayed
    /// (`window_menu.rs`): whether its release came meanwhile (a quick
    /// click, both in one batch of events), to follow it then.
    pub menu_press_replay: Option<bool>,
    /// The title bar button held down (`grabs::TitleButtonGrab`): it's lit
    /// only while the pointer is on it, and no other one is meanwhile.
    pub held_title_button: Option<(Window, crate::decoration::TitleBarPart)>,
    /// Escape asked the move or resize under way to put its window back:
    /// its grab does at the next motion (`Pila::cancel_drag` sends one).
    pub cancel_drag: bool,
    /// The last press, if it was a left one on a title bar's drag area: the
    /// next one makes it a double click if it's soon and close enough
    /// (`input::TitleBarPress`).
    pub title_bar_press: Option<crate::input::TitleBarPress>,
    /// The last pointer button press: a client may ask for the window menu
    /// with its serial after the release (`window_menu::recent_press`).
    pub last_press: Option<crate::window_menu::LastPress>,
    /// The client holding the keyboard, and the serial it got it with from
    /// another (or from none): moves among its own surfaces, as from its
    /// menu back to its window, keep it (`Pila::keyboard_entered`).
    pub keyboard_client: Option<(
        smithay::reexports::wayland_server::backend::ClientId,
        Serial,
    )>,
    /// The serial the keyboard last entered a surface with, none if it's on
    /// nothing: a press older than it isn't the user's last say. But for a
    /// menu closed, which gives the keyboard back (`end_finished_popup_grab`):
    /// the user went nowhere.
    pub keyboard_moved: Option<Serial>,
    /// A modifier key pressed alone, which runs its tap binding when
    /// released if nothing else happened before (`Config::tap_binding`).
    pub mod_tap: Option<ModTap>,
    /// Mouse wheel bindings: the `value120` scrolled toward a notch on each
    /// axis (horizontal, vertical), for wheels that send parts of one.
    pub wheel_v120: [f64; 2],
    /// Mouse wheel bindings: when one last ran on each axis, for
    /// `wheel-binding-cooldown`.
    pub wheel_ran: [Option<std::time::Instant>; 2],
    /// The key repeating while it's held (`input.rs`).
    pub repeat: Option<KeyRepeat>,
    /// Whether the repeat is running its action, which may stop the repeat.
    pub repeat_firing: RepeatFiring,
    /// The last menu that took a grab: `dismiss_popup_grab` ends it whole,
    /// as its popups go, not when the app gets to destroy them.
    pub menu_grab: Option<MenuGrab>,
}

/// A key's repeat, as its timer runs it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RepeatFiring {
    #[default]
    Idle,
    /// Running it: `stop_repeat` leaves the timer to end itself.
    Running,
    /// Stopped while running it.
    Stopped,
}

/// A menu's grab, and whether it has the pointer only.
pub struct MenuGrab {
    pub grab: smithay::desktop::PopupGrab<Pila>,
    /// Opened while an input method held the keyboard
    /// (`handlers/xdg_shell.rs`), until its pointer grab ends:
    /// `dismiss_popup_grab` closes it, wherever it is.
    pub pointer_only: bool,
}

/// A held key repeating: its keycode, whether its client gets the repeats
/// (else it's Pila's: a binding's, the overview's), and the timer.
pub struct KeyRepeat {
    pub keycode: Keycode,
    pub for_client: bool,
    pub timer: calloop::RegistrationToken,
}

/// A modifier key held alone: its keycode, keysym and the modifiers its
/// press left.
#[derive(Debug, Clone, Copy)]
pub struct ModTap {
    pub keycode: Keycode,
    pub sym: smithay::input::keyboard::Keysym,
    pub mods: smithay::input::keyboard::ModifiersState,
}

/// The state of Smithay's protocols (`Pila::protocols`), which its handler
/// traits ask for.
pub struct Protocols {
    pub compositor: CompositorState,
    pub xdg_shell: XdgShellState,
    pub layer_shell: WlrLayerShellState,
    pub shm: ShmState,
    pub output_manager: OutputManagerState,
    pub seat: SeatState<Pila>,
    pub data_device: DataDeviceState,
    pub primary_selection: PrimarySelectionState,
    pub xdg_decoration: XdgDecorationState,
    pub kde_decoration: KdeDecorationState,
    pub xdg_activation: XdgActivationState,
    pub cursor_shape: CursorShapeManagerState,
    /// Its global is created by the backend, which knows the render device
    /// and formats.
    pub dmabuf: DmabufState,
    pub session_lock: SessionLockManagerState,
    /// linux-drm-syncobj, where the backend's DRM device can do it.
    pub syncobj: Option<smithay::wayland::drm_syncobj::DrmSyncobjState>,
}

/// xkbcommon's settings for `[keyboard]` (empty strings: its defaults).
pub fn xkb_config(kb: &crate::config::KeyboardConfig) -> XkbConfig<'_> {
    XkbConfig {
        rules: "",
        model: &kb.model,
        layout: &kb.layout,
        variant: &kb.variant,
        options: kb.options.clone(),
    }
}

impl Drop for Pila {
    /// Before any field goes, whatever their order: the copy thread's jobs
    /// read GL mappings of the renderer, which goes with the backend.
    fn drop(&mut self) {
        self.capture.copy_thread.finish();
    }
}

impl Pila {
    pub fn new(
        event_loop: &mut EventLoop<'static, Pila>,
        display: Display<Self>,
        config: Config,
    ) -> Self {
        // Before anything that shows text (a notification below).
        crate::i18n::use_language(|name| config.variable(name));
        let clock = Clock::new();
        let dh = display.handle();

        let compositor_state = CompositorState::new_v6::<Self>(&dh);
        let xdg_shell_state = XdgShellState::new::<Self>(&dh);
        let layer_shell_state = WlrLayerShellState::new_with_filter::<Self, _>(&dh, is_privileged);
        let shm_state = ShmState::new::<Self>(&dh, vec![]);
        let output_manager_state = OutputManagerState::new_with_xdg_output::<Self>(&dh);
        let data_device_state = DataDeviceState::new::<Self>(&dh);
        let primary_selection_state = PrimarySelectionState::new::<Self>(&dh);
        let xdg_decoration_state = XdgDecorationState::new::<Self>(&dh);
        let kde_decoration_state = KdeDecorationState::new::<Self>(&dh, KdeDefaultMode::Server);
        let xdg_activation_state = XdgActivationState::new::<Self>(&dh);
        let cursor_shape_state = CursorShapeManagerState::new::<Self>(&dh);
        let dmabuf_state = DmabufState::new();
        let popups = PopupManager::default();
        let loop_handle = event_loop.handle();
        // The `expect`s here are startup's: without these there's nothing to
        // run, and no session to lose yet (`main` logs the crash).
        // Wakes the event loop (`queue_redraw`); there's nothing to do on
        // waking but run the idle callbacks that follow every dispatch.
        #[expect(
            clippy::expect_used,
            reason = "startup: nothing to run without it, no session to lose yet"
        )]
        let (wake, wake_source) =
            smithay::reexports::calloop::ping::make_ping().expect("failed to create a ping");
        #[expect(
            clippy::expect_used,
            reason = "startup: nothing to run without it, no session to lose yet"
        )]
        loop_handle
            .insert_source(wake_source, |_, _, _| {})
            .expect("failed to insert the wake source");
        #[expect(
            clippy::expect_used,
            reason = "startup: nothing to run without it, no session to lose yet"
        )]
        let (cursor_loaded, cursor_loaded_source) =
            smithay::reexports::calloop::ping::make_ping().expect("failed to create a ping");
        #[expect(
            clippy::expect_used,
            reason = "startup: nothing to run without it, no session to lose yet"
        )]
        loop_handle
            .insert_source(cursor_loaded_source, |_, _, state: &mut Pila| {
                // The arrow drawn meanwhile becomes the theme's cursor, X's
                // default one too.
                let at = state.pointer_location();
                state.queue_redraw_pointer(at, at, crate::redraw::Content::Sure);
                state.set_x11_default_cursor();
            })
            .expect("failed to insert the cursor theme's source");
        let globals = protocols::init_globals(&dh, &loop_handle, &primary_selection_state);
        crate::capture::init_globals(&dh);
        crate::screencopy::init_global(&dh);
        crate::toplevel_management::init_global(&dh);
        crate::ext_workspace::init_global(&dh);
        crate::session_management::init_global(&dh);
        crate::toplevel_drag::init_global(&dh);
        crate::gamma_control::init_global(&dh);
        crate::output_power::init_global(&dh);
        crate::output_management::init_global(&dh);
        let session_lock_state = SessionLockManagerState::new::<Self, _>(&dh, is_privileged);
        let xwayland_shell_state = XWaylandShellState::new::<Self>(&dh);
        PresentationState::new::<Self>(&dh, clock.id() as u32);

        let mut seat_state = SeatState::new();
        let mut seat: Seat<Self> = seat_state.new_wl_seat(&dh, "seat0");
        // pila always has a keyboard and pointer, whatever devices exist.
        // A keymap xkbcommon can't build (e.g. a typo in the layout) falls
        // back to the default one rather than leaving pila without keyboard.
        let kb = &config.keyboard;
        if let Err(err) = seat.add_keyboard(xkb_config(kb), kb.repeat_delay, kb.repeat_rate) {
            warn!(
                ?err,
                ?kb,
                "invalid keyboard config; using the default keymap"
            );
            // Spelled out and blind to `XKB_DEFAULT_*`: xkbcommon fills what
            // a config leaves empty from them, and they may be what broke it.
            let fallback = XkbConfig {
                rules: "evdev",
                model: "pc105",
                layout: "us",
                ..XkbConfig::default()
            };
            #[expect(
                clippy::expect_used,
                reason = "startup: xkeyboard-config's US layout, ignoring the environment; \
                          nothing to run without a keyboard"
            )]
            seat.add_keyboard_with_context_flags(
                fallback,
                kb.repeat_delay,
                kb.repeat_rate,
                smithay::input::keyboard::xkb::CONTEXT_NO_ENVIRONMENT_NAMES,
            )
            .expect("failed to initialize keyboard");
            // Only in the log otherwise: say so on screen too.
            let what = crate::config::keymap_description(kb);
            crate::spawn::notify_after_startup(
                &loop_handle,
                crate::i18n::tr("Keyboard layout not found"),
                crate::i18n::tr_with(
                    "{keymap}: using the default keymap. Check [keyboard] in the config.",
                    &[("keymap", &what)],
                ),
            );
        }
        if let Some(keyboard) = seat.get_keyboard() {
            // Pila repeats held keys (`input.rs`): clients binding wl_seat 10
            // get a rate of 0 and leave it to Pila; older ones repeat them.
            keyboard.set_compositor_side_repeat(true);
            if kb.numlock {
                // No client yet to tell; keyboards connected later take the
                // LEDs from the seat (`udev/input.rs`).
                lock_num_lock(&keyboard);
            }
        }
        seat.add_pointer();

        let (socket_name, client_cleanup) = Self::init_wayland_listener(display, event_loop);
        let cursor_theme = crate::cursor::CursorTheme::load(&config.cursor, cursor_loaded.clone());
        let loop_signal = event_loop.get_signal();

        Self {
            clock,
            socket_name,
            ipc_socket: None,
            ipc_events: Default::default(),
            display_handle: dh,
            loop_signal,
            loop_handle,
            wake,
            killed_clients: crate::force_close::KilledClients::new(client_cleanup),
            suspend_timer: Default::default(),
            cursor_loaded,
            config,
            protocols: Protocols {
                compositor: compositor_state,
                xdg_shell: xdg_shell_state,
                layer_shell: layer_shell_state,
                shm: shm_state,
                output_manager: output_manager_state,
                seat: seat_state,
                data_device: data_device_state,
                primary_selection: primary_selection_state,
                xdg_decoration: xdg_decoration_state,
                kde_decoration: kde_decoration_state,
                xdg_activation: xdg_activation_state,
                cursor_shape: cursor_shape_state,
                dmabuf: dmabuf_state,
                session_lock: session_lock_state,
                syncobj: None,
            },
            windows: Windows::default(),
            input: InputState::default(),
            capture: Default::default(),
            capture_indicator: Default::default(),
            screencast: Default::default(),
            share_picker: Default::default(),
            color_pick: Default::default(),
            app_shortcuts: Default::default(),
            capture_permissions: Default::default(),
            quit_dialog: Default::default(),
            outputs: Default::default(),
            xwayland: crate::xwayland::XwaylandState::new(xwayland_shell_state),
            pending_startup: Vec::new(),
            pending_command: None,
            startup_waits: 0,
            children: Vec::new(),
            quit_with: crate::spawn::QuitWith::Nothing,
            shell: "/bin/sh".into(),
            missing_programs: Default::default(),
            tool_configs_dir: Default::default(),
            notifier: Default::default(),
            tray: Default::default(),
            snap_preview: None,
            snap_preview_buffer: SolidColorBuffer::default(),
            config_path: None,
            config_error: None,
            config_reload_pending: false,
            config_reload_loud: false,
            config_watch: None,
            frames_drawn: 0,
            early_uploads: 0,
            housekeeping: false,
            input_activity: false,
            capture_due: false,
            deferred_redraws: None,
            deferred_redraw_idles: 0,
            hidden_frame_timer: false,
            hidden_frames_dirty: false,
            pointer_focus_stale: false,
            panel_over_pointer: false,
            last_focused: None,
            commit_pacing: Default::default(),
            toplevel_management: Default::default(),
            workspaces: Default::default(),
            ext_workspaces: Default::default(),
            session_management: Default::default(),
            toplevel_drags: Default::default(),
            blur: Default::default(),
            animations: Default::default(),
            workspace_slide: None,
            shake_cursor: Default::default(),
            cursor_theme,
            slide_pool: Default::default(),
            frame_stats: HashMap::new(),
            settling_since: None,
            capture_stats: Default::default(),
            upload_stats: Default::default(),
            copy_stats: Default::default(),
            loop_stats: Default::default(),
            space: Space::default(),
            popups,
            session_lock: SessionLock::default(),
            globals,
            idle_inhibitors: IdleInhibitors::default(),
            switcher_view: Default::default(),
            shortcuts_view: Default::default(),
            overview: Default::default(),
            seat,
            cursor_status: CursorImageStatus::default_named(),
            cursor_hide: Default::default(),
            dnd_icon: None,
            dnd_serial: None,
            dnd_source: None,
            window_menu: None,
            backend: None,
        }
    }

    #[expect(
        clippy::expect_used,
        reason = "startup: nothing to run without it, no session to lose yet"
    )]
    fn init_wayland_listener(
        display: Display<Pila>,
        event_loop: &mut EventLoop<'static, Pila>,
    ) -> (OsString, smithay::reexports::calloop::ping::Ping) {
        // Picks the next free wayland-N name in $XDG_RUNTIME_DIR (not
        // wayland-0, which clients without WAYLAND_DISPLAY would take).
        let listening_socket =
            smithay::reexports::wayland_server::ListeningSocket::bind_auto("wayland", 1..33)
                .expect("failed to create Wayland socket");
        let socket_name = listening_socket
            .socket_name()
            .expect("an auto-bound socket has a name")
            .to_os_string();
        info!(socket = ?socket_name, "listening for Wayland clients");

        // Pila's own source rather than Smithay's, which would try again
        // without pause when out of file descriptors: `accept::Spare`.
        let mut spare = crate::accept::Spare::new("a Wayland client");
        let loop_handle = event_loop.handle();
        loop_handle
            .insert_source(
                Generic::new(listening_socket, Interest::READ, Mode::Level),
                move |_, socket, state| {
                    loop {
                        let client_stream = match socket.accept() {
                            Ok(Some(stream)) => stream,
                            Ok(None) => break,
                            Err(err) => {
                                if spare.failed(&err, || socket.accept().map(|s| s.is_some())) {
                                    continue;
                                }
                                break;
                            }
                        };
                        let client_state = Arc::new(ClientState::for_stream(&client_stream));
                        if let Err(err) = state
                            .display_handle
                            .insert_client(client_stream, client_state)
                        {
                            warn!(?err, "failed to insert client");
                        }
                    }
                    Ok(PostAction::Continue)
                },
            )
            .expect("failed to init the Wayland listening source");

        // Shared with the source that finishes killed clients
        // (`force_close::KilledClients`).
        let display = SharedDisplay(Rc::new(RefCell::new(display)));
        let (cleanup, cleanup_source) =
            smithay::reexports::calloop::ping::make_ping().expect("failed to create a ping");
        let for_cleanup = display.0.clone();
        loop_handle
            .insert_source(cleanup_source, move |_, _, state| {
                crate::force_close::finish_killed_clients(&for_cleanup, state);
            })
            .expect("failed to insert the client cleanup source");
        loop_handle
            .insert_source(
                Generic::new(display, Interest::READ, Mode::Level),
                |_, display, state| {
                    dispatch_clients(&display.as_ref().0, state);
                    Ok(PostAction::Continue)
                },
            )
            .expect("failed to init the Wayland display source");

        (socket_name, cleanup)
    }

    // ---------------------------------------------------------------------
    // Lookups
    // ---------------------------------------------------------------------

    /// Find a window (mapped or not) by its toplevel surface.
    pub fn window_for_surface(&self, surface: &WlSurface) -> Option<Window> {
        self.space
            .elements()
            .chain(self.windows.unmapped.iter())
            .chain(self.off_space_windows())
            .find(|w| w.wl_surface().is_some_and(|s| *s == *surface))
            .cloned()
    }

    /// The window with keyboard focus. While a menu is open the focus is on
    /// the popup, so this resolves it to the popup's parent window.
    pub fn focused_window(&self) -> Option<Window> {
        let focus = self.keyboard_focus()?;
        let focus = self.popup_root(&focus).unwrap_or(focus);
        self.space
            .elements()
            .find(|w| w.wl_surface().is_some_and(|s| *s == focus))
            .cloned()
    }

    /// The surface with keyboard focus (an X11 window's Wayland surface for
    /// X11 focus), if any.
    pub fn keyboard_focus(&self) -> Option<WlSurface> {
        self.seat.get_keyboard()?.current_focus()?.surface()
    }

    /// The toplevel surface a popup belongs to, if `surface` is a popup.
    pub fn popup_root(&self, surface: &WlSurface) -> Option<WlSurface> {
        let popup = self.popups.find_popup(surface)?;
        find_popup_root_surface(&popup).ok()
    }

    /// The surface `surface` is part of at the top: its root (a subsurface's
    /// parent's, and so on), and a popup's window or layer surface.
    pub(crate) fn owner_surface(&self, surface: &WlSurface) -> WlSurface {
        let root = crate::redraw::root_surface(surface);
        self.popup_root(&root).unwrap_or(root)
    }

    /// The window `surface` is part of: itself, a subsurface or a popup of it.
    pub(crate) fn window_of_surface(&self, surface: &WlSurface) -> Option<Window> {
        self.window_for_surface(&self.owner_surface(surface))
    }

    /// The output a client's `wl_output` names, if it's in use: a client may
    /// still hold the `wl_output` of one that was disabled (its `Output` is
    /// kept, so the head stays listed) or unplugged.
    pub fn live_output(&self, resource: &WlOutput) -> Option<Output> {
        Output::from_resource(resource).filter(|output| self.space.outputs().any(|o| o == output))
    }

    /// The output under `pos`, or the first output.
    pub fn output_at(&self, pos: Point<f64, Logical>) -> Option<Output> {
        self.space
            .output_under(pos)
            .next()
            .or_else(|| self.space.outputs().next())
            .cloned()
    }

    /// The output named `name`, or the first output (without a name, or
    /// once it's gone), and its geometry: where a panel shows.
    pub fn output_named_or_first(
        &self,
        name: Option<&str>,
    ) -> Option<(Output, Rectangle<i32, Logical>)> {
        let output = name
            .and_then(|name| self.space.outputs().find(|o| o.name() == name))
            .or_else(|| self.space.outputs().next())?
            .clone();
        let area = self.space.output_geometry(&output)?;
        Some((output, area))
    }

    /// Geometry of the output under `pos`, or the first output.
    pub fn output_geometry_at(&self, pos: Point<f64, Logical>) -> Option<Rectangle<i32, Logical>> {
        self.space.output_geometry(&self.output_at(pos)?)
    }

    /// The part of the output under `pos` that panels (layer surfaces with an
    /// exclusive zone) leave for windows, in global coordinates.
    pub fn usable_geometry_at(&self, pos: Point<f64, Logical>) -> Option<Rectangle<i32, Logical>> {
        self.output_area(&self.output_at(pos)?, true)
    }

    /// All of `output`, or only the `usable` part (see `usable_geometry_at`).
    pub fn output_area(&self, output: &Output, usable: bool) -> Option<Rectangle<i32, Logical>> {
        let output_geo = self.space.output_geometry(output)?;
        if !usable {
            return Some(output_geo);
        }
        let zone = layer_map_for_output(output).non_exclusive_zone();
        Some(Rectangle::new(output_geo.loc + zone.loc, zone.size))
    }

    /// An output goes (unplugged, disabled), in the order it must: its
    /// global retired, then off the `Space`, then what was on it moved
    /// (`output_removed`).
    pub fn retire_output(
        &mut self,
        output: &Output,
        global: smithay::reexports::wayland_server::backend::GlobalId,
    ) {
        retire_global(&self.display_handle, &self.loop_handle, global);
        self.space.unmap_output(output);
        self.output_removed(output);
    }

    /// An output went away (already unmapped from the space): close its
    /// panels so their clients can recreate them elsewhere, drop its lock
    /// surface, and bring windows and the pointer back onto the remaining
    /// outputs.
    pub fn output_removed(&mut self, output: &Output) {
        self.stop_captures_of(output);
        self.fail_screencopies_of(output);
        self.gamma_output_removed(output);
        self.output_power_removed(output);
        self.blur.forget_output(&output.name());
        self.drop_thumbnails_gone();
        let layers: Vec<_> = layer_map_for_output(output).layers().cloned().collect();
        for layer in layers {
            layer.layer_surface().send_close();
        }
        self.drop_lock_surface(output);
        self.drop_ripple_on(output);
        self.share_picker_output_removed(output);
        self.close_window_menu();

        if let Some(pointer) = self.seat.get_pointer() {
            let pos = pointer.current_location();
            if self.space.output_under(pos).next().is_none() {
                // The pointer jumps: a window's move or resize would take the
                // jump for a drag (a resize hundreds of pixels wide). It ends
                // where the window is, which goes onto an output below.
                self.end_move_or_resize();
                if let Some(geo) = self.output_geometry_at(pos) {
                    pointer.set_location((geo.loc + geo.size.downscale(2).to_point()).to_f64());
                }
            }
        }
        // Noted, to go back if it comes again (`windows_return.rs`).
        self.note_windows_leaving(output);
        self.fixup_windows();
        // `set_location` moves the pointer, not its focus: that would stay on
        // what was under it on the gone output (while locked, a lock surface
        // just dropped), and the next click would go there.
        self.refresh_pointer_focus();
        self.confirm_lock_if_nothing_shown();
    }

    /// Shift the outputs, all together, so that the layout starts at 0,0
    /// (its leftmost and topmost edges), whatever places `[[output]]` or an
    /// output tool gave them, which are relative: X's screen starts at 0,0,
    /// and an X11 window on an output left of it or above it would get no
    /// clicks. Clients (output tools, Xwayland) are told the shifted places;
    /// `follow_outputs`, next, moves the windows and the pointer with them.
    fn start_layout_at_origin(&mut self) {
        let outputs: Vec<(Output, Point<i32, Logical>)> = self
            .space
            .outputs()
            .filter_map(|o| Some((o.clone(), self.space.output_geometry(o)?.loc)))
            .collect();
        let (Some(x), Some(y)) = (
            outputs.iter().map(|(_, loc)| loc.x).min(),
            outputs.iter().map(|(_, loc)| loc.y).min(),
        ) else {
            return;
        };
        let origin = Point::from((x, y));
        if origin == Point::from((0, 0)) {
            return;
        }
        debug!(?origin, "outputs shifted for the layout to start at 0,0");
        // Those off move along: one turned on again with no place given
        // (`wlr-randr --on`) takes the one it had among the others, not the
        // place another has now.
        let off = self
            .backend
            .as_ref()
            .map(Backend::outputs)
            .unwrap_or_default();
        for output in off {
            if self.space.output_geometry(&output).is_none() {
                let loc = output.current_location();
                output.change_current_state(None, None, None, Some(loc - origin));
            }
        }
        for (output, loc) in outputs {
            output.change_current_state(None, None, None, Some(loc - origin));
            self.space.map_output(&output, loc - origin);
        }
        self.queue_redraw();
    }

    /// Move windows along with an output that moved (`follow_outputs`), and
    /// those that aren't on any output anymore, or were mostly on
    /// one that just went (`windows_return::just_left`), onto the pointer's
    /// output (centered), including where they return to after maximize or
    /// fullscreen, then refit maximized and fullscreen windows.
    pub fn fixup_windows(&mut self) {
        self.start_layout_at_origin();
        // Those on an output that moved move with it.
        self.follow_outputs();
        let pointer = self.pointer_location();
        let on_an_output = crate::windows_return::on_an_output;
        // No output left: nothing to move windows onto.
        let area = self.usable_geometry_at(pointer);
        let windows: Vec<Window> = self.space.elements().cloned().collect();
        for window in windows {
            let Some(area) = area else {
                break;
            };
            let bar = decoration::layout_offset(&window, false);
            if let Some(geo) = self.space.element_geometry(&window) {
                if !on_an_output(&self.space, geo) || crate::windows_return::just_left(&window) {
                    let loc = centered_location(area, geo.size, bar);
                    debug!(?loc, "moving window off a removed output");
                    self.map_window(window.clone(), loc, false);
                    self.keep_transients_above(&window);
                    self.x11_window_moved(&window);
                }
            }
            let recenter = |rect: &mut Rectangle<i32, Logical>| {
                if !on_an_output(&self.space, *rect) {
                    rect.loc = centered_location(area, rect.size, bar);
                }
            };
            map_restore_geometry(&window, recenter);
            crate::snap::map_snap_restore_geometry(&window, recenter);
        }
        self.refit_to_usable_area();
        // Where those that left an output went (`windows_return.rs`): once
        // put, a later fixup leaves them be.
        self.note_windows_placed();
        // What's kept on top depends on the outputs: an active fullscreen
        // window goes above those of its own output only while it has one
        // (`kept_on_top`).
        self.keep_on_top();
    }

    /// The usable area (minus panels) of the output a window is mostly on.
    pub fn usable_area_for(&self, window: &Window) -> Option<Rectangle<i32, Logical>> {
        self.output_geometry_for_window(window, true)
    }

    /// Where a window is: its place in the `Space`, or for one off it
    /// (another workspace, minimized) where it comes back to. `None` for an
    /// unmapped window.
    pub fn window_location(&self, window: &Window) -> Option<Point<i32, Logical>> {
        self.space.element_location(window).or_else(|| {
            self.off_space_windows()
                .any(|w| w == window)
                .then(|| crate::workspaces::space_location(window))
        })
    }

    // ---------------------------------------------------------------------
    // Window management
    // ---------------------------------------------------------------------

    /// Give keyboard focus to `window` and raise it, or clear focus. While a
    /// layer surface holds exclusive focus (`exclusive_layer`), the window is
    /// only raised and the keyboard stays with the layer surface.
    pub fn focus_window(&mut self, window: Option<Window>, serial: Serial) {
        if self.is_locked() {
            self.focus_lock_surface(serial);
            return;
        }
        // A popup grab ignores focus changes, so close the menu first.
        self.dismiss_popup_grab();
        let exclusive = self
            .exclusive_layer()
            .map(|l| KeyboardFocus::from(l.wl_surface().clone()));
        match window {
            Some(window) => {
                let window = self.focus_redirect(window);
                // Raised only: the keyboard stays where it was, and so
                // does the active window (`raise_family` would make this
                // one the active window).
                if crate::xwayland::takes_no_input(&window) {
                    let family = self.transient_family(&window);
                    self.raise_in_order(&family);
                    self.keep_on_top();
                    return;
                }
                self.touch_focus_history(&window);
                self.remember_parent(&window);
                self.raise_family(&window);
                self.ping_window(&window);
                let target = focus_target(&window);
                self.set_keyboard_focus(exclusive.or(target), serial);
            }
            None => {
                for w in self.space.elements() {
                    w.set_activated(false);
                }
                // No active fullscreen window above those kept on top now.
                self.keep_on_top();
                self.set_keyboard_focus(exclusive, serial);
            }
        }
        for w in self.space.elements() {
            if let Some(toplevel) = w.toplevel() {
                toplevel.send_pending_configure();
            }
        }
    }

    /// Whether the keyboard's grab is a menu's. It may be an input method's
    /// instead (`input_method.rs`), which isn't Pila's to end.
    pub fn keyboard_popup_grab(&self) -> bool {
        self.seat.get_keyboard().is_some_and(|keyboard| {
            keyboard
                .with_grab(|_, grab| {
                    grab.downcast_ref::<smithay::desktop::PopupKeyboardGrab<Pila>>()
                        .is_some()
                })
                .unwrap_or(false)
        })
    }

    /// Whether the pointer's grab is a menu's.
    pub fn pointer_popup_grab(&self) -> bool {
        self.seat.get_pointer().is_some_and(|pointer| {
            pointer
                .with_grab(|_, grab| {
                    grab.downcast_ref::<crate::grabs::MenuPointerGrab>()
                        .is_some()
                })
                .unwrap_or(false)
        })
    }

    /// If a menu holds a popup grab, dismiss its popups and release the
    /// keyboard's and the pointer's grabs. A menu opened while an input method held the
    /// keyboard has the pointer only (`handlers/xdg_shell.rs`).
    pub fn dismiss_popup_grab(&mut self) {
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };
        let keyboard_grab = self.keyboard_popup_grab();
        let pointer_grab = self.pointer_popup_grab();
        // A pointer-only menu may be another surface's than the keyboard's (a
        // panel's, while the keyboard is on a window): its grab knows its
        // popups, and the focused surface's aren't its.
        let pointer_only = self
            .input
            .menu_grab
            .as_ref()
            .is_some_and(|m| m.pointer_only);
        if pointer_only && pointer_grab {
            if let Some(mut menu) = self.input.menu_grab.take().filter(|m| !m.grab.has_ended()) {
                menu.grab.ungrab(PopupUngrabStrategy::All);
                // Ended now, as below, not at the next pointer event.
                self.end_finished_popup_grab();
                return;
            }
        }
        if !keyboard_grab && !pointer_grab {
            return;
        }
        // A dead focus (its window was just destroyed) has no popups left to
        // close. The input method's candidate window isn't a menu.
        if let Some(focus) = self.keyboard_focus().filter(|f| f.is_alive()) {
            let root = self.popup_root(&focus).unwrap_or(focus);
            for (popup, _) in PopupManager::popups_for_surface(&root) {
                if matches!(popup, PopupKind::Xdg(_)) {
                    let _ = PopupManager::dismiss_popup(&root, &popup);
                }
            }
        }
        if keyboard_grab {
            keyboard.unset_grab(self);
        }
        // The pointer's grab too, which would end only once the app
        // destroyed its menus (one slow to, or that never does, kept it with
        // no menu left, and the next click went to it).
        if let Some(mut menu) = self.input.menu_grab.take() {
            if !menu.grab.has_ended() {
                menu.grab.ungrab(PopupUngrabStrategy::All);
            }
        }
        if pointer_grab {
            self.end_finished_popup_grab();
        }
    }

    /// After a popup went away: if that ended a menu's grab (none of its
    /// popups is left), release it now. Smithay ends a popup grab only at the
    /// next input event, and spends that event on it: the motion that ends
    /// the pointer grab doesn't move the pointer, so the next click lands
    /// where the menu was. The keyboard goes back to a window if the menu had
    /// it (a dock's menu that minimized the focused window: the next one).
    /// That isn't the user leaving the menu's app: the click on its item
    /// still opens a popover of a panel's (`InputState::keyboard_moved`).
    pub fn end_finished_popup_grab(&mut self) {
        let menu_had_keyboard = self.keyboard_popup_grab();
        let moved = self.input.keyboard_moved;
        self.release_finished_popup_grab();
        if menu_had_keyboard && !self.keyboard_popup_grab() {
            self.input.keyboard_moved = moved;
        }
    }

    fn release_finished_popup_grab(&mut self) {
        if self.is_locked() {
            return;
        }
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        if self.pointer_popup_grab() {
            // The grab sees its popups gone after the manager's cleanup;
            // then a motion where the pointer is: the grab passes it on if a
            // menu is still open (a submenu went away), and ends itself if
            // not.
            self.popups.cleanup();
            self.refresh_pointer_focus();
            if pointer.is_grabbed() {
                return;
            }
            // It restored the focus it had when the grab started.
            self.refresh_pointer_focus();
        } else if pointer.is_grabbed() {
            // Another grab (a move): not a menu's.
            return;
        }
        // The pointer's menu grab is over (here, or by a click outside it):
        // the keyboard's too, which Smithay would only end at the next key.
        if let Some(menu) = &mut self.input.menu_grab {
            menu.pointer_only = false;
        }
        if self.keyboard_popup_grab() {
            if let Some(keyboard) = self.seat.get_keyboard() {
                keyboard.unset_grab(self);
            }
        }
        // The keyboard goes back to a window when it's on nothing, or on a
        // panel or dock that takes none (or a menu of one): Smithay gives it
        // back to the menu's parent, right for a window only, and only when
        // the menu's keyboard grab ends with it. If that grab was gone first
        // (an input method took the keyboard from the menu, then let it go),
        // the keyboard is still on the menu: back to its window, or to a
        // window if the menu is gone from it.
        let Some(focus) = self.keyboard_focus().filter(|focus| focus.is_alive()) else {
            return self.focus_recent_window();
        };
        let root = self.popup_root(&focus).unwrap_or_else(|| focus.clone());
        if let Some((_, layer)) = self.layer_for_surface(&root) {
            let takes_none = layer.cached_state().keyboard_interactivity
                == smithay::wayland::shell::wlr_layer::KeyboardInteractivity::None;
            if takes_none {
                self.focus_recent_window();
            }
        } else if self.window_for_surface(&root).is_none() {
            self.focus_recent_window();
        } else if root != focus {
            let serial = smithay::utils::SERIAL_COUNTER.next_serial();
            self.set_keyboard_focus(Some(root.into()), serial);
        }
    }

    pub fn close_focused(&mut self) {
        if let Some(window) = self.focused_window() {
            self.request_close(&window);
        }
    }

    /// Whether a window is being moved or resized: a second request (an
    /// app asking twice, as Steam does) is that one, not a new grab, whose
    /// start would end the first and tell the client it's not resizing.
    fn moving_or_resizing(&self) -> bool {
        self.seat.get_pointer().is_some_and(|pointer| {
            pointer
                .with_grab(|_, grab| {
                    grab.downcast_ref::<crate::grabs::MoveSurfaceGrab>()
                        .is_some()
                        || grab
                            .downcast_ref::<crate::grabs::ResizeSurfaceGrab>()
                            .is_some()
                })
                .unwrap_or(false)
        })
    }

    /// End a window's move or resize, if one is under way, where the window
    /// is: the outputs changed under it, and the pointer's next place would
    /// be taken for a drag.
    pub(crate) fn end_move_or_resize(&mut self) {
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        if self.moving_or_resizing() {
            let time = smithay::backend::input::InputTime::now();
            pointer.unset_grab(self, smithay::utils::SERIAL_COUNTER.next_serial(), time);
        }
    }

    pub fn begin_move(
        &mut self,
        window: Window,
        start_data: PointerGrabStartData<Self>,
        serial: Serial,
        start: MoveStart,
    ) {
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        if self.is_locked() || self.moving_or_resizing() {
            return;
        }

        // A maximized, fullscreen or snapped window stays as it is until the
        // pointer has really moved (a click on its title bar isn't a drag):
        // then the grab restores it under the cursor (`restore_for_drag`).
        let restore_on_drag = crate::snap::is_placed(&window);

        let Some(initial_window_location) = self.space.element_location(&window) else {
            return;
        };
        let origin = crate::grabs::move_grab::MoveOrigin {
            location: initial_window_location,
            fill: fill_state(&window),
            output: self.window_output(&window),
            restore: restore_geometry(&window),
            snapped: crate::snap::snapped_side(&window)
                .zip(crate::snap::snapped_from(&window))
                .or_else(|| crate::snap::snap_under_fullscreen(&window)),
        };
        let keeps_pointer = start == MoveStart::Client;
        let grab = MoveSurfaceGrab {
            start_data,
            window,
            initial_window_location,
            snap: None,
            moved: false,
            restore_on_drag,
            keeps_pointer,
            by_title_bar: start != MoveStart::Mod,
            origin,
            cancelled: false,
        };
        if keeps_pointer {
            pointer.set_grab(self, grab, serial, Focus::Keep);
            return;
        }
        pointer.set_grab(self, grab, serial, Focus::Clear);
        // After set_grab: clearing the focus resets the cursor to the default.
        self.set_cursor(CursorImageStatus::Named(CursorIcon::Grabbing));
    }

    /// A move grab of a maximized, fullscreen or snapped window, once the
    /// pointer has moved from `pressed` to `at`: back to its old size under
    /// the cursor.
    pub fn restore_for_drag(
        &mut self,
        window: &Window,
        pressed: Point<f64, Logical>,
        at: Point<f64, Logical>,
    ) {
        if is_filled(window) {
            let width = restore_geometry(window)
                .map(|r| r.size.w)
                .unwrap_or(window.geometry().size.w);
            // Dragged out, it floats: not snapped again to the side it had
            // before fullscreen (`snap_after_fullscreen`).
            self.forget_snap_under_fullscreen(window);
            // It follows the pointer at once, no animation in the way.
            self.without_geometry_animation(|state| state.set_fill_state(window, false, false));
            // Keep the grab point on the title bar if pila draws one,
            // otherwise near the top of the client's own (or of a window a
            // rule draws without one).
            let y_offset = if decoration::layout_offset(window, false) > 0 {
                -decoration::TITLE_BAR_HEIGHT / 2
            } else {
                CASCADE_STEP / 2
            };
            let loc = Point::from((at.x as i32 - width / 2, at.y as i32 - y_offset));
            let focused = self.focused_window().as_ref() == Some(window);
            self.map_window(window.clone(), loc, focused);
            self.keep_transients_above(window);
            self.x11_window_moved(window);
        } else if let Some(before) = crate::snap::snapped_from(window) {
            let x = at.x as i32 - before.size.w / 2;
            // Down as far as the pointer went since the press: it keeps its
            // place on the title bar (a client's own drag starts late).
            let y = self.space.element_location(window).map_or(0, |l| l.y)
                + (at.y - pressed.y).round() as i32;
            self.unsnap_window(window, Some((x, y).into()));
        }
    }

    pub fn begin_resize(
        &mut self,
        window: Window,
        edges: ResizeEdge,
        start_data: PointerGrabStartData<Self>,
        serial: Serial,
    ) {
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        if is_filled(&window) || self.is_locked() || self.moving_or_resizing() {
            return;
        }
        let Some(location) = self.space.element_location(&window) else {
            return;
        };
        if let Some(toplevel) = window.toplevel() {
            toplevel.with_pending_state(|state| {
                state.states.set(xdg_toplevel::State::Resizing);
            });
            toplevel.send_pending_configure();
        } else if window.x11_surface().is_none() {
            return;
        }

        let rect = Rectangle::new(location, window.geometry().size);
        let snapped = self.snapped(&window);
        let grab = ResizeSurfaceGrab::start(start_data, window, edges, rect, snapped);
        pointer.set_grab(self, grab, serial, Focus::Clear);
        // After set_grab: clearing the focus resets the cursor to the default.
        self.set_cursor(CursorImageStatus::Named(edges.cursor_icon()));
    }

    /// The `[[output]]` section for the output called `name`, under that
    /// name whatever the section says (what's keyed on it, like
    /// `Outputs::overrides`, goes by the output's name).
    pub fn output_section(&self, name: &str) -> Option<crate::config::OutputConfig> {
        let section = self.config.output(name, self.outputs.monitors.get(name))?;
        let mut section = section.clone();
        section.name = name.to_string();
        Some(section)
    }

    /// The `[[output]]` section for `name` (else none of its fields set),
    /// with what a display tool set at runtime on top
    /// (`Outputs::overrides`), and the built-in screen off while a laptop's
    /// lid is closed with a monitor on (`Pila::lid_rule`).
    pub fn effective_output_config(&self, name: &str) -> crate::config::OutputConfig {
        let mut config = self.configured_output_config(name);
        self.lid_rule(name, &mut config);
        config
    }

    /// `effective_output_config` but the lid.
    pub(crate) fn configured_output_config(&self, name: &str) -> crate::config::OutputConfig {
        let file = self
            .output_section(name)
            .unwrap_or_else(|| crate::config::OutputConfig::named(name));
        match self.outputs.overrides.get(name) {
            Some(over) => file.overridden_by(over),
            None => file,
        }
    }

    /// Housekeeping after `output` was drawn, for any backend: what
    /// concerns that output now, the rest once per event-loop iteration
    /// however many outputs were drawn (`after_frames`).
    pub fn post_render(&mut self, output: &Output) {
        // A frame for the profiler (`profile-with-tracy`): one per output drawn.
        profiling::finish_frame!();
        self.update_surface_scales(output);
        layer_map_for_output(output).cleanup();
        self.signal_barriers_on(output);
        self.capture_due = true;
        self.frames_drawn += 1;
    }

    /// Called after every event-loop iteration (`main.rs`), once all the
    /// outputs due were drawn: dead windows and popups, taskbar listeners,
    /// IPC events, idle inhibitors and animations, if an output was drawn or
    /// clients or input were handled (`housekeeping`); captures and
    /// screencopies if an output was drawn or one may have something new
    /// without (`capture_due`). Session saves and keyboard layout events every
    /// iteration.
    #[profiling::function]
    pub fn after_frames(&mut self) {
        let started = std::time::Instant::now();
        let (housekeeping, captures) = self.after_frames_work();
        // A capture prompt whose program gave up its requests and then left:
        // that disconnect cancels nothing, so nothing else closes it. After
        // the commits applied above, one of which can kill a client.
        self.defer_redraws(Self::close_abandoned_capture_prompt);
        // Every iteration, after the commits applied above: a window opened,
        // closed or raised under a pointer that doesn't move tells the apps
        // at once, not at the next motion (`pointer_focus.rs`).
        self.panel_over_pointer_changed();
        if self.pointer_focus_stale {
            self.defer_redraws(Self::refresh_stale_pointer_focus);
        }
        let cpu = started.elapsed().saturating_sub(captures);
        self.record_loop(housekeeping, cpu);
    }

    /// `after_frames`' work: whether it did all of it (the housekeeping),
    /// and the time the captures took (counted apart, `record_capture`).
    fn after_frames_work(&mut self) -> (bool, std::time::Duration) {
        // Once per iteration: each call re-arms every idle notification's
        // timer, and a 1000 Hz mouse brings an event a millisecond.
        if std::mem::take(&mut self.input_activity) {
            self.notify_activity();
        }
        // Every iteration: a window can close before its last move is drawn.
        self.refresh_sessions();
        // A layout can change with no frame to draw (an xkb option's keys).
        self.send_keyboard_events();
        // So can the window switch end (its window was already in front).
        self.send_switch_events();
        // And a capture start or end (a screenshot: one frame, then gone).
        // Its light's redraws held back, as everything this asks for
        // (`defer_redraws`).
        self.defer_redraws(Self::update_capture_indicator);
        // The cheatsheet's content, once it can be drawn: an output or the
        // fonts can come after it's shown (a reload asks for it itself).
        if self.shortcuts_need_content() {
            self.draw_shortcuts_text();
        }
        // Its icon's redraw held back too (`end_dnd` asks for one).
        self.defer_redraws(Self::cancel_orphaned_drag);
        let capture_due = std::mem::take(&mut self.capture_due);
        // Its window's state can change by any path, seen or not.
        self.defer_redraws(Self::refresh_window_menu);
        if !std::mem::take(&mut self.housekeeping) && !capture_due {
            // A change no frame follows (every monitor turned off).
            self.send_ipc_events_due();
            return (false, std::time::Duration::ZERO);
        }
        self.apply_unblocked_commits();
        // After the frames that say which windows were drawn.
        self.update_suspensions();
        let mut captures = std::time::Duration::ZERO;
        // What a capture shows changes with a frame, or with a commit that
        // shows on no output (a hidden window's), and a capture client may
        // ask for a frame: not with every client dispatch.
        if capture_due
            && (self.capture.has_work() || self.screencast.streaming() || self.share_picker_open())
        {
            let started = std::time::Instant::now();
            // One scene for every capture of this pass, built at the first.
            let mut input = None;
            self.process_captures(&mut input);
            self.process_screencopies(&mut input);
            self.process_screencasts(&mut input);
            self.defer_redraws(|state| state.update_share_previews(&mut input));
            self.capture.trim_textures(self.screencast.active());
            captures = started.elapsed();
        }
        // The space knows which outputs each window is on only after its
        // refresh, so that comes before the taskbar listeners are updated.
        self.space.refresh();
        self.refresh_toplevels();
        self.send_ipc_events();
        self.update_idle_inhibit();
        self.popups.cleanup();
        self.step_animations();
        self.overview_laid_out();
        self.schedule_hidden_frames();
        self.prepare_slide_textures();
        (true, captures)
    }

    /// Show a compositor-chosen cursor, e.g. during a move/resize grab. The
    /// grabs reset it to the default when they end; the client under the
    /// pointer then sets its own on re-enter.
    pub fn set_cursor(&mut self, status: CursorImageStatus) {
        let seat = self.seat.clone();
        self.cursor_image(&seat, status);
    }

    // ---------------------------------------------------------------------
    // Actions
    // ---------------------------------------------------------------------

    pub fn run_action(&mut self, action: Action, serial: Serial) {
        // Locked, only what gets past nothing (`runs_while_locked`), a VT
        // switch (the other VT has its own login) and, in debug builds, Quit
        // (or ConfirmQuit, which can't ask then) to escape a nested session.
        // Bindings, gestures and `pila msg` refuse the rest before getting
        // here too.
        let allowed = action.runs_while_locked()
            || matches!(action, Action::ChangeVt(_))
            || (cfg!(debug_assertions) && action.quits());
        if self.is_locked() && !allowed {
            debug!(?action, "refused while locked");
            return;
        }
        if !action.keeps_overview() {
            self.close_overview();
        }
        match action {
            Action::Spawn(command) => self.spawn(&command),
            Action::Terminal => {
                if let Some(terminal) = self.config.terminal_command() {
                    self.spawn(&terminal);
                }
            }
            Action::Launcher => {
                if let Some(launcher) = self.config.launcher.clone() {
                    self.spawn(&launcher);
                }
            }
            Action::CloseFocused => self.close_focused(),
            Action::ForceClose => {
                if let Some(window) = self.focused_window() {
                    self.force_close_window(&window);
                }
            }
            Action::WindowMenu => self.open_focused_window_menu(serial),
            Action::CycleFocus => self.cycle_focus(true, serial),
            Action::CycleFocusBack => self.cycle_focus(false, serial),
            Action::Minimize => {
                if let Some(window) = self.focused_window() {
                    self.minimize_window(&window);
                }
            }
            Action::Snap(side) => {
                if let Some(window) = self.focused_window() {
                    self.snap_window(&window, side);
                }
            }
            Action::ToggleAlwaysOnTop => {
                if let Some(window) = self.focused_window() {
                    self.toggle_always_on_top(&window);
                }
            }
            Action::ToggleAllWorkspaces => {
                if let Some(window) = self.focused_window() {
                    self.toggle_all_workspaces(&window);
                }
            }
            Action::ShowDesktop => self.show_desktop(),
            Action::ShowShortcuts => self.toggle_shortcuts(),
            Action::ReloadConfig => self.reload_config(true),
            Action::ToggleShortcutsInhibit => self.toggle_shortcuts_inhibit(),
            Action::Overview(what) => self.overview_action(what),
            Action::FocusOutput(target) => self.focus_output(target),
            Action::MoveToOutput(target) => self.move_focused_to_output(target),
            Action::SwitchLayout(target) => self.switch_layout(target),
            Action::PowerOffMonitors => self.power_off_monitors(),
            Action::PowerOnMonitors => self.power_on_monitors(),
            Action::SnapToward(dir) => {
                if let Some(window) = self.focused_window() {
                    self.snap_toward(&window, dir);
                }
            }
            // The focused window's size, else the window minimized last.
            Action::Restore => {
                let focused = self.focused_window();
                let restored = focused
                    .as_ref()
                    .is_some_and(|window| self.restore_window_size(window));
                // Nothing over a fullscreen window (a game).
                let fullscreen = focused.is_some_and(|window| fill_state(&window).1);
                if !restored && !fullscreen {
                    self.restore_last_minimized();
                }
            }
            Action::MoveWindow(x, y) => {
                if let Some(window) = self.focused_window() {
                    self.move_window_by(&window, (x, y).into());
                }
            }
            Action::ResizeWindow(w, h) => {
                if let Some(window) = self.focused_window() {
                    self.resize_window_by(&window, (w, h));
                }
            }
            Action::Center => {
                if let Some(window) = self.focused_window() {
                    self.center_window(&window);
                }
            }
            Action::ToggleMaximize => {
                if let Some(window) = self.focused_window() {
                    let (maximized, fullscreen) = fill_state(&window);
                    self.set_fill_state(&window, !maximized, fullscreen);
                }
            }
            Action::ToggleFullscreen => {
                if let Some(window) = self.focused_window() {
                    let (maximized, fullscreen) = fill_state(&window);
                    self.set_fill_state(&window, maximized, !fullscreen);
                }
            }
            Action::Workspace(target) => self.go_to_workspace(target),
            Action::MoveToWorkspace(target, follow) => {
                self.move_focused_to_workspace(target, follow)
            }
            Action::Quit => {
                info!("quit requested");
                self.loop_signal.stop();
            }
            // Locked (debug builds alone get here), nothing can ask.
            Action::ConfirmQuit if self.is_locked() => {
                info!("quit requested while locked");
                self.loop_signal.stop();
            }
            Action::ConfirmQuit => self.ask_quit(),
            Action::ChangeVt(vt) => {
                if let Some(backend) = &mut self.backend {
                    backend.change_vt(vt);
                }
            }
        }
    }
}

/// The Wayland display, shared between its event source and the one that
/// finishes killed clients (`force_close::KilledClients`); its poll fd is
/// the former's.
struct SharedDisplay(Rc<RefCell<Display<Pila>>>);

impl std::os::fd::AsFd for SharedDisplay {
    fn as_fd(&self) -> std::os::fd::BorrowedFd<'_> {
        use std::os::fd::AsRawFd;
        let fd = self.0.borrow().as_fd().as_raw_fd();
        // SAFETY: the display, which owns the fd, lives as long as `self`
        // (it holds one of its references).
        unsafe { std::os::fd::BorrowedFd::borrow_raw(fd) }
    }
}

/// Read and handle the clients' requests.
fn dispatch_clients(display: &RefCell<Display<Pila>>, state: &mut Pila) {
    // Never reentered: its source and `finish_killed_clients`' are apart.
    let Ok(mut display) = display.try_borrow_mut() else {
        warn!("the clients' dispatch reentered; skipped");
        return;
    };
    if let Err(err) = display.dispatch_clients(state) {
        // Nothing works without it: out, with the usual cleanup.
        error!(?err, "can't talk to the clients; quitting");
        state.loop_signal.stop();
    }
    // What clients asked for redraws where it shows (`redraw.rs`); the rest
    // of what it changed is `after_frames`'.
    state.housekeeping = true;
}

/// Ask a window to close (xdg `close`, or `WM_DELETE_WINDOW` for X11).
pub fn close_window(window: &Window) {
    if let Some(toplevel) = window.toplevel() {
        toplevel.send_close();
    } else if let Some(x11) = window.x11_surface() {
        let _ = x11.close();
    }
}

impl Pila {
    /// Ask `window` to close, and its app whether it's still there: one
    /// that doesn't answer is marked not responding (`not_responding.rs`).
    pub fn request_close(&mut self, window: &Window) {
        close_window(window);
        self.ping_window(window);
    }
}

/// What to give keyboard focus to for `window`: its xdg toplevel surface, or
/// the X11 window (so Smithay also sets the X input focus).
pub(crate) fn focus_target(window: &Window) -> Option<KeyboardFocus> {
    if let Some(x11) = window.x11_surface() {
        return Some(x11.clone().into());
    }
    window
        .toplevel()
        .map(|toplevel| toplevel.wl_surface().clone().into())
}

/// Turn Num Lock on (`[keyboard] numlock`); whether it was off. The state
/// it starts from is the keyboard's own, layout included, so nothing else
/// changes. Neither clients nor the LEDs are told.
pub fn lock_num_lock(keyboard: &smithay::input::keyboard::KeyboardHandle<Pila>) -> bool {
    let mut mods = keyboard.modifier_state();
    if mods.num_lock {
        return false;
    }
    mods.num_lock = true;
    keyboard.set_modifier_state(mods);
    true
}

/// Whether a surface has a buffer attached, i.e. is mapped.
pub fn has_buffer(surface: &WlSurface) -> bool {
    with_renderer_surface_state(surface, |state| state.buffer().is_some()).unwrap_or(false)
}

/// Whether a surface had a buffer at its last commit (`commit_map_change`).
struct WasMapped(std::sync::atomic::AtomicBool);

/// What a commit did to a layer surface or popup (`commit_map_change`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MapChange {
    /// Its first buffer, or the first after being hidden.
    Mapped,
    /// A null buffer after a buffer. Smithay resets the role in that very
    /// commit, initial configure included, but the configure that maps it
    /// again must answer the client's next commit, its new initial one.
    Unmapped,
    Unchanged,
}

/// Called once per commit of a layer surface or popup.
pub fn commit_map_change(surface: &WlSurface) -> MapChange {
    let mapped = has_buffer(surface);
    let was = smithay::wayland::compositor::with_states(surface, |states| {
        states
            .data_map
            .get_or_insert_threadsafe(|| WasMapped(Default::default()))
            .0
            .swap(mapped, std::sync::atomic::Ordering::Relaxed)
    });
    match (was, mapped) {
        (false, true) => MapChange::Mapped,
        (true, false) => MapChange::Unmapped,
        _ => MapChange::Unchanged,
    }
}

/// The surface lost its role object (a destroyed popup): its next role
/// starts unmapped, and the null commit that usually follows the destroy
/// is no commit of a popup any more, so `commit_map_change` doesn't see it.
/// GTK 4 opens its next popover on the same surface, whose first commit
/// must not read as hiding a popup that was mapped.
pub fn forget_mapped(surface: &WlSurface) {
    smithay::wayland::compositor::with_states(surface, |states| {
        if let Some(was) = states.data_map.get::<WasMapped>() {
            was.0.store(false, std::sync::atomic::Ordering::Relaxed);
        }
    });
}
