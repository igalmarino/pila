//! The pages against a headless Pila (`$PILA_BIN`, else the compositor's
//! debug build): each case builds a page on a config file of its own,
//! changes its rows as a person would (a choice picked, a switch turned, a
//! button pressed, a dialog answered) and checks what the file then says,
//! as Pila checked and took it.
//!
//! GTK runs on one thread and finds Pila through `WAYLAND_DISPLAY`, set
//! before it starts: so this test has its own `main` (`harness = false`),
//! which starts Pila, points GTK at it and runs the cases in turn. An
//! argument runs only the cases whose name holds it.

// A failed test is meant to panic, its helpers too.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::{
    cell::RefCell,
    panic::{catch_unwind, AssertUnwindSafe},
    path::{Path, PathBuf},
    process::{Child, Command, ExitCode, Stdio},
    rc::Rc,
    time::{Duration, Instant},
};

use adw::prelude::*;
use gtk::glib;
use pila_settings::{pages::PAGES, store::Store, window};
use pila_settings_model::{keyboard, window_size, xkb};

/// The model's tests' headless Pila, for where `pila` is and how long to wait.
#[path = "../../model/tests/common/mod.rs"]
mod common;

use common::{pila, TIMEOUT};

/// The headless Pila the window shows on, stopped when dropped; with a
/// session bus of its own, on which it serves the portal (and so reads the
/// screen shares apps remembered: `SHARES`).
struct Headless {
    child: Child,
    bus: Child,
    dir: PathBuf,
    /// Its Wayland display's name, in `dir`.
    display: String,
}

impl Drop for Headless {
    fn drop(&mut self) {
        for child in [&mut self.child, &mut self.bus] {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The screen shares apps remembered before Pila started.
const SHARES: &str = r#"{"grants": {
    "00aa": {"app_id": "org.example.Recorder", "app": "Recorder",
             "shared": {"kind": "output", "output": "HEADLESS-1"}},
    "00bb": {"app_id": "", "app": "Browser",
             "shared": {"kind": "window", "app_id": "org.example.Editor", "title": "notes.txt"}}
}}"#;

impl Headless {
    fn start(outputs: &str) -> Headless {
        use std::io::BufRead;
        let dir =
            Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("pages-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("state/pila")).unwrap();
        std::fs::write(dir.join("state/pila/screen-shares.json"), SHARES).unwrap();
        let mut bus = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("dbus-daemon (package dbus)");
        let mut address = String::new();
        std::io::BufReader::new(bus.stdout.take().unwrap())
            .read_line(&mut address)
            .unwrap();
        let config = dir.join("pila.toml");
        std::fs::write(&config, "# Pila's own, not the pages'.\n").unwrap();
        let log = std::fs::File::create(dir.join("pila.log")).unwrap();
        let child = Command::new(pila())
            .args(["--backend", "headless", "--headless-outputs", outputs])
            .args(["-c", "true", "--config"])
            .arg(&config)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", &dir)
            .env("XDG_RUNTIME_DIR", &dir)
            .env("XDG_CONFIG_HOME", dir.join("xdg-config"))
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("LANG", "C.UTF-8")
            .env("RUST_LOG", "info")
            .env("DBUS_SESSION_BUS_ADDRESS", address.trim())
            .stdin(Stdio::null())
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .spawn()
            .expect("start pila");
        let mut pila = Headless {
            child,
            bus,
            dir: dir.clone(),
            display: String::new(),
        };
        // The control socket appears once Pila is set up.
        let started = Instant::now();
        pila.display = loop {
            let display = std::fs::read_dir(&dir).unwrap().flatten().find_map(|e| {
                let name = e.file_name().into_string().ok()?;
                name.strip_suffix(".control").map(str::to_string)
            });
            if let Some(display) = display {
                break display;
            }
            assert!(
                started.elapsed() < TIMEOUT,
                "pila didn't start:\n{}",
                pila.log()
            );
            std::thread::sleep(Duration::from_millis(20));
        };
        pila
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.dir.join("pila.log")).unwrap_or_default()
    }
}

/// A page shown in a window of its own, on a config file of its own.
struct Shown {
    window: adw::Window,
    path: PathBuf,
}

impl Drop for Shown {
    fn drop(&mut self) {
        self.window.destroy();
        let _ = std::fs::remove_dir_all(self.path.parent().unwrap());
    }
}

impl Shown {
    /// Page `id` on a config file holding `config`.
    fn page(id: &str, config: &str) -> Shown {
        let page = PAGES.iter().find(|p| p.id == id).unwrap();
        Shown::show(id, config, |store| (page.build)(&store).upcast())
    }

    /// The whole window, sidebar and search included, on a config file
    /// holding `config`.
    fn window(config: &str) -> Shown {
        Shown::show("window", config, |store| window::contents(store).upcast())
    }

    /// The whole window on `config`, its changes checked by `pila`.
    fn window_with(config: &str, pila: &Path) -> Shown {
        Shown::show_with("window", config, pila, |store| {
            window::contents(store).upcast()
        })
    }

    fn show(name: &str, config: &str, content: impl FnOnce(Rc<Store>) -> gtk::Widget) -> Shown {
        Shown::show_with(name, config, &pila(), content)
    }

    /// Page `id` on a config file holding `config`, with `files` (name,
    /// text) beside it, for its includes.
    fn page_with_files(id: &str, config: &str, files: &[(&str, &str)]) -> Shown {
        let page = PAGES.iter().find(|p| p.id == id).unwrap();
        Shown::show_files(id, config, files, &pila(), |store| {
            (page.build)(&store).upcast()
        })
    }

    fn show_with(
        name: &str,
        config: &str,
        pila: &Path,
        content: impl FnOnce(Rc<Store>) -> gtk::Widget,
    ) -> Shown {
        Shown::show_files(name, config, &[], pila, content)
    }

    fn show_files(
        name: &str,
        config: &str,
        files: &[(&str, &str)],
        pila: &Path,
        content: impl FnOnce(Rc<Store>) -> gtk::Widget,
    ) -> Shown {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
            "page-{}-{name}-{}",
            std::process::id(),
            unique()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, config).unwrap();
        for (name, text) in files {
            std::fs::write(dir.join(name), text).unwrap();
        }
        let store: Rc<Store> = Store::open(&path, pila.to_path_buf()).unwrap();
        let window = adw::Window::new();
        window.set_default_size(800, 900);
        window.set_content(Some(&content(store)));
        window.present();
        let shown = Shown { window, path };
        until("the window mapped", || shown.window.is_mapped());
        shown
    }

    fn root(&self) -> gtk::Widget {
        self.window.clone().upcast()
    }

    fn text(&self) -> String {
        std::fs::read_to_string(&self.path).unwrap()
    }

    /// Wait until the file holds `wanted` (TOML of its own, compared by
    /// value: the file's comments and spacing don't matter).
    fn wait_file(&self, what: &str, wanted: impl Fn(&toml_edit::DocumentMut) -> bool) {
        let started = Instant::now();
        loop {
            iterate();
            let text = self.text();
            if text
                .parse::<toml_edit::DocumentMut>()
                .is_ok_and(|doc| wanted(&doc))
            {
                return;
            }
            assert!(
                started.elapsed() < TIMEOUT,
                "the file never said {what}; it says:\n{text}"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The file's value at `path` (`[i]` for an array's table).
    fn value(&self, path: &[&str]) -> Option<String> {
        let doc: toml_edit::DocumentMut = self.text().parse().ok()?;
        lookup(doc.as_item(), path).map(|item| item.to_string().trim().to_string())
    }
}

fn unique() -> u32 {
    static COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// The item at `path` in `item`: keys, or `[i]` for an array of tables'
/// (a path ending there: the array, if it has that table).
fn lookup<'a>(item: &'a toml_edit::Item, path: &[&str]) -> Option<&'a toml_edit::Item> {
    let Some((first, rest)) = path.split_first() else {
        return Some(item);
    };
    let index = first
        .strip_prefix('[')
        .and_then(|i| i.strip_suffix(']'))
        .and_then(|i| i.parse::<usize>().ok());
    let Some(index) = index else {
        return lookup(item.get(first)?, rest);
    };
    let table = item.as_array_of_tables()?.get(index)?;
    match rest.split_first() {
        Some((key, rest)) => lookup(table.get(key)?, rest),
        None => Some(item),
    }
}

/// Whether `doc` says `value` (TOML, as written) at `path`.
fn says(doc: &toml_edit::DocumentMut, path: &[&str], value: &str) -> bool {
    lookup(doc.as_item(), path).is_some_and(|item| item.to_string().trim() == value)
}

/// Whether `doc` has nothing at `path`.
fn lacks(doc: &toml_edit::DocumentMut, path: &[&str]) -> bool {
    lookup(doc.as_item(), path).is_none()
}

/// Run what's pending in the main loop.
fn iterate() {
    let context = glib::MainContext::default();
    while context.iteration(false) {}
}

fn until(what: &str, done: impl Fn() -> bool) {
    let started = Instant::now();
    loop {
        iterate();
        if done() {
            return;
        }
        assert!(started.elapsed() < TIMEOUT, "no {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// `widget` and every widget under it, dialogs presented over it included.
fn descendants(widget: &gtk::Widget) -> Vec<gtk::Widget> {
    let mut all = vec![widget.clone()];
    let mut child = widget.first_child();
    while let Some(c) = child {
        all.extend(descendants(&c));
        child = c.next_sibling();
    }
    all
}

/// Every widget of type `T` under `root`.
fn all<T: IsA<gtk::Widget>>(root: &gtk::Widget) -> Vec<T> {
    descendants(root)
        .into_iter()
        .filter_map(|w| w.downcast::<T>().ok())
        .collect()
}

/// The titles of the rows under `root`, for a failure's message.
fn titles(root: &gtk::Widget) -> Vec<String> {
    all::<adw::PreferencesRow>(root)
        .iter()
        .map(|r| r.title().to_string())
        .collect()
}

/// The one row of type `T` titled `title` under `root`, once it's there.
fn row<T: IsA<adw::PreferencesRow> + IsA<gtk::Widget>>(root: &gtk::Widget, title: &str) -> T {
    let started = Instant::now();
    loop {
        iterate();
        let found: Vec<T> = all::<T>(root)
            .into_iter()
            .filter(|r| r.title() == title && r.is_mapped())
            .collect();
        match found.len() {
            1 => return found.into_iter().next().unwrap(),
            0 if started.elapsed() < TIMEOUT => std::thread::sleep(Duration::from_millis(5)),
            n => panic!("{n} rows titled {title:?}; the rows: {:?}", titles(root)),
        }
    }
}

/// The group under `root` whose title holds `title`.
fn group(root: &gtk::Widget, title: &str) -> gtk::Widget {
    let started = Instant::now();
    loop {
        iterate();
        let found = all::<adw::PreferencesGroup>(root)
            .into_iter()
            .find(|g| g.title().contains(title) && g.is_mapped());
        if let Some(group) = found {
            return group.upcast();
        }
        let groups: Vec<String> = all::<adw::PreferencesGroup>(root)
            .iter()
            .map(|g| g.title().to_string())
            .collect();
        assert!(
            started.elapsed() < TIMEOUT,
            "no group titled {title:?}; the groups: {groups:?}"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The items of a combo row, as shown.
fn items(row: &adw::ComboRow) -> Vec<String> {
    let model = row.model().unwrap();
    (0..model.n_items())
        .map(|i| {
            model
                .item(i)
                .and_downcast::<gtk::StringObject>()
                .unwrap()
                .string()
                .to_string()
        })
        .collect()
}

/// Pick `item` in `row`, as a person does from its list.
fn pick(row: &adw::ComboRow, item: &str) {
    let items = items(row);
    let index = items
        .iter()
        .position(|i| i == item)
        .unwrap_or_else(|| panic!("no {item:?} in {:?}: {items:?}", row.title()));
    row.set_selected(index as u32);
    iterate();
}

/// A key of the user's (Shift, through Pila's control socket) to `widget`'s
/// window, which has the keyboard, once it has had it: a list or menu opens
/// only on the user's input (a popup grab takes its serial), and the cases
/// drive the widgets themselves.
fn users_key(widget: &impl IsA<gtk::Widget>) {
    use std::io::{BufRead, Write};
    let window = widget.root().expect("a widget shown in a window");
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let got = std::rc::Rc::new(std::cell::Cell::new(false));
    keys.connect_key_pressed({
        let got = got.clone();
        move |_, _, _, _| {
            got.set(true);
            glib::Propagation::Proceed
        }
    });
    window.add_controller(keys.clone());
    let runtime = std::env::var("XDG_RUNTIME_DIR").unwrap();
    let display = std::env::var("WAYLAND_DISPLAY").unwrap();
    let socket = Path::new(&runtime).join(format!("{display}.control"));
    let mut control = std::os::unix::net::UnixStream::connect(socket).unwrap();
    control
        .write_all(b"{\"cmd\":\"key\",\"key\":\"Shift_L\",\"state\":\"tap\"}\n")
        .unwrap();
    let mut response = String::new();
    std::io::BufReader::new(control)
        .read_line(&mut response)
        .unwrap();
    assert!(response.contains("\"ok\":true"), "{response}");
    until("the user's key", || got.get());
    window.remove_controller(&keys);
}

/// The item shown in `row`.
fn shown(row: &adw::ComboRow) -> String {
    items(row)[row.selected() as usize].clone()
}

/// The button under `root` whose label or tooltip is `name`, sensitive:
/// pressed.
fn press(root: &gtk::Widget, name: &str) {
    let button = find_button(root, name);
    assert!(button.is_sensitive(), "{name:?} can't be pressed");
    button.emit_clicked();
    iterate();
}

fn find_button(root: &gtk::Widget, name: &str) -> gtk::Button {
    let started = Instant::now();
    loop {
        iterate();
        let found = all::<gtk::Button>(root).into_iter().find(|b| {
            b.is_mapped()
                && (b.label().as_deref() == Some(name)
                    || b.tooltip_text().as_deref() == Some(name)
                    || all::<adw::ButtonContent>(b.upcast_ref())
                        .iter()
                        .any(|c| c.label() == name)
                    || all::<gtk::Label>(b.upcast_ref())
                        .iter()
                        .any(|l| l.label() == name))
        });
        if let Some(button) = found {
            return button;
        }
        assert!(started.elapsed() < TIMEOUT, "no button {name:?}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The dialog of type `T` shown now, once it is.
fn dialog<T: IsA<adw::Dialog> + IsA<gtk::Widget>>(root: &gtk::Widget) -> T {
    let started = Instant::now();
    loop {
        iterate();
        if let Some(dialog) = all::<T>(root).into_iter().find(|d| d.is_mapped()) {
            return dialog;
        }
        assert!(started.elapsed() < TIMEOUT, "no dialog");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn no_dialog(root: &gtk::Widget) {
    until("the dialog closed", || {
        all::<adw::Dialog>(root).iter().all(|d| !d.is_mapped())
    });
}

/// Type `text` in the entry row titled `title` under `root`.
fn type_in(root: &gtk::Widget, title: &str, text: &str) {
    let entry: adw::EntryRow = row(root, title);
    entry.set_text(text);
    iterate();
}

// The keyboard and mouse page.

fn layout_label(name: &str) -> String {
    let registry = xkb::registry().unwrap();
    registry.layout(name).unwrap().description.clone()
}

/// Layouts added, a variant chosen, one moved up, then each taken out:
/// `layout` and `variant` follow, as Pila takes them (the keymap made).
fn keyboard_layouts() {
    let page = Shown::page("input", "# Mine.\n");
    let root = page.root();
    row::<adw::ActionRow>(&root, "None chosen");
    let (german, french) = (layout_label("de"), layout_label("fr"));

    pick(&row(&root, "Add a layout"), &german);
    page.wait_file("layout de", |d| {
        says(d, &["keyboard", "layout"], "\"de\"") && lacks(d, &["keyboard", "variant"])
    });
    pick(&row(&root, "Add a layout"), &french);
    page.wait_file("layouts de,fr", |d| {
        says(d, &["keyboard", "layout"], "\"de,fr\"")
    });

    // A variant of the first: the second's stays its standard one.
    let first: adw::ComboRow = row(&root, &german);
    assert_eq!(shown(&first), "Standard");
    let variant = items(&first)[1].clone();
    pick(&first, &variant);
    page.wait_file("de's variant", |d| {
        lookup(d.as_item(), &["keyboard", "variant"]).is_some_and(|v| {
            let v = v.as_str().unwrap_or_default();
            v.ends_with(',') && v.len() > 1
        })
    });
    let variant_name = page.value(&["keyboard", "variant"]).unwrap();
    let variant_name = variant_name.trim_matches('"').trim_end_matches(',');

    // French first: the variant goes with German.
    let second = row::<adw::ComboRow>(&root, &french);
    press(second.upcast_ref(), "First, for Pila's start");
    page.wait_file("fr first", |d| {
        says(d, &["keyboard", "layout"], "\"fr,de\"")
            && says(d, &["keyboard", "variant"], &format!("\",{variant_name}\""))
    });

    // A variant of French's too: German's stays.
    let french_row: adw::ComboRow = row(&root, &french);
    let french_variant = items(&french_row)[1].clone();
    pick(&french_row, &french_variant);
    page.wait_file("both variants", |d| {
        lookup(d.as_item(), &["keyboard", "variant"]).is_some_and(|v| {
            let v = v.as_str().unwrap_or_default();
            let (fr, de) = v.split_once(',').unwrap_or_default();
            !fr.is_empty() && de == variant_name
        })
    });

    let french_row = row::<adw::ComboRow>(&root, &french);
    press(french_row.upcast_ref(), "Take out");
    page.wait_file("de alone, its variant kept", |d| {
        says(d, &["keyboard", "layout"], "\"de\"")
            && says(d, &["keyboard", "variant"], &format!("\"{variant_name}\""))
    });
    let german_row = row::<adw::ComboRow>(&root, &german);
    press(german_row.upcast_ref(), "Take out");
    page.wait_file("no layout", |d| {
        lacks(d, &["keyboard", "layout"]) && lacks(d, &["keyboard", "variant"])
    });
    row::<adw::ActionRow>(&root, "None chosen");
    assert!(page.text().starts_with("# Mine.\n"), "{}", page.text());
}

/// Removing the last layout, variant, or option when an included file sets it
/// writes `""` in the config file so the included value is overridden rather
/// than coming back.
fn keyboard_clears_included_values() {
    let page = Shown::page_with_files(
        "input",
        "include = [\"kb.toml\"]\n",
        &[(
            "kb.toml",
            "[keyboard]\nlayout = \"de\"\nvariant = \"nodeadkeys\"\noptions = \"caps:escape\"\n",
        )],
    );
    let root = page.root();
    let german = layout_label("de");
    let german_row = row::<adw::ComboRow>(&root, &german);
    press(german_row.upcast_ref(), "Take out");
    page.wait_file("included layout and variant cleared", |d| {
        says(d, &["keyboard", "layout"], "\"\"") && says(d, &["keyboard", "variant"], "\"\"")
    });
    row::<adw::ActionRow>(&root, "None chosen");

    let caps_title = xkb::registry()
        .unwrap()
        .option_group("caps")
        .unwrap()
        .description
        .clone();
    pick(
        &row::<adw::ComboRow>(&root, &caps_title),
        "The layout's own",
    );
    page.wait_file("included options cleared", |d| {
        says(d, &["keyboard", "options"], "\"\"")
    });
}

/// An option chosen in one group keeps the others' and the file's own;
/// "The layout's own" takes a group's out.
/// A layout's variant found by a word inside its description, as a person
/// looks for "AltGr" among US's many "English (...)" variants, then chosen.
fn keyboard_variant_search() {
    let page = Shown::page("input", "[keyboard]\nlayout = \"us\"\n");
    let root = page.root();
    let row: adw::ComboRow = row(&root, &layout_label("us"));
    let registry = xkb::registry().unwrap();
    let altgr = registry
        .layout("us")
        .unwrap()
        .variants
        .iter()
        .find(|v| v.name == "altgr-intl")
        .unwrap()
        .description
        .clone();
    users_key(&row);
    WidgetExt::activate(&row);
    let list: gtk::Widget = row.clone().upcast();
    until("the variants' search", || {
        all::<gtk::SearchEntry>(&list).iter().any(|e| e.is_mapped())
    });
    let entry = all::<gtk::SearchEntry>(&list).into_iter().next().unwrap();
    for word in ["altgr", "AltGr dead", "intl"] {
        entry.set_text(word);
        until(&format!("{altgr:?} listed for {word:?}"), || {
            all::<gtk::Label>(&list)
                .iter()
                .any(|l| l.is_mapped() && l.label() == altgr)
        });
    }
    entry.set_text("");
    pick(&row, &altgr);
    page.wait_file("the AltGr variant", |d| {
        says(d, &["keyboard", "layout"], "\"us\"")
            && says(d, &["keyboard", "variant"], "\"altgr-intl\"")
    });
}

/// A variant added straight from "Add a layout", its row then saying it's
/// the variant; a plain layout after it keeps the variants paired.
fn keyboard_add_variant() {
    let page = Shown::page("input", "# Mine.\n");
    let root = page.root();
    let registry = xkb::registry().unwrap();
    let altgr = registry
        .layout("us")
        .unwrap()
        .variants
        .iter()
        .find(|v| v.name == "altgr-intl")
        .unwrap()
        .description
        .clone();
    let add: adw::ComboRow = row(&root, "Add a layout");
    pick(&add, &altgr);
    page.wait_file("us with its AltGr variant", |d| {
        says(d, &["keyboard", "layout"], "\"us\"")
            && says(d, &["keyboard", "variant"], "\"altgr-intl\"")
    });
    let us: adw::ComboRow = row(&root, &layout_label("us"));
    assert_eq!(shown(&us), altgr);
    assert_eq!(us.subtitle().as_deref(), Some("Variant"));

    let add: adw::ComboRow = row(&root, "Add a layout");
    pick(&add, &layout_label("de"));
    page.wait_file("us's variant, then de's standard one", |d| {
        says(d, &["keyboard", "layout"], "\"us,de\"")
            && says(d, &["keyboard", "variant"], "\"altgr-intl,\"")
    });
    let de: adw::ComboRow = row(&root, &layout_label("de"));
    assert_eq!(shown(&de), "Standard");
}

fn keyboard_options() {
    let page = Shown::page(
        "input",
        "[keyboard]\noptions = \"compose:ralt,terminate:ctrl_alt_bksp\"\n",
    );
    let root = page.root();
    let registry = xkb::registry().unwrap();
    let title = |prefix: &str| registry.option_group(prefix).unwrap().description.clone();
    let description = |name: &str| {
        registry
            .option_group(name.split(':').next().unwrap())
            .unwrap()
            .options
            .iter()
            .find(|o| o.name == name)
            .unwrap()
            .description
            .clone()
    };
    assert!(keyboard::SHOWN_OPTION_GROUPS.contains(&"grp"));

    let compose: adw::ComboRow = row(&root, &title("compose"));
    assert_eq!(shown(&compose), description("compose:ralt"));
    let switching: adw::ComboRow = row(&root, &title("grp"));
    assert_eq!(shown(&switching), "The layout's own");

    pick(&switching, &description("grp:alt_shift_toggle"));
    page.wait_file("a switching option added", |d| {
        let options = lookup(d.as_item(), &["keyboard", "options"])
            .and_then(|v| v.as_str())
            .map(|v| keyboard::options(Some(v)))
            .unwrap_or_default();
        let mut options: Vec<&str> = options.iter().map(String::as_str).collect();
        options.sort_unstable();
        options
            == [
                "compose:ralt",
                "grp:alt_shift_toggle",
                "terminate:ctrl_alt_bksp",
            ]
    });
    pick(&compose, "The layout's own");
    page.wait_file("compose taken out", |d| {
        let options = lookup(d.as_item(), &["keyboard", "options"])
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        !options.contains("compose:") && options.contains("grp:alt_shift_toggle")
    });
}

// The rules page.

/// A window rule added from an app id, given something to do, shown in the
/// list as it is, then removed: by its own place, when another follows.
fn rules_window_rules() {
    let page = Shown::page("rules", "# Mine.\n");
    let root = page.root();
    let windows = group(&root, "Window rules");
    row::<adw::ActionRow>(&windows, "None");

    for app_id in ["foot", "kitty"] {
        // Made again after each change.
        let windows = group(&root, "Window rules");
        press(&windows, "Add a window rule");
        let ask: adw::AlertDialog = dialog(&root);
        assert!(
            !find_button(ask.upcast_ref(), "Add").is_sensitive(),
            "Add before anything is typed"
        );
        type_in(ask.upcast_ref(), "App id", app_id);
        press(ask.upcast_ref(), "Add");
        let index = if app_id == "foot" { "[0]" } else { "[1]" };
        page.wait_file(app_id, |d| {
            says(
                d,
                &["window-rule", index, "app-id"],
                &format!("\"{app_id}\""),
            )
        });
        // The rule's own dialog opens on it.
        let edit: adw::Dialog = dialog(&root);
        assert_eq!(edit.title(), "Window rule");
        if app_id == "foot" {
            pick(&row(edit.upcast_ref(), "Open maximized"), "On");
            page.wait_file("foot opens maximized", |d| {
                says(d, &["window-rule", "[0]", "open-maximized"], "true")
            });
        }
        edit.close();
        no_dialog(&root);
    }

    let windows = group(&root, "Window rules");
    let foot: adw::ActionRow = row(&windows, "foot");
    assert_eq!(foot.subtitle().as_deref(), Some("Open maximized"));
    let kitty: adw::ActionRow = row(&windows, "kitty");
    assert_eq!(kitty.subtitle().as_deref(), Some("Does nothing yet"));

    // The first removed: the second, now first, is the one left.
    foot.emit_activate();
    let edit: adw::Dialog = dialog(&root);
    press(edit.upcast_ref(), "Remove the rule");
    page.wait_file("kitty's rule alone", |d| {
        says(d, &["window-rule", "[0]", "app-id"], "\"kitty\"")
            && lacks(d, &["window-rule", "[1]"])
            && lacks(d, &["window-rule", "[0]", "open-maximized"])
    });
    no_dialog(&root);
    let windows = group(&root, "Window rules");
    row::<adw::ActionRow>(&windows, "kitty");
    assert!(page.text().starts_with("# Mine.\n"), "{}", page.text());
}

/// A rule for a desktop tool, by its namespace.
fn rules_layer_rule() {
    let page = Shown::page("rules", "");
    let root = page.root();
    let layers = group(&root, "Bars, launchers and notifications");
    press(&layers, "Add a tool rule");
    let ask: adw::AlertDialog = dialog(&root);
    type_in(ask.upcast_ref(), "Namespace", "waybar");
    press(ask.upcast_ref(), "Add");
    page.wait_file("waybar's rule", |d| {
        says(d, &["layer-rule", "[0]", "namespace"], "\"waybar\"")
    });
    let edit: adw::Dialog = dialog(&root);
    edit.close();
    no_dialog(&root);
    let layers = group(&root, "Bars, launchers and notifications");
    row::<adw::ActionRow>(&layers, "waybar");
}

/// A program allowed by its full path (a name alone can't be), then
/// refused, then taken out of the list.
fn rules_programs() {
    let page = Shown::page("rules", "");
    let root = page.root();
    let programs = group(&root, "Programs");
    press(&programs, "Add a program");
    let ask: adw::AlertDialog = dialog(&root);
    type_in(ask.upcast_ref(), "Program", "grim");
    assert!(
        !find_button(ask.upcast_ref(), "Allow").is_sensitive(),
        "Allow for a name without its path"
    );
    type_in(ask.upcast_ref(), "Program", "/usr/bin/grim");
    press(ask.upcast_ref(), "Allow");
    page.wait_file("grim allowed", |d| {
        says(
            d,
            &["capture-rule", "[0]", "executable"],
            "\"/usr/bin/grim\"",
        ) && says(d, &["capture-rule", "[0]", "access"], "\"allow\"")
    });
    no_dialog(&root);

    let programs = group(&root, "Programs");
    let grim: adw::ComboRow = row(&programs, "/usr/bin/grim");
    assert_eq!(shown(&grim), "Allow");
    pick(&grim, "Refuse");
    page.wait_file("grim refused", |d| {
        says(d, &["capture-rule", "[0]", "access"], "\"deny\"")
    });
    let programs = group(&root, "Programs");
    let grim: adw::ComboRow = row(&programs, "/usr/bin/grim");
    press(grim.upcast_ref(), "Remove");
    page.wait_file("no program", |d| lacks(d, &["capture-rule"]));
}

/// A remembered share is found by the search before its page is shown.
fn search_remembered_share() {
    let shown = Shown::window("");
    search(&shown, "browser");
    results(&shown, |found| {
        found
            .iter()
            .any(|(title, place)| title == "Browser" && place.contains("Remembered screen shares"))
    });
}

/// The screen shares apps remembered, listed by app with what they share;
/// one forgotten is gone from the list, and from Pila's.
fn rules_screen_shares() {
    let page = Shown::page("rules", "");
    let root = page.root();
    let shares = group(&root, "Remembered screen shares");
    let browser: adw::ActionRow = row(&shares, "Browser");
    assert_eq!(browser.subtitle().as_deref(), Some("Window: notes.txt"));
    let recorder: adw::ActionRow = row(&shares, "Recorder");
    assert_eq!(recorder.subtitle().as_deref(), Some("Monitor HEADLESS-1"));
    press(recorder.upcast_ref(), "Forget");
    until("the recorder's share gone", || {
        all::<adw::ActionRow>(&shares)
            .iter()
            .all(|r| r.title() != "Recorder")
    });
    row::<adw::ActionRow>(&shares, "Browser");
    let left: Vec<String> = pila_settings_model::ipc::screen_shares()
        .unwrap()
        .into_iter()
        .map(|s| s.app)
        .collect();
    assert_eq!(left, ["Browser"]);
    assert!(page.text().is_empty(), "the file changed: {}", page.text());
}

// The window's size.

/// A window kept at `file`'s size, shown: once it's mapped.
fn sized_window(file: &Path) -> adw::Window {
    let window = adw::Window::new();
    window::keep_size(&window, Some(file.to_path_buf()));
    window.present();
    until("the window mapped", || window.is_mapped());
    window
}

/// The first time, the window opens at the size that fits the monitors;
/// closed, its size is kept and it opens at it again, maximized if it was;
/// a size kept on a larger monitor is made to fit these.
fn window_size_kept() {
    let dir =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("window-size-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let file = dir.join("window.json");

    let window = sized_window(&file);
    assert_eq!(window.default_size(), (860, 620));
    window.set_default_size(700, 500);
    window.close();
    iterate();
    let window = sized_window(&file);
    assert_eq!(window.default_size(), (700, 500));
    assert!(!window.is_maximized());
    window.maximize();
    until("maximized", || window.is_maximized());
    window.close();
    iterate();
    let window = sized_window(&file);
    until("maximized again", || window.is_maximized());
    assert_eq!(
        window.default_size(),
        (700, 500),
        "the size it goes back to"
    );
    window.destroy();

    // Kept on a larger monitor: made to fit the smaller of these
    // (1280×800), a bar's room left.
    std::fs::write(
        &file,
        r#"{"width": 2400, "height": 1300, "maximized": false}"#,
    )
    .unwrap();
    let window = sized_window(&file);
    assert_eq!(window.default_size(), (1280 - 64, 800 - 96));
    window.destroy();
    let _ = std::fs::remove_dir_all(&dir);
}

/// The language the cases run in, as a locale's name: English, but in the
/// run of its own that `window_titles_whole` starts for each other language
/// (a process has one).
const LANGUAGE: &str = "PAGES_LANGUAGE";

/// At the size the window first opens at, no title is cut short on any page:
/// the window's, the pages' and their groups', beside their buttons; in
/// every language there's a catalog of.
fn window_titles_whole() {
    if std::env::var_os(LANGUAGE).is_none() {
        for catalog in std::fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../po"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|e| e == "po"))
        {
            let language = catalog.file_stem().unwrap().to_str().unwrap();
            let run = Command::new(std::env::current_exe().unwrap())
                .arg("window_titles_whole")
                .env(LANGUAGE, format!("{language}.UTF-8"))
                .output()
                .unwrap();
            assert!(
                run.status.success(),
                "in {language}:\n{}{}",
                String::from_utf8_lossy(&run.stdout),
                String::from_utf8_lossy(&run.stderr)
            );
        }
    }
    let shown = Shown::window("");
    let size = window_size::DEFAULT;
    shown.window.set_default_size(size.width, size.height);
    until("the first size", || {
        (shown.window.width(), shown.window.height()) == (size.width, size.height)
    });
    let root = shown.root();
    let pages: gtk::ListBox = all::<gtk::ListBox>(&root)
        .into_iter()
        .find(|list| list.has_css_class("navigation-sidebar") && list.is_mapped())
        .unwrap();
    let mut cut = Vec::new();
    for (index, page) in PAGES.iter().enumerate() {
        pages.select_row(pages.row_at_index(index as i32).as_ref());
        let stack: gtk::Stack = all::<gtk::Stack>(&root)
            .into_iter()
            .find(|stack| stack.child_by_name(page.id).is_some())
            .unwrap();
        until("the page alone", || {
            stack.visible_child_name().as_deref() == Some(page.id) && !stack.is_transition_running()
        });
        // A row's texts are left out: a long value is shortened there.
        let titles: Vec<gtk::Label> = all::<gtk::Label>(&root)
            .into_iter()
            .filter(|l| l.is_mapped() && l.ancestor(adw::PreferencesRow::static_type()).is_none())
            .collect();
        assert!(titles.len() > PAGES.len(), "the titles of {}", page.id);
        cut.extend(
            titles
                .iter()
                .filter(|l| l.layout().is_ellipsized())
                .map(|l| (page.id, l.text().to_string())),
        );
    }
    assert!(cut.is_empty(), "titles cut short: {cut:?}");
}

// The displays page: two monitors, one known by make, model and serial,
// the other by its connector alone.

const DESK: &str = "\"GSM 27GL850 A1\"";
const LAPTOP: &str = "\"HEADLESS-2\"";

/// The `[[output]]` section named `name` in `doc`.
fn output<'a>(doc: &'a toml_edit::DocumentMut, name: &str) -> Option<&'a toml_edit::Table> {
    doc.get("output")?
        .as_array_of_tables()?
        .iter()
        .find(|t| t.get("name").is_some_and(|n| n.to_string().trim() == name))
}

fn output_says(doc: &toml_edit::DocumentMut, name: &str, key: &str, value: &str) -> bool {
    output(doc, name)
        .and_then(|t| t.get(key))
        .is_some_and(|v| v.to_string().trim() == value)
}

fn output_lacks(doc: &toml_edit::DocumentMut, name: &str, key: &str) -> bool {
    output(doc, name).is_none_or(|t| t.get(key).is_none())
}

fn monitor(root: &gtk::Widget, name: &str) -> gtk::Widget {
    group(root, name)
}

/// The keep-or-go-back question, answered.
fn answer(root: &gtk::Widget, keep: bool) {
    let ask: adw::AlertDialog = dialog(root);
    assert_eq!(
        ask.heading().as_deref(),
        Some("Keep these display settings?")
    );
    press(ask.upcast_ref(), if keep { "Keep" } else { "Go back" });
    no_dialog(root);
}

/// A change kept, then another at once: the new question counts down from
/// the start once a second, not also on the first one's clock.
fn displays_countdown_after_a_quick_second_change() {
    let page = Shown::page("displays", "");
    let root = page.root();
    let desk = monitor(&root, "27GL850");
    pick(&row(&desk, "Scale"), "150%");
    page.wait_file("the desk's scale", |d| output_says(d, DESK, "scale", "1.5"));
    answer(&root, true);
    let desk = monitor(&root, "27GL850");
    pick(&row(&desk, "Scale"), "200%");
    let started = Instant::now();
    let ask: adw::AlertDialog = dialog(&root);
    while started.elapsed() < Duration::from_millis(3500) {
        iterate();
        std::thread::sleep(Duration::from_millis(10));
    }
    let body = ask.body();
    let left: u32 = body
        .split_whitespace()
        .find_map(|w| w.parse().ok())
        .unwrap_or_else(|| panic!("no seconds in {body:?}"));
    assert!(left >= 11, "{left} s left after 3.5 s: {body:?}");
    answer(&root, true);
}

/// A scale and a mode kept: written in the monitor's own section, by make,
/// model and serial.
fn displays_kept() {
    let page = Shown::page("displays", "# Mine.\n");
    let root = page.root();
    let desk = monitor(&root, "27GL850");
    pick(&row(&desk, "Scale"), "150%");
    page.wait_file("the desk's scale", |d| output_says(d, DESK, "scale", "1.5"));
    answer(&root, true);

    let laptop = monitor(&root, "HEADLESS-2");
    let resolution: adw::ComboRow = row(&laptop, "Resolution");
    let size = items(&resolution)
        .into_iter()
        .skip(1)
        .find(|s| s != "1920 × 1080")
        .expect("another size");
    pick(&resolution, &size);
    let (w, h) = size.split_once(" × ").unwrap();
    let mode = format!("\"{w}x{h}\"");
    page.wait_file("the laptop's size", |d| {
        output_says(d, LAPTOP, "mode", &mode)
    });
    answer(&root, true);
    // A rate of that size: the mode with it.
    let laptop = monitor(&root, "HEADLESS-2");
    let refresh: adw::ComboRow = row(&laptop, "Refresh rate");
    let rate = items(&refresh)[1].clone();
    pick(&refresh, &rate);
    let hz = rate.trim_end_matches(" Hz").to_string();
    let with_rate = format!("\"{w}x{h}@{hz}\"");
    page.wait_file("the laptop's rate", |d| {
        output_says(d, LAPTOP, "mode", &with_rate)
    });
    answer(&root, true);

    // Kept: still there a while later, the desk's scale too.
    for _ in 0..40 {
        iterate();
        std::thread::sleep(Duration::from_millis(25));
    }
    let doc: toml_edit::DocumentMut = page.text().parse().unwrap();
    assert!(output_says(&doc, DESK, "scale", "1.5"), "{doc}");
    assert!(output_says(&doc, LAPTOP, "mode", &with_rate), "{doc}");
    assert!(page.text().starts_with("# Mine.\n"), "{}", page.text());
}

/// Two risky changes, then "Go back": both taken back, the file as it was.
fn displays_gone_back() {
    let before = "# Mine.\n[[output]]\nname = \"HEADLESS-2\"\nscale = 2\n";
    let page = Shown::page("displays", before);
    let root = page.root();
    let laptop = monitor(&root, "HEADLESS-2");
    assert_eq!(shown(&row(&laptop, "Scale")), "200%");
    pick(&row(&laptop, "Rotation"), "Turned left");
    page.wait_file("turned", |d| output_says(d, LAPTOP, "transform", "\"90\""));
    // Asked again, the same question: one answer for both.
    let laptop = monitor(&root, "HEADLESS-2");
    pick(&row(&laptop, "Scale"), "100%");
    page.wait_file("scale 1", |d| output_lacks(d, LAPTOP, "scale"));
    answer(&root, false);
    page.wait_file("both back", |d| {
        output_says(d, LAPTOP, "scale", "2") && output_lacks(d, LAPTOP, "transform")
    });
}

/// Left unanswered: closing the question, as its countdown does at 0, takes
/// the change back.
fn displays_unanswered() {
    let page = Shown::page("displays", "");
    let root = page.root();
    let desk = monitor(&root, "27GL850");
    let on: adw::SwitchRow = row(&desk, "On");
    on.set_active(false);
    iterate();
    page.wait_file("the desk off", |d| output_says(d, DESK, "enabled", "false"));
    let ask: adw::AlertDialog = dialog(&root);
    ask.close();
    no_dialog(&root);
    page.wait_file("the desk on again", |d| output_lacks(d, DESK, "enabled"));
}

/// One main monitor: choosing another takes the first's choice out.
fn displays_main_monitor() {
    let page = Shown::page("displays", "");
    let root = page.root();
    let main = "Main monitor for X11 apps";
    let desk = monitor(&root, "27GL850");
    row::<adw::SwitchRow>(&desk, main).set_active(true);
    page.wait_file("the desk main", |d| output_says(d, DESK, "primary", "true"));
    let laptop = monitor(&root, "HEADLESS-2");
    row::<adw::SwitchRow>(&laptop, main).set_active(true);
    page.wait_file("the laptop main alone", |d| {
        output_says(d, LAPTOP, "primary", "true") && output_lacks(d, DESK, "primary")
    });
    let desk = monitor(&root, "27GL850");
    assert!(!row::<adw::SwitchRow>(&desk, main).is_active());
    let laptop = monitor(&root, "HEADLESS-2");
    row::<adw::SwitchRow>(&laptop, main).set_active(false);
    page.wait_file("none main", |d| {
        output_lacks(d, LAPTOP, "primary") && output_lacks(d, DESK, "primary")
    });
}

// The window's search.

/// The window's split view: its sidebar, and the pages.
fn split(shown: &Shown) -> adw::NavigationSplitView {
    shown.window.content().and_downcast().unwrap()
}

/// Search for `text`: the search opened from its button, if it isn't yet,
/// and `text` typed.
fn search(shown: &Shown, text: &str) {
    let sidebar: gtk::Widget = split(shown).sidebar().unwrap().upcast();
    if !all::<gtk::SearchEntry>(&sidebar)
        .iter()
        .any(|e| e.is_mapped())
    {
        press(&sidebar, "Search");
    }
    until("the search entry", || {
        all::<gtk::SearchEntry>(&sidebar)
            .iter()
            .any(|e| e.is_mapped())
    });
    let entry = all::<gtk::SearchEntry>(&sidebar)
        .into_iter()
        .next()
        .unwrap();
    entry.set_text(text);
}

/// The results shown in the sidebar, title and subtitle, once `done` takes
/// them (the entry waits a moment after typing).
fn results(shown: &Shown, done: impl Fn(&[(String, String)]) -> bool) -> Vec<(String, String)> {
    let sidebar: gtk::Widget = split(shown).sidebar().unwrap().upcast();
    let now = || -> Vec<(String, String)> {
        all::<adw::ActionRow>(&sidebar)
            .iter()
            .filter(|r| r.is_mapped())
            .map(|r| {
                (
                    r.title().to_string(),
                    r.subtitle().unwrap_or_default().to_string(),
                )
            })
            .collect()
    };
    let started = Instant::now();
    loop {
        iterate();
        let found = now();
        if done(&found) {
            return found;
        }
        assert!(
            started.elapsed() < TIMEOUT,
            "not the results wanted: {found:?}"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Whether the sidebar says "No results".
fn says_no_results(shown: &Shown) -> bool {
    let sidebar: gtk::Widget = split(shown).sidebar().unwrap().upcast();
    all::<adw::StatusPage>(&sidebar)
        .iter()
        .any(|p| p.is_mapped() && p.title() == "No results")
}

/// Whether the sidebar shows the pages' list.
fn shows_pages(shown: &Shown) -> bool {
    let sidebar: gtk::Widget = split(shown).sidebar().unwrap().upcast();
    all::<gtk::Label>(&sidebar)
        .iter()
        .any(|l| l.is_mapped() && l.label() == "Rules")
}

/// Pick result `title` with subtitle `place`; then its row, on the page
/// shown, holds the focus.
fn pick_result(shown: &Shown, title: &str, place: &str) -> adw::PreferencesRow {
    let sidebar: gtk::Widget = split(shown).sidebar().unwrap().upcast();
    let result = all::<adw::ActionRow>(&sidebar)
        .into_iter()
        .find(|r| r.is_mapped() && r.title() == title && r.subtitle().as_deref() == Some(place))
        .unwrap_or_else(|| panic!("no result {title:?} in {place:?}"));
    result.emit_activate();
    let pages: gtk::Widget = split(shown).content().unwrap().upcast();
    let focused = || {
        let focus = GtkWindowExt::focus(&shown.window)?;
        all::<adw::PreferencesRow>(&pages).into_iter().find(|r| {
            r.title() == title && (focus == *r.upcast_ref::<gtk::Widget>() || focus.is_ancestor(r))
        })
    };
    until("the row found focused", || focused().is_some());
    focused().unwrap()
}

fn search_finds_a_row() {
    let shown = Shown::window("");
    search(&shown, "repeat rate");
    let found = results(&shown, |r| !r.is_empty());
    assert_eq!(
        found,
        [(
            "Repeat rate (per second)".to_string(),
            "Keyboard and mouse \u{203a} Typing".to_string()
        )]
    );
    pick_result(
        &shown,
        "Repeat rate (per second)",
        "Keyboard and mouse \u{203a} Typing",
    );

    // Far down its page: the page scrolls to it.
    search(&shown, "trackpoint left");
    results(&shown, |r| r.len() == 1);
    let row = pick_result(
        &shown,
        "Left-handed",
        "Keyboard and mouse \u{203a} Trackpoint",
    );
    let scrolled: gtk::ScrolledWindow = row
        .ancestor(gtk::ScrolledWindow::static_type())
        .and_downcast()
        .unwrap();
    until("the page scrolled to the row", || {
        scrolled.vadjustment().value() > 0.0
    });
}

fn search_every_page() {
    let shown = Shown::window("[keyboard]\nlayout = \"us,de\"\n");
    // By a group's title: the Trackpoint's rows, and the touchpad's row
    // that names it.
    search(&shown, "trackpoint");
    let found = results(&shown, |r| !r.is_empty());
    let trackpoint = "Keyboard and mouse \u{203a} Trackpoint";
    assert!(found.contains(&("Left-handed".to_string(), trackpoint.to_string())));
    assert!(found.contains(&(
        "Off while the trackpoint is used".to_string(),
        "Keyboard and mouse \u{203a} Touchpad".to_string()
    )));
    // A shortcut, by what it does.
    search(&shown, "close the window");
    let found = results(&shown, |r| r.iter().any(|(t, _)| t == "Close the window"));
    assert!(
        found
            .iter()
            .any(|(t, p)| t == "Close the window" && p.starts_with("Shortcuts \u{203a} ")),
        "{found:?}"
    );
    // A layout's variant, by its row's tooltip.
    search(&shown, "variant");
    let found = results(&shown, |r| r.iter().any(|(t, _)| t == "German"));
    let layouts = "Keyboard and mouse \u{203a} Layouts".to_string();
    assert_eq!(
        found,
        [
            ("English (US)".to_string(), layouts.clone()),
            ("German".to_string(), layouts)
        ]
    );
    // Each monitor's rows.
    search(&shown, "scale");
    let found = results(&shown, |r| {
        r.iter().filter(|(t, _)| t == "Scale").count() == 2
    });
    assert!(
        found
            .iter()
            .filter(|(t, _)| t == "Scale")
            .all(|(_, p)| p.starts_with("Displays \u{203a} ")),
        "{found:?}"
    );
}

fn search_nothing_found() {
    let shown = Shown::window("");
    search(&shown, "zzzz");
    until("\"No results\"", || says_no_results(&shown));
    search(&shown, "");
    until("the pages' list again", || shows_pages(&shown));
    search(&shown, "repeat rate");
    results(&shown, |r| r.len() == 1);
    // Closed: the pages' list.
    press(&split(&shown).sidebar().unwrap().upcast(), "Search");
    until("the pages' list again", || shows_pages(&shown));
}

/// The arrangement's drawing area under `root`, with its drag gesture.
fn arrangement(root: &gtk::Widget) -> (gtk::DrawingArea, gtk::GestureDrag) {
    let area = all::<gtk::DrawingArea>(&group(root, "Arrangement"))
        .into_iter()
        .next()
        .expect("the arrangement");
    until("the arrangement laid out", || area.width() > 0);
    let controllers = area.observe_controllers();
    let drag = (0..controllers.n_items())
        .find_map(|i| controllers.item(i).and_downcast::<gtk::GestureDrag>())
        .expect("its drag");
    (area, drag)
}

/// A drag in the arrangement from `x`,`y` (widget pixels) by `dx`,`dy`, as
/// the gesture tells it.
fn drag_by(drag: &gtk::GestureDrag, (x, y): (f64, f64), (dx, dy): (f64, f64)) {
    drag.emit_by_name::<()>("drag-begin", &[&x, &y]);
    drag.emit_by_name::<()>("drag-update", &[&(dx / 2.0), &(dy / 2.0)]);
    drag.emit_by_name::<()>("drag-update", &[&dx, &dy]);
    drag.emit_by_name::<()>("drag-end", &[&dx, &dy]);
    iterate();
}

/// A monitor dragged in the arrangement is placed beside the other, and
/// both places written from 0,0; a drag that barely moves it, or that
/// starts beside the monitors, writes nothing.
fn displays_dragged_beside() {
    let page = Shown::page("displays", "# Mine.\n");
    let root = page.root();
    let (area, drag) = arrangement(&root);
    let (w, h) = (f64::from(area.width()), f64::from(area.height()));
    // Side by side, the 1280 wide one left of the 1920 one: the second's
    // middle is right of the area's.
    let second = (w * 0.7, h / 2.0);
    drag_by(&drag, second, (1.0, 0.0));
    drag_by(&drag, (1.0, 1.0), (w / 2.0, 0.0));
    iterate();
    assert_eq!(page.text(), "# Mine.\n", "nothing moved");
    // Dragged left and down: below the first.
    drag_by(&drag, second, (-w * 0.5, h * 0.6));
    page.wait_file("both places, the second below", |d| {
        let place = |name| {
            output(d, name)
                .and_then(|t| t.get("position"))
                .map(|p| p.to_string().trim().to_string())
        };
        let (Some(first), Some(second)) = (place(DESK), place(LAPTOP)) else {
            return false;
        };
        let y = |p: &str| -> i64 {
            p.trim_matches(['[', ']'])
                .split(',')
                .nth(1)
                .unwrap()
                .trim()
                .parse()
                .unwrap()
        };
        (y(&first) == 0 && y(&second) >= 800) || (y(&second) == 0 && y(&first) >= 1080)
    });
}

/// A monitor made smaller in the layout (a scale) takes the one placed
/// beside it along, and "Go back" both back; with no places set, Pila
/// places them, and none is written.
fn displays_neighbor_follows_a_new_size() {
    let placed = "[[output]]\nname = \"GSM 27GL850 A1\"\nposition = [0, 0]\n\n\
                  [[output]]\nname = \"HEADLESS-2\"\nposition = [1280, 0]\n";
    let page = Shown::page("displays", placed);
    let root = page.root();
    pick(&row(&monitor(&root, "27GL850"), "Scale"), "200%");
    page.wait_file("the laptop beside the desk still", |d| {
        output_says(d, DESK, "scale", "2.0")
            && output_says(d, DESK, "position", "[0, 0]")
            && output_says(d, LAPTOP, "position", "[640, 0]")
    });
    pick(&row(&monitor(&root, "27GL850"), "Rotation"), "Turned left");
    page.wait_file("and once turned", |d| {
        output_says(d, LAPTOP, "position", "[400, 0]")
    });
    answer(&root, false);
    page.wait_file("all taken back", |d| {
        output_lacks(d, DESK, "scale") && output_says(d, LAPTOP, "position", "[1280, 0]")
    });
    assert_eq!(page.text(), placed);
    drop(page);

    let page = Shown::page("displays", "");
    let root = page.root();
    pick(&row(&monitor(&root, "27GL850"), "Scale"), "200%");
    page.wait_file("the desk's scale", |d| output_says(d, DESK, "scale", "2.0"));
    assert!(!page.text().contains("position"), "{}", page.text());
    answer(&root, false);
}

/// Variable refresh rate, where the monitor can: on writes it, off takes
/// it out.
fn displays_variable_refresh() {
    let page = Shown::page("displays", "");
    let root = page.root();
    let laptop = monitor(&root, "HEADLESS-2");
    let vrr: adw::SwitchRow = row(&laptop, "Variable refresh rate");
    assert!(!vrr.is_active());
    vrr.set_active(true);
    page.wait_file("on", |d| output_says(d, LAPTOP, "adaptive-sync", "true"));
    let laptop = monitor(&root, "HEADLESS-2");
    let vrr: adw::SwitchRow = row(&laptop, "Variable refresh rate");
    vrr.set_active(false);
    page.wait_file("taken out", |d| output_lacks(d, LAPTOP, "adaptive-sync"));
}

// Rows of any page.

/// The widgets of type `T` in the row titled `title` under `root`.
fn in_row<T: IsA<gtk::Widget>>(root: &gtk::Widget, title: &str) -> Vec<T> {
    let found: adw::PreferencesRow = row(root, title);
    all::<T>(found.upcast_ref())
}

/// "Back to the default" takes the key out of the file; it shows only for a
/// value the file sets.
fn rows_back_to_default() {
    let page = Shown::page("looks", "# Mine.\ngaps = 5  # wide\n");
    let root = page.root();
    let reset = |root: &gtk::Widget| {
        in_row::<gtk::Button>(root, "Gaps")
            .into_iter()
            .find(|b| b.tooltip_text().as_deref() == Some("Back to the default"))
            .unwrap()
    };
    assert!(reset(&root).can_target());
    reset(&root).emit_clicked();
    page.wait_file("gaps taken out", |d| lacks(d, &["gaps"]));
    assert!(page.text().starts_with("# Mine.\n"), "{}", page.text());
    until("the button hidden", || !reset(&root).can_target());
}

/// A value an included file sets says so; changed here, the config gets
/// its own, the include stays.
fn rows_set_in_include() {
    let page = Shown::page_with_files(
        "looks",
        "include = [\"extra.toml\"]\n",
        &[("extra.toml", "gaps = 12\n")],
    );
    let root = page.root();
    let gaps: adw::ActionRow = row(&root, "Gaps");
    assert_eq!(
        gaps.subtitle().as_deref(),
        Some("Set in extra.toml; a change here overrides it")
    );
    let spin = in_row::<gtk::SpinButton>(&root, "Gaps").remove(0);
    assert_eq!(spin.value(), 12.0);
    spin.set_value(20.0);
    page.wait_file("the config's own gaps", |d| {
        says(d, &["gaps"], "20") && says(d, &["include"], "[\"extra.toml\"]")
    });
    let gaps: adw::ActionRow = row(&root, "Gaps");
    until("no longer the include's", || {
        gaps.subtitle().as_deref() == Some("")
    });
}

/// A key an include sets by its old name (`speed`) changed here is saved
/// by its new name in the config file: Pila takes the two as one key, the
/// config file's, and doesn't refuse the file for naming it twice.
fn rows_renamed_in_include() {
    let page = Shown::page_with_files(
        "looks",
        "include = [\"old.toml\"]\n",
        &[("old.toml", "[animations]\nspeed = 2.0\n")],
    );
    let root = page.root();
    let spin = in_row::<gtk::SpinButton>(&root, "Slowness").remove(0);
    assert_eq!(spin.value(), 2.0);
    spin.set_value(3.0);
    page.wait_file("the config's own slowness", |d| {
        says(d, &["animations", "slowness"], "3.0")
    });
}

/// An included file's name is shown as written, `&` and `<` included (the
/// subtitle is markup). Read off the label shown: what `subtitle()` gives
/// back, the markup or its text, differs between libadwaita's versions.
fn rows_include_name_shown_as_written() {
    let page = Shown::page_with_files(
        "looks",
        "include = [\"R&D <1>.toml\"]\n",
        &[("R&D <1>.toml", "gaps = 12\n")],
    );
    let root = page.root();
    let gaps: adw::ActionRow = row(&root, "Gaps");
    let shown: Vec<String> = all::<gtk::Label>(gaps.upcast_ref())
        .iter()
        .map(|l| l.text().to_string())
        .collect();
    let said = "Set in R&D <1>.toml; a change here overrides it";
    assert!(shown.iter().any(|t| t == said), "{shown:?}");
}

/// A number nothing sets by default (a device's pointer speed): its switch
/// sets one from the device's usual value, the spin changes it, the
/// switch off takes it out.
fn rows_optional_number() {
    let page = Shown::page("input", "");
    let root = page.root();
    let mouse = group(&root, "Mouse");
    let switch = in_row::<gtk::Switch>(&mouse, "Pointer speed").remove(0);
    let spin = in_row::<gtk::SpinButton>(&mouse, "Pointer speed").remove(0);
    assert!(!switch.is_active() && !spin.is_sensitive());
    switch.set_active(true);
    page.wait_file("the usual speed", |d| {
        says(d, &["input", "mouse", "accel-speed"], "0.0")
    });
    let mouse = group(&root, "Mouse");
    let spin = in_row::<gtk::SpinButton>(&mouse, "Pointer speed").remove(0);
    assert!(spin.is_sensitive());
    spin.set_value(0.5);
    page.wait_file("faster", |d| {
        says(d, &["input", "mouse", "accel-speed"], "0.5")
    });
    let mouse = group(&root, "Mouse");
    in_row::<gtk::Switch>(&mouse, "Pointer speed")
        .remove(0)
        .set_active(false);
    page.wait_file("the device's own", |d| {
        lacks(d, &["input", "mouse", "accel-speed"])
    });
}

/// A number with more decimals than its field shows, the field focused and
/// left (GTK reads its text again): the file keeps it.
fn rows_number_with_more_decimals_kept() {
    let (shown, store) = page_and_store("input", "[input.mouse]\naccel-speed = 0.333\n");
    let root = shown.root();
    let spin = in_row::<gtk::SpinButton>(&group(&root, "Mouse"), "Pointer speed").remove(0);
    assert_eq!(spin.text(), "0.33");
    spin.update();
    assert_eq!(spin.value(), 0.33, "GTK rounds it to its text");
    let speed = || store.get(&["input", "mouse", "accel-speed"]).0.unwrap();
    assert_eq!(speed().as_float(), Some(0.333));
    // Changed, and changed back: what it says.
    spin.set_value(0.35);
    assert_eq!(speed().as_float(), Some(0.35));
    spin.set_value(0.33);
    assert_eq!(speed().as_float(), Some(0.33));
}

/// An animation: off writes `false`, on again its length, which the spin
/// changes; a file's `true` shows the default length.
fn rows_animation_off() {
    let page = Shown::page("looks", "[animations]\nminimize = true\n");
    let root = page.root();
    let minimize = in_row::<gtk::SpinButton>(&root, "Minimize").remove(0);
    assert!(minimize.value() > 0.0 && minimize.is_sensitive());
    let switch = in_row::<gtk::Switch>(&root, "Window opens").remove(0);
    assert!(switch.is_active());
    switch.set_active(false);
    page.wait_file("off", |d| says(d, &["animations", "window-open"], "false"));
    let spin = in_row::<gtk::SpinButton>(&root, "Window opens").remove(0);
    until("its length greyed", || !spin.is_sensitive());
    in_row::<gtk::Switch>(&root, "Window opens")
        .remove(0)
        .set_active(true);
    let spin = in_row::<gtk::SpinButton>(&root, "Window opens").remove(0);
    let length = spin.value_as_int().to_string();
    page.wait_file("on, its length", |d| {
        says(d, &["animations", "window-open"], &length)
    });
    let spin = in_row::<gtk::SpinButton>(&root, "Window opens").remove(0);
    spin.set_value(310.0);
    page.wait_file("longer", |d| says(d, &["animations", "window-open"], "310"));
}

/// Values the app doesn't offer, as the file has them, are shown and kept:
/// a cursor theme not installed, a button layout of the user's own.
fn rows_odd_file_values() {
    let page = Shown::page(
        "looks",
        "button-layout = \"close:maximize\"\n\n[cursor]\ntheme = \"No-Such-Theme\"\n",
    );
    let root = page.root();
    let theme: adw::ComboRow = row(&root, "Theme");
    assert_eq!(shown(&theme), "No-Such-Theme");
    let buttons: adw::ComboRow = row(&root, "Title bar buttons");
    assert_eq!(shown(&buttons), "close:maximize");
    pick(&theme, "The system's");
    page.wait_file("the system's theme", |d| lacks(d, &["cursor", "theme"]));
    assert!(page.text().contains("button-layout = \"close:maximize\""));
}

/// Rules from an included file: shown by what they match (a title, a
/// tag, every window), said to come from it; a change makes the config's own
/// copy, the include kept. In a rule's dialog: the monitor it opens on,
/// picked from those connected and taken back, and its app id typed.
fn rules_from_an_include() {
    // The monitors, as the displays page hears of them (and keeps).
    {
        let displays = Shown::page("displays", "");
        monitor(&displays.root(), "HEADLESS-2");
    }
    let page = Shown::page_with_files(
        "rules",
        "include = [\"rules.toml\"]\n",
        &[(
            "rules.toml",
            "[[window-rule]]\ntitle = \"Picture-in-Picture\"\nopen-always-on-top = true\n\n\
             [[window-rule]]\ntag = \"video\"\n\n\
             [[window-rule]]\nopen-focused = false\n",
        )],
    );
    let root = page.root();
    let windows = group(&root, "Window rules")
        .downcast::<adw::PreferencesGroup>()
        .unwrap();
    assert_eq!(
        windows.description().as_deref(),
        Some("From rules.toml: a change here makes your config's own copy of these rules.")
    );
    let windows: gtk::Widget = windows.upcast();
    let title: adw::ActionRow = row(&windows, "Title: Picture-in-Picture");
    assert_eq!(title.subtitle().as_deref(), Some("Always on top"));
    let every: adw::ActionRow = row(&windows, "Every window");
    assert_eq!(every.subtitle().as_deref(), Some("Focus when opened"));
    row::<adw::ActionRow>(&windows, "Tag: video").emit_activate();

    let edit: adw::Dialog = dialog(&root);
    let monitor: adw::ComboRow = row(edit.upcast_ref(), "Open on monitor");
    assert_eq!(shown(&monitor), "Not changed by the rule");
    let second = items(&monitor)
        .into_iter()
        .find(|i| i.contains("HEADLESS-2"))
        .expect("the second monitor");
    pick(&monitor, &second);
    page.wait_file("the config's own copy, on the second monitor", |d| {
        says(d, &["window-rule", "[1]", "open-on-output"], LAPTOP)
            && says(
                d,
                &["window-rule", "[0]", "title"],
                "\"Picture-in-Picture\"",
            )
            && says(d, &["include"], "[\"rules.toml\"]")
    });
    let entry = in_row::<gtk::Entry>(edit.upcast_ref(), "App id").remove(0);
    entry.set_text("mpv");
    entry.emit_activate();
    page.wait_file("its app id", |d| {
        says(d, &["window-rule", "[1]", "app-id"], "\"mpv\"")
    });
    // Cleared, it matches on the app id no longer: taken out, not "".
    entry.set_text("");
    entry.emit_activate();
    page.wait_file("no app id", |d| lacks(d, &["window-rule", "[1]", "app-id"]));
    let monitor: adw::ComboRow = row(edit.upcast_ref(), "Open on monitor");
    pick(&monitor, "Not changed by the rule");
    page.wait_file("on no monitor", |d| {
        lacks(d, &["window-rule", "[1]", "open-on-output"])
    });
    edit.close();
    no_dialog(&root);
}

/// The last option taken out takes `options` out of the file.
fn keyboard_last_option_taken_out() {
    let page = Shown::page("input", "[keyboard]\noptions = \"compose:ralt\"\n");
    let root = page.root();
    let registry = xkb::registry().unwrap();
    let title = registry
        .option_group("compose")
        .unwrap()
        .description
        .clone();
    pick(&row(&root, &title), "The layout's own");
    page.wait_file("no options", |d| lacks(d, &["keyboard", "options"]));
}

/// A variant the list doesn't know is shown as written, and kept until
/// another is picked.
fn keyboard_unknown_variant_kept() {
    let page = Shown::page(
        "input",
        "[keyboard]\nlayout = \"us\"\nvariant = \"no-such-variant\"\n",
    );
    let root = page.root();
    let us: adw::ComboRow = row(&root, &layout_label("us"));
    assert_eq!(shown(&us), "no-such-variant");
    pick(&us, "Standard");
    page.wait_file("the standard variant", |d| {
        lacks(d, &["keyboard", "variant"]) || says(d, &["keyboard", "variant"], "\"\"")
    });
}

// The window's banner: what Pila said of a save.

/// A `pila` answering `--check-config --config FILE` with the shell `body`
/// (`$3` the file), in a directory of its own (gone with the process's
/// temporary files).
fn fake_pila(name: &str, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("fake-pila-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("pila");
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

/// The window's banner, once it shows.
fn banner(root: &gtk::Widget) -> adw::Banner {
    let banner = all::<adw::Banner>(root).into_iter().next().unwrap();
    until("the banner shown", || banner.is_revealed());
    banner
}

/// "Shake to find" turned, on the looks page the window opens on.
fn shake(root: &gtk::Widget) -> adw::SwitchRow {
    let row: adw::SwitchRow = row(root, "Shake to find");
    row.set_active(!row.is_active());
    iterate();
    row
}

/// Pila refuses a change: the banner says why on one line (its snippet of
/// the file left out), the file stays; Undo drops the change and shows the
/// file again.
fn window_refused_banner_undo() {
    let refuses = fake_pila(
        "refuses",
        r#"echo "$3: invalid"; echo "  3 | shake-to-find = false"; echo "  |   ^"; echo "a reason"; echo "and another"; exit 1"#,
    );
    let shown = Shown::window_with("# Mine.\n", &refuses);
    let root = shown.root();
    let before = row::<adw::SwitchRow>(&root, "Shake to find").is_active();
    shake(&root);
    let banner = banner(&root);
    assert_eq!(
        banner.title(),
        "Not saved: Pila refuses it. a reason and another"
    );
    assert_eq!(banner.button_label().as_deref(), Some("Undo"));
    assert_eq!(shown.text(), "# Mine.\n");
    banner.emit_by_name::<()>("button-clicked", &[]);
    until("the banner gone", || !banner.is_revealed());
    until("the switch as the file has it", || {
        row::<adw::SwitchRow>(&root, "Shake to find").is_active() == before
    });
    assert_eq!(shown.text(), "# Mine.\n");
}

/// Pila takes a change with a warning: saved, and the banner says the
/// warning, with nothing to undo.
fn window_warning_banner() {
    let warns = fake_pila(
        "warns",
        r#"echo "$3: OK"; echo "warning: an odd thing"; echo "warning: and another""#,
    );
    let shown = Shown::window_with("", &warns);
    let root = shown.root();
    let on = shake(&root).is_active();
    shown.wait_file("shake-to-find written", |d| {
        says(d, &["cursor", "shake-to-find"], &on.to_string())
    });
    let banner = banner(&root);
    assert_eq!(
        banner.title(),
        "Saved; Pila warns: an odd thing and another"
    );
    assert_eq!(banner.button_label(), None);
}

/// Page `id` on `config`, with its store.
fn page_and_store(id: &'static str, config: &str) -> (Shown, Rc<Store>) {
    let kept: Rc<RefCell<Option<Rc<Store>>>> = Rc::default();
    let keep = kept.clone();
    let page = PAGES.iter().find(|p| p.id == id).unwrap();
    let shown = Shown::show_with(id, config, &pila(), |store| {
        *keep.borrow_mut() = Some(store.clone());
        (page.build)(&store).upcast()
    });
    let store = kept.borrow().clone().unwrap();
    (shown, store)
}

/// A page is built again only for a change to what it lists: the
/// Shortcuts page's rows stay through a change of another page's, and a
/// switch on the Rules page through its own (it would lose the focus).
fn pages_rebuilt_only_for_their_own_changes() {
    let (shown, store) = page_and_store("shortcuts", "");
    let root = shown.root();
    let rows = all::<adw::ActionRow>(&root);
    let first = rows.first().expect("a shortcut").clone();
    store.set(&["gaps"], toml_edit::Value::from(3));
    for _ in 0..20 {
        iterate();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(first.root().is_some(), "built again for gaps");
    drop(shown);

    let (shown, _store) = page_and_store("rules", "");
    let root = shown.root();
    let switch: adw::SwitchRow = row(&root, "Show while the screen is captured");
    switch.set_active(!switch.is_active());
    for _ in 0..20 {
        iterate();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(switch.root().is_some(), "built again for its own switch");
}

/// A program's permission removed with a double click: it alone goes, not
/// the next one too (the page is built again only after the click).
fn rules_permission_removed_once() {
    let page = Shown::page(
        "rules",
        "[[capture-rule]]\nexecutable = \"/usr/bin/first\"\naccess = \"allow\"\n\n\
         [[capture-rule]]\nexecutable = \"/usr/bin/second\"\naccess = \"deny\"\n",
    );
    let root = page.root();
    let first: adw::ActionRow = row(&root, "/usr/bin/first");
    let trash = find_button(first.upcast_ref(), "Remove");
    // A click as GTK gives it: none to an insensitive button.
    for _ in 0..2 {
        if trash.is_sensitive() {
            trash.emit_clicked();
        }
    }
    page.wait_file("the first gone", |d| {
        d.get("capture-rule")
            .and_then(|p| p.as_array_of_tables())
            .is_some_and(|p| p.len() == 1)
    });
    assert!(page.text().contains("/usr/bin/second"), "{}", page.text());
}

/// Whether `window` is closed: not among GTK's windows any more (it stays
/// alive while the test holds it).
fn closed(window: &adw::Window) -> bool {
    let window: &gtk::Widget = window.upcast_ref();
    !gtk::Window::list_toplevels().iter().any(|w| w == window)
}

/// The whole window on `config`, checked by `pila`, closing as the app's
/// does (`window::save_before_closing`).
fn closing_window(config: &str, pila: &Path) -> Shown {
    let kept: Rc<RefCell<Option<Rc<Store>>>> = Rc::default();
    let keep = kept.clone();
    let shown = Shown::show_with("closing", config, pila, |store| {
        *keep.borrow_mut() = Some(store.clone());
        window::contents(store).upcast()
    });
    let store = kept.borrow().clone().unwrap();
    window::save_before_closing(None, &shown.window, &store);
    shown
}

/// Closed right after a change, before it's saved: the window goes out of
/// sight, the change is saved, then it closes.
fn window_closed_with_a_change_waiting_saves_it() {
    // Slow to check: the save is still under way just after the close.
    let slow = fake_pila("slow-closing", r#"sleep 1; echo "$3: OK""#);
    let shown = closing_window("", &slow);
    let root = shown.root();
    let on = shake(&root).is_active();
    shown.window.close();
    iterate();
    assert!(!shown.window.is_visible(), "out of sight");
    assert!(!closed(&shown.window), "not closed before it's saved");
    shown.wait_file("shake-to-find written", |d| {
        says(d, &["cursor", "shake-to-find"], &on.to_string())
    });
    until("the window closed", || closed(&shown.window));
}

/// Closed with a change Pila refuses: the window comes back, saying why.
fn window_closed_with_a_refused_change_comes_back() {
    let refuses = fake_pila(
        "refuses-closing",
        r#"echo "$3: invalid"; echo "a reason"; exit 1"#,
    );
    let shown = closing_window("# Mine.\n", &refuses);
    let root = shown.root();
    shake(&root);
    shown.window.close();
    iterate();
    until("the window back", || shown.window.is_visible());
    banner(&root);
    assert!(!closed(&shown.window));
    assert_eq!(shown.text(), "# Mine.\n");
}

/// No `pila` to check with: nothing is written, and the banner says so.
fn window_failed_banner() {
    let missing = Path::new(env!("CARGO_TARGET_TMPDIR")).join("no-such-dir/pila");
    let shown = Shown::window_with("# Mine.\n", &missing);
    let root = shown.root();
    shake(&root);
    let banner = banner(&root);
    let title = banner.title().to_string();
    assert!(
        title.starts_with(&format!("Not saved: can't run {}", missing.display())),
        "{title}"
    );
    assert_eq!(banner.button_label().as_deref(), Some("Undo"));
    assert_eq!(shown.text(), "# Mine.\n");
}

/// Ctrl+F opens the search from anywhere in the window.
fn search_by_ctrl_f() {
    let shown = Shown::window("");
    let split = split(&shown);
    let bar = all::<gtk::SearchBar>(shown.root().upcast_ref())
        .into_iter()
        .next()
        .unwrap();
    assert!(!bar.is_search_mode());
    let controllers = split.observe_controllers();
    let shortcuts = (0..controllers.n_items())
        .find_map(|i| {
            controllers
                .item(i)
                .and_downcast::<gtk::ShortcutController>()
        })
        .expect("the window's shortcuts");
    let ctrl_f = shortcuts
        .item(0)
        .and_downcast::<gtk::Shortcut>()
        .expect("Ctrl+F");
    assert_eq!(
        ctrl_f.trigger().map(|t| t.to_str().to_string()).as_deref(),
        Some("<Control>f")
    );
    ctrl_f
        .action()
        .unwrap()
        .activate(gtk::ShortcutActionFlags::empty(), &split, None);
    iterate();
    assert!(bar.is_search_mode());
}

// The shortcuts page.

/// The keycaps shown under `widget`.
fn keycaps(widget: &gtk::Widget) -> Vec<String> {
    all::<gtk::Label>(widget)
        .iter()
        .filter(|l| l.has_css_class("keycap") && l.is_mapped())
        .map(|l| l.label().to_string())
        .collect()
}

/// The shortcut row titled `title` with the keycaps `caps` (rows of the
/// same action differ by their keys).
fn binding(root: &gtk::Widget, title: &str, caps: &[&str]) -> adw::ActionRow {
    let started = Instant::now();
    loop {
        iterate();
        let found: Vec<adw::ActionRow> = all::<adw::ActionRow>(root)
            .into_iter()
            .filter(|r| r.is_mapped() && r.title() == title && keycaps(r.upcast_ref()) == caps)
            .collect();
        match found.len() {
            1 => return found.into_iter().next().unwrap(),
            0 if started.elapsed() < TIMEOUT => std::thread::sleep(Duration::from_millis(5)),
            n => {
                let rows: Vec<(String, Vec<String>)> = all::<adw::ActionRow>(root)
                    .iter()
                    .filter(|r| r.is_mapped())
                    .map(|r| (r.title().to_string(), keycaps(r.upcast_ref())))
                    .collect();
                panic!("{n} rows {title:?} {caps:?}; the rows: {rows:?}")
            }
        }
    }
}

/// No shortcut row titled `title` with the keycaps `caps`.
fn no_binding(root: &gtk::Widget, title: &str, caps: &[&str]) {
    until(&format!("no row {title:?} {caps:?}"), || {
        !all::<adw::ActionRow>(root)
            .iter()
            .any(|r| r.is_mapped() && r.title() == title && keycaps(r.upcast_ref()) == caps)
    });
}

/// A key pressed and released in `dialog` with `held` down: what its key
/// controller gets (keycode 0: the key is taken as it comes, whatever the
/// keymap).
fn key(dialog: &adw::Dialog, keyval: gtk::gdk::Key, held: gtk::gdk::ModifierType) {
    let controllers = dialog.observe_controllers();
    let keys = (0..controllers.n_items())
        .find_map(|i| {
            controllers
                .item(i)
                .and_downcast::<gtk::EventControllerKey>()
        })
        .expect("the dialog's key controller");
    let _: bool = keys.emit_by_name("key-pressed", &[&keyval, &0u32, &held]);
    keys.emit_by_name::<()>("key-released", &[&keyval, &0u32, &held]);
    iterate();
}

/// The switch row titled `title` under `root`, turned to `on`.
fn turn(root: &gtk::Widget, title: &str, on: bool) {
    let switch: adw::SwitchRow = row(root, title);
    switch.set_active(on);
    iterate();
}

/// A default's keys changed: the new keys do what it did, the old ones
/// nothing (a default, `"none"`), and the page lists it so.
fn shortcuts_change_keys() {
    use gtk::gdk::{Key, ModifierType};
    let page = Shown::page("shortcuts", "");
    let root = page.root();
    binding(&root, "Open a terminal", &["Super", "Enter"]).emit_activate();
    let edit: adw::Dialog = dialog(&root);
    assert_eq!(edit.title(), "Shortcut");
    press(edit.upcast_ref(), "Change");
    key(&edit, Key::F6, ModifierType::SUPER_MASK);
    let keys: adw::ActionRow = row(edit.upcast_ref(), "Keys");
    assert_eq!(keycaps(keys.upcast_ref()), ["Super", "F6"]);
    // Keys another shortcut has: it says which it replaces.
    press(edit.upcast_ref(), "Change");
    assert_eq!(
        keys.subtitle().as_deref(),
        Some("Press the keys; Esc to cancel")
    );
    assert!(
        !find_button(edit.upcast_ref(), "Save").is_sensitive(),
        "while listening"
    );
    key(&edit, Key::d, ModifierType::SUPER_MASK);
    assert_eq!(
        keys.subtitle().as_deref(),
        Some("Replaces \u{201c}Open the launcher\u{201d}")
    );
    press(edit.upcast_ref(), "Change");
    key(&edit, Key::F6, ModifierType::SUPER_MASK);
    press(edit.upcast_ref(), "Save");
    page.wait_file("Mod+F6 opening a terminal, Mod+Return nothing", |d| {
        says(d, &["bindings", "Mod+F6"], "\"terminal\"")
            && says(d, &["bindings", "Mod+Return"], "\"none\"")
    });
    no_dialog(&root);
    binding(&root, "Open a terminal", &["Super", "F6"]);
    // The old keys, taken out, are listed as turned off.
    let off = group(&root, "Turned off");
    binding(&off, "Open a terminal", &["Super", "Enter"]);
}

/// A new shortcut running a command: keys pressed at once (it listens as it
/// opens), the command typed, on the lock screen too; Save waits for both.
/// Then the shortcut removed.
fn shortcuts_add_command() {
    use gtk::gdk::{Key, ModifierType};
    let page = Shown::page("shortcuts", "# Mine.\n");
    let root = page.root();
    press(&group(&root, "Apps and commands"), "Add a shortcut");
    let add: adw::Dialog = dialog(&root);
    assert_eq!(add.title(), "New shortcut");
    key(
        &add,
        Key::F7,
        ModifierType::SUPER_MASK | ModifierType::CONTROL_MASK,
    );
    assert!(
        !find_button(add.upcast_ref(), "Save").is_sensitive(),
        "no command yet"
    );
    type_in(add.upcast_ref(), "Command", "foot --server");
    turn(add.upcast_ref(), "On the lock screen too", true);
    press(add.upcast_ref(), "Save");
    page.wait_file("the command, on the lock screen too", |d| {
        says(
            d,
            &["bindings", "Mod+Ctrl+F7", "action"],
            "\"spawn foot --server\"",
        ) && says(d, &["bindings", "Mod+Ctrl+F7", "allow-when-locked"], "true")
            && lacks(d, &["bindings", "Mod+Ctrl+F7", "repeat"])
    });
    assert!(page.text().starts_with("# Mine.\n"), "{}", page.text());

    let title = "Run foot --server";
    binding(&root, title, &["Super", "Ctrl", "F7"]).emit_activate();
    let edit: adw::Dialog = dialog(&root);
    press(edit.upcast_ref(), "Remove the shortcut");
    page.wait_file("the shortcut gone", |d| {
        lacks(d, &["bindings", "Mod+Ctrl+F7"])
    });
    no_binding(&root, title, &["Super", "Ctrl", "F7"]);
}

/// "Repeat while held", for keys (a tap has none): written with the action,
/// and taken out again when turned off, back to the plain default.
fn shortcuts_repeat_while_held() {
    let page = Shown::page("shortcuts", "");
    let root = page.root();
    binding(&root, "Minimize", &["Super", "N"]).emit_activate();
    let edit: adw::Dialog = dialog(&root);
    turn(edit.upcast_ref(), "Repeat while held", true);
    press(edit.upcast_ref(), "Save");
    page.wait_file("repeating", |d| {
        says(d, &["bindings", "Mod+N", "action"], "\"minimize\"")
            && says(d, &["bindings", "Mod+N", "repeat"], "true")
    });
    binding(&root, "Minimize", &["Super", "N"]).emit_activate();
    let edit: adw::Dialog = dialog(&root);
    turn(edit.upcast_ref(), "Repeat while held", false);
    press(edit.upcast_ref(), "Save");
    page.wait_file("the default again: no line", |d| {
        lacks(d, &["bindings", "Mod+N"])
    });

    // A tap repeats nothing: no such row.
    binding(&root, "Open the launcher", &["Super (tap)"]).emit_activate();
    let tap: adw::Dialog = dialog(&root);
    let repeat: adw::SwitchRow = all::<adw::SwitchRow>(tap.upcast_ref())
        .into_iter()
        .find(|r| r.title() == "Repeat while held")
        .unwrap();
    assert!(!repeat.is_visible());
    press(tap.upcast_ref(), "Cancel");
    no_dialog(&root);
}

/// A modifier pressed and let go alone is a tap: `Alt`; Shift alone is
/// nothing, and a key pressed with a modifier held is a combo.
fn shortcuts_tap_modifier() {
    use gtk::gdk::{Key, ModifierType};
    let page = Shown::page("shortcuts", "");
    let root = page.root();
    press(&group(&root, "Apps and commands"), "Add a shortcut");
    let add: adw::Dialog = dialog(&root);
    let keys: adw::ActionRow = row(add.upcast_ref(), "Keys");
    key(&add, Key::Shift_L, ModifierType::empty());
    assert!(keycaps(keys.upcast_ref()).is_empty(), "Shift alone");
    key(&add, Key::Alt_L, ModifierType::empty());
    assert_eq!(keycaps(keys.upcast_ref()), ["Alt (tap)"]);
    type_in(add.upcast_ref(), "Command", "fuzzel");
    press(add.upcast_ref(), "Save");
    page.wait_file("Alt tapped", |d| {
        says(d, &["bindings", "Alt"], "\"spawn fuzzel\"")
    });
}

/// Esc while it listens keeps the keys it had; Cancel writes nothing.
fn shortcuts_escape_keeps_keys() {
    use gtk::gdk::{Key, ModifierType};
    let page = Shown::page("shortcuts", "# Mine.\n");
    let root = page.root();
    binding(&root, "Maximize or restore", &["Super", "M"]).emit_activate();
    let edit: adw::Dialog = dialog(&root);
    let keys: adw::ActionRow = row(edit.upcast_ref(), "Keys");
    press(edit.upcast_ref(), "Change");
    key(&edit, Key::Escape, ModifierType::empty());
    assert_eq!(keycaps(keys.upcast_ref()), ["Super", "M"]);
    assert!(find_button(edit.upcast_ref(), "Save").is_sensitive());
    // Not listening: keys pressed now aren't taken.
    key(&edit, Key::F8, ModifierType::SUPER_MASK);
    assert_eq!(keycaps(keys.upcast_ref()), ["Super", "M"]);
    pick(&row(edit.upcast_ref(), "Does"), "Minimize");
    press(edit.upcast_ref(), "Cancel");
    no_dialog(&root);
    iterate();
    assert_eq!(page.text(), "# Mine.\n");
}

/// A default the file takes out is listed as turned off, and turned back
/// on its line goes; a default bound to something else, set back to what
/// it did, loses its line too.
fn shortcuts_turned_off_and_back() {
    let page = Shown::page(
        "shortcuts",
        "[bindings]\n\"Mod+H\" = \"none\"\n\"Mod+C\" = \"minimize\"\n",
    );
    let root = page.root();
    let off = group(&root, "Turned off");
    binding(&off, "Show the desktop", &["Super", "H"]);
    press(&off, "Turn back on");
    page.wait_file("Mod+H back", |d| lacks(d, &["bindings", "Mod+H"]));
    binding(&root, "Show the desktop", &["Super", "H"]);

    binding(&root, "Minimize", &["Super", "C"]).emit_activate();
    let edit: adw::Dialog = dialog(&root);
    pick(&row(edit.upcast_ref(), "Does"), "Center the window");
    press(edit.upcast_ref(), "Save");
    page.wait_file("Mod+C its default again", |d| {
        lacks(d, &["bindings", "Mod+C"])
    });
}

/// The touchpad's swipes: an action picked is written to `[gestures]`;
/// "Nothing" for a default writes `"none"`; the default picked again
/// takes the line out.
fn shortcuts_swipes() {
    let page = Shown::page("shortcuts", "");
    let root = page.root();
    let swipes = group(&root, "Touchpad swipes");
    let five: adw::ComboRow = row(&swipes, "5 fingers up");
    assert_eq!(shown(&five), "Nothing");
    pick(&five, "Open a terminal");
    page.wait_file("5 up opens a terminal", |d| {
        says(d, &["gestures", "swipe-5-up"], "\"terminal\"")
    });
    let swipes = group(&root, "Touchpad swipes");
    let three: adw::ComboRow = row(&swipes, "3 fingers up");
    pick(&three, "Nothing");
    page.wait_file("3 up does nothing", |d| {
        says(d, &["gestures", "swipe-3-up"], "\"none\"")
    });
    let swipes = group(&root, "Touchpad swipes");
    let three: adw::ComboRow = row(&swipes, "3 fingers up");
    pick(&three, "Snap up: maximize");
    page.wait_file("3 up its default again", |d| {
        lacks(d, &["gestures", "swipe-3-up"])
    });
}

const CASES: &[(&str, fn())] = &[
    (
        "rules_permission_removed_once",
        rules_permission_removed_once,
    ),
    (
        "displays_countdown_after_a_quick_second_change",
        displays_countdown_after_a_quick_second_change,
    ),
    (
        "rows_include_name_shown_as_written",
        rows_include_name_shown_as_written,
    ),
    (
        "pages_rebuilt_only_for_their_own_changes",
        pages_rebuilt_only_for_their_own_changes,
    ),
    (
        "window_closed_with_a_change_waiting_saves_it",
        window_closed_with_a_change_waiting_saves_it,
    ),
    (
        "window_closed_with_a_refused_change_comes_back",
        window_closed_with_a_refused_change_comes_back,
    ),
    (
        "keyboard_last_option_taken_out",
        keyboard_last_option_taken_out,
    ),
    (
        "keyboard_unknown_variant_kept",
        keyboard_unknown_variant_kept,
    ),
    ("rules_from_an_include", rules_from_an_include),
    ("rows_back_to_default", rows_back_to_default),
    ("rows_set_in_include", rows_set_in_include),
    ("rows_renamed_in_include", rows_renamed_in_include),
    ("rows_optional_number", rows_optional_number),
    (
        "rows_number_with_more_decimals_kept",
        rows_number_with_more_decimals_kept,
    ),
    ("rows_animation_off", rows_animation_off),
    ("rows_odd_file_values", rows_odd_file_values),
    ("displays_dragged_beside", displays_dragged_beside),
    (
        "displays_neighbor_follows_a_new_size",
        displays_neighbor_follows_a_new_size,
    ),
    ("displays_variable_refresh", displays_variable_refresh),
    ("window_refused_banner_undo", window_refused_banner_undo),
    ("window_warning_banner", window_warning_banner),
    ("window_failed_banner", window_failed_banner),
    ("search_by_ctrl_f", search_by_ctrl_f),
    ("shortcuts_change_keys", shortcuts_change_keys),
    ("shortcuts_add_command", shortcuts_add_command),
    ("shortcuts_repeat_while_held", shortcuts_repeat_while_held),
    ("shortcuts_tap_modifier", shortcuts_tap_modifier),
    ("shortcuts_escape_keeps_keys", shortcuts_escape_keeps_keys),
    (
        "shortcuts_turned_off_and_back",
        shortcuts_turned_off_and_back,
    ),
    ("shortcuts_swipes", shortcuts_swipes),
    ("search_finds_a_row", search_finds_a_row),
    ("search_every_page", search_every_page),
    ("search_nothing_found", search_nothing_found),
    ("keyboard_layouts", keyboard_layouts),
    (
        "keyboard_clears_included_values",
        keyboard_clears_included_values,
    ),
    ("keyboard_variant_search", keyboard_variant_search),
    ("keyboard_add_variant", keyboard_add_variant),
    ("keyboard_options", keyboard_options),
    ("rules_window_rules", rules_window_rules),
    ("rules_layer_rule", rules_layer_rule),
    ("rules_programs", rules_programs),
    ("rules_screen_shares", rules_screen_shares),
    ("search_remembered_share", search_remembered_share),
    ("window_size_kept", window_size_kept),
    ("window_titles_whole", window_titles_whole),
    ("displays_kept", displays_kept),
    ("displays_gone_back", displays_gone_back),
    ("displays_unanswered", displays_unanswered),
    ("displays_main_monitor", displays_main_monitor),
];

fn main() -> ExitCode {
    let filter: Option<String> = std::env::args().skip(1).find(|a| !a.starts_with('-'));
    if std::env::args().any(|a| a == "--list") {
        for (name, _) in CASES {
            println!("{name}: test");
        }
        return ExitCode::SUCCESS;
    }
    let cases: Vec<&(&str, fn())> = CASES
        .iter()
        .filter(|(name, _)| filter.as_ref().is_none_or(|f| name.contains(f.as_str())))
        .collect();
    if cases.is_empty() {
        println!("\nrunning 0 tests\n\ntest result: ok. 0 passed; 0 failed\n");
        return ExitCode::SUCCESS;
    }
    let pila = Headless::start("HEADLESS-1:1280x800@60=GSM/27GL850/A1,HEADLESS-2:1920x1080@60");
    // Before GTK starts, and before any thread does: the window on Pila,
    // in English (or `LANGUAGE`), with nothing of the session's.
    let language = std::env::var(LANGUAGE).unwrap_or_else(|_| "C.UTF-8".into());
    for (name, value) in [
        ("WAYLAND_DISPLAY", pila.display.as_str()),
        ("XDG_RUNTIME_DIR", pila.dir.to_str().unwrap()),
        ("GDK_BACKEND", "wayland"),
        ("GSK_RENDERER", "cairo"),
        ("GTK_A11Y", "none"),
        ("NO_AT_BRIDGE", "1"),
        ("GSETTINGS_BACKEND", "memory"),
        ("LANG", language.as_str()),
        ("LC_ALL", language.as_str()),
    ] {
        std::env::set_var(name, value);
    }
    for name in [
        "LANGUAGE",
        "LC_MESSAGES",
        "DISPLAY",
        "DBUS_SESSION_BUS_ADDRESS",
        "PILA_SOCKET",
    ] {
        std::env::remove_var(name);
    }
    adw::init().expect("GTK on the headless Pila");

    let ran = cases.len();
    println!("\nrunning {ran} tests");
    let mut failed = Vec::new();
    for (name, case) in cases {
        let result = catch_unwind(AssertUnwindSafe(case));
        // What a failed case left: its window and dialogs gone.
        for window in gtk::Window::list_toplevels() {
            if let Ok(window) = window.downcast::<gtk::Window>() {
                window.destroy();
            }
        }
        iterate();
        match result {
            Ok(()) => println!("test {name} ... ok"),
            Err(_) => {
                println!("test {name} ... FAILED");
                failed.push(*name);
            }
        }
    }
    let passed = ran - failed.len();
    if failed.is_empty() {
        println!("\ntest result: ok. {passed} passed; 0 failed\n");
        ExitCode::SUCCESS
    } else {
        println!(
            "\nfailures: {failed:?}\npila's log:\n{}\ntest result: FAILED. {} failed\n",
            pila.log(),
            failed.len()
        );
        ExitCode::FAILURE
    }
}
