//! The Shortcuts page: the modifier and the defaults' switch, every binding
//! in effect by what it's for (`bindings::effective`), the defaults taken
//! out, and the touchpad's swipes. A binding is edited in a dialog that
//! takes the keys as they're pressed: while it listens, the window asks
//! Pila for every key (keyboard-shortcuts-inhibit, which Pila grants), so
//! that Pila's own shortcuts reach it too.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use adw::prelude::*;
use gtk::{gdk, glib};
use pila_settings_model::{
    actions::{self, Group},
    bindings::{self, Binding, Change, BINDINGS, GESTURES},
    document::{Config, Source},
    schema,
};

use crate::{
    i18n::{tr, tr_with},
    rows::{self, combo_row},
    store::Store,
};

struct View {
    page: glib::WeakRef<adw::PreferencesPage>,
    store: Rc<Store>,
    groups: RefCell<Vec<adw::PreferencesGroup>>,
    /// A rebuild asked for and not done yet: several changes, one rebuild.
    refill_asked: Cell<bool>,
}

pub fn page(store: &Rc<Store>) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::new();
    let view = Rc::new(View {
        page: page.downgrade(),
        store: store.clone(),
        groups: RefCell::new(Vec::new()),
        refill_asked: Cell::new(false),
    });
    view.fill();
    // The modifier, the defaults' switch and the bindings themselves all
    // change what's listed.
    store.connect_changed(move || {
        if view.page.upgrade().is_none() {
            return false;
        }
        view.refill();
        true
    });
    page
}

/// What `action` does, in the user's language.
pub fn describe(action: &str) -> String {
    match actions::describe(action) {
        Some((text, values)) => {
            let values: Vec<(&str, &str)> = values.iter().map(|(k, v)| (*k, v.as_str())).collect();
            tr_with(text, &values)
        }
        None => action.to_string(),
    }
}

fn group_title(group: Group) -> String {
    match group {
        Group::Apps => tr("Apps and commands"),
        Group::Windows => tr("Windows"),
        Group::Workspaces => tr("Workspaces and monitors"),
        Group::Pila => tr("Pila and the session"),
    }
}

/// Where a binding is in its group: the choices' order, then its keys.
fn order(binding: &Binding) -> (usize, String) {
    let action = actions::normal(&binding.action);
    let index = actions::CHOICES
        .iter()
        .position(|(a, _)| *a == action)
        .unwrap_or(actions::CHOICES.len());
    (index, binding.combo.clone())
}

/// The defaults alone: what a config with nothing set has.
fn defaults(table: &str) -> Vec<Binding> {
    Config::from_text(std::path::Path::new("/nonexistent/config.toml"), "")
        .map(|config| bindings::effective(&config, table).bound)
        .unwrap_or_default()
}

/// `change`, or putting the default back when that's what it comes to.
fn set_or_restore(store: &Rc<Store>, table: &str, combo: &str, change: Change) {
    let mod_key = store.read(bindings::mod_key);
    let keys = bindings::same_keys(combo, &mod_key);
    let default = defaults(table)
        .into_iter()
        .find(|b| bindings::same_keys(&b.combo, &mod_key) == keys);
    let is_default = match (&change, &default) {
        (
            Change::Set {
                action,
                repeat,
                allow_when_locked,
                ..
            },
            Some(d),
        ) => {
            actions::normal(action) == actions::normal(&d.action)
                && *repeat == d.repeat
                && *allow_when_locked == d.allow_when_locked
        }
        _ => false,
    };
    if is_default {
        store.change_binding(Change::Restore {
            table: table.to_string(),
            combo: combo.to_string(),
        });
    } else {
        store.change_binding(change);
    }
}

impl View {
    fn refill(self: &Rc<Self>) {
        if self.refill_asked.replace(true) {
            return;
        }
        let view = self.clone();
        glib::idle_add_local_once(move || {
            view.refill_asked.set(false);
            view.fill();
        });
    }

    fn fill(self: &Rc<Self>) {
        let Some(page) = self.page.upgrade() else {
            return;
        };
        for group in self.groups.borrow_mut().drain(..) {
            page.remove(&group);
        }
        let mut groups = vec![self.general_group()];
        let effective = self.store.read(|c| bindings::effective(c, BINDINGS));
        let mut bound = effective.bound.clone();
        bound.sort_by_key(order);
        for group in [Group::Apps, Group::Windows, Group::Workspaces, Group::Pila] {
            let these: Vec<&Binding> = bound
                .iter()
                .filter(|b| actions::group(&b.action) == group)
                .collect();
            if these.is_empty() && group != Group::Apps {
                continue;
            }
            let preferences = adw::PreferencesGroup::new();
            preferences.set_title(&group_title(group));
            if group == Group::Apps {
                let add = gtk::Button::new();
                add.set_child(Some(
                    &adw::ButtonContent::builder()
                        .icon_name("list-add-symbolic")
                        .label(tr("Add a shortcut"))
                        .build(),
                ));
                add.add_css_class("flat");
                let view = self.clone();
                add.connect_clicked(move |_| view.edit(None));
                preferences.set_header_suffix(Some(&add));
            }
            for binding in these {
                preferences.add(&self.binding_row(binding));
            }
            groups.push(preferences);
        }
        if !effective.off.is_empty() {
            groups.push(self.off_group(&effective.off));
        }
        groups.push(self.gestures_group());
        for group in groups {
            page.add(&group);
            self.groups.borrow_mut().push(group);
        }
    }

    fn general_group(&self) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::new();
        group.set_title(&tr("Keys"));
        group.set_description(Some(&tr(
            "Mod is the modifier key Pila's shortcuts are written with.",
        )));
        for name in ["mod", "default-bindings"] {
            if let Some(key) = schema::TOP.key(name) {
                group.add(&rows::key_row(&self.store, &schema::TOP, key));
            }
        }
        group
    }

    fn binding_row(self: &Rc<Self>, binding: &Binding) -> adw::ActionRow {
        let row = adw::ActionRow::new();
        row.set_title(&glib::markup_escape_text(&describe(&binding.action)));
        row.set_title_lines(2);
        if let Source::Include(path) = &binding.source {
            let file = path.file_name().map(|f| f.to_string_lossy().into_owned());
            row.set_subtitle(&glib::markup_escape_text(&tr_with(
                "Set in {file}",
                &[("file", &file.unwrap_or_default())],
            )));
        }
        let mod_key = self.store.read(bindings::mod_key);
        row.add_suffix(&caps_box(&binding.combo, &mod_key));
        row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
        row.set_activatable(true);
        let (view, binding) = (self.clone(), binding.clone());
        row.connect_activated(move |_| view.edit(Some(binding.clone())));
        row
    }

    fn off_group(self: &Rc<Self>, off: &[Binding]) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::new();
        group.set_title(&tr("Turned off"));
        group.set_description(Some(&tr("Default shortcuts the config takes out.")));
        let mod_key = self.store.read(bindings::mod_key);
        for binding in off {
            let row = adw::ActionRow::new();
            row.set_title(&glib::markup_escape_text(&describe(&binding.action)));
            let caps = caps_box(&binding.combo, &mod_key);
            caps.add_css_class("dim-label");
            row.add_suffix(&caps);
            let button = gtk::Button::with_label(&tr("Turn back on"));
            button.set_valign(gtk::Align::Center);
            let (store, combo) = (self.store.clone(), binding.combo.clone());
            button.connect_clicked(move |_| {
                store.change_binding(Change::Restore {
                    table: BINDINGS.into(),
                    combo: combo.clone(),
                });
            });
            row.add_suffix(&button);
            group.add(&row);
        }
        group
    }

    fn gestures_group(self: &Rc<Self>) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::new();
        group.set_title(&tr("Touchpad swipes"));
        group.set_description(Some(&tr(
            "A number of fingers with something bound is Pila's; apps get the others.",
        )));
        let bound = self.store.read(|c| bindings::effective(c, GESTURES).bound);
        let directions = [
            ("left", tr("left")),
            ("right", tr("right")),
            ("up", tr("up")),
            ("down", tr("down")),
        ];
        for fingers in 3..=5 {
            for (direction, direction_label) in &directions {
                let gesture = format!("swipe-{fingers}-{direction}");
                let current = bound
                    .iter()
                    .find(|b| b.combo == gesture)
                    .map(|b| actions::normal(&b.action));
                let mut choices: Vec<(Option<String>, String)> = vec![(None, tr("Nothing"))];
                choices.extend(
                    actions::CHOICES
                        .iter()
                        .map(|(a, _)| (Some(a.to_string()), describe(a))),
                );
                if let Some(current) = &current {
                    if !choices.iter().any(|(a, _)| a.as_ref() == Some(current)) {
                        choices.push((Some(current.clone()), describe(current)));
                    }
                }
                let labels: Vec<&str> = choices.iter().map(|(_, l)| l.as_str()).collect();
                let row = combo_row(&labels);
                row.set_title(&tr_with(
                    "{fingers} fingers {direction}",
                    &[
                        ("fingers", &fingers.to_string()),
                        ("direction", direction_label),
                    ],
                ));
                let selected = choices.iter().position(|(a, _)| *a == current).unwrap_or(0);
                row.set_selected(selected as u32);
                let store = self.store.clone();
                row.connect_selected_notify(move |row| {
                    let Some((action, _)) = choices.get(row.selected() as usize) else {
                        return;
                    };
                    match action {
                        Some(action) => set_or_restore(
                            &store,
                            GESTURES,
                            &gesture,
                            Change::Set {
                                table: GESTURES.into(),
                                combo: gesture.clone(),
                                action: action.clone(),
                                repeat: false,
                                allow_when_locked: false,
                            },
                        ),
                        None => store.change_binding(Change::Remove {
                            table: GESTURES.into(),
                            combo: gesture.clone(),
                        }),
                    }
                });
                group.add(&row);
            }
        }
        group
    }

    /// The dialog editing `binding`, or adding one.
    fn edit(self: &Rc<Self>, binding: Option<Binding>) {
        let Some(page) = self.page.upgrade() else {
            return;
        };
        Editor::open(self.store.clone(), binding, &page);
    }
}

/// A modifier key's name as a combo writes it.
fn modifier_name(keyval: gdk::Key) -> Option<&'static str> {
    use gdk::Key;
    match keyval {
        Key::Super_L | Key::Super_R | Key::Meta_L | Key::Meta_R | Key::Hyper_L | Key::Hyper_R => {
            Some("super")
        }
        Key::Control_L | Key::Control_R => Some("ctrl"),
        Key::Alt_L | Key::Alt_R | Key::ISO_Level3_Shift => Some("alt"),
        Key::Shift_L | Key::Shift_R => Some("shift"),
        _ => None,
    }
}

/// A combo written for the keys pressed: `Mod` for the modifier it is,
/// the others by name, then the key.
fn combo_text(modifiers: &[&str], key: &str, mod_key: &str) -> String {
    let mut parts: Vec<String> = Vec::new();
    if modifiers.contains(&mod_key) {
        parts.push("Mod".into());
    }
    for (name, written) in [
        ("super", "Super"),
        ("ctrl", "Ctrl"),
        ("alt", "Alt"),
        ("shift", "Shift"),
    ] {
        if name != mod_key && modifiers.contains(&name) {
            parts.push(written.into());
        }
    }
    // A letter as Pila's examples write it.
    let key = if key.len() == 1 {
        key.to_ascii_uppercase()
    } else {
        key.to_string()
    };
    parts.push(key);
    parts.join("+")
}

/// The keycaps of `combo`: its modifiers (`Mod` by the key it is), then
/// its key, as a person reads it.
pub fn caps(combo: &str, mod_key: &str) -> Vec<String> {
    let modifier = |part: &str| match part.to_ascii_lowercase().as_str() {
        "mod" => Some(mod_key.to_string()),
        "control" | "ctrl" => Some("ctrl".into()),
        "logo" | "win" | "super" => Some("super".into()),
        "alt" => Some("alt".into()),
        "shift" => Some("shift".into()),
        _ => None,
    };
    let modifier_label = |name: &str| match name {
        "super" => "Super".to_string(),
        "ctrl" => "Ctrl".to_string(),
        "alt" => "Alt".to_string(),
        _ => "Shift".to_string(),
    };
    let mut parts: Vec<&str> = combo.split('+').map(str::trim).collect();
    let Some(key) = parts.pop() else {
        return Vec::new();
    };
    if parts.is_empty() {
        if let Some(tapped) = modifier(key) {
            return vec![tr_with("{key} (tap)", &[("key", &modifier_label(&tapped))])];
        }
    }
    let mut caps: Vec<String> = Vec::new();
    for wanted in ["super", "ctrl", "alt", "shift"] {
        if parts.iter().any(|p| modifier(p).as_deref() == Some(wanted)) {
            caps.push(modifier_label(wanted));
        }
    }
    caps.push(key_label(key));
    caps
}

fn key_label(key: &str) -> String {
    let lower = key.to_ascii_lowercase();
    let wheel = match lower.as_str() {
        "wheelscrollup" => Some(tr("Wheel ↑")),
        "wheelscrolldown" => Some(tr("Wheel ↓")),
        "wheelscrollleft" => Some(tr("Wheel ←")),
        "wheelscrollright" => Some(tr("Wheel →")),
        _ => None,
    };
    if let Some(wheel) = wheel {
        return wheel;
    }
    match lower.as_str() {
        "left" => return "←".into(),
        "right" => return "→".into(),
        "up" => return "↑".into(),
        "down" => return "↓".into(),
        "return" => return tr("Enter"),
        "space" => return tr("Space"),
        "xf86audioraisevolume" => return tr("Volume up"),
        "xf86audiolowervolume" => return tr("Volume down"),
        "xf86audiomute" => return tr("Mute"),
        "xf86audiomicmute" => return tr("Microphone mute"),
        "xf86monbrightnessup" => return tr("Brightness up"),
        "xf86monbrightnessdown" => return tr("Brightness down"),
        "xf86audioplay" => return tr("Play"),
        "xf86audiopause" => return tr("Pause"),
        "xf86audionext" => return tr("Next track"),
        "xf86audioprev" => return tr("Previous track"),
        "xf86audiostop" => return tr("Stop"),
        _ => {}
    }
    if let Some(c) = gdk::Key::from_name(key).and_then(|k| k.to_unicode()) {
        if c.is_alphanumeric() || c.is_ascii_punctuation() {
            return c.to_uppercase().collect();
        }
    }
    key.strip_prefix("XF86").unwrap_or(key).replace('_', " ")
}

fn caps_box(combo: &str, mod_key: &str) -> gtk::Box {
    let caps = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    caps.set_valign(gtk::Align::Center);
    for cap in self::caps(combo, mod_key) {
        let label = gtk::Label::new(Some(&cap));
        label.add_css_class("keycap");
        caps.append(&label);
    }
    caps
}

/// The dialog editing a binding.
struct Editor {
    store: Rc<Store>,
    original: Option<Binding>,
    dialog: adw::Dialog,
    combo: RefCell<Option<String>>,
    keys_row: adw::ActionRow,
    /// The combo's keycaps, before the button that changes them.
    caps: gtk::Box,
    listening: Cell<bool>,
    /// A modifier pressed alone so far: a tap if it's released so.
    alone: Cell<Option<gdk::Key>>,
    action: adw::ComboRow,
    actions: Vec<Option<String>>,
    command: adw::EntryRow,
    repeat: adw::SwitchRow,
    locked: adw::SwitchRow,
    save: gtk::Button,
}

impl Editor {
    fn open(store: Rc<Store>, original: Option<Binding>, parent: &impl IsA<gtk::Widget>) {
        let dialog = adw::Dialog::new();
        dialog.set_title(&if original.is_some() {
            tr("Shortcut")
        } else {
            tr("New shortcut")
        });
        dialog.set_content_width(480);
        // Room for every row without scrolling (a page's own height is
        // small: it scrolls).
        dialog.set_content_height(if original.is_some() { 470 } else { 400 });
        let header = adw::HeaderBar::new();
        header.set_show_end_title_buttons(false);
        header.set_show_start_title_buttons(false);
        let cancel = gtk::Button::with_label(&tr("Cancel"));
        let save = gtk::Button::with_label(&tr("Save"));
        save.add_css_class("suggested-action");
        header.pack_start(&cancel);
        header.pack_end(&save);
        let page = adw::PreferencesPage::new();
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        toolbar.set_content(Some(&page));
        dialog.set_child(Some(&toolbar));

        let keys = adw::PreferencesGroup::new();
        let keys_row = adw::ActionRow::new();
        keys_row.set_title(&tr("Keys"));
        let caps = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        caps.set_valign(gtk::Align::Center);
        keys_row.add_suffix(&caps);
        let change = gtk::Button::with_label(&tr("Change"));
        change.set_valign(gtk::Align::Center);
        keys_row.add_suffix(&change);
        keys.add(&keys_row);
        page.add(&keys);

        let what = adw::PreferencesGroup::new();
        let current = original.as_ref().map(|b| actions::normal(&b.action));
        let spawns = current.as_deref().is_some_and(|a| a.starts_with("spawn "));
        let mut actions: Vec<Option<String>> = vec![None];
        let mut labels = vec![tr("Run a command")];
        for (action, _) in actions::CHOICES {
            actions.push(Some(action.to_string()));
            labels.push(describe(action));
        }
        if let Some(current) = current.as_ref().filter(|_| !spawns) {
            if !actions.iter().any(|a| a.as_ref() == Some(current)) {
                actions.push(Some(current.clone()));
                labels.push(describe(current));
            }
        }
        let label_refs: Vec<&str> = labels.iter().map(String::as_str).collect();
        let action = combo_row(&label_refs);
        action.set_title(&tr("Does"));
        let selected = match &current {
            Some(c) if !spawns => actions
                .iter()
                .position(|a| a.as_ref() == Some(c))
                .unwrap_or(0),
            // A new one: most often a command.
            _ => 0,
        };
        action.set_selected(selected as u32);
        what.add(&action);
        let command = adw::EntryRow::new();
        command.set_title(&tr("Command"));
        if let Some(c) = current.as_deref().and_then(|c| c.strip_prefix("spawn ")) {
            command.set_text(c);
        }
        what.add(&command);
        let repeat = adw::SwitchRow::new();
        repeat.set_title(&tr("Repeat while held"));
        repeat.set_active(original.as_ref().is_some_and(|b| b.repeat));
        what.add(&repeat);
        let locked = adw::SwitchRow::new();
        locked.set_title(&tr("On the lock screen too"));
        locked.set_active(original.as_ref().is_some_and(|b| b.allow_when_locked));
        what.add(&locked);
        page.add(&what);

        if original.is_some() {
            let remove_group = adw::PreferencesGroup::new();
            let remove = gtk::Button::with_label(&tr("Remove the shortcut"));
            remove.add_css_class("destructive-action");
            remove.set_halign(gtk::Align::Center);
            remove_group.add(&remove);
            page.add(&remove_group);
            let (store, original, dialog) = (store.clone(), original.clone(), dialog.clone());
            remove.connect_clicked(move |_| {
                if let Some(original) = &original {
                    store.change_binding(Change::Remove {
                        table: BINDINGS.into(),
                        combo: original.combo.clone(),
                    });
                }
                dialog.close();
            });
        }

        let editor = Rc::new(Editor {
            store,
            combo: RefCell::new(original.as_ref().map(|b| b.combo.clone())),
            original,
            dialog: dialog.clone(),
            keys_row,
            caps,
            listening: Cell::new(false),
            alone: Cell::new(None),
            action,
            actions,
            command,
            repeat,
            locked,
            save: save.clone(),
        });
        editor.show_keys();
        editor.update();

        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        {
            let editor = editor.clone();
            keys.connect_key_pressed(move |controller, keyval, keycode, state| {
                editor.pressed(controller, keyval, keycode, state)
            });
        }
        {
            let editor = editor.clone();
            keys.connect_key_released(move |_, keyval, _, state| {
                editor.released(keyval, state);
            });
        }
        dialog.add_controller(keys);
        {
            let editor = editor.clone();
            change.connect_clicked(move |_| editor.listen(true));
        }
        for row in [&editor.repeat, &editor.locked] {
            let editor = editor.clone();
            row.connect_active_notify(move |_| editor.update());
        }
        {
            let weak = Rc::downgrade(&editor);
            editor.action.connect_selected_notify(move |_| {
                if let Some(editor) = weak.upgrade() {
                    editor.update();
                }
            });
        }
        {
            let weak = Rc::downgrade(&editor);
            editor.command.connect_changed(move |_| {
                if let Some(editor) = weak.upgrade() {
                    editor.update();
                }
            });
        }
        cancel.connect_clicked({
            let dialog = dialog.clone();
            move |_| {
                dialog.close();
            }
        });
        {
            let editor = editor.clone();
            save.connect_clicked(move |_| editor.save());
        }
        {
            let editor = editor.clone();
            dialog.connect_closed(move |_| editor.listen(false));
        }
        dialog.present(Some(parent));
        if editor.combo.borrow().is_none() {
            editor.listen(true);
        }
    }

    /// The action chosen, as a binding writes it; `None` while a command
    /// is still empty.
    fn chosen_action(&self) -> Option<String> {
        match self.actions.get(self.action.selected() as usize) {
            Some(Some(action)) => Some(action.clone()),
            _ => {
                let command = self.command.text();
                let command = command.trim();
                (!command.is_empty()).then(|| format!("spawn {command}"))
            }
        }
    }

    /// Show what fits the choices: the command for `spawn`, repeating for a
    /// key (not a tap or a wheel), the lock screen for `spawn`.
    fn update(&self) {
        let spawns = matches!(
            self.actions.get(self.action.selected() as usize),
            Some(None)
        );
        self.command.set_visible(spawns);
        self.locked.set_visible(spawns);
        let combo = self.combo.borrow().clone();
        let mod_key = self.store.read(bindings::mod_key);
        let is_key = combo.as_deref().is_some_and(|c| {
            let wheel = c.to_ascii_lowercase().contains("wheelscroll");
            let tap = bindings::same_keys(c, &mod_key).is_some_and(|(mods, key)| {
                mods.len() == 1 && key.ends_with("_l") && !c.contains('+')
            });
            !wheel && !tap
        });
        self.repeat.set_visible(is_key);
        self.save.set_sensitive(
            combo.is_some() && self.chosen_action().is_some() && !self.listening.get(),
        );
    }

    fn show_keys(&self) {
        let mod_key = self.store.read(bindings::mod_key);
        while let Some(child) = self.caps.first_child() {
            self.caps.remove(&child);
        }
        if let Some(combo) = self.combo.borrow().as_deref() {
            for cap in caps(combo, &mod_key) {
                let label = gtk::Label::new(Some(&cap));
                label.add_css_class("keycap");
                self.caps.append(&label);
            }
        }
        let combo = self.combo.borrow().clone();
        let subtitle = if self.listening.get() {
            tr("Press the keys; Esc to cancel")
        } else {
            match combo.as_deref().and_then(|c| self.taken_by(c)) {
                Some(other) => tr_with(
                    "Replaces \u{201c}{action}\u{201d}",
                    &[("action", &describe(&other.action))],
                ),
                None => String::new(),
            }
        };
        self.keys_row
            .set_subtitle(&glib::markup_escape_text(&subtitle));
    }

    /// The binding that has `combo`'s keys now, but the one edited.
    fn taken_by(&self, combo: &str) -> Option<Binding> {
        let mod_key = self.store.read(bindings::mod_key);
        let keys = bindings::same_keys(combo, &mod_key);
        let original = self
            .original
            .as_ref()
            .and_then(|o| bindings::same_keys(&o.combo, &mod_key));
        if keys == original {
            return None;
        }
        self.store
            .read(|c| bindings::effective(c, BINDINGS).bound)
            .into_iter()
            .find(|b| bindings::same_keys(&b.combo, &mod_key) == keys)
    }

    /// Start or stop taking keys: while it does, the window has every key,
    /// Pila's shortcuts' too.
    fn listen(&self, on: bool) {
        if self.listening.replace(on) == on {
            return;
        }
        self.alone.set(None);
        let toplevel = self
            .dialog
            .root()
            .and_then(|root| root.surface())
            .and_then(|surface| surface.downcast::<gdk::Toplevel>().ok());
        if let Some(toplevel) = toplevel {
            if on {
                toplevel.inhibit_system_shortcuts(None::<&gdk::Event>);
            } else {
                toplevel.restore_system_shortcuts();
            }
        }
        self.show_keys();
        self.update();
    }

    fn modifiers(state: gdk::ModifierType) -> Vec<&'static str> {
        [
            (gdk::ModifierType::SUPER_MASK, "super"),
            (gdk::ModifierType::CONTROL_MASK, "ctrl"),
            (gdk::ModifierType::ALT_MASK, "alt"),
            (gdk::ModifierType::SHIFT_MASK, "shift"),
        ]
        .into_iter()
        .filter(|(mask, _)| state.contains(*mask))
        .map(|(_, name)| name)
        .collect()
    }

    fn pressed(
        &self,
        controller: &gtk::EventControllerKey,
        keyval: gdk::Key,
        keycode: u32,
        state: gdk::ModifierType,
    ) -> glib::Propagation {
        if !self.listening.get() {
            return glib::Propagation::Proceed;
        }
        let held = Self::modifiers(state);
        if modifier_name(keyval).is_some() {
            self.alone.set(held.is_empty().then_some(keyval));
            return glib::Propagation::Stop;
        }
        self.alone.set(None);
        if keyval == gdk::Key::Escape && held.is_empty() {
            self.listen(false);
            return glib::Propagation::Stop;
        }
        // The key as Pila matches it: unshifted, in the first layout.
        let display = controller
            .widget()
            .map(|w| w.display())
            .or_else(gdk::Display::default);
        let unshifted = display
            .and_then(|d| d.translate_key(keycode, gdk::ModifierType::empty(), 0))
            .map_or(keyval, |(key, ..)| key);
        let Some(name) = unshifted.name() else {
            return glib::Propagation::Stop;
        };
        let mod_key = self.store.read(bindings::mod_key);
        self.combo.replace(Some(combo_text(&held, &name, &mod_key)));
        self.listen(false);
        glib::Propagation::Stop
    }

    fn released(&self, keyval: gdk::Key, _state: gdk::ModifierType) {
        if !self.listening.get() || self.alone.get() != Some(keyval) {
            return;
        }
        let Some(name) = modifier_name(keyval).filter(|n| *n != "shift") else {
            return;
        };
        let mod_key = self.store.read(bindings::mod_key);
        let combo = if name == mod_key {
            "Mod".to_string()
        } else {
            let mut written = name.to_string();
            written[..1].make_ascii_uppercase();
            written
        };
        self.combo.replace(Some(combo));
        self.listen(false);
    }

    fn save(&self) {
        let (Some(combo), Some(action)) = (self.combo.borrow().clone(), self.chosen_action())
        else {
            return;
        };
        let mod_key = self.store.read(bindings::mod_key);
        if let Some(original) = &self.original {
            if bindings::same_keys(&original.combo, &mod_key)
                != bindings::same_keys(&combo, &mod_key)
            {
                self.store.change_binding(Change::Remove {
                    table: BINDINGS.into(),
                    combo: original.combo.clone(),
                });
            }
        }
        let spawns = action.starts_with("spawn ");
        set_or_restore(
            &self.store,
            BINDINGS,
            &combo,
            Change::Set {
                table: BINDINGS.into(),
                combo: combo.clone(),
                action,
                repeat: self.repeat.is_visible() && self.repeat.is_active(),
                allow_when_locked: spawns && self.locked.is_active(),
            },
        );
        self.dialog.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_pressed_are_written_as_pila_reads_them() {
        assert_eq!(combo_text(&["super", "shift"], "q", "super"), "Mod+Shift+Q");
        assert_eq!(
            combo_text(&["alt", "super"], "Return", "super"),
            "Mod+Alt+Return"
        );
        assert_eq!(combo_text(&["ctrl"], "F5", "alt"), "Ctrl+F5");
        assert_eq!(combo_text(&[], "XF86AudioPlay", "super"), "XF86AudioPlay");
        for (text, mod_key) in [("Mod+Shift+Q", "super"), ("Mod+Alt+Return", "super")] {
            assert!(bindings::same_keys(text, mod_key).is_some());
        }
    }

    #[test]
    fn keycaps_read_as_a_person_does() {
        assert_eq!(caps("Mod+Shift+Q", "super"), ["Super", "Shift", "Q"]);
        assert_eq!(caps("Mod", "alt"), ["Alt (tap)"]);
        assert_eq!(caps("Alt+Tab", "super"), ["Alt", "Tab"]);
        assert_eq!(caps("Mod+Left", "super"), ["Super", "←"]);
        assert_eq!(caps("Mod+Shift+slash", "super"), ["Super", "Shift", "/"]);
        assert_eq!(caps("Mod+WheelScrollDown", "super"), ["Super", "Wheel ↓"]);
        assert_eq!(caps("XF86AudioRaiseVolume", "super"), ["Volume up"]);
        assert_eq!(caps("XF86Calculator", "super"), ["Calculator"]);
        assert_eq!(caps("Mod+Page_Down", "super"), ["Super", "Page Down"]);
        // Every name a file may give a modifier, in one order.
        assert_eq!(
            caps("Shift+Logo+Control+a", "alt"),
            ["Super", "Ctrl", "Shift", "A"]
        );
        assert_eq!(caps("Win+Up", "alt"), ["Super", "↑"]);
        assert_eq!(caps("Mod+Shift", "super"), ["Super", "Shift"]);
        assert_eq!(caps("Ctrl", "super"), ["Ctrl (tap)"]);
        assert_eq!(caps("", "super"), [""]);
        for (wheel, arrow) in [
            ("WheelScrollUp", "Wheel ↑"),
            ("WheelScrollLeft", "Wheel ←"),
            ("WheelScrollRight", "Wheel →"),
        ] {
            assert_eq!(caps(&format!("Mod+{wheel}"), "super"), ["Super", arrow]);
        }
        assert_eq!(caps("Mod+Return", "super"), ["Super", "Enter"]);
        assert_eq!(caps("Mod+space", "super"), ["Super", "Space"]);
    }

    #[test]
    fn every_modifier_key_has_its_name_and_others_none() {
        use gdk::Key;
        for (key, name) in [
            (Key::Super_R, "super"),
            (Key::Meta_L, "super"),
            (Key::Hyper_R, "super"),
            (Key::Control_R, "ctrl"),
            (Key::ISO_Level3_Shift, "alt"),
            (Key::Alt_R, "alt"),
            (Key::Shift_R, "shift"),
        ] {
            assert_eq!(modifier_name(key), Some(name), "{key:?}");
        }
        assert_eq!(modifier_name(Key::a), None);
        assert_eq!(modifier_name(Key::Caps_Lock), None);
    }

    /// An action the app has no words for is shown as the file writes it.
    #[test]
    fn an_action_it_doesnt_know_reads_as_written() {
        assert_eq!(describe("no-such-action"), "no-such-action");
        assert_eq!(describe("workspace 1 2"), "workspace 1 2");
        assert_eq!(describe("spawn foot"), "Run foot");
        assert_eq!(describe("workspace 3"), "Workspace 3");
    }
}
