//! The keyboard's layouts and options, from xkeyboard-config's list
//! (`xkb::registry`), its names in the user's language where
//! xkeyboard-config has them (its own gettext catalog).

use std::{cell::RefCell, rc::Rc};

use adw::prelude::*;
use gtk::glib;
use pila_settings_model::{
    keyboard::{self, Layout},
    xkb::{self, Registry},
};
use toml_edit::Value;

use crate::{
    i18n::{tr, tr_later},
    rows::combo_row,
    store::Store,
};

thread_local! {
    /// The registry, read once (evdev.xml is a large file), else why not.
    static REGISTRY: Rc<Result<Registry, String>> = Rc::new(xkb::registry());
}

fn registry() -> Rc<Result<Registry, String>> {
    REGISTRY.with(Rc::clone)
}

/// A description of xkeyboard-config's in the user's language.
fn localized(description: &str) -> String {
    glib::dgettext(Some("xkeyboard-config"), description).to_string()
}

const LAYOUT: [&str; 2] = ["keyboard", "layout"];
const VARIANT: [&str; 2] = ["keyboard", "variant"];
const OPTIONS: [&str; 2] = ["keyboard", "options"];

fn text(store: &Store, path: &[&str]) -> Option<String> {
    store
        .get(path)
        .0
        .and_then(|v| v.as_str().map(str::to_string))
}

/// The layouts in use.
fn current_layouts(store: &Store) -> Vec<Layout> {
    keyboard::layouts(
        text(store, &LAYOUT).as_deref(),
        text(store, &VARIANT).as_deref(),
    )
}

/// Clear a `[keyboard]` list key: remove it from the config file unless an
/// included file sets a non-empty value, in which case write `""` so the
/// included value does not return.
fn clear_keyboard_key(store: &Rc<Store>, path: &[&str]) {
    let inherited = store.read(|config| {
        let mut without = config.clone();
        without.reset(path);
        without
            .value(path)
            .0
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty())
    });
    if inherited {
        store.set(path, Value::from(""));
    } else {
        store.reset(path);
    }
}

/// Write `layouts`: none clears `layout` and `variant`, for the keymap's
/// default.
fn write_layouts(store: &Rc<Store>, layouts: &[Layout]) {
    let (layout, variant) = keyboard::join(layouts);
    match layout {
        Some(layout) => store.set(&LAYOUT, Value::from(layout)),
        None => clear_keyboard_key(store, &LAYOUT),
    }
    match variant {
        Some(variant) => store.set(&VARIANT, Value::from(variant)),
        None => clear_keyboard_key(store, &VARIANT),
    }
}

/// The group of layouts: one row each (its variant chosen there, moved up
/// or taken out), and a row to add one.
pub fn layouts_group(store: &Rc<Store>) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::new();
    group.set_title(&tr("Layouts"));
    group.set_description(Some(&tr(
        "The first is in use when Pila starts. A key to switch between them is among the \
         options below.",
    )));
    let rows: Rc<RefCell<Vec<gtk::Widget>>> = Rc::new(RefCell::new(Vec::new()));
    fill_layouts(&group, store, &rows);
    group
}

fn fill_layouts(
    group: &adw::PreferencesGroup,
    store: &Rc<Store>,
    rows: &Rc<RefCell<Vec<gtk::Widget>>>,
) {
    for row in rows.borrow_mut().drain(..) {
        group.remove(&row);
    }
    let registry = registry();
    let registry = match registry.as_ref() {
        Ok(registry) => registry,
        Err(err) => {
            let row = adw::ActionRow::new();
            row.set_title(&tr("The list of keyboard layouts can't be read"));
            // The file and what's wrong with it, as the system says.
            row.set_subtitle(&format!("{err} (xkeyboard-config)"));
            group.add(&row);
            rows.borrow_mut().push(row.upcast());
            return;
        }
    };
    let layouts = current_layouts(store);
    let refill: Rc<dyn Fn()> = {
        let (group, store, rows) = (group.clone(), store.clone(), rows.clone());
        Rc::new(move || {
            let (group, store, rows) = (group.clone(), store.clone(), rows.clone());
            // After the signal that asked for it: its row goes.
            glib::idle_add_local_once(move || fill_layouts(&group, &store, &rows));
        })
    };
    if layouts.is_empty() {
        let row = adw::ActionRow::new();
        row.set_title(&tr("None chosen"));
        row.set_subtitle(&tr("The system's default layout is in use"));
        group.add(&row);
        rows.borrow_mut().push(row.upcast());
    }
    for (index, layout) in layouts.iter().enumerate() {
        let row = layout_row(store, registry, index, layout, &refill);
        group.add(&row);
        rows.borrow_mut().push(row.upcast());
    }
    if layouts.len() < keyboard::MAX_LAYOUTS {
        let row = add_layout_row(store, registry, &refill);
        group.add(&row);
        rows.borrow_mut().push(row.upcast());
    }
}

/// A layout's row: its variant to choose, a button to move it up, one to
/// take it out.
fn layout_row(
    store: &Rc<Store>,
    registry: &Registry,
    index: usize,
    layout: &Layout,
    refill: &Rc<dyn Fn()>,
) -> adw::ComboRow {
    let known = registry.layout(&layout.layout);
    let mut variants: Vec<(String, String)> = vec![(String::new(), tr("Standard"))];
    if let Some(known) = known {
        let mut more: Vec<(String, String)> = known
            .variants
            .iter()
            .map(|v| (v.name.clone(), localized(&v.description)))
            .collect();
        more.sort_by_key(|(_, label)| label.to_lowercase());
        variants.extend(more);
    }
    if !variants.iter().any(|(name, _)| *name == layout.variant) {
        variants.push((layout.variant.clone(), layout.variant.clone()));
    }
    let labels: Vec<&str> = variants.iter().map(|(_, label)| label.as_str()).collect();
    let row = combo_row(&labels);
    row.set_title(
        &known
            .map(|l| localized(&l.description))
            .unwrap_or_else(|| layout.layout.clone()),
    );
    // What the list is: shown under the layout's name, and the search
    // finds the rows by the tooltip.
    row.set_subtitle(&tr("Variant"));
    row.set_tooltip_text(Some(&tr("Variant")));
    if let Some(selected) = variants
        .iter()
        .position(|(name, _)| *name == layout.variant)
    {
        row.set_selected(selected as u32);
    }
    // Each change starts from the layouts as they are now, not as they were
    // when the row was made: a variant chosen doesn't make the rows again.
    {
        let store = store.clone();
        row.connect_selected_notify(move |row| {
            let Some((variant, _)) = variants.get(row.selected() as usize) else {
                return;
            };
            let mut layouts = current_layouts(&store);
            if let Some(layout) = layouts.get_mut(index) {
                layout.variant = variant.clone();
            }
            write_layouts(&store, &layouts);
        });
    }
    let button = |icon: &str, tip: &str| {
        let button = gtk::Button::from_icon_name(icon);
        button.set_tooltip_text(Some(&tr(tip)));
        button.add_css_class("flat");
        button.set_valign(gtk::Align::Center);
        row.add_suffix(&button);
        button
    };
    let up = button("go-up-symbolic", tr_later("First, for Pila's start"));
    up.set_sensitive(index > 0);
    let remove = button("list-remove-symbolic", tr_later("Take out"));
    {
        let (store, refill) = (store.clone(), refill.clone());
        up.connect_clicked(move |_| {
            let mut layouts = current_layouts(&store);
            if index >= layouts.len() {
                return;
            }
            layouts.swap(index, index - 1);
            write_layouts(&store, &layouts);
            refill();
        });
    }
    {
        let (store, refill) = (store.clone(), refill.clone());
        remove.connect_clicked(move |_| {
            let mut layouts = current_layouts(&store);
            if index >= layouts.len() {
                return;
            }
            layouts.remove(index);
            write_layouts(&store, &layouts);
            refill();
        });
    }
    row
}

/// The row adding a layout: every installed one and each of its variants,
/// searched by name ("English (intl., with AltGr dead keys)" among the
/// "English" ones), as one list.
fn add_layout_row(store: &Rc<Store>, registry: &Registry, refill: &Rc<dyn Fn()>) -> adw::ComboRow {
    let mut choices: Vec<(Layout, String)> = registry
        .layouts
        .iter()
        .flat_map(|l| {
            let layout = |variant: &str| Layout {
                layout: l.name.clone(),
                variant: variant.to_string(),
            };
            std::iter::once((layout(""), localized(&l.description))).chain(
                l.variants
                    .iter()
                    .map(move |v| (layout(&v.name), localized(&v.description))),
            )
        })
        .collect();
    choices.sort_by_key(|(_, label)| label.to_lowercase());
    let labels: Vec<String> = std::iter::once(tr("Choose…"))
        .chain(choices.iter().map(|(_, label)| label.clone()))
        .collect();
    let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
    let row = combo_row(&labels);
    row.set_title(&tr("Add a layout"));
    let (store, refill) = (store.clone(), refill.clone());
    row.connect_selected_notify(move |row| {
        let Some(index) = (row.selected() as usize).checked_sub(1) else {
            return;
        };
        let Some((layout, _)) = choices.get(index) else {
            return;
        };
        let mut layouts = current_layouts(&store);
        layouts.push(layout.clone());
        write_layouts(&store, &layouts);
        refill();
    });
    row
}

/// The group of keyboard options: a choice in each group the app shows
/// (switching layouts, Caps Lock, Compose, the third level); the file's
/// other options stay.
pub fn options_group(store: &Rc<Store>) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::new();
    group.set_title(&tr("Keys"));
    let registry = registry();
    let Ok(registry) = registry.as_ref() else {
        return group;
    };
    for prefix in keyboard::SHOWN_OPTION_GROUPS {
        let Some(options_group) = registry.option_group(prefix) else {
            continue;
        };
        let options: Vec<(String, String)> = options_group
            .options
            .iter()
            .map(|o| (o.name.clone(), localized(&o.description)))
            .collect();
        let labels: Vec<String> = std::iter::once(tr("The layout's own"))
            .chain(options.iter().map(|(_, label)| label.clone()))
            .collect();
        let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
        let row = combo_row(&labels);
        row.set_title(&localized(&options_group.description));
        let current = keyboard::options(text(store, &OPTIONS).as_deref());
        let selected = keyboard::option_in(&current, prefix)
            .and_then(|chosen| options.iter().position(|(name, _)| name == chosen))
            .map_or(0, |i| i + 1);
        row.set_selected(selected as u32);
        let store = store.clone();
        row.connect_selected_notify(move |row| {
            let choice = (row.selected() as usize)
                .checked_sub(1)
                .and_then(|i| options.get(i))
                .map(|(name, _)| name.as_str());
            let current = keyboard::options(text(&store, &OPTIONS).as_deref());
            let options = keyboard::with_option(&current, prefix, choice);
            match keyboard::join_options(&options) {
                Some(options) => store.set(&OPTIONS, Value::from(options)),
                None => clear_keyboard_key(&store, &OPTIONS),
            }
        });
        group.add(&row);
    }
    group
}
