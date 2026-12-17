//! pila-settings: Pila's settings, in a window. It edits the config file
//! Pila reads (`--config`'s, else the one the running Pila names, else the
//! default one) in place; Pila checks each change and applies it as the file
//! is saved. The keys, the file and the checks are the `pila-settings-model`
//! crate's; this is the window.

use std::{path::PathBuf, process::ExitCode};

use adw::prelude::*;
use gtk::glib;
use pila_settings::{
    i18n::{tr, tr_with},
    store, window,
};
use pila_settings_model::{ipc, save};

const APP_ID: &str = "io.github.igalmarino.pila.Settings";

const USAGE: &str = "\
Usage: pila-settings [--config FILE]

Pila's settings in a window: the config file, edited in place.

Options:
  -c, --config FILE  The config file to edit, in a window of its own
                     (default: the one the running Pila reads, else
                     $XDG_CONFIG_HOME/pila/config.toml)
  -h, --help         Show this help
  -V, --version      Show the version

Environment:
  PILA_BIN           The pila that checks each change (default: the one
                     installed beside pila-settings, else pila on PATH)
  PILA_SOCKET        Pila's IPC socket, as for pila msg (default: that of
                     the Pila on WAYLAND_DISPLAY)
";

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let mut config: Option<PathBuf> = None;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("-h" | "--help") => {
                print!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            Some("-V" | "--version") => {
                println!("pila-settings {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            Some("-c" | "--config") => match args.next() {
                Some(path) => config = Some(path.into()),
                None => {
                    eprint!("pila-settings: --config needs a file\n\n{USAGE}");
                    return ExitCode::from(2);
                }
            },
            _ => {
                eprint!("pila-settings: unknown argument {arg:?}\n\n{USAGE}");
                return ExitCode::from(2);
            }
        }
    }
    // A file of its own: a window of its own, not the running one's (which
    // edits the file it was opened on).
    let flags = if config.is_some() {
        gtk::gio::ApplicationFlags::NON_UNIQUE
    } else {
        gtk::gio::ApplicationFlags::empty()
    };
    let path = config
        .or_else(|| {
            ipc::config_path().unwrap_or_else(|err| {
                eprintln!(
                    "pila-settings: Pila didn't say which config file it reads ({err}): \
                     editing the default one"
                );
                None
            })
        })
        .or_else(default_path)
        .unwrap_or_else(|| PathBuf::from("config.toml"));

    let app = adw::Application::builder()
        .application_id(APP_ID)
        .flags(flags)
        .build();
    app.connect_startup(|_| load_style());
    app.connect_activate(move |app| activate(app, &path));
    // The arguments are read above: GTK gets none.
    app.run_with_args::<&str>(&[]).into()
}

/// `$XDG_CONFIG_HOME/pila/config.toml`, else `~/.config`'s.
fn default_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("pila").join("config.toml"))
}

fn activate(app: &adw::Application, path: &std::path::Path) {
    if let Some(window) = app.active_window() {
        window.present();
        return;
    }
    match store::Store::open(path, save::pila_command()) {
        Ok(store) => window::build(app, store).present(),
        Err(err) => unreadable(app, path, &err.to_string()),
    }
}

/// The app's own style: keycaps, as the shortcuts show them.
const STYLE: &str = "
.keycap {
  min-width: 1.4em;
  padding: 1px 7px 2px;
  border-radius: 6px;
  border: 1px solid alpha(currentColor, 0.15);
  box-shadow: inset 0 -2px alpha(currentColor, 0.12);
  background: alpha(currentColor, 0.04);
  font-size: 0.9em;
}
";

fn load_style() {
    let Some(display) = gtk::gdk::Display::default() else {
        return;
    };
    let provider = gtk::CssProvider::new();
    provider.load_from_data(STYLE);
    gtk::style_context_add_provider_for_display(
        &display,
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
}

/// A config file that isn't TOML (or can't be read): said, with a way to
/// try again once it's fixed in an editor.
fn unreadable(app: &adw::Application, path: &std::path::Path, why: &str) {
    let status = adw::StatusPage::new();
    status.set_icon_name(Some("dialog-warning-symbolic"));
    status.set_title(&tr("The config file can't be read"));
    status.set_description(Some(&tr_with(
        "{why}\n\nFix it in a text editor, then try again.",
        &[("why", &glib::markup_escape_text(why))],
    )));
    let retry = gtk::Button::with_label(&tr("Try again"));
    retry.add_css_class("pill");
    retry.add_css_class("suggested-action");
    retry.set_halign(gtk::Align::Center);
    status.set_child(Some(&retry));
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.set_content(Some(&status));
    let window = adw::ApplicationWindow::new(app);
    window.set_title(Some(&tr("Pila Settings")));
    window.set_default_size(640, 480);
    window.set_content(Some(&view));
    let (app, path) = (app.clone(), path.to_path_buf());
    retry.connect_clicked(move |button| {
        if let Some(window) = button.root().and_downcast::<gtk::Window>() {
            window.destroy();
        }
        activate(&app, &path);
    });
    window.present();
}
