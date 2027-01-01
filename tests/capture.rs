//! Screen capture: ext-image-copy-capture of outputs and windows, and
//! wlr-screencopy; the pixels, damage, constraints and sources going away.

mod common;

use std::time::{Duration, Instant};

use common::client::Window;
use common::protocols::{read_pixel, LayerSpec};
use common::*;
use wayland_client::protocol::wl_shm::Format;
use wayland_protocols::ext::{
    foreign_toplevel_list::v1::client::{
        ext_foreign_toplevel_handle_v1::ExtForeignToplevelHandleV1,
        ext_foreign_toplevel_list_v1::ExtForeignToplevelListV1,
    },
    image_capture_source::v1::client::{
        ext_foreign_toplevel_image_capture_source_manager_v1::ExtForeignToplevelImageCaptureSourceManagerV1,
        ext_image_capture_source_v1::ExtImageCaptureSourceV1,
    },
    image_copy_capture::v1::client::{
        ext_image_copy_capture_cursor_session_v1::{
            Error as CursorSessionError, ExtImageCopyCaptureCursorSessionV1,
        },
        ext_image_copy_capture_frame_v1::{Error as FrameError, ExtImageCopyCaptureFrameV1},
        ext_image_copy_capture_manager_v1::{
            ExtImageCopyCaptureManagerV1, Options as CaptureOptions,
        },
        ext_image_copy_capture_session_v1::ExtImageCopyCaptureSessionV1,
    },
};
use wayland_protocols::xdg::shell::client::xdg_popup::XdgPopup;
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::Layer, zwlr_layer_surface_v1::Anchor,
};
use wayland_protocols_wlr::screencopy::v1::client::{
    zwlr_screencopy_frame_v1::Error as ScreencopyError,
    zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1,
};

const RED: [u8; 4] = [255, 255, 0, 0];
/// `BACKGROUND` without its alpha, as `read_pixel` gives a pixel.
const BACKGROUND: [u8; 3] = [
    common::BACKGROUND[0],
    common::BACKGROUND[1],
    common::BACKGROUND[2],
];

fn window_source(client: &Client, app_id: &str) -> ExtImageCaptureSourceV1 {
    let _list: ExtForeignToplevelListV1 = client.bind("ext_foreign_toplevel_list_v1", 1);
    let text = format!("AppId {{ app_id: \"{app_id}\" }}");
    client.wait_logged("ext_toplevel", &text);
    let handle: ExtForeignToplevelHandleV1 = client.object("ext_toplevel", &text);
    let manager: ExtForeignToplevelImageCaptureSourceManagerV1 =
        client.bind("ext_foreign_toplevel_image_capture_source_manager_v1", 1);
    manager.create_source(&handle, &client.qh, "source".into())
}

/// A session on `source`; waits for its constraints, returns the buffer size.
fn session(
    client: &Client,
    source: &ExtImageCaptureSourceV1,
    tag: &str,
) -> (ExtImageCopyCaptureSessionV1, (i32, i32)) {
    session_with(client, source, CaptureOptions::empty(), tag)
}

/// `session`, with `options`.
fn session_with(
    client: &Client,
    source: &ExtImageCaptureSourceV1,
    options: CaptureOptions,
    tag: &str,
) -> (ExtImageCopyCaptureSessionV1, (i32, i32)) {
    let manager: ExtImageCopyCaptureManagerV1 = client.bind("ext_image_copy_capture_manager_v1", 1);
    let session = manager.create_session(source, options, &client.qh, tag.into());
    client.flush();
    client.wait_logged(tag, "Done");
    let size = client
        .logged(tag)
        .iter()
        .rev()
        .find_map(|e| {
            let rest = e.strip_prefix("BufferSize { width: ")?;
            let (w, rest) = rest.split_once(", height: ")?;
            Some((w.parse().ok()?, rest.trim_end_matches(" }").parse().ok()?))
        })
        .expect("a buffer size");
    (session, size)
}

/// Capture one frame into a new buffer of `size`; the frame and the buffer.
fn capture(
    client: &Client,
    session: &ExtImageCopyCaptureSessionV1,
    size: (i32, i32),
    tag: &str,
) -> (ExtImageCopyCaptureFrameV1, std::fs::File) {
    let frame = session.create_frame(&client.qh, tag.into());
    let (buffer, file) = client.capture_buffer(size, Format::Xrgb8888);
    frame.attach_buffer(&buffer);
    frame.damage_buffer(0, 0, size.0, size.1);
    frame.capture();
    client.flush();
    (frame, file)
}

#[test]
fn an_output_capture_has_the_screens_pixels() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").size(400, 300).color(RED).create();
    pila.wait_focus("a");
    let (x, y, ..) = pila.geometry("a");
    pila.settle();
    let source = client.output_source("HEADLESS-1");
    let (session, size) = session(&client, &source, "session");
    assert_eq!(size, (1280, 800));
    assert!(client.has_logged("session", "ShmFormat"));
    let (_frame, file) = capture(&client, &session, size, "frame");
    client.wait_logged("frame", "Ready");
    assert_eq!(
        read_pixel(&file, 1280, (x + 50) as i32, (y + 50) as i32),
        [255, 0, 0]
    );
    assert_eq!(read_pixel(&file, 1280, 5, 795), BACKGROUND);
    // Upright: the top of the frame is the top of the screen.
    assert_eq!(
        read_pixel(&file, 1280, (x + 50) as i32, (y - 40) as i32),
        BACKGROUND
    );
}

/// How many copies into memory that may be new (a client's shm buffer, a
/// screenshot's) were written on the copy thread, off the event loop: the
/// first write into such memory faults its pages in, 9 ms of an 8 MB frame
/// on bare metal.
fn copies_off_loop(state: &Value) -> u64 {
    state["copies"]["off_loop"]
        .as_u64()
        .expect("copies off_loop")
}

#[test]
fn a_capture_into_shm_is_written_off_the_event_loop() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").size(400, 300).color(RED).create();
    pila.wait_focus("a");
    let (x, y, ..) = pila.geometry("a");
    let before = copies_off_loop(&pila.settle());
    let source = client.output_source("HEADLESS-1");
    let (session, size) = session(&client, &source, "session");
    let (_frame, file) = capture(&client, &session, size, "frame");
    client.wait_logged("frame", "Ready");
    assert_eq!(copies_off_loop(&pila.state()), before + 1);
    assert_eq!(
        read_pixel(&file, 1280, (x + 50) as i32, (y + 50) as i32),
        [255, 0, 0]
    );
}

/// The first capture written off the event loop starts the copy thread,
/// whose channel back to the loop takes a descriptor: out of them, Pila
/// copies on the event loop instead, and doesn't crash.
#[test]
fn a_first_capture_with_no_file_descriptors_left_doesnt_crash_pila() {
    let mut pila = TestPila::start();
    let gone = pila.client();
    gone.roundtrip();
    let client = pila.client();
    client.window("a").size(400, 300).color(RED).create();
    pila.wait_focus("a");
    let (x, y, ..) = pila.geometry("a");
    pila.settle();
    let source = client.output_source("HEADLESS-1");
    let (session, size) = session(&client, &source, "session");
    let frame = session.create_frame(&client.qh, "frame".into());
    let (buffer, file) = client.capture_buffer(size, Format::Xrgb8888);
    frame.attach_buffer(&buffer);
    frame.damage_buffer(0, 0, size.0, size.1);
    client.flush();
    client.roundtrip();
    pila.settle();
    // A descriptor Pila closes below others leaves a hole a new one takes,
    // whatever the count: a client gone before the one that captures.
    let open = || {
        std::fs::read_dir(format!("/proc/{}/fd", pila.pid()))
            .unwrap()
            .count()
    };
    let before = open();
    drop(gone);
    let started = Instant::now();
    while open() >= before {
        assert!(
            started.elapsed() < TIMEOUT,
            "the first client's socket stayed open"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    // To what it has open, again while it closes some (a thread's ending).
    for _ in 0..5 {
        pila.limit_open_files(0);
        std::thread::sleep(Duration::from_millis(20));
    }
    frame.capture();
    client.flush();
    client.wait_logged("frame", "Ready");
    pila.wait_log("capture: no copy thread; copying on the event loop");
    assert!(pila.alive(), "{}", pila.log_tail());
    assert_eq!(
        read_pixel(&file, 1280, (x + 50) as i32, (y + 50) as i32),
        [255, 0, 0]
    );
}

/// A client that truncates its buffer's file after making it (the pages
/// Pila maps are gone) is disconnected with a protocol error on that
/// buffer when its capture is copied, as for a surface's buffer; Pila isn't
/// crashed by the copy's fault, and another client's capture works.
#[test]
fn a_capture_into_a_truncated_shm_buffer_ends_its_client_not_pila() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").size(400, 300).color(RED).create();
    pila.wait_focus("a");
    let (x, y, ..) = pila.geometry("a");
    pila.settle();
    let capturer = pila.client();
    let source = capturer.output_source("HEADLESS-1");
    let (truncated_session, size) = session(&capturer, &source, "session");
    let frame = truncated_session.create_frame(&capturer.qh, "truncated".into());
    let (buffer, file) = capturer.capture_buffer(size, Format::Xrgb8888);
    frame.attach_buffer(&buffer);
    frame.damage_buffer(0, 0, size.0, size.1);
    capturer.flush();
    capturer.roundtrip();
    file.set_len(0).unwrap();
    capturer.expect_error();
    frame.capture();
    capturer.flush();
    let error = capturer.wait_error();
    assert!(error.contains("on object wl_buffer"), "{error}");

    let other = pila.client();
    let source = other.output_source("HEADLESS-1");
    let (session, size) = session(&other, &source, "session");
    let (_frame, file) = capture(&other, &session, size, "whole");
    other.wait_logged("whole", "Ready");
    assert!(pila.alive());
    assert_eq!(
        read_pixel(&file, 1280, (x + 50) as i32, (y + 50) as i32),
        [255, 0, 0]
    );
}

#[test]
fn a_window_its_client_fades_is_faded_in_a_capture() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("a").size(400, 300).color(RED).create();
    pila.wait_focus("a");
    client.set_auto_draw(window, false);
    let (x, y, ..) = pila.geometry("a");
    let surface = client.surface(window);
    client.fade(&surface, 0.5);
    surface.commit();
    client.flush();
    client.roundtrip();
    pila.settle();
    let source = client.output_source("HEADLESS-1");
    let (session, size) = session(&client, &source, "session");
    let (_frame, file) = capture(&client, &session, size, "frame");
    client.wait_logged("frame", "Ready");
    let pixel = read_pixel(&file, 1280, (x + 50) as i32, (y + 50) as i32);
    let half = |c: u8, d: u8| ((c as i32 + d as i32) / 2) as u8;
    let expected = [
        half(255, BACKGROUND[0]),
        half(0, BACKGROUND[1]),
        half(0, BACKGROUND[2]),
    ];
    assert!(
        pixel
            .iter()
            .zip(expected)
            .all(|(a, b)| (*a as i32 - b as i32).abs() <= 3),
        "{pixel:?}, not about {expected:?}"
    );
}

#[test]
fn a_window_capture_has_only_the_window() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").size(400, 300).color(RED).create();
    pila.wait_window("a");
    // Another window on top of it.
    client
        .window("cover")
        .size(400, 300)
        .color([255, 0, 0, 255])
        .create();
    pila.wait_focus("cover");
    pila.settle();
    let source = window_source(&client, "a");
    let (session, size) = session(&client, &source, "session");
    // Its geometry, without the title bar.
    assert_eq!(size, (400, 300));
    let (_frame, file) = capture(&client, &session, size, "frame");
    client.wait_logged("frame", "Ready");
    for (px, py) in [(1, 1), (200, 150), (398, 298)] {
        assert_eq!(read_pixel(&file, 400, px, py), [255, 0, 0], "at {px},{py}");
    }
}

/// A window wider than any texture a GPU can draw (up to
/// `surface_limits::MAX_EXTENT` a client may make) is captured scaled down
/// to fit `capture::MAX_SIDE`, its shape kept, not at a size whose buffer
/// overflows the arithmetic or the memory.
#[test]
fn a_window_too_large_to_capture_whole_is_captured_scaled_down() {
    // 20000 by 200 pixels at scale 2, from a buffer a GPU can take.
    let mut pila = TestPila::with_config("[[output]]\nname = \"HEADLESS-1\"\nscale = 2\n");
    let client = pila.client();
    client.window("wide").size(10000, 100).color(RED).create();
    pila.wait_window("wide");
    pila.settle();
    let source = window_source(&client, "wide");
    let (session, size) = session(&client, &source, "session");
    assert_eq!(size, (16384, 164), "the buffer size offered");
    let (_frame, file) = capture(&client, &session, size, "frame");
    client.wait_logged("frame", "Ready");
    assert_eq!(read_pixel(&file, size.0, 8000, 80), [255, 0, 0]);
}

#[test]
fn a_later_frame_waits_for_damage() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client.window("a").size(400, 300).color(RED).create();
    pila.wait_focus("a");
    pila.settle();
    let source = window_source(&client, "a");
    let (session, size) = session(&client, &source, "session");
    let (first, _) = capture(&client, &session, size, "first");
    client.wait_logged("first", "Ready");
    // One frame at a time per session.
    first.destroy();
    let (_second, file) = capture(&client, &session, size, "second");
    std::thread::sleep(Duration::from_millis(200));
    client.roundtrip();
    assert!(
        !client.has_logged("second", "Ready"),
        "a frame without damage"
    );
    client.with_window(a, |w| w.color = [255, 0, 255, 0]);
    client.draw(a, None);
    client.wait_logged("second", "Ready");
    assert_eq!(read_pixel(&file, 400, 200, 150), [0, 255, 0]);
}

/// Capture `window` the way a screen share does while its client animates:
/// a frame callback with every commit, the next capture asked for after
/// each frame copied. How long six such frames took.
fn share_six_frames(
    client: &Client,
    window: Window,
    session: &ExtImageCopyCaptureSessionV1,
    size: (i32, i32),
) -> Duration {
    let surface = client.surface(window);
    let started = std::time::Instant::now();
    for n in 0..6 {
        let callback = format!("callback{n}");
        let _callback = surface.frame(&client.qh, callback.clone());
        client.draw(window, None);
        let tag = format!("frame{n}");
        let (frame, _) = capture(client, session, size, &tag);
        client.wait_logged(&callback, "Done");
        client.wait_logged(&tag, "Ready");
        frame.destroy();
    }
    started.elapsed()
}

/// A window session whose first frame is copied already.
fn shared_window(client: &Client, app_id: &str) -> (ExtImageCopyCaptureSessionV1, (i32, i32)) {
    let source = window_source(client, app_id);
    let (session, size) = session(client, &source, "session");
    let (first, _) = capture(client, &session, size, "first");
    client.wait_logged("first", "Ready");
    first.destroy();
    (session, size)
}

#[test]
fn a_covered_window_being_captured_keeps_its_frame_rate() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    client.window("cover").fullscreen().create();
    pila.wait("the cover", |s| {
        window_in(s, "cover").is_some_and(|w| rect(&w["geometry"]) == (0, 0, 1280, 800))
    });
    pila.settle();
    let (session, size) = shared_window(&client, "a");
    // Paced by the screen it would get one frame callback a second: at
    // least 5 s.
    let took = share_six_frames(&client, window, &session, size);
    assert!(took < Duration::from_secs(4), "6 frames in {took:?}");
}

/// A window on a monitor that's off is shown nowhere: shared, it gets its
/// frames at the share's pace, as a covered one does, not once a second.
#[test]
fn a_window_on_a_monitor_turned_off_being_captured_keeps_its_frame_rate() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let (session, size) = shared_window(&client, "a");
    pila.msg(&["action", "power-off-monitors"]);
    pila.wait("off", |s| s["outputs"][0]["power"] == false);
    pila.settle();
    let took = share_six_frames(&client, window, &session, size);
    assert!(took < Duration::from_secs(4), "6 frames in {took:?}");
}

/// A monitor turned off draws no frames to time a capture by (`grim` from a
/// sleep hook, after the monitors went off): it's captured all the same,
/// and again with a change, as with a screencopy.
#[test]
fn an_output_turned_off_is_captured() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("a").size(400, 300).color(RED).create();
    pila.wait_focus("a");
    let (x, y, ..) = pila.geometry("a");
    pila.msg(&["action", "power-off-monitors"]);
    pila.wait("off", |s| s["outputs"][0]["power"] == false);
    pila.settle();
    let source = client.output_source("HEADLESS-1");
    let (session, size) = session(&client, &source, "session");
    let (first, file) = capture(&client, &session, size, "first");
    client.wait_logged("first", "Ready");
    assert_eq!(
        read_pixel(&file, size.0, (x + 50) as i32, (y + 50) as i32),
        [255, 0, 0]
    );
    first.destroy();
    // The next, once something changed.
    let (_second, file) = capture(&client, &session, size, "second");
    client.with_window(window, |w| w.color = [255, 0, 255, 0]);
    client.draw(window, None);
    client.wait_logged("second", "Ready");
    assert_eq!(
        read_pixel(&file, size.0, (x + 50) as i32, (y + 50) as i32),
        [0, 255, 0]
    );
}

#[test]
fn a_minimized_window_being_captured_keeps_drawing() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let (session, size) = shared_window(&client, "a");
    client.request(window, |t| t.set_minimized());
    pila.wait("minimized", |s| {
        window_in(s, "a").unwrap()["minimized"] == true
    });
    let took = share_six_frames(&client, window, &session, size);
    assert!(took < Duration::from_secs(4), "6 frames in {took:?}");
}

/// A window a capture shows isn't suspended, however hidden; once the
/// capture ends, it is.
#[test]
fn a_minimized_window_being_captured_is_not_suspended() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let (session, _) = shared_window(&client, "a");
    client.request(window, |t| t.set_minimized());
    pila.wait("minimized", |s| {
        window_in(s, "a").unwrap()["minimized"] == true
    });
    pila.stays("not suspended", Duration::from_secs(4), |s| {
        window_in(s, "a").unwrap()["suspended"] == false
    });
    session.destroy();
    client.flush();
    pila.wait("suspended", |s| {
        window_in(s, "a").unwrap()["suspended"] == true
    });
}

/// A window minimized right after a frame of it was captured on screen
/// still gets its next frame: off every output, nothing draws once that
/// refresh (the last frame's time) is past, so the frame can't wait for a
/// redraw to be tried again.
#[test]
fn a_window_minimized_right_after_a_frame_gets_the_next() {
    // Slow, to minimize it well before the refresh the first frame is for.
    let mut pila = TestPila::start_with(Options {
        outputs: Some("SLOW:640x480@1".into()),
        ..Default::default()
    });
    let client = pila.client();
    let window = client.window("a").size(200, 150).create();
    pila.wait_focus("a");
    let source = window_source(&client, "a");
    let (session, size) = session(&client, &source, "session");
    pila.settle();
    // Still for longer than a refresh: minimizing it is drawn at once, the
    // last thing drawn.
    std::thread::sleep(Duration::from_millis(1200));
    let (first, _) = capture(&client, &session, size, "first");
    client.wait_logged("first", "Ready");
    first.destroy();
    client.request(window, |t| t.set_minimized());
    client.draw(window, None);
    let (_frame, _) = capture(&client, &session, size, "hidden");
    pila.wait("minimized", |s| {
        window_in(s, "a").unwrap()["minimized"] == true
    });
    client.wait_logged("hidden", "Ready");
    assert!(
        presentation_time(&client, "hidden") > presentation_time(&client, "first"),
        "not presented after the frame before"
    );
}

#[test]
fn a_window_on_another_workspace_being_captured_keeps_drawing() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    let (session, size) = shared_window(&client, "a");
    pila.combo("Super+2");
    pila.wait("workspace 2", |s| s["workspace"] == 2);
    let took = share_six_frames(&client, window, &session, size);
    assert!(took < Duration::from_secs(4), "6 frames in {took:?}");
}

#[test]
fn a_failed_copy_doesnt_lose_the_next_frame() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client.window("a").size(400, 300).color(RED).create();
    pila.wait_focus("a");
    pila.settle();
    let (session, size) = shared_window(&client, "a");
    // A change, copied into a buffer that doesn't fit: that frame fails.
    let (failed, _) = capture(&client, &session, (100, 100), "failed");
    client.with_window(a, |w| w.color = [255, 0, 255, 0]);
    client.draw(a, None);
    client.wait_logged("failed", "BufferConstraints");
    failed.destroy();
    // The change was never delivered: the next frame has it, with the
    // screen still.
    let (_next, file) = capture(&client, &session, size, "next");
    client.wait_logged("next", "Ready");
    assert_eq!(read_pixel(&file, 400, 200, 150), [0, 255, 0]);
}

/// A frame destroyed while its copy is on its way (a recorder paused, one
/// making new buffers) delivers nothing: what it carried is in the next,
/// though nothing changes on the screen since.
#[test]
fn a_frame_destroyed_while_copied_doesnt_lose_the_next() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").size(400, 300).color(RED).create();
    pila.wait_focus("a");
    pila.settle();
    let source = window_source(&client, "a");
    let (session, size) = session(&client, &source, "session");
    pila.request(json!({"cmd": "delay_copies", "ms": 600}));
    let (dropped, _) = capture(&client, &session, size, "dropped");
    pila.wait("its copy waiting behind the test's", |s| {
        s["copies"]["waiting"] == 2
    });
    dropped.destroy();
    // Asked for before the first one's copy ends, and still answered.
    let (_next, file) = capture(&client, &session, size, "next");
    client.wait_logged("next", "Ready");
    assert!(!client.has_logged("dropped", "Ready"));
    let whole = format!(
        "Damage {{ x: 0, y: 0, width: {}, height: {} }}",
        size.0, size.1
    );
    assert!(
        client.has_logged("next", &whole),
        "{:?}",
        client.logged("next")
    );
    let [_, r, g, b] = RED;
    assert_eq!(read_pixel(&file, size.0, 200, 150), [r, g, b]);
}

/// The same for wlr-screencopy's `copy_with_damage`.
#[test]
fn a_screencopy_destroyed_while_copied_doesnt_lose_the_next() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").size(400, 300).color(RED).create();
    pila.wait_focus("a");
    pila.settle();
    let manager: ZwlrScreencopyManagerV1 = client.bind("zwlr_screencopy_manager_v1", 3);
    let output = client.output("HEADLESS-1");
    pila.request(json!({"cmd": "delay_copies", "ms": 600}));
    let dropped = client.screencopy_frame(&manager, &output, None, "dropped");
    let (buffer, _) = client.capture_buffer((1280, 800), Format::Xrgb8888);
    dropped.copy_with_damage(&buffer);
    pila.wait("its copy waiting behind the test's", |s| {
        s["copies"]["waiting"] == 2
    });
    dropped.destroy();
    let next = client.screencopy_frame(&manager, &output, None, "next");
    let (buffer, _) = client.capture_buffer((1280, 800), Format::Xrgb8888);
    next.copy_with_damage(&buffer);
    client.flush();
    client.wait_logged("next", "Ready");
    assert!(!client.has_logged("dropped", "Ready"));
    assert!(client.has_logged("next", "width: 1280, height: 800"));
}

/// A session destroyed with a frame waiting for a change: the frame is told
/// it failed, or its client would wait for it (and keep its buffer) for good.
#[test]
fn destroying_a_session_fails_the_frame_it_left_waiting() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").size(400, 300).color(RED).create();
    pila.wait_focus("a");
    pila.settle();
    let (session, size) = shared_window(&client, "a");
    let (first, _) = capture(&client, &session, size, "first");
    client.wait_logged("first", "Ready");
    first.destroy();
    let (_waiting, _) = capture(&client, &session, size, "waiting");
    client.roundtrip();
    pila.settle();
    client.roundtrip();
    assert!(!client.has_logged("waiting", "Ready"));
    session.destroy();
    client.flush();
    client.wait_logged("waiting", "Stopped");
}

#[test]
fn an_output_is_captured_into_a_dmabuf() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").size(400, 300).color(RED).create();
    pila.wait_focus("a");
    pila.settle();
    let source = client.output_source("HEADLESS-1");
    let (session, size) = session(&client, &source, "session");
    // A dma-buf, which GPUs render to; none without one (CI).
    if !client.has_logged("session", "DmabufFormat") {
        return;
    }
    let Some(buffer) = client.dmabuf_buffer(size) else {
        return;
    };
    let frame = session.create_frame(&client.qh, "frame".into());
    frame.attach_buffer(&buffer);
    frame.damage_buffer(0, 0, size.0, size.1);
    frame.capture();
    client.flush();
    client.wait_logged("frame", "Ready");
}

/// A dma-buf of another size than the session's fails its frame for its
/// constraints (wlr-screencopy's the same: a protocol error there, as for
/// shm), and one of the right size then is copied into.
#[test]
fn a_dmabuf_of_the_wrong_size_fails() {
    let mut pila = TestPila::start();
    let client = pila.client();
    pila.settle();
    let source = client.output_source("HEADLESS-1");
    let (session, size) = session(&client, &source, "session");
    if !client.has_logged("session", "DmabufFormat") {
        return;
    }
    let Some(small) = client.dmabuf_buffer((size.0 / 2, size.1 / 2)) else {
        return;
    };
    let frame = session.create_frame(&client.qh, "small".into());
    frame.attach_buffer(&small);
    frame.damage_buffer(0, 0, size.0, size.1);
    frame.capture();
    client.flush();
    client.wait_logged("small", "BufferConstraints");
    frame.destroy();
    let buffer = client
        .dmabuf_buffer(size)
        .expect("a dma-buf of the screen's size");
    let frame = session.create_frame(&client.qh, "whole".into());
    frame.attach_buffer(&buffer);
    frame.damage_buffer(0, 0, size.0, size.1);
    frame.capture();
    client.flush();
    client.wait_logged("whole", "Ready");
    assert_eq!(client.error(), None);
}

#[test]
fn capture_textures_are_kept_while_captures_go_on() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client.window("a").size(400, 300).color(RED).create();
    pila.wait_focus("a");
    pila.settle();
    let textures = |s: &Value| s["capture"]["textures"].as_u64().unwrap();
    // An output and a window: a texture for each size.
    let output = client.output_source("HEADLESS-1");
    let (screen, screen_size) = session(&client, &output, "screen");
    let (frame, _) = capture(&client, &screen, screen_size, "screen_frame");
    client.wait_logged("screen_frame", "Ready");
    frame.destroy();
    let (window, window_size) = shared_window(&client, "a");
    pila.wait("two textures", |s| textures(s) == 2);
    // Another frame of the screen reuses its texture, and has the change.
    client.with_window(a, |w| w.color = [255, 0, 255, 0]);
    client.draw(a, None);
    let (frame, file) = capture(&client, &screen, screen_size, "screen_again");
    client.wait_logged("screen_again", "Ready");
    frame.destroy();
    let (x, y, ..) = pila.geometry("a");
    assert_eq!(
        read_pixel(&file, 1280, (x + 50) as i32, (y + 50) as i32),
        [0, 255, 0]
    );
    assert_eq!(textures(&pila.settle()), 2);
    // No capture left: they go at the next frame.
    screen.destroy();
    window.destroy();
    let _ = window_size;
    client.draw(a, None);
    pila.wait("no texture", |s| textures(s) == 0);
}

/// The presentation time a frame got, from its logged event.
fn presentation_time(client: &Client, tag: &str) -> Duration {
    event_time(client, tag, "PresentationTime")
}

#[test]
fn a_frame_is_presented_at_the_next_refresh() {
    // At 1 Hz, the next refresh is long after the frame is copied and sent.
    let mut pila = TestPila::start_with(Options {
        outputs: Some("SLOW:1280x800@1".into()),
        ..Default::default()
    });
    let client = pila.client();
    client.window("a").size(400, 300).color(RED).create();
    pila.wait_focus("a");
    let source = client.output_source("SLOW");
    let (session, size) = session(&client, &source, "session");
    let (_frame, _) = capture(&client, &session, size, "frame");
    client.wait_logged("frame", "Ready");
    let received = monotonic_now();
    // When it shows on the output, not when it was copied (before the
    // client got it).
    let shown = presentation_time(&client, "frame");
    assert!(
        shown > received + Duration::from_millis(300),
        "presented {:?} after the client got it",
        shown.checked_sub(received)
    );
}

#[test]
fn a_buffer_of_the_wrong_size_fails() {
    let pila = TestPila::start();
    let client = pila.client();
    let source = client.output_source("HEADLESS-1");
    let (session, _) = session(&client, &source, "session");
    let (_frame, _) = capture(&client, &session, (100, 100), "frame");
    client.wait_logged("frame", "BufferConstraints");
    let _ = pila;
}

/// A frame is used once: what comes after `capture`, or a `capture` with
/// no buffer, is a protocol error (each on a client of its own, since the
/// error ends its connection).
#[test]
fn a_frame_misused_is_a_protocol_error() {
    let pila = TestPila::start();
    type Misuse = fn(&Client, &ExtImageCopyCaptureFrameV1, (i32, i32));
    let cases: [(&str, FrameError, Misuse); 5] = [
        (
            "damage of no size",
            FrameError::InvalidBufferDamage,
            |_, frame, _| frame.damage_buffer(-1, 0, 10, 10),
        ),
        (
            "attach after capture",
            FrameError::AlreadyCaptured,
            |client, frame, size| {
                frame.capture();
                frame.attach_buffer(&client.capture_buffer(size, Format::Xrgb8888).0);
            },
        ),
        (
            "damage after capture",
            FrameError::AlreadyCaptured,
            |_, frame, size| {
                frame.capture();
                frame.damage_buffer(0, 0, size.0, size.1);
            },
        ),
        (
            "capture sent twice",
            FrameError::AlreadyCaptured,
            |_, frame, _| {
                frame.capture();
                frame.capture();
            },
        ),
        (
            "capture without a buffer",
            FrameError::NoBuffer,
            |_, _, _| {},
        ),
    ];
    for (what, code, misuse) in cases {
        let client = pila.client();
        let source = client.output_source("HEADLESS-1");
        let (session, size) = session(&client, &source, "session");
        let frame = session.create_frame(&client.qh, "frame".into());
        // A buffer for all but the last case, which captures without one.
        let buffer = (what != "capture without a buffer")
            .then(|| client.capture_buffer(size, Format::Xrgb8888));
        if let Some((buffer, _)) = &buffer {
            frame.attach_buffer(buffer);
        } else {
            client.expect_error();
            frame.capture();
        }
        if buffer.is_some() {
            client.expect_error();
            misuse(&client, &frame, size);
        }
        client.flush();
        let error = client.wait_error();
        let expected = format!(
            "Protocol error {} on object ext_image_copy_capture_frame_v1",
            code as u32
        );
        assert!(error.contains(&expected), "{what}: {error}");
    }
}

/// A session takes one frame at a time: a second one while the first is
/// alive is a protocol error, and so is a session asked for with options
/// the protocol doesn't have.
#[test]
fn a_session_misused_is_a_protocol_error() {
    use wayland_protocols::ext::image_copy_capture::v1::client::{
        ext_image_copy_capture_manager_v1::Error as ManagerError,
        ext_image_copy_capture_session_v1::Error as SessionError,
    };
    let pila = TestPila::start();

    let client = pila.client();
    let source = client.output_source("HEADLESS-1");
    let (session, _) = session(&client, &source, "session");
    let _first = session.create_frame(&client.qh, "first".into());
    client.expect_error();
    let _second = session.create_frame(&client.qh, "second".into());
    client.flush();
    let error = client.wait_error();
    let expected = format!(
        "Protocol error {} on object ext_image_copy_capture_session_v1",
        SessionError::DuplicateFrame as u32
    );
    assert!(error.contains(&expected), "{error}");

    let client = pila.client();
    let source = client.output_source("HEADLESS-1");
    let manager: ExtImageCopyCaptureManagerV1 = client.bind("ext_image_copy_capture_manager_v1", 1);
    client.expect_error();
    let _session = manager.create_session(
        &source,
        CaptureOptions::from_bits_retain(0x100),
        &client.qh,
        "session".into(),
    );
    client.flush();
    let error = client.wait_error();
    let expected = format!(
        "Protocol error {} on object ext_image_copy_capture_manager_v1",
        ManagerError::InvalidOption as u32
    );
    assert!(error.contains(&expected), "{error}");
}

/// Pila doesn't capture the pointer apart (clients ask for it painted
/// in): a cursor session's capture session is stopped from the start, and
/// its frames fail. Asking for that session twice is a protocol error.
#[test]
fn a_cursor_session_is_stopped_from_the_start() {
    let pila = TestPila::start();
    let client = pila.client();
    let source = client.output_source("HEADLESS-1");
    let manager: ExtImageCopyCaptureManagerV1 = client.bind("ext_image_copy_capture_manager_v1", 1);
    let pointer = client.lock().pointer.clone().expect("a pointer");
    let cursor: ExtImageCopyCaptureCursorSessionV1 =
        manager.create_pointer_cursor_session(&source, &pointer, &client.qh, "cursor".into());
    let session = cursor.get_capture_session(&client.qh, "session".into());
    client.flush();
    client.wait_logged("session", "Stopped");
    let frame = session.create_frame(&client.qh, "frame".into());
    let (buffer, _file) = client.capture_buffer((64, 64), Format::Xrgb8888);
    frame.attach_buffer(&buffer);
    frame.capture();
    client.flush();
    client.wait_logged("frame", "Failed");
    assert!(
        client.has_logged("frame", "Stopped"),
        "{:?}",
        client.logged("frame")
    );
    client.expect_error();
    let _again = cursor.get_capture_session(&client.qh, "again".into());
    client.flush();
    let error = client.wait_error();
    let expected = format!(
        "Protocol error {} on object ext_image_copy_capture_cursor_session_v1",
        CursorSessionError::DuplicateSession as u32
    );
    assert!(error.contains(&expected), "{error}");
}

#[test]
fn closing_the_window_stops_its_session() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client.window("a").create();
    pila.wait_window("a");
    let source = window_source(&client, "a");
    let (session, size) = session(&client, &source, "session");
    let (first, _) = capture(&client, &session, size, "first");
    client.wait_logged("first", "Ready");
    first.destroy();
    // A frame waiting for damage when the window goes.
    let (_second, _) = capture(&client, &session, size, "second");
    client.destroy(a);
    client.wait_logged("session", "Stopped");
}

#[test]
fn closing_the_window_stops_an_idle_session() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client.window("a").create();
    pila.wait_window("a");
    let source = window_source(&client, "a");
    let (_session, _) = session(&client, &source, "session");
    client.destroy(a);
    client.wait_logged("session", "Stopped");
}

#[test]
fn unplugging_the_output_stops_its_session() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1024x768".into()),
        ..Default::default()
    });
    let client = pila.client();
    let source = client.output_source("B");
    let (_session, size) = session(&client, &source, "session");
    assert_eq!(size, (1024, 768));
    pila.request(json!({ "cmd": "output_remove", "name": "B" }));
    client.wait_logged("session", "Stopped");
}

#[test]
fn a_scaled_output_is_captured_at_its_pixel_size() {
    let pila = TestPila::with_config("[[output]]\nname = \"HEADLESS-1\"\nscale = 2\n");
    let client = pila.client();
    let source = client.output_source("HEADLESS-1");
    let (_session, size) = session(&client, &source, "session");
    assert_eq!(size, (1280, 800));
}

#[test]
fn a_window_leaving_the_screen_keeps_its_capture_scale() {
    let mut pila = TestPila::with_config("[[output]]\nname = \"HEADLESS-1\"\nscale = 2\n");
    let client = pila.client();
    let a = client.window("a").size(400, 300).color(RED).create();
    pila.wait_focus("a");
    pila.settle();
    let source = window_source(&client, "a");
    let (session, size) = session(&client, &source, "session");
    assert_eq!(size, (800, 600));
    let (first, _) = capture(&client, &session, size, "first");
    client.wait_logged("first", "Ready");
    first.destroy();
    // Minimized, it's still drawn at that scale: the share goes on at the
    // same size, with no new constraints.
    client.request(a, |t| t.set_minimized());
    pila.wait("minimized", |s| {
        window_in(s, "a").unwrap()["minimized"] == true
    });
    // A change, then the next frame: it has the change.
    client.with_window(a, |w| w.color = [255, 0, 255, 0]);
    client.draw(a, None);
    let (_next, file) = capture(&client, &session, size, "next");
    client.wait_logged("next", "Ready");
    assert!(!client.has_logged("next", "BufferConstraints"));
    assert_eq!(read_pixel(&file, 800, 400, 300), [0, 255, 0]);
}

/// A window captured with the cursor, minimized: its capture goes on, but
/// the pointer is over no part of it, so no cursor shows in it (it showed
/// where the pointer was on the screen, as if the window were at 0,0).
#[test]
fn a_minimized_window_captured_with_the_cursor_shows_none() {
    const WHITE: [u8; 4] = [255, 255, 255, 255];
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client.window("a").size(400, 300).color(RED).create();
    pila.wait_focus("a");
    pila.settle();
    let source = window_source(&client, "a");
    let (session, size) = session_with(&client, &source, CaptureOptions::PaintCursors, "session");
    client.request(a, |t| t.set_minimized());
    pila.wait("minimized", |s| {
        window_in(s, "a").unwrap()["minimized"] == true
    });
    // Another window under the pointer, with a cursor of its own: 16 px of
    // white from the hotspot, inside where `a` would be at the screen's
    // corner.
    let other = pila.client();
    other.window("b").size(1200, 700).create();
    pila.wait_focus("b");
    pila.move_to(200.0, 200.0);
    other.wait("pointer enter", |s| s.pointer_name.as_deref() == Some("b"));
    let serial = other.lock().pointer_enter_serial;
    let cursor = {
        let compositor = other.lock().compositor.clone().unwrap();
        let surface = compositor.create_surface(&other.qh, ());
        let shm = other.lock().shm.clone().unwrap();
        common::client::paint(&shm, &other.qh, &surface, WHITE, (16, 16));
        surface
    };
    let pointer = other.lock().pointer.clone().expect("a pointer");
    pointer.set_cursor(serial, Some(&cursor), 0, 0);
    other.flush();
    pila.wait("the client's cursor", |s| {
        s["pointer"]["cursor"] == "surface"
    });
    let (_frame, file) = capture(&client, &session, size, "frame");
    client.wait_logged("frame", "Ready");
    for y in 200..216 {
        for x in 200..216 {
            assert_eq!(read_pixel(&file, size.0, x, y), [255, 0, 0], "at {x},{y}");
        }
    }
}

#[test]
fn window_captures_wait_while_locked() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").size(400, 300).color(RED).create();
    pila.wait_focus("a");
    let source = window_source(&client, "a");
    let (session, size) = session(&client, &source, "session");
    let locker = pila.client();
    let lock = locker.lock_session();
    locker.lock_surface(&lock, "HEADLESS-1", [255, 0, 0, 0]);
    locker.wait_logged("lock", "Locked");
    let (_frame, file) = capture(&client, &session, size, "frame");
    std::thread::sleep(Duration::from_millis(200));
    client.roundtrip();
    assert!(
        !client.has_logged("frame", "Ready"),
        "a window captured while locked"
    );
    lock.unlock_and_destroy();
    locker.flush();
    pila.wait("unlocked", |s| s["locked"] == false);
    client.wait_logged("frame", "Ready");
    assert_eq!(read_pixel(&file, 400, 200, 150), [255, 0, 0]);
}

#[test]
fn an_output_capture_while_locked_shows_the_lock() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").size(400, 300).color(RED).create();
    pila.wait_focus("a");
    let locker = pila.client();
    let lock = locker.lock_session();
    locker.lock_surface(&lock, "HEADLESS-1", [255, 0, 0, 255]);
    locker.wait_logged("lock", "Locked");
    let source = client.output_source("HEADLESS-1");
    let (session, size) = session(&client, &source, "session");
    let (_frame, file) = capture(&client, &session, size, "frame");
    client.wait_logged("frame", "Ready");
    let (x, y, ..) = pila.geometry("a");
    assert_eq!(
        read_pixel(&file, 1280, (x + 50) as i32, (y + 50) as i32),
        [0, 0, 255]
    );
}

// --- wlr-screencopy -----------------------------------------------------------------

#[test]
fn screencopy_copies_an_output() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").size(400, 300).color(RED).create();
    pila.wait_focus("a");
    let (x, y, ..) = pila.geometry("a");
    pila.settle();
    let (_frame, file) = client.screencopy("HEADLESS-1", "copy");
    assert!(client.has_logged("copy", "width: 1280, height: 800, stride: 5120"));
    assert_eq!(
        read_pixel(&file, 1280, (x + 50) as i32, (y + 50) as i32),
        [255, 0, 0]
    );
    assert_eq!(read_pixel(&file, 1280, 5, 5), BACKGROUND);
}

/// A copy thread that ends (a job panicked) fails the copies it left, and
/// Pila goes on: the next copy starts another thread.
#[test]
fn a_copy_thread_that_ends_fails_its_copies_and_another_starts() {
    let mut pila = TestPila::start();
    pila.expect_crash();
    pila.request(json!({"cmd": "panic_copy_thread"}));
    pila.wait_log("capture: the copy thread ended");
    let failed = || pila.log().matches("test control: a copy failed").count();
    let started = std::time::Instant::now();
    while failed() < 2 && started.elapsed() < TIMEOUT {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(failed(), 2, "{}", pila.log_tail());
    assert!(pila.alive());
    let before = copies_off_loop(&pila.settle());
    let client = pila.client();
    let (_frame, file) = client.screencopy("HEADLESS-1", "copy");
    assert_eq!(copies_off_loop(&pila.state()), before + 1);
    assert_eq!(read_pixel(&file, 1280, 5, 5), BACKGROUND);
}

#[test]
fn a_screencopy_is_written_off_the_event_loop() {
    let mut pila = TestPila::start();
    let before = copies_off_loop(&pila.settle());
    let client = pila.client();
    let (_frame, file) = client.screencopy("HEADLESS-1", "copy");
    assert_eq!(copies_off_loop(&pila.state()), before + 1);
    assert_eq!(read_pixel(&file, 1280, 5, 5), BACKGROUND);
}

/// A screencopy frame is copied once, into a buffer of the size and
/// format it announced: anything else is a protocol error (each on a
/// client of its own, since the error ends its connection).
#[test]
fn a_screencopy_frame_copied_twice_or_into_a_wrong_buffer_is_a_protocol_error() {
    let pila = TestPila::start();
    for (what, code) in [
        ("copied twice", ScreencopyError::AlreadyUsed),
        ("a wrong buffer", ScreencopyError::InvalidBuffer),
    ] {
        let client = pila.client();
        let manager: ZwlrScreencopyManagerV1 = client.bind("zwlr_screencopy_manager_v1", 3);
        let frame = client.screencopy_frame(&manager, &client.output("HEADLESS-1"), None, "copy");
        if code == ScreencopyError::AlreadyUsed {
            let (buffer, _file) = client.capture_buffer((1280, 800), Format::Xrgb8888);
            frame.copy(&buffer);
            client.expect_error();
            frame.copy(&buffer);
        } else {
            let (buffer, _file) = client.capture_buffer((100, 100), Format::Xrgb8888);
            client.expect_error();
            frame.copy(&buffer);
        }
        client.flush();
        let error = client.wait_error();
        let expected = format!(
            "Protocol error {} on object zwlr_screencopy_frame_v1",
            code as u32
        );
        assert!(error.contains(&expected), "{what}: {error}");
    }
}

#[test]
fn screencopy_of_a_region() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").size(400, 300).color(RED).create();
    pila.wait_focus("a");
    let (x, y, ..) = pila.geometry("a");
    pila.settle();
    let manager: ZwlrScreencopyManagerV1 = client.bind("zwlr_screencopy_manager_v1", 3);
    // Straddling the window's top-left corner.
    let frame = client.screencopy_frame(
        &manager,
        &client.output("HEADLESS-1"),
        Some(((x - 50) as i32, (y - 50) as i32, 100, 100)),
        "copy",
    );
    assert!(client.has_logged("copy", "width: 100, height: 100"));
    let (buffer, file) = client.capture_buffer((100, 100), Format::Xrgb8888);
    frame.copy(&buffer);
    client.flush();
    client.wait_logged("copy", "Ready");
    assert_eq!(read_pixel(&file, 100, 75, 75), [255, 0, 0]);
    assert_eq!(read_pixel(&file, 100, 75, 5), BACKGROUND);
    assert_eq!(read_pixel(&file, 100, 5, 75), BACKGROUND);
}

#[test]
fn screencopy_of_a_region_has_its_blurred_backdrop_in_place() {
    let mut pila = TestPila::with_config("[[layer-rule]]\nnamespace = \"glass\"\nblur = true\n");
    let client = pila.client();
    // Red and green halves, and a glass over the edge between them at 540,300.
    for (name, anchor, color) in [
        ("left", Anchor::Left, [255, 255, 0, 0]),
        ("right", Anchor::Right, [255, 0, 255, 0]),
    ] {
        let (surf, _) = client.layer_surface(
            name,
            &LayerSpec {
                layer: Layer::Bottom,
                anchor: Anchor::Top | Anchor::Bottom | anchor,
                size: (640, 0),
                ..LayerSpec::default()
            },
            color,
        );
        client.wait_surface_configured(surf);
    }
    let (glass, _) = client.layer_surface(
        "glass",
        &LayerSpec {
            layer: Layer::Top,
            size: (200, 200),
            ..LayerSpec::default()
        },
        [0, 0, 0, 0],
    );
    client.wait_surface_configured(glass);
    pila.settle();
    let manager: ZwlrScreencopyManagerV1 = client.bind("zwlr_screencopy_manager_v1", 3);
    let frame = client.screencopy_frame(
        &manager,
        &client.output("HEADLESS-1"),
        Some((540, 300, 200, 200)),
        "copy",
    );
    let (buffer, file) = client.capture_buffer((200, 200), Format::Xrgb8888);
    frame.copy(&buffer);
    client.flush();
    client.wait_logged("copy", "Ready");
    // Just left of the edge, under the glass: a mix, as on the screen.
    let [r, g, _] = read_pixel(&file, 200, 96, 100);
    assert!(r > 20 && g > 20, "not blurred: {r},{g}");
}

#[test]
fn a_blurred_window_has_its_backdrop_in_a_capture_of_the_screen_only() {
    let mut pila = TestPila::with_config(
        "[[window-rule]]\napp-id = \"glass\"\nblur = true\ntitle-bar = false\n\
         open-size = [200, 200]\nopen-position = [540, 300]\n",
    );
    let client = pila.client();
    for (name, anchor, color) in [
        ("left", Anchor::Left, [255, 255, 0, 0]),
        ("right", Anchor::Right, [255, 0, 255, 0]),
    ] {
        let (surf, _) = client.layer_surface(
            name,
            &LayerSpec {
                layer: Layer::Bottom,
                anchor: Anchor::Top | Anchor::Bottom | anchor,
                size: (640, 0),
                ..LayerSpec::default()
            },
            color,
        );
        client.wait_surface_configured(surf);
    }
    client.window("glass").color([0, 0, 0, 0]).create();
    pila.wait_focus("glass");
    pila.settle();
    pila.wait_pixel_is(636.0, 400.0, "blurred", |[r, g, ..]| r > 20 && g > 20);
    // The whole screen has it, as drawn: a region of it, here.
    let manager: ZwlrScreencopyManagerV1 = client.bind("zwlr_screencopy_manager_v1", 3);
    let frame = client.screencopy_frame(
        &manager,
        &client.output("HEADLESS-1"),
        Some((540, 300, 200, 200)),
        "copy",
    );
    let (buffer, file) = client.capture_buffer((200, 200), Format::Xrgb8888);
    frame.copy(&buffer);
    client.flush();
    client.wait_logged("copy", "Ready");
    let [r, g, _] = read_pixel(&file, 200, 96, 100);
    assert!(r > 20 && g > 20, "not blurred: {r},{g}");
    // A capture of the window alone doesn't: it's clear there.
    let source = window_source(&client, "glass");
    let (session, size) = session(&client, &source, "session");
    let (_frame, file) = capture(&client, &session, size, "frame");
    client.wait_logged("frame", "Ready");
    let [r, g, _] = read_pixel(&file, size.0, 96, 100);
    assert!(r < 20 && g < 20, "what's behind it: {r},{g}");
}

#[test]
fn a_shadow_is_in_a_capture_of_the_screen_but_not_of_the_window() {
    let mut pila = TestPila::with_config(
        "[shadow]\nsize = 24\noffset = [0, 0]\ncolor = \"#000000ff\"\n\
         [colors]\nbackground = \"#ffffff\"\n\
         [[window-rule]]\napp-id = \"a\"\ntitle-bar = false\n\
         open-size = [200, 200]\nopen-position = [540, 300]\n",
    );
    let client = pila.client();
    client.window("a").color([255, 255, 0, 0]).create();
    pila.wait_focus("a");
    pila.settle();
    // Just below the window, in a capture of that part of the screen.
    let manager: ZwlrScreencopyManagerV1 = client.bind("zwlr_screencopy_manager_v1", 3);
    let frame = client.screencopy_frame(
        &manager,
        &client.output("HEADLESS-1"),
        Some((540, 500, 200, 20)),
        "copy",
    );
    let (buffer, file) = client.capture_buffer((200, 20), Format::Xrgb8888);
    frame.copy(&buffer);
    client.flush();
    client.wait_logged("copy", "Ready");
    let [r, g, b] = read_pixel(&file, 200, 100, 3);
    assert!(r < 50 && g < 50 && b < 50, "no shadow: {r},{g},{b}");
    // A capture of the window alone is the window's size.
    let source = window_source(&client, "a");
    let (_session, size) = session(&client, &source, "session");
    assert_eq!(size, (200, 200));
}

/// A client copying region after region with one manager (a color picker
/// following the pointer) leaves at most a few of what's kept for each
/// region (a damage tracker, when it was last copied), not one per region
/// for as long as the manager lives.
#[test]
fn screencopy_keeps_a_few_regions_per_manager() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let manager: ZwlrScreencopyManagerV1 = client.bind("zwlr_screencopy_manager_v1", 3);
    let output = client.output("HEADLESS-1");
    for i in 0..40 {
        let tag = format!("copy{i}");
        let frame = client.screencopy_frame(&manager, &output, Some((i * 10, 10, 1, 1)), &tag);
        let (buffer, _file) = client.capture_buffer((1, 1), Format::Xrgb8888);
        frame.copy_with_damage(&buffer);
        client.flush();
        client.wait_logged(&tag, "Ready");
    }
    let state = pila.settle();
    let capture = &state["capture"];
    assert!(
        capture["screencopy_trackers"].as_u64().unwrap() <= 16,
        "{capture}"
    );
    assert!(
        capture["screencopy_presented"].as_u64().unwrap() <= 16,
        "{capture}"
    );
}

#[test]
fn screencopy_with_damage_starts_over_when_the_scale_changes() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").size(400, 300).color(RED).create();
    pila.wait_focus("a");
    pila.settle();
    let manager: ZwlrScreencopyManagerV1 = client.bind("zwlr_screencopy_manager_v1", 3);
    let output = client.output("HEADLESS-1");
    let first = client.screencopy_frame(&manager, &output, None, "first");
    let (buffer, _) = client.capture_buffer((1280, 800), Format::Xrgb8888);
    first.copy_with_damage(&buffer);
    client.flush();
    client.wait_logged("first", "Ready");
    // The same size in pixels, so the frame is still good.
    pila.write_config("[[output]]\nname = \"HEADLESS-1\"\nscale = 2\n");
    pila.wait("the new scale", |s| s["outputs"][0]["scale"] == 2.0);
    pila.settle();
    let second = client.screencopy_frame(&manager, &output, None, "second");
    let (buffer, _) = client.capture_buffer((1280, 800), Format::Xrgb8888);
    second.copy_with_damage(&buffer);
    client.flush();
    client.wait_logged("second", "Ready");
    assert!(
        client.has_logged("second", "width: 1280, height: 800"),
        "not everything is damaged: {:?}",
        client.logged("second")
    );
}

/// A rotated or flipped output's copy is as the output scans it out, which
/// clients turn upright by the transform `wl_output` announces (grim,
/// wf-recorder); a region of it and what's damaged too.
#[test]
fn screencopy_of_a_rotated_output_is_as_it_scans_out() {
    // Where a rectangle of the upright picture, `of` so large, is in the
    // buffer (what `wl_output.transform` says undone).
    type Rect = (i32, i32, i32, i32);
    let scanned = |transform: &str, (x, y, w, h): Rect, of: (i32, i32)| -> Rect {
        match transform {
            "90" => (y, of.0 - x - w, h, w),
            "180" => (of.0 - x - w, of.1 - y - h, w, h),
            "270" => (of.1 - y - h, x, h, w),
            _ => (of.0 - x - w, y, w, h),
        }
    };
    for transform in ["90", "180", "270", "flipped"] {
        let mut pila = TestPila::with_config(&format!(
            "[[output]]\nname = \"HEADLESS-1\"\ntransform = \"{transform}\"\n"
        ));
        let upright = match transform {
            "90" | "270" => (800, 1280),
            _ => (1280, 800),
        };
        let client = pila.client();
        let a = client.window("a").size(200, 120).color(RED).create();
        pila.wait_focus("a");
        let (x, y, w, h) = pila.geometry("a");
        let window = (x as i32, y as i32, w as i32, h as i32);
        pila.settle();
        let manager: ZwlrScreencopyManagerV1 = client.bind("zwlr_screencopy_manager_v1", 3);
        let output = client.output("HEADLESS-1");

        let whole = client.screencopy_frame(&manager, &output, None, "whole");
        assert!(client.has_logged("whole", "width: 1280, height: 800"));
        let (buffer, file) = client.capture_buffer((1280, 800), Format::Xrgb8888);
        whole.copy_with_damage(&buffer);
        client.flush();
        client.wait_logged("whole", "Ready");
        // Its corners, and the background just past them.
        let (bx, by, bw, bh) = scanned(transform, window, upright);
        for (px, py) in [(bx, by + bh - 1), (bx + bw - 1, by + bh - 1)] {
            assert_eq!(read_pixel(&file, 1280, px, py), [255, 0, 0], "{transform}");
        }
        // The title bar above it, wherever above is.
        let bar = scanned(transform, (window.0, window.1 - 5, 1, 1), upright);
        assert_ne!(read_pixel(&file, 1280, bar.0, bar.1), [255, 0, 0]);

        let changed = client.screencopy_frame(&manager, &output, None, "changed");
        changed.copy_with_damage(&buffer);
        client.flush();
        client.draw(a, None);
        client.wait_logged("changed", "Ready");
        let damage = format!("Damage {{ x: {bx}, y: {by}, width: {bw}, height: {bh} }}");
        assert!(
            client.has_logged("changed", &damage),
            "{transform}, not {damage}: {:?}",
            client.logged("changed")
        );

        // A region past the window's left edge, 60x40.
        let region = (window.0 - 20, window.1 + 10, 60, 40);
        let part = client.screencopy_frame(&manager, &output, Some(region), "part");
        let size = match transform {
            "90" | "270" => (40, 60),
            _ => (60, 40),
        };
        assert!(client.has_logged("part", &format!("width: {}, height: {}", size.0, size.1)));
        let (buffer, file) = client.capture_buffer(size, Format::Xrgb8888);
        part.copy(&buffer);
        client.flush();
        client.wait_logged("part", "Ready");
        let at = |x, y| {
            let (px, py, ..) = scanned(transform, (x, y, 1, 1), (60, 40));
            read_pixel(&file, size.0, px, py)
        };
        assert_eq!(at(20, 0), [255, 0, 0], "{transform}: the window's edge");
        assert_eq!(at(19, 39), BACKGROUND, "{transform}: beside it");
    }
}

#[test]
fn screencopy_with_damage_waits_for_a_change() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let a = client.window("a").size(400, 300).color(RED).create();
    pila.wait_focus("a");
    pila.settle();
    let manager: ZwlrScreencopyManagerV1 = client.bind("zwlr_screencopy_manager_v1", 3);
    let output = client.output("HEADLESS-1");
    let first = client.screencopy_frame(&manager, &output, None, "first");
    let (buffer, _) = client.capture_buffer((1280, 800), Format::Xrgb8888);
    first.copy_with_damage(&buffer);
    client.flush();
    client.wait_logged("first", "Ready");
    let second = client.screencopy_frame(&manager, &output, None, "second");
    let (buffer, _) = client.capture_buffer((1280, 800), Format::Xrgb8888);
    second.copy_with_damage(&buffer);
    client.flush();
    std::thread::sleep(Duration::from_millis(200));
    client.roundtrip();
    assert!(!client.has_logged("second", "Ready"));
    client.draw(a, None);
    client.wait_logged("second", "Damage");
    client.wait_logged("second", "Ready");
}

#[test]
fn screencopy_of_an_unplugged_output_fails() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1024x768".into()),
        ..Default::default()
    });
    let client = pila.client();
    let manager: ZwlrScreencopyManagerV1 = client.bind("zwlr_screencopy_manager_v1", 3);
    let frame = client.screencopy_frame(&manager, &client.output("B"), None, "copy");
    let (buffer, _) = client.capture_buffer((1024, 768), Format::Xrgb8888);
    pila.request(json!({ "cmd": "output_remove", "name": "B" }));
    // Nothing left to draw: no frame of another output comes to fail the copy
    // by chance (under load, in CI, none did and it was never answered).
    pila.settle();
    frame.copy_with_damage(&buffer);
    client.flush();
    client.wait_logged("copy", "Failed");
}

/// A screencopy waiting for damage on an output that's then unplugged
/// fails, rather than waiting for a frame that never comes.
#[test]
fn a_screencopy_waiting_for_damage_fails_when_its_output_is_unplugged() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1024x768".into()),
        ..Default::default()
    });
    let client = pila.client();
    let manager: ZwlrScreencopyManagerV1 = client.bind("zwlr_screencopy_manager_v1", 3);
    let output = client.output("B");
    let (buffer, _) = client.capture_buffer((1024, 768), Format::Xrgb8888);
    let first = client.screencopy_frame(&manager, &output, None, "first");
    first.copy_with_damage(&buffer);
    client.flush();
    client.wait_logged("first", "Ready");
    pila.settle();
    let second = client.screencopy_frame(&manager, &output, None, "second");
    second.copy_with_damage(&buffer);
    client.flush();
    client.roundtrip();
    pila.settle();
    assert!(!client.has_logged("second", "Ready"), "nothing changed");
    pila.request(json!({ "cmd": "output_remove", "name": "B" }));
    client.wait_logged("second", "Failed");
}

/// A screencopy frame of a region set up before its output's scale changes
/// (its size in pixels with it) fails; a new frame has the new size.
#[test]
fn a_screencopy_frame_set_up_before_a_scale_change_fails() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let manager: ZwlrScreencopyManagerV1 = client.bind("zwlr_screencopy_manager_v1", 3);
    let output = client.output("HEADLESS-1");
    let region =
        |tag: &str| client.screencopy_frame(&manager, &output, Some((10, 10, 100, 100)), tag);
    let before = region("before");
    assert!(client.has_logged("before", "width: 100, height: 100"));
    pila.write_config("[[output]]\nname = \"HEADLESS-1\"\nscale = 2\n");
    pila.wait("the new scale", |s| s["outputs"][0]["scale"] == 2.0);
    let (buffer, _) = client.capture_buffer((100, 100), Format::Xrgb8888);
    before.copy(&buffer);
    client.flush();
    client.wait_logged("before", "Failed");
    let _after = region("after");
    assert!(
        client.has_logged("after", "width: 200, height: 200"),
        "{:?}",
        client.logged("after")
    );
}

/// A region wholly off its output has nothing to copy: the frame fails as
/// it's made, and a copy into it then does nothing (no protocol error).
#[test]
fn screencopy_of_a_region_off_the_output_fails() {
    let pila = TestPila::start();
    let client = pila.client();
    let manager: ZwlrScreencopyManagerV1 = client.bind("zwlr_screencopy_manager_v1", 3);
    let frame = manager.capture_output_region(
        0,
        &client.output("HEADLESS-1"),
        2000,
        2000,
        100,
        100,
        &client.qh,
        "off".into(),
    );
    client.flush();
    client.wait_logged("off", "Failed");
    assert!(!client.has_logged("off", "Buffer"));
    let (buffer, _) = client.capture_buffer((100, 100), Format::Xrgb8888);
    frame.copy(&buffer);
    client.flush();
    client.roundtrip();
    assert_eq!(client.error(), None);
}

/// Version 2 of screencopy has no `buffer_done` (nor dmabufs): the frame
/// announces its shm buffer alone, and is copied into it.
#[test]
fn screencopy_v2_gets_no_buffer_done() {
    let pila = TestPila::start();
    let client = pila.client();
    let manager: ZwlrScreencopyManagerV1 = client.bind("zwlr_screencopy_manager_v1", 2);
    let frame = manager.capture_output(0, &client.output("HEADLESS-1"), &client.qh, "v2".into());
    client.flush();
    client.wait_logged("v2", "width: 1280, height: 800");
    client.roundtrip();
    assert!(!client.has_logged("v2", "BufferDone"));
    assert!(!client.has_logged("v2", "LinuxDmabuf"));
    let (buffer, file) = client.capture_buffer((1280, 800), Format::Xrgb8888);
    frame.copy(&buffer);
    client.flush();
    client.wait_logged("v2", "Ready");
    assert_eq!(read_pixel(&file, 1280, 5, 5), BACKGROUND);
}

/// `overlay_cursor` paints the pointer into the copy where it is (here an
/// app's cursor surface: headless, as nested, leaves named cursors to the
/// host); without it, the copy has what's under the pointer.
#[test]
fn screencopy_with_overlay_cursor_paints_the_pointer() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").size(400, 300).color(RED).create();
    pila.wait_focus("a");
    let (x, y, ..) = pila.geometry("a");
    let (px, py) = ((x + 100) as i32, (y + 100) as i32);
    pila.move_to(px as f64, py as f64);
    client.wait("pointer enter", |s| s.pointer_name.as_deref() == Some("a"));
    // 16 px of white from the hotspot.
    let serial = client.lock().pointer_enter_serial;
    let cursor = {
        let compositor = client.lock().compositor.clone().unwrap();
        let surface = compositor.create_surface(&client.qh, ());
        let shm = client.lock().shm.clone().unwrap();
        common::client::paint(&shm, &client.qh, &surface, [255, 255, 255, 255], (16, 16));
        surface
    };
    let pointer = client.lock().pointer.clone().expect("a pointer");
    pointer.set_cursor(serial, Some(&cursor), 0, 0);
    client.flush();
    pila.wait("the client's cursor", |s| {
        s["pointer"]["cursor"] == "surface"
    });
    pila.settle();
    let manager: ZwlrScreencopyManagerV1 = client.bind("zwlr_screencopy_manager_v1", 3);
    let copy = |overlay: i32, tag: &str| {
        let output = client.output("HEADLESS-1");
        let frame = manager.capture_output(overlay, &output, &client.qh, tag.into());
        client.flush();
        client.wait_logged(tag, "BufferDone");
        let (buffer, file) = client.capture_buffer((1280, 800), Format::Xrgb8888);
        frame.copy(&buffer);
        client.flush();
        client.wait_logged(tag, "Ready");
        file
    };
    let bare = copy(0, "bare");
    let with_pointer = copy(1, "pointer");
    for (dx, dy) in [(0, 0), (8, 8), (15, 15)] {
        assert_eq!(read_pixel(&bare, 1280, px + dx, py + dy), [255, 0, 0]);
        assert_eq!(
            read_pixel(&with_pointer, 1280, px + dx, py + dy),
            [255, 255, 255],
            "at {dx},{dy} from the pointer"
        );
    }
    assert_eq!(
        read_pixel(&with_pointer, 1280, px + 20, py + 20),
        [255, 0, 0]
    );
}

/// Copies of many sizes keep their offscreen textures for the next copy of
/// that size while a capture may want them (a session open), but four at
/// most: a fifth size lets the oldest go.
#[test]
fn copies_of_many_sizes_keep_at_most_four_textures() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let source = client.output_source("HEADLESS-1");
    let (_session, _) = session(&client, &source, "session");
    let manager: ZwlrScreencopyManagerV1 = client.bind("zwlr_screencopy_manager_v1", 3);
    let output = client.output("HEADLESS-1");
    let textures = |pila: &mut TestPila| pila.state()["capture"]["textures"].as_u64().unwrap();
    let before = textures(&mut pila);
    for (i, side) in [40, 50, 60, 70, 80].into_iter().enumerate() {
        let tag = format!("copy{i}");
        let frame = client.screencopy_frame(&manager, &output, Some((0, 0, side, side)), &tag);
        let (buffer, _) = client.capture_buffer((side, side), Format::Xrgb8888);
        frame.copy(&buffer);
        client.flush();
        client.wait_logged(&tag, "Ready");
        let kept = textures(&mut pila);
        assert_eq!(
            kept,
            (before + i as u64 + 1).min(4),
            "after {} sizes",
            i + 1
        );
    }
}

/// A buffer that's neither shm nor a dmabuf (a single-pixel buffer) can't
/// take a capture: the frame fails for its constraints, and a screencopy
/// into one is a protocol error.
#[test]
fn a_single_pixel_buffer_takes_no_capture() {
    use wayland_client::protocol::wl_buffer::WlBuffer;
    use wayland_protocols::wp::single_pixel_buffer::v1::client::wp_single_pixel_buffer_manager_v1::WpSinglePixelBufferManagerV1;
    let pila = TestPila::start();
    let single_pixel = |client: &Client| -> WlBuffer {
        let pixels: WpSinglePixelBufferManagerV1 =
            client.bind("wp_single_pixel_buffer_manager_v1", 1);
        pixels.create_u32_rgba_buffer(0, 0, 0, u32::MAX, &client.qh, ())
    };

    let client = pila.client();
    let source = client.output_source("HEADLESS-1");
    let (session, size) = session(&client, &source, "session");
    let frame = session.create_frame(&client.qh, "frame".into());
    frame.attach_buffer(&single_pixel(&client));
    frame.damage_buffer(0, 0, size.0, size.1);
    frame.capture();
    client.flush();
    client.wait_logged("frame", "BufferConstraints");
    assert_eq!(client.error(), None);

    let client = pila.client();
    let manager: ZwlrScreencopyManagerV1 = client.bind("zwlr_screencopy_manager_v1", 3);
    let frame = client.screencopy_frame(&manager, &client.output("HEADLESS-1"), None, "copy");
    let buffer = single_pixel(&client);
    client.expect_error();
    frame.copy(&buffer);
    client.flush();
    let error = client.wait_error();
    let expected = format!(
        "Protocol error {} on object zwlr_screencopy_frame_v1",
        ScreencopyError::InvalidBuffer as u32
    );
    assert!(error.contains(&expected), "{error}");
}

/// A window on a workspace that isn't shown is on no output: captured, it
/// has the scale its app was last told (its output's 2), not 1.
#[test]
fn a_window_captured_on_a_hidden_workspace_is_at_the_scale_its_app_was_told() {
    let mut pila = TestPila::with_config("[[output]]\nname = \"HEADLESS-1\"\nscale = 2\n");
    let client = pila.client();
    client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    pila.combo("Super+2");
    pila.wait("on workspace 2", |s| s["workspace"] == 2);
    let source = window_source(&client, "a");
    let (_session, size) = session(&client, &source, "session");
    assert_eq!(size, (800, 600));
}

/// A monitor turned off draws no frames, which screencopies wait for: a lock
/// screen taking a screenshot of it for its background (from a sleep hook,
/// after the monitors went off) waited forever. It gets what the monitor
/// would show.
#[test]
fn screencopy_of_an_output_turned_off_is_copied() {
    // A refresh period long enough that the second copy comes within it.
    let mut pila = TestPila::start_with(Options {
        outputs: Some("SLOW:640x480@2".into()),
        ..Default::default()
    });
    let client = pila.client();
    client.window("a").size(400, 300).color(RED).create();
    pila.wait_focus("a");
    let (x, y, ..) = pila.geometry("a");
    pila.msg(&["action", "power-off-monitors"]);
    pila.wait("off", |s| s["outputs"][0]["power"] == false);
    pila.settle();
    let manager: ZwlrScreencopyManagerV1 = client.bind("zwlr_screencopy_manager_v1", 3);
    let frame = client.screencopy_frame(&manager, &client.output("SLOW"), None, "copy");
    let (buffer, file) = client.capture_buffer((640, 480), Format::Xrgb8888);
    frame.copy(&buffer);
    client.flush();
    client.wait_logged("copy", "Ready");
    assert_eq!(
        read_pixel(&file, 640, (x + 50) as i32, (y + 50) as i32),
        [255, 0, 0]
    );
    // And another, though within the refresh period of the first: no frame
    // to wait for either (it comes a second after the first).
    let again = client.screencopy_frame(&manager, &client.output("SLOW"), None, "again");
    again.copy(&buffer);
    client.flush();
    client.wait_logged("again", "Ready");
    // Still off: a capture isn't input.
    assert_eq!(pila.state()["outputs"][0]["power"], false);
}

/// A client copying a monitor that is off in a loop (a recorder, a shell's
/// live view) is answered once a second, as covered windows get their
/// frames, not as fast as it asks: Pila rendered all night for it. Its
/// copies' times don't run ahead of the clock either, which left it with no
/// frames for as long once the monitor came back.
#[test]
fn copies_of_an_output_turned_off_come_once_a_second() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("SLOW:640x480@2".into()),
        ..Default::default()
    });
    let client = pila.client();
    client.window("a").size(400, 300).color(RED).create();
    pila.wait_focus("a");
    pila.msg(&["action", "power-off-monitors"]);
    pila.wait("off", |s| s["outputs"][0]["power"] == false);
    pila.settle();
    let manager: ZwlrScreencopyManagerV1 = client.bind("zwlr_screencopy_manager_v1", 3);
    let (buffer, _) = client.capture_buffer((640, 480), Format::Xrgb8888);
    let copy = |tag: &str| {
        let frame = client.screencopy_frame(&manager, &client.output("SLOW"), None, tag);
        frame.copy(&buffer);
        client.flush();
        client.wait_logged(tag, "Ready");
    };
    let started = Instant::now();
    for n in 0..4 {
        copy(&format!("copy{n}"));
    }
    assert!(
        started.elapsed() >= Duration::from_millis(2500),
        "four copies took {:?}",
        started.elapsed()
    );
    // Back on: the next copy comes with the monitor's next frame.
    pila.msg(&["action", "power-on-monitors"]);
    pila.wait("on", |s| s["outputs"][0]["power"] == true);
    let started = Instant::now();
    copy("on");
    assert!(
        started.elapsed() < Duration::from_millis(1500),
        "the copy after power-on took {:?}",
        started.elapsed()
    );
}

/// A copy asked for just before every monitor goes off waits for a frame
/// that never comes: it's copied all the same, and the client's next one
/// isn't refused as one already waiting.
#[test]
fn a_copy_waiting_as_the_monitors_go_off_is_copied() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("SLOW:640x480@1".into()),
        ..Default::default()
    });
    let client = pila.client();
    client.window("a").size(400, 300).color(RED).create();
    pila.wait_focus("a");
    let manager: ZwlrScreencopyManagerV1 = client.bind("zwlr_screencopy_manager_v1", 3);
    let (buffer, _) = client.capture_buffer((640, 480), Format::Xrgb8888);
    // One copy done: the next waits a whole period for its frame.
    let first = client.screencopy_frame(&manager, &client.output("SLOW"), None, "first");
    first.copy(&buffer);
    client.flush();
    client.wait_logged("first", "Ready");
    let frame = client.screencopy_frame(&manager, &client.output("SLOW"), None, "copy");
    frame.copy(&buffer);
    client.flush();
    client.roundtrip();
    pila.msg(&["action", "power-off-monitors"]);
    client.wait_logged("copy", "Ready");
}

/// `scripts/capture-stream` (`pila-check`'s screen share client) without
/// `os.memfd_create`, as with a Python built without it (found on NixOS:
/// the stream scenario failed): its buffers go in an unlinked file instead.
#[test]
fn the_stream_client_works_without_memfd_create() {
    let python = std::process::Command::new("python3")
        .arg("--version")
        .output();
    if !python.is_ok_and(|output| output.status.success()) {
        eprintln!("no python3: skipped");
        return;
    }
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("a").size(200, 150).create();
    pila.wait_window("a");
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/capture-stream");
    let child = std::process::Command::new("python3")
        .arg("-I")
        .arg("-c")
        .arg(format!(
            "import os, sys; del os.memfd_create; sys.argv = ['capture-stream', '1']; \
             __file__ = {script:?}; \
             exec(compile(open({script:?}).read(), 'capture-stream', 'exec'))"
        ))
        .env("XDG_RUNTIME_DIR", &pila.dir)
        .env("WAYLAND_DISPLAY", &pila.display)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    // Frames come as the screen changes: the window draws while it runs.
    let started = std::time::Instant::now();
    while started.elapsed() < Duration::from_millis(1200) {
        client.draw(window, None);
        client.roundtrip();
        std::thread::sleep(Duration::from_millis(30));
    }
    let out = child.wait_with_output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stdout}{stderr}");
    assert!(stdout.contains("failed 0"), "{stdout}{stderr}");
}

/// A monitor turned while a capture of it goes on: its pixel size changes,
/// so the session says the new buffer size, a frame into a buffer of the old
/// one fails with `buffer_constraints`, and one of the new size is captured.
#[test]
fn turning_a_captured_output_changes_its_buffer_size() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let source = client.output_source("HEADLESS-1");
    let (session, size) = session(&client, &source, "session");
    assert_eq!(size, (1280, 800));
    // One frame at a time: each is destroyed before the next.
    let (frame, _) = capture(&client, &session, size, "first");
    client.wait_logged("first", "Ready");
    frame.destroy();

    pila.write_config("[[output]]\nname = \"HEADLESS-1\"\ntransform = \"90\"\n");
    pila.wait("turned", |s| s["outputs"][0]["transform"] == "_90");
    pila.settle();
    let (frame, _) = capture(&client, &session, size, "old");
    client.wait_logged("old", "BufferConstraints");
    frame.destroy();
    client.wait("the new size", |s| {
        s.logged("session")
            .iter()
            .any(|e| e == "BufferSize { width: 800, height: 1280 }")
    });
    let (_frame, _) = capture(&client, &session, (800, 1280), "new");
    client.wait_logged("new", "Ready");
}

/// Each region has its own one-frame-per-refresh pace, so a client asking
/// for many regions of an output at once made every refresh render as many
/// copies: one frame of a client's per output waits at a time, and the
/// others fail. Another output's, or another client's, still goes.
#[test]
fn a_screencopy_frame_waiting_for_its_output_fails_another_of_that_client() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:640x480,B:640x480".into()),
        ..Default::default()
    });
    pila.settle();
    let client = pila.client();
    let manager: ZwlrScreencopyManagerV1 = client.bind("zwlr_screencopy_manager_v1", 3);
    let a = client.output("A");
    let frame = |tag: &str, output: &wayland_client::protocol::wl_output::WlOutput, x: i32| {
        let frame = client.screencopy_frame(&manager, output, Some((x, 0, 100, 100)), tag);
        let (buffer, _) = client.capture_buffer((100, 100), Format::Xrgb8888);
        (frame, buffer)
    };
    let (first, first_buffer) = frame("first", &a, 0);
    let (second, second_buffer) = frame("second", &a, 200);
    let (on_b, on_b_buffer) = frame("on_b", &client.output("B"), 0);
    // All three at once, before any refresh.
    first.copy(&first_buffer);
    second.copy(&second_buffer);
    on_b.copy(&on_b_buffer);
    client.flush();
    client.wait_logged("first", "Ready");
    client.wait_logged("on_b", "Ready");
    client.wait_logged("second", "Failed");
    // Another client's isn't held back by this one's.
    let other = pila.client();
    let other_manager: ZwlrScreencopyManagerV1 = other.bind("zwlr_screencopy_manager_v1", 3);
    let theirs = other_manager.capture_output_region(
        0,
        &other.output("A"),
        0,
        0,
        100,
        100,
        &other.qh,
        "theirs".into(),
    );
    let mine = manager.capture_output_region(0, &a, 200, 0, 100, 100, &client.qh, "mine".into());
    other.flush();
    client.flush();
    other.wait_logged("theirs", "BufferDone");
    client.wait_logged("mine", "BufferDone");
    let (their_buffer, _) = other.capture_buffer((100, 100), Format::Xrgb8888);
    let (my_buffer, _) = client.capture_buffer((100, 100), Format::Xrgb8888);
    theirs.copy(&their_buffer);
    other.flush();
    mine.copy(&my_buffer);
    client.flush();
    other.wait_logged("theirs", "Ready");
    // And once the first is done, the next of this client's goes.
    client.wait_logged("mine", "Ready");
}

/// Two wlr-screencopy frames of one refresh period would be presented at the
/// same time (its vblank): recorders that stamp frames with it, such as
/// wf-recorder writing mp4, abort on a timestamp that doesn't advance (#17).
/// Another capture (`capture_due`: a portal share's picker or stream
/// starting, an ext-image-copy-capture frame) or another output drawing
/// copied a frame waiting for damage within the period of the last one: it
/// now waits for its output's next refresh.
#[test]
fn screencopy_frames_are_one_per_refresh() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("SLOW:640x480@2,FAST:640x480@60".into()),
        ..Default::default()
    });
    let client = pila.client();
    let a = client.window("a").size(200, 150).color(RED).create();
    pila.wait_focus("a");
    pila.settle();

    let manager: ZwlrScreencopyManagerV1 = client.bind("zwlr_screencopy_manager_v1", 3);
    let slow = client.output("SLOW");
    let first = client.screencopy_frame(&manager, &slow, None, "first");
    let (buffer, _) = client.capture_buffer((640, 480), Format::Xrgb8888);
    first.copy_with_damage(&buffer);
    client.flush();
    client.wait_logged("first", "Ready");

    // A change on SLOW and the next frame asked at once, as wf-recorder
    // does; then, within SLOW's period, an ext capture of it and FAST drawing.
    client.with_window(a, |w| w.color = [255, 0, 255, 0]);
    client.draw(a, None);
    let second = client.screencopy_frame(&manager, &slow, None, "second");
    let (buffer, _) = client.capture_buffer((640, 480), Format::Xrgb8888);
    second.copy_with_damage(&buffer);
    client.flush();
    let source = client.output_source("SLOW");
    let (session, size) = session(&client, &source, "ext");
    let (_frame, _) = capture(&client, &session, size, "ext_frame");
    client.wait_logged("ext_frame", "Ready");
    pila.move_to(700.0, 100.0);
    client.roundtrip();

    client.wait_logged("second", "Ready");
    let (first, second) = (
        event_time(&client, "first", "Ready"),
        event_time(&client, "second", "Ready"),
    );
    assert!(
        second >= first + Duration::from_millis(400),
        "presented {:?} after the frame before, in the same refresh",
        second.saturating_sub(first)
    );
}

/// The same for an ext-image-copy-capture session: a frame asked for within
/// the refresh period of the one before (a capture request is processed at
/// once, `capture_due`) waits for the next refresh rather than being
/// presented at the same time.
#[test]
fn capture_frames_are_one_per_refresh() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("SLOW:640x480@2".into()),
        ..Default::default()
    });
    let client = pila.client();
    let a = client.window("a").size(200, 150).color(RED).create();
    pila.wait_focus("a");
    pila.settle();
    let source = client.output_source("SLOW");
    let (session, size) = session(&client, &source, "session");
    let (first, _) = capture(&client, &session, size, "first");
    client.wait_logged("first", "Ready");
    first.destroy();
    // A change, and the next frame asked at once.
    client.with_window(a, |w| w.color = [255, 0, 255, 0]);
    client.draw(a, None);
    let (_second, _) = capture(&client, &session, size, "second");
    client.wait_logged("second", "Ready");
    let (first, second) = (
        presentation_time(&client, "first"),
        presentation_time(&client, "second"),
    );
    assert!(
        second >= first + Duration::from_millis(400),
        "presented {:?} after the frame before, in the same refresh",
        second.saturating_sub(first)
    );
    let _ = pila;
}

// --- Blocked out of captures ---------------------------------------------------

const SECRET_RULE: &str = "[[window-rule]]\napp-id = \"secret\"\nblock-out-from = \"capture\"\n";

/// A window a rule blocks out of captures shows on the screen, and is a
/// black box, title bar included, in an output's capture and a screencopy.
#[test]
fn a_window_blocked_out_from_captures_is_black_in_them() {
    let mut pila = TestPila::with_config(SECRET_RULE);
    let client = pila.client();
    client.window("secret").size(400, 300).color(RED).create();
    pila.wait_focus("secret");
    let (x, y, ..) = pila.geometry("secret");
    let (cx, cy) = ((x + 200) as i32, (y + 150) as i32);
    pila.settle();
    assert_eq!(pila.pixel(cx as f64, cy as f64), [255, 0, 0, 255]);

    let source = client.output_source("HEADLESS-1");
    let (session, size) = session(&client, &source, "session");
    let (_frame, file) = capture(&client, &session, size, "frame");
    client.wait_logged("frame", "Ready");
    assert_eq!(read_pixel(&file, 1280, cx, cy), [0, 0, 0]);
    // Its title bar too; the screen around it as it is.
    assert_eq!(read_pixel(&file, 1280, cx, y as i32 - 10), [0, 0, 0]);
    assert_eq!(read_pixel(&file, 1280, 5, 795), BACKGROUND);

    let (_frame, file) = client.screencopy("HEADLESS-1", "copy");
    assert_eq!(read_pixel(&file, 1280, cx, cy), [0, 0, 0]);
}

/// A blocked window sliding out with its workspace is no more in a capture
/// than once the slide ends.
#[test]
fn a_blocked_window_sliding_away_is_not_in_a_capture() {
    let mut pila = TestPila::with_config(&format!(
        "{SECRET_RULE}[animations]\nenabled = true\nslowness = 4.0\n"
    ));
    let client = pila.client();
    client.window("secret").size(400, 300).color(RED).create();
    pila.wait_focus("secret");
    pila.wait("opened", |s| s["animations"]["running"] == false);
    pila.settle();
    pila.combo("Super+2");
    pila.wait("sliding", |s| s["animations"]["slide"] == true);

    let (_frame, file) = client.screencopy("HEADLESS-1", "copy");
    assert_eq!(
        pila.state()["animations"]["slide"],
        true,
        "captured while sliding"
    );
    for y in (0..800).step_by(10) {
        for x in (0..1280).step_by(10) {
            assert_ne!(read_pixel(&file, 1280, x, y), [255, 0, 0], "at {x},{y}");
        }
    }
}

/// In the overview a blocked window is black where it shows, its tile, and
/// nowhere else.
#[test]
fn a_blocked_window_in_the_overview_is_black_where_it_shows() {
    // With the workspace strip, the window is in its thumbnail too; with a
    // single workspace there's no strip, and only its tile is.
    for (workspaces, strip) in [("", true), ("workspaces = 1\n", false)] {
        let mut pila = TestPila::with_config(&format!(
            "{workspaces}{SECRET_RULE}open-position = [0, 0]\n"
        ));
        let client = pila.client();
        client.window("secret").size(400, 300).color(RED).create();
        pila.wait_focus("secret");
        let (x, y, ..) = pila.geometry("secret");
        pila.combo("Super+w");
        let state = pila.wait("the overview", |s| s["overview"]["open"] == true);
        assert_eq!(
            state["overview"]["strip"]
                .as_array()
                .is_some_and(|s| !s.is_empty()),
            strip,
            "{workspaces:?}"
        );
        let slot = state["overview"]["slots"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["app_id"] == "secret")
            .map(|s| rect(&s["rect"]))
            .unwrap();
        pila.settle();
        let (sx, sy) = ((slot.0 + slot.2 / 2) as i32, (slot.1 + slot.3 / 2) as i32);
        assert_eq!(
            pila.pixel(sx as f64, sy as f64),
            [255, 0, 0, 255],
            "its tile on the screen"
        );
        let (ox, oy) = ((x + 20) as i32, (y + 20) as i32);
        let screen_there = pila.pixel(ox as f64, oy as f64);

        let (_frame, file) = client.screencopy("HEADLESS-1", "copy");
        assert_eq!(
            read_pixel(&file, 1280, sx, sy),
            [0, 0, 0],
            "its tile in the capture"
        );
        assert_eq!(
            read_pixel(&file, 1280, ox, oy),
            [screen_there[0], screen_there[1], screen_there[2]],
            "where it is off the overview, as on the screen"
        );
    }
}

/// A blur over a blocked window is blurred once for the screen and once for
/// captures, not again each time one draws after the other: what's behind
/// it differs (the window, its black box). So too with the switcher or the
/// overview open, which draw it again (its tile, its thumbnail).
#[test]
fn a_blur_over_a_blocked_window_isnt_blurred_again_by_each_capture() {
    for open in [None, Some("Super+Tab"), Some("Super+w")] {
        assert_eq!(
            blur_passes_per_capture(open),
            0,
            "blur passes while only a window far away changed, with {open:?}"
        );
    }
}

/// A blur over a blocked window's ghost, as it closes, is the captures' own
/// too: kept apart from the screen's, the two of them kept.
#[test]
fn a_blur_over_a_blocked_windows_ghost_is_the_captures_own() {
    let mut pila = TestPila::with_config(&format!(
        "{SECRET_RULE}open-position = [500, 300]\n\
         [[window-rule]]\napp-id = \"glass\"\nblur = true\ntitle-bar = false\n\
         open-size = [200, 200]\nopen-position = [540, 300]\nopen-always-on-top = true\n\
         [animations]\nenabled = true\nslowness = 4.0\nwindow-close = 1000\n"
    ));
    let client = pila.client();
    client.window("glass").color([0, 0, 0, 0]).create();
    pila.wait_focus("glass");
    pila.settle();
    let entries = |pila: &mut TestPila| pila.state()["blur"]["entries"].as_u64().unwrap();
    capture_output_pixels(&client, "nothing blocked");
    assert_eq!(entries(&mut pila), 1, "the screen's, nothing blocked");
    let secret = client.window("secret").size(300, 200).color(RED).create();
    pila.wait_focus("secret");
    pila.settle();
    capture_output_pixels(&client, "it");
    assert_eq!(entries(&mut pila), 2, "the screen's and the captures'");
    client.destroy(secret);
    pila.wait("it closing", |s| s["animations"]["ghosts"] == 1);
    capture_output_pixels(&client, "its ghost");
    assert_eq!(entries(&mut pila), 2, "the captures' kept for its ghost");
    assert_eq!(pila.state()["animations"]["ghosts"], 1, "over too soon");
}

/// So too in the overview when the blocked window is on another workspace,
/// in its thumbnail alone: a panel's blur over the workspace strip is the
/// captures' own, kept while the screen draws again (the pointer moving).
#[test]
fn a_blur_over_a_blocked_windows_thumbnail_isnt_blurred_again_by_each_capture() {
    let mut pila = TestPila::with_config(&format!(
        "workspaces = 2\n{SECRET_RULE}open-position = [0, 0]\n\
         [[layer-rule]]\nnamespace = \"glass\"\nblur = true\n"
    ));
    let client = pila.client();
    pila.combo("Super+2");
    let secret = client.window("secret").size(400, 300).color(RED).create();
    pila.wait_focus("secret");
    pila.combo("Super+1");
    pila.wait("back on the first", |s| s["focused"].is_null());
    let (glass, _) = client.layer_surface(
        "glass",
        &LayerSpec {
            layer: Layer::Top,
            anchor: Anchor::Top | Anchor::Left | Anchor::Right,
            size: (0, 300),
            ..LayerSpec::default()
        },
        [0, 0, 0, 0],
    );
    client.wait_surface_configured(glass);
    pila.combo("Super+w");
    pila.wait("the overview", |s| s["overview"]["open"] == true);
    pila.move_to(600.0, 600.0);
    pila.settle();

    let manager: ZwlrScreencopyManagerV1 = client.bind("zwlr_screencopy_manager_v1", 3);
    let copy = |name: &str| {
        let frame = client.screencopy_frame(&manager, &client.output("HEADLESS-1"), None, name);
        let (buffer, _file) = client.capture_buffer((1280, 800), Format::Xrgb8888);
        frame.copy(&buffer);
        client.flush();
        client.wait_logged(name, "Ready");
    };
    copy("first");
    pila.move_to(610.0, 600.0);
    pila.settle();
    copy("second");
    let before = pila.settle()["blur"]["blurred"].as_u64().unwrap();
    for i in 0..5 {
        pila.move_to(600.0 + f64::from(i % 2) * 10.0, 600.0);
        pila.settle();
        copy(&format!("copy{i}"));
    }
    let blurred = pila.settle()["blur"]["blurred"].as_u64().unwrap() - before;
    assert_eq!(blurred, 0, "blur passes while only the pointer moved");
    // The glass does blur the strip: its thumbnail changing is blurred.
    client.draw(secret, None);
    client.roundtrip();
    let after = pila.settle()["blur"]["blurred"].as_u64().unwrap();
    assert!(after > before, "no blur of the strip at all");
}

/// The blur passes, with `open` pressed (and held: the switcher stays), of
/// a few captures each after a window far from the blur changed.
fn blur_passes_per_capture(open: Option<&str>) -> u64 {
    let mut pila = TestPila::with_config(&format!(
        "{SECRET_RULE}open-position = [500, 300]\n\
         [[window-rule]]\napp-id = \"glass\"\nblur = true\ntitle-bar = false\n\
         open-size = [200, 200]\nopen-position = [540, 300]\n\
         [[window-rule]]\napp-id = \"far\"\nopen-position = [0, 0]\n"
    ));
    let client = pila.client();
    client.window("secret").size(300, 200).color(RED).create();
    pila.wait_focus("secret");
    client.window("glass").color([0, 0, 0, 0]).create();
    pila.wait_focus("glass");
    let far = client.window("far").size(100, 100).create();
    pila.wait_focus("far");
    pila.settle();
    match open {
        Some("Super+Tab") => {
            pila.key_press("Super");
            pila.key("Tab");
            pila.wait("the switcher", |s| s["switcher_view"]["shown"] == true);
        }
        Some(keys) => {
            pila.combo(keys);
            pila.wait("the overview", |s| s["overview"]["open"] == true);
        }
        None => {}
    }
    pila.settle();

    let manager: ZwlrScreencopyManagerV1 = client.bind("zwlr_screencopy_manager_v1", 3);
    let copy = |name: &str| {
        let frame = client.screencopy_frame(&manager, &client.output("HEADLESS-1"), None, name);
        let (buffer, _file) = client.capture_buffer((1280, 800), Format::Xrgb8888);
        frame.copy(&buffer);
        client.flush();
        client.wait_logged(name, "Ready");
    };
    copy("first");
    client.draw(far, None);
    client.roundtrip();
    pila.settle();
    copy("second");
    let before = pila.settle()["blur"]["blurred"].as_u64().unwrap();
    for i in 0..5 {
        client.draw(far, None);
        client.roundtrip();
        pila.settle();
        copy(&format!("copy{i}"));
    }
    pila.settle()["blur"]["blurred"].as_u64().unwrap() - before
}

/// The overview's workspace thumbnails drawn for a capture with a blocked
/// window in them aren't the screen's: drawing one doesn't change the other.
#[test]
fn overview_thumbnails_with_a_blocked_window_are_drawn_apart_for_captures() {
    let mut pila = TestPila::with_config(&format!(
        "workspaces = 2\n{SECRET_RULE}open-position = [0, 0]\n\
         [[window-rule]]\napp-id = \"far\"\nopen-position = [900, 500]\n"
    ));
    let client = pila.client();
    client.window("secret").size(400, 300).color(RED).create();
    pila.wait_focus("secret");
    let far = client.window("far").size(100, 100).create();
    pila.wait_focus("far");
    pila.combo("Super+w");
    pila.wait("the overview", |s| s["overview"]["open"] == true);
    pila.settle();

    let manager: ZwlrScreencopyManagerV1 = client.bind("zwlr_screencopy_manager_v1", 3);
    for i in 0..3 {
        let name = format!("copy{i}");
        let frame = client.screencopy_frame(&manager, &client.output("HEADLESS-1"), None, &name);
        let (buffer, _file) = client.capture_buffer((1280, 800), Format::Xrgb8888);
        frame.copy(&buffer);
        client.flush();
        client.wait_logged(&name, "Ready");
        // Nothing changed on the screen: the harness checks it shows the
        // same (`PILA_HEADLESS_CHECK_REDRAWS`), its thumbnails too.
        pila.settle();
        std::thread::sleep(std::time::Duration::from_millis(100));
        pila.settle();
    }
    // And a frame of the screen after all that.
    client.draw(far, None);
    client.roundtrip();
    pila.settle();
}

/// Captured on its own, a blocked window is all black.
#[test]
fn a_window_blocked_out_from_captures_is_black_captured_alone() {
    let mut pila = TestPila::with_config(SECRET_RULE);
    let client = pila.client();
    client.window("secret").size(400, 300).color(RED).create();
    pila.wait_window("secret");
    pila.settle();
    let source = window_source(&client, "secret");
    let (session, size) = session(&client, &source, "session");
    assert_eq!(size, (400, 300));
    let (_frame, file) = capture(&client, &session, size, "frame");
    client.wait_logged("frame", "Ready");
    for (px, py) in [(1, 1), (200, 150), (398, 298)] {
        assert_eq!(read_pixel(&file, 400, px, py), [0, 0, 0], "at {px},{py}");
    }
}

/// A layer surface a rule blocks out is a black box in captures.
#[test]
fn a_layer_surface_blocked_out_from_captures_is_black_in_them() {
    let mut pila = TestPila::with_config(
        "[[layer-rule]]\nnamespace = \"secret\"\nblock-out-from = \"capture\"\n",
    );
    let client = pila.client();
    let (surface, _) = client.layer_surface(
        "secret",
        &LayerSpec {
            layer: Layer::Top,
            size: (200, 200),
            ..LayerSpec::default()
        },
        RED,
    );
    client.wait_surface_configured(surface);
    pila.settle();
    // Centered: 540,300 to 740,500.
    assert_eq!(pila.pixel(640.0, 400.0), [255, 0, 0, 255]);
    let source = client.output_source("HEADLESS-1");
    let (session, size) = session(&client, &source, "session");
    let (_frame, file) = capture(&client, &session, size, "frame");
    client.wait_logged("frame", "Ready");
    assert_eq!(read_pixel(&file, 1280, 640, 400), [0, 0, 0]);
    assert_eq!(read_pixel(&file, 1280, 5, 795), BACKGROUND);
}

/// A drag's icon from an app whose window is blocked out of captures (a
/// thumbnail of what's dragged, often) shows under the pointer on the
/// screen, and isn't in a capture; another app's is.
#[test]
fn a_drag_icon_of_a_blocked_app_is_not_in_captures() {
    use wayland_client::protocol::wl_data_device_manager::DndAction;
    const ICON: [u8; 4] = [255, 255, 0, 255]; // magenta
    let mut pila = TestPila::with_config(&format!("{SECRET_RULE}open-position = [100, 100]\n"));
    let client = pila.client();
    let window = client.window("secret").size(400, 300).color(RED).create();
    pila.wait_focus("secret");
    pila.move_to(150.0, 150.0);
    pila.press("left");
    client.wait_pressed();
    let source = client.data_source("drag", "dragged text");
    source.set_actions(DndAction::Copy);
    let icon = client.painted_surface(ICON, (40, 40));
    client.start_drag(&source, window, Some(&icon));
    client.roundtrip();
    // Out over the background, away from the window.
    pila.move_to(800.0, 600.0);
    client.roundtrip();
    pila.settle();
    assert_eq!(
        pila.pixel(820.0, 620.0),
        [255, 0, 255, 255],
        "on the screen"
    );

    let pixels = capture_output_pixels(&client, "a drag");
    assert_eq!(pixel_at(&pixels, 820, 620), BACKGROUND, "in a capture");
    pila.release("left");
    client.wait_logged("drag", "Cancelled");

    // From another window of the app, its blocked one minimized: the icon
    // is still the app's.
    pila.settle();
    pila.combo("Super+n");
    pila.wait("it minimized", |s| {
        window_in(s, "secret").is_some_and(|w| w["minimized"] == true)
    });
    let notes = client.window("notes").size(300, 200).create();
    pila.wait_focus("notes");
    let (x, y, ..) = pila.geometry("notes");
    pila.settle();
    client.roundtrip();
    // The first drag's press out of the way.
    client.clear_events();
    pila.move_to(x as f64 + 50.0, y as f64 + 50.0);
    pila.press("left");
    client.wait_pressed();
    let source = client.data_source("drag 2", "dragged text");
    source.set_actions(DndAction::Copy);
    let icon = client.painted_surface(ICON, (40, 40));
    client.start_drag(&source, notes, Some(&icon));
    client.roundtrip();
    pila.move_to(800.0, 600.0);
    client.roundtrip();
    pila.settle();
    assert_eq!(pila.pixel(820.0, 620.0), [255, 0, 255, 255]);
    let pixels = capture_output_pixels(&client, "a drag from its other window");
    assert_eq!(
        pixel_at(&pixels, 820, 620),
        BACKGROUND,
        "in a capture, from its other window"
    );
    pila.release("left");
    client.wait_logged("drag 2", "Cancelled");

    // Another app, with no window blocked: its drag's icon is captured.
    let other = pila.client();
    let window = other.window("plain").size(300, 200).create();
    pila.wait_focus("plain");
    let (x, y, ..) = pila.geometry("plain");
    pila.move_to(x as f64 + 50.0, y as f64 + 50.0);
    pila.press("left");
    other.wait_pressed();
    let source = other.data_source("drag", "dragged text");
    source.set_actions(DndAction::Copy);
    let icon = other.painted_surface(ICON, (40, 40));
    other.start_drag(&source, window, Some(&icon));
    other.roundtrip();
    pila.move_to(800.0, 600.0);
    other.roundtrip();
    pila.settle();
    assert_eq!(pila.pixel(820.0, 620.0), [255, 0, 255, 255]);
    let pixels = capture_output_pixels(&client, "another app's drag");
    assert_eq!(pixel_at(&pixels, 820, 620), [255, 0, 255], "in a capture");
    pila.release("left");
    other.wait_logged("drag", "Cancelled");
}

/// The overview shows a blocked window twice, at its place and in its
/// workspace's thumbnail: a capture draws a box for each, and with nothing
/// changing on the screen the next capture with damage waits, as it does
/// with nothing blocked (each box keeps its size from one frame to the next).
#[test]
fn a_blocked_window_in_the_overview_brings_no_damage_of_its_own() {
    let mut pila = TestPila::with_config(&format!("{SECRET_RULE}open-position = [100, 100]\n"));
    let client = pila.client();
    let other = client
        .window("other")
        .size(200, 150)
        .color([255, 0, 0, 255])
        .create();
    pila.wait_focus("other");
    client.window("secret").size(400, 300).color(RED).create();
    pila.wait_focus("secret");
    pila.move_to(1200.0, 780.0);
    pila.combo("Super+w");
    pila.wait("the overview", |s| s["overview"]["open"] == true);
    pila.settle();
    let manager: ZwlrScreencopyManagerV1 = client.bind("zwlr_screencopy_manager_v1", 3);
    let output = client.output("HEADLESS-1");
    for name in ["first", "second", "third"] {
        let frame = client.screencopy_frame(&manager, &output, None, name);
        let (buffer, _) = client.capture_buffer((1280, 800), Format::Xrgb8888);
        frame.copy_with_damage(&buffer);
        client.flush();
        if name == "first" {
            client.wait_logged(name, "Ready");
            continue;
        }
        std::thread::sleep(Duration::from_millis(200));
        client.roundtrip();
        assert!(
            !client.has_logged(name, "Ready"),
            "{name}: a frame with nothing changed"
        );
        // A change elsewhere: the frame comes.
        client.draw(other, None);
        client.wait_logged(name, "Ready");
    }
}

/// Whether `pixels` (`capture_output_pixels`) have some of the not blocked
/// layer surface's blue, faded or not.
fn has_blue(pixels: &[u8]) -> bool {
    pixels.as_chunks::<4>().0.iter().any(|px| {
        let (b, g, r) = (px[0] as i32, px[1] as i32, px[2] as i32);
        b > r + 40 && b > g + 40
    })
}

/// Layer surfaces fading in and out (a launcher, a notification), one
/// blocked out of captures and one not: the blocked one's red is in no
/// capture, steady or fading either way; the other's blue is in each.
#[test]
fn a_blocked_layer_surface_is_in_no_capture_fading_in_or_out() {
    let mut pila = TestPila::with_config(
        "[[layer-rule]]\nnamespace = \"secret\"\nblock-out-from = \"capture\"\n\
         [animations]\nenabled = true\nslowness = 4.0\nlayer = 1000\n",
    );
    let client = pila.client();
    let spec = |anchor: Anchor| LayerSpec {
        anchor,
        margin: (0, 100, 0, 100),
        ..LayerSpec::default()
    };
    let (secret, secret_layer) = client.layer_surface("secret", &spec(Anchor::Left), RED);
    let (plain, plain_layer) =
        client.layer_surface("plain", &spec(Anchor::Right), [255, 0, 0, 255]);
    client.wait_surface_configured(secret);
    client.wait_surface_configured(plain);
    // Its left edge 100 from the output's, centered: 100,350 to 300,450.
    pila.wait_pixel_is(200.0, 400.0, "it fading in, reddish", |px| {
        i32::from(px[0]) > i32::from(px[1]) + 80
    });
    let pixels = assert_no_red_in_a_capture(&client, "fading in");
    assert!(has_blue(&pixels), "the other fading in");
    assert_eq!(pila.state()["animations"]["running"], true, "over too soon");
    pila.settle();
    let pixels = assert_no_red_in_a_capture(&client, "steady");
    assert!(has_blue(&pixels), "the other");

    for (layer, surface) in [(secret_layer, secret), (plain_layer, plain)] {
        layer.destroy();
        client.wl_surface_of(surface).destroy();
    }
    client.flush();
    pila.wait("them fading out", |s| s["animations"]["layer_ghosts"] == 2);
    let pixels = assert_no_red_in_a_capture(&client, "fading out");
    assert!(has_blue(&pixels), "the other fading out");
    assert_eq!(pila.state()["animations"]["running"], true, "over too soon");
}

/// A blocked window on the second output, captured there: black where it
/// is on that output, and its tile in the switcher shown there, each box
/// placed from that output's corner.
#[test]
fn a_blocked_window_on_another_output_is_black_where_it_is() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1024x768".into()),
        config: format!("{SECRET_RULE}open-position = [1380, 100]\n"),
        ..Default::default()
    });
    let client = pila.client();
    client.window("secret").size(400, 300).color(RED).create();
    pila.wait_focus("secret");
    pila.settle();
    assert_eq!(pila.pixel(1430.0, 150.0), [255, 0, 0, 255], "on the screen");
    let manager: ZwlrScreencopyManagerV1 = client.bind("zwlr_screencopy_manager_v1", 3);
    let frame = client.screencopy_frame(&manager, &client.output("B"), None, "b");
    let (buffer, file) = client.capture_buffer((1024, 768), Format::Xrgb8888);
    frame.copy(&buffer);
    client.flush();
    client.wait_logged("b", "Ready");
    assert_eq!(
        read_pixel(&file, 1024, 150, 150),
        [0, 0, 0],
        "in its capture"
    );
    assert_eq!(read_pixel(&file, 1024, 900, 700), BACKGROUND, "around it");
    frame.destroy();

    client
        .window("other")
        .size(200, 150)
        .color([255, 0, 0, 255])
        .create();
    pila.wait_focus("other");
    // The switcher opens on the pointer's output.
    pila.move_to(1800.0, 600.0);
    pila.key_press("Super");
    pila.key("Tab");
    let state = pila.wait("the switcher on B", |s| {
        s["switcher_view"]["shown"] == true && s["switcher_view"]["output"] == "B"
    });
    pila.settle();
    let tile = state["switcher_view"]["tiles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["app_id"] == "secret")
        .map(|t| rect(&t["rect"]))
        .unwrap();
    let (tx, ty) = (tile.0 + tile.2 / 2, tile.1 + tile.3 / 3);
    assert_eq!(
        pila.pixel(tx as f64, ty as f64),
        [255, 0, 0, 255],
        "its tile"
    );
    let frame = client.screencopy_frame(&manager, &client.output("B"), None, "tile");
    let (buffer, file) = client.capture_buffer((1024, 768), Format::Xrgb8888);
    frame.copy(&buffer);
    client.flush();
    client.wait_logged("tile", "Ready");
    assert_eq!(
        read_pixel(&file, 1024, (tx - 1280) as i32, ty as i32),
        [0, 0, 0],
        "its tile in B's capture"
    );
    pila.key_release("Super");
}

/// A screencopy of the whole output (HEADLESS-1, 1280x800): its pixels,
/// B, G, R, X each.
fn capture_output_pixels(client: &Client, what: &str) -> Vec<u8> {
    let manager: ZwlrScreencopyManagerV1 = client.bind("zwlr_screencopy_manager_v1", 3);
    let tag = format!("copy: {what}");
    let frame = client.screencopy_frame(&manager, &client.output("HEADLESS-1"), None, &tag);
    let (buffer, file) = client.capture_buffer((1280, 800), Format::Xrgb8888);
    frame.copy(&buffer);
    client.flush();
    client.wait_logged(&tag, "Ready");
    let mut pixels = vec![0u8; 1280 * 800 * 4];
    std::os::unix::fs::FileExt::read_exact_at(&file, &mut pixels, 0).unwrap();
    frame.destroy();
    buffer.destroy();
    manager.destroy();
    pixels
}

/// The pixel at `x`, `y` of `capture_output_pixels`, as [r, g, b].
fn pixel_at(pixels: &[u8], x: i32, y: i32) -> [u8; 3] {
    let at = ((y * 1280 + x) * 4) as usize;
    [pixels[at + 2], pixels[at + 1], pixels[at]]
}

/// A screencopy of the whole output, taken while `what` shows, scanned for
/// the blocked window's red, blended or not: none may be in it. Its pixels.
fn assert_no_red_in_a_capture(client: &Client, what: &str) -> Vec<u8> {
    let pixels = capture_output_pixels(client, what);
    // Red over the others, at any opacity a fade gives it.
    let red = pixels.as_chunks::<4>().0.iter().position(|px| {
        let (b, g, r) = (px[0] as i32, px[1] as i32, px[2] as i32);
        r > g + 40 && r > b + 40
    });
    if let Some(at) = red {
        panic!(
            "{what}: the blocked window's red in a capture at {},{}",
            at % 1280,
            at / 1280
        );
    }
    pixels
}

// Every way Pila draws a window, swept with one blocked out of captures, a
// test per kind of effect so they run side by side: the
// `a_blocked_window_is_in_no_capture_*` ones. A translucent window with a
// blurred backdrop stays over part of it all along: what's blurred behind it
// in a capture must be the capture's own. No capture taken meanwhile shows
// any of its red. A new way to draw a window goes in here too, with what
// `block_out::mark` does about it.

/// The sweep's windows' rules: "secret" is the one blocked.
fn sweep_rules() -> String {
    format!(
        "{SECRET_RULE}open-position = [100, 100]\n\
         [[window-rule]]\napp-id = \"other\"\nopen-position = [800, 400]\n\
         [[window-rule]]\napp-id = \"glass\"\nblur = true\ntitle-bar = false\n\
         open-size = [200, 200]\nopen-position = [250, 200]\nopen-always-on-top = true\n"
    )
}

/// A Pila with the sweep's other windows open: a plain one and the glass.
/// Animations are off, so that opening windows takes no time, until
/// `animate_slowly`.
fn sweep() -> (TestPila, Client) {
    let mut pila = TestPila::with_config(&sweep_rules());
    let client = pila.client();
    // Away from the hot corner and the title bars' buttons.
    pila.move_to(1200.0, 780.0);
    client
        .window("other")
        .size(300, 200)
        .color([255, 0, 0, 255])
        .create();
    pila.wait_focus("other");
    client.window("glass").color([0, 0, 0, 0]).create();
    pila.wait_focus("glass");
    pila.settle();
    (pila, client)
}

/// The blocked window, with a client-side shadow as GTK draws, so its
/// geometry doesn't start at its surface's corner.
fn open_secret(client: &Client) -> Window {
    client
        .window("secret")
        .size(400, 300)
        .csd_shadow(20)
        .color(RED)
        .create()
}

/// A popup of `secret`, open and steady, past its bottom-right corner, where
/// nothing else is red.
fn secret_popup(pila: &mut TestPila, client: &Client, secret: Window) -> XdgPopup {
    pila.wait_focus("secret");
    pila.settle();
    let (x, y, ..) = pila.geometry("secret");
    let placement = common::protocols::Placement {
        anchor_rect: (390, 290, 1, 1),
        ..Default::default()
    };
    let (_, popup) = client.popup("menu", Ok(secret), &placement, false, RED);
    pila.wait_pixel((x + 440) as f64, (y + 330) as f64, [255, 0, 0, 255]);
    assert_eq!(
        pila.pixel((x + 50) as f64, (y + 50) as f64),
        [255, 0, 0, 255],
        "it on the screen"
    );
    pila.settle();
    popup
}

/// Turn on animations that last 4 s each: one capture fits well within one,
/// and `assert_no_red_during` checks it did.
fn animate_slowly(pila: &mut TestPila) {
    pila.wait_log("watching the config for changes");
    pila.write_config(&format!(
        "{}[animations]\nenabled = true\nslowness = 4.0\nwindow-open = 1000\n\
         window-close = 1000\nminimize = 1000\nmaximize = 1000\nworkspace = 1000\n\
         overview = 1000\n",
        sweep_rules()
    ));
    pila.wait_log("summary=\"Config reloaded\"");
    pila.settle();
}

/// `assert_no_red_in_a_capture` during an animation: `what` is still going
/// on after it.
fn assert_no_red_during(pila: &mut TestPila, client: &Client, what: &str) -> Vec<u8> {
    let pixels = assert_no_red_in_a_capture(client, what);
    assert_eq!(
        pila.state()["animations"]["running"],
        true,
        "{what} was over before its capture"
    );
    pixels
}

/// What the sweep's slides are compared with: with nothing blocked, one is
/// captured as it shows, its pictures.
#[test]
fn a_slide_with_nothing_blocked_is_captured_as_it_shows() {
    let (mut pila, client) = sweep();
    animate_slowly(&mut pila);
    pila.combo("Super+2");
    pila.wait("sliding", |s| s["animations"]["slide"] == true);
    let pixels = assert_no_red_during(&mut pila, &client, "sliding, nothing blocked");
    assert!(
        pixels.as_chunks::<4>().0.iter().any(|px| {
            let (b, g, r) = (px[0] as i32, px[1] as i32, px[2] as i32);
            b > r + 40 && b > g + 40
        }),
        "the slide's pictures (the other window) in a capture with nothing blocked"
    );
}

/// Opening, steady (its popup too), closing, and a slide away from it while
/// it closes.
#[test]
fn a_blocked_window_is_in_no_capture_opening_or_closing() {
    let (mut pila, client) = sweep();
    animate_slowly(&mut pila);
    let secret = open_secret(&client);
    // Captured once it's red enough on the screen to be seen in a capture.
    // Where the glass isn't over it.
    pila.wait_pixel_is(200.0, 250.0, "it opening, reddish", |px| {
        i32::from(px[0]) > i32::from(px[1]) + 80
    });
    assert_no_red_during(&mut pila, &client, "opening");

    let popup = secret_popup(&mut pila, &client, secret);
    let (x, y, ..) = pila.geometry("secret");
    let pixels = assert_no_red_in_a_capture(&client, "steady, with a popup");
    assert_eq!(pixel_at(&pixels, x as i32 + 50, y as i32 + 50), [0, 0, 0]);
    assert_eq!(
        pixel_at(&pixels, x as i32 + 440, y as i32 + 330),
        [0, 0, 0],
        "its popup"
    );

    popup.destroy();
    client.destroy(secret);
    pila.wait("it closing", |s| s["animations"]["ghosts"] == 1);
    assert_no_red_during(&mut pila, &client, "closing");
    // Its ghost alone is blocked too: no slide's pictures with it.
    pila.combo("Super+2");
    pila.wait("sliding away from it closing", |s| {
        s["animations"]["slide"] == true && s["animations"]["ghosts"] == 1
    });
    assert_no_red_during(&mut pila, &client, "sliding away from it closing");
}

/// Maximizing and going fullscreen.
#[test]
fn a_blocked_window_is_in_no_capture_changing_size() {
    let (mut pila, client) = sweep();
    let secret = open_secret(&client);
    secret_popup(&mut pila, &client, secret);
    animate_slowly(&mut pila);

    pila.combo("Super+m");
    pila.wait("it maximizing", |s| s["animations"]["running"] == true);
    assert_no_red_during(&mut pila, &client, "maximizing");
    pila.settle();
    pila.combo("Super+m");
    pila.settle();

    pila.combo("Super+f");
    pila.wait("it going fullscreen", |s| {
        s["animations"]["running"] == true
    });
    assert_no_red_during(&mut pila, &client, "going fullscreen");
}

/// Minimizing, and its tile in the switcher.
#[test]
fn a_blocked_window_is_in_no_capture_minimizing_or_in_the_switcher() {
    let (mut pila, client) = sweep();
    let secret = open_secret(&client);
    secret_popup(&mut pila, &client, secret);
    animate_slowly(&mut pila);

    pila.combo("Super+n");
    pila.wait("it minimizing", |s| s["animations"]["running"] == true);
    assert_no_red_during(&mut pila, &client, "minimizing");
    pila.settle();

    pila.key_press("Super");
    pila.key("Tab");
    pila.wait("its tile in the switcher", |s| {
        s["switcher_view"]["tiles"]
            .as_array()
            .is_some_and(|tiles| tiles.iter().any(|t| t["app_id"] == "secret"))
    });
    pila.settle();
    let tile = pila.state()["switcher_view"]["tiles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["app_id"] == "secret")
        .map(|t| rect(&t["rect"]))
        .unwrap();
    let pixels = assert_no_red_in_a_capture(&client, "the switcher");
    assert_eq!(
        pixel_at(
            &pixels,
            (tile.0 + tile.2 / 2) as i32,
            (tile.1 + tile.3 / 3) as i32
        ),
        [0, 0, 0],
        "its tile's preview"
    );
    // Another window picked: minimized, it shows in its tile alone.
    pila.key("Tab");
    pila.wait("another window picked", |s| {
        s["switch"]["order"][s["switch"]["index"].as_u64().unwrap() as usize] != "secret"
    });
    pila.settle();
    let pixels = assert_no_red_in_a_capture(&client, "the switcher, another window picked");
    assert_eq!(
        pixel_at(
            &pixels,
            (tile.0 + tile.2 / 2) as i32,
            (tile.1 + tile.3 / 3) as i32
        ),
        [0, 0, 0],
        "its tile's preview, another window picked"
    );
    pila.key_release("Super");
}

/// The overview opening, open and closing.
#[test]
fn a_blocked_window_is_in_no_capture_in_the_overview() {
    let (mut pila, client) = sweep();
    let secret = open_secret(&client);
    secret_popup(&mut pila, &client, secret);
    animate_slowly(&mut pila);

    pila.combo("Super+w");
    pila.wait("the overview opening", |s| {
        s["overview"]["open"] == true && s["animations"]["running"] == true
    });
    assert_no_red_during(&mut pila, &client, "the overview opening");
    pila.settle();
    assert_no_red_in_a_capture(&client, "the overview");
    pila.combo("Super+w");
    pila.wait("the overview closing", |s| {
        s["animations"]["running"] == true
    });
    assert_no_red_during(&mut pila, &client, "the overview closing");
}

/// A workspace slide each way.
#[test]
fn a_blocked_window_is_in_no_capture_as_its_workspace_slides() {
    let (mut pila, client) = sweep();
    let secret = open_secret(&client);
    secret_popup(&mut pila, &client, secret);
    animate_slowly(&mut pila);

    pila.combo("Super+2");
    pila.wait("sliding away", |s| s["animations"]["slide"] == true);
    assert_no_red_during(&mut pila, &client, "sliding away");
    pila.settle();
    pila.combo("Super+1");
    pila.wait("sliding back", |s| s["animations"]["slide"] == true);
    assert_no_red_during(&mut pila, &client, "sliding back");
}

// --- Capture indicator -------------------------------------------------------

/// What the state dump lists as capturing.
fn captures(state: &Value) -> Vec<Value> {
    state["capture_indicator"]["captures"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// The test's own program name, as Pila reads it from `/proc/<pid>/exe`.
fn own_name() -> String {
    std::env::current_exe()
        .unwrap()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

/// An output captured: listed with the program's name, the middle of its
/// top edge lit on the screen and not in the capture; after the session
/// ends, still for a moment, then neither.
#[test]
fn an_output_being_captured_is_listed_and_lit_on_the_screen_alone() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let corner = (640.0, 0.0);
    let before = pila.settle();
    assert_eq!(captures(&before), Vec::<Value>::new());
    let unlit = pila.pixel(corner.0, corner.1);
    assert_ne!(unlit, ACCENT);
    let top_right = pila.pixel(1279.0, 0.0);
    let source = client.output_source("HEADLESS-1");
    let (session, size) = session(&client, &source, "lit");
    let name = own_name();
    let state = pila.wait("listed by name", |s| {
        captures(s)
            .first()
            .is_some_and(|c| c["app"] == name.as_str())
    });
    assert_eq!(
        captures(&state),
        vec![serde_json::json!({
            "app": name,
            "protocol": "ext-image-copy-capture",
            "target": { "kind": "output", "output": "HEADLESS-1" },
        })]
    );
    assert_eq!(
        state["capture_indicator"]["lights"],
        serde_json::json!(["HEADLESS-1"])
    );
    pila.wait_pixel(corner.0, corner.1, ACCENT);
    assert_eq!(pila.pixel(1279.0, 0.0), top_right, "the corner lit");
    // Not in what's captured.
    let (_frame, file) = capture(&client, &session, size, "frame");
    client.wait_logged("frame", "Ready");
    let px = read_pixel(&file, size.0, size.0 / 2, 0);
    assert_eq!(
        px,
        [unlit[0], unlit[1], unlit[2]],
        "the light in the capture"
    );

    session.destroy();
    client.flush();
    let ended = std::time::Instant::now();
    pila.wait("unlisted", |s| captures(s).is_empty());
    assert!(
        ended.elapsed() >= Duration::from_millis(800),
        "gone after {:?}, not held",
        ended.elapsed()
    );
    pila.wait_pixel(corner.0, corner.1, unlit);
}

/// A one-shot screenshot (grim's screencopy: one frame, then gone) is
/// listed for a moment after it's done.
#[test]
fn a_screenshot_is_listed_for_a_moment() {
    let mut pila = TestPila::start();
    let client = pila.client();
    pila.settle();
    let (frame, _file) = client.screencopy("HEADLESS-1", "shot");
    frame.destroy();
    client.flush();
    let state = pila.state();
    let listed = captures(&state);
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0]["protocol"], "wlr-screencopy");
    assert_eq!(listed[0]["target"]["kind"], "output");
    pila.wait("unlisted", |s| captures(s).is_empty());
}

/// A screenshot over before anyone could look is still named afterwards:
/// `captures`' `last` is the capture that ended most recently, with when,
/// and `pila msg captures` says so.
#[test]
fn the_last_capture_is_named_after_it_ends() {
    let mut pila = TestPila::start();
    let client = pila.client();
    pila.settle();
    let json = |pila: &TestPila| -> Value {
        let out = pila.msg(&["--json", "captures"]);
        serde_json::from_slice(&out.stdout).unwrap()
    };
    assert!(json(&pila)["last"].is_null(), "nothing captured yet");

    let before = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let (frame, _file) = client.screencopy("HEADLESS-1", "shot");
    frame.destroy();
    client.flush();
    pila.wait("unlisted", |s| captures(s).is_empty());

    let answer = json(&pila);
    assert_eq!(answer["captures"], serde_json::json!([]));
    let last = &answer["last"];
    assert_eq!(last["app"], own_name().as_str(), "{last}");
    assert_eq!(last["protocol"], "wlr-screencopy");
    assert_eq!(last["target"]["kind"], "output");
    assert_eq!(last["target"]["output"], "HEADLESS-1");
    let ended = last["ended"].as_u64().expect("ended, in Unix seconds");
    assert!(
        ended >= before && ended <= before + 30,
        "{ended} vs {before}"
    );

    let out = pila.msg(&["captures"]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.starts_with("nothing is capturing the screen\n"),
        "{text}"
    );
    let expected = format!(
        "last: {}  screen HEADLESS-1  (wlr-screencopy), ",
        own_name()
    );
    assert!(
        text.contains(&expected) && text.trim_end().ends_with(" ago"),
        "{text}"
    );
}

/// Wait for `f` to give something, polling as `TestPila::wait` does.
fn eventually<T>(what: &str, f: impl Fn() -> Option<T>) -> T {
    let started = std::time::Instant::now();
    loop {
        if let Some(value) = f() {
            return value;
        }
        assert!(started.elapsed() < TIMEOUT, "never: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A capture puts an icon in the tray, named in its tooltip, with a Stop in
/// its menu that ends it; the program can't capture again on that
/// connection (it would start over at once), but can once it connects
/// again; with nothing captured, the icon leaves the tray.
#[test]
fn a_capture_is_in_the_tray_and_its_menu_stops_it() {
    let bus = notifications::Bus::start();
    let watcher = bus.tray_watcher();
    let host = bus.host();
    let mut pila = TestPila::start_with(Options {
        env: vec![bus.env()],
        ..Default::default()
    });
    let client = pila.client();
    pila.settle();
    let source = client.output_source("HEADLESS-1");
    let (_session, _size) = session(&client, &source, "tray");
    let item = watcher.wait_for(1);
    assert!(item.starts_with("org.kde.StatusNotifierItem-"), "{item}");
    assert_eq!(
        String::try_from(host.property(&item, "Status")).unwrap(),
        "Active"
    );
    let icons: Vec<common::tray::Pixmap> = host.property(&item, "IconPixmap").try_into().unwrap();
    assert!(!icons.is_empty(), "no icon");
    // Named once its executable is read.
    let what = format!("{} (screen HEADLESS-1, ext-image-copy-capture)", own_name());
    eventually("the tooltip names it", || {
        (host.tooltip(&item).1 == what).then_some(())
    });
    assert_eq!(host.tooltip(&item).0, "Capturing the screen");
    let stop = format!("Stop {what}");
    let menu = eventually("a Stop in the menu", || {
        let menu = host.menu(&item);
        (menu.len() == 1 && menu[0].label == stop).then_some(menu)
    });

    host.click(&item, menu[0].id);
    client.wait_logged("tray", "Stopped");
    // Not again on that connection.
    let manager: ExtImageCopyCaptureManagerV1 = client.bind("ext_image_copy_capture_manager_v1", 1);
    let again = client.output_source("HEADLESS-1");
    let _again =
        manager.create_session(&again, CaptureOptions::empty(), &client.qh, "again".into());
    client.flush();
    client.wait_logged("again", "Stopped");
    pila.wait("unlisted", |s| captures(s).is_empty());
    eventually("out of the tray", || (!host.on_bus(&item)).then_some(()));

    // Connected again, it may.
    let restarted = pila.client();
    let source = restarted.output_source("HEADLESS-1");
    let (_session, _size) = session(&restarted, &source, "restarted");
    assert!(!restarted.has_logged("restarted", "Stopped"));
    assert_eq!(watcher.wait_for(2), item, "back in the tray");
}

/// The tray item says what trays read of it (a menu, in the application
/// status category), and its menu answers every dbusmenu call a host may
/// make: its items' properties alone or in groups (an id or a property it
/// hasn't is an error, or left out of a group), events in groups (only a
/// Stop's click stops its capture; ids it doesn't have are named back),
/// nothing to prepare before showing, and its version and direction.
#[test]
fn the_tray_item_answers_what_tray_hosts_ask() {
    use zbus::{OwnedObjectPath, OwnedVariant, Variant as Value};
    type Properties = std::collections::HashMap<String, OwnedVariant>;
    let bus = notifications::Bus::start();
    let watcher = bus.tray_watcher();
    let host = bus.host();
    let mut pila = TestPila::start_with(Options {
        env: vec![bus.env()],
        ..Default::default()
    });
    let client = pila.client();
    pila.settle();
    let source = client.output_source("HEADLESS-1");
    let (_session, _size) = session(&client, &source, "tray");
    let item = watcher.wait_for(1);
    let text = |name: &str| String::try_from(host.property(&item, name)).unwrap();
    assert_eq!(text("Category"), "ApplicationStatus");
    assert_eq!(text("Id"), "pila-captures");
    assert_eq!(text("Title"), "Screen capture");
    assert!(bool::try_from(host.property(&item, "ItemIsMenu")).unwrap());
    let menu_path: OwnedObjectPath = host.property(&item, "Menu").try_into().unwrap();
    assert_eq!(menu_path.as_str(), "/MenuBar");
    let menu_text = |name: &str| String::try_from(host.menu_property(&item, name)).unwrap();
    assert_eq!(
        u32::try_from(host.menu_property(&item, "Version")).unwrap(),
        3
    );
    assert_eq!(menu_text("TextDirection"), "ltr");
    assert_eq!(menu_text("Status"), "normal");

    // Once the program's name is read (its process id until then): the
    // label mustn't change between the reads below.
    let stop = eventually("a Stop in the menu, with the program's name", || {
        host.menu(&item)
            .first()
            .filter(|stop| !stop.label.contains("process "))
            .cloned()
    });
    let dbusmenu = "com.canonical.dbusmenu";
    let group: Vec<(i32, Properties)> = host
        .call(
            &item,
            "/MenuBar",
            dbusmenu,
            "GetGroupProperties",
            &(vec![0, stop.id, 999], Vec::<String>::new()),
        )
        .unwrap()
        .body()
        .deserialize()
        .unwrap();
    let ids: Vec<i32> = group.iter().map(|(id, _)| *id).collect();
    assert_eq!(
        ids,
        [0, stop.id],
        "the root and the Stop, not an id it hasn't"
    );
    let label: OwnedVariant = host
        .call(
            &item,
            "/MenuBar",
            dbusmenu,
            "GetProperty",
            &(stop.id, "label"),
        )
        .unwrap()
        .body()
        .deserialize()
        .unwrap();
    assert_eq!(
        String::try_from(label).unwrap(),
        stop.label.replace('_', "__")
    );
    let get =
        |id: i32, name: &str| host.call(&item, "/MenuBar", dbusmenu, "GetProperty", &(id, name));
    assert!(get(999, "label").is_err(), "an id it hasn't");
    assert!(get(stop.id, "icon-name").is_err(), "a property it hasn't");
    let layout = host.call(
        &item,
        "/MenuBar",
        dbusmenu,
        "GetLayout",
        &(999i32, -1i32, Vec::<String>::new()),
    );
    assert!(layout.is_err(), "the layout under an id it hasn't");
    let event = host.call(
        &item,
        "/MenuBar",
        dbusmenu,
        "Event",
        &(999i32, "clicked", Value::from(0i32), 0u32),
    );
    assert!(event.is_err(), "an event of an id it hasn't");

    let shows: bool = host
        .call(&item, "/MenuBar", dbusmenu, "AboutToShow", &(0i32,))
        .unwrap()
        .body()
        .deserialize()
        .unwrap();
    assert!(!shows, "nothing to update before showing");
    let (updated, unknown): (Vec<i32>, Vec<i32>) = host
        .call(
            &item,
            "/MenuBar",
            dbusmenu,
            "AboutToShowGroup",
            &(vec![0i32, stop.id],),
        )
        .unwrap()
        .body()
        .deserialize()
        .unwrap();
    assert!(updated.is_empty() && unknown.is_empty());

    // A group: the Stop hovered (nothing), an id it hasn't (named back).
    let events = |events: Vec<(i32, &str)>| -> Vec<i32> {
        let events: Vec<(i32, &str, Value<'_>, u32)> = events
            .into_iter()
            .map(|(id, event)| (id, event, Value::from(0i32), 0u32))
            .collect();
        host.call(&item, "/MenuBar", dbusmenu, "EventGroup", &(events,))
            .unwrap()
            .body()
            .deserialize()
            .unwrap()
    };
    assert_eq!(events(vec![(stop.id, "hovered"), (999, "clicked")]), [999]);
    client.roundtrip();
    pila.settle();
    client.roundtrip();
    assert!(
        !client.has_logged("tray", "Stopped"),
        "a hover stops nothing"
    );
    assert_eq!(events(vec![(stop.id, "clicked")]), Vec::<i32>::new());
    client.wait_logged("tray", "Stopped");
}

/// The tray icon is on the session bus `[environment]` names, read again
/// at a reload: the next change of the captures (one more, one fewer)
/// moves it there from the bus it was on. A bus it can't reach leaves no icon, and is logged.
#[test]
fn the_tray_icon_moves_to_the_bus_the_config_names() {
    let first = notifications::Bus::start();
    let first_watcher = first.tray_watcher();
    let first_host = first.host();
    let second = notifications::Bus::start();
    let second_watcher = second.tray_watcher();
    let mut pila = TestPila::start_with(Options {
        env: vec![first.env()],
        ..Default::default()
    });
    let client = pila.client();
    pila.settle();
    let screen = client.output_source("HEADLESS-1");
    let (_one, _) = session(&client, &screen, "one");
    let item = first_watcher.wait_for(1);

    pila.write_config(&format!(
        "[environment]\nDBUS_SESSION_BUS_ADDRESS = \"{}\"\n",
        second.env().1
    ));
    pila.wait_log("config reloaded");
    // Another capture (of a window) changes the item.
    client.window("a").create();
    pila.wait_window("a");
    let window = window_source(&client, "a");
    let (two, _) = session(&client, &window, "two");
    assert_eq!(
        second_watcher.wait_for(1),
        item,
        "on the bus the config names"
    );
    eventually("gone from the first bus", || {
        (!first_host.on_bus(&item)).then_some(())
    });

    pila.write_config("[environment]\nDBUS_SESSION_BUS_ADDRESS = \"unix:path=/nonexistent/bus\"\n");
    pila.wait_log("config reloaded");
    // The window's capture ended changes the item again.
    two.destroy();
    client.flush();
    pila.wait_log("tray: can't connect to the session bus");
    assert!(pila.alive());
}

/// The tray's Stop ends all of its app's captures: a screencopy it has
/// waiting for damage fails too, as well as its session.
#[test]
fn a_stop_in_the_tray_fails_the_screencopy_its_app_waits_for() {
    let bus = notifications::Bus::start();
    let watcher = bus.tray_watcher();
    let host = bus.host();
    let mut pila = TestPila::start_with(Options {
        env: vec![bus.env()],
        ..Default::default()
    });
    let client = pila.client();
    pila.settle();
    let source = client.output_source("HEADLESS-1");
    let (_session, _size) = session(&client, &source, "tray");
    let item = watcher.wait_for(1);
    let manager: ZwlrScreencopyManagerV1 = client.bind("zwlr_screencopy_manager_v1", 3);
    let output = client.output("HEADLESS-1");
    let (buffer, _) = client.capture_buffer((1280, 800), Format::Xrgb8888);
    let first = client.screencopy_frame(&manager, &output, None, "first");
    first.copy_with_damage(&buffer);
    client.flush();
    client.wait_logged("first", "Ready");
    pila.settle();
    let waiting = client.screencopy_frame(&manager, &output, None, "waiting");
    waiting.copy_with_damage(&buffer);
    client.flush();
    client.roundtrip();
    pila.settle();
    assert!(!client.has_logged("waiting", "Ready"), "nothing changed");
    let stop = eventually("a Stop in the menu", || host.menu(&item).first().cloned());
    host.click(&item, stop.id);
    client.wait_logged("tray", "Stopped");
    client.wait_logged("waiting", "Failed");
}

/// `[permissions] tray = false`: no icon in the tray.
#[test]
fn the_tray_icon_can_be_turned_off() {
    let bus = notifications::Bus::start();
    let watcher = bus.tray_watcher();
    let mut pila = TestPila::start_with(Options {
        config: "[permissions]\ntray = false\n".into(),
        env: vec![bus.env()],
        ..Default::default()
    });
    let client = pila.client();
    pila.settle();
    let source = client.output_source("HEADLESS-1");
    let (_session, _size) = session(&client, &source, "off");
    pila.wait("listed", |s| !captures(s).is_empty());
    pila.stays("not in the tray", Duration::from_millis(300), |_| {
        watcher.registered().is_empty()
    });
}

/// A tray started while something captures (a bar restarted) gets the icon.
#[test]
fn a_tray_started_later_gets_the_icon() {
    let bus = notifications::Bus::start();
    let mut pila = TestPila::start_with(Options {
        env: vec![bus.env()],
        ..Default::default()
    });
    let client = pila.client();
    pila.settle();
    let source = client.output_source("HEADLESS-1");
    let (_session, _size) = session(&client, &source, "later");
    pila.wait("listed", |s| !captures(s).is_empty());
    let host = bus.host();
    eventually("the item on the bus", || {
        host.on_bus(&format!("org.kde.StatusNotifierItem-{}-1", pila.pid()))
            .then_some(())
    });
    let watcher = bus.tray_watcher();
    let item = watcher.wait_for(1);
    assert!(host.on_bus(&item));
}

/// A window captured: listed by its app id and id, the monitor it's on lit.
#[test]
fn a_window_being_captured_lights_the_monitor_it_is_on() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1280x800".into()),
        ..Default::default()
    });
    let client = pila.client();
    client.window("shared").size(300, 200).create();
    pila.wait_focus("shared");
    let id = pila.window("shared")["id"].as_str().unwrap().to_string();
    let source = window_source(&client, "shared");
    let (_session, _size) = session(&client, &source, "win");
    let state = pila.wait("listed", |s| !captures(s).is_empty());
    let target = &captures(&state)[0]["target"];
    assert_eq!(target["kind"], "window");
    assert_eq!(target["app_id"], "shared");
    assert_eq!(target["id"], id.as_str());
    let output = target["output"].as_str().unwrap().to_string();
    assert_eq!(
        state["capture_indicator"]["lights"],
        serde_json::json!([output])
    );
}

/// A captured window moved to another monitor is the same capture: listed
/// once, on the monitor it's on now, the light moving with it; nothing
/// ended.
#[test]
fn a_captured_window_moved_to_another_monitor_is_still_one_capture() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1280x800".into()),
        ..Default::default()
    });
    let client = pila.client();
    client.window("shared").size(300, 200).create();
    pila.wait_focus("shared");
    let source = window_source(&client, "shared");
    let (_session, _size) = session(&client, &source, "win");
    let state = pila.wait("listed", |s| !captures(s).is_empty());
    let from = captures(&state)[0]["target"]["output"]
        .as_str()
        .unwrap()
        .to_string();
    let to = if from == "A" { "B" } else { "A" };

    let out = pila.msg(&["action", "move-to-output", "next"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let state = pila.wait("the light moved", |s| {
        s["capture_indicator"]["lights"] == serde_json::json!([to])
    });
    let listed = captures(&state);
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0]["target"]["output"], to);
    let out = pila.msg(&["--json", "captures"]);
    let answer: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(answer["last"].is_null(), "ended: {}", answer["last"]);
}

/// `[permissions] indicator = false`: listed, but no light.
#[test]
fn the_light_can_be_turned_off() {
    let mut pila = TestPila::with_config("[permissions]\nindicator = false\n");
    let client = pila.client();
    let corner = (640.0, 0.0);
    pila.settle();
    let unlit = pila.pixel(corner.0, corner.1);
    let source = client.output_source("HEADLESS-1");
    let (_session, _size) = session(&client, &source, "dark");
    let state = pila.wait("listed", |s| !captures(s).is_empty());
    assert_eq!(state["capture_indicator"]["lights"], serde_json::json!([]));
    assert_eq!(pila.pixel(corner.0, corner.1), unlit);
}

/// `pila msg captures`, and `--waybar captures` following them as a waybar
/// custom module: hidden (no text) while nothing captures.
#[test]
fn pila_msg_lists_the_captures_and_follows_them_for_waybar() {
    use std::io::BufRead;
    let mut pila = TestPila::start();
    let client = pila.client();
    pila.settle();
    let out = pila.msg(&["captures"]);
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "nothing is capturing the screen"
    );
    let mut waybar = pila
        .msg_command(&["--waybar", "captures"])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    // Read on a thread, so a line that never comes fails the test rather
    // than hanging it.
    let (tx, rx) = std::sync::mpsc::channel();
    let stdout = waybar.stdout.take().unwrap();
    std::thread::spawn(move || {
        for line in std::io::BufReader::new(stdout)
            .lines()
            .map_while(Result::ok)
        {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let next = || -> Value {
        let line = rx
            .recv_timeout(TIMEOUT)
            .expect("`pila msg --waybar captures` printed no new line");
        serde_json::from_str(&line).unwrap()
    };
    assert_eq!(
        next(),
        serde_json::json!({ "text": "", "tooltip": "", "class": "idle" })
    );

    let source = client.output_source("HEADLESS-1");
    let (_session, _size) = session(&client, &source, "msg");
    let name = own_name();
    // Named once its executable is read: maybe a line with its pid first.
    let line = loop {
        let line = next();
        if line["text"] == format!("● {name}").as_str() {
            break line;
        }
    };
    assert_eq!(line["class"], "capturing");
    assert_eq!(
        line["tooltip"],
        format!("{name}  screen HEADLESS-1  (ext-image-copy-capture)").as_str()
    );
    let out = pila.msg(&["captures"]);
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        format!("{name}  screen HEADLESS-1  (ext-image-copy-capture)")
    );
    let _ = waybar.kill();
    let _ = waybar.wait();
}

/// An active capture session on an empty output delivers a new frame when
/// `[colors] background` changes on config reload (clear color changes with
/// no elements on the output).
#[test]
fn an_empty_output_capture_updates_when_the_background_color_changes() {
    let mut pila = TestPila::with_config("[colors]\nbackground = \"#ff0000\"\n");
    let client = pila.client();
    let source = client.output_source("HEADLESS-1");
    let (session, size) = session(&client, &source, "session");
    let (frame1, file1) = capture(&client, &session, size, "frame1");
    client.wait_logged("frame1", "Ready");
    assert_eq!(read_pixel(&file1, 1280, 100, 100), [255, 0, 0]);
    frame1.destroy();

    let (_frame2, file2) = capture(&client, &session, size, "frame2");
    pila.write_config("[colors]\nbackground = \"#0000ff\"\n");
    client.wait_logged("frame2", "Ready");
    assert_eq!(read_pixel(&file2, 1280, 100, 100), [0, 0, 255]);
}
