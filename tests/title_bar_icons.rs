//! Apps' icons in title bars (`icon` in `button-layout`, `app_icons.rs`):
//! which icon a window gets, and when it changes. Each test has an icon theme
//! of its own, its icons plain squares.

mod common;

use std::path::{Path, PathBuf};

use common::*;
use wayland_protocols::xdg::toplevel_icon::v1::client::xdg_toplevel_icon_manager_v1::XdgToplevelIconManagerV1;

const BAR: i64 = 28;

const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const YELLOW: [u8; 4] = [255, 255, 0, 255];

/// A data directory (`XDG_DATA_DIRS`), removed with it.
struct Data(PathBuf);

impl Data {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("pila-icons-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let data = Data(dir);
        data.theme("Test", "Inherits=Parent\n");
        data.theme("Parent", "");
        data.theme("hicolor", "");
        data
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.0.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn theme(&self, theme: &str, more: &str) {
        self.write(
            &format!("icons/{theme}/index.theme"),
            &format!(
                "[Icon Theme]\nName={theme}\n{more}Directories=apps\n\n\
                 [apps]\nSize=48\nMaxSize=256\nType=Scalable\n"
            ),
        );
    }

    /// An SVG icon filled with `color`.
    fn icon(&self, theme: &str, name: &str, [r, g, b, _]: [u8; 4]) {
        self.write(
            &format!("icons/{theme}/apps/{name}.svg"),
            &format!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"48\" height=\"48\">\
                 <rect width=\"48\" height=\"48\" fill=\"#{r:02x}{g:02x}{b:02x}\"/></svg>"
            ),
        );
    }

    fn app(&self, app_id: &str, entry: &str) {
        self.write(
            &format!("applications/{app_id}.desktop"),
            &format!("[Desktop Entry]\nType=Application\nName=App\n{entry}\n"),
        );
    }

    fn start(&self, config: &str) -> TestPila {
        let dirs = self.0.to_str().unwrap().to_string();
        TestPila::start_with(Options {
            config: format!("icon-theme = \"Test\"\n{config}"),
            env: vec![
                ("XDG_DATA_DIRS".into(), dirs),
                ("XDG_DATA_HOME".into(), path(&self.0, "home")),
                ("HOME".into(), path(&self.0, "home")),
            ],
            ..Options::default()
        })
    }
}

impl Drop for Data {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn path(dir: &Path, name: &str) -> String {
    dir.join(name).to_str().unwrap().to_string()
}

const LEFT: &str = "button-layout = \"icon:minimize,maximize,close\"\n";

/// The middle of the icon at the left end of the bar of window `app_id`.
fn icon_at(pila: &mut TestPila, app_id: &str) -> (f64, f64) {
    let (x, y, ..) = pila.geometry(app_id);
    ((x + BAR / 2) as f64, (y - BAR / 2) as f64)
}

fn wait_icon(pila: &mut TestPila, app_id: &str, color: [u8; 4]) {
    let (x, y) = icon_at(pila, app_id);
    pila.wait_pixel(x, y, color);
}

/// The icon of the app's desktop entry is 16 pixels wide, as far from the bar's
/// end as from its top; the bar is dragged by it, as by its empty part.
#[test]
fn a_title_bar_shows_its_apps_icon_and_is_dragged_by_it() {
    let data = Data::new("entry");
    data.app("org.example.App", "Icon=example");
    data.icon("hicolor", "example", RED);
    let mut pila = data.start(LEFT);
    let client = pila.client();
    client.window("org.example.App").size(400, 300).create();
    pila.wait_focus("org.example.App");
    wait_icon(&mut pila, "org.example.App", RED);
    let (x, y, ..) = pila.geometry("org.example.App");
    let (left, top) = (x + (BAR - 16) / 2, y - BAR + (BAR - 16) / 2);
    for (px, py, inside) in [
        (left, top, true),
        (left + 15, top + 15, true),
        (left - 1, top, false),
        (left, top - 1, false),
        (left + 16, top + 15, false),
        (left + 15, top + 16, false),
    ] {
        let pixel = pila.pixel(px as f64, py as f64);
        assert_eq!(pixel == RED, inside, "{pixel:?} at {px}, {py}");
    }

    let (ix, iy) = icon_at(&mut pila, "org.example.App");
    pila.move_to(ix, iy);
    pila.press("left");
    pila.move_to(ix + 40.0, iy + 30.0);
    pila.release("left");
    pila.wait("moved by its icon", |s| {
        let (nx, ny, ..) = geometry_in(s, "org.example.App");
        (nx, ny) == (x + 40, y + 30)
    });
    wait_icon(&mut pila, "org.example.App", RED);
}

/// No icon unless `button-layout` has it; a reload shows it, at the end it
/// says, and another `icon-theme` changes it.
#[test]
fn the_icon_follows_the_config() {
    let data = Data::new("config");
    data.app("a", "Icon=example");
    data.icon("Parent", "example", GREEN);
    data.icon("hicolor", "example", RED);
    let mut pila = data.start("");
    let client = pila.client();
    client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    pila.settle();
    let (x, y) = icon_at(&mut pila, "a");
    let bar = pila.pixel(x - 12.0, y);
    assert_eq!(pila.pixel(x, y), bar);

    // Its theme's parent has it, before hicolor.
    pila.write_config(&format!("icon-theme = \"Test\"\n{LEFT}"));
    pila.wait_pixel(x, y, GREEN);
    pila.write_config(&format!("icon-theme = \"hicolor\"\n{LEFT}"));
    pila.wait_pixel(x, y, RED);
    pila.write_config("icon-theme = \"hicolor\"\nbutton-layout = \"close:icon\"\n");
    let (gx, _, w, _) = pila.geometry("a");
    pila.wait_pixel((gx + w - BAR / 2) as f64, y, RED);
}

/// What the app sets with xdg-toplevel-icon-v1 comes before its desktop
/// entry's: its name if the theme has it, else its pixels, which stay though
/// the app destroys them; with its commit, not before; none goes back.
#[test]
fn an_app_sets_its_windows_icon() {
    let data = Data::new("protocol");
    data.app("a", "Icon=example");
    data.icon("hicolor", "example", RED);
    data.icon("hicolor", "document", GREEN);
    let mut pila = data.start(LEFT);
    let client = pila.client();
    let manager: XdgToplevelIconManagerV1 = client.bind("xdg_toplevel_icon_manager_v1", 1);
    client.wait_logged("xdg_toplevel_icon_manager_v1", "Done");
    for size in [16, 32, 64] {
        assert!(client.has_logged(
            "xdg_toplevel_icon_manager_v1",
            &format!("IconSize {{ size: {size} }}")
        ));
    }
    let window = client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    wait_icon(&mut pila, "a", RED);
    let (toplevel, surface) = (client.toplevel(window), client.surface(window));

    // A name no theme has: the pixels.
    let icon = manager.create_icon(&client.qh, "icon".to_string());
    icon.set_name("missing".to_string());
    let [small, large] = [(16, YELLOW), (64, BLUE)].map(|(side, [r, g, b, a])| {
        let buffer = client.buffer((side, side), [a, r, g, b]);
        icon.add_buffer(&buffer, 1);
        buffer
    });
    manager.set_icon(&toplevel, Some(&icon));
    client.roundtrip();
    pila.settle();
    let (x, y) = icon_at(&mut pila, "a");
    assert_eq!(pila.pixel(x, y), RED, "before the commit");
    surface.commit();
    icon.destroy();
    small.destroy();
    large.destroy();
    client.roundtrip();
    pila.wait_pixel(x, y, BLUE);

    // A name it has, before pixels.
    let icon = manager.create_icon(&client.qh, "icon".to_string());
    icon.set_name("document".to_string());
    let buffer = client.buffer((64, 64), [255, 0, 0, 255]);
    icon.add_buffer(&buffer, 1);
    manager.set_icon(&toplevel, Some(&icon));
    surface.commit();
    client.roundtrip();
    pila.wait_pixel(x, y, GREEN);

    manager.set_icon(&toplevel, None);
    surface.commit();
    client.roundtrip();
    pila.wait_pixel(x, y, RED);
}

/// An app with no desktop entry gets the icon named as its app id, else the
/// generic one; a new app id, its own.
#[test]
fn an_app_with_no_desktop_entry_gets_an_icon() {
    let data = Data::new("generic");
    data.icon("hicolor", "named", GREEN);
    data.icon("Parent", "application-x-executable", BLUE);
    let mut pila = data.start(LEFT);
    let client = pila.client();
    let window = client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    wait_icon(&mut pila, "a", BLUE);
    client.request(window, |t| t.set_app_id("named".to_string()));
    client.surface(window).commit();
    client.roundtrip();
    wait_icon(&mut pila, "named", GREEN);
    // Never a path.
    client.request(window, |t| t.set_app_id("../apps/named".to_string()));
    client.surface(window).commit();
    client.roundtrip();
    wait_icon(&mut pila, "../apps/named", BLUE);
}

/// An icon that can't be drawn is passed over for the next one.
#[test]
fn a_broken_icon_is_passed_over() {
    let data = Data::new("broken");
    data.app("a", "Icon=example");
    data.write("icons/Parent/apps/example.svg", "<svg");
    data.write("icons/Parent/apps/example.png", "no PNG");
    data.icon("hicolor", "example", RED);
    let mut pila = data.start(LEFT);
    let client = pila.client();
    client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    wait_icon(&mut pila, "a", RED);
}

/// An X11 window's app is known by its class, which its desktop entry may
/// name (`StartupWMClass`).
#[test]
fn an_x11_window_gets_its_apps_icon() {
    let data = Data::new("x11");
    data.app("example-app", "Icon=example\nStartupWMClass=Example");
    data.icon("hicolor", "example", RED);
    let mut pila = data.start(LEFT);
    let Some(x) = x11::X11::connect(&mut pila) else {
        return;
    };
    x.window("Example", (400, 300), 0x00ff00);
    pila.wait_window("Example");
    wait_icon(&mut pila, "Example", RED);
}
