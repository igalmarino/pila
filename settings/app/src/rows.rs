//! A row per key of the config, made from what the key takes
//! (`schema::Kind`): a switch, a number, a choice, a color, ...
//!
//! Each row shows the value in use (the file's, an included file's or the
//! default), writes a change to the store, and has a button to take the
//! file's value out again, shown while the file sets one. A value an
//! included file sets says which file.

use std::{cell::Cell, rc::Rc};

use adw::prelude::*;
use gtk::gdk;
use pila_settings_model::{
    cursors,
    document::{Config, Source},
    schema::{Key, Kind, Table},
};
use toml_edit::Value;

use crate::{
    i18n::{tr, tr_with},
    store::Store,
};

/// Shows a value in a row's widgets.
type Show = Box<dyn Fn(Option<&Value>)>;
/// Writes a value, or takes it out of the file.
type Set = Rc<dyn Fn(Value)>;
type Unset = Rc<dyn Fn()>;

/// What a row needs to show a value, and to say when it's changed.
struct Editor {
    row: adw::ActionRow,
    show: Show,
    /// Connects the widgets' signals to `Set`.
    on_change: Box<dyn FnOnce(Set)>,
    /// A row whose choice can mean "nothing set" (the system's cursor
    /// theme): it resets rather than sets.
    on_unset: Option<Box<dyn FnOnce(Unset)>>,
}

/// The row for `key` of `table`.
pub fn key_row(store: &Rc<Store>, table: &Table, key: &'static Key) -> adw::ActionRow {
    let mut path = table.path();
    path.push(key.name);
    let path: Rc<Vec<&'static str>> = Rc::new(path);
    let editor = editor(store, &path, key);
    let row = editor.row.clone();
    row.set_title(&tr(key.label));
    let updating = Rc::new(Cell::new(false));

    let reset = gtk::Button::from_icon_name("edit-undo-symbolic");
    reset.set_tooltip_text(Some(&tr("Back to the default")));
    reset.add_css_class("flat");
    reset.set_valign(gtk::Align::Center);
    row.add_suffix(&reset);

    // The reset button and the subtitle, for where the value comes from.
    let meta = {
        let (store, path, row, reset) = (store.clone(), path.clone(), row.clone(), reset.clone());
        Rc::new(move || {
            let (_, source) = store.get(&path);
            // Hidden, its place kept: the controls don't move under the
            // pointer as it comes and goes (a second click on "+" would hit
            // it).
            let shown = source == Source::File;
            reset.set_opacity(if shown { 1.0 } else { 0.0 });
            reset.set_can_target(shown);
            reset.set_can_focus(shown);
            row.set_subtitle(&subtitle(&source));
        })
    };
    let show = Rc::new(editor.show);
    let refresh = {
        let (store, path, updating, show, meta) = (
            store.clone(),
            path.clone(),
            updating.clone(),
            show.clone(),
            meta.clone(),
        );
        Rc::new(move || {
            let (value, _) = store.get(&path);
            updating.set(true);
            show(value.as_ref());
            updating.set(false);
            meta();
        })
    };
    let set: Set = {
        let (store, path, updating, meta) = (store.clone(), path.clone(), updating.clone(), meta);
        Rc::new(move |value| {
            if !updating.get() {
                store.set(&path, value);
                meta();
            }
        })
    };
    (editor.on_change)(set);
    let unset = {
        let (store, path, updating, refresh) = (
            store.clone(),
            path.clone(),
            updating.clone(),
            refresh.clone(),
        );
        Rc::new(move || {
            if !updating.get() {
                store.reset(&path);
                refresh();
            }
        })
    };
    if let Some(on_unset) = editor.on_unset {
        on_unset(unset.clone());
    }
    reset.connect_clicked(move |_| unset());
    refresh();
    row
}

/// Where a value comes from, said under it: only an included file's.
fn subtitle(source: &Source) -> String {
    match source {
        Source::Include(path) => {
            let file = path
                .file_name()
                .map(|f| f.to_string_lossy().into_owned())
                .unwrap_or_default();
            tr_with(
                "Set in {file}; a change here overrides it",
                &[("file", &file)],
            )
        }
        _ => String::new(),
    }
}

fn editor(store: &Rc<Store>, path: &[&'static str], key: &'static Key) -> Editor {
    match key.kind {
        Kind::Bool => switch_editor(),
        Kind::Int { min, max } => spin_editor(min as f64, max as f64, 1.0, 0),
        Kind::Float {
            min,
            max,
            above_min,
        } => {
            let step = if max - min > 2.0 { 0.05 } else { 0.01 };
            let lower = if above_min { min + 0.01 } else { min };
            spin_editor(lower, max, step, 2)
        }
        Kind::Workspace => {
            let workspaces = store
                .get(&["workspaces"])
                .0
                .and_then(|v| v.as_integer())
                .unwrap_or(1);
            spin_editor(1.0, workspaces as f64, 1.0, 0)
        }
        Kind::Choice(words) => choice_editor(
            words
                .iter()
                .map(|w| (w.to_string(), word_label(w)))
                .collect(),
        ),
        Kind::ButtonLayout => choice_editor(button_layouts(store, path)),
        Kind::Color { alpha } => color_editor(alpha),
        Kind::Pair { min, max } => pair_editor(min as f64, max as f64),
        Kind::Animation => {
            animation_editor(Config::default_value(path).and_then(Value::as_integer))
        }
        Kind::Text if path == ["cursor", "theme"] => cursor_theme_editor(store),
        Kind::Text => text_editor(),
    }
}

/// A word of the config as a label: "top-left" is "Top left".
pub fn word_label(word: &str) -> String {
    let spaced = word.replace('-', " ");
    let mut chars = spaced.chars();
    let label = match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    };
    tr(&label)
}

fn switch_editor() -> Editor {
    let row = adw::SwitchRow::new();
    Editor {
        row: row.clone().upcast(),
        show: Box::new({
            let row = row.clone();
            move |value| row.set_active(value.and_then(Value::as_bool).unwrap_or(false))
        }),
        on_change: Box::new(move |set| {
            row.connect_active_notify(move |row| set(Value::from(row.is_active())));
        }),
        on_unset: None,
    }
}

fn number(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Integer(i) => Some(*i.value() as f64),
        Value::Float(f) => Some(*f.value()),
        _ => None,
    }
}

/// A number as the config writes it: an integer without decimals, else
/// rounded to them.
fn number_value(number: f64, digits: u32) -> Value {
    if digits == 0 {
        Value::from(number.round() as i64)
    } else {
        let scale = 10f64.powi(digits as i32);
        Value::from((number * scale).round() / scale)
    }
}

fn spin_editor(min: f64, max: f64, step: f64, digits: u32) -> Editor {
    let row = adw::SpinRow::with_range(min, max, step);
    row.set_digits(digits);
    Editor {
        row: row.clone().upcast(),
        show: Box::new({
            let row = row.clone();
            move |value| {
                if let Some(number) = number(value) {
                    row.set_value(number);
                }
            }
        }),
        on_change: Box::new(move |set| {
            row.connect_value_notify(move |row| set(number_value(row.value(), digits)));
        }),
        on_unset: None,
    }
}

/// A row choosing one of `choices`: (the word written, its label).
fn choice_editor(choices: Vec<(String, String)>) -> Editor {
    let labels: Vec<&str> = choices.iter().map(|(_, label)| label.as_str()).collect();
    let row = adw::ComboRow::new();
    row.set_model(Some(&gtk::StringList::new(&labels)));
    let words: Rc<Vec<String>> = Rc::new(choices.into_iter().map(|(word, _)| word).collect());
    Editor {
        row: row.clone().upcast(),
        show: Box::new({
            let (row, words) = (row.clone(), words.clone());
            move |value| {
                let word = value.and_then(Value::as_str).unwrap_or_default();
                if let Some(index) = words.iter().position(|w| w == word) {
                    row.set_selected(index as u32);
                }
            }
        }),
        on_change: Box::new(move |set| {
            row.connect_selected_notify(move |row| {
                if let Some(word) = words.get(row.selected() as usize) {
                    set(Value::from(word.as_str()));
                }
            });
        }),
        on_unset: None,
    }
}

/// The title bar layouts offered, and the one in use if it's another.
fn button_layouts(store: &Store, path: &[&str]) -> Vec<(String, String)> {
    let mut layouts: Vec<(String, String)> = [
        (
            ":minimize,maximize,close",
            "Right: minimize, maximize, close",
        ),
        (":maximize,close", "Right: maximize, close"),
        (":close", "Right: close"),
        (
            "close,maximize,minimize:",
            "Left: close, maximize, minimize",
        ),
        (
            "close,minimize,maximize:",
            "Left: close, minimize, maximize",
        ),
        ("close:", "Left: close"),
    ]
    .into_iter()
    .map(|(word, label)| (word.to_string(), tr(label)))
    .collect();
    if let Some(current) = store.get(path).0.as_ref().and_then(Value::as_str) {
        if !layouts.iter().any(|(word, _)| word == current) {
            layouts.push((current.to_string(), current.to_string()));
        }
    }
    layouts
}

/// `#rrggbb` (or `#rrggbbaa`) as GTK's color.
fn rgba(value: Option<&Value>) -> Option<gdk::RGBA> {
    let hex = value?.as_str()?.strip_prefix('#')?;
    let byte = |i: usize| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok();
    let alpha = if hex.len() == 8 { byte(6)? } else { 255 };
    if hex.len() != 6 && hex.len() != 8 {
        return None;
    }
    Some(gdk::RGBA::new(
        byte(0)? as f32 / 255.0,
        byte(2)? as f32 / 255.0,
        byte(4)? as f32 / 255.0,
        alpha as f32 / 255.0,
    ))
}

/// GTK's color as the config writes it: `#rrggbbaa` only when translucent
/// and the key takes it.
fn hex(color: &gdk::RGBA, alpha: bool) -> String {
    let byte = |c: f32| (c.clamp(0.0, 1.0) * 255.0).round() as u8;
    let (r, g, b, a) = (
        byte(color.red()),
        byte(color.green()),
        byte(color.blue()),
        byte(color.alpha()),
    );
    if alpha && a != 255 {
        format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
    } else {
        format!("#{r:02x}{g:02x}{b:02x}")
    }
}

fn color_editor(alpha: bool) -> Editor {
    let row = adw::ActionRow::new();
    let dialog = gtk::ColorDialog::new();
    dialog.set_with_alpha(alpha);
    let button = gtk::ColorDialogButton::new(Some(dialog));
    button.set_valign(gtk::Align::Center);
    row.add_suffix(&button);
    row.set_activatable_widget(Some(&button));
    Editor {
        row,
        show: Box::new({
            let button = button.clone();
            move |value| {
                if let Some(color) = rgba(value) {
                    button.set_rgba(&color);
                }
            }
        }),
        on_change: Box::new(move |set| {
            button.connect_rgba_notify(move |button| set(Value::from(hex(&button.rgba(), alpha))));
        }),
        on_unset: None,
    }
}

fn pair_editor(min: f64, max: f64) -> Editor {
    let row = adw::ActionRow::new();
    let spins: Vec<gtk::SpinButton> = (0..2)
        .map(|_| {
            let spin = gtk::SpinButton::with_range(min, max, 1.0);
            spin.set_valign(gtk::Align::Center);
            row.add_suffix(&spin);
            spin
        })
        .collect();
    let spins = Rc::new(spins);
    Editor {
        row,
        show: Box::new({
            let spins = spins.clone();
            move |value| {
                let Some(array) = value.and_then(Value::as_array) else {
                    return;
                };
                for (spin, item) in spins.iter().zip(array.iter()) {
                    if let Some(n) = item.as_integer() {
                        spin.set_value(n as f64);
                    }
                }
            }
        }),
        on_change: Box::new(move |set| {
            for spin in spins.iter() {
                let (spins, set) = (spins.clone(), set.clone());
                spin.connect_value_changed(move |_| {
                    let mut array = toml_edit::Array::new();
                    for spin in spins.iter() {
                        array.push(spin.value_as_int() as i64);
                    }
                    set(Value::Array(array));
                });
            }
        }),
        on_unset: None,
    }
}

/// An animation: on or off, and how long (`true` is the default's length).
fn animation_editor(default_ms: Option<i64>) -> Editor {
    let row = adw::ActionRow::new();
    let spin = gtk::SpinButton::with_range(1.0, 1000.0, 10.0);
    spin.set_valign(gtk::Align::Center);
    spin.set_tooltip_text(Some(&tr("Duration in milliseconds")));
    let switch = gtk::Switch::new();
    switch.set_valign(gtk::Align::Center);
    row.add_suffix(&spin);
    row.add_suffix(&switch);
    let default_ms = default_ms.unwrap_or(200) as f64;
    Editor {
        row,
        show: Box::new({
            let (spin, switch) = (spin.clone(), switch.clone());
            move |value| {
                let (on, ms) = match value {
                    Some(Value::Boolean(on)) => (*on.value(), default_ms),
                    Some(Value::Integer(ms)) => (true, *ms.value() as f64),
                    _ => (true, default_ms),
                };
                switch.set_active(on);
                spin.set_value(ms);
                spin.set_sensitive(on);
            }
        }),
        on_change: Box::new(move |set| {
            let value = {
                let (spin, switch) = (spin.clone(), switch.clone());
                move || {
                    spin.set_sensitive(switch.is_active());
                    if switch.is_active() {
                        Value::from(spin.value_as_int() as i64)
                    } else {
                        Value::from(false)
                    }
                }
            };
            let (set_a, value_a) = (set.clone(), value.clone());
            switch.connect_active_notify(move |_| set_a(value_a()));
            spin.connect_value_changed(move |_| set(value()));
        }),
        on_unset: None,
    }
}

/// The cursor theme: the system's (nothing set) or one installed.
fn cursor_theme_editor(store: &Store) -> Editor {
    let mut themes = cursors::themes();
    if let Some(current) = store
        .get(&["cursor", "theme"])
        .0
        .as_ref()
        .and_then(Value::as_str)
    {
        if !themes.iter().any(|t| t == current) {
            themes.push(current.to_string());
        }
    }
    let system = tr("The system's");
    let labels: Vec<&str> = std::iter::once(system.as_str())
        .chain(themes.iter().map(String::as_str))
        .collect();
    let row = adw::ComboRow::new();
    row.set_model(Some(&gtk::StringList::new(&labels)));
    let themes = Rc::new(themes);
    let changed = Rc::new(Cell::new(None::<Set>));
    Editor {
        row: row.clone().upcast(),
        show: Box::new({
            let (row, themes) = (row.clone(), themes.clone());
            move |value| {
                let index = value
                    .and_then(Value::as_str)
                    .and_then(|theme| themes.iter().position(|t| t == theme))
                    .map_or(0, |i| i + 1);
                row.set_selected(index as u32);
            }
        }),
        on_change: Box::new({
            let changed = changed.clone();
            move |set| changed.set(Some(set))
        }),
        on_unset: Some(Box::new(move |unset| {
            let set = changed.take();
            row.connect_selected_notify(move |row| match row.selected() {
                0 => unset(),
                index => {
                    if let (Some(set), Some(theme)) = (&set, themes.get(index as usize - 1)) {
                        set(Value::from(theme.as_str()));
                    }
                }
            });
        })),
    }
}

/// Any other string: typed, applied with Enter or when the entry is left.
fn text_editor() -> Editor {
    let row = adw::ActionRow::new();
    let entry = gtk::Entry::new();
    entry.set_valign(gtk::Align::Center);
    row.add_suffix(&entry);
    // The text shown: leaving the entry unchanged writes nothing.
    let shown = Rc::new(std::cell::RefCell::new(String::new()));
    Editor {
        row,
        show: Box::new({
            let (entry, shown) = (entry.clone(), shown.clone());
            move |value| {
                let text = value.and_then(Value::as_str).unwrap_or_default();
                *shown.borrow_mut() = text.to_string();
                entry.set_text(text);
            }
        }),
        on_change: Box::new(move |set| {
            let apply = {
                let entry = entry.clone();
                move || {
                    let text = entry.text().to_string();
                    if *shown.borrow() != text {
                        *shown.borrow_mut() = text.clone();
                        set(Value::from(text));
                    }
                }
            };
            let apply_on_leave = apply.clone();
            entry.connect_activate(move |_| apply());
            let focus = gtk::EventControllerFocus::new();
            focus.connect_leave(move |_| apply_on_leave());
            entry.add_controller(focus);
        }),
        on_unset: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_read_back_as_written() {
        for (text, alpha) in [("#123abc", false), ("#123abc80", true), ("#000000", true)] {
            let color = rgba(Some(&Value::from(text))).unwrap();
            assert_eq!(hex(&color, alpha), text);
        }
        // Translucent where the key can't be: opaque.
        let color = rgba(Some(&Value::from("#123abc80"))).unwrap();
        assert_eq!(hex(&color, false), "#123abc");
        assert!(rgba(Some(&Value::from("#12345"))).is_none());
    }

    #[test]
    fn numbers_are_written_as_the_config_takes_them() {
        assert_eq!(number_value(12.0, 0).as_integer(), Some(12));
        assert_eq!(number_value(1.2500001, 2).as_float(), Some(1.25));
    }
}
