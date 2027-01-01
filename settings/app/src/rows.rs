//! A row per key of the config, made from what the key takes
//! (`schema::Kind`): a switch, a number, a choice, a color, ...
//!
//! Each row shows the value in use (the file's, an included file's or the
//! default), writes a change to the store, and has a button to take the
//! file's value out again, shown while the file sets one. A value an
//! included file sets says which file.
//!
//! A key the defaults leave unset (libinput's options, the cursor's size)
//! means "the device's or the system's own": its row offers that as a
//! choice of its own, rather than show a value nobody set.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use adw::prelude::*;
use gtk::{gdk, glib};
use pila_settings_model::{
    cursors,
    document::{Config, Source},
    schema::{Key, Kind, Table},
};
use toml_edit::Value;

use crate::{
    i18n::{tr, tr_later, tr_with},
    store::Store,
};

/// Shows a value in a row's widgets.
type Show = Box<dyn Fn(Option<&Value>)>;
/// Writes a value.
pub type Set = Rc<dyn Fn(Value)>;
/// Takes the value out of the file.
pub type Unset = Rc<dyn Fn()>;

/// What a row needs to show a value, and to say when it's changed.
struct Editor {
    row: adw::ActionRow,
    show: Show,
    /// Connects the widgets' signals to `Set` and `Unset`.
    connect: Box<dyn FnOnce(Set, Unset)>,
}

/// The row for `key` of `table`.
pub fn key_row(store: &Rc<Store>, table: &Table, key: &'static Key) -> adw::ActionRow {
    let mut path: Vec<String> = table.path().iter().map(|p| p.to_string()).collect();
    path.push(key.name.to_string());
    row_at(store, path, key)
}

/// The row for `key` at `path`: in a table of an array, one of whose
/// tables is named by its place (`document::at`).
pub fn row_at(store: &Rc<Store>, path: Vec<String>, key: &'static Key) -> adw::ActionRow {
    let editor = editor(store, &strs(&path), key);
    bind(store, Rc::new(path), &tr(key.label), editor)
}

fn strs(path: &[String]) -> Vec<&str> {
    path.iter().map(String::as_str).collect()
}

/// Whether `path` is in a rule (a window's, a layer surface's): what it
/// leaves unset is as for anything else.
fn in_rule(path: &[&str]) -> bool {
    matches!(
        path.first(),
        Some(&("window-rule" | "layer-rule" | "capture-rule"))
    )
}

/// `editor`'s row titled `title`, showing and changing the value at `path`.
fn bind(store: &Rc<Store>, path: Rc<Vec<String>>, title: &str, editor: Editor) -> adw::ActionRow {
    let row = editor.row.clone();
    row.set_title(title);
    let updating = Rc::new(std::cell::Cell::new(false));

    let reset = gtk::Button::from_icon_name("edit-undo-symbolic");
    reset.set_tooltip_text(Some(&tr("Back to the default")));
    reset.add_css_class("flat");
    reset.set_valign(gtk::Align::Center);
    row.add_suffix(&reset);

    // The reset button and the subtitle, for where the value comes from.
    let meta = {
        let (store, path, row, reset) = (store.clone(), path.clone(), row.clone(), reset.clone());
        Rc::new(move || {
            let (_, source) = store.get(&strs(&path));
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
            let (value, _) = store.get(&strs(&path));
            updating.set(true);
            show(value.as_ref());
            updating.set(false);
            meta();
        })
    };
    let set: Set = {
        let (store, path, updating) = (store.clone(), path.clone(), updating.clone());
        Rc::new(move |value| {
            if !updating.get() {
                store.set(&strs(&path), value);
                meta();
            }
        })
    };
    let unset: Unset = {
        let (store, path, refresh) = (store.clone(), path.clone(), refresh.clone());
        Rc::new(move || {
            if !updating.get() {
                store.reset(&strs(&path));
                refresh();
            }
        })
    };
    (editor.connect)(set, unset.clone());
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
            // The subtitle is markup.
            tr_with(
                "Set in {file}; a change here overrides it",
                &[("file", &glib::markup_escape_text(&file))],
            )
        }
        _ => String::new(),
    }
}

/// What an unset optional number starts from when it's set: the device's
/// usual value where it has one.
fn neutral(path: &[&str], min: f64, max: f64) -> f64 {
    let usual = match path.last().copied() {
        Some("accel-speed") => 0.0,
        Some("scroll-factor") => 1.0,
        // The middle button.
        Some("scroll-button") => 274.0,
        Some("size") => 24.0,
        _ => min,
    };
    usual.clamp(min, max)
}

fn editor(store: &Rc<Store>, path: &[&str], key: &'static Key) -> Editor {
    // Nothing set by default: the device's or the system's own; in a rule,
    // as for what the rule doesn't match.
    let optional = Config::default_value(path).is_none();
    let unset = || {
        if in_rule(path) {
            tr("Not changed by the rule")
        } else {
            tr("The device's default")
        }
    };
    match key.kind {
        Kind::Bool if optional => choice_editor(
            vec![
                (Value::from(true), tr("On")),
                (Value::from(false), tr("Off")),
            ],
            Some(unset()),
        ),
        Kind::Bool => switch_editor(),
        Kind::Int { min, max } => {
            let range = Range::new(min as f64, max as f64, 1.0, 0);
            if optional {
                optional_spin_editor(range, neutral(path, min as f64, max as f64))
            } else {
                spin_editor(range)
            }
        }
        Kind::Float {
            min,
            max,
            above_min,
        } => {
            let step = if max - min > 2.0 { 0.05 } else { 0.01 };
            let lower = if above_min { min + 0.01 } else { min };
            let range = Range::new(lower, max, step, 2);
            if optional {
                optional_spin_editor(range, neutral(path, lower, max))
            } else {
                spin_editor(range)
            }
        }
        Kind::Workspace => {
            let workspaces = store
                .get(&["workspaces"])
                .0
                .and_then(|v| v.as_integer())
                .unwrap_or(1);
            let range = Range::new(1.0, workspaces as f64, 1.0, 0);
            if optional {
                optional_spin_editor(range, 1.0)
            } else {
                spin_editor(range)
            }
        }
        Kind::Choice(words) if path == ["mod"] => choice_editor(
            words
                .iter()
                .map(|w| (Value::from(*w), word_label(w)))
                .collect(),
            Some(tr("Super (Alt in a nested Pila)")),
        ),
        Kind::Choice(words) => choice_editor(
            words
                .iter()
                .map(|w| (Value::from(*w), word_label(w)))
                .collect(),
            optional.then(unset),
        ),
        Kind::ButtonLayout => choice_editor(button_layouts(store, path), None),
        Kind::Color { alpha } => color_editor(alpha),
        Kind::Pair { min, max } => pair_editor(min as f64, max as f64, optional),
        Kind::Animation => {
            animation_editor(Config::default_value(path).and_then(Value::as_integer))
        }
        Kind::Text if path == ["cursor", "theme"] => {
            theme_editor(store, path, cursors::themes(), Some(tr("The system's")))
        }
        Kind::Text if path == ["icon-theme"] => {
            theme_editor(store, path, cursors::icon_themes(), None)
        }
        Kind::Text => text_editor(in_rule(path)),
    }
}

/// A word of the config as a label: "top-left" is "Top left".
pub fn word_label(word: &str) -> String {
    tr(&word_text(word))
}

/// `word_label` in English, the text translated.
pub fn word_text(word: &str) -> String {
    let spaced = word.replace('-', " ");
    let mut chars = spaced.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// A row choosing one of `labels`; a long list can be searched.
pub fn combo_row(labels: &[&str]) -> adw::ComboRow {
    let row = adw::ComboRow::new();
    row.set_model(Some(&gtk::StringList::new(labels)));
    // What the search matches: each item's text.
    row.set_expression(Some(&gtk::PropertyExpression::new(
        gtk::StringObject::static_type(),
        None::<gtk::Expression>,
        "string",
    )));
    if labels.len() > 12 {
        row.set_enable_search(true);
        // Anywhere in the text, not only its start: "AltGr" among US's
        // variants, all "English (...)". libadwaita 1.6 has the setting; on
        // 1.5, searching keeps matching the start alone.
        if row.find_property("search-match-mode").is_some() {
            row.set_property("search-match-mode", gtk::StringFilterMatchMode::Substring);
        }
    }
    row
}

/// Whether two values are the same, whatever their spelling in the file.
pub fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::String(a), Value::String(b)) => a.value() == b.value(),
        (Value::Boolean(a), Value::Boolean(b)) => a.value() == b.value(),
        (Value::Integer(a), Value::Integer(b)) => a.value() == b.value(),
        (Value::Float(a), Value::Float(b)) => a.value() == b.value(),
        _ => false,
    }
}

fn switch_editor() -> Editor {
    let row = adw::SwitchRow::new();
    Editor {
        row: row.clone().upcast(),
        show: Box::new({
            let row = row.clone();
            move |value| row.set_active(value.and_then(Value::as_bool).unwrap_or(false))
        }),
        connect: Box::new(move |set, _| {
            row.connect_active_notify(move |row| set(Value::from(row.is_active())));
        }),
    }
}

pub fn number(value: Option<&Value>) -> Option<f64> {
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

/// What a number field says as it's changed, and what the config was last
/// shown to have there: a field left untouched writes it again with fewer
/// decimals (GTK reads its own text), which isn't a change.
#[derive(Clone, Default)]
struct Written(Rc<Cell<Option<f64>>>);

impl Written {
    fn show(&self, number: Option<f64>) {
        self.0.set(number);
    }

    /// `number` to write, with `digits` decimals; `None` where it's what
    /// the config has, as the field shows it.
    fn changed(&self, number: f64, digits: u32) -> Option<Value> {
        let rounded = |n: f64| self::number(Some(&number_value(n, digits)));
        if self
            .0
            .get()
            .is_some_and(|had| rounded(had) == rounded(number))
        {
            return None;
        }
        // What's set from here on is written: the value it had too.
        self.0.set(None);
        Some(number_value(number, digits))
    }
}

/// A number's range, step and decimals.
#[derive(Clone, Copy)]
struct Range {
    min: f64,
    max: f64,
    step: f64,
    digits: u32,
}

impl Range {
    fn new(min: f64, max: f64, step: f64, digits: u32) -> Range {
        Range {
            min,
            max,
            step,
            digits,
        }
    }
}

fn spin_editor(range: Range) -> Editor {
    let row = adw::SpinRow::with_range(range.min, range.max, range.step);
    row.set_digits(range.digits);
    let written = Written::default();
    Editor {
        row: row.clone().upcast(),
        show: Box::new({
            let (row, written) = (row.clone(), written.clone());
            move |value| {
                written.show(number(value));
                if let Some(number) = number(value) {
                    row.set_value(number);
                }
            }
        }),
        connect: Box::new(move |set, _| {
            row.connect_value_notify(move |row| {
                if let Some(value) = written.changed(row.value(), range.digits) {
                    set(value);
                }
            });
        }),
    }
}

/// A number nothing sets by default: a switch to set one ("Custom"), and
/// the number.
fn optional_spin_editor(range: Range, neutral: f64) -> Editor {
    let row = adw::ActionRow::new();
    let spin = gtk::SpinButton::with_range(range.min, range.max, range.step);
    spin.set_digits(range.digits);
    spin.set_valign(gtk::Align::Center);
    let switch = gtk::Switch::new();
    switch.set_valign(gtk::Align::Center);
    switch.set_tooltip_text(Some(&tr("Set a value of your own")));
    row.add_suffix(&spin);
    row.add_suffix(&switch);
    let written = Written::default();
    Editor {
        row,
        show: Box::new({
            let (spin, switch, written) = (spin.clone(), switch.clone(), written.clone());
            move |value| {
                let set = number(value);
                written.show(set);
                switch.set_active(set.is_some());
                spin.set_sensitive(set.is_some());
                spin.set_value(set.unwrap_or(neutral));
            }
        }),
        connect: Box::new(move |set, unset| {
            let digits = range.digits;
            let (spin_on, set_on) = (spin.clone(), set.clone());
            switch.connect_active_notify(move |switch| {
                spin_on.set_sensitive(switch.is_active());
                if switch.is_active() {
                    set_on(number_value(spin_on.value(), digits));
                } else {
                    unset();
                }
            });
            spin.connect_value_changed(move |spin| {
                if switch.is_active() {
                    if let Some(value) = written.changed(spin.value(), digits) {
                        set(value);
                    }
                }
            });
        }),
    }
}

/// A row choosing one of `choices` (the value written, its label); with
/// `unset_label`, a first choice that takes the value out of the file.
fn choice_editor(choices: Vec<(Value, String)>, unset_label: Option<String>) -> Editor {
    let optional = unset_label.is_some();
    let labels: Vec<String> = unset_label
        .into_iter()
        .chain(choices.iter().map(|(_, label)| label.clone()))
        .collect();
    let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
    let row = combo_row(&labels);
    let offset = u32::from(optional);
    let values: Rc<Vec<Value>> = Rc::new(choices.into_iter().map(|(value, _)| value).collect());
    Editor {
        row: row.clone().upcast(),
        show: Box::new({
            let (row, values) = (row.clone(), values.clone());
            move |value| {
                let index = value.and_then(|value| values.iter().position(|v| same(v, value)));
                match index {
                    Some(index) => row.set_selected(index as u32 + offset),
                    None if optional => row.set_selected(0),
                    None => {}
                }
            }
        }),
        connect: Box::new(move |set, unset| {
            row.connect_selected_notify(move |row| {
                let selected = row.selected();
                if optional && selected == 0 {
                    unset();
                } else if let Some(value) = values.get((selected - offset) as usize) {
                    set(value.clone());
                }
            });
        }),
    }
}

/// The title bar layouts offered, and the one in use if it's another.
fn button_layouts(store: &Store, path: &[&str]) -> Vec<(Value, String)> {
    let mut layouts: Vec<(Value, String)> = [
        (
            ":minimize,maximize,close",
            tr_later("Right: minimize, maximize, close"),
        ),
        (
            "icon:minimize,maximize,close",
            tr_later("Left: icon; right: minimize, maximize, close"),
        ),
        (":maximize,close", tr_later("Right: maximize, close")),
        (":close", tr_later("Right: close")),
        (
            "close,maximize,minimize:",
            tr_later("Left: close, maximize, minimize"),
        ),
        (
            "close,minimize,maximize:",
            tr_later("Left: close, minimize, maximize"),
        ),
        ("close:", tr_later("Left: close")),
    ]
    .into_iter()
    .map(|(word, label)| (Value::from(word), tr(label)))
    .collect();
    if let Some(current) = store.get(path).0 {
        if !layouts.iter().any(|(value, _)| same(value, &current)) {
            let label = current.as_str().unwrap_or_default().to_string();
            layouts.push((current, label));
        }
    }
    layouts
}

/// `#rrggbb` (or `#rrggbbaa`) as GTK's color.
fn rgba(value: Option<&Value>) -> Option<gdk::RGBA> {
    let hex = value?.as_str()?.strip_prefix('#')?;
    if hex.len() != 6 && hex.len() != 8 {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok();
    let alpha = if hex.len() == 8 { byte(6)? } else { 255 };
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
        connect: Box::new(move |set, _| {
            button.connect_rgba_notify(move |button| set(Value::from(hex(&button.rgba(), alpha))));
        }),
    }
}

fn pair_editor(min: f64, max: f64, optional: bool) -> Editor {
    let row = adw::ActionRow::new();
    let spins: Vec<gtk::SpinButton> = (0..2)
        .map(|_| {
            let spin = gtk::SpinButton::with_range(min, max, 1.0);
            spin.set_valign(gtk::Align::Center);
            // As wide as a size in pixels, not as the range's ends.
            spin.set_width_chars(5);
            row.add_suffix(&spin);
            spin
        })
        .collect();
    // Unset (optional): off, the numbers at a usual start.
    let switch = optional.then(|| {
        let switch = gtk::Switch::new();
        switch.set_valign(gtk::Align::Center);
        switch.set_tooltip_text(Some(&tr("Set a value of your own")));
        row.add_suffix(&switch);
        switch
    });
    let neutral = if min >= 1.0 {
        [800.0, 600.0]
    } else {
        [0.0, 0.0]
    };
    let spins = Rc::new(spins);
    let pair = |spins: &[gtk::SpinButton]| {
        let mut array = toml_edit::Array::new();
        for spin in spins {
            array.push(spin.value_as_int() as i64);
        }
        Value::Array(array)
    };
    Editor {
        row,
        show: Box::new({
            let (spins, switch) = (spins.clone(), switch.clone());
            move |value| {
                let array = value.and_then(Value::as_array);
                if let Some(switch) = &switch {
                    switch.set_active(array.is_some());
                }
                for (i, spin) in spins.iter().enumerate() {
                    spin.set_sensitive(array.is_some() || switch.is_none());
                    let n = array
                        .and_then(|a| a.get(i))
                        .and_then(Value::as_integer)
                        .map(|n| n as f64);
                    if let Some(n) = n.or(switch.as_ref().map(|_| neutral[i])) {
                        spin.set_value(n);
                    }
                }
            }
        }),
        connect: Box::new(move |set, unset| {
            if let Some(switch) = &switch {
                let (spins, set) = (spins.clone(), set.clone());
                switch.connect_active_notify(move |switch| {
                    for spin in spins.iter() {
                        spin.set_sensitive(switch.is_active());
                    }
                    if switch.is_active() {
                        set(pair(&spins));
                    } else {
                        unset();
                    }
                });
            }
            for spin in spins.iter() {
                let (spins, set, switch) = (spins.clone(), set.clone(), switch.clone());
                spin.connect_value_changed(move |_| {
                    if switch.as_ref().is_none_or(|s| s.is_active()) {
                        set(pair(&spins));
                    }
                });
            }
        }),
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
        connect: Box::new(move |set, _| {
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
    }
}

/// A cursor or icon theme: one of `themes`, those installed, the one in use
/// if it's another, or `unset`'s (nothing set).
fn theme_editor(
    store: &Store,
    path: &[&str],
    mut themes: Vec<String>,
    unset: Option<String>,
) -> Editor {
    if let Some(current) = store.get(path).0.as_ref().and_then(Value::as_str) {
        if !themes.iter().any(|t| t == current) {
            themes.push(current.to_string());
        }
    }
    choice_editor(
        themes
            .into_iter()
            .map(|t| (Value::from(t.as_str()), t))
            .collect(),
        unset,
    )
}

/// Any other string: typed, applied with Enter or when the entry is left.
/// With `empty_unsets` (a rule's), cleared takes the key out rather than
/// setting "" (which a rule would match, or Pila refuse).
fn text_editor(empty_unsets: bool) -> Editor {
    let row = adw::ActionRow::new();
    let entry = gtk::Entry::new();
    entry.set_valign(gtk::Align::Center);
    row.add_suffix(&entry);
    // The text shown: leaving the entry unchanged writes nothing.
    let shown = Rc::new(RefCell::new(String::new()));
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
        connect: Box::new(move |set, unset| {
            let apply = {
                let entry = entry.clone();
                move || {
                    let text = entry.text().to_string();
                    if *shown.borrow() != text {
                        *shown.borrow_mut() = text.clone();
                        if empty_unsets && text.is_empty() {
                            unset();
                        } else {
                            set(Value::from(text));
                        }
                    }
                }
            };
            let apply_on_leave = apply.clone();
            entry.connect_activate(move |_| apply());
            let focus = gtk::EventControllerFocus::new();
            focus.connect_leave(move |_| apply_on_leave());
            entry.add_controller(focus);
        }),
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

    #[test]
    fn values_are_the_same_whatever_their_spelling() {
        let parsed: toml_edit::DocumentMut = "a = 'x'\nb = 0x10\n".parse().unwrap();
        let a = parsed["a"].as_value().unwrap();
        let b = parsed["b"].as_value().unwrap();
        assert!(same(a, &Value::from("x")));
        assert!(same(b, &Value::from(16)));
        assert!(!same(a, &Value::from(true)));
    }
}
