//! The app's pages: groups of rows, each row a key of the config.

use std::rc::Rc;

use adw::prelude::*;
use pila_settings_model::schema::{self, Table};

use crate::{
    displays_page,
    i18n::{tr, tr_later},
    keyboard_page, rows, rules_page, shortcuts_page,
    store::Store,
};

/// A page of the window: its name in the sidebar, its icon and how it's
/// made.
pub struct Page {
    /// The stack's name for it.
    pub id: &'static str,
    pub title: &'static str,
    pub icon: &'static str,
    pub build: fn(&Rc<Store>) -> adw::PreferencesPage,
}

pub const PAGES: &[Page] = &[
    Page {
        id: "looks",
        title: tr_later("Looks"),
        icon: "applications-graphics-symbolic",
        build: looks,
    },
    Page {
        id: "input",
        title: tr_later("Keyboard and mouse"),
        icon: "input-keyboard-symbolic",
        build: input,
    },
    Page {
        id: "displays",
        title: tr_later("Displays"),
        icon: "video-display-symbolic",
        build: displays_page::page,
    },
    Page {
        id: "shortcuts",
        title: tr_later("Shortcuts"),
        icon: "preferences-desktop-keyboard-shortcuts-symbolic",
        build: shortcuts_page::page,
    },
    Page {
        id: "rules",
        title: tr_later("Rules"),
        icon: "view-list-symbolic",
        build: rules_page::page,
    },
];

/// A group of rows: its title and the keys of `table` it shows.
fn group(store: &Rc<Store>, title: &str, table: &Table, keys: &[&str]) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::new();
    group.set_title(&tr(title));
    for name in keys {
        if let Some(key) = table.key(name) {
            group.add(&rows::key_row(store, table, key));
        }
    }
    group
}

/// A group with every key of `table`, in the schema's order.
fn whole(store: &Rc<Store>, title: &str, table: &Table) -> adw::PreferencesGroup {
    let names: Vec<&str> = table.keys.iter().map(|k| k.name).collect();
    group(store, title, table, &names)
}

fn looks(store: &Rc<Store>) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::new();
    page.add(&group(
        store,
        tr_later("Windows"),
        &schema::TOP,
        &[
            "workspaces",
            "gaps",
            "corner-radius",
            "rounded-corners",
            "button-layout",
            "icon-theme",
        ],
    ));
    page.add(&whole(store, tr_later("Colors"), &schema::COLORS));
    page.add(&whole(store, tr_later("Shadows"), &schema::SHADOW));
    page.add(&whole(store, tr_later("Animations"), &schema::ANIMATIONS));
    page.add(&whole(store, tr_later("Pointer"), &schema::CURSOR));
    page.add(&whole(store, tr_later("Overview"), &schema::OVERVIEW));
    page
}

fn input(store: &Rc<Store>) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::new();
    page.add(&keyboard_page::layouts_group(store));
    page.add(&keyboard_page::options_group(store));
    page.add(&group(
        store,
        tr_later("Typing"),
        &schema::KEYBOARD,
        &["repeat-delay", "repeat-rate", "numlock"],
    ));
    let touchpad = group(
        store,
        tr_later("Touchpad"),
        &schema::TOUCHPAD,
        &[
            "tap",
            "natural-scroll",
            "accel-speed",
            "accel-profile",
            "scroll-method",
            "scroll-factor",
            "click-method",
            "middle-emulation",
            "disable-while-typing",
            "disable-while-trackpointing",
            "disable-on-external-mouse",
            "left-handed",
        ],
    );
    touchpad.set_description(Some(&tr(
        "An option at \u{201c}The device's default\u{201d} is left to libinput.",
    )));
    page.add(&touchpad);
    let pointer = [
        "natural-scroll",
        "accel-speed",
        "accel-profile",
        "scroll-method",
        "scroll-button",
        "scroll-factor",
        "middle-emulation",
        "left-handed",
    ];
    let mouse = group(
        store,
        tr_later("Mouse and trackball"),
        &schema::MOUSE,
        &pointer,
    );
    if let Some(key) = schema::INPUT.key("wheel-binding-cooldown") {
        mouse.add(&rows::key_row(store, &schema::INPUT, key));
    }
    page.add(&mouse);
    page.add(&group(
        store,
        tr_later("Trackpoint"),
        &schema::TRACKPOINT,
        &pointer,
    ));
    page
}
