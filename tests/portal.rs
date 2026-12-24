//! The desktop portal's ScreenCast, served by Pila (`portal.rs`,
//! `screencast.rs`) and its picker (`share_picker.rs`): called over a private
//! session bus as xdg-desktop-portal calls it, with the frames taken from a
//! private PipeWire daemon as an app sharing the screen takes them.

mod common;

use common::client::Ev;
use common::pipewire::{Daemon, Portal, Started};
use common::protocols::Placement;
use common::*;
use serde_json::Value;
use std::time::{Duration, Instant};

const BLUE: [u8; 4] = [255, 30, 60, 200];
const GREEN: [u8; 4] = [255, 40, 200, 60];
const RED: [u8; 4] = [255, 220, 40, 40];
/// A held key repeats soon and quickly.
const REPEAT_QUICKLY: &str = "[keyboard]\nrepeat-delay = 150\nrepeat-rate = 20\n";

/// Pila on a bus and a PipeWire daemon of the test's own, with `outputs`;
/// apps find their desktop entries in the test's own data directory (one,
/// `org.example.Browser`, named "Web Browser").
fn start_with(outputs: &str) -> (TestPila, notifications::Bus, Daemon) {
    start_with_env(outputs, Vec::new())
}

/// `start_with`, with more environment.
fn start_with_env(
    outputs: &str,
    env: Vec<(String, String)>,
) -> (TestPila, notifications::Bus, Daemon) {
    start_with_options(outputs, env, false, String::new())
}

/// `start_with`, with a config.
fn start_with_config(outputs: &str, config: &str) -> (TestPila, notifications::Bus, Daemon) {
    start_with_options(outputs, Vec::new(), false, config.into())
}

/// `start`, with the fonts held back until `TestPila::release_fonts`.
fn start_holding_fonts() -> (TestPila, notifications::Bus, Daemon) {
    start_with_options("HEADLESS-1:640x480", Vec::new(), true, String::new())
}

fn start_with_options(
    outputs: &str,
    env: Vec<(String, String)>,
    hold_fonts: bool,
    config: String,
) -> (TestPila, notifications::Bus, Daemon) {
    let bus = notifications::Bus::start();
    let pipewire = Daemon::start();
    let data = std::env::temp_dir().join(format!(
        "pila-portal-data-{}-{}",
        std::process::id(),
        outputs.len() + rand_suffix()
    ));
    std::fs::create_dir_all(data.join("applications")).unwrap();
    std::fs::write(
        data.join("applications/org.example.Browser.desktop"),
        "[Desktop Entry]\nName=Web Browser\nExec=browser\n",
    )
    .unwrap();
    let pila = TestPila::start_with(Options {
        outputs: Some(outputs.into()),
        env: vec![
            bus.env(),
            pipewire.env(),
            ("XDG_DATA_DIRS".into(), data.to_string_lossy().into_owned()),
        ]
        .into_iter()
        .chain(env)
        .collect(),
        hold_fonts,
        config,
        ..Default::default()
    });
    (pila, bus, pipewire)
}

fn rand_suffix() -> usize {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    NEXT.fetch_add(1, Ordering::SeqCst)
}

fn start() -> (TestPila, notifications::Bus, Daemon) {
    start_with("HEADLESS-1:640x480")
}

/// Wait for the picker to be shown, with its text drawn, and armed: Share
/// and Remember do nothing for a moment after it appears
/// (`permissions::ALLOW_DELAY`).
fn wait_picker(pila: &mut TestPila) -> Value {
    pila.wait("the share picker", |s| {
        s["share_picker"]["shown"] == true
            && s["share_picker"]["text"] == true
            && s["share_picker"]["armed"] == true
    })["share_picker"]
        .clone()
}

/// Ask to share, and share what the picker selects first (Enter): the
/// stream's node.
fn share(pila: &mut TestPila, portal: &mut Portal, name: &str) -> u32 {
    share_with_cursor(pila, portal, name, 1)
}

/// `share`, with the pointer hidden (1), drawn into the frames (2) or sent
/// as metadata (4). The question takes the pointer from the app while it's
/// shown: with the pointer in the share, the app's cursor is back.
fn share_with_cursor(pila: &mut TestPila, portal: &mut Portal, name: &str, cursor: u32) -> u32 {
    let started = portal.request(name, "org.example.Browser", cursor);
    wait_picker(pila);
    pila.key("Return");
    let (response, nodes) = started.answer();
    assert_eq!(response, 0, "Start");
    assert_eq!(nodes.len(), 1, "one stream");
    if cursor != 1 {
        pila.wait("the app's cursor back", |s| {
            s["pointer"]["cursor"] == "surface"
        });
    }
    nodes[0]
}

/// The center of `app_id`'s window, in the output's pixels.
fn window_center(pila: &mut TestPila, app_id: &str) -> (u32, u32) {
    let (x, y, w, h) = rect(&pila.wait_window(app_id)["geometry"]);
    ((x + w / 2) as u32, (y + h / 2) as u32)
}

fn center(rect: &Value) -> (f64, f64) {
    let (x, y, w, h) = common::rect(rect);
    ((x + w / 2) as f64, (y + h / 2) as f64)
}

fn answered_with(started: Started) -> u32 {
    started.answer().0
}

#[test]
fn a_shared_output_streams_what_it_shows_and_its_changes() {
    let (mut pila, bus, pipewire) = start();
    let client = pila.client();
    let window = client.window("shared").size(200, 150).color(BLUE).create();
    let (x, y) = window_center(&mut pila, "shared");
    pila.settle();
    let expected = pila.pixel(x as f64, y as f64);

    let mut portal = Portal::connect(&bus.address);
    let node = share(&mut pila, &mut portal, "s1");
    let consumer = pipewire.consume(node);

    let frame = consumer.wait_frame("of the output", |f| f.width == 640 && f.height == 480);
    assert_eq!(frame.rgba(x, y), expected, "the window in the first frame");

    // A change on the screen sends a frame with it.
    client.with_window(window, |w| w.color = GREEN);
    client.draw(window, None);
    pila.settle();
    let expected = pila.pixel(x as f64, y as f64);
    assert_ne!(frame.rgba(x, y), expected, "the window changed color");
    consumer.wait_frame("with the window's new color", |f| f.rgba(x, y) == expected);
}

/// A consumer asking for at most 10 frames a second gets about that many
/// from a screen changing at every refresh (not one per refresh, each read
/// back for nothing), and the last change still comes once the screen
/// stops changing.
#[test]
fn a_share_sends_at_most_the_framerate_its_consumer_asks_for() {
    let (mut pila, bus, pipewire) = start();
    let client = pila.client();
    let window = client.window("shared").size(200, 150).color(BLUE).create();
    let (x, y) = window_center(&mut pila, "shared");
    let mut portal = Portal::connect(&bus.address);
    let node = share(&mut pila, &mut portal, "s1");
    let consumer = pipewire.consume_at_most(node, 10);
    consumer.wait_frame("the first one", |f| f.width == 640);
    consumer.pending();
    let started = Instant::now();
    let mut green = false;
    while started.elapsed() < Duration::from_secs(1) {
        green = !green;
        client.with_window(window, |w| w.color = if green { GREEN } else { BLUE });
        client.draw(window, None);
        client.roundtrip();
        std::thread::sleep(Duration::from_millis(8));
    }
    let sent = consumer.pending().len();
    assert!(
        (5..=13).contains(&sent),
        "{sent} frames in a second, 10 asked for"
    );
    // The last change, after the screen stopped changing.
    client.with_window(window, |w| w.color = RED);
    client.draw(window, None);
    pila.settle();
    let expected = pila.pixel(x as f64, y as f64);
    consumer.wait_frame("with the last change", |f| f.rgba(x, y) == expected);
}

/// A consumer that fell behind holds every buffer: the changes meanwhile
/// can't go, and the last one goes once it gives them back, though the
/// screen changes no more.
#[test]
fn a_change_made_while_the_consumer_held_every_buffer_goes_when_it_gives_one_back() {
    if let Err(version) = common::pipewire::consumers_can_hold() {
        eprintln!("libpipewire {version} gives held buffers back: skipped");
        return;
    }
    let (mut pila, bus, pipewire) = start();
    let client = pila.client();
    let window = client.window("shared").size(200, 150).color(BLUE).create();
    let (x, y) = window_center(&mut pila, "shared");
    let mut portal = Portal::connect(&bus.address);
    let node = share(&mut pila, &mut portal, "s1");
    let consumer = pipewire.consume(node);
    consumer.wait_frame("the first one", |f| f.width == 640);
    consumer.hold();
    // More changes than the stream has buffers.
    for color in [GREEN, BLUE, GREEN, BLUE, GREEN, RED] {
        client.with_window(window, |w| w.color = color);
        client.draw(window, None);
        client.roundtrip();
        pila.settle();
    }
    let expected = pila.pixel(x as f64, y as f64);
    consumer.pending();
    consumer.release();
    consumer.wait_frame("with the last change", |f| f.rgba(x, y) == expected);
}

/// Now on `CLOCK_MONOTONIC`, in nanoseconds.
fn monotonic_now() -> i64 {
    let mut now = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: a valid timespec to write into.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut now) };
    now.tv_sec * 1_000_000_000 + now.tv_nsec
}

/// Recorders built on GStreamer (Kooha) time each frame by its
/// `SPA_META_Header`'s pts, or without one by the graph's time, which
/// stands still for a stream that drives itself: their recordings came out
/// 0 seconds long.
#[test]
fn frames_carry_when_they_were_made() {
    let (mut pila, bus, pipewire) = start();
    let client = pila.client();
    let window = client.window("shared").size(200, 150).color(BLUE).create();
    let (x, y) = window_center(&mut pila, "shared");
    pila.settle();

    let mut portal = Portal::connect(&bus.address);
    let node = share(&mut pila, &mut portal, "s1");
    let consumer = pipewire.consume(node);
    let before = monotonic_now();
    let first = consumer.wait_frame("of the output", |f| f.width == 640);
    let after = monotonic_now();
    let header = first.header.expect("a header");
    assert!(
        header.pts <= after && header.pts > before - 1_000_000_000,
        "the pts is when it was made: {} not in {before}..{after}",
        header.pts
    );

    std::thread::sleep(std::time::Duration::from_millis(50));
    client.with_window(window, |w| w.color = GREEN);
    client.draw(window, None);
    pila.settle();
    let expected = pila.pixel(x as f64, y as f64);
    let second = consumer.wait_frame("with the change", |f| f.rgba(x, y) == expected);
    let next = second.header.expect("a header");
    assert!(
        next.pts - header.pts >= 50_000_000,
        "the pts advances with the time between: {} then {}",
        header.pts,
        next.pts
    );
    assert!(next.seq > header.seq, "the sequence number advances");
}

/// A window "app" with the pointer over it, which sets a `color` cursor
/// surface 16 px square with its hotspot at the top left: the pointer, in
/// the output's pixels.
fn pointer_with_a_cursor_surface(
    pila: &mut TestPila,
    client: &Client,
    color: [u8; 4],
) -> (u32, u32) {
    client.window("app").size(600, 440).color(BLUE).create();
    pila.wait_focus("app");
    let (x, y, ..) = pila.geometry("app");
    let (px, py) = ((x + 200) as f64, (y + 150) as f64);
    pila.move_to(px, py);
    client.wait("pointer enter", |s| {
        s.pointer_name.as_deref() == Some("app")
    });
    let compositor = client.lock().compositor.clone().unwrap();
    let surface = compositor.create_surface(&client.qh, ());
    let shm = client.lock().shm.clone().unwrap();
    common::client::paint(&shm, &client.qh, &surface, color, (16, 16));
    client.use_cursor(&surface, (0, 0));
    pila.wait("a surface cursor", |s| s["pointer"]["cursor"] == "surface");
    pila.wait_pixel(px + 8.0, py + 8.0, rgba(color));
    (px as u32, py as u32)
}

/// On an output at scale 1.25, the pointer's image sent as metadata is at
/// the stream's scale, its hotspot in its pixels: an app's cursor drawn at
/// scale 2 with its hotspot at (4, 4), and the arrow the theme has at scale
/// 1 (the built-in one: the tests have no theme).
#[test]
fn the_pointers_metadata_is_at_the_streams_scale() {
    let (mut pila, bus, pipewire) = start_with_config(
        "HEADLESS-1:640x480",
        "[[output]]\nname = \"HEADLESS-1\"\nscale = 1.25\n",
    );
    let client = pila.client();
    client.window("app").size(300, 200).color(BLUE).create();
    pila.wait_focus("app");
    let (x, y, ..) = pila.geometry("app");
    let (px, py) = ((x + 100) as f64, (y + 80) as f64);
    pila.move_to(px, py);
    client.wait("pointer enter", |s| {
        s.pointer_name.as_deref() == Some("app")
    });
    let compositor = client.lock().compositor.clone().unwrap();
    let surface = compositor.create_surface(&client.qh, ());
    let shm = client.lock().shm.clone().unwrap();
    surface.set_buffer_scale(2);
    common::client::paint(&shm, &client.qh, &surface, RED, (32, 32));
    client.use_cursor(&surface, (4, 4));
    pila.wait("a surface cursor", |s| s["pointer"]["cursor"] == "surface");
    pila.settle();

    let mut portal = Portal::connect(&bus.address);
    let node = share_with_cursor(&mut pila, &mut portal, "metadata", 4);
    let consumer = pipewire.consume(node);
    let frame = consumer.wait_frame("with the app's cursor", |f| {
        f.cursor.as_ref().is_some_and(|c| c.bitmap.is_some())
    });
    let cursor = frame.cursor.unwrap();
    let at = |v: f64| (v * 1.25).round() as i32;
    assert_eq!(cursor.position, (at(px), at(py)), "in the stream's pixels");
    assert_eq!(cursor.hotspot, (5, 5), "(4, 4) at scale 1.25");
    let (w, h, _) = cursor.bitmap.unwrap();
    assert_eq!((w, h), (20, 20), "16 by 16 at scale 1.25");

    // Off the window: the arrow.
    pila.move_to(px + 250.0, py);
    let frame = consumer.wait_buffer("with the arrow", |f| {
        f.cursor
            .as_ref()
            .is_some_and(|c| c.bitmap.as_ref().is_some_and(|(w, ..)| *w != 20))
    });
    let (w, h, _) = frame.cursor.unwrap().bitmap.unwrap();
    assert_eq!((w, h), (14, 21), "the arrow, 11 by 17, at scale 1.25");
}

/// A cursor surface whose viewport makes a 1 px buffer as big as a surface
/// may be: its image as metadata would be billions of pixels, scaled on the
/// event loop at every frame. It goes without a picture, the stream on.
#[test]
fn a_huge_viewport_on_a_cursor_sends_no_picture_of_it() {
    use wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter;
    let (mut pila, bus, pipewire) = start();
    let client = pila.client();
    client.window("app").size(600, 440).color(BLUE).create();
    pila.wait_focus("app");
    let (x, y, ..) = pila.geometry("app");
    let (px, py) = ((x + 200) as f64, (y + 150) as f64);
    pila.move_to(px, py);
    client.wait("pointer enter", |s| {
        s.pointer_name.as_deref() == Some("app")
    });
    let compositor = client.lock().compositor.clone().unwrap();
    let surface = compositor.create_surface(&client.qh, ());
    let viewporter: WpViewporter = client.bind("wp_viewporter", 1);
    let viewport = viewporter.get_viewport(&surface, &client.qh, "viewport".into());
    viewport.set_destination(32768, 32768);
    let shm = client.lock().shm.clone().unwrap();
    common::client::paint(&shm, &client.qh, &surface, RED, (1, 1));
    client.use_cursor(&surface, (0, 0));
    pila.wait("a surface cursor", |s| s["pointer"]["cursor"] == "surface");
    pila.settle();

    let mut portal = Portal::connect(&bus.address);
    let node = share_with_cursor(&mut pila, &mut portal, "metadata", 4);
    let consumer = pipewire.consume(node);
    let frame = consumer.wait_frame("the first", |f| f.cursor.is_some());
    let cursor = frame.cursor.unwrap();
    assert_eq!(cursor.position, (px as i32, py as i32));
    // No picture: none, or a clear pixel in place of one.
    let clear = cursor
        .bitmap
        .as_ref()
        .is_none_or(|(w, h, pixels)| (*w, *h) == (1, 1) && pixels[3] == 0);
    assert!(
        clear,
        "no picture of a cursor that big: {:?}",
        cursor.bitmap
    );
    // Still answering, at once.
    let started = Instant::now();
    pila.settle();
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "Pila is busy: {:?}",
        started.elapsed()
    );
}

#[test]
fn the_pointer_shows_as_the_app_asks() {
    let (mut pila, bus, pipewire) = start();
    let client = pila.client();
    let (px, py) = pointer_with_a_cursor_surface(&mut pila, &client, RED);
    let (x, y) = (px + 8, py + 8);
    let mut portal = Portal::connect(&bus.address);

    // Drawn into the frames.
    let node = share_with_cursor(&mut pila, &mut portal, "drawn", 2);
    let consumer = pipewire.consume(node);
    let frame = consumer.wait_frame("the first", |_| true);
    assert_eq!(
        frame.rgba(x, y),
        rgba(RED),
        "the pointer drawn into the frame"
    );
    drop(consumer);
    portal.close("drawn");

    // Hidden.
    let node = share_with_cursor(&mut pila, &mut portal, "hidden", 1);
    let consumer = pipewire.consume(node);
    let frame = consumer.wait_frame("the first", |_| true);
    assert_eq!(frame.rgba(x, y), rgba(BLUE), "no pointer when hidden");
    drop(consumer);
    portal.close("hidden");

    // Beside the frames, for the app to draw: its place and its image.
    let node = share_with_cursor(&mut pila, &mut portal, "metadata", 4);
    let consumer = pipewire.consume(node);
    let frame = consumer.wait_frame("the first", |f| f.cursor.is_some());
    assert_eq!(frame.rgba(x, y), rgba(BLUE), "not drawn into the frame");
    let cursor = frame.cursor.unwrap();
    assert_eq!(cursor.position, (px as i32, py as i32));
    assert_eq!(cursor.hotspot, (0, 0));
    let (w, h, pixels) = cursor.bitmap.expect("its image with the first frame");
    assert_eq!((w, h), (16, 16));
    let [a, r, g, b] = RED;
    assert_eq!(pixels[..4], [b, g, r, a], "BGRA");
    consumer.wait_still(&mut pila);
    // Moved: the pointer alone, no new picture, no new image.
    pila.move_to(f64::from(px) + 10.0, f64::from(py) + 5.0);
    let moved = consumer.wait_buffer("the pointer moved", |f| {
        f.cursor
            .as_ref()
            .is_some_and(|c| c.position == (px as i32 + 10, py as i32 + 5))
    });
    assert!(moved.data.is_empty(), "a picture for the pointer alone");
    assert_eq!(moved.cursor.unwrap().bitmap, None, "the same image again");

    // The app connects again (its pipeline restarted): it has no image, and
    // gets it with the first frame.
    drop(consumer);
    pila.settle();
    let consumer = pipewire.consume(node);
    let frame = consumer.wait_frame("the first again", |f| f.cursor.is_some());
    let bitmap = frame.cursor.unwrap().bitmap;
    assert!(bitmap.is_some(), "no image for a new connection");
}

#[test]
fn only_a_share_in_shared_memory_has_a_read_back_texture() {
    let (mut pila, bus, pipewire) = start();
    pila.settle();
    assert_eq!(pila.state()["capture"]["textures"], 0);
    let mut portal = Portal::connect(&bus.address);
    // Shared memory: frames are read back through a texture, made once the
    // buffers are negotiated (ahead of the first frame).
    let node = share(&mut pila, &mut portal, "shm");
    let consumer = pipewire.consume(node);
    consumer.wait_frame("the first", |_| true);
    assert_eq!(
        pila.state()["capture"]["textures"],
        1,
        "a read-back texture"
    );
    drop(consumer);
    portal.close("shm");
    pila.wait("the texture gone with the share", |s| {
        s["capture"]["textures"] == 0
    });
    // Dma-bufs: drawn into, no texture. Linear ones, for the consumer to
    // map: on a GPU that renders to them.
    if pila.state()["capture"]["dmabuf"] != true || !common::protocols::renders_linear() {
        return;
    }
    let node = share(&mut pila, &mut portal, "dmabufs");
    let consumer = pipewire.consume_dmabufs(node);
    consumer.wait_frame("the first", |f| f.dmabuf);
    assert_eq!(
        pila.state()["capture"]["textures"],
        0,
        "no read-back texture"
    );
}

#[test]
fn pipewire_is_connected_from_the_start_and_stays() {
    let (mut pila, bus, pipewire) = start();
    // Connecting took 7 ms on bare metal: paid once, at startup, not as a
    // share starts.
    pila.wait("connected to PipeWire", |s| {
        s["screencast"]["pipewire"] == true
    });
    let mut portal = Portal::connect(&bus.address);
    let node = share(&mut pila, &mut portal, "first");
    let consumer = pipewire.consume(node);
    consumer.wait_frame("the first", |_| true);
    drop(consumer);
    portal.close("first");
    pila.wait("the share gone", |s| s["screencast"]["casts"] == 0);
    assert_eq!(
        pila.state()["screencast"]["pipewire"],
        true,
        "still connected"
    );
    assert_eq!(
        pila.log().matches("portal: connected to PipeWire").count(),
        1,
        "connected once"
    );
}

#[test]
fn an_app_that_takes_dmabufs_gets_the_frames_drawn_into_them() {
    let (mut pila, bus, pipewire) = start();
    // Linear dma-bufs, for the consumer to map.
    if pila.state()["capture"]["dmabuf"] != true || !common::protocols::renders_linear() {
        eprintln!("no GPU to draw into linear dma-bufs: skipped");
        return;
    }
    let client = pila.client();
    let window = client.window("shared").size(200, 150).color(BLUE).create();
    let (x, y) = window_center(&mut pila, "shared");
    pila.settle();
    let mut portal = Portal::connect(&bus.address);
    let node = share(&mut pila, &mut portal, "dmabufs");
    let consumer = pipewire.consume_dmabufs(node);
    let frame = consumer.wait_frame("the first", |_| true);
    assert!(frame.dmabuf, "a dma-buf");
    assert_eq!((frame.width, frame.height), (640, 480));
    assert_eq!(frame.rgba(x, y), rgba(BLUE), "the window drawn into it");
    // And the next, of a change.
    client.with_window(window, |w| w.color = GREEN);
    client.draw(window, None);
    consumer.wait_frame("with the window's new color", |f| {
        f.dmabuf && f.rgba(x, y) == rgba(GREEN)
    });
    // Turned: dma-bufs of the new size, a modifier fixed again.
    pila.write_config("[[output]]\nname = \"HEADLESS-1\"\ntransform = \"90\"\n");
    consumer.wait_frame("turned", |f| f.dmabuf && (f.width, f.height) == (480, 640));
}

#[test]
fn a_share_follows_its_output_turned_or_scaled() {
    let (mut pila, bus, pipewire) = start();
    let mut portal = Portal::connect(&bus.address);
    let node = share(&mut pila, &mut portal, "follows");
    let consumer = pipewire.consume(node);
    consumer.wait_frame("the first", |f| (f.width, f.height) == (640, 480));

    // Turned a quarter: the stream's size is negotiated again, not ended.
    pila.write_config("[[output]]\nname = \"HEADLESS-1\"\ntransform = \"90\"\n");
    consumer.wait_frame("turned", |f| (f.width, f.height) == (480, 640));
    assert_eq!(pila.state()["screencast"]["casts"], 1, "still sharing");

    // Scaled: the same pixels, frames go on.
    pila.write_config("[[output]]\nname = \"HEADLESS-1\"\ntransform = \"90\"\nscale = 2\n");
    pila.wait("the new scale", |s| s["outputs"][0]["scale"] == 2.0);
    let _ = consumer.pending();
    let client = pila.client();
    client.window("after").size(100, 100).color(BLUE).create();
    pila.wait_window("after");
    consumer.wait_frame("after the scale changed", |f| {
        (f.width, f.height) == (480, 640)
    });
    assert_eq!(pila.state()["screencast"]["casts"], 1, "still sharing");
}

/// A picker that pops up while the user is typing mustn't take the keys
/// meant for the app: Share (Enter, space, its button) and Remember (r, its
/// row) do nothing for a moment after it shows; Escape works at once.
#[test]
fn the_picker_takes_no_share_for_a_moment_after_it_shows() {
    let (mut pila, bus, _pipewire) = start();
    let mut portal = Portal::connect(&bus.address);
    let started = portal.request_remembered("typing", RECORDER, 1, 2, None);
    let picker = pila.wait("the picker drawn, not armed yet", |s| {
        s["share_picker"]["shown"] == true
            && s["share_picker"]["text"] == true
            && s["redraw_pending"] == false
    })["share_picker"]
        .clone();
    assert_eq!(picker["armed"], false);
    // Share and Remember look it: veiled until they take input, then lit
    // (a redraw then, with nothing else changing).
    let (bx, by, _, bh) = rect(&picker["share"]);
    let edge = ((bx + 4) as f64, (by + bh / 2) as f64);
    // Just above it, the panel (its sides may be past a small output's).
    let background = (edge.0, (by - 6) as f64);
    let veiled = pila.pixel(edge.0, edge.1);
    pila.key("r");
    pila.key("space");
    pila.key("Return");
    let (sx, sy) = center(&picker["share"]);
    pila.click_at(sx, sy);
    let (rx, ry) = center(&picker["remember_rect"]);
    pila.click_at(rx, ry);
    pila.settle();
    assert!(!started.answered(), "shared before the picker was armed");
    assert_eq!(pila.state()["share_picker"]["remember"], false);
    assert_eq!(pila.state()["share_picker"]["armed"], false);

    // Once armed, Enter shares.
    wait_picker(&mut pila);
    pila.wait_pixel_is(edge.0, edge.1, "Share lit", |px| px != veiled);
    let (lit, background) = (
        pila.pixel(edge.0, edge.1),
        pila.pixel(background.0, background.1),
    );
    assert!(
        is_veiled(veiled, lit, background, 0.55),
        "Share veiled: {veiled:?}, lit {lit:?}, panel {background:?}"
    );
    pila.key("Return");
    assert_eq!(answered_with(started), 0);

    // Escape needs no wait.
    let started = portal.request("early", "org.example.Browser", 1);
    pila.wait("the picker", |s| s["share_picker"]["shown"] == true);
    pila.key("Escape");
    assert_eq!(answered_with(started), 1);
}

#[test]
fn the_picker_looks_like_pilas_other_panels() {
    let (mut pila, bus, _pipewire) = start_with("HEADLESS-1:1280x720");
    let mut portal = Portal::connect(&bus.address);
    let started = portal.request("look", "org.example.Browser", 1);
    let picker = wait_picker(&mut pila);
    pila.settle();
    // The selected tile on a block of the accent, as the switcher's.
    let (tx, ty, _, th) = rect(&picker["tiles"][0]);
    assert_eq!(
        pila.pixel((tx - 3) as f64, (ty + th / 2) as f64),
        ACCENT,
        "the selection's margin"
    );
    // The buttons with rounded corners, as the cheatsheet's keys.
    for button in ["share", "cancel"] {
        let (x, y, w, h) = rect(&picker[button]);
        let middle = pila.pixel((x + w / 2) as f64, (y + h - 2) as f64);
        assert_ne!(
            pila.pixel(x as f64, y as f64),
            middle,
            "{button}'s corner: square"
        );
    }
    pila.key("Escape");
    started.answer();
}

#[test]
fn a_still_screen_sends_no_more_frames() {
    let (mut pila, bus, pipewire) = start();
    let mut portal = Portal::connect(&bus.address);
    let node = share(&mut pila, &mut portal, "still");
    let consumer = pipewire.consume(node);
    consumer.wait_frame("the first", |_| true);
    consumer.wait_still(&mut pila);
    pila.stays(
        "no new frame",
        std::time::Duration::from_millis(300),
        |_| true,
    );
    assert!(
        consumer.pending().is_empty(),
        "frames of a screen that didn't change"
    );
}

#[test]
fn closing_the_session_stops_its_stream() {
    let (mut pila, bus, pipewire) = start();
    let mut portal = Portal::connect(&bus.address);
    let node = share(&mut pila, &mut portal, "closed");
    let consumer = pipewire.consume(node);
    consumer.wait_frame("the first", |_| true);
    portal.close("closed");
    pila.wait("the stream gone", |s| s["screencast"]["casts"] == 0);
}

/// A share through the portal is listed as the app's (`pila msg captures`)
/// and lights its monitor while it lasts.
#[test]
fn a_share_is_listed_as_the_apps_capture_while_it_lasts() {
    let (mut pila, bus, _pipewire) = start();
    let mut portal = Portal::connect(&bus.address);
    share(&mut pila, &mut portal, "listed");
    let state = pila.wait("listed", |s| {
        !s["capture_indicator"]["captures"]
            .as_array()
            .unwrap()
            .is_empty()
    });
    assert_eq!(
        state["capture_indicator"]["captures"],
        json!([{
            // As the picker names it: its desktop entry's name.
            "app": "Web Browser",
            "protocol": "portal",
            "target": { "kind": "output", "output": "HEADLESS-1" },
        }])
    );
    assert_eq!(state["capture_indicator"]["lights"], json!(["HEADLESS-1"]));
    portal.close("listed");
    pila.wait("unlisted", |s| {
        s["capture_indicator"]["captures"] == json!([])
            && s["capture_indicator"]["lights"] == json!([])
    });
}

/// A share stopped from the tray's menu ends, as if its monitor went: the
/// app is told and the stream goes (`tray.rs`).
#[test]
fn a_share_stopped_from_the_tray_ends() {
    let (mut pila, bus, _pipewire) = start();
    let watcher = bus.tray_watcher();
    let host = bus.host();
    let mut portal = Portal::connect(&bus.address);
    share(&mut pila, &mut portal, "stopped");
    let item = watcher.wait_for(1);
    let stop = "Stop Web Browser (screen HEADLESS-1, portal)";
    let started = std::time::Instant::now();
    let menu = loop {
        let menu = host.menu(&item);
        if menu.len() == 1 && menu[0].label == stop {
            break menu;
        }
        assert!(started.elapsed() < TIMEOUT, "{menu:?}");
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    host.click(&item, menu[0].id);
    pila.wait("the share over", |s| s["screencast"]["casts"] == 0);
}

#[test]
fn the_picker_names_the_app_and_offers_every_output() {
    let (mut pila, bus, _pipewire) = start_with("A:640x480,B:800x600");
    pila.move_to(900.0, 300.0);
    let mut portal = Portal::connect(&bus.address);
    let started = portal.request("named", "org.example.Browser", 1);
    let picker = wait_picker(&mut pila);
    assert_eq!(picker["app"], "Web Browser", "its desktop entry's name");
    assert_eq!(
        picker["sources"],
        serde_json::json!(["A", "B", "region"]),
        "left to right, then a region of one"
    );
    assert_eq!(picker["output"], "B", "on the output under the pointer");
    assert_eq!(picker["selected"], 1, "that output selected first");
    assert!(
        !started.answered(),
        "nothing shared before the user says so"
    );
    pila.key("Escape");
    assert_eq!(answered_with(started), 1, "cancelled");

    // An app with no desktop entry goes by its id; one with no id, unnamed.
    let started = portal.request("unknown", "org.example.Other", 1);
    assert_eq!(wait_picker(&mut pila)["app"], "org.example.Other");
    pila.key("Escape");
    started.answer();
    let started = portal.request("anonymous", "", 1);
    assert_eq!(wait_picker(&mut pila)["app"], Value::Null);
    pila.key("Escape");
    started.answer();
}

#[test]
fn escape_or_cancel_shares_nothing() {
    let (mut pila, bus, _pipewire) = start();
    let mut portal = Portal::connect(&bus.address);
    let started = portal.request("esc", "org.example.Browser", 1);
    wait_picker(&mut pila);
    pila.key("Escape");
    assert_eq!(answered_with(started), 1);
    pila.wait("the picker gone", |s| s["share_picker"]["shown"] == false);

    let started = portal.request("button", "org.example.Browser", 1);
    let picker = wait_picker(&mut pila);
    let (x, y) = center(&picker["cancel"]);
    pila.click_at(x, y);
    assert_eq!(answered_with(started), 1);
    pila.wait("the picker gone", |s| s["share_picker"]["shown"] == false);
    assert!(
        !pila.log().contains("portal: sharing an output"),
        "nothing was streamed"
    );
}

#[test]
fn the_output_picked_is_the_one_shared() {
    let (mut pila, bus, pipewire) = start_with("A:640x480,B:800x600");
    pila.move_to(100.0, 100.0);
    let mut portal = Portal::connect(&bus.address);

    // By the keys: from A to B, then Enter.
    let started = portal.request("keys", "org.example.Browser", 1);
    assert_eq!(wait_picker(&mut pila)["selected"], 0);
    pila.key("Right");
    pila.wait("B selected", |s| s["share_picker"]["selected"] == 1);
    pila.key("Return");
    let (response, nodes) = started.answer();
    assert_eq!(response, 0);
    let consumer = pipewire.consume(nodes[0]);
    consumer.wait_frame("of B", |f| (f.width, f.height) == (800, 600));
    drop(consumer);
    portal.close("keys");

    // By the pointer: a click on B's tile selects it, Share shares it.
    let started = portal.request("clicks", "org.example.Browser", 1);
    let picker = wait_picker(&mut pila);
    let (x, y) = center(&picker["tiles"][1]);
    pila.click_at(x, y);
    pila.wait("B selected", |s| s["share_picker"]["selected"] == 1);
    assert!(!started.answered(), "a tile only selects");
    let (x, y) = center(&picker["share"]);
    pila.click_at(x, y);
    let (response, nodes) = started.answer();
    assert_eq!(response, 0);
    let consumer = pipewire.consume(nodes[0]);
    consumer.wait_frame("of B", |f| (f.width, f.height) == (800, 600));
}

/// An app can't answer the picker with a virtual keyboard: Enter from one
/// shares nothing, and only the user's keys (or clicks) answer.
#[test]
fn a_virtual_keyboard_cant_answer_the_picker() {
    use common::protocols::{keymap_of, virtual_keyboard};
    let (mut pila, bus, _pipewire) = start();
    let client = pila.client();
    client.window("app").create();
    pila.wait_focus("app");
    let mut portal = Portal::connect(&bus.address);
    let started = portal.request("typed", "org.example.Browser", 1);
    wait_picker(&mut pila);
    let keyboard = virtual_keyboard(&client, &keymap_of(&client));
    // Enter (28).
    keyboard.key(1, 28, 1);
    keyboard.key(2, 28, 0);
    client.flush();
    pila.stays("still asking", std::time::Duration::from_millis(300), |s| {
        s["share_picker"]["shown"] == true
    });
    assert!(!started.answered());
    pila.key("Escape");
    assert_eq!(answered_with(started), 1);
}

#[test]
fn nothing_reaches_the_apps_while_the_picker_is_shown() {
    let (mut pila, bus, _pipewire) = start();
    let client = pila.client();
    client.window("app").size(600, 440).create();
    pila.wait_focus("app");
    let mut portal = Portal::connect(&bus.address);
    let started = portal.request("modal", "org.example.Browser", 1);
    let picker = wait_picker(&mut pila);
    client.roundtrip();
    let (keys, buttons) = (client.keys().len(), client.buttons().len());
    pila.key("a");
    // Outside the panel, on the window.
    let (px, py, _, _) = rect(&picker["panel"]);
    pila.click_at((px - 5).max(1) as f64, (py - 5).max(1) as f64);
    pila.settle();
    client.roundtrip();
    assert_eq!(client.keys().len(), keys, "a key went to the app");
    assert_eq!(client.buttons().len(), buttons, "a click went to the app");
    assert_eq!(pila.state()["share_picker"]["shown"], true, "still asking");
    pila.key("Escape");
    started.answer();
}

#[test]
fn requests_wait_their_turn() {
    let (mut pila, bus, _pipewire) = start();
    let mut portal = Portal::connect(&bus.address);
    let first = portal.request("first", "org.example.Browser", 1);
    wait_picker(&mut pila);
    let second = portal.request("second", "org.example.Other", 1);
    pila.wait("the second waiting", |s| s["share_picker"]["waiting"] == 1);
    assert_eq!(pila.state()["share_picker"]["app"], "Web Browser");
    pila.key("Escape");
    assert_eq!(answered_with(first), 1);
    assert_eq!(wait_picker(&mut pila)["app"], "org.example.Other");
    pila.key("Escape");
    assert_eq!(answered_with(second), 1);
}

/// An app can't queue picker after picker (a sandboxed one would hold the
/// screen with them): one of its requests waits behind the one shown, the
/// next is refused at once, a share or a screenshot alike; another app's
/// still waits its turn. All apps together keep at most 8 waiting.
#[test]
fn an_app_cant_queue_up_pickers() {
    let (mut pila, bus, _pipewire) = start();
    let mut portal = Portal::connect(&bus.address);
    let shown = portal.request("shown", "org.example.Spam", 1);
    wait_picker(&mut pila);
    let waiting = portal.screenshot("org.example.Spam", true, false);
    pila.wait("one waiting", |s| s["share_picker"]["waiting"] == 1);
    let refused_cast = portal.request("refused", "org.example.Spam", 1);
    let refused_shot = portal.screenshot("org.example.Spam", true, false);
    pila.stays(
        "still one waiting",
        std::time::Duration::from_millis(300),
        |s| s["share_picker"]["waiting"] == 1,
    );
    assert_eq!(
        answered_with(refused_cast),
        2,
        "refused, the app has one waiting"
    );
    assert_eq!(refused_shot.join().unwrap().0, 2, "a screenshot too");
    let others: Vec<_> = (0..7)
        .map(|i| portal.screenshot(&format!("org.example.App{i}"), true, false))
        .collect();
    pila.wait("8 waiting", |s| s["share_picker"]["waiting"] == 8);
    let refused = portal.screenshot("org.example.OneTooMany", true, false);
    pila.stays(
        "still 8 waiting",
        std::time::Duration::from_millis(300),
        |s| s["share_picker"]["waiting"] == 8,
    );
    assert_eq!(refused.join().unwrap().0, 2, "past 8 waiting");
    for _ in 0..9 {
        wait_picker(&mut pila);
        pila.key("Escape");
    }
    assert_eq!(answered_with(shown), 1);
    assert_eq!(waiting.join().unwrap().0, 1);
    for other in others {
        assert_eq!(other.join().unwrap().0, 1);
    }
}

#[test]
fn the_app_closing_its_session_takes_the_picker_away() {
    let (mut pila, bus, _pipewire) = start();
    let mut portal = Portal::connect(&bus.address);
    let started = portal.request("gone", "org.example.Browser", 1);
    wait_picker(&mut pila);
    portal.close("gone");
    pila.wait("the picker gone", |s| s["share_picker"]["shown"] == false);
    assert_eq!(answered_with(started), 2, "failed: nobody picked");
}

/// xdg-desktop-portal restarted or crashed: what it had open is over, as no
/// one is left to close it. A share stops, a picker goes, and an app's
/// shortcut can be bound again by the app, not held for ever by a session
/// nobody has.
#[test]
fn what_the_portal_frontend_had_open_ends_as_it_goes() {
    let (mut pila, bus, _pipewire) = start();
    let mut portal = Portal::connect(&bus.address);
    share(&mut pila, &mut portal, "shared");
    let bind = |pila: &mut TestPila, portal: &mut Portal| {
        portal.shortcuts_session("keys", "org.example.Talk");
        let bound = portal.bind_shortcuts("keys", &[("talk", "Push to talk", "CTRL+F12")]);
        if wait_shortcuts_panel(pila)["armed"] != true {
            pila.wait("armed", |s| s["app_shortcuts"]["panel"]["armed"] == true);
        }
        pila.key("Return");
        bound.join().unwrap()
    };
    let bound = bind(&mut pila, &mut portal);
    assert_eq!(bound.0, 0);
    assert_ne!(bound.1[0].1, "", "no keys: {bound:?}");
    let asked = portal.request("asked", "org.example.Other", 1);
    wait_picker(&mut pila);

    portal.leave();
    let state = pila.wait("all of it over", |s| {
        s["share_picker"]["shown"] == false && s["screencast"]["casts"] == 0
    });
    assert_eq!(state["app_shortcuts"]["sessions"], serde_json::json!([]));
    drop(asked);

    // The new one's sessions, by the same names, are new.
    let mut portal = Portal::connect(&bus.address);
    share(&mut pila, &mut portal, "shared");
    portal.shortcuts_session("keys", "org.example.Talk");
    let again = portal.bind_shortcuts("keys", &[("talk", "Push to talk", "CTRL+F12")]);
    assert_eq!(again.join().unwrap(), bound, "bound as before");
}

#[test]
fn locking_cancels_the_picker() {
    let (mut pila, bus, _pipewire) = start();
    let mut portal = Portal::connect(&bus.address);
    let started = portal.request("locked", "org.example.Browser", 1);
    wait_picker(&mut pila);
    let locker = pila.client();
    let _lock = locker.lock_session();
    pila.wait("locked", |s| s["locked"] == true);
    assert_eq!(answered_with(started), 1, "cancelled");
    assert_eq!(pila.state()["share_picker"]["shown"], false);
    // And nothing is asked while locked.
    let started = portal.request("whilelocked", "org.example.Browser", 1);
    assert_eq!(answered_with(started), 1);
}

/// An app that gives up on what it asked for, or goes, takes the question
/// off the screen, whichever it is: the next one is asked, and the screen
/// is the apps' again.
#[test]
fn a_request_its_app_gives_up_isnt_asked_anymore() {
    let (mut pila, bus, _pipewire) = start();
    let mut portal = Portal::connect(&bus.address);
    let shares = |s: &Value, app: &str| s["share_picker"]["app"] == app;

    // A share, while its region is selected, and one waiting behind it.
    let share = portal.request("share", "org.example.Browser", 1);
    let share_request = portal.last_request();
    wait_picker(&mut pila);
    let waiting = portal.request("waiting", "org.example.Other", 1);
    let waiting_request = portal.last_request();
    pila.wait("one waiting", |s| s["share_picker"]["waiting"] == 1);
    let shot = portal.screenshot("org.example.Paint", true, false);
    let shot_request = portal.last_request();
    pila.wait("two waiting", |s| s["share_picker"]["waiting"] == 2);

    // The one waiting is never asked; the one shown stays.
    portal.close_request(&waiting_request).unwrap();
    assert_eq!(answered_with(waiting), 1, "the waiting one, cancelled");
    let state = pila.wait("one waiting", |s| s["share_picker"]["waiting"] == 1);
    assert!(shares(&state, "Web Browser"), "{}", state["share_picker"]);

    // The one shown goes, and the next is asked.
    portal.close_request(&share_request).unwrap();
    assert_eq!(answered_with(share), 1, "the share, cancelled");
    pila.wait("the screenshot's picker", |s| {
        shares(s, "org.example.Paint") && s["share_picker"]["waiting"] == 0
    });
    portal.close_request(&shot_request).unwrap();
    assert_eq!(shot.join().unwrap(), (1, None), "the screenshot");
    pila.wait("no picker", |s| s["share_picker"]["shown"] == false);

    let color = portal.pick_color("org.example.Paint");
    pila.wait("the color picker", color_pick_open);
    portal.close_request(&portal.last_request()).unwrap();
    assert_eq!(color.join().unwrap(), (1, None), "the color");
    pila.wait("no color picker", |s| !color_pick_open(s));

    portal.shortcuts_session("keys", "org.example.Talk");
    let bound = portal.bind_shortcuts("keys", &[("talk", "Push to talk", "CTRL+F12")]);
    wait_shortcuts_panel(&mut pila);
    portal.close_request(&portal.last_request()).unwrap();
    assert_eq!(bound.join().unwrap(), (1, vec![]), "the shortcuts");
    pila.wait("no panel", |s| s["app_shortcuts"]["panel"].is_null());

    // Answered, a request is over: nothing's left to close.
    let color = portal.pick_color("org.example.Paint");
    pila.wait("the color picker", color_pick_open);
    pila.key("Escape");
    assert_eq!(color.join().unwrap(), (1, None));
    assert!(portal.close_request(&portal.last_request()).is_err());
}

#[test]
fn locking_cancels_the_requests_waiting_too_and_keys_on_the_lock_share_nothing() {
    let (mut pila, bus, _pipewire) = start();
    let mut portal = Portal::connect(&bus.address);
    let first = portal.request("first", "org.example.Browser", 1);
    wait_picker(&mut pila);
    let second = portal.request("second", "org.example.Other", 1);
    pila.wait("the second waiting", |s| s["share_picker"]["waiting"] == 1);
    let locker = pila.client();
    let _lock = locker.lock_session();
    pila.wait("locked", |s| s["locked"] == true);
    // What's typed on the lock screen goes to the locker, never to a picker
    // nobody sees.
    pila.key("Return");
    assert_eq!(answered_with(first), 1, "cancelled");
    assert_eq!(answered_with(second), 1, "cancelled, not shared");
    let state = pila.state();
    assert_eq!(state["share_picker"]["shown"], false);
    assert_eq!(state["share_picker"]["waiting"], 0);
}

#[test]
fn the_picker_dims_the_screen_and_shows_a_live_preview() {
    let (mut pila, bus, _pipewire) = start_with("HEADLESS-1:1280x720");
    let client = pila.client();
    let window = client.window("shown").size(1280, 720).color(BLUE).create();
    pila.wait_window("shown");
    pila.settle();
    let corner = pila.pixel(2.0, 2.0);

    let mut portal = Portal::connect(&bus.address);
    let started = portal.request("look", "org.example.Browser", 1);
    let picker = wait_picker(&mut pila);
    pila.wait("the preview drawn", |s| s["share_picker"]["previews"] == 1);
    pila.settle();
    let dimmed = pila.pixel(2.0, 2.0);
    assert!(
        dimmed[0] < corner[0] && dimmed[1] < corner[1] && dimmed[2] < corner[2],
        "dimmed: {dimmed:?} from {corner:?}"
    );
    // The preview's middle shows the window.
    let (tx, ty) = center(&picker["tiles"][0]);
    pila.wait_pixel(tx, ty, rgba(BLUE));

    // It follows the window.
    client.with_window(window, |w| w.color = GREEN);
    client.draw(window, None);
    pila.wait_pixel(tx, ty, rgba(GREEN));

    pila.key("Escape");
    started.answer();
    pila.settle();
    assert_eq!(pila.pixel(2.0, 2.0), corner, "undimmed");
}

#[test]
fn startup_programs_wait_for_the_portal() {
    let bus = notifications::Bus::start();
    let pipewire = Daemon::start();
    let mut pila = TestPila::start_with(Options {
        config: "autostart = [\"true\"]\n".into(),
        env: vec![bus.env(), pipewire.env()],
        ..Default::default()
    });
    pila.wait_log("spawning");
    // And what PipeWire loads, off the event loop.
    pila.wait_log("portal: PipeWire warmed up");
    let log = pila.log();
    assert!(
        log.lines()
            .any(|l| l.contains("PipeWire warmed up") && l.contains("connected=true")),
        "PipeWire wasn't warmed up"
    );
    let serving = log.find("portal: serving ScreenCast");
    let spawning = log.find("spawning");
    assert!(
        serving.is_some() && serving < spawning,
        "a startup program ran before Pila served the portal"
    );
}

/// What `Start` says of a stream: its `source_type`, its `size`, and
/// whether it has a `position` (a monitor's only).
fn described(properties: &common::pipewire::Vardict) -> (u32, (i32, i32), bool) {
    let source_type = properties
        .get("source_type")
        .map(|v| u32::try_from(v).unwrap())
        .unwrap();
    let size: (i32, i32) = properties
        .get("size")
        .map(|v| v.try_clone().unwrap().try_into().unwrap())
        .unwrap();
    (source_type, size, properties.contains_key("position"))
}

/// The picker's tile showing source `index`, and its center.
fn tile_of(picker: &Value, index: usize) -> (f64, f64) {
    let slot = picker["tile_sources"]
        .as_array()
        .unwrap()
        .iter()
        .position(|i| i == index)
        .unwrap_or_else(|| panic!("source {index} not shown: {picker}"));
    center(&picker["tiles"][slot])
}

/// Show the picker's `tab` with Tab, its text drawn: the picker then.
fn show_tab(pila: &mut TestPila, tab: &str) -> Value {
    pila.key("Tab");
    pila.wait(&format!("the {tab} tab"), |s| {
        s["share_picker"]["tab"] == tab && s["share_picker"]["text"] == true
    })["share_picker"]
        .clone()
}

/// An app that may share windows too sees them on a tab of their own, most
/// recently used first; the one picked is streamed alone, at its size, as a
/// window (no position) in `Start`'s answer.
#[test]
fn an_app_can_share_a_window() {
    let (mut pila, bus, pipewire) = start_with("HEADLESS-1:1280x720");
    let client = pila.client();
    client.window("older").size(300, 200).color(GREEN).create();
    pila.wait_focus("older");
    client.window("newer").size(240, 160).color(BLUE).create();
    pila.wait_focus("newer");
    pila.settle();
    let mut portal = Portal::connect(&bus.address);
    let started = portal.request_sources("w1", "org.example.Browser", 1, 3);
    let picker = wait_picker(&mut pila);
    assert_eq!(
        picker["kinds"],
        serde_json::json!(["output", "region", "window", "window"])
    );
    assert_eq!(
        picker["sources"],
        serde_json::json!(["HEADLESS-1", "region", "newer", "older"])
    );
    assert_eq!(picker["tabs"], serde_json::json!(["Screens", "Windows"]));
    assert_eq!(picker["tab"], "Screens");
    assert_eq!(picker["selected"], 0, "the output under the pointer first");
    assert_eq!(
        picker["tile_sources"],
        serde_json::json!([0, 1]),
        "screens alone"
    );
    pila.settle();
    assert_eq!(
        pila.state()["share_picker"]["window_previews"],
        0,
        "no window drawn on the Screens tab"
    );
    let picker = show_tab(&mut pila, "Windows");
    assert_eq!(picker["tile_sources"], serde_json::json!([2, 3]));
    assert_eq!(picker["selected"], 2, "the window used last");
    // Their previews drawn.
    pila.wait("the windows' previews", |s| {
        s["share_picker"]["window_previews"] == 2
    });

    let (x, y) = tile_of(&picker, 3);
    pila.click_at(x, y);
    pila.wait("older selected", |s| s["share_picker"]["selected"] == 3);
    pila.key("Return");
    let (response, streams) = started.answer_streams();
    assert_eq!(response, 0, "Start");
    let (node, properties) = &streams[0];
    assert_eq!(
        described(properties),
        (2, (300, 200), false),
        "a window's stream"
    );

    let consumer = pipewire.consume(*node);
    let frame = consumer.wait_frame("of the window", |f| f.width == 300 && f.height == 200);
    assert_eq!(
        frame.rgba(150, 100),
        rgba(GREEN),
        "the window alone, under the other"
    );
}

/// With screens and windows on tabs, Tab and Shift+Tab or a click on a tab
/// switch them, the arrows stay on the tab shown, and each tab keeps what
/// was selected on it; the tab shown is drawn in the accent.
#[test]
fn the_picker_switches_between_screens_and_windows() {
    let (mut pila, bus, _pipewire) = start_with("HEADLESS-1:1280x720,HEADLESS-2:1280x720");
    let client = pila.client();
    for name in ["a", "b", "c"] {
        client.window(name).size(200, 150).create();
        pila.wait_focus(name);
    }
    pila.move_to(100.0, 100.0);
    pila.settle();
    let mut portal = Portal::connect(&bus.address);
    let started = portal.request_sources("tabs", "org.example.Browser", 1, 3);
    let picker = wait_picker(&mut pila);
    assert_eq!(
        picker["kinds"],
        serde_json::json!(["output", "output", "region", "window", "window", "window"])
    );
    assert_eq!(picker["tab"], "Screens");
    let panel = picker["panel"].clone();

    // The arrows go round the screens, Region among them, not to a window.
    pila.key("Right");
    pila.wait("the second screen", |s| s["share_picker"]["selected"] == 1);
    pila.key("Right");
    pila.wait("Region", |s| s["share_picker"]["selected"] == 2);
    pila.key("Right");
    pila.wait("back to the first screen", |s| {
        s["share_picker"]["selected"] == 0
    });
    pila.key("Left");
    pila.wait("round to Region", |s| s["share_picker"]["selected"] == 2);

    // Tab: the windows, the one used last selected; the panel stays put.
    let picker = show_tab(&mut pila, "Windows");
    assert_eq!(picker["selected"], 3);
    assert_eq!(picker["sources"][3], "c");
    assert_eq!(picker["tile_sources"], serde_json::json!([3, 4, 5]));
    assert_eq!(picker["panel"], panel, "the panel the same on both tabs");
    pila.key("Left");
    pila.wait("round to the oldest window", |s| {
        s["share_picker"]["selected"] == 5
    });

    // Shift+Tab: back to the screens, Region still selected there.
    pila.combo("Shift+Tab");
    let picker = pila.wait("the Screens tab", |s| {
        s["share_picker"]["tab"] == "Screens" && s["share_picker"]["text"] == true
    })["share_picker"]
        .clone();
    assert_eq!(picker["selected"], 2, "the screens' selection kept");

    // A click on the Windows tab: its selection kept too, and it's drawn
    // in the accent.
    let (x, y, w, h) = rect(&picker["tab_rects"][1]);
    pila.click_at((x + w / 2) as f64, (y + h / 2) as f64);
    pila.wait("the Windows tab", |s| s["share_picker"]["tab"] == "Windows");
    assert_eq!(pila.state()["share_picker"]["selected"], 5);
    pila.settle();
    assert_eq!(
        pila.pixel((x + w / 2) as f64, (y + h - 2) as f64),
        ACCENT,
        "the tab shown"
    );

    pila.key("Return");
    let (response, streams) = started.answer_streams();
    assert_eq!(response, 0, "Start");
    assert_eq!(streams.len(), 1);
}

/// A window blocked out of captures (`block-out-from`) shows in the share
/// picker's list as any other, and a screen cast already running while the
/// picker is open has a black box where its preview is: minimized, it shows
/// nowhere else.
#[test]
fn a_blocked_windows_preview_in_the_picker_is_black_in_a_cast() {
    let (mut pila, bus, pipewire) = start_with("HEADLESS-1:1280x720");
    pila.write_config("[[window-rule]]\napp-id = \"secret\"\nblock-out-from = \"capture\"\n");
    pila.wait_log("config reloaded");
    let client = pila.client();
    client.window("other").size(300, 200).color(GREEN).create();
    pila.wait_focus("other");
    client
        .window("secret")
        .size(400, 300)
        .color([255, 255, 0, 0])
        .create();
    pila.wait_focus("secret");
    pila.settle();
    pila.combo("Super+n");
    pila.wait_focus("other");
    pila.move_to(5.0, 700.0);
    pila.settle();
    let mut portal = Portal::connect(&bus.address);
    let node = share(&mut pila, &mut portal, "cast");
    let consumer = pipewire.consume(node);
    consumer.wait_frame("the screen", |f| f.width == 1280 && f.height == 720);

    let _second = portal.request_sources("second", "org.example.Browser", 1, 3);
    wait_picker(&mut pila);
    let picker = show_tab(&mut pila, "Windows");
    pila.wait("the windows' previews", |s| {
        s["share_picker"]["window_previews"] == 2
    });
    pila.settle();
    let index = picker["sources"]
        .as_array()
        .unwrap()
        .iter()
        .position(|s| s == "secret")
        .unwrap();
    let (cx, cy) = tile_of(&picker, index);
    let slot = picker["tile_sources"]
        .as_array()
        .unwrap()
        .iter()
        .position(|i| i == index)
        .unwrap();
    let (tx, _, tw, _) = rect(&picker["tiles"][slot]);
    // Its preview, at the row's left, red on the screen.
    let x = (tx..tx + tw)
        .step_by(2)
        .find(|x| pila.pixel(*x as f64, cy) == [255, 0, 0, 255])
        .unwrap_or_else(|| panic!("no preview of it in its row on the screen"));
    let (x, y) = (x as u32 + 4, cy as u32);
    let _ = cx;
    let frame = consumer.wait_frame("the picker's windows", |f| {
        f.width == 1280 && (f.rgba(x, y) == [0, 0, 0, 255] || f.rgba(x, y) == [255, 0, 0, 255])
    });
    assert_eq!(frame.rgba(x, y), [0, 0, 0, 255], "its preview in the cast");
}

/// With the picker open during a cast, a capture keeps blurred backdrops of
/// its own while something is blocked (a layer surface, not one of the
/// picker's windows), and none while nothing is.
#[test]
fn the_picker_keeps_captures_apart_only_while_something_is_blocked() {
    use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::Anchor;
    let (mut pila, bus, pipewire) = start_with("HEADLESS-1:1280x720");
    pila.write_config(
        "[[layer-rule]]\nnamespace = \"secret\"\nblock-out-from = \"capture\"\n\
         [[window-rule]]\napp-id = \"glass\"\nblur = true\ntitle-bar = false\n\
         open-size = [200, 200]\nopen-position = [1000, 450]\n",
    );
    pila.wait_log("config reloaded");
    let client = pila.client();
    client.window("glass").color([0, 0, 0, 0]).create();
    pila.wait_focus("glass");
    pila.move_to(5.0, 700.0);
    pila.settle();
    let mut portal = Portal::connect(&bus.address);
    let node = share(&mut pila, &mut portal, "cast");
    let consumer = pipewire.consume(node);
    consumer.wait_frame("the screen", |f| f.width == 1280 && f.height == 720);
    let _second = portal.request_sources("second", "org.example.Browser", 1, 3);
    wait_picker(&mut pila);
    pila.settle();
    let entries = |pila: &mut TestPila| pila.state()["blur"]["entries"].as_u64().unwrap();
    assert_eq!(entries(&mut pila), 1, "the screen's alone, nothing blocked");

    let (surface, _) = client.layer_surface(
        "secret",
        &common::protocols::LayerSpec {
            anchor: Anchor::Top | Anchor::Left,
            size: (200, 200),
            ..Default::default()
        },
        [255, 255, 0, 0],
    );
    client.wait_surface_configured(surface);
    consumer.wait_frame("it black in the cast", |f| {
        f.width == 1280 && f.rgba(100, 100) == [0, 0, 0, 255]
    });
    pila.settle();
    assert_eq!(entries(&mut pila), 2, "the screen's and the captures'");
}

/// An app that may share only windows sees them alone, the one used last
/// selected first.
#[test]
fn an_app_that_shares_only_windows_sees_only_windows() {
    let (mut pila, bus, _pipewire) = start();
    let client = pila.client();
    client.window("a").size(200, 150).create();
    pila.wait_focus("a");
    let mut portal = Portal::connect(&bus.address);
    let started = portal.request_sources("w2", "org.example.Browser", 1, 2);
    let picker = wait_picker(&mut pila);
    assert_eq!(picker["kinds"], serde_json::json!(["window"]));
    assert_eq!(picker["tabs"], serde_json::json!([]));
    assert_eq!(picker["tab"], Value::Null);
    assert_eq!(picker["selected"], 0);
    pila.key("Escape");
    assert_eq!(started.answer().0, 1, "cancelled");
}

/// A shared window keeps streaming while minimized, drawing for the share;
/// resized, the stream follows its size; closed, the share ends.
#[test]
fn a_shared_window_follows_it_until_it_closes() {
    let (mut pila, bus, pipewire) = start_with("HEADLESS-1:1280x720");
    let client = pila.client();
    let window = client.window("shared").size(300, 200).color(GREEN).create();
    pila.wait_focus("shared");
    pila.settle();
    let mut portal = Portal::connect(&bus.address);
    let started = portal.request_sources("w3", "org.example.Browser", 1, 2);
    wait_picker(&mut pila);
    pila.key("Return");
    let (response, nodes) = started.answer();
    assert_eq!(response, 0, "Start");
    let consumer = pipewire.consume(nodes[0]);
    consumer.wait_frame("of the window", |f| f.rgba(150, 100) == rgba(GREEN));

    // Minimized, it still draws for the share.
    client.request(window, |t| t.set_minimized());
    pila.wait("minimized", |s| {
        window_in(s, "shared").unwrap()["minimized"] == true
    });
    client.with_window(window, |w| w.color = BLUE);
    client.draw(window, None);
    consumer.wait_frame("with its new color", |f| f.rgba(150, 100) == rgba(BLUE));
    // An app drawing on frame callbacks keeps drawing: off the screen it
    // gets none, but the share's frames bring them.
    let surface = client.surface(window);
    for n in 0..3 {
        let callback = format!("callback{n}");
        let _callback = surface.frame(&client.qh, callback.clone());
        client.draw(window, None);
        client.wait_logged(&callback, "Done");
    }

    // A new size: the stream's.
    client.draw(window, Some((400, 250)));
    consumer.wait_frame("at its new size", |f| f.width == 400 && f.height == 250);

    // Closed: the share is over.
    client.destroy(window);
    pila.wait("the share over", |s| s["screencast"]["casts"] == 0);
}

/// A menu opened in a shared window is in the next frame of its stream, and
/// gone from it once closed.
#[test]
fn a_shared_windows_popup_is_in_its_stream_while_open() {
    let (mut pila, bus, pipewire) = start_with("HEADLESS-1:1280x720");
    let client = pila.client();
    let window = client.window("shared").size(300, 200).color(GREEN).create();
    pila.wait_focus("shared");
    pila.settle();
    let mut portal = Portal::connect(&bus.address);
    let started = portal.request_sources("w9", "org.example.Browser", 1, 2);
    wait_picker(&mut pila);
    pila.key("Return");
    let (response, nodes) = started.answer();
    assert_eq!(response, 0, "Start");
    let consumer = pipewire.consume(nodes[0]);
    consumer.wait_frame("of the window", |f| f.rgba(50, 50) == rgba(GREEN));

    // Placed at (10, 10) in the window, 100 x 80.
    let (menu, popup) = client.popup("menu", Ok(window), &Placement::default(), false, BLUE);
    client.wait_surface_configured(menu);
    consumer.wait_frame("with the menu", |f| {
        f.rgba(50, 50) == rgba(BLUE) && f.rgba(200, 150) == rgba(GREEN)
    });
    popup.destroy();
    client.flush();
    consumer.wait_frame("without it", |f| f.rgba(50, 50) == rgba(GREEN));
}

/// A shared window minimized, drawing on frame callbacks as a game does,
/// gets them at the refresh's rate: not as fast as it can draw (each of its
/// frames read back for the share).
#[test]
fn a_shared_hidden_window_draws_at_the_refresh_rate() {
    let (mut pila, bus, pipewire) = start_with("HEADLESS-1:1280x720");
    let client = pila.client();
    let window = client.window("shared").size(300, 200).color(GREEN).create();
    pila.wait_focus("shared");
    pila.settle();
    let mut portal = Portal::connect(&bus.address);
    let started = portal.request_sources("w5", "org.example.Browser", 1, 2);
    wait_picker(&mut pila);
    pila.key("Return");
    let (response, nodes) = started.answer();
    assert_eq!(response, 0, "Start");
    let consumer = pipewire.consume(nodes[0]);
    consumer.wait_frame("of the window", |f| f.rgba(150, 100) == rgba(GREEN));
    client.request(window, |t| t.set_minimized());
    pila.wait("minimized", |s| {
        window_in(s, "shared").unwrap()["minimized"] == true
    });

    let surface = client.surface(window);
    let started = Instant::now();
    let mut drawn = 0;
    while started.elapsed() < Duration::from_secs(1) {
        let callback = format!("callback{drawn}");
        let _callback = surface.frame(&client.qh, callback.clone());
        client.with_window(window, |w| {
            w.color = if drawn % 2 == 0 { BLUE } else { GREEN }
        });
        client.draw(window, None);
        client.wait_logged(&callback, "Done");
        drawn += 1;
    }
    assert!(
        (20..=66).contains(&drawn),
        "{drawn} frames drawn in a second, at 60 Hz"
    );
}

/// In a window's stream the pointer's place is in the window's pixels, and
/// it's hidden while the pointer is off the window.
#[test]
fn a_shared_windows_pointer_is_where_it_is_over_it() {
    let (mut pila, bus, pipewire) = start_with("HEADLESS-1:1280x720");
    let client = pila.client();
    client.window("app").size(300, 200).color(BLUE).create();
    pila.wait_focus("app");
    let (x, y, ..) = pila.geometry("app");
    pila.move_to((x + 50) as f64, (y + 40) as f64);
    pila.settle();
    let mut portal = Portal::connect(&bus.address);
    let started = portal.request_sources("w4", "org.example.Browser", 4, 2);
    wait_picker(&mut pila);
    pila.key("Return");
    let (response, nodes) = started.answer();
    assert_eq!(response, 0, "Start");
    let consumer = pipewire.consume(nodes[0]);
    let frame = consumer.wait_frame("with the pointer", |f| f.cursor.is_some());
    let cursor = frame.cursor.unwrap();
    assert_eq!(cursor.position, (50, 40), "in the window's pixels");
    assert_ne!(cursor.bitmap, Some((1, 1, vec![0; 4])), "shown");

    // Off the window: hidden (an empty image).
    pila.move_to((x - 30) as f64, (y + 40) as f64);
    consumer.wait_buffer("the pointer hidden", |f| {
        f.cursor
            .as_ref()
            .is_some_and(|c| c.bitmap == Some((1, 1, vec![0; 4])))
    });
}

/// A shared window's contents stay private while the screen is locked: its
/// changes go out once it's unlocked.
#[test]
fn a_shared_window_sends_nothing_while_locked() {
    let (mut pila, bus, pipewire) = start();
    let client = pila.client();
    let window = client.window("shared").size(200, 150).color(GREEN).create();
    pila.wait_focus("shared");
    pila.settle();
    let mut portal = Portal::connect(&bus.address);
    let started = portal.request_sources("w5", "org.example.Browser", 1, 2);
    wait_picker(&mut pila);
    pila.key("Return");
    let (response, nodes) = started.answer();
    assert_eq!(response, 0, "Start");
    let consumer = pipewire.consume(nodes[0]);
    consumer.wait_frame("of the window", |f| f.rgba(100, 75) == rgba(GREEN));

    let locker = pila.client();
    let lock = locker.lock_session();
    locker.lock_surface(&lock, "HEADLESS-1", [255, 0, 0, 0]);
    locker.wait_logged("lock", "Locked");
    client.with_window(window, |w| w.color = BLUE);
    client.draw(window, None);
    pila.stays(
        "nothing sent",
        std::time::Duration::from_millis(300),
        |_| true,
    );
    assert!(
        consumer
            .pending()
            .iter()
            .all(|f| f.data.is_empty() || f.rgba(100, 75) != rgba(BLUE)),
        "the window's change sent while locked"
    );
    lock.unlock_and_destroy();
    locker.flush();
    pila.wait("unlocked", |s| s["locked"] == false);
    consumer.wait_frame("with its change", |f| f.rgba(100, 75) == rgba(BLUE));
}

/// The PNG a screenshot's URI names: its size and RGBA pixels.
fn screenshot_png(uri: &str) -> ((u32, u32), Vec<u8>) {
    let path = uri.strip_prefix("file://").expect("a file URI");
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path).unwrap()));
    let mut reader = decoder.read_info().unwrap();
    let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut pixels).unwrap();
    assert_eq!(info.color_type, png::ColorType::Rgba);
    ((info.width, info.height), pixels)
}

/// Ask for a screenshot and take what the picker selects first (Enter): the
/// response and the picture's URI.
fn screenshot_picked(pila: &mut TestPila, portal: &mut Portal) -> (u32, Option<String>) {
    let asked = portal.screenshot("org.example.Browser", false, true);
    wait_picker(pila);
    pila.key("Return");
    asked.join().unwrap()
}

fn png_pixel(((width, _), pixels): &((u32, u32), Vec<u8>), x: u32, y: u32) -> [u8; 4] {
    let i = ((y * width + x) * 4) as usize;
    [pixels[i], pixels[i + 1], pixels[i + 2], pixels[i + 3]]
}

/// Every screenshot is asked about, even one the app's permission store
/// lets it take unasked: nothing of the screen is taken without the user
/// picking it (a `deny` rule or a program outside a sandbox calling the
/// portal's backend itself can't get around it). One output: no tile for
/// all of them.
#[test]
fn a_screenshot_is_asked_for_even_when_the_permission_store_allows_it() {
    let (mut pila, bus, _pipewire) = start();
    let client = pila.client();
    client.window("shot").size(200, 150).color(BLUE).create();
    let (x, y) = window_center(&mut pila, "shot");
    pila.settle();
    let expected = pila.pixel(x as f64, y as f64);
    let mut portal = Portal::connect(&bus.address);
    let asked = portal.screenshot("org.example.Browser", false, true);
    let picker = wait_picker(&mut pila);
    assert_eq!(picker["screenshot"], true);
    assert!(
        !picker["kinds"]
            .as_array()
            .unwrap()
            .iter()
            .any(|k| k == "all"),
        "{}",
        picker["kinds"]
    );
    pila.key("Return");
    let (response, uri) = asked.join().unwrap();
    assert_eq!(response, 0, "Screenshot");
    let png = screenshot_png(&uri.expect("its URI"));
    assert_eq!(png.0, (640, 480), "the output's size");
    assert_eq!(png_pixel(&png, x, y), expected, "the window in it");
}

/// A screenshot's pixels are written into memory of their own, new each
/// time: on the copy thread, off the event loop.
#[test]
fn a_screenshot_is_written_off_the_event_loop() {
    let (mut pila, bus, _pipewire) = start();
    let before = pila.settle()["copies"]["off_loop"]
        .as_u64()
        .expect("copies off_loop");
    let mut portal = Portal::connect(&bus.address);
    let (response, uri) = screenshot_picked(&mut pila, &mut portal);
    assert_eq!(response, 0, "Screenshot");
    assert!(uri.is_some(), "its URI");
    assert_eq!(pila.state()["copies"]["off_loop"], before + 1);
}

/// An app that wants to choose, or that its permission store doesn't let
/// take one unasked, gets the picker: what's picked is taken (a window
/// alone, at its size); Escape takes nothing.
#[test]
fn a_screenshot_of_what_the_user_picks() {
    let (mut pila, bus, _pipewire) = start();
    let client = pila.client();
    client.window("under").size(300, 200).color(GREEN).create();
    pila.wait_focus("under");
    client.window("over").size(200, 150).color(BLUE).create();
    pila.wait_focus("over");
    pila.settle();
    let mut portal = Portal::connect(&bus.address);

    let asked = portal.screenshot("org.example.Browser", true, true);
    let picker = wait_picker(&mut pila);
    assert_eq!(picker["screenshot"], true);
    assert_eq!(
        picker["kinds"],
        serde_json::json!(["output", "region", "window", "window"])
    );
    assert_eq!(picker["sources"][3], "under");
    let picker = show_tab(&mut pila, "Windows");
    let (x, y) = tile_of(&picker, 3);
    pila.click_at(x, y);
    pila.wait("under selected", |s| s["share_picker"]["selected"] == 3);
    pila.key("Return");
    let (response, uri) = asked.join().unwrap();
    assert_eq!(response, 0, "Screenshot");
    let png = screenshot_png(&uri.expect("its URI"));
    assert_eq!(png.0, (300, 200), "the window's size");
    assert_eq!(png_pixel(&png, 150, 100), rgba(GREEN), "the window alone");

    // Not allowed to take one unasked: asked, and cancelled.
    let asked = portal.screenshot("org.example.Browser", false, false);
    wait_picker(&mut pila);
    pila.key("Escape");
    assert_eq!(asked.join().unwrap(), (1, None), "cancelled");
}

/// With two outputs side by side, the picker shows them as they're laid
/// out, each one's preview live (B's window where it is on B), and offers a
/// screenshot of every output, a button under them; picked, it is both, as
/// they're laid out. A share isn't offered it.
#[test]
fn a_screenshot_of_every_output_is_them_all_as_laid_out() {
    let (mut pila, bus, _pipewire) = start_with("A:1280x800,B:1280x800");
    let client = pila.client();
    pila.move_to(1920.0, 400.0);
    client.window("right").size(200, 150).color(BLUE).create();
    let (x, y) = window_center(&mut pila, "right");
    assert!(x >= 1280, "the window on B: {x}");
    pila.settle();
    let expected = pila.pixel(x as f64, y as f64);
    let mut portal = Portal::connect(&bus.address);
    let asked = portal.screenshot("org.example.Browser", false, true);
    let picker = wait_picker(&mut pila);
    assert_eq!(
        picker["kinds"],
        serde_json::json!(["output", "output", "all", "region", "window"])
    );
    // A at the left of B, as they're laid out, the same size; B's preview
    // shows its window where it is.
    let tile = |source: u64| {
        let slot = picker["tile_sources"]
            .as_array()
            .unwrap()
            .iter()
            .position(|i| i == source)
            .expect("its tile shown");
        rect(&picker["tiles"][slot])
    };
    let ((ax, ay, aw, ah), (bx, by, bw, bh)) = (tile(0), tile(1));
    assert!(
        ax + aw < bx && ay == by && (aw, ah) == (bw, bh),
        "A, then B"
    );
    let fit = bw as f64 / 1280.0;
    let top = by as f64 + (bh as f64 - 800.0 * fit) / 2.0;
    pila.wait_pixel(
        (bx as f64 + (x - 1280) as f64 * fit).round(),
        (top + y as f64 * fit).round(),
        expected,
    );
    // Every output: a button under them.
    let (_, all_y, _, _) = tile(2);
    assert!(all_y > by + bh, "under the outputs");
    let (cx, cy) = tile_of(&picker, 2);
    pila.click_at(cx, cy);
    pila.wait("every output selected", |s| {
        s["share_picker"]["selected"] == 2
    });
    pila.key("Return");
    let (response, uri) = asked.join().unwrap();
    assert_eq!(response, 0, "Screenshot");
    let png = screenshot_png(&uri.expect("its URI"));
    assert_eq!(png.0, (2560, 800), "both outputs");
    assert_eq!(png_pixel(&png, x, y), expected, "the window on B in it");
}

/// A screenshot of every output keeps global Z-order across outputs: a
/// background window straddling A and B doesn't paint over a foreground
/// window on B.
#[test]
fn a_screenshot_of_every_output_keeps_global_z_order() {
    let (mut pila, bus, _pipewire) = start_with_config(
        "A:1280x800,B:1280x800",
        "[[window-rule]]\napp-id = \"bg\"\nopen-position = [1000, 200]\n\
         [[window-rule]]\napp-id = \"fg\"\nopen-position = [70, 220]\n",
    );
    let client = pila.client();
    pila.move_to(500.0, 400.0);
    client.window("bg").size(600, 300).color(RED).create();
    pila.wait_focus("bg");
    pila.move_to(1920.0, 400.0);
    client.window("fg").size(300, 200).color(BLUE).create();
    pila.wait_focus("fg");
    pila.wait_pixel(1450.0, 300.0, rgba(BLUE));

    let mut portal = Portal::connect(&bus.address);
    let asked = portal.screenshot("org.example.Browser", false, true);
    let picker = wait_picker(&mut pila);
    let (cx, cy) = tile_of(&picker, 2);
    pila.click_at(cx, cy);
    pila.wait("every output selected", |s| {
        s["share_picker"]["selected"] == 2
    });
    pila.key("Return");
    let (response, uri) = asked.join().unwrap();
    assert_eq!(response, 0, "Screenshot");
    let png = screenshot_png(&uri.expect("its URI"));
    assert_eq!(png.0, (2560, 800));
    assert_eq!(
        png_pixel(&png, 1450, 300),
        rgba(BLUE),
        "foreground window on B stays above straddling background window"
    );
}

/// Outputs laid out far apart are tiny tiles in the picker, with no room
/// for their names: the picker shows all the same (a label with no room
/// isn't drawn, rather than failing the panel's text).
#[test]
fn the_picker_shows_outputs_laid_out_far_apart() {
    let (mut pila, bus, _pipewire) = start_with_config(
        "A:1280x800,B:1280x800",
        "[[output]]\nname = \"B\"\nposition = [40000, 0]\n",
    );
    pila.wait("B far away", |s| {
        s["outputs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["name"] == "B" && o["geometry"]["x"] == 40000)
    });
    let mut portal = Portal::connect(&bus.address);
    let started = portal.request("far", "org.example.Recorder", 1);
    let picker = wait_picker(&mut pila);
    assert_eq!(
        picker["kinds"],
        serde_json::json!(["output", "output", "region"])
    );
    pila.key("Escape");
    assert_eq!(started.answer().0, 1, "cancelled");
}

/// Outputs laid out far apart make a screenshot of every output larger
/// than a texture may be (`capture::MAX_SIDE`): it's taken scaled down to
/// fit, its shape kept, rather than failing.
#[test]
fn a_screenshot_of_outputs_far_apart_is_scaled_down_to_fit() {
    let (mut pila, bus, _pipewire) = start_with_config(
        "A:1280x800,B:1280x800",
        "[[output]]\nname = \"B\"\nposition = [40000, 0]\n",
    );
    pila.wait("B far away", |s| {
        s["outputs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["name"] == "B" && o["geometry"]["x"] == 40000)
    });
    let mut portal = Portal::connect(&bus.address);
    let asked = portal.screenshot("org.example.Browser", false, true);
    let picker = wait_picker(&mut pila);
    let all = picker["kinds"]
        .as_array()
        .unwrap()
        .iter()
        .position(|k| k == "all")
        .expect("every output offered");
    let (cx, cy) = tile_of(&picker, all);
    pila.click_at(cx, cy);
    pila.wait("every output selected", |s| {
        s["share_picker"]["selected"] == all
    });
    pila.key("Return");
    let (response, uri) = asked.join().unwrap();
    assert_eq!(response, 0, "Screenshot");
    let ((w, h), _) = screenshot_png(&uri.expect("its URI"));
    assert!(w <= 16384 && h <= 16384, "{w}x{h}");
    // 41280 x 800 at the most it may be.
    assert_eq!(
        (w, h),
        (16384, (800.0 * 16384.0 / 41280.0_f64).round() as u32)
    );
}

fn color_pick_open(state: &Value) -> bool {
    state["color_pick"]["open"] == true
}

/// PickColor: the pointer is a crosshair over everything, a panel says what
/// to do, and a click answers with the color under it; the window under it
/// gets no click.
#[test]
fn a_color_is_picked_with_a_click() {
    let (mut pila, bus, _pipewire) = start();
    let client = pila.client();
    client.window("colors").size(200, 150).color(BLUE).create();
    let (x, y) = window_center(&mut pila, "colors");
    pila.move_to(x as f64, y as f64);
    pila.settle();
    client.roundtrip();
    let mut portal = Portal::connect(&bus.address);
    let asked = portal.pick_color("org.example.Paint");
    let state = pila.wait("the color picker", |s| {
        color_pick_open(s) && s["color_pick"]["text"] == true
    });
    assert_eq!(state["pointer"]["cursor"], "crosshair");
    // Its panel drawn, at the top of the output.
    let (px, py, pw, _) = rect(&state["color_pick"]["rect"]);
    let desktop = pila.pixel(5.0, 5.0);
    pila.wait_pixel_is((px + pw - 3) as f64, (py + 3) as f64, "its panel", |p| {
        p != desktop
    });

    pila.click("left");
    let (response, color) = asked.join().unwrap();
    assert_eq!(response, 0, "PickColor");
    let [_, r, g, b] = BLUE;
    let expected = [r, g, b].map(|c| f64::from(c) / 255.0);
    let (cr, cg, cb) = color.expect("a color");
    for (got, want) in [cr, cg, cb].iter().zip(expected) {
        assert!(
            (got - want).abs() < 0.01,
            "{:?} for {expected:?}",
            (cr, cg, cb)
        );
    }
    let state = pila.wait("the picker gone", |s| !color_pick_open(s));
    assert_ne!(state["pointer"]["cursor"], "crosshair");
    client.roundtrip();
    let buttons = client
        .lock()
        .events
        .iter()
        .filter(|e| matches!(e, common::client::Ev::Button { .. }))
        .count();
    assert_eq!(buttons, 0, "the window got the click");
}

/// On an output at scale 2 the color is the very pixel's under the pointer,
/// not that of the first of the four of its logical pixel.
#[test]
fn a_color_is_picked_to_the_pixel_on_a_scaled_output() {
    let (mut pila, bus, _pipewire) = start_with_config(
        "HEADLESS-1:640x480",
        "[[output]]\nname = \"HEADLESS-1\"\nscale = 2\n",
    );
    let client = pila.client();
    let window = client.window("pattern").size(200, 150).create();
    pila.wait_focus("pattern");
    // A pixel of the buffer for each of the screen's, each its own color.
    client.surface(window).set_buffer_scale(2);
    client.draw_damaged(window, &[(0, 0, 200, 150)], [0, 0, 0]);
    client.roundtrip();
    pila.settle();
    let (x, y, ..) = pila.geometry("pattern");
    let mut portal = Portal::connect(&bus.address);
    for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
        let at = |v: i64, half: i32| v as f64 + 10.0 + f64::from(half) / 2.0;
        pila.move_to(at(x, dx), at(y, dy));
        let asked = portal.pick_color("org.example.Paint");
        pila.wait("the color picker", color_pick_open);
        pila.click("left");
        let (response, color) = asked.join().unwrap();
        assert_eq!(response, 0, "PickColor");
        let (r, g, b) = color.expect("a color");
        let got = [r, g, b].map(|c| (c * 255.0).round() as u8);
        let want = common::client::damaged_pixel(20 + dx, 20 + dy);
        assert_eq!(got, want[..3], "{dx},{dy} in the logical pixel");
    }
}

fn pointer_at(state: &Value) -> (f64, f64) {
    (
        state["pointer"]["x"].as_f64().unwrap(),
        state["pointer"]["y"].as_f64().unwrap(),
    )
}

/// PickColor from the keyboard alone: the arrows move the pointer 10
/// pixels (Ctrl: one), kept on the outputs, and Enter picks the color
/// under it; the window there gets nothing.
#[test]
fn a_color_is_picked_from_the_keyboard() {
    let (mut pila, bus, _pipewire) = start();
    let client = pila.client();
    client.window("colors").size(200, 150).color(BLUE).create();
    let (x, y) = window_center(&mut pila, "colors");
    let (x, y) = (x as f64, y as f64);
    pila.move_to(x, y);
    pila.settle();
    client.roundtrip();
    let mut portal = Portal::connect(&bus.address);
    let asked = portal.pick_color("org.example.Paint");
    pila.wait("the color picker", color_pick_open);
    // Off the window's right edge, 100 pixels away, then back a pixel.
    for _ in 0..11 {
        pila.key("Right");
    }
    pila.combo("Ctrl+Left");
    pila.key("Down");
    let state = pila.wait("the pointer moved", |s| {
        pointer_at(s) == (x + 109.0, y + 10.0)
    });
    assert!(color_pick_open(&state), "still picking");
    let desktop = pila.pixel(x + 109.0, y + 10.0);
    pila.key("Return");
    pila.wait("the color picked", |s| !color_pick_open(s));
    let (response, color) = asked.join().unwrap();
    assert_eq!(response, 0, "PickColor");
    let (cr, cg, cb) = color.expect("a color");
    let expected = [desktop[0], desktop[1], desktop[2]].map(|c| f64::from(c) / 255.0);
    for (got, want) in [cr, cg, cb].iter().zip(expected) {
        assert!(
            (got - want).abs() < 0.01,
            "{:?} for {expected:?}",
            (cr, cg, cb)
        );
    }
    client.roundtrip();
    assert!(
        !client.lock().events.iter().any(|e| matches!(
            e,
            common::client::Ev::Key { .. } | common::client::Ev::Button { .. }
        )),
        "the window got a key or a click"
    );

    // The arrows keep the pointer on the outputs.
    let asked = portal.pick_color("org.example.Paint");
    pila.wait("the color picker again", color_pick_open);
    pila.move_to(635.0, 5.0);
    pila.key("Right");
    pila.key("Up");
    pila.wait("the pointer at the corner", |s| {
        pointer_at(s) == (639.0, 0.0)
    });
    pila.key("Escape");
    assert_eq!(asked.join().unwrap(), (1, None), "cancelled");
}

/// The color picker's crosshair shows though the cursor was hidden
/// (`[cursor] hide-when-typing`), and an arrow that steers it shows it again
/// once it hid at rest (`hide-after-inactive`).
#[test]
fn the_color_pickers_crosshair_shows_when_the_cursor_was_hidden() {
    let (mut pila, bus, _pipewire) = start_with_config(
        "HEADLESS-1:640x480",
        "[cursor]\nhide-when-typing = true\nhide-after-inactive = 1500\n",
    );
    let client = pila.client();
    client.window("editor").size(200, 150).create();
    let (x, y) = window_center(&mut pila, "editor");
    pila.move_to(x as f64, y as f64);
    pila.settle();
    pila.key("a");
    pila.wait("hidden", |s| s["pointer"]["cursor"] == "hidden");
    let mut portal = Portal::connect(&bus.address);
    let asked = portal.pick_color("org.example.Paint");
    pila.wait("the crosshair as the picker starts", |s| {
        color_pick_open(s) && s["pointer"]["cursor"] == "crosshair"
    });
    pila.wait("hidden at rest", |s| s["pointer"]["cursor"] == "hidden");
    pila.key("Right");
    pila.wait("the crosshair steered", |s| {
        s["pointer"]["cursor"] == "crosshair"
    });
    pila.key("Escape");
    assert_eq!(asked.join().unwrap(), (1, None), "cancelled");
}

/// A portal panel closed from the keyboard under a pointer that moved over
/// it and is still: the window there is told at once, as for every panel
/// (`windows::the_still_pointer_follows_pilas_panels_over_it`).
#[test]
fn closing_the_color_picker_gives_the_pointer_back_to_the_window() {
    let (mut pila, bus, _pipewire) = start();
    let client = pila.client();
    client.window("colors").size(200, 150).color(BLUE).create();
    let (x, y) = window_center(&mut pila, "colors");
    pila.move_to(x as f64, y as f64);
    pila.wait("in the window", |s| s["pointer"]["entered"] == "colors");
    let mut portal = Portal::connect(&bus.address);
    let asked = portal.pick_color("org.example.Paint");
    pila.wait("the picker over the window, a crosshair", |s| {
        color_pick_open(s)
            && s["pointer"]["entered"].is_null()
            && s["pointer"]["cursor"] == "crosshair"
    });
    pila.key("Escape");
    assert_eq!(asked.join().unwrap(), (1, None), "cancelled");
    pila.wait("back in the window", |s| {
        s["pointer"]["entered"] == "colors"
    });
}

/// An arrow held in the color picker goes on moving the pointer at the
/// keyboard's repeat delay and rate, until it's released or the picker
/// closes (a click picked the color): the share picker that waited for it
/// doesn't get it.
#[test]
fn a_held_arrow_goes_on_moving_the_color_pickers_pointer() {
    let (mut pila, bus, _pipewire) = start_with_config("HEADLESS-1:640x480", REPEAT_QUICKLY);
    pila.move_to(100.0, 100.0);
    pila.settle();
    let mut portal = Portal::connect(&bus.address);
    let asked = portal.pick_color("org.example.Paint");
    pila.wait("the color picker", color_pick_open);
    let started = portal.request("waiting", "org.example.Browser", 1);
    pila.wait("the share waiting", |s| s["share_picker"]["waiting"] == 1);
    pila.key_press("Right");
    pila.wait("three steps or more", |s| pointer_at(s).0 >= 130.0);
    pila.key_release("Right");
    // A repeat may have been on its way as the release came.
    std::thread::sleep(Duration::from_millis(60));
    let stopped = pointer_at(&pila.state());
    pila.stays("no more steps", Duration::from_millis(400), |s| {
        pointer_at(s) == stopped
    });
    pila.key_press("Down");
    pila.wait("repeating down", |s| pointer_at(s).1 >= 130.0);
    pila.click("left");
    assert_eq!(asked.join().unwrap().0, 0, "PickColor");
    let selected = wait_picker(&mut pila)["selected"].clone();
    let picked = pointer_at(&pila.state());
    pila.stays("nothing moved", Duration::from_millis(400), |s| {
        pointer_at(s) == picked && s["share_picker"]["selected"] == selected
    });
    pila.key_release("Down");
    pila.key("Escape");
    assert_eq!(answered_with(started), 1);
}

/// Each step a held arrow takes in the color picker asks for a redraw, as
/// the mouse moving it does: on bare metal Pila draws the cursor, which
/// stayed where the press left it while the pointer went on.
#[test]
fn each_step_of_a_held_arrow_in_the_color_picker_redraws() {
    let (mut pila, bus, _pipewire) = start_with_config("HEADLESS-1:640x480", REPEAT_QUICKLY);
    pila.move_to(100.0, 100.0);
    let mut portal = Portal::connect(&bus.address);
    let asked = portal.pick_color("org.example.Paint");
    pila.wait("the color picker", color_pick_open);
    pila.settle();
    // Drawn or found to have nothing new: a redraw asked for either way.
    let redraws = |s: &Value| {
        let output = &s["outputs"][0];
        output["frames"].as_u64().unwrap() + output["idle"].as_u64().unwrap()
    };
    let before = redraws(&pila.state());
    pila.key_press("Right");
    pila.wait("four steps or more", |s| pointer_at(s).0 >= 140.0);
    pila.key_release("Right");
    pila.settle();
    let after = redraws(&pila.state());
    assert!(
        after >= before + 4,
        "{} redraws for four steps or more",
        after - before
    );
    pila.key("Escape");
    assert_eq!(asked.join().unwrap(), (1, None), "cancelled");
}

/// Escape cancels it, and so does locking the screen; while it's on keys
/// reach no app.
#[test]
fn a_share_asked_while_picking_a_color_waits_for_it() {
    let (mut pila, bus, _pipewire) = start();
    let mut portal = Portal::connect(&bus.address);
    let asked = portal.pick_color("org.example.Paint");
    pila.wait("the color picker", color_pick_open);
    let started = portal.request("waiting", "org.example.Browser", 1);
    pila.wait("the share waiting", |s| s["share_picker"]["waiting"] == 1);
    pila.stays(
        "one panel at a time",
        std::time::Duration::from_millis(200),
        |s| s["share_picker"]["shown"] == false,
    );
    // Escape is the color picker's, and then the share picker comes.
    pila.key("Escape");
    assert_eq!(asked.join().unwrap(), (1, None), "color picking cancelled");
    wait_picker(&mut pila);
    assert!(!color_pick_open(&pila.state()));
    pila.key("Escape");
    assert_eq!(answered_with(started), 1);
}

/// The color picked is the one under the pointer, not the one a panel that
/// waited for the picker (a share asked meanwhile) dims it to as it shows.
#[test]
fn a_color_picked_with_a_share_waiting_is_the_one_under_the_pointer() {
    let (mut pila, bus, _pipewire) = start();
    let client = pila.client();
    client.window("colors").size(200, 150).color(BLUE).create();
    let (x, y) = window_center(&mut pila, "colors");
    pila.move_to(x as f64, y as f64);
    pila.settle();
    client.roundtrip();
    let mut portal = Portal::connect(&bus.address);
    let asked = portal.pick_color("org.example.Paint");
    pila.wait("the color picker", color_pick_open);
    let started = portal.request("waiting", "org.example.Browser", 1);
    pila.wait("the share waiting", |s| s["share_picker"]["waiting"] == 1);
    pila.click("left");
    let (response, color) = asked.join().unwrap();
    assert_eq!(response, 0, "PickColor");
    let [_, r, g, b] = BLUE;
    let expected = [r, g, b].map(|c| f64::from(c) / 255.0);
    let (cr, cg, cb) = color.expect("a color");
    for (got, want) in [cr, cg, cb].iter().zip(expected) {
        assert!(
            (got - want).abs() < 0.01,
            "{:?} for {expected:?}",
            (cr, cg, cb)
        );
    }
    wait_picker(&mut pila);
    pila.key("Escape");
    assert_eq!(answered_with(started), 1);
}

#[test]
fn no_color_is_picked_over_the_shortcuts_panel() {
    let (mut pila, bus, _pipewire) = start();
    let mut portal = Portal::connect(&bus.address);
    portal.shortcuts_session("s1", "org.example.Talk");
    let bound = portal.bind_shortcuts("s1", &[("talk", "Push to talk", "CTRL+F12")]);
    pila.wait("the panel", |s| s["app_shortcuts"]["panel"]["text"] == true);
    let asked = portal.pick_color("org.example.Paint");
    // Checked before waiting for the answer: one shown wouldn't answer.
    pila.stays(
        "no color picker",
        std::time::Duration::from_millis(300),
        |s| !color_pick_open(s),
    );
    assert_eq!(asked.join().unwrap(), (1, None), "refused");
    pila.key("Escape");
    assert_eq!(bound.join().unwrap().0, 1);
}

#[test]
fn color_picking_is_cancelled_by_escape_or_the_lock() {
    let (mut pila, bus, _pipewire) = start();
    let client = pila.client();
    client.window("app").size(200, 150).create();
    pila.wait_focus("app");
    let mut portal = Portal::connect(&bus.address);

    let asked = portal.pick_color("org.example.Paint");
    pila.wait("the color picker", color_pick_open);
    pila.key("a");
    pila.key("Escape");
    assert_eq!(asked.join().unwrap(), (1, None), "cancelled");
    client.roundtrip();
    let keys = client
        .lock()
        .events
        .iter()
        .filter(|e| matches!(e, common::client::Ev::Key { .. }))
        .count();
    assert_eq!(keys, 0, "the app got keys");

    let asked = portal.pick_color("org.example.Paint");
    pila.wait("the color picker", color_pick_open);
    let locker = pila.client();
    let lock = locker.lock_session();
    locker.lock_surface(&lock, "HEADLESS-1", [255, 0, 0, 0]);
    locker.wait_logged("lock", "Locked");
    assert_eq!(asked.join().unwrap(), (1, None), "cancelled by the lock");
    assert!(!color_pick_open(&pila.state()));
}

/// An app the portal doesn't name (outside a sandbox: no app id) is named by
/// the window it asks from (`parent_window`, its xdg-foreign handle): its
/// app id, then its desktop entry's name.
#[test]
fn an_app_without_an_app_id_is_named_by_its_window() {
    use wayland_protocols::xdg::foreign::zv2::client::zxdg_exporter_v2::ZxdgExporterV2;
    let (mut pila, bus, _pipewire) = start();
    let client = pila.client();
    let window = client.window("org.example.Browser").size(200, 150).create();
    pila.wait_focus("org.example.Browser");
    let exporter: ZxdgExporterV2 = client.bind("zxdg_exporter_v2", 1);
    let _exported =
        exporter.export_toplevel(&client.surface(window), &client.qh, "exported".into());
    client.flush();
    client.wait_logged("exported", "Handle");
    let event = client.logged("exported").join(" ");
    let handle = event
        .split('"')
        .nth(1)
        .unwrap_or_else(|| panic!("no handle in {event}"))
        .to_string();

    let mut portal = Portal::connect(&bus.address);
    portal.parent_window = format!("wayland:{handle}");
    let started = portal.request("named", "", 1);
    // Its desktop entry's name ("Web Browser"), read on a thread.
    pila.wait("the app named", |s| {
        s["share_picker"]["app"] == "Web Browser"
    });
    pila.key("Escape");
    assert_eq!(started.answer().0, 1);

    // A handle no window was exported as names nothing.
    portal.parent_window = "wayland:nothing-exported-as-this".into();
    let started = portal.request("unnamed", "", 1);
    let picker = wait_picker(&mut pila);
    assert_eq!(picker["app"], Value::Null);
    pila.key("Escape");
    assert_eq!(started.answer().0, 1);
}

/// With more windows than shown, the selected one's row is the one on the
/// accent's veil, scrolled into view.
#[test]
fn the_selected_window_is_highlighted_when_scrolled() {
    let (mut pila, bus, _pipewire) = start_with("HEADLESS-1:1600x1000");
    let client = pila.client();
    for i in 0..12 {
        let name = format!("w{i:02}");
        client.window(&name).size(120, 90).color(BLUE).create();
        pila.wait_focus(&name);
    }
    pila.settle();
    let mut portal = Portal::connect(&bus.address);
    let started = portal.request_sources("scroll", "org.example.Browser", 1, 2);
    wait_picker(&mut pila);
    // To the last window: its row comes into view.
    for _ in 0..11 {
        pila.key("Right");
    }
    let picker = pila.wait("the last selected", |s| s["share_picker"]["selected"] == 11)
        ["share_picker"]
        .clone();
    pila.wait("its text", |s| s["share_picker"]["text"] == true);
    let row_of = |source: u64| {
        let slot = picker["tile_sources"]
            .as_array()
            .unwrap()
            .iter()
            .position(|i| i == source)
            .expect("its row shown");
        rect(&picker["tiles"][slot])
    };
    // At the rows' right end, where neither a preview nor a title is.
    let (x, y, w, h) = row_of(11);
    let (_, other_y, _, _) = row_of(10);
    pila.settle();
    let at = |y: i64| ((x + w - 4) as f64, (y + h / 2) as f64);
    let (selected, other) = (
        pila.pixel(at(y).0, at(y).1),
        pila.pixel(at(other_y).0, at(other_y).1),
    );
    assert_ne!(selected, other, "the selected row on the accent's veil");
    assert!(selected[2] > other[2], "bluer: {selected:?} and {other:?}");
    pila.key("Escape");
    started.answer();
}

/// The wheel moves the picker's selection, a source a notch, within the
/// tab shown and not round it; the window under the pointer doesn't get it.
#[test]
fn the_wheel_moves_the_pickers_selection() {
    let (mut pila, bus, _pipewire) = start();
    let client = pila.client();
    for i in 0..4 {
        let name = format!("w{i}");
        client.window(&name).size(300, 200).color(BLUE).create();
        pila.wait_focus(&name);
    }
    let (x, y) = window_center(&mut pila, "w3");
    pila.move_to(x as f64, y as f64);
    pila.settle();
    client.roundtrip();
    let mut portal = Portal::connect(&bus.address);
    let started = portal.request_sources("wheel", "org.example.Browser", 1, 2);
    wait_picker(&mut pila);
    client.clear_events();
    pila.scroll("wheel", 0.0, 2.0);
    pila.wait("two down", |s| s["share_picker"]["selected"] == 2);
    pila.scroll("wheel", 0.0, 5.0);
    pila.wait("the last, not round", |s| {
        s["share_picker"]["selected"] == 3
    });
    pila.scroll("wheel", 0.0, -1.0);
    pila.wait("one up", |s| s["share_picker"]["selected"] == 2);
    pila.settle();
    client.roundtrip();
    assert!(
        !client
            .events()
            .iter()
            .any(|e| matches!(e, Ev::Axis { .. } | Ev::AxisV120 { .. })),
        "the window under it got the wheel"
    );
    pila.key("Escape");
    started.answer();
}

/// What an app asks to bind is bounded: a long description is cut (the
/// panel draws it on every frame it shows), and too many shortcuts at once,
/// or an id too long, are refused.
#[test]
fn an_apps_shortcuts_are_bounded() {
    let (mut pila, bus, _pipewire) = start();
    let mut portal = Portal::connect(&bus.address);
    portal.shortcuts_session("s1", "org.example.Talk");
    let long = "x".repeat(1 << 20);
    let _bound = portal.bind_shortcuts("s1", &[("talk", long.as_str(), "CTRL+F12")]);
    let state = pila.wait("the panel", |s| s["app_shortcuts"]["panel"]["text"] == true);
    let description = state["app_shortcuts"]["panel"]["rows"][0]["description"]
        .as_str()
        .expect("its description")
        .to_string();
    assert!(
        (1..=200).contains(&description.chars().count()),
        "{} characters",
        description.chars().count()
    );
    pila.key("Escape");

    portal.shortcuts_session("s2", "org.example.Many");
    let ids: Vec<String> = (0..65).map(|i| format!("s{i}")).collect();
    let many: Vec<(&str, &str, &str)> = ids.iter().map(|id| (id.as_str(), "One", "")).collect();
    assert_eq!(portal.bind_shortcuts("s2", &many).join().unwrap().0, 2);

    portal.shortcuts_session("s3", "org.example.Long");
    let id = "i".repeat(1000);
    let bound = portal.bind_shortcuts("s3", &[(id.as_str(), "One", "")]);
    assert_eq!(bound.join().unwrap().0, 2);
}

/// An app holds a bounded number of shortcuts sessions at once: past
/// `app_shortcuts::MAX_SESSIONS` a new one is refused (each may hold its
/// shortcuts, and every key press is matched against them), until one
/// closes; other apps aren't counted with it. Apps with no app id (outside
/// a sandbox) share a larger bound, `MAX_UNNAMED_SESSIONS`: one looping
/// would grow Pila's memory without end.
#[test]
fn an_apps_shortcuts_sessions_are_bounded() {
    let (_pila, bus, _pipewire) = start();
    let mut portal = Portal::connect(&bus.address);
    for i in 0..16 {
        portal.shortcuts_session(&format!("s{i}"), "org.example.Many");
    }
    assert_eq!(portal.try_shortcuts_session("s16", "org.example.Many"), 2);
    portal.shortcuts_session("other", "org.example.Other");
    portal.close("s0");
    portal.shortcuts_session("s17", "org.example.Many");
    for i in 0..64 {
        portal.shortcuts_session(&format!("host{i}"), "");
    }
    assert_eq!(portal.try_shortcuts_session("host64", ""), 2);
    portal.close("host0");
    portal.shortcuts_session("host65", "");
}

/// A session asked for at a path already served (the same app reusing its
/// token) is refused, and the one served stays: neither replaced nor
/// counted twice, nor taken down when the second is refused.
#[test]
fn a_session_at_a_path_already_served_is_refused_and_the_first_stays() {
    let (_pila, bus, _pipewire) = start();
    let mut portal = Portal::connect(&bus.address);
    portal.shortcuts_session("s", "org.example.Dup");
    assert_eq!(portal.try_shortcuts_session("s", "org.example.Dup"), 2);
    for i in 1..16 {
        portal.shortcuts_session(&format!("s{i}"), "org.example.Dup");
    }
    // At the bound: refused, and "s" still served (closing it frees a place).
    assert_eq!(portal.try_shortcuts_session("s", "org.example.Dup"), 2);
    portal.close("s");
    portal.shortcuts_session("s16", "org.example.Dup");
    assert_eq!(portal.try_screencast_session("cast", "org.example.Dup"), 0);
    assert_eq!(portal.try_screencast_session("cast", "org.example.Dup"), 2);
    portal.close("cast");
}

/// An app holds a bounded number of screencast sessions at once, as of
/// shortcuts sessions: past 16 a new one is refused until one closes; apps
/// with no app id share 64.
#[test]
fn an_apps_screencast_sessions_are_bounded() {
    let (_pila, bus, _pipewire) = start();
    let mut portal = Portal::connect(&bus.address);
    for i in 0..16 {
        assert_eq!(
            portal.try_screencast_session(&format!("c{i}"), "org.example.Many"),
            0
        );
    }
    assert_eq!(portal.try_screencast_session("c16", "org.example.Many"), 2);
    assert_eq!(
        portal.try_screencast_session("other", "org.example.Other"),
        0
    );
    portal.close("c0");
    assert_eq!(portal.try_screencast_session("c17", "org.example.Many"), 0);
    for i in 0..64 {
        assert_eq!(portal.try_screencast_session(&format!("host{i}"), ""), 0);
    }
    assert_eq!(portal.try_screencast_session("host64", ""), 2);
    portal.close("host0");
    assert_eq!(portal.try_screencast_session("host65", ""), 0);
}

/// The next shortcut signal within the timeout.
/// The shortcuts panel once its text is drawn and Save takes input
/// (`ALLOW_DELAY` after it's seen).
fn wait_shortcuts_panel(pila: &mut TestPila) -> Value {
    pila.wait("the panel, Save taking input", |s| {
        s["app_shortcuts"]["panel"]["text"] == true && s["app_shortcuts"]["panel"]["armed"] == true
    })
}

/// A panel that pops up while the user is typing mustn't take an Enter
/// meant for the app as a Save, which gives the app keys that work in
/// every window: Save does nothing for a moment after the panel shows, by
/// key or click, as the capture prompt's Allow; Cancel works at once.
#[test]
fn save_waits_a_moment_after_the_shortcuts_panel_shows() {
    let (mut pila, bus, _pipewire) = start();
    let mut portal = Portal::connect(&bus.address);
    portal.shortcuts_session("early", "org.example.Talk");
    let bound = portal.bind_shortcuts("early", &[("talk", "Push to talk", "CTRL+F12")]);
    let state = pila.wait("the panel drawn, Save not taking input yet", |s| {
        s["app_shortcuts"]["panel"]["text"] == true
    });
    assert_eq!(state["app_shortcuts"]["panel"]["armed"], false);
    let save = &state["app_shortcuts"]["panel"]["save"];
    let (x, y, w, h) = rect(save);
    pila.key("Return");
    pila.click_at((x + w / 2) as f64, (y + h / 2) as f64);
    pila.stays("still asking", std::time::Duration::from_millis(100), |s| {
        !s["app_shortcuts"]["panel"].is_null()
    });
    wait_shortcuts_panel(&mut pila);
    pila.key("Return");
    assert_eq!(bound.join().unwrap().0, 0, "saved");
}

fn next_signal(signals: &std::sync::mpsc::Receiver<(String, String, String)>) -> (String, String) {
    let (signal, _, id) = signals
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("a shortcut's signal");
    (signal, id)
}

/// An app binds a shortcut: the panel asks, with the keys it would like;
/// saved, its press goes to the app's session (Activated, then Deactivated
/// at its release) and to no window; a session of the same app later binds
/// it at once, as confirmed, and the store keeps it.
#[test]
fn an_apps_global_shortcut_is_confirmed_then_sent_to_it() {
    let (mut pila, bus, _pipewire) = start();
    let client = pila.client();
    client.window("editor").size(200, 150).create();
    pila.wait_focus("editor");
    pila.settle();
    client.roundtrip();
    let mut portal = Portal::connect(&bus.address);
    let signals = portal.shortcut_signals();
    portal.shortcuts_session("s1", "org.example.Talk");
    let bound = portal.bind_shortcuts("s1", &[("talk", "Push to talk", "CTRL+F12")]);
    let state = wait_shortcuts_panel(&mut pila);
    let panel = &state["app_shortcuts"]["panel"];
    assert_eq!(panel["app"], "org.example.Talk");
    assert_eq!(panel["rows"][0]["keys"], "Ctrl+F12");
    pila.key("Return");
    let (response, shortcuts) = bound.join().unwrap();
    assert_eq!(response, 0, "BindShortcuts");
    assert_eq!(shortcuts, [("talk".to_string(), "Ctrl+F12".to_string())]);

    pila.combo("Ctrl+F12");
    assert_eq!(next_signal(&signals), ("Activated".into(), "talk".into()));
    assert_eq!(next_signal(&signals), ("Deactivated".into(), "talk".into()));
    client.roundtrip();
    let keys = client
        .lock()
        .events
        .iter()
        .filter(|e| matches!(e, common::client::Ev::Key { key: 88, .. }))
        .count();
    assert_eq!(keys, 0, "F12 reached the window");
    assert_eq!(
        portal.list_shortcuts("s1"),
        [("talk".to_string(), "Ctrl+F12".to_string())]
    );

    // Remembered: on disk, and bound at once next time.
    let stored = pila.wait_file("state/pila/app-shortcuts.json");
    assert!(
        stored.contains("org.example.Talk") && stored.contains("CTRL+F12"),
        "{stored}"
    );
    portal.close("s1");
    pila.wait("the session gone", |s| {
        s["app_shortcuts"]["sessions"]
            .as_array()
            .unwrap()
            .is_empty()
    });
    portal.shortcuts_session("s2", "org.example.Talk");
    let (response, shortcuts) = portal
        .bind_shortcuts("s2", &[("talk", "Push to talk", "CTRL+F11")])
        .join()
        .unwrap();
    assert_eq!(response, 0);
    assert_eq!(
        shortcuts,
        [("talk".to_string(), "Ctrl+F12".to_string())],
        "as confirmed"
    );
    assert!(
        pila.state()["app_shortcuts"]["panel"].is_null(),
        "not asked again"
    );
}

/// Releasing every held key (nested focus lost: `release_all_keys`) sends
/// `Deactivated` for a portal global shortcut that was held, instead of
/// leaving it stuck active.
#[test]
fn releasing_all_keys_deactivates_a_held_app_shortcut() {
    let (mut pila, bus, _pipewire) = start();
    let mut portal = Portal::connect(&bus.address);
    let signals = portal.shortcut_signals();
    portal.shortcuts_session("s1", "org.example.Talk");
    let bound = portal.bind_shortcuts("s1", &[("talk", "Push to talk", "CTRL+F12")]);
    wait_shortcuts_panel(&mut pila);
    pila.key("Return");
    assert_eq!(bound.join().unwrap().0, 0);

    pila.key_press("Ctrl");
    pila.key_press("F12");
    assert_eq!(next_signal(&signals), ("Activated".into(), "talk".into()));
    pila.request(json!({ "cmd": "release_keys" }));
    assert_eq!(next_signal(&signals), ("Deactivated".into(), "talk".into()));
}

/// `app-shortcuts.json` is a file anything may have written: a remembered
/// key no app could be given (a plain letter) isn't bound, and the app is
/// asked again.
#[test]
fn a_remembered_key_no_app_could_get_isnt_bound() {
    a_remembered_key_isnt_bound("a");
}

/// Nor is one whose name has a NUL in it (a JSON `\u0000`), which xkbcommon
/// can't look up: it crashed Pila (found by the `app_shortcuts` fuzz target).
#[test]
fn a_remembered_key_with_a_nul_in_its_name_isnt_bound() {
    a_remembered_key_isnt_bound("CTRL+F12\\u0000");
}

/// `stored` (JSON string contents) remembered for the app's shortcut: not
/// bound, the app asked again.
fn a_remembered_key_isnt_bound(stored: &str) {
    let state = std::env::temp_dir().join(format!("pila-shortcuts-state-{}", rand_suffix()));
    std::fs::create_dir_all(state.join("pila")).unwrap();
    std::fs::write(
        state.join("pila/app-shortcuts.json"),
        format!(r#"{{"apps": {{"org.example.Talk": {{"talk": "{stored}"}}}}}}"#),
    )
    .unwrap();
    let (mut pila, bus, _pipewire) = start_with_env(
        "HEADLESS-1:640x480",
        vec![("XDG_STATE_HOME".into(), state.display().to_string())],
    );
    let mut portal = Portal::connect(&bus.address);
    portal.shortcuts_session("s1", "org.example.Talk");
    let bound = portal.bind_shortcuts("s1", &[("talk", "Push to talk", "CTRL+F12")]);
    // Checked before waiting for the answer: a panel shown wouldn't answer.
    let state_now = pila.wait("the panel, or the keys bound", |s| {
        !s["app_shortcuts"]["panel"].is_null()
            || s["app_shortcuts"]["sessions"].as_array().is_some_and(|a| {
                a.iter()
                    .any(|s| !s["shortcuts"].as_array().unwrap().is_empty())
            })
    });
    assert!(
        !state_now["app_shortcuts"]["panel"].is_null(),
        "bound without asking: {}",
        state_now["app_shortcuts"]
    );
    let panel = &state_now["app_shortcuts"]["panel"];
    assert_ne!(panel["rows"][0]["keys"], stored);
    pila.key("Escape");
    assert_eq!(bound.join().unwrap().0, 1);
    let _ = std::fs::remove_dir_all(&state);
}

/// In the panel: keys Pila binds aren't offered (the row starts unset) nor
/// taken, typing isn't a shortcut, the keys pressed become the selected
/// row's, Backspace clears it; Escape binds nothing.
#[test]
fn the_shortcuts_panel_takes_the_keys_pressed() {
    let (mut pila, bus, _pipewire) = start();
    let mut portal = Portal::connect(&bus.address);
    portal.shortcuts_session("s3", "org.example.Rec");
    // Super+Return is Pila's (the terminal).
    let bound = portal.bind_shortcuts(
        "s3",
        &[
            ("start", "Start recording", "LOGO+Return"),
            ("stop", "Stop recording", ""),
        ],
    );
    let state = pila.wait("the panel", |s| !s["app_shortcuts"]["panel"].is_null());
    let rows = |s: &Value| s["app_shortcuts"]["panel"]["rows"].clone();
    assert_eq!(
        rows(&state)[0]["keys"],
        Value::Null,
        "Pila's keys, not offered"
    );
    assert_eq!(rows(&state)[1]["keys"], Value::Null);

    pila.combo("Super+Return");
    let state = pila.wait("refused", |s| {
        !s["app_shortcuts"]["panel"]["refused"].is_null()
    });
    assert_eq!(
        rows(&state)[0]["keys"],
        Value::Null,
        "Pila's keys, not taken"
    );
    pila.key("a");
    pila.combo("Ctrl+Alt+r");
    let state = pila.wait("taken", |s| rows(s)[0]["keys"] == "Ctrl+Alt+R");
    assert_eq!(state["app_shortcuts"]["panel"]["refused"], Value::Null);
    pila.key("Down");
    pila.key("F9");
    pila.wait("the second's", |s| rows(s)[1]["keys"] == "F9");
    pila.key("BackSpace");
    pila.wait("cleared", |s| rows(s)[1]["keys"] == Value::Null);
    pila.key("Escape");
    let (response, _) = bound.join().unwrap();
    assert_eq!(response, 1, "cancelled");
    assert!(pila.state()["app_shortcuts"]["sessions"][0]["shortcuts"]
        .as_array()
        .unwrap()
        .is_empty());
}

/// An app can't confirm its own shortcuts with a virtual keyboard, nor pick
/// their keys: the panel takes its keys and does nothing with them.
#[test]
fn a_virtual_keyboard_cant_answer_the_shortcuts_panel() {
    use common::protocols::{keymap_of, virtual_keyboard};
    let (mut pila, bus, _pipewire) = start();
    let client = pila.client();
    client.window("app").create();
    pila.wait_focus("app");
    let mut portal = Portal::connect(&bus.address);
    portal.shortcuts_session("typed", "org.example.Rec");
    let bound = portal.bind_shortcuts("typed", &[("start", "Start recording", "")]);
    pila.wait("the panel", |s| !s["app_shortcuts"]["panel"].is_null());
    let keyboard = virtual_keyboard(&client, &keymap_of(&client));
    // F9 (67), then Enter (28).
    for (time, key, state) in [(1, 67, 1), (2, 67, 0), (3, 28, 1), (4, 28, 0)] {
        keyboard.key(time, key, state);
    }
    client.flush();
    pila.stays("still asking", std::time::Duration::from_millis(300), |s| {
        !s["app_shortcuts"]["panel"].is_null()
            && s["app_shortcuts"]["panel"]["rows"][0]["keys"].is_null()
    });
    pila.key("Escape");
    assert_eq!(bound.join().unwrap().0, 1, "cancelled");
}

/// Bind `shortcuts` for `app` in session `name` and save them as offered.
fn bind_saved(
    pila: &mut TestPila,
    portal: &mut Portal,
    name: &str,
    app: &str,
    shortcuts: &[(&str, &str, &str)],
) -> Vec<(String, String)> {
    portal.shortcuts_session(name, app);
    let bound = portal.bind_shortcuts(name, shortcuts);
    wait_shortcuts_panel(pila);
    pila.key("Return");
    let (response, bound) = bound.join().unwrap();
    assert_eq!(response, 0, "saved");
    bound
}

/// `ConfigureShortcuts`: the panel again, with the keys bound; saved, the
/// new keys are the app's (`ShortcutsChanged`) and work. Cancelled, or for
/// a session with nothing bound, nothing changes.
#[test]
fn configuring_shortcuts_again_sends_the_keys_changed() {
    let (mut pila, bus, _pipewire) = start();
    let mut portal = Portal::connect(&bus.address);
    let signals = portal.shortcut_signals();
    bind_saved(
        &mut pila,
        &mut portal,
        "s1",
        "org.example.Talk",
        &[("talk", "Push to talk", "CTRL+F12")],
    );

    portal.configure_shortcuts("s1");
    let state = wait_shortcuts_panel(&mut pila);
    assert_eq!(
        state["app_shortcuts"]["panel"]["rows"][0]["keys"],
        "Ctrl+F12"
    );
    pila.key("Escape");
    pila.wait("closed", |s| s["app_shortcuts"]["panel"].is_null());

    portal.configure_shortcuts("s1");
    wait_shortcuts_panel(&mut pila);
    pila.key("F9");
    pila.wait("taken", |s| {
        s["app_shortcuts"]["panel"]["rows"][0]["keys"] == "F9"
    });
    pila.key("Return");
    assert_eq!(
        next_signal(&signals),
        ("ShortcutsChanged".into(), "talk=F9".into()),
        "only the save sent it"
    );
    pila.key("F9");
    assert_eq!(next_signal(&signals), ("Activated".into(), "talk".into()));
    assert_eq!(next_signal(&signals), ("Deactivated".into(), "talk".into()));
    assert_eq!(
        portal.list_shortcuts("s1"),
        [("talk".to_string(), "F9".to_string())]
    );

    portal.shortcuts_session("empty", "org.example.Other");
    portal.configure_shortcuts("empty");
    portal.configure_shortcuts("nosuchsession");
    pila.stays("no panel", Duration::from_millis(200), |s| {
        s["app_shortcuts"]["panel"].is_null()
    });
}

/// The session closed while its panel asks takes the panel away, its
/// answer a cancel; binding for a session that was never made fails.
#[test]
fn closing_a_shortcuts_session_takes_its_panel_away() {
    let (mut pila, bus, _pipewire) = start();
    let mut portal = Portal::connect(&bus.address);
    portal.shortcuts_session("s1", "org.example.Talk");
    let bound = portal.bind_shortcuts("s1", &[("talk", "Push to talk", "CTRL+F12")]);
    wait_shortcuts_panel(&mut pila);
    portal.close("s1");
    pila.wait("the panel gone", |s| s["app_shortcuts"]["panel"].is_null());
    assert_eq!(bound.join().unwrap().0, 1, "cancelled");

    let bound = portal.bind_shortcuts("nevermade", &[("talk", "Push to talk", "CTRL+F12")]);
    assert_eq!(bound.join().unwrap().0, 2, "failed");
    assert!(pila.state()["app_shortcuts"]["panel"].is_null());
}

/// A session lists the keys its app confirmed before, though it hasn't
/// bound them yet; one of an app never confirmed lists nothing.
#[test]
fn listing_shortcuts_before_binding_gives_the_remembered_keys() {
    let state = std::env::temp_dir().join(format!("pila-shortcuts-state-{}", rand_suffix()));
    std::fs::create_dir_all(state.join("pila")).unwrap();
    std::fs::write(
        state.join("pila/app-shortcuts.json"),
        r#"{"apps": {"org.example.Talk": {"talk": "CTRL+F12"}}}"#,
    )
    .unwrap();
    let (mut pila, bus, _pipewire) = start_with_env(
        "HEADLESS-1:640x480",
        vec![("XDG_STATE_HOME".into(), state.display().to_string())],
    );
    pila.wait("the store read", |s| s["app_shortcuts"]["loaded"] == true);
    let mut portal = Portal::connect(&bus.address);
    portal.shortcuts_session("s1", "org.example.Talk");
    assert_eq!(
        portal.list_shortcuts("s1"),
        [("talk".to_string(), "Ctrl+F12".to_string())]
    );
    portal.shortcuts_session("s2", "org.example.New");
    assert!(portal.list_shortcuts("s2").is_empty());
    let _ = std::fs::remove_dir_all(&state);
}

/// Keys another app's session has bound are refused in the panel, naming
/// that app; keys given to a second row leave the first.
#[test]
fn keys_another_app_has_are_refused_and_keys_move_between_rows() {
    let (mut pila, bus, _pipewire) = start();
    let mut portal = Portal::connect(&bus.address);
    bind_saved(
        &mut pila,
        &mut portal,
        "talk",
        "org.example.Talk",
        &[("talk", "Push to talk", "CTRL+F12")],
    );
    portal.shortcuts_session("rec", "org.example.Rec");
    let bound = portal.bind_shortcuts(
        "rec",
        &[("start", "Start", "CTRL+F12"), ("stop", "Stop", "")],
    );
    let state = wait_shortcuts_panel(&mut pila);
    let rows = |s: &Value| s["app_shortcuts"]["panel"]["rows"].clone();
    assert_eq!(
        rows(&state)[0]["keys"],
        Value::Null,
        "another app's, not offered"
    );
    pila.combo("Ctrl+F12");
    let state = pila.wait("refused", |s| {
        !s["app_shortcuts"]["panel"]["refused"].is_null()
    });
    let refused = state["app_shortcuts"]["panel"]["refused"].as_str().unwrap();
    assert!(refused.contains("org.example.Talk"), "{refused}");
    assert_eq!(rows(&state)[0]["keys"], Value::Null);

    pila.key("F9");
    pila.wait("the first's", |s| rows(s)[0]["keys"] == "F9");
    pila.key("Up");
    pila.wait("the second selected (Up wraps)", |s| {
        s["app_shortcuts"]["panel"]["selected"] == 1
    });
    pila.key("F9");
    let state = pila.wait("moved", |s| rows(s)[1]["keys"] == "F9");
    assert_eq!(
        rows(&state)[0]["keys"],
        Value::Null,
        "the first gave them up"
    );
    pila.key("Tab");
    pila.wait("Tab goes to the next, wrapping", |s| {
        s["app_shortcuts"]["panel"]["selected"] == 0
    });
    pila.key("Escape");
    assert_eq!(bound.join().unwrap().0, 1);
}

/// Two of an app's shortcuts that prefer the same keys: the first gets
/// them, the second is left for the user to set.
#[test]
fn two_shortcuts_preferring_the_same_keys_dont_both_get_them() {
    let (mut pila, bus, _pipewire) = start();
    let mut portal = Portal::connect(&bus.address);
    portal.shortcuts_session("s1", "org.example.Rec");
    let bound = portal.bind_shortcuts(
        "s1",
        &[("start", "Start", "CTRL+F12"), ("stop", "Stop", "CTRL+F12")],
    );
    let state = wait_shortcuts_panel(&mut pila);
    let rows = &state["app_shortcuts"]["panel"]["rows"];
    assert_eq!(rows[0]["keys"], "Ctrl+F12");
    assert_eq!(rows[1]["keys"], Value::Null, "the first has them");
    pila.key("Escape");
    assert_eq!(bound.join().unwrap().0, 1);
}

/// While an app's panel offers some keys, another app that had them
/// confirmed before binds them: saved, the panel's row goes without.
#[test]
fn keys_bound_while_the_panel_asks_arent_bound_twice() {
    let (mut pila, bus, _pipewire) = start();
    let mut portal = Portal::connect(&bus.address);
    let talk = [("talk", "Push to talk", "CTRL+F12")];
    bind_saved(&mut pila, &mut portal, "talk", "org.example.Talk", &talk);
    portal.close("talk");

    portal.shortcuts_session("rec", "org.example.Rec");
    let bound = portal.bind_shortcuts("rec", &[("start", "Start", "CTRL+F12")]);
    let state = wait_shortcuts_panel(&mut pila);
    assert_eq!(
        state["app_shortcuts"]["panel"]["rows"][0]["keys"],
        "Ctrl+F12"
    );
    portal.shortcuts_session("again", "org.example.Talk");
    let again = portal.bind_shortcuts("again", &talk);
    assert_eq!(
        again.join().unwrap(),
        (0, vec![("talk".to_string(), "Ctrl+F12".to_string())]),
        "bound as before, with no panel"
    );
    pila.key("Return");
    let (response, _) = bound.join().unwrap();
    assert_eq!(response, 0, "saved");
    let keys = portal.list_shortcuts("rec");
    assert_ne!(keys[0].1, "Ctrl+F12", "Talk has them");
}

/// With the pointer: a row clicked is selected, Cancel binds nothing, Save
/// once armed binds; a click elsewhere in or out of the panel does nothing.
#[test]
fn the_shortcuts_panel_answers_clicks() {
    let (mut pila, bus, _pipewire) = start();
    let mut portal = Portal::connect(&bus.address);
    portal.shortcuts_session("s1", "org.example.Rec");
    let shortcuts = [("start", "Start", "CTRL+F11"), ("stop", "Stop", "CTRL+F12")];
    let bound = portal.bind_shortcuts("s1", &shortcuts);
    let state = wait_shortcuts_panel(&mut pila);
    let panel = &state["app_shortcuts"]["panel"];
    let middle = |r: &Value| {
        let (x, y, w, h) = rect(r);
        ((x + w / 2) as f64, (y + h / 2) as f64)
    };
    let (x, y) = middle(&panel["row_rects"][1]);
    pila.click_at(x, y);
    pila.wait("the second row", |s| {
        s["app_shortcuts"]["panel"]["selected"] == 1
    });
    let (px, py, _, _) = rect(&panel["panel"]);
    pila.click_at((px + 2) as f64, (py + 2) as f64);
    pila.click_at(2.0, 2.0);
    pila.stays("still asking", Duration::from_millis(100), |s| {
        !s["app_shortcuts"]["panel"].is_null()
    });
    let (x, y) = middle(&panel["cancel"]);
    pila.click_at(x, y);
    assert_eq!(bound.join().unwrap().0, 1, "cancelled");

    let bound = portal.bind_shortcuts("s1", &shortcuts);
    let state = wait_shortcuts_panel(&mut pila);
    let (x, y) = middle(&state["app_shortcuts"]["panel"]["save"]);
    pila.click_at(x, y);
    let (response, bound) = bound.join().unwrap();
    assert_eq!(response, 0, "saved");
    assert_eq!(bound.len(), 2);
}

/// An app with no app id is known by the window it binds from: the panel
/// and the store name it by that window's app id.
#[test]
fn an_app_without_an_app_id_is_known_by_its_window() {
    use wayland_protocols::xdg::foreign::zv2::client::zxdg_exporter_v2::ZxdgExporterV2;
    let (mut pila, bus, _pipewire) = start();
    let client = pila.client();
    let window = client.window("org.example.Browser").size(200, 150).create();
    pila.wait_focus("org.example.Browser");
    let exporter: ZxdgExporterV2 = client.bind("zxdg_exporter_v2", 1);
    let _exported =
        exporter.export_toplevel(&client.surface(window), &client.qh, "exported".into());
    client.flush();
    client.wait_logged("exported", "Handle");
    let event = client.logged("exported").join(" ");
    let handle = event.split('"').nth(1).unwrap().to_string();
    let mut portal = Portal::connect(&bus.address);
    portal.parent_window = format!("wayland:{handle}");
    portal.shortcuts_session("s1", "");
    let bound = portal.bind_shortcuts("s1", &[("talk", "Push to talk", "CTRL+F12")]);
    let state = wait_shortcuts_panel(&mut pila);
    assert_eq!(
        state["app_shortcuts"]["panel"]["app"],
        "org.example.Browser"
    );
    pila.key("Return");
    assert_eq!(bound.join().unwrap().0, 0);
    let stored = pila.wait_file("state/pila/app-shortcuts.json");
    assert!(stored.contains("org.example.Browser"), "{stored}");
}

/// The portal answers as soon as it owns its name, before PipeWire is
/// ready: a shortcut's signals go out then too. Its connection was only
/// kept once PipeWire had been loaded, and they were lost until then (6 s
/// once under load); a PipeWire that never answers stands in for that (its
/// client config a FIFO no one writes: reading it waits forever).
#[test]
fn shortcuts_signal_their_app_while_pipewire_is_slow_to_load() {
    let config = std::env::temp_dir().join(format!(
        "pila-pw-config-{}-{}",
        std::process::id(),
        rand_suffix()
    ));
    let _ = std::fs::remove_dir_all(&config);
    std::fs::create_dir_all(&config).unwrap();
    let made = std::process::Command::new("mkfifo")
        .arg(config.join("client.conf"))
        .status()
        .unwrap();
    assert!(made.success());
    let (mut pila, bus, _pipewire) = start_with_env(
        "HEADLESS-1:640x480",
        vec![("PIPEWIRE_CONFIG_DIR".into(), config.display().to_string())],
    );
    let mut portal = Portal::connect(&bus.address);
    let signals = portal.shortcut_signals();
    bind_saved(
        &mut pila,
        &mut portal,
        "s1",
        "org.example.Talk",
        &[("talk", "Push to talk", "CTRL+F12")],
    );
    pila.combo("Ctrl+F12");
    assert_eq!(next_signal(&signals), ("Activated".into(), "talk".into()));
    assert_eq!(next_signal(&signals), ("Deactivated".into(), "talk".into()));
    let _ = std::fs::remove_dir_all(&config);
}

/// A bound shortcut does nothing while the screen is locked.
#[test]
fn an_apps_global_shortcut_waits_while_locked() {
    let (mut pila, bus, _pipewire) = start();
    let mut portal = Portal::connect(&bus.address);
    let signals = portal.shortcut_signals();
    portal.shortcuts_session("s4", "org.example.Talk");
    let bound = portal.bind_shortcuts("s4", &[("talk", "Push to talk", "CTRL+F12")]);
    wait_shortcuts_panel(&mut pila);
    pila.key("Return");
    assert_eq!(bound.join().unwrap().0, 0);
    let locker = pila.client();
    let lock = locker.lock_session();
    locker.lock_surface(&lock, "HEADLESS-1", [255, 0, 0, 0]);
    locker.wait_logged("lock", "Locked");
    pila.combo("Ctrl+F12");
    assert!(
        signals
            .recv_timeout(std::time::Duration::from_millis(300))
            .is_err(),
        "a shortcut sent while locked"
    );
}

/// The picker's index of its Region.
fn region_index(picker: &Value) -> usize {
    picker["kinds"]
        .as_array()
        .unwrap()
        .iter()
        .position(|kind| kind == "region")
        .unwrap_or_else(|| panic!("no region offered: {picker}"))
}

/// Pick Region in the picker shown: the panel hides for a drag.
fn pick_region(pila: &mut TestPila) {
    let picker = wait_picker(pila);
    let index = region_index(&picker);
    let (x, y) = tile_of(&picker, index);
    pila.click_at(x, y);
    pila.wait("Region selected", |s| {
        s["share_picker"]["selected"] == index
    });
    pila.key("Return");
    pila.wait("selecting a region", |s| {
        s["share_picker"]["region"]["selecting"] == true
            && s["share_picker"]["region"]["text"] == true
    });
}

/// Drag the left button from `from` to `to`, and let go.
fn drag(pila: &mut TestPila, from: (f64, f64), to: (f64, f64)) {
    pila.move_to(from.0, from.1);
    pila.press("left");
    pila.move_to(to.0, to.1);
    pila.release("left");
}

#[test]
fn a_region_dragged_is_shared_at_its_size() {
    let (mut pila, bus, pipewire) = start();
    let client = pila.client();
    client.window("shared").size(200, 150).color(BLUE).create();
    let (x, y) = window_center(&mut pila, "shared");
    pila.settle();
    let expected = pila.pixel(x as f64, y as f64);
    let mut portal = Portal::connect(&bus.address);

    let started = portal.request("region", "org.example.Browser", 1);
    let picker = wait_picker(&mut pila);
    assert_eq!(
        picker["kinds"],
        serde_json::json!(["output", "region"]),
        "a region after the outputs"
    );
    pick_region(&mut pila);

    // Escape goes back to the panel, and Region again to the drag.
    pila.key("Escape");
    pila.wait("back to the panel", |s| {
        s["share_picker"]["shown"] == true && s["share_picker"]["region"]["selecting"] == false
    });
    assert!(!started.answered(), "still asking");
    pila.key("Return");
    pila.wait("selecting again", |s| {
        s["share_picker"]["region"]["selecting"] == true
    });

    // A click alone selects nothing.
    pila.click_at(50.0, 50.0);
    pila.settle();
    assert!(!started.answered(), "a click shares nothing");

    // Dragged up and to the left, as well as down and to the right.
    let (left, top) = (x as f64 - 150.0, y as f64 - 100.0);
    pila.move_to(left + 300.0, top + 200.0);
    pila.press("left");
    pila.move_to(left, top);
    let region = pila.wait("the rectangle dragged", |s| {
        s["share_picker"]["region"]["size"] == serde_json::json!([300, 200])
    })["share_picker"]["region"]
        .clone();
    assert_eq!(
        common::rect(&region["rect"]),
        (left as i64, top as i64, 300, 200)
    );
    pila.release("left");
    let (response, streams) = started.answer_streams();
    assert_eq!(response, 0, "Start");
    let (node, properties) = &streams[0];
    assert_eq!(
        described(properties),
        (1, (300, 200), true),
        "a monitor's stream of the region's size, where it is"
    );
    let consumer = pipewire.consume(*node);
    let frame = consumer.wait_frame("of the region", |f| (f.width, f.height) == (300, 200));
    assert_eq!(frame.rgba(150, 100), expected, "the window in its middle");
    assert_eq!(
        pila.state()["share_picker"]["shown"],
        false,
        "the picker's gone"
    );
}

/// Whether the region's rectangle in `state` is `rect`.
fn region_is(state: &Value, rect: (i64, i64, i64, i64)) -> bool {
    !state["share_picker"]["region"]["rect"].is_null()
        && common::rect(&state["share_picker"]["region"]["rect"]) == rect
}

/// A region from the keyboard alone: the first arrow makes a rectangle in
/// the middle of the output under the pointer, half its size; the arrows
/// move it 10 pixels (Ctrl: one), Shift+arrows resize it (never under 4
/// pixels), all kept on its output; Enter takes it.
#[test]
fn a_region_is_selected_from_the_keyboard() {
    let (mut pila, bus, _pipewire) = start();
    let client = pila.client();
    client.window("taken").size(200, 150).color(GREEN).create();
    window_center(&mut pila, "taken");
    pila.move_to(100.0, 100.0);
    pila.settle();
    let mut portal = Portal::connect(&bus.address);
    let asked = portal.screenshot("org.example.Browser", true, true);
    pick_region(&mut pila);
    pila.key("Right");
    pila.wait("a rectangle", |s| region_is(s, (160, 120, 320, 240)));
    pila.key("Right");
    pila.combo("Ctrl+Down");
    pila.combo("Shift+Left");
    pila.combo("Shift+Ctrl+Up");
    pila.wait("moved and resized", |s| region_is(s, (170, 121, 310, 239)));
    // Kept on its output, and never too small.
    for _ in 0..40 {
        pila.key("Left");
        pila.combo("Shift+Up");
    }
    pila.wait("at the left edge, as short as it gets", |s| {
        region_is(s, (0, 121, 310, 4))
    });
    for _ in 0..40 {
        pila.combo("Shift+Right");
        pila.key("Down");
    }
    pila.wait("at the bottom, as wide as the output", |s| {
        region_is(s, (0, 476, 640, 4))
    });
    for _ in 0..10 {
        pila.key("Up");
        pila.combo("Shift+Down");
    }
    let rect = pila.wait("taller", |s| region_is(s, (0, 376, 640, 104)));
    assert_eq!(rect["share_picker"]["region"]["guide_output"], "HEADLESS-1");
    pila.key("Return");
    let (response, uri) = asked.join().unwrap();
    assert_eq!(response, 0, "Screenshot");
    let png = screenshot_png(&uri.expect("its URI"));
    assert_eq!(png.0, (640, 104), "the region's size");
}

/// Shift and an arrow held resize the region at the keyboard's repeat
/// delay and rate, until the arrow is released.
#[test]
fn a_held_arrow_goes_on_resizing_the_region() {
    let (mut pila, bus, _pipewire) = start_with_config("HEADLESS-1:640x480", REPEAT_QUICKLY);
    pila.move_to(100.0, 100.0);
    let mut portal = Portal::connect(&bus.address);
    let asked = portal.screenshot("org.example.Browser", true, true);
    pick_region(&mut pila);
    pila.key("Right");
    pila.wait("a rectangle", |s| region_is(s, (160, 120, 320, 240)));
    pila.key_press("Shift");
    pila.key_press("Right");
    let width = |s: &Value| common::rect(&s["share_picker"]["region"]["rect"]).2;
    pila.wait("three steps wider or more", |s| width(s) >= 350);
    pila.key_release("Right");
    std::thread::sleep(Duration::from_millis(60));
    let stopped = width(&pila.state());
    pila.stays("no more steps", Duration::from_millis(400), |s| {
        width(s) == stopped
    });
    pila.key_release("Shift");
    pila.key("Return");
    let (response, uri) = asked.join().unwrap();
    assert_eq!(response, 0, "Screenshot");
    let png = screenshot_png(&uri.expect("its URI"));
    assert_eq!(png.0, (stopped as u32, 240), "the region's size");
}

/// A held arrow's steps follow the modifiers held at each, as a key's
/// repeat does in an app: Shift let go of, the region moves on instead of
/// growing; pressed again, it grows again.
#[test]
fn a_held_arrow_follows_the_modifiers_held_at_each_step() {
    let (mut pila, bus, _pipewire) = start_with_config("HEADLESS-1:640x480", REPEAT_QUICKLY);
    pila.move_to(100.0, 100.0);
    let mut portal = Portal::connect(&bus.address);
    let asked = portal.screenshot("org.example.Browser", true, true);
    pick_region(&mut pila);
    pila.key("Right");
    pila.wait("a rectangle", |s| region_is(s, (160, 120, 320, 240)));
    let rect = |s: &Value| common::rect(&s["share_picker"]["region"]["rect"]);
    pila.key_press("Shift");
    pila.key_press("Right");
    pila.wait("wider", |s| rect(s).2 >= 340);
    pila.key_release("Shift");
    let state = pila.state();
    let (x, width) = (rect(&state).0, rect(&state).2);
    pila.wait("moving on, as wide", |s| {
        rect(s).0 >= x + 20 && rect(s).2 <= width + 10
    });
    let state = pila.state();
    let width = rect(&state).2;
    pila.key_press("Shift");
    pila.wait("wider again", |s| rect(s).2 >= width + 20);
    pila.key_release("Right");
    pila.key_release("Shift");
    // Escape goes back to the picker, and there it cancels.
    pila.key("Escape");
    pila.wait("back to the picker", |s| {
        s["share_picker"]["shown"] == true && s["share_picker"]["region"]["selecting"] == false
    });
    pila.key("Escape");
    assert_eq!(asked.join().unwrap().0, 1, "cancelled");
}

/// A rectangle the arrows made keeps the guide on its output, wherever the
/// pointer goes; a drag of the mouse replaces it.
#[test]
fn a_region_from_the_keyboard_keeps_the_guide_on_its_output() {
    let (mut pila, bus, _pipewire) = start_with("A:640x480,B:800x600");
    pila.move_to(900.0, 300.0);
    let mut portal = Portal::connect(&bus.address);
    let asked = portal.screenshot("org.example.Browser", true, true);
    pick_region(&mut pila);
    pila.key("Down");
    pila.wait("a rectangle on B", |s| region_is(s, (840, 150, 400, 300)));
    pila.move_to(100.0, 100.0);
    let state = pila.settle();
    assert_eq!(state["share_picker"]["region"]["guide_output"], "B");
    drag(&mut pila, (100.0, 100.0), (300.0, 200.0));
    let (response, uri) = asked.join().unwrap();
    assert_eq!(response, 0, "Screenshot");
    let png = screenshot_png(&uri.expect("its URI"));
    assert_eq!(png.0, (200, 100), "the region dragged");
}

/// A region is shared with even sides, as encoders (x264) need them: an odd
/// rectangle loses its last column or row, and the guide says so.
#[test]
fn a_region_is_shared_with_even_sides() {
    let (mut pila, bus, pipewire) = start();
    pila.move_to(100.0, 100.0);
    let mut portal = Portal::connect(&bus.address);
    let started = portal.request("odd", "org.example.Recorder", 1);
    pick_region(&mut pila);
    pila.move_to(100.0, 100.0);
    pila.press("left");
    pila.move_to(401.0, 251.0);
    pila.wait("the guide's size, even", |s| {
        s["share_picker"]["region"]["size"] == serde_json::json!([300, 150])
    });
    pila.release("left");
    let (response, streams) = started.answer_streams();
    assert_eq!(response, 0, "Start");
    let consumer = pipewire.consume(streams[0].0);
    let frame = consumer.wait_frame("of the region", |_| true);
    assert_eq!((frame.width, frame.height), (300, 150), "even sides");
}

#[test]
fn a_region_stays_on_the_output_it_starts_on() {
    let (mut pila, bus, pipewire) = start_with("A:640x480,B:800x600");
    pila.move_to(100.0, 100.0);
    let mut portal = Portal::connect(&bus.address);
    let started = portal.request("clipped", "org.example.Browser", 1);
    pick_region(&mut pila);
    drag(&mut pila, (600.0, 400.0), (900.0, 550.0));
    let (response, streams) = started.answer_streams();
    assert_eq!(response, 0, "Start");
    assert_eq!(described(&streams[0].1), (1, (40, 80), true), "A's corner");
    let consumer = pipewire.consume(streams[0].0);
    consumer.wait_frame("of A's corner", |f| (f.width, f.height) == (40, 80));
}

/// One dragged to the screen's right and bottom edges reaches them, though
/// the pointer goes no further than the last pixel; from there too.
#[test]
fn a_region_reaches_the_screens_last_pixels() {
    let (mut pila, bus, _pipewire) = start();
    let mut portal = Portal::connect(&bus.address);
    for (tag, from, to) in [
        ("to_edge", (360.0, 280.0), (5000.0, 5000.0)),
        ("from_edge", (5000.0, 5000.0), (360.0, 280.0)),
    ] {
        let started = portal.request(tag, "org.example.Browser", 1);
        pick_region(&mut pila);
        drag(&mut pila, from, to);
        let (response, streams) = started.answer_streams();
        assert_eq!(response, 0, "Start");
        assert_eq!(described(&streams[0].1), (1, (280, 200), true), "{tag}");
    }
}

/// While a region is shared it's outlined on the screen, outside it, and
/// not in what's captured; the outline goes with the share.
#[test]
fn a_region_shared_is_outlined_on_the_screen_alone() {
    let (mut pila, bus, _pipewire) = start();
    pila.settle();
    let outside = (99.0, 150.0);
    let before = pila.pixel(outside.0, outside.1);
    let mut portal = Portal::connect(&bus.address);
    let started = portal.request("outlined", "org.example.Browser", 1);
    pick_region(&mut pila);
    drag(&mut pila, (100.0, 100.0), (300.0, 250.0));
    assert_eq!(started.answer().0, 0, "Start");
    pila.move_to(600.0, 450.0);
    pila.wait_pixel_is(outside.0, outside.1, "the outline", |p| p != before);

    // Not in a screenshot of the screen.
    let png = screenshot_png(
        &screenshot_picked(&mut pila, &mut portal)
            .1
            .expect("its URI"),
    );
    assert_eq!(png_pixel(&png, 99, 150), before, "no outline captured");

    portal.close("outlined");
    pila.wait_pixel(outside.0, outside.1, before);
}

/// A region shared goes with its output: moved, the outline is drawn where
/// the region now is.
#[test]
fn a_region_shared_is_outlined_where_its_output_moves() {
    let (mut pila, bus, _pipewire) = start_with("A:640x480,B:640x480");
    pila.move_to(10.0, 10.0);
    pila.settle();
    // Left of the region, on B: at (739, 250) now, at (99, 730) once B moves
    // under A.
    let before = pila.pixel(739.0, 250.0);
    let mut portal = Portal::connect(&bus.address);
    let started = portal.request("moved", "org.example.Browser", 1);
    pick_region(&mut pila);
    drag(&mut pila, (740.0, 200.0), (940.0, 350.0));
    assert_eq!(started.answer().0, 0, "Start");
    pila.move_to(10.0, 10.0);
    pila.wait_pixel_is(739.0, 250.0, "the outline", |p| p != before);

    pila.write_config("[[output]]\nname = \"B\"\nposition = [0, 480]\n");
    pila.wait("B under A", |s| {
        common::rect(&s["outputs"][1]["geometry"]) == (0, 480, 640, 480)
    });
    pila.wait_pixel_is(99.0, 730.0, "the outline, moved with B", |p| p != before);
}

/// A session closed is forgotten: starting it afterwards fails and asks
/// nothing.
#[test]
fn a_closed_session_cannot_be_started() {
    let (mut pila, bus, _pipewire) = start();
    let mut portal = Portal::connect(&bus.address);
    portal.select_sources("closed", "org.example.Browser", 1, 1);
    portal.close("closed");
    let started = portal.start("closed", "org.example.Browser");
    pila.stays("no picker", std::time::Duration::from_millis(500), |s| {
        s["share_picker"]["shown"] != true
    });
    assert_eq!(started.answer().0, 2, "no session to start");
}

#[test]
fn a_screenshot_of_a_region() {
    let (mut pila, bus, _pipewire) = start();
    let client = pila.client();
    client.window("taken").size(200, 150).color(GREEN).create();
    let (x, y) = window_center(&mut pila, "taken");
    pila.settle();
    let mut portal = Portal::connect(&bus.address);
    let asked = portal.screenshot("org.example.Browser", true, true);
    pick_region(&mut pila);
    let (x, y) = (x as f64, y as f64);
    drag(&mut pila, (x - 50.0, y - 40.0), (x + 50.0, y + 40.0));
    let (response, uri) = asked.join().unwrap();
    assert_eq!(response, 0, "Screenshot");
    let png = screenshot_png(&uri.expect("its URI"));
    assert_eq!(png.0, (100, 80), "the region's size");
    assert_eq!(png_pixel(&png, 50, 40), rgba(GREEN), "the window in it");
}

const RECORDER: &str = "org.example.Recorder";

/// Wait until `started` is answered without the picker, or the picker
/// shows, armed (`wait_picker`): the state then.
fn answered_or_picker(pila: &mut TestPila, started: &Started) -> Value {
    pila.wait("an answer, or the picker", |s| {
        started.answered() || s["share_picker"]["armed"] == true
    })
}

/// Ask as the recorder for a monitor's share remembered until revoked,
/// turn Remember on and share the output selected: `Start`'s results.
fn share_remembered(
    pila: &mut TestPila,
    portal: &mut Portal,
    name: &str,
) -> common::pipewire::Vardict {
    let started = portal.request_remembered(name, RECORDER, 1, 2, None);
    let picker = wait_picker(pila);
    assert_eq!(picker["remember"], false, "offered, off");
    pila.key("r");
    pila.wait("Remember on", |s| s["share_picker"]["remember"] == true);
    pila.key("Return");
    let (response, results) = started.answer_results();
    assert_eq!(response, 0, "Start");
    results
}

/// `pila msg --json screen-shares`' list.
fn screen_shares(pila: &TestPila) -> Vec<Value> {
    let out = pila.msg(&["--json", "screen-shares"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let answer: Value = serde_json::from_slice(&out.stdout).unwrap();
    answer["screen_shares"].as_array().unwrap().clone()
}

/// An app that asks for its share to be remembered gets a Remember toggle;
/// with it on, the app gets `restore_data`, and with it the same output
/// again without the picker. The grant is kept on disk and listed.
#[test]
fn a_share_remembered_is_shared_again_without_asking() {
    let (mut pila, bus, pipewire) = start();
    let client = pila.client();
    client.window("shared").size(200, 150).color(BLUE).create();
    let (x, y) = window_center(&mut pila, "shared");
    pila.settle();
    let mut portal = Portal::connect(&bus.address);
    let results = share_remembered(&mut pila, &mut portal, "first");
    assert_eq!(u32::try_from(&results["persist_mode"]).unwrap(), 2);
    let data = results["restore_data"].try_clone().unwrap();
    let id = common::pipewire::restore_id(&data);

    let stored = pila.wait_file("state/pila/screen-shares.json");
    assert!(
        stored.contains(&id) && stored.contains(RECORDER),
        "{stored}"
    );
    let shares = screen_shares(&pila);
    assert_eq!(shares.len(), 1, "{shares:?}");
    // Its fields, as `docs/IPC.md` lists them: only ever add to these.
    for field in ["id", "app", "app_id", "target", "persistent"] {
        assert!(shares[0].get(field).is_some(), "no {field}: {}", shares[0]);
    }
    assert_eq!(shares[0]["id"], id.as_str());
    assert_eq!(shares[0]["app_id"], RECORDER);
    assert_eq!(shares[0]["persistent"], true);
    assert_eq!(
        shares[0]["target"],
        json!({ "kind": "output", "output": "HEADLESS-1" })
    );
    let listed = String::from_utf8_lossy(&pila.msg(&["screen-shares"]).stdout).into_owned();
    assert!(
        listed.contains(&id) && listed.contains("HEADLESS-1"),
        "{listed}"
    );

    portal.close("first");
    let again = portal.request_remembered("again", RECORDER, 1, 2, Some(&data));
    let state = answered_or_picker(&mut pila, &again);
    assert_eq!(state["share_picker"]["shown"], false, "asked again");
    let (response, results) = again.answer_results();
    assert_eq!(response, 0, "Start");
    assert_eq!(
        common::pipewire::restore_id(&results["restore_data"]),
        id,
        "remembered by the same grant"
    );
    let (node, _) = {
        let streams: Vec<(u32, common::pipewire::Vardict)> =
            results["streams"].try_clone().unwrap().try_into().unwrap();
        streams.into_iter().next().expect("a stream")
    };
    let expected = pila.pixel(x as f64, y as f64);
    let consumer = pipewire.consume(node);
    consumer.wait_frame("of the output", |f| f.rgba(x, y) == expected);
}

/// A remembered share starts with no one asked: an app can't start more
/// than `MAX_CASTS_PER_APP` at a time that way (each a stream Pila draws),
/// and one let go makes room again.
#[test]
fn an_app_cant_start_remembered_shares_without_end() {
    let (mut pila, bus, _pipewire) = start();
    let mut portal = Portal::connect(&bus.address);
    let results = share_remembered(&mut pila, &mut portal, "first");
    let data = results["restore_data"].try_clone().unwrap();
    for n in 1..4 {
        let again = portal.request_remembered(&format!("again{n}"), RECORDER, 1, 2, Some(&data));
        assert_eq!(again.answer_results().0, 0, "share {n} started");
    }
    let past = portal.request_remembered("past", RECORDER, 1, 2, Some(&data));
    let state = answered_or_picker(&mut pila, &past);
    assert_eq!(state["share_picker"]["shown"], false, "asked");
    assert_ne!(past.answer().0, 0, "a fifth share at once started");
    portal.close("again1");
    let room = portal.request_remembered("room", RECORDER, 1, 2, Some(&data));
    assert_eq!(room.answer_results().0, 0, "no room after one let go");
}

/// Remember is offered only to an app that asks for it, turns on and off
/// with a click too, and left off gives the app nothing to restore; asked
/// for while the app runs, the grant isn't kept on disk.
#[test]
fn remember_is_the_users_choice() {
    let (mut pila, bus, _pipewire) = start();
    let mut portal = Portal::connect(&bus.address);
    let started = portal.request_remembered("unasked", RECORDER, 1, 0, None);
    assert!(wait_picker(&mut pila)["remember"].is_null(), "not offered");
    pila.key("r");
    pila.key("Escape");
    assert_eq!(started.answer().0, 1, "cancelled");

    let started = portal.request_remembered("off", RECORDER, 1, 2, None);
    let picker = wait_picker(&mut pila);
    let (x, y) = center(&picker["remember_rect"]);
    pila.click_at(x, y);
    pila.wait("on", |s| s["share_picker"]["remember"] == true);
    pila.click_at(x, y);
    pila.wait("off", |s| s["share_picker"]["remember"] == false);
    pila.key("Return");
    let (response, results) = started.answer_results();
    assert_eq!(response, 0, "Start");
    assert!(!results.contains_key("restore_data"), "nothing remembered");
    assert!(screen_shares(&pila).is_empty());

    let started = portal.request_remembered("running", RECORDER, 1, 1, None);
    wait_picker(&mut pila);
    pila.key("r");
    pila.wait("on", |s| s["share_picker"]["remember"] == true);
    pila.key("Return");
    let (response, results) = started.answer_results();
    assert_eq!(response, 0, "Start");
    assert_eq!(u32::try_from(&results["persist_mode"]).unwrap(), 1);
    let shares = screen_shares(&pila);
    assert_eq!(shares.len(), 1);
    assert_eq!(shares[0]["persistent"], false);
    assert!(
        !pila.dir.join("state/pila/screen-shares.json").exists(),
        "kept on disk"
    );
}

/// A remembered window that isn't there is asked for again, Remember on;
/// turned off, the grant is forgotten.
#[test]
fn a_remembered_share_not_there_is_asked_for_again() {
    let (mut pila, bus, _pipewire) = start();
    let client = pila.client();
    let window = client.window("doc").title("Report").create();
    pila.wait_window("doc");
    let mut portal = Portal::connect(&bus.address);
    let started = portal.request_remembered("first", RECORDER, 2, 2, None);
    wait_picker(&mut pila);
    pila.key("r");
    pila.wait("on", |s| s["share_picker"]["remember"] == true);
    pila.key("Return");
    let (response, results) = started.answer_results();
    assert_eq!(response, 0, "Start");
    let data = results["restore_data"].try_clone().unwrap();
    assert_eq!(
        screen_shares(&pila)[0]["target"],
        json!({ "kind": "window", "app_id": "doc", "title": "Report" })
    );
    portal.close("first");
    client.destroy(window);
    client.window("doc").title("Other").create();
    pila.wait("the other window", |s| {
        s["windows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["title"] == "Other")
    });

    let again = portal.request_remembered("again", RECORDER, 2, 2, Some(&data));
    let state = answered_or_picker(&mut pila, &again);
    assert_eq!(state["share_picker"]["shown"], true, "shared unasked");
    assert_eq!(state["share_picker"]["remember"], true, "as it was");
    pila.key("r");
    pila.wait("off", |s| s["share_picker"]["remember"] == false);
    pila.key("Return");
    let (response, results) = again.answer_results();
    assert_eq!(response, 0, "Start");
    assert!(!results.contains_key("restore_data"));
    assert!(screen_shares(&pila).is_empty(), "the grant forgotten");
}

/// A grant is the app's: another app's request naming it is asked.
#[test]
fn another_apps_remembered_share_isnt_restored() {
    let (mut pila, bus, _pipewire) = start();
    let mut portal = Portal::connect(&bus.address);
    let results = share_remembered(&mut pila, &mut portal, "first");
    let data = results["restore_data"].try_clone().unwrap();
    let other = portal.request_remembered("other", "org.example.Other", 1, 2, Some(&data));
    let state = answered_or_picker(&mut pila, &other);
    assert_eq!(state["share_picker"]["shown"], true, "shared unasked");
    assert_eq!(state["share_picker"]["remember"], false);
    pila.key("Escape");
    assert_eq!(other.answer().0, 1, "cancelled");
    assert_eq!(screen_shares(&pila).len(), 1, "the recorder's kept");
}

/// A remembered output isn't restored for a request that asks for windows
/// only: the app is asked, the windows offered.
#[test]
fn a_remembered_share_of_another_kind_isnt_restored() {
    let (mut pila, bus, _pipewire) = start();
    let client = pila.client();
    client.window("shared").size(200, 150).create();
    pila.wait_focus("shared");
    let mut portal = Portal::connect(&bus.address);
    let data = share_remembered(&mut pila, &mut portal, "first")["restore_data"]
        .try_clone()
        .unwrap();
    portal.close("first");
    let windows = portal.request_remembered("windows", RECORDER, 2, 2, Some(&data));
    let state = answered_or_picker(&mut pila, &windows);
    assert_eq!(
        state["share_picker"]["shown"], true,
        "an output shared unasked"
    );
    pila.key("Escape");
    assert_eq!(windows.answer().0, 1, "cancelled");
}

/// A share remembered until revoked, restored by a request that asks for
/// it kept only while the app runs, is kept that way from then on: not on
/// disk, listed as not persistent.
#[test]
fn a_remembered_share_restored_for_the_session_is_kept_for_it_only() {
    let (mut pila, bus, _pipewire) = start();
    let mut portal = Portal::connect(&bus.address);
    let data = share_remembered(&mut pila, &mut portal, "first")["restore_data"]
        .try_clone()
        .unwrap();
    let id = common::pipewire::restore_id(&data);
    pila.wait_file("state/pila/screen-shares.json");
    portal.close("first");
    let again = portal.request_remembered("again", RECORDER, 1, 1, Some(&data));
    let (response, results) = again.answer_results();
    assert_eq!(response, 0, "Start");
    assert_eq!(u32::try_from(&results["persist_mode"]).unwrap(), 1);
    let shares = screen_shares(&pila);
    assert_eq!(shares.len(), 1, "{shares:?}");
    assert_eq!(shares[0]["persistent"], false, "{shares:?}");
    let file = pila.dir.join("state/pila/screen-shares.json");
    pila.wait("the file without it", |_| {
        std::fs::read_to_string(&file).is_ok_and(|text| !text.contains(&id))
    });
}

/// `pila msg forget-screen-share` forgets a grant (an unknown id fails),
/// or all of them: the app is asked again.
#[test]
fn a_forgotten_share_is_asked_for_again() {
    let (mut pila, bus, _pipewire) = start();
    let mut portal = Portal::connect(&bus.address);
    let data = share_remembered(&mut pila, &mut portal, "first")["restore_data"]
        .try_clone()
        .unwrap();
    let id = common::pipewire::restore_id(&data);
    let unknown = pila.msg(&["forget-screen-share", "0123"]);
    assert_eq!(unknown.status.code(), Some(1), "an unknown id");
    let out = pila.msg(&["forget-screen-share", &id]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(screen_shares(&pila).is_empty());
    let file = pila.dir.join("state/pila/screen-shares.json");
    pila.wait("the file without it", |_| {
        std::fs::read_to_string(&file).is_ok_and(|text| !text.contains(&id))
    });
    let again = portal.request_remembered("again", RECORDER, 1, 2, Some(&data));
    let state = answered_or_picker(&mut pila, &again);
    assert_eq!(state["share_picker"]["shown"], true, "shared unasked");
    pila.key("Escape");
    assert_eq!(again.answer().0, 1);

    share_remembered(&mut pila, &mut portal, "second");
    share_remembered(&mut pila, &mut portal, "third");
    let out = pila.msg(&["forget-screen-share", "all"]);
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "forgot 2");
    assert!(screen_shares(&pila).is_empty());
}

/// With no portal served (no session bus), the remembered shares aren't
/// read: forgetting them fails, saying why, rather than forget nothing.
#[test]
fn forgetting_shares_before_they_are_read_fails() {
    let mut pila = TestPila::start();
    for args in [
        ["forget-screen-share", "all"],
        ["forget-screen-share", "0123"],
    ] {
        let out = pila.msg(&args);
        assert!(!out.status.success(), "{args:?} succeeded");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains("not read yet"), "{args:?}: {stderr}");
    }
    pila.settle();
}

/// Grants kept on disk from before (another run of Pila) restore: a
/// region, at its place.
#[test]
fn a_share_kept_from_before_is_restored() {
    let state = std::env::temp_dir().join(format!("pila-grants-state-{}", rand_suffix()));
    std::fs::create_dir_all(state.join("pila")).unwrap();
    std::fs::write(
        state.join("pila/screen-shares.json"),
        format!(
            r#"{{"grants": {{"00ff": {{"app_id": "{RECORDER}", "app": "Recorder",
            "shared": {{"kind": "region", "output": "HEADLESS-1",
            "x": 100, "y": 50, "width": 200, "height": 120}}}}}}}}"#
        ),
    )
    .unwrap();
    let (mut pila, bus, pipewire) = start_with_env(
        "HEADLESS-1:640x480",
        vec![("XDG_STATE_HOME".into(), state.display().to_string())],
    );
    let mut portal = Portal::connect(&bus.address);
    let data = common::pipewire::restore_data("00ff");
    let started = portal.request_remembered("kept", RECORDER, 1, 2, Some(&data));
    let state_now = answered_or_picker(&mut pila, &started);
    assert_eq!(state_now["share_picker"]["shown"], false, "asked again");
    let (response, streams) = started.answer_streams();
    assert_eq!(response, 0, "Start");
    assert_eq!(described(&streams[0].1), (1, (200, 120), true));
    let consumer = pipewire.consume(streams[0].0);
    consumer.wait_frame("of the region", |f| (f.width, f.height) == (200, 120));
}

/// Nothing is shared while the screen is locked, remembered or not.
#[test]
fn a_remembered_share_isnt_restored_while_locked() {
    let (mut pila, bus, _pipewire) = start();
    let mut portal = Portal::connect(&bus.address);
    let data = share_remembered(&mut pila, &mut portal, "first")["restore_data"]
        .try_clone()
        .unwrap();
    let locker = pila.client();
    let _lock = locker.lock_session();
    pila.wait("locked", |s| s["locked"] == true);
    let again = portal.request_remembered("locked", RECORDER, 1, 2, Some(&data));
    assert_eq!(answered_with(again), 1, "cancelled");
    assert_eq!(screen_shares(&pila).len(), 1, "still remembered");
}

/// Locking while a region is dragged cancels the request, drag and all.
#[test]
fn locking_cancels_a_region_being_dragged() {
    let (mut pila, bus, _pipewire) = start();
    let mut portal = Portal::connect(&bus.address);
    let started = portal.request("locked", "org.example.Browser", 1);
    pick_region(&mut pila);
    pila.move_to(100.0, 100.0);
    pila.press("left");
    pila.move_to(300.0, 200.0);
    pila.wait("dragging", |s| {
        s["share_picker"]["region"]["rect"].is_object()
    });
    let locker = pila.client();
    let _lock = locker.lock_session();
    pila.wait("locked", |s| s["locked"] == true);
    pila.release("left");
    assert_eq!(answered_with(started), 1, "cancelled");
    let picker = &pila.state()["share_picker"];
    assert_eq!(picker["shown"], false);
    assert_eq!(picker["region"]["selecting"], false);
}

/// A panel opened before the fonts are in shows with no text, and gets it
/// once they come, without being opened again.
fn text_comes_with_the_fonts(pila: &mut TestPila, what: &str, text: impl Fn(&Value) -> bool) {
    pila.stays(
        &format!("{what} without text"),
        std::time::Duration::from_millis(200),
        |s| !text(s),
    );
    pila.release_fonts();
    pila.wait(&format!("{what}'s text"), text);
}

#[test]
fn the_picker_opened_before_the_fonts_gets_its_text_when_they_come() {
    let (mut pila, bus, _pipewire) = start_holding_fonts();
    let mut portal = Portal::connect(&bus.address);
    let started = portal.request("early", "org.example.Browser", 1);
    pila.wait("the share picker", |s| s["share_picker"]["shown"] == true);
    text_comes_with_the_fonts(&mut pila, "the share picker", |s| {
        s["share_picker"]["text"] == true
    });
    pila.key("Escape");
    assert_eq!(answered_with(started), 1);
}

/// Whether any pixel of the panel at `rect` is close to `color`.
fn panel_has_color(pila: &mut TestPila, rect: (i64, i64, i64, i64), color: [u8; 3]) -> bool {
    let (x, y, w, h) = rect;
    let r = pila.request(json!({ "cmd": "pixels", "x": x, "y": y, "w": w, "h": h }));
    let rgba: Vec<u8> = r["rgba"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_u64().unwrap() as u8)
        .collect();
    rgba.chunks(4).any(|px| {
        px[..3]
            .iter()
            .zip(color)
            .all(|(&got, want)| got.abs_diff(want) < 24)
    })
}

/// A config reload that changes the colors redraws the text of a panel
/// shown (here the color picker's) in the new ones.
#[test]
fn a_panel_shown_takes_the_new_text_color_on_reload() {
    let (mut pila, bus, _pipewire) = start();
    let mut portal = Portal::connect(&bus.address);
    let asked = portal.pick_color("org.example.Paint");
    let state = pila.wait("the color picker", |s| {
        color_pick_open(s) && s["color_pick"]["text"] == true
    });
    let panel = rect(&state["color_pick"]["rect"]);
    const RED: [u8; 3] = [255, 0, 0];
    assert!(!panel_has_color(&mut pila, panel, RED));

    pila.write_config("[colors]\nicon = \"#ff0000\"\n");
    pila.wait_log("config reloaded");
    let started = std::time::Instant::now();
    while !panel_has_color(&mut pila, panel, RED) {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "the picker's text kept its old color"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    pila.key("Escape");
    assert_eq!(asked.join().unwrap(), (1, None));
}

#[test]
fn the_color_picker_opened_before_the_fonts_gets_its_text_when_they_come() {
    let (mut pila, bus, _pipewire) = start_holding_fonts();
    let mut portal = Portal::connect(&bus.address);
    let asked = portal.pick_color("org.example.Paint");
    pila.wait("the color picker", color_pick_open);
    text_comes_with_the_fonts(&mut pila, "the color picker", |s| {
        s["color_pick"]["text"] == true
    });
    pila.key("Escape");
    assert_eq!(asked.join().unwrap(), (1, None));
}

#[test]
fn the_shortcuts_panel_opened_before_the_fonts_gets_its_text_when_they_come() {
    let (mut pila, bus, _pipewire) = start_holding_fonts();
    let mut portal = Portal::connect(&bus.address);
    portal.shortcuts_session("s1", "org.example.Talk");
    let _bound = portal.bind_shortcuts("s1", &[("talk", "Push to talk", "CTRL+F12")]);
    pila.wait("the panel", |s| !s["app_shortcuts"]["panel"].is_null());
    text_comes_with_the_fonts(&mut pila, "the shortcuts panel", |s| {
        s["app_shortcuts"]["panel"]["text"] == true
    });
}

#[test]
fn the_region_guide_shown_before_the_fonts_gets_its_text_when_they_come() {
    let (mut pila, bus, _pipewire) = start_holding_fonts();
    let mut portal = Portal::connect(&bus.address);
    let started = portal.request("early", "org.example.Browser", 1);
    let picker = pila.wait("the share picker", |s| s["share_picker"]["shown"] == true)
        ["share_picker"]
        .clone();
    let index = region_index(&picker);
    let (x, y) = tile_of(&picker, index);
    pila.click_at(x, y);
    pila.wait("Region selected", |s| {
        s["share_picker"]["selected"] == index
    });
    pila.key("Return");
    pila.wait("selecting a region", |s| {
        s["share_picker"]["region"]["selecting"] == true
    });
    text_comes_with_the_fonts(&mut pila, "the region guide", |s| {
        s["share_picker"]["region"]["text"] == true
    });
    // Escape goes back to the picker, and there it cancels.
    pila.key("Escape");
    pila.wait("back to the picker", |s| {
        s["share_picker"]["shown"] == true && s["share_picker"]["region"]["selecting"] == false
    });
    pila.key("Escape");
    assert_eq!(answered_with(started), 1);
}

/// The share picker and a capture permission prompt (`[permissions]
/// enforce`) are both modal: whichever comes second waits for the first to
/// be answered, then shows.
#[test]
fn the_share_picker_and_a_capture_prompt_wait_for_each_other() {
    use wayland_protocols::ext::{
        image_copy_capture::v1::client::ext_image_copy_capture_manager_v1::{
            ExtImageCopyCaptureManagerV1, Options as CaptureOptions,
        },
    };
    let (mut pila, bus, _pipewire) = start();
    pila.write_config("[permissions]\nenforce = true\n");
    pila.wait("enforced", |s| s["capture_permission"]["enforce"] == true);
    let mut portal = Portal::connect(&bus.address);
    let started = portal.request("first", "org.example.Browser", 1);
    wait_picker(&mut pila);

    let client = pila.client();
    let source = client.output_source("HEADLESS-1");
    let manager: ExtImageCopyCaptureManagerV1 = client.bind("ext_image_copy_capture_manager_v1", 1);
    let _session =
        manager.create_session(&source, CaptureOptions::empty(), &client.qh, "ext".into());
    client.flush();
    pila.wait("the prompt waits for the picker", |s| {
        s["capture_permission"]["waiting"] == 1 && s["capture_permission"]["shown"].is_null()
    });
    pila.key("Escape");
    assert_eq!(answered_with(started), 1);
    pila.wait("the prompt shown once the picker is gone", |s| {
        s["share_picker"]["shown"] == false && !s["capture_permission"]["shown"].is_null()
    });

    // The other way round: a share asked while the prompt is shown waits.
    let started = portal.request("second", "org.example.Browser", 1);
    pila.stays(
        "the picker waits for the prompt",
        std::time::Duration::from_millis(300),
        |s| s["share_picker"]["shown"] == false,
    );
    pila.key("Escape");
    client.wait_logged("ext", "Stopped");
    wait_picker(&mut pila);
    pila.key("Escape");
    assert_eq!(answered_with(started), 1);
}

/// Outputs at different scales show in the picker as they're laid out, at
/// their logical size: B, twice A's pixels at scale 2, is A's size, and its
/// preview shows its window where it is.
#[test]
fn the_pickers_outputs_are_laid_out_at_their_scale() {
    let (mut pila, bus, _pipewire) = start_with("A:1280x800,B:2560x1600");
    pila.write_config("[[output]]\nname = \"B\"\nscale = 2\n");
    let state = pila.wait("B at scale 2", |s| {
        s["outputs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["name"] == "B" && o["scale"] == 2.0)
    });
    let b = state["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["name"] == "B")
        .unwrap()
        .clone();
    assert_eq!(rect(&b["geometry"]), (1280, 0, 1280, 800), "B at A's right");
    let client = pila.client();
    pila.move_to(1280.0 + 640.0, 400.0);
    client.window("right").size(200, 150).color(BLUE).create();
    let (x, y) = window_center(&mut pila, "right");
    assert!(x >= 1280, "the window on B: {x}");
    pila.settle();
    let expected = pila.pixel(x as f64, y as f64);
    let mut portal = Portal::connect(&bus.address);
    let asked = portal.screenshot("org.example.Browser", false, true);
    let picker = wait_picker(&mut pila);
    let tile = |source: u64| {
        let slot = picker["tile_sources"]
            .as_array()
            .unwrap()
            .iter()
            .position(|i| i == source)
            .expect("its tile shown");
        rect(&picker["tiles"][slot])
    };
    let ((ax, ay, aw, ah), (bx, by, bw, bh)) = (tile(0), tile(1));
    assert!(
        ax + aw < bx && ay == by && (aw, ah) == (bw, bh),
        "A, then B, the same size: {:?} {:?}",
        (ax, ay, aw, ah),
        (bx, by, bw, bh)
    );
    let fit = bw as f64 / 1280.0;
    let top = by as f64 + (bh as f64 - 800.0 * fit) / 2.0;
    pila.wait_pixel(
        (bx as f64 + (x - 1280) as f64 * fit).round(),
        (top + y as f64 * fit).round(),
        expected,
    );
    pila.key("Escape");
    let (response, _) = asked.join().unwrap();
    assert_ne!(response, 0, "cancelled");
}

/// A shared screen unplugged ends its share; another unplugged meanwhile
/// leaves it streaming.
#[test]
fn a_shared_output_unplugged_ends_its_share() {
    let (mut pila, bus, pipewire) = start_with("A:1280x800,B:1280x800,C:1280x800");
    pila.move_to(640.0, 400.0);
    let client = pila.client();
    let window = client.window("app").size(300, 200).color(GREEN).create();
    pila.wait_focus("app");
    let mut portal = Portal::connect(&bus.address);
    let node = share(&mut pila, &mut portal, "unplug1");
    let consumer = pipewire.consume(node);
    consumer.wait_frame("of A", |f| f.width == 1280 && f.height == 800);

    pila.request(serde_json::json!({ "cmd": "output_remove", "name": "C" }));
    pila.wait("C gone", |s| s["outputs"].as_array().unwrap().len() == 2);
    client.with_window(window, |w| w.color = BLUE);
    client.draw(window, None);
    let (cx, cy) = window_center(&mut pila, "app");
    consumer.wait_frame("still streaming A", |f| f.rgba(cx, cy) == rgba(BLUE));
    assert_eq!(pila.state()["screencast"]["casts"], 1, "still sharing");

    pila.request(serde_json::json!({ "cmd": "output_remove", "name": "A" }));
    pila.wait("the share over", |s| s["screencast"]["casts"] == 0);
    pila.settle();
}

/// An output unplugged while the picker is open leaves it: no longer
/// offered (nor All screens, with one output left), so neither the arrows
/// nor the wheel select it, its preview's textures go, and a selection on
/// it moves to what's still there, so Enter shares that rather than nothing.
#[test]
fn an_output_unplugged_under_the_picker_leaves_it() {
    let (mut pila, bus, _pipewire) = start_with("A:1280x800,B:1280x800");
    pila.move_to(640.0, 400.0);
    let mut portal = Portal::connect(&bus.address);
    let asked = portal.screenshot("org.example.Browser", false, true);
    let picker = wait_picker(&mut pila);
    assert_eq!(
        picker["sources"],
        serde_json::json!(["A", "B", "all", "region"])
    );
    let (cx, cy) = tile_of(&picker, 1);
    pila.click_at(cx, cy);
    pila.wait("B selected", |s| s["share_picker"]["selected"] == 1);
    pila.request(serde_json::json!({ "cmd": "output_remove", "name": "B" }));
    let picker = pila.wait("B gone from the picker", |s| {
        s["share_picker"]["shown"] == true
            && s["share_picker"]["previews"] == 1
            && s["share_picker"]["sources"] == serde_json::json!(["A", "region"])
    })["share_picker"]
        .clone();
    assert_eq!(picker["selected"], 0, "on A: {picker}");
    // Nothing else to select but Region.
    pila.key("Right");
    pila.wait("Region", |s| s["share_picker"]["selected"] == 1);
    pila.scroll("wheel", 0.0, 5.0);
    pila.settle();
    assert_eq!(pila.state()["share_picker"]["selected"], 1);
    pila.key("Left");
    pila.wait("A again", |s| s["share_picker"]["selected"] == 0);
    pila.key("Return");
    let (response, uri) = asked.join().unwrap();
    assert_eq!(response, 0, "a screenshot of what's still there");
    let png = screenshot_png(&uri.expect("its URI"));
    assert_eq!(png.0, (1280, 800), "A");
}

/// A region being dragged on an output that's unplugged goes: let go, it
/// would select nothing and say nothing. Another drag selects one.
#[test]
fn a_region_dragged_on_an_unplugged_output_goes() {
    let (mut pila, bus, _pipewire) = start_with("A:1280x800,B:1280x800");
    pila.move_to(640.0, 400.0);
    let mut portal = Portal::connect(&bus.address);
    let asked = portal.screenshot("org.example.Browser", false, true);
    pick_region(&mut pila);
    pila.move_to(1400.0, 100.0);
    pila.press("left");
    pila.move_to(1600.0, 300.0);
    pila.wait("dragging on B", |s| {
        s["share_picker"]["region"]["output"] == "B"
    });
    pila.request(serde_json::json!({ "cmd": "output_remove", "name": "B" }));
    pila.wait("the drag gone", |s| {
        s["share_picker"]["region"]["selecting"] == true
            && s["share_picker"]["region"]["rect"].is_null()
    });
    pila.release("left");
    drag(&mut pila, (100.0, 100.0), (300.0, 250.0));
    let (response, uri) = asked.join().unwrap();
    assert_eq!(response, 0, "a screenshot of the region on A");
    assert_eq!(screenshot_png(&uri.expect("its URI")).0, (200, 150));
}

/// The output the picker is on unplugged: it moves to one still there, where
/// it takes clicks.
#[test]
fn the_picker_moves_off_an_unplugged_output() {
    let (mut pila, bus, _pipewire) = start_with("A:1280x800,B:1280x800");
    pila.move_to(640.0, 400.0);
    let mut portal = Portal::connect(&bus.address);
    let asked = portal.screenshot("org.example.Browser", false, true);
    wait_picker(&mut pila);
    pila.request(serde_json::json!({ "cmd": "output_remove", "name": "A" }));
    let picker = pila.wait("A gone from the picker", |s| {
        s["share_picker"]["shown"] == true
            && s["share_picker"]["sources"] == serde_json::json!(["B", "region"])
    })["share_picker"]
        .clone();
    assert_eq!(picker["output"], "B", "on B now");
    let (rx, ry) = tile_of(&picker, 1);
    pila.click_at(rx, ry);
    pila.wait("Region selected", |s| s["share_picker"]["selected"] == 1);
    let (bx, by) = tile_of(&picker, 0);
    pila.click_at(bx, by);
    pila.wait("B selected", |s| s["share_picker"]["selected"] == 0);
    pila.key("Return");
    let (response, uri) = asked.join().unwrap();
    assert_eq!(response, 0, "B's screenshot");
    assert_eq!(screenshot_png(&uri.expect("its URI")).0, (1280, 800));
}

/// Pila's backend answers xdg-desktop-portal alone, which knows who an app
/// is and asks its permission store: another program on the bus calling it
/// directly (for global shortcuts in another app's name, a screenshot, a
/// color, a screen) gets nothing and is shown nothing, and can't close the
/// frontend's sessions or requests.
#[test]
fn only_xdg_desktop_portal_is_answered() {
    let (mut pila, bus, _daemon) = start();
    let mut portal = Portal::connect(&bus.address);
    let mut other = Portal::connect_as_another(&bus.address);
    assert_eq!(
        other.try_screencast_session("cast", "org.example.Browser"),
        2
    );
    assert_eq!(
        other.try_shortcuts_session("keys", "org.example.Browser"),
        2
    );
    let shot = other.screenshot("org.example.Browser", true, true);
    let color = other.pick_color("org.example.Browser");
    let deadline = std::time::Instant::now() + TIMEOUT;
    while !(shot.is_finished() && color.is_finished()) {
        assert!(
            std::time::Instant::now() < deadline,
            "a screenshot or a color asked for by another program waits for the user: {}",
            pila.state()
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(shot.join().unwrap(), (2, None));
    assert_eq!(color.join().unwrap(), (2, None));
    let state = pila.state();
    assert_eq!(state["share_picker"]["shown"], false, "{state}");
    assert_eq!(state["share_picker"]["waiting"], 0, "{state}");
    assert_eq!(state["color_pick"]["open"], false, "{state}");

    portal.select_sources("mine", "org.example.Browser", 1, 1);
    assert!(other.try_close("mine").is_err());
    let _started = portal.start("mine", "org.example.Browser");
    wait_picker(&mut pila);
    let refused = other.close_request(&portal.last_request()).unwrap_err();
    assert!(refused.to_string().contains("AccessDenied"), "{refused}");
    pila.settle();
    assert_eq!(pila.state()["share_picker"]["shown"], true);
}

/// A blurred window across two outputs has its backdrop on both in a
/// screenshot of every output, as on the screen.
#[test]
fn a_screenshot_of_every_output_blurs_behind_a_window_across_them() {
    let (mut pila, bus, _pipewire) = start_with_config(
        "A:1280x800,B:1280x800",
        "[[window-rule]]\napp-id = \"left\"\nopen-position = [1080, 200]\n\
         [[window-rule]]\napp-id = \"right\"\nopen-position = [80, 200]\n\
         [[window-rule]]\napp-id = \"glass\"\nopen-position = [980, 150]\nblur = true\nopacity = 0.3\n",
    );
    let client = pila.client();
    // A red window on each output, and the glass over both.
    for (name, on, size, color) in [
        ("left", 500.0, (100, 300), RED),
        ("right", 1900.0, (100, 300), RED),
        ("glass", 500.0, (600, 400), BLUE),
    ] {
        pila.move_to(on, 700.0);
        client
            .window(name)
            .size(size.0, size.1)
            .color(color)
            .create();
        pila.wait_focus(name);
    }
    let state = pila.settle();
    for (name, x) in [("left", 1080), ("right", 1360), ("glass", 980)] {
        assert_eq!(geometry_in(&state, name).0, x, "{name}");
    }
    // Across the red windows' edges, which the blur spreads.
    let points = [1070u32, 1090, 1170, 1190, 1350, 1370, 1450, 1470];
    let screen = points.map(|x| pila.pixel(x as f64, 350.0));
    assert!(!near(screen[4], screen[5], 20), "an edge: {screen:?}");
    let mut portal = Portal::connect(&bus.address);
    let asked = portal.screenshot("org.example.Browser", false, true);
    let picker = wait_picker(&mut pila);
    let (cx, cy) = tile_of(&picker, 2);
    pila.click_at(cx, cy);
    pila.wait("every output selected", |s| {
        s["share_picker"]["selected"] == 2
    });
    pila.key("Return");
    let (response, uri) = asked.join().unwrap();
    assert_eq!(response, 0, "Screenshot");
    let png = screenshot_png(&uri.expect("its URI"));
    for (x, screen) in points.into_iter().zip(screen) {
        let taken = png_pixel(&png, x, 350);
        assert!(near(taken, screen, 6), "x {x}: {taken:?}, not {screen:?}");
    }
}
