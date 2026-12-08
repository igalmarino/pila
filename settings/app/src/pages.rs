//! The app's pages: groups of rows, each row a key of the config.

use std::rc::Rc;

use adw::prelude::*;
use pila_settings_model::schema::{self, Table};

use crate::{i18n::tr, rows, store::Store};

/// A page of the window: its name in the sidebar, its icon and how it's
/// made.
pub struct Page {
    /// The stack's name for it.
    pub id: &'static str,
    pub title: &'static str,
    pub icon: &'static str,
    pub build: fn(&Rc<Store>) -> adw::PreferencesPage,
}

pub const PAGES: &[Page] = &[Page {
    id: "looks",
    title: "Looks",
    icon: "applications-graphics-symbolic",
    build: looks,
}];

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
        "Windows",
        &schema::TOP,
        &[
            "workspaces",
            "gaps",
            "corner-radius",
            "rounded-corners",
            "button-layout",
        ],
    ));
    page.add(&whole(store, "Colors", &schema::COLORS));
    page.add(&whole(store, "Shadows", &schema::SHADOW));
    page.add(&whole(store, "Animations", &schema::ANIMATIONS));
    page.add(&whole(store, "Pointer", &schema::CURSOR));
    page.add(&whole(store, "Overview", &schema::OVERVIEW));
    page
}
