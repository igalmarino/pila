//! pila: a stacking Wayland compositor built on Smithay. The library is
//! everything but the command line (`main.rs`): the compositor, and what the
//! fuzz targets (`fuzz/`) reach.
//!
//! Structure is based on Smithay's `smallvil` example (MIT licensed,
//! https://github.com/Smithay/smithay), extended with window placement,
//! focus management, keybindings, modifier-drag move/resize, and
//! maximize/fullscreen.
//!
//! Runs on a TTY (DRM/KMS + libinput, `udev/`), as a login session or by
//! hand, or nested as a window inside another Wayland or X11 session
//! (`winit.rs`).

// A panic ends the session (CLAUDE.md, "Panics end the session"): an
// `unwrap` or `expect` past startup is only for an invariant the code
// around it keeps, marked `#[expect(clippy::expect_used, reason = ...)]`.
// Tests may unwrap (`clippy.toml`).
#![warn(clippy::unwrap_used, clippy::expect_used)]

pub mod accept;
pub mod animation;
pub mod app_icons;
pub mod app_shortcuts;
pub mod backend;
pub mod bell;
pub mod block_out;
pub mod blur;
pub mod capture;
pub mod capture_indicator;
pub mod channel;
pub mod clients;
pub mod color_pick;
pub mod commit_pacing;
pub mod config;
pub mod config_reload;
pub mod copy_thread;
pub mod cursor;
pub mod cursor_hide;
pub mod debug_damage;
pub mod decoration;
pub mod desktop_entry;
pub mod edid;
pub mod ext_workspace;
pub mod fill;
pub mod focus;
pub mod force_close;
pub mod foreign_toplevel;
pub mod frame;
pub mod frame_stats;
pub mod gamma_control;
pub mod gestures;
pub mod grabs;
pub mod handlers;
pub mod headless;
pub mod hot_corner;
pub mod i18n;
pub mod idle;
pub mod input;
pub mod input_method;
pub mod introspect;
pub mod ipc;
pub mod ipc_client;
pub mod keyboard_layout;
pub mod layers;
pub mod minimize;
pub mod missing_program;
pub mod not_responding;
pub mod notifications;
pub mod off_loop;
pub mod output_management;
pub mod output_power;
pub mod overview;
pub mod panel;
pub mod permissions;
pub mod placement;
pub mod pointer_constraints;
pub mod pointer_focus;
pub mod pointer_warp;
pub mod portal;
pub mod quit_dialog;
pub mod redraw;
pub mod render;
pub mod resampled;
pub mod rounded;
pub mod rules;
pub mod saved_outputs;
pub mod scale;
pub mod scene;
pub mod screen_grants;
pub mod screencast;
pub mod screencast_buffers;
pub mod screencopy;
pub mod screensaver;
pub mod screenshot;
pub mod sd_notify;
pub mod session_bus;
pub mod session_lock;
pub mod session_management;
pub mod session_protocol;
pub mod shake_cursor;
pub mod share_picker;
pub mod share_region;
pub mod shortcuts_view;
pub mod snap;
pub mod spawn;
pub mod stacking;
pub mod state;
pub mod state_file;
pub mod surface_limits;
pub mod suspend;
pub mod switcher;
pub mod switcher_view;
pub mod sync;
pub mod tearing;
pub mod test_control;
pub mod text;
pub mod tool_configs;
pub mod toplevel_drag;
pub mod toplevel_management;
pub mod transients;
pub mod tray;
pub mod udev;
pub mod upload;
pub mod urgency;
pub mod virtual_keyboard;
pub mod wallpaper;
pub mod window_menu;
pub mod windows_return;
pub mod winit;
pub mod workspace_slide;
pub mod workspaces;
pub mod x11_focus;
pub mod x11_primary;
pub mod x11_watchdog;
pub mod x11_workarea;
pub mod xauth;
pub mod xwayland;

pub use crate::state::Pila;

/// The crate version, plus `git describe` when built from a checkout.
pub fn version() -> String {
    let version = env!("CARGO_PKG_VERSION");
    match env!("PILA_GIT_VERSION") {
        "" => version.to_string(),
        git => format!("{version} ({git})"),
    }
}
