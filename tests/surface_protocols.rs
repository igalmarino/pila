//! Protocols about surfaces and clients: the globals offered and what
//! sandboxed clients see, the system bell, selections (clipboard, primary,
//! data-control), scales and viewports, cursors, subsurfaces, frame
//! callbacks and presentation feedback.

mod common;

use std::os::{fd::AsFd, unix::net::UnixListener};
use std::time::Duration;
use wayland_protocols::wp::commit_timing::v1::client::{
    wp_commit_timer_v1::WpCommitTimerV1, wp_commit_timing_manager_v1::WpCommitTimingManagerV1,
};
use wayland_protocols::wp::fifo::v1::client::{
    wp_fifo_manager_v1::WpFifoManagerV1, wp_fifo_v1::WpFifoV1,
};
use wayland_protocols::wp::linux_drm_syncobj::v1::client::{
    wp_linux_drm_syncobj_manager_v1::WpLinuxDrmSyncobjManagerV1,
    wp_linux_drm_syncobj_surface_v1::{Error as SyncobjError, WpLinuxDrmSyncobjSurfaceV1},
    wp_linux_drm_syncobj_timeline_v1::WpLinuxDrmSyncobjTimelineV1,
};

use common::{protocols::SourceText, *};
use wayland_client::protocol::wl_data_device::WlDataDevice;
use wayland_protocols::{
    ext::data_control::v1::client::ext_data_control_manager_v1::ExtDataControlManagerV1,
    wp::{
        cursor_shape::v1::client::{
            wp_cursor_shape_device_v1::Shape, wp_cursor_shape_manager_v1::WpCursorShapeManagerV1,
        },
        fractional_scale::v1::client::wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
        pointer_warp::v1::client::wp_pointer_warp_v1::WpPointerWarpV1,
        presentation_time::client::wp_presentation::WpPresentation,
        primary_selection::zv1::client::{
            zwp_primary_selection_device_manager_v1::ZwpPrimarySelectionDeviceManagerV1,
            zwp_primary_selection_device_v1::ZwpPrimarySelectionDeviceV1,
        },
        security_context::v1::client::wp_security_context_manager_v1::WpSecurityContextManagerV1,
        single_pixel_buffer::v1::client::wp_single_pixel_buffer_manager_v1::WpSinglePixelBufferManagerV1,
        viewporter::client::wp_viewporter::WpViewporter,
    },
    xdg::system_bell::v1::client::xdg_system_bell_v1::XdgSystemBellV1,
};

const PUBLIC: &[&str] = &[
    "ext_background_effect_manager_v1",
    "org_kde_kwin_server_decoration_manager",
    "wp_alpha_modifier_v1",
    "wl_compositor",
    "wl_data_device_manager",
    "wl_fixes",
    "wl_output",
    "wl_seat",
    "wl_shm",
    "wl_subcompositor",
    "wp_content_type_manager_v1",
    "wp_cursor_shape_manager_v1",
    "wp_fractional_scale_manager_v1",
    "wp_pointer_warp_v1",
    "wp_presentation",
    "wp_single_pixel_buffer_manager_v1",
    "wp_tearing_control_manager_v1",
    "wp_viewporter",
    "xdg_activation_v1",
    "xdg_system_bell_v1",
    "xdg_toplevel_icon_manager_v1",
    "xdg_wm_base",
    "zwp_idle_inhibit_manager_v1",
    "zwp_linux_dmabuf_v1",
    "zwp_pointer_constraints_v1",
    "zwp_pointer_gestures_v1",
    "zwp_primary_selection_device_manager_v1",
    "zwp_relative_pointer_manager_v1",
    "zxdg_decoration_manager_v1",
    "zxdg_exporter_v2",
    "zxdg_importer_v2",
    "zxdg_output_manager_v1",
    "wp_commit_timing_manager_v1",
    "wp_fifo_manager_v1",
    "xdg_session_manager_v1",
    "xdg_toplevel_drag_manager_v1",
    "xdg_toplevel_tag_manager_v1",
    "xdg_wm_dialog_v1",
    "zwp_text_input_manager_v3",
];

/// Hidden from sandboxed clients (`clients::is_privileged`).
const PRIVILEGED: &[&str] = &[
    "ext_data_control_manager_v1",
    "ext_foreign_toplevel_image_capture_source_manager_v1",
    "ext_foreign_toplevel_list_v1",
    "ext_idle_notifier_v1",
    "ext_image_copy_capture_manager_v1",
    "ext_output_image_capture_source_manager_v1",
    "ext_session_lock_manager_v1",
    "ext_workspace_manager_v1",
    "wp_security_context_manager_v1",
    "zwlr_foreign_toplevel_manager_v1",
    "zwlr_gamma_control_manager_v1",
    "zwlr_layer_shell_v1",
    "zwlr_output_manager_v1",
    "zwlr_output_power_manager_v1",
    "zwlr_screencopy_manager_v1",
    "zwp_input_method_manager_v2",
    "zwp_keyboard_shortcuts_inhibit_manager_v1",
    "zwp_virtual_keyboard_manager_v1",
];

fn interfaces(client: &Client) -> Vec<String> {
    let mut names: Vec<String> = client
        .lock()
        .globals
        .iter()
        .map(|(_, i, _)| i.clone())
        .collect();
    names.sort();
    names.dedup();
    names
}

#[test]
fn pila_offers_exactly_these_globals() {
    let pila = TestPila::start();
    let client = pila.client();
    let mut expected: Vec<String> = PUBLIC
        .iter()
        .chain(PRIVILEGED)
        .map(|s| s.to_string())
        .collect();
    expected.sort();
    // Only with a DRM device that can do it (not on CI's software renderer).
    let mut offered = interfaces(&client);
    offered.retain(|interface| interface != "wp_linux_drm_syncobj_manager_v1");
    assert_eq!(offered, expected);
}

/// A sandbox's socket (`Client::connect` takes its path), made by `client`,
/// and the end that closes it once dropped.
fn sandbox(pila: &TestPila, client: &Client) -> (std::path::PathBuf, std::os::fd::OwnedFd) {
    let manager: WpSecurityContextManagerV1 = client.bind("wp_security_context_manager_v1", 1);
    let path = pila.dir.join("sandbox");
    let listener = UnixListener::bind(&path).unwrap();
    let mut fds = [0; 2];
    // SAFETY: two new fds, owned below.
    assert_eq!(unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) }, 0);
    // SAFETY: pipe2 just made both, and nothing else owns them.
    let (close_read, close_write) = unsafe {
        use std::os::fd::{FromRawFd, OwnedFd};
        (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1]))
    };
    let context = manager.create_listener(
        listener.as_fd(),
        close_read.as_fd(),
        &client.qh,
        "context".into(),
    );
    context.set_sandbox_engine("org.flatpak".into());
    context.set_app_id("org.example.App".into());
    context.set_instance_id("1".into());
    context.commit();
    client.flush();
    client.roundtrip();
    (path, close_write)
}

#[test]
fn sandboxed_clients_dont_see_privileged_globals() {
    let pila = TestPila::start();
    let client = pila.client();
    let (path, _close) = sandbox(&pila, &client);
    let sandboxed = Client::connect(&path);
    let seen = interfaces(&sandboxed);
    for name in PRIVILEGED {
        assert!(
            !seen.contains(&name.to_string()),
            "a sandboxed client sees {name}"
        );
    }
    for name in PUBLIC {
        assert!(
            seen.contains(&name.to_string()),
            "a sandboxed client misses {name}"
        );
    }
    // It works as a normal client otherwise.
    sandboxed.window("flatpak").create();
}

/// Out of file descriptors, connections to a sandbox's socket are turned
/// away, without ending the session or spinning on them; it takes them again
/// once descriptors are free.
#[test]
fn running_out_of_file_descriptors_turns_sandboxed_clients_away_without_spinning() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let (path, _close) = sandbox(&pila, &client);
    pila.limit_open_files(8);
    let clients: Vec<_> = (0..40)
        .map(|_| std::os::unix::net::UnixStream::connect(&path).unwrap())
        .collect();
    pila.wait_log("out of file descriptors: a sandboxed client was turned away");
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert!(pila.alive(), "{}", pila.log_tail());
    let log = pila.log();
    let warnings =
        log.matches("out of file descriptors").count() + log.matches("Failed to accept").count();
    assert!(warnings < 10, "{warnings} warnings: {}", pila.log_tail());
    drop(clients);
    pila.settle();
    let sandboxed = Client::connect(&path);
    sandboxed.window("a").create();
    pila.wait_window("a");
}

/// Run `scripts/sandbox-socket` for `pila`, making `listen`. `None` without
/// a `python3`.
fn sandbox_socket(pila: &TestPila, listen: &std::path::Path) -> Option<std::process::ExitStatus> {
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/sandbox-socket");
    let python = std::process::Command::new("python3")
        .arg("--version")
        .output();
    python.ok().filter(|output| output.status.success())?;
    Some(
        std::process::Command::new(script)
            .arg(pila.dir.join(&pila.display))
            .arg(listen)
            .status()
            .unwrap(),
    )
}

#[test]
fn the_dev_containers_socket_is_sandboxed() {
    let pila = TestPila::start();
    let path = pila.dir.join("container");
    let Some(status) = sandbox_socket(&pila, &path) else {
        eprintln!("no python3: skipped");
        return;
    };
    assert!(status.success(), "scripts/sandbox-socket: {status}");
    let seen = interfaces(&Client::connect(&path));
    for name in PRIVILEGED {
        assert!(
            !seen.contains(&name.to_string()),
            "the container sees {name}"
        );
    }
    assert!(seen.contains(&"xdg_wm_base".to_string()), "{seen:?}");

    // Run again (every `scripts/dev` does): the socket stays, and so does a
    // client on it.
    let client = Client::connect(&path);
    assert!(sandbox_socket(&pila, &path).unwrap().success());
    client.roundtrip();
    let seen = interfaces(&Client::connect(&path));
    assert!(seen.contains(&"xdg_wm_base".to_string()), "{seen:?}");
}

/// A holder that dies before it's ready (its file can't be written) is a
/// failure, not a socket made: `scripts/dev` would go on with none.
#[test]
fn the_dev_containers_socket_fails_when_its_holder_does() {
    let pila = TestPila::start();
    let path = pila.dir.join("broken");
    // Where the holder writes its pid first: a directory, it can't.
    std::fs::create_dir_all(pila.dir.join("broken.holder.tmp")).unwrap();
    let Some(status) = sandbox_socket(&pila, &path) else {
        eprintln!("no python3: skipped");
        return;
    };
    assert!(!status.success(), "scripts/sandbox-socket: {status}");
}

// --- Bell -----------------------------------------------------------------------

#[test]
fn the_bell_flashes_the_window_that_rang() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client.window("a").create();
    pila.wait_window("a");
    client.window("b").create();
    pila.wait_focus("b");
    let bell: XdgSystemBellV1 = client.bind("xdg_system_bell_v1", 1);
    bell.ring(Some(&client.surface(a)));
    client.flush();
    let state = pila.wait("a flashes", |s| {
        window_in(s, "a").unwrap()["flashing"] == true
    });
    assert_eq!(window_in(&state, "b").unwrap()["flashing"], false);
    pila.wait("the flash ends", |s| {
        window_in(s, "a").unwrap()["flashing"] == false
    });
}

#[test]
fn a_bell_without_a_surface_flashes_the_focused_window() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").create();
    pila.wait_focus("a");
    let bell: XdgSystemBellV1 = client.bind("xdg_system_bell_v1", 1);
    bell.ring(None);
    client.flush();
    pila.wait("a flashes", |s| {
        window_in(s, "a").unwrap()["flashing"] == true
    });
}

#[test]
fn a_subsurfaces_bell_flashes_its_window() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client.window("a").create();
    pila.wait_window("a");
    let (sub, _) = client.subsurface(
        &client.surface(a),
        "sub",
        (10, 10),
        (50, 50),
        [255, 0, 255, 0],
    );
    client.surface(a).commit();
    let bell: XdgSystemBellV1 = client.bind("xdg_system_bell_v1", 1);
    bell.ring(Some(&client.wl_surface_of(sub)));
    client.flush();
    pila.wait("a flashes", |s| {
        window_in(s, "a").unwrap()["flashing"] == true
    });
}

// --- Selections -----------------------------------------------------------------

#[test]
fn the_clipboard_goes_from_one_client_to_another() {
    let mut pila = TestPila::start();
    let source_client = pila.client();
    source_client.window("source").create();
    pila.wait_focus("source");
    let device = source_client.data_device("device");
    let source = source_client.data_source("source", "copied text");
    source_client.roundtrip();
    device.set_selection(Some(&source), source_client.last_serial());
    source_client.flush();
    source_client.roundtrip();

    let reader = pila.client();
    let _reader_device = reader.data_device("device");
    reader.window("reader").create();
    pila.wait_focus("reader");
    reader.wait("a selection offer", |s| s.data_offer.is_some());
    let offer = reader.lock().data_offer.clone().unwrap();
    let text = reader.receive(|fd| offer.receive("text/plain".into(), fd));
    assert_eq!(text, "copied text");
}

/// A client's clipboard and primary selection, each set with a source of its
/// own.
struct Copier {
    client: Client,
    clipboard: WlDataDevice,
    primary: ZwpPrimarySelectionDeviceV1,
    primary_manager: ZwpPrimarySelectionDeviceManagerV1,
}

impl Copier {
    fn new(pila: &TestPila) -> Self {
        let client = pila.client();
        let primary_manager: ZwpPrimarySelectionDeviceManagerV1 =
            client.bind("zwp_primary_selection_device_manager_v1", 1);
        Self {
            clipboard: client.data_device("device"),
            primary: primary_manager.get_device(&client.seat(), &client.qh, "primary".into()),
            primary_manager,
            client,
        }
    }

    /// Set both selections to `text`, with `serial`. Its sources' events are
    /// logged as `text`.
    fn copy(&self, text: &str, serial: u32) {
        let source = self.client.data_source(text, text);
        self.clipboard.set_selection(Some(&source), serial);
        let source = self.primary_manager.create_source(
            &self.client.qh,
            SourceText {
                tag: text.into(),
                text: text.into(),
            },
        );
        source.offer("text/plain".into());
        self.primary.set_selection(Some(&source), serial);
        self.client.roundtrip();
    }

    /// What it reads of the clipboard and of the primary selection.
    fn paste(&self) -> [String; 2] {
        self.client.roundtrip();
        let (clipboard, primary) = {
            let state = self.client.lock();
            (state.data_offer.clone(), state.primary_offer.clone())
        };
        let mime = || "text/plain".to_string();
        [
            clipboard.map_or(String::new(), |offer| {
                self.client.receive(|fd| offer.receive(mime(), fd))
            }),
            primary.map_or(String::new(), |offer| {
                self.client.receive(|fd| offer.receive(mime(), fd))
            }),
        ]
    }

    /// How many of `text`'s two sources were cancelled.
    fn cancelled(&self, text: &str) -> usize {
        self.client.roundtrip();
        let state = self.client.lock();
        let log = state.log.iter();
        log.filter(|l| l.tag == text && l.event.contains("Cancelled"))
            .count()
    }
}

/// An app copies as it loses the keyboard to a window that opens (`wl-copy`,
/// run by a terminal as it starts): it asked while it had it.
#[test]
fn a_copy_that_comes_as_its_app_loses_the_keyboard_is_kept() {
    let mut pila = TestPila::start();
    let app = Copier::new(&pila);
    app.client.window("app").create();
    pila.wait_focus("app");
    app.client.roundtrip();
    let serial = app.client.last_serial();

    let other = Copier::new(&pila);
    other.client.window("other").create();
    pila.wait_focus("other");
    app.copy("copied", serial);
    assert_eq!(other.paste(), ["copied", "copied"]);
    assert_eq!(app.cancelled("copied"), 0);
}

/// An app without the keyboard sets no selection, and hears it didn't (its
/// source is cancelled): one that never had it, one that lost it before the
/// app focused now copied, and one that lost it to the lock screen.
#[test]
fn an_unfocused_app_cant_copy_and_is_told() {
    let mut pila = TestPila::start();
    let app = Copier::new(&pila);
    app.client.window("app").create();
    pila.wait_focus("app");
    app.client.roundtrip();
    let serial = app.client.last_serial();

    let other = Copier::new(&pila);
    other.client.window("other").create();
    pila.wait_focus("other");
    let stranger = Copier::new(&pila);
    stranger.copy("never focused", serial);
    assert_eq!(stranger.cancelled("never focused"), 2);

    other.client.roundtrip();
    other.copy("newer", other.client.last_serial());
    app.copy("older", serial);
    assert_eq!(app.cancelled("older"), 2);
    assert_eq!(other.paste(), ["newer", "newer"]);

    let serial = other.client.last_serial();
    let locker = pila.client();
    let lock = locker.lock_session();
    locker.lock_surface(&lock, "HEADLESS-1", [0, 0, 0xff, 0xff]);
    pila.wait("locked", |s| {
        s["locked"] == true && s["keyboard_focus"] == "lock"
    });
    other.copy("while locked", serial);
    assert_eq!(other.cancelled("while locked"), 2);
    lock.unlock_and_destroy();
    locker.flush();
    pila.wait_focus("other");
    assert_eq!(other.paste(), ["newer", "newer"]);
}

/// A clipboard whose source is destroyed (the app that copied quit, or
/// cleared it): the focused app hears there's none; an offer it kept, read
/// then, gives nothing and harms nothing.
#[test]
fn a_destroyed_selection_is_gone_and_its_old_offer_reads_nothing() {
    let mut pila = TestPila::start();
    let source_client = pila.client();
    source_client.window("source").create();
    pila.wait_focus("source");
    let device = source_client.data_device("device");
    let source = source_client.data_source("source", "copied text");
    source_client.roundtrip();
    device.set_selection(Some(&source), source_client.last_serial());
    source_client.flush();
    source_client.roundtrip();

    let reader = pila.client();
    let _reader_device = reader.data_device("device");
    reader.window("reader").create();
    pila.wait_focus("reader");
    reader.wait("a selection offer", |s| s.data_offer.is_some());
    let offer = reader.lock().data_offer.clone().unwrap();

    source.destroy();
    source_client.flush();
    reader.wait("the selection cleared", |s| s.data_offer.is_none());
    let text = reader.receive(|fd| offer.receive("text/plain".into(), fd));
    assert_eq!(text, "", "the old offer gave something");
}

#[test]
fn an_unfocused_client_gets_no_offer() {
    let mut pila = TestPila::start();
    let source_client = pila.client();
    source_client.window("source").create();
    pila.wait_focus("source");
    let device = source_client.data_device("device");
    let source = source_client.data_source("source", "secret");
    device.set_selection(Some(&source), source_client.last_serial());
    source_client.flush();
    source_client.roundtrip();
    let other = pila.client();
    let _device = other.data_device("device");
    other.roundtrip();
    assert!(other.lock().data_offer.is_none());
}

#[test]
fn data_control_reads_and_sets_the_clipboard() {
    let mut pila = TestPila::start();
    let app = pila.client();
    app.window("app").create();
    pila.wait_focus("app");
    let device = app.data_device("device");
    let source = app.data_source("source", "from the app");
    device.set_selection(Some(&source), app.last_serial());
    app.flush();

    // A clipboard manager (wl-paste) reads it without focus.
    let manager_client = pila.client();
    let control: ExtDataControlManagerV1 = manager_client.bind("ext_data_control_manager_v1", 1);
    let _control_device =
        control.get_data_device(&manager_client.seat(), &manager_client.qh, "control".into());
    manager_client.flush();
    manager_client.wait("an offer", |s| {
        s.control_offer.is_some() && s.has_logged("data_control_offer", "from the app")
            || s.control_offer.is_some()
    });
    let offer = manager_client.lock().control_offer.clone().unwrap();
    let text = manager_client.receive(|fd| offer.receive("text/plain".into(), fd));
    assert_eq!(text, "from the app");

    // And sets it (wl-copy): the focused app gets the new offer.
    let new_source = control.create_data_source(
        &manager_client.qh,
        SourceText {
            tag: "control_source".into(),
            text: "from wl-copy".into(),
        },
    );
    new_source.offer("text/plain".into());
    _control_device.set_selection(Some(&new_source));
    manager_client.flush();
    app.wait("the new offer", |s| {
        s.has_logged("device", "Selection") && s.data_offer.is_some()
    });
    app.roundtrip();
    let offer = app.lock().data_offer.clone().unwrap();
    let text = app.receive(|fd| offer.receive("text/plain".into(), fd));
    assert_eq!(text, "from wl-copy");
}

#[test]
fn the_primary_selection_goes_between_clients() {
    let mut pila = TestPila::start();
    let source_client = pila.client();
    source_client.window("source").create();
    pila.wait_focus("source");
    let manager: ZwpPrimarySelectionDeviceManagerV1 =
        source_client.bind("zwp_primary_selection_device_manager_v1", 1);
    let device = manager.get_device(&source_client.seat(), &source_client.qh, "primary".into());
    let source = manager.create_source(
        &source_client.qh,
        SourceText {
            tag: "primary_source".into(),
            text: "selected".into(),
        },
    );
    source.offer("text/plain".into());
    device.set_selection(Some(&source), source_client.last_serial());
    source_client.flush();
    source_client.roundtrip();

    let reader = pila.client();
    let reader_manager: ZwpPrimarySelectionDeviceManagerV1 =
        reader.bind("zwp_primary_selection_device_manager_v1", 1);
    let _device = reader_manager.get_device(&reader.seat(), &reader.qh, "primary".into());
    reader.window("reader").create();
    pila.wait_focus("reader");
    reader.wait("a primary offer", |s| s.primary_offer.is_some());
    let offer = reader.lock().primary_offer.clone().unwrap();
    let text = reader.receive(|fd| offer.receive("text/plain".into(), fd));
    assert_eq!(text, "selected");
}

// --- Scales and viewports ---------------------------------------------------------

#[test]
fn a_fractional_output_scale_reaches_the_window() {
    let mut pila = TestPila::with_config("[[output]]\nname = \"HEADLESS-1\"\nscale = 1.5\n");
    let client = pila.client();
    let fractional: WpFractionalScaleManagerV1 = client.bind("wp_fractional_scale_manager_v1", 1);
    let window = client.window("a").create();
    let _scale =
        fractional.get_fractional_scale(&client.surface(window), &client.qh, "fractional".into());
    client.flush();
    pila.wait_window("a");
    client.wait_logged("fractional", "PreferredScale { scale: 180 }");
    client.wait("the buffer scale", |s| {
        s.windows[window.0].preferred_scale == Some(2)
    });
    let state = pila.state();
    // The output is 1280x800 pixels: about 853x533 logical.
    let (_, _, w, h) = rect(&state["outputs"][0]["geometry"]);
    assert!((w - 853).abs() <= 1 && (h - 533).abs() <= 1, "{w}x{h}");
}

#[test]
fn a_window_moved_to_another_output_gets_its_scale() {
    let mut pila = TestPila::start_with(Options {
        config: "[[output]]\nname = \"B\"\nscale = 2\n".into(),
        outputs: Some("A:1280x800,B:1280x800".into()),
        ..Options::default()
    });
    let client = pila.client();
    let window = client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    assert_ne!(client.with_window(window, |w| w.preferred_scale), Some(2));
    let (x, y, ..) = pila.geometry("a");
    pila.move_to((x + 100) as f64, (y + 100) as f64);
    pila.key_press("Super");
    pila.press("left");
    pila.move_by(900.0, 0.0);
    pila.release("left");
    pila.key_release("Super");
    pila.wait("a on B", |s| window_in(s, "a").unwrap()["output"] == "B");
    client.wait("scale 2", |s| {
        s.windows[window.0].preferred_scale == Some(2)
    });
    client.wait("entered B", |s| {
        s.windows[window.0].outputs.contains(&"B".to_string())
    });
}

#[test]
fn a_viewport_sets_the_window_size_and_single_pixel_buffers_fill_it() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("a").create();
    client.set_auto_draw(window, false);
    client.wait("the first configure", |s| {
        !s.windows[window.0].configures.is_empty()
    });
    let viewporter: WpViewporter = client.bind("wp_viewporter", 1);
    let pixels: WpSinglePixelBufferManagerV1 = client.bind("wp_single_pixel_buffer_manager_v1", 1);
    let surface = client.surface(window);
    let viewport = viewporter.get_viewport(&surface, &client.qh, "viewport".into());
    viewport.set_destination(300, 200);
    // Opaque green: 32-bit channels.
    let buffer = pixels.create_u32_rgba_buffer(0, u32::MAX, 0, u32::MAX, &client.qh, ());
    surface.attach(Some(&buffer), 0, 0);
    surface.damage_buffer(0, 0, 1, 1);
    surface.commit();
    client.flush();
    let w = pila.wait_window("a");
    assert_eq!((rect(&w["geometry"]).2, rect(&w["geometry"]).3), (300, 200));
    pila.settle();
    let (x, y, ..) = rect(&w["geometry"]);
    assert_eq!(
        pila.pixel((x + 150) as f64, (y + 100) as f64),
        [0, 255, 0, 255]
    );
}

// --- wp-alpha-modifier ---

#[test]
fn an_alpha_multiplier_fades_a_surface_without_a_new_buffer() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client
        .window("a")
        .size(400, 300)
        .color([255, 255, 0, 0])
        .create();
    pila.wait_focus("a");
    client.set_auto_draw(window, false);
    pila.settle();
    let (x, y, ..) = pila.geometry("a");
    let (px, py) = ((x + 200) as f64, (y + 150) as f64);
    // What's behind the window: the background next to it.
    let behind = pila.pixel((x + 500) as f64, py);
    assert_eq!(pila.pixel(px, py), [255, 0, 0, 255]);
    let surface = client.surface(window);
    client.fade(&surface, 0.5);
    surface.commit();
    client.flush();
    let half = |c: u8, d: u8| ((c as u32 + d as u32) / 2) as u8;
    let expected = [
        half(255, behind[0]),
        half(0, behind[1]),
        half(0, behind[2]),
        255,
    ];
    let mut seen = [0; 4];
    for _ in 0..50 {
        pila.settle();
        seen = pila.pixel(px, py);
        if near(seen, expected, 3) {
            break;
        }
    }
    assert!(near(seen, expected, 3), "{seen:?}, not about {expected:?}");
}

#[test]
fn a_faded_window_doesnt_cover_whats_behind_it() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let cover = client.window("cover").fullscreen().create();
    pila.wait("the cover", |s| {
        window_in(s, "cover").is_some_and(|w| rect(&w["geometry"]) == (0, 0, 1280, 800))
    });
    let cover_surface = client.surface(cover);
    client.fade(&cover_surface, 0.5);
    cover_surface.commit();
    client.flush();
    pila.settle();
    // The window shows through: its frame callbacks keep their pace (a
    // covered one gets about one a second).
    let surface = client.surface(window);
    let started = std::time::Instant::now();
    let mut done = 0;
    while started.elapsed() < std::time::Duration::from_millis(1000) {
        let tag = format!("frame{done}");
        let _frame = surface.frame(&client.qh, tag.clone());
        client.draw(window, None);
        client.wait_logged(&tag, "Done");
        done += 1;
    }
    assert!(done >= 20, "{done} frame callbacks in 1 s");
}

// --- wp-pointer-warp ---

/// Window "a" (400x300 at (100, 100), no title bar) with the pointer on it at
/// (20, 20); the client's warp manager and the serial of the pointer's enter.
fn pointer_on_a(pila: &mut TestPila, client: &Client) -> (WpPointerWarpV1, u32) {
    client.window("a").create();
    pila.wait_focus("a");
    pila.move_to(120.0, 120.0);
    client.wait("the pointer on the window", |s| s.pointer_name.is_some());
    let warp: WpPointerWarpV1 = client.bind("wp_pointer_warp_v1", 1);
    let serial = client.lock().pointer_enter_serial;
    (warp, serial)
}

const TWO_WINDOWS: &str = "[[window-rule]]\napp-id = \"a\"\ntitle-bar = false\n\
    open-size = [400, 300]\nopen-position = [100, 100]\n\
    [[window-rule]]\napp-id = \"b\"\ntitle-bar = false\n\
    open-size = [200, 200]\nopen-position = [600, 100]\n";

fn pointer_at(state: &Value) -> (f64, f64) {
    (
        state["pointer"]["x"].as_f64().unwrap(),
        state["pointer"]["y"].as_f64().unwrap(),
    )
}

#[test]
fn a_client_warps_the_pointer_within_its_surface() {
    let mut pila = TestPila::with_config(TWO_WINDOWS);
    let client = pila.client();
    let (warp, serial) = pointer_on_a(&mut pila, &client);
    let surface = client.surface(common::client::Window(0));
    warp.warp_pointer(&surface, &client.pointer(), 300.0, 150.0, serial);
    client.flush();
    pila.wait("the pointer where the client put it", |s| {
        pointer_at(s) == (400.0, 250.0)
    });
    client.wait("the motion", |s| {
        s.events
            .iter()
            .any(|e| matches!(e, common::client::Ev::Motion { x, y } if (*x, *y) == (300.0, 150.0)))
    });
}

/// A warp on a subsurface of the window the pointer is on (a game's drawing
/// area) is in the subsurface's coordinates.
#[test]
fn a_client_warps_the_pointer_within_its_subsurface() {
    let mut pila = TestPila::with_config(TWO_WINDOWS);
    let client = pila.client();
    let (warp, serial) = pointer_on_a(&mut pila, &client);
    let parent = client.surface(common::client::Window(0));
    let (sub, _subsurface) =
        client.subsurface(&parent, "sub", (200, 0), (150, 150), [255, 0, 255, 0]);
    client.draw(common::client::Window(0), None);
    client.roundtrip();
    pila.settle();
    warp.warp_pointer(
        &client.wl_surface_of(sub),
        &client.pointer(),
        10.0,
        10.0,
        serial,
    );
    client.flush();
    pila.wait("the pointer where the client put it", |s| {
        pointer_at(s) == (310.0, 110.0)
    });
}

/// A cursor Pila draws (the client's own surface here; every cursor on bare
/// metal) is drawn where a warp puts the pointer: the warp asks for the
/// redraw (the harness's redraw check fails otherwise).
#[test]
fn a_warped_pointers_cursor_is_redrawn_where_it_goes() {
    let mut pila = TestPila::with_config(TWO_WINDOWS);
    let client = pila.client();
    let (warp, serial) = pointer_on_a(&mut pila, &client);
    let cursor = {
        let compositor = client.lock().compositor.clone().unwrap();
        let surface = compositor.create_surface(&client.qh, ());
        let shm = client.lock().shm.clone().unwrap();
        common::client::paint(&shm, &client.qh, &surface, [255, 255, 255, 255], (16, 16));
        surface
    };
    let pointer = client.pointer();
    pointer.set_cursor(serial, Some(&cursor), 0, 0);
    client.flush();
    pila.wait("a surface cursor", |s| s["pointer"]["cursor"] == "surface");
    pila.wait_pixel(128.0, 128.0, [255, 255, 255, 255]);
    let surface = client.surface(common::client::Window(0));
    warp.warp_pointer(&surface, &client.pointer(), 300.0, 150.0, serial);
    client.flush();
    pila.wait("the pointer where the client put it", |s| {
        pointer_at(s) == (400.0, 250.0)
    });
    pila.wait_pixel(408.0, 258.0, [255, 255, 255, 255]);
}

#[test]
fn a_warp_off_the_surface_with_a_stale_serial_or_while_locked_does_nothing() {
    let mut pila = TestPila::with_config(TWO_WINDOWS);
    let client = pila.client();
    let (warp, serial) = pointer_on_a(&mut pila, &client);
    let other = pila.client();
    other.window("b").create();
    pila.wait_window("b");
    pila.settle();
    let surface = client.surface(common::client::Window(0));
    let unmoved = |pila: &mut TestPila, what: &str| {
        pila.stays(what, std::time::Duration::from_millis(300), |s| {
            pointer_at(s) == (120.0, 120.0)
        });
    };
    // Past its edge, onto the other client's window.
    warp.warp_pointer(&surface, &client.pointer(), 550.0, 50.0, serial);
    client.flush();
    unmoved(&mut pila, "onto another window");
    // Past its edge, onto nothing.
    warp.warp_pointer(&surface, &client.pointer(), 450.0, 250.0, serial);
    client.flush();
    unmoved(&mut pila, "onto the background");
    // Not the enter's serial.
    warp.warp_pointer(&surface, &client.pointer(), 300.0, 150.0, serial + 1000);
    client.flush();
    unmoved(&mut pila, "a wrong serial");
    // The other client, which doesn't have the pointer.
    let other_warp: WpPointerWarpV1 = other.bind("wp_pointer_warp_v1", 1);
    let b = other.surface(common::client::Window(0));
    other_warp.warp_pointer(&b, &other.pointer(), 10.0, 10.0, serial);
    other.flush();
    unmoved(&mut pila, "a client without the pointer");
    // Locked.
    let locker = pila.client();
    let lock = locker.lock_session();
    locker.lock_surface(&lock, "HEADLESS-1", [255, 0, 0, 0]);
    pila.wait("locked", |s| s["locked"] == true);
    warp.warp_pointer(&surface, &client.pointer(), 300.0, 150.0, serial);
    client.flush();
    unmoved(&mut pila, "locked");
}

/// A move the client asked for on its press keeps the pointer on its window
/// until the pointer moves: a warp then would be that motion, dragging the
/// window to where the client warps it. Refused while one of Pila's grabs
/// has the pointer (a move, a resize, a menu: the others take the pointer's
/// focus, and the enter's serial with it). A button held on its own surface
/// (an app dragging, Blender wrapping the pointer) is no such grab: a warp
/// then still goes.
#[test]
fn a_warp_during_a_move_does_nothing_but_one_with_a_button_held_goes() {
    let mut pila = TestPila::with_config(TWO_WINDOWS);
    let client = pila.client();
    let (warp, serial) = pointer_on_a(&mut pila, &client);
    let surface = client.surface(common::client::Window(0));
    pila.press("left");
    pila.wait("a click grab", |s| s["pointer"]["grab"] == "click");
    client.wait_pressed();
    let press = client.last_serial();
    let seat = client.seat();
    client.request(common::client::Window(0), |t| t._move(&seat, press));
    pila.wait("a move", |s| s["pointer"]["grab"] == "move");
    warp.warp_pointer(&surface, &client.pointer(), 300.0, 150.0, serial);
    client.flush();
    pila.stays("unmoved", std::time::Duration::from_millis(300), |s| {
        pointer_at(s) == (120.0, 120.0) && geometry_in(s, "a").0 == 100
    });
    pila.release("left");
    pila.wait("no grab", |s| s["pointer"]["grabbed"] == false);
    pila.press("left");
    pila.wait("a click grab", |s| s["pointer"]["grab"] == "click");
    warp.warp_pointer(&surface, &client.pointer(), 300.0, 150.0, serial);
    client.flush();
    pila.wait("the pointer where the client put it", |s| {
        pointer_at(s) == (400.0, 250.0)
    });
    pila.release("left");
}

// --- Cursors --------------------------------------------------------------------

#[test]
fn a_client_sets_named_hidden_and_surface_cursors() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let (x, y, ..) = pila.geometry("a");
    pila.move_to((x + 50) as f64, (y + 50) as f64);
    client.wait("pointer enter", |s| s.pointer_name.as_deref() == Some("a"));
    let serial = client.lock().pointer_enter_serial;
    let shapes: WpCursorShapeManagerV1 = client.bind("wp_cursor_shape_manager_v1", 1);
    let device = shapes.get_pointer(&client.pointer(), &client.qh, "shape".into());
    device.set_shape(serial, Shape::Text);
    client.flush();
    pila.wait("a text cursor", |s| s["pointer"]["cursor"] == "text");
    client.pointer().set_cursor(serial, None, 0, 0);
    client.flush();
    pila.wait("no cursor", |s| s["pointer"]["cursor"] == "hidden");
    let (cursor, _) = {
        let compositor = client.lock().compositor.clone().unwrap();
        let surface = compositor.create_surface(&client.qh, ());
        let shm = client.lock().shm.clone().unwrap();
        common::client::paint(&shm, &client.qh, &surface, [255, 255, 255, 255], (16, 16));
        (surface, ())
    };
    client.pointer().set_cursor(serial, Some(&cursor), 0, 0);
    client.flush();
    pila.wait("a surface cursor", |s| s["pointer"]["cursor"] == "surface");
    // Leaving the window: the default arrow again.
    pila.move_to(5.0, 5.0);
    pila.wait("the default cursor", |s| {
        s["pointer"]["cursor"] == "default"
    });
}

#[test]
fn a_stale_serial_cant_set_the_cursor() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let (x, y, ..) = pila.geometry("a");
    pila.move_to((x + 50) as f64, (y + 50) as f64);
    client.wait("pointer enter", |s| s.pointer_name.as_deref() == Some("a"));
    let old = client.lock().pointer_enter_serial;
    pila.move_to(5.0, 5.0);
    pila.move_to((x + 50) as f64, (y + 50) as f64);
    client.wait("a second enter", |s| s.pointer_enter_serial != old);
    client.pointer().set_cursor(old, None, 0, 0);
    client.flush();
    client.roundtrip();
    pila.stays("not hidden", std::time::Duration::from_millis(100), |s| {
        s["pointer"]["cursor"] != "hidden"
    });
}

// --- Subsurfaces ------------------------------------------------------------------

#[test]
fn a_subsurface_is_drawn_and_gets_the_pointer() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client
        .window("a")
        .size(400, 300)
        .color([255, 255, 0, 0])
        .create();
    pila.wait_focus("a");
    client.subsurface(
        &client.surface(a),
        "sub",
        (20, 30),
        (60, 40),
        [255, 0, 255, 0],
    );
    client.surface(a).commit();
    client.flush();
    let (x, y, ..) = pila.geometry("a");
    pila.wait("drawn", |_| true);
    pila.settle();
    assert_eq!(
        pila.pixel((x + 40) as f64, (y + 50) as f64),
        [0, 255, 0, 255]
    );
    assert_eq!(
        pila.pixel((x + 200) as f64, (y + 200) as f64),
        [255, 0, 0, 255]
    );
    pila.move_to((x + 40) as f64, (y + 50) as f64);
    client.wait("the pointer on the subsurface", |s| {
        s.pointer_name.as_deref() == Some("sub")
    });
}

/// A 400x300 red window "a" with a green 60x40 subsurface at (20, 30), with
/// `config`; returns them and the window's top-left corner.
fn window_with_subsurface(
    config: &str,
) -> (
    TestPila,
    Client,
    wayland_client::protocol::wl_surface::WlSurface,
    common::protocols::Surf,
    wayland_client::protocol::wl_subsurface::WlSubsurface,
    (f64, f64),
) {
    let mut pila = TestPila::with_config(config);
    let client = pila.client();
    let a = client
        .window("a")
        .size(400, 300)
        .color([255, 255, 0, 0])
        .create();
    pila.wait_focus("a");
    let parent = client.surface(a);
    let (sub, subsurface) = client.subsurface(&parent, "sub", (20, 30), (60, 40), [255, 0, 255, 0]);
    parent.commit();
    client.flush();
    let (x, y, ..) = pila.geometry("a");
    let inside = ((x + 40) as f64, (y + 50) as f64);
    pila.wait("the subsurface drawn", |_| true);
    pila.settle();
    assert_eq!(pila.pixel(inside.0, inside.1), [0, 255, 0, 255]);
    (pila, client, parent, sub, subsurface, inside)
}

/// Both ways Pila builds a window's elements: Smithay's, and its own for
/// rounded corners (`render::single_window_elements`).
const CORNERS: [&str; 2] = ["", "corner-radius = 8\n"];

#[test]
fn a_synced_subsurface_shows_its_new_picture_with_its_parents_commit() {
    for config in CORNERS {
        let (mut pila, client, parent, sub, subsurface, (px, py)) = window_with_subsurface(config);
        subsurface.set_sync();
        let shm = client.lock().shm.clone().unwrap();
        common::client::paint(
            &shm,
            &client.qh,
            &client.wl_surface_of(sub),
            [255, 0, 0, 255],
            (60, 40),
        );
        client.roundtrip();
        pila.settle();
        assert_eq!(
            pila.pixel(px, py),
            [0, 255, 0, 255],
            "{config:?}: shown before the parent's commit"
        );
        parent.commit();
        client.flush();
        pila.wait(&format!("{config:?}: the new picture"), |_| true);
        pila.settle();
        assert_eq!(pila.pixel(px, py), [0, 0, 255, 255], "{config:?}");
    }
}

#[test]
fn a_subsurface_placed_below_its_parent_is_hidden_by_it() {
    for config in CORNERS {
        let (mut pila, client, parent, _sub, subsurface, (px, py)) = window_with_subsurface(config);
        subsurface.place_below(&parent);
        parent.commit();
        client.roundtrip();
        pila.settle();
        assert_eq!(pila.pixel(px, py), [255, 0, 0, 255], "{config:?}: below");
        subsurface.place_above(&parent);
        parent.commit();
        client.roundtrip();
        pila.settle();
        assert_eq!(pila.pixel(px, py), [0, 255, 0, 255], "{config:?}: above");
    }
}

// --- Frames ---------------------------------------------------------------------

#[test]
fn frame_callbacks_and_presentation_feedback_follow_a_commit() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("a").create();
    pila.wait_window("a");
    let presentation: WpPresentation = client.bind("wp_presentation", 2);
    let surface = client.surface(window);
    let _feedback = presentation.feedback(&surface, &client.qh, "feedback".into());
    let _frame = surface.frame(&client.qh, "frame".to_string());
    client.draw(window, None);
    client.wait_logged("frame", "Done");
    client.wait_logged("feedback", "Presented");
    assert!(client.has_logged("wp_presentation", "ClockId"));
}

#[test]
fn a_covered_window_gets_frame_callbacks_about_once_a_second() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    client.window("cover").fullscreen().create();
    pila.wait("the cover", |s| {
        window_in(s, "cover").is_some_and(|w| rect(&w["geometry"]) == (0, 0, 1280, 800))
    });
    pila.settle();
    // An animating client: a frame callback with every commit.
    let surface = client.surface(window);
    let started = std::time::Instant::now();
    let mut done = 0;
    while started.elapsed() < std::time::Duration::from_millis(2500) {
        let tag = format!("frame{done}");
        let _frame = surface.frame(&client.qh, tag.clone());
        client.draw(window, None);
        client.wait_logged(&tag, "Done");
        done += 1;
    }
    // Not at 60 Hz: about one per second.
    assert!((2..=4).contains(&done), "{done} frame callbacks in 2.5 s");
}

/// An animating client: frame callbacks it gets in 2.5 s, a commit with
/// one at a time.
fn frame_callbacks_in_two_and_a_half_seconds(
    client: &Client,
    window: common::client::Window,
) -> u32 {
    let surface = client.surface(window);
    let started = std::time::Instant::now();
    let mut done = 0;
    while started.elapsed() < std::time::Duration::from_millis(2500) {
        let tag = format!("frame{done}");
        let _frame = surface.frame(&client.qh, tag.clone());
        client.draw(window, None);
        client.wait_logged(&tag, "Done");
        done += 1;
    }
    done
}

/// With every monitor off (`power-off-monitors`, as idling does) nothing is
/// drawn, and a window's client still gets a frame callback about once a
/// second, as a covered one does: one tied to them (EGL's swap) isn't
/// frozen until the monitors come back.
#[test]
fn a_window_on_monitors_turned_off_gets_frame_callbacks_about_once_a_second() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    pila.settle();
    assert!(pila.msg(&["action", "power-off-monitors"]).status.success());
    pila.wait("off", |s| s["outputs"][0]["power"] == false);
    let done = frame_callbacks_in_two_and_a_half_seconds(&client, window);
    assert!((2..=4).contains(&done), "{done} frame callbacks in 2.5 s");
}

/// One of two outputs turned off (wlr-output-power): a window on it gets
/// frame callbacks about once a second from the other one's frames.
#[test]
fn a_window_on_an_output_turned_off_gets_frame_callbacks_about_once_a_second() {
    use wayland_protocols_wlr::output_power_management::v1::client::{
        zwlr_output_power_manager_v1::ZwlrOutputPowerManagerV1, zwlr_output_power_v1::Mode,
    };
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1280x800".into()),
        ..Default::default()
    });
    pila.move_to(1920.0, 400.0);
    let client = pila.client();
    let window = client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    pila.wait("on B", |s| {
        window_in(s, "a").is_some_and(|w| w["output"] == "B")
    });
    pila.settle();
    let manager: ZwlrOutputPowerManagerV1 = client.bind("zwlr_output_power_manager_v1", 1);
    let power = manager.get_output_power(&client.output("B"), &client.qh, "power".into());
    power.set_mode(Mode::Off);
    client.flush();
    pila.wait("B off", |s| s["outputs"][1]["power"] == false);
    let done = frame_callbacks_in_two_and_a_half_seconds(&client, window);
    assert!((2..=4).contains(&done), "{done} frame callbacks in 2.5 s");
}

/// The monitors idled off (`power-off-monitors`), the lid closed (the
/// built-in screen disabled), input (the monitor back on) and the lid
/// opened: the built-in screen comes on lit, as bare metal sets its CRTC
/// up, and a window on it gets its frame callbacks from its frames, not
/// throttled as on an output that's off.
#[test]
fn a_window_on_a_screen_enabled_again_after_its_monitors_were_off_gets_every_frame() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("eDP-1:1280x800,DP-1:1280x800".into()),
        ..Default::default()
    });
    let power = |s: &serde_json::Value, name: &str| {
        s["outputs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["name"] == name)
            .map(|o| (o["enabled"] == true, o["power"] == true))
    };
    assert!(pila.msg(&["action", "power-off-monitors"]).status.success());
    pila.wait("both off", |s| {
        power(s, "eDP-1") == Some((true, false)) && power(s, "DP-1") == Some((true, false))
    });
    pila.request(json!({ "cmd": "lid", "closed": true }));
    pila.wait("eDP-1 disabled", |s| !power(s, "eDP-1").unwrap().0);
    pila.move_to(1500.0, 400.0);
    pila.wait("DP-1 on", |s| power(s, "DP-1") == Some((true, true)));
    pila.request(json!({ "cmd": "lid", "closed": false }));
    pila.wait("eDP-1 enabled and on", |s| {
        power(s, "eDP-1") == Some((true, true))
    });
    pila.move_to(300.0, 400.0);
    let client = pila.client();
    let window = client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    pila.wait("on eDP-1", |s| {
        window_in(s, "a").is_some_and(|w| w["output"] == "eDP-1")
    });
    pila.settle();
    let done = frame_callbacks_in_two_and_a_half_seconds(&client, window);
    assert!(done > 10, "{done} frame callbacks in 2.5 s");
}

#[test]
fn a_dmabuf_buffer_ready_to_read_applies_at_once() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    client.set_auto_draw(window, false);
    let Some(buffer) = client.dmabuf_buffer((120, 90)) else {
        eprintln!("no render node: skipped");
        return;
    };
    let surface = client.surface(window);
    surface.attach(Some(&buffer), 0, 0);
    surface.damage_buffer(0, 0, 120, 90);
    surface.commit();
    client.flush();
    pila.wait("the dmabuf's size", |s| {
        let w = window_in(s, "a").unwrap();
        w["geometry"]["w"] == 120 && w["geometry"]["h"] == 90
    });
}

/// A surface's dmabuf feedback going between a plane's (scanout) and the
/// renderer's, as on bare metal when it goes on and off the screen as it
/// is, isn't sent the format table again when it's the same: each one is a
/// new fd in the client, and apps that keep them run out.
#[test]
fn dmabuf_feedback_switching_planes_sends_the_format_table_once() {
    use wayland_protocols::wp::linux_dmabuf::zv1::client::{
        zwp_linux_dmabuf_feedback_v1::ZwpLinuxDmabufFeedbackV1,
        zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1,
    };
    let mut pila = TestPila::start();
    // Without a render node (Mesa's software device, as in CI) there's no
    // feedback, and the global is version 3.
    let answer = pila.try_request(json!({ "cmd": "dmabuf_feedback", "scanout": false }));
    if answer["ok"] != true {
        eprintln!("no render node: skipped ({answer})");
        return;
    }
    let client = pila.client();
    let window = client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let manager: ZwpLinuxDmabufV1 = client.bind("zwp_linux_dmabuf_v1", 4);
    let _feedback: ZwpLinuxDmabufFeedbackV1 =
        manager.get_surface_feedback(&client.surface(window), &client.qh, "feedback".into());
    client.flush();
    client.wait_logged("feedback", "Done");
    let count = |event: &str| {
        client
            .logged("feedback")
            .iter()
            .filter(|e| e.starts_with(event))
            .count()
    };
    for scanout in [true, false, true, false, true, false] {
        pila.request(json!({ "cmd": "dmabuf_feedback", "scanout": scanout }));
    }
    client.roundtrip();
    assert_eq!(count("Done"), 7, "each feedback sent");
    assert_eq!(count("FormatTable"), 1, "format tables sent");
}

// --- wp-fifo (`commit_pacing.rs`) ---

/// A window that draws only when told to, with a wp-fifo object.
fn fifo_window(pila: &mut TestPila, client: &Client) -> common::client::Window {
    let window = client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    client.set_auto_draw(window, false);
    window
}

/// Commit a buffer of `size` that waits for the last barrier and sets one.
fn fifo_commit(client: &Client, window: common::client::Window, fifo: &WpFifoV1, size: (i32, i32)) {
    fifo.wait_barrier();
    fifo.set_barrier();
    client.draw(window, Some(size));
}

fn fifo_of(client: &Client, window: common::client::Window) -> WpFifoV1 {
    let manager: WpFifoManagerV1 = client.bind("wp_fifo_manager_v1", 1);
    manager.get_fifo(&client.surface(window), &client.qh, "fifo".to_string())
}

fn frames(state: &Value) -> u64 {
    state["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["frames"].as_u64().unwrap_or(0))
        .sum()
}

fn width_is(state: &Value, width: i64) -> bool {
    window_in(state, "a").is_some_and(|w| w["geometry"]["w"] == width)
}

#[test]
fn fifo_commits_reach_the_screen_one_per_frame() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = fifo_window(&mut pila, &client);
    let fifo = fifo_of(&client, window);
    let before = frames(&pila.state());
    const COMMITS: i32 = 10;
    for i in 1..=COMMITS {
        fifo_commit(&client, window, &fifo, (100 + i, 100));
    }
    client.flush();
    let state = pila.wait("the last commit", |s| width_is(s, 100 + COMMITS as i64));
    // Every commit had to be drawn before the next one applied.
    let drawn = frames(&state) - before;
    assert!(
        drawn >= COMMITS as u64 - 1,
        "{drawn} frames for {COMMITS} commits"
    );
}

#[test]
fn a_commit_without_fifo_isnt_held_back() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = fifo_window(&mut pila, &client);
    let fifo = fifo_of(&client, window);
    fifo.set_barrier();
    client.draw(window, Some((150, 100)));
    client.draw(window, Some((160, 100)));
    client.flush();
    pila.wait("the second commit", |s| width_is(s, 160));
}

#[test]
fn a_fifo_client_on_another_workspace_keeps_going() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = fifo_window(&mut pila, &client);
    let fifo = fifo_of(&client, window);
    pila.combo("Super+Shift+2");
    pila.wait("moved", |s| window_in(s, "a").unwrap()["workspace"] == 2);
    fifo_commit(&client, window, &fifo, (150, 100));
    fifo_commit(&client, window, &fifo, (160, 100));
    client.flush();
    // Nothing is drawn: the first barrier goes after a second.
    pila.wait("the second commit", |s| width_is(s, 160));
}

#[test]
fn a_minimized_fifo_client_keeps_going() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = fifo_window(&mut pila, &client);
    let fifo = fifo_of(&client, window);
    pila.combo("Super+n");
    pila.wait("minimized", |s| {
        window_in(s, "a").unwrap()["minimized"] == true
    });
    fifo_commit(&client, window, &fifo, (150, 100));
    fifo_commit(&client, window, &fifo, (160, 100));
    client.flush();
    pila.wait("the second commit", |s| width_is(s, 160));
}

#[test]
fn a_fifo_client_keeps_going_while_the_session_is_locked() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = fifo_window(&mut pila, &client);
    let fifo = fifo_of(&client, window);
    let locker = pila.client();
    let lock = locker.lock_session();
    let surf = locker.lock_surface(&lock, "HEADLESS-1", [255, 0, 0, 0]);
    locker.wait_surface_configured(surf);
    locker.wait_logged("lock", "Locked");
    fifo_commit(&client, window, &fifo, (150, 100));
    fifo_commit(&client, window, &fifo, (160, 100));
    client.flush();
    pila.wait("the second commit", |s| width_is(s, 160));
}

#[test]
fn a_fifo_client_going_away_with_commits_held_back_harms_nothing() {
    let mut pila = TestPila::start();
    let mut client = pila.client();
    let window = fifo_window(&mut pila, &client);
    let fifo = fifo_of(&client, window);
    pila.combo("Super+n");
    pila.wait("minimized", |s| {
        window_in(s, "a").unwrap()["minimized"] == true
    });
    fifo_commit(&client, window, &fifo, (150, 100));
    fifo_commit(&client, window, &fifo, (160, 100));
    client.flush();
    client.disconnect();
    pila.wait("the window gone", |s| window_in(s, "a").is_none());
    let other = pila.client();
    other.window("b").create();
    pila.wait_focus("b");
}

/// An unmapped window (a null buffer) committing with fifo barriers, as a
/// client hiding its window with a frame loop still going: its commits
/// aren't held forever (nothing presents them), and it maps again.
#[test]
fn fifo_commits_of_an_unmapped_window_go_on() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = fifo_window(&mut pila, &client);
    let fifo = fifo_of(&client, window);
    client.unmap(window);
    pila.wait("unmapped", |s| window_in(s, "a").is_none());
    let surface = client.surface(window);
    let started = std::time::Instant::now();
    for _ in 0..3 {
        fifo.wait_barrier();
        fifo.set_barrier();
        surface.attach(None, 0, 0);
        surface.commit();
    }
    client.flush();
    client.remap(window);
    pila.wait_window("a");
    let took = started.elapsed();
    assert!(took < Duration::from_secs(6), "mapped again after {took:?}");
}

/// A subsurface committing with fifo barriers under a window that's
/// unmapped: its commits go on, and the window shows the last once mapped
/// again.
#[test]
fn fifo_commits_of_a_subsurface_of_an_unmapped_window_go_on() {
    const SUB: [u8; 4] = [255, 255, 0, 255];
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let parent = client.surface(window);
    let (sub, _subsurface) = client.subsurface(&parent, "sub", (20, 20), (10, 10), SUB);
    parent.commit();
    client.flush();
    let manager: WpFifoManagerV1 = client.bind("wp_fifo_manager_v1", 1);
    let fifo = manager.get_fifo(&client.wl_surface_of(sub), &client.qh, "fifo".to_string());
    client.unmap(window);
    pila.wait("unmapped", |s| window_in(s, "a").is_none());
    for size in [20, 30, 40] {
        fifo.wait_barrier();
        fifo.set_barrier();
        client.repaint(sub, (size, size));
    }
    client.remap(window);
    let state = pila.wait_window("a");
    let (x, y, ..) = rect(&state["geometry"]);
    pila.wait_pixel(
        (x + 20 + 35) as f64,
        (y + 20 + 35) as f64,
        [255, 0, 255, 255],
    );
}

/// A commit with no new buffer in between doesn't clear a barrier: the
/// next one waiting for it still waits for a frame.
#[test]
fn an_empty_commit_doesnt_clear_a_fifo_barrier() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = fifo_window(&mut pila, &client);
    let fifo = fifo_of(&client, window);
    let surface = client.surface(window);
    let before = frames(&pila.state());
    const COMMITS: i32 = 6;
    for i in 1..=COMMITS {
        fifo_commit(&client, window, &fifo, (100 + i, 100));
        surface.commit();
    }
    client.flush();
    let state = pila.wait("the last commit", |s| width_is(s, 100 + COMMITS as i64));
    let drawn = frames(&state) - before;
    assert!(
        drawn >= COMMITS as u64 - 1,
        "{drawn} frames for {COMMITS} commits with a barrier"
    );
}

// --- wp-commit-timing (`commit_pacing.rs`) ---

fn commit_timer_of(client: &Client, window: common::client::Window) -> WpCommitTimerV1 {
    let manager: WpCommitTimingManagerV1 = client.bind("wp_commit_timing_manager_v1", 1);
    manager.get_timer(&client.surface(window), &client.qh, "timer".to_string())
}

fn set_timestamp(timer: &WpCommitTimerV1, at: Duration) {
    let secs = at.as_secs();
    timer.set_timestamp((secs >> 32) as u32, secs as u32, at.subsec_nanos());
}

#[test]
fn a_commit_with_a_timestamp_waits_for_it_on_an_idle_screen() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = fifo_window(&mut pila, &client);
    let timer = commit_timer_of(&client, window);
    let target = monotonic_now() + Duration::from_millis(400);
    set_timestamp(&timer, target);
    client.draw(window, Some((150, 100)));
    client.flush();
    pila.stays("held back", Duration::from_millis(250), |s| {
        !width_is(s, 150)
    });
    pila.wait("applied", |s| width_is(s, 150));
    // Applied for the frame that shows it: at most a refresh ahead.
    let period = Duration::from_micros(16_667);
    assert!(monotonic_now() + period >= target, "applied too early");
}

#[test]
fn a_commit_due_just_before_a_refresh_is_drawn_ahead_for_it() {
    // 2 Hz: a refresh every 500 ms, wide enough to tell when a frame is drawn.
    let period = Duration::from_millis(500);
    let mut pila = TestPila::start_with(Options {
        outputs: Some("SLOW:1280x800@2".into()),
        ..Default::default()
    });
    let client = pila.client();
    let window = fifo_window(&mut pila, &client);
    let presentation: WpPresentation = client.bind("wp_presentation", 2);
    let surface = client.surface(window);
    // A redraw to count the refreshes from: headless redraws are its vblanks.
    let _first = presentation.feedback(&surface, &client.qh, "first".into());
    client.draw(window, Some((140, 100)));
    client.flush();
    client.wait_logged("first", "Presented");
    let vblank = event_time(&client, "first", "Presented");
    // Due a little before the second refresh from it: the frame for that
    // refresh is drawn ahead (headless: drawn is presented), not once the
    // timestamp has passed.
    let target = vblank + 2 * period - Duration::from_millis(100);
    let timer = commit_timer_of(&client, window);
    set_timestamp(&timer, target);
    let _timed = presentation.feedback(&surface, &client.qh, "timed".into());
    client.draw(window, Some((150, 100)));
    client.flush();
    client.wait_logged("timed", "Presented");
    let shown = event_time(&client, "timed", "Presented");
    assert!(
        shown < target,
        "drawn {:?} after its timestamp",
        shown - target
    );
    assert!(shown + period >= target, "drawn more than a refresh early");
}

#[test]
fn a_commit_with_a_past_timestamp_applies_at_once() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = fifo_window(&mut pila, &client);
    let timer = commit_timer_of(&client, window);
    set_timestamp(&timer, monotonic_now() - Duration::from_secs(1));
    client.draw(window, Some((150, 100)));
    client.flush();
    pila.wait("applied", |s| width_is(s, 150));
}

#[test]
fn commits_with_timestamps_apply_in_order() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = fifo_window(&mut pila, &client);
    let timer = commit_timer_of(&client, window);
    let now = monotonic_now();
    set_timestamp(&timer, now + Duration::from_millis(100));
    client.draw(window, Some((150, 100)));
    set_timestamp(&timer, now + Duration::from_millis(200));
    client.draw(window, Some((160, 100)));
    client.flush();
    pila.wait("the last commit", |s| width_is(s, 160));
}

#[test]
fn a_timestamp_in_the_far_future_harms_nothing() {
    let mut pila = TestPila::start();
    let mut client = pila.client();
    let window = fifo_window(&mut pila, &client);
    let timer = commit_timer_of(&client, window);
    // The largest second count there is (one more would be negative: past).
    timer.set_timestamp(i32::MAX as u32, u32::MAX, 0);
    client.draw(window, Some((150, 100)));
    client.flush();
    pila.stays("held back", Duration::from_millis(100), |s| {
        !width_is(s, 150)
    });
    client.disconnect();
    pila.wait("the window gone", |s| window_in(s, "a").is_none());
    let other = pila.client();
    other.window("b").create();
    pila.wait_focus("b");
}

// --- linux-drm-syncobj (`handlers/compositor.rs`) ---

/// A DRM device for a test client's timelines.
struct DrmFile(std::fs::File);

impl std::os::fd::AsFd for DrmFile {
    fn as_fd(&self) -> std::os::fd::BorrowedFd<'_> {
        self.0.as_fd()
    }
}
impl smithay::reexports::drm::Device for DrmFile {}
impl smithay::reexports::drm::control::Device for DrmFile {}

/// A timeline a test client signals by hand, imported into pila.
struct Timeline {
    device: DrmFile,
    handle: smithay::reexports::drm::control::syncobj::Handle,
    object: WpLinuxDrmSyncobjTimelineV1,
}

impl Timeline {
    fn signal(&self, point: u64) {
        use smithay::reexports::drm::control::Device;
        self.device
            .syncobj_timeline_signal(&[self.handle], &[point])
            .unwrap();
    }

    fn signaled_up_to(&self) -> u64 {
        use smithay::reexports::drm::control::Device;
        let mut points = [0];
        self.device
            .syncobj_timeline_query(&[self.handle], &mut points, false)
            .unwrap();
        points[0]
    }
}

/// The surface's syncobj object and a timeline; `None` (the test is skipped)
/// where pila doesn't offer the protocol.
fn syncobj_of(
    client: &Client,
    window: common::client::Window,
) -> Option<(WpLinuxDrmSyncobjSurfaceV1, Timeline)> {
    use smithay::reexports::drm::control::Device;
    let Some(manager) =
        client.try_bind::<WpLinuxDrmSyncobjManagerV1>("wp_linux_drm_syncobj_manager_v1", 1)
    else {
        eprintln!("no linux-drm-syncobj: skipped");
        return None;
    };
    let node = common::protocols::render_node().expect("a render node, with the protocol offered");
    let device = DrmFile(
        std::fs::File::options()
            .read(true)
            .write(true)
            .open(node)
            .unwrap(),
    );
    let handle = device.create_syncobj(false).unwrap();
    let fd = device.syncobj_to_fd(handle, false).unwrap();
    let object = manager.import_timeline(fd.as_fd(), &client.qh, "timeline".to_string());
    let surface = manager.get_surface(&client.surface(window), &client.qh, "syncobj".to_string());
    client.flush();
    Some((
        surface,
        Timeline {
            device,
            handle,
            object,
        },
    ))
}

/// The connection fails with this error.
#[track_caller]
fn assert_syncobj_error(client: &Client, code: SyncobjError) {
    let error = client.wait_error();
    let expected = format!("Protocol error {} ", code as u32);
    assert!(error.contains(&expected), "{error}");
}

/// Attach a dmabuf of `size` with its sync points, and commit.
fn commit_with_points(
    client: &Client,
    window: common::client::Window,
    sync: &WpLinuxDrmSyncobjSurfaceV1,
    timeline: &Timeline,
    size: (i32, i32),
    (acquire, release): (u64, u64),
) {
    let buffer = client.dmabuf_buffer(size).expect("a dmabuf buffer");
    let surface = client.surface(window);
    surface.attach(Some(&buffer), 0, 0);
    surface.damage_buffer(0, 0, size.0, size.1);
    sync.set_acquire_point(&timeline.object, (acquire >> 32) as u32, acquire as u32);
    sync.set_release_point(&timeline.object, (release >> 32) as u32, release as u32);
    surface.commit();
    client.flush();
}

#[test]
fn a_commit_waits_for_its_acquire_point() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = fifo_window(&mut pila, &client);
    let Some((sync, timeline)) = syncobj_of(&client, window) else {
        return;
    };
    commit_with_points(&client, window, &sync, &timeline, (120, 90), (1, 2));
    pila.stays("held back", Duration::from_millis(150), |s| {
        !width_is(s, 120)
    });
    timeline.signal(1);
    pila.wait("applied", |s| width_is(s, 120));
}

#[test]
fn the_release_point_is_signaled_when_the_buffer_is_replaced() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = fifo_window(&mut pila, &client);
    let Some((sync, timeline)) = syncobj_of(&client, window) else {
        return;
    };
    timeline.signal(1);
    commit_with_points(&client, window, &sync, &timeline, (120, 90), (1, 2));
    pila.wait("the dmabuf", |s| width_is(s, 120));
    assert_eq!(timeline.signaled_up_to(), 1, "released while in use");
    client.draw(window, Some((130, 90)));
    client.flush();
    pila.wait("the next buffer", |s| width_is(s, 130));
    let started = std::time::Instant::now();
    while timeline.signaled_up_to() < 2 {
        assert!(started.elapsed() < TIMEOUT, "never released");
        std::thread::yield_now();
    }
}

#[test]
fn an_acquire_point_needs_a_release_point() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = fifo_window(&mut pila, &client);
    let Some((sync, timeline)) = syncobj_of(&client, window) else {
        return;
    };
    let buffer = client.dmabuf_buffer((120, 90)).expect("a dmabuf buffer");
    let surface = client.surface(window);
    client.expect_error();
    surface.attach(Some(&buffer), 0, 0);
    sync.set_acquire_point(&timeline.object, 0, 1);
    surface.commit();
    client.flush();
    assert_syncobj_error(&client, SyncobjError::NoReleasePoint);
}

#[test]
fn sync_points_need_a_dmabuf() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = fifo_window(&mut pila, &client);
    let Some((sync, timeline)) = syncobj_of(&client, window) else {
        return;
    };
    client.expect_error();
    sync.set_acquire_point(&timeline.object, 0, 1);
    sync.set_release_point(&timeline.object, 0, 2);
    client.draw(window, Some((130, 90)));
    client.flush();
    assert_syncobj_error(&client, SyncobjError::UnsupportedBuffer);
}
