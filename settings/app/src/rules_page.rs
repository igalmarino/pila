//! The Rules page: window rules, layer rules and who may capture the
//! screen. A rule's keys are edited in a dialog, by rows on the paths
//! through its place in the array (`document::at`); a new window rule
//! starts from the windows open (`ipc::windows`), a new one of anything
//! from what it matches, never from nothing: a rule that matches nothing
//! in particular applies to everything. The screen shares apps had the
//! portal remember are Pila's to list and forget (`ipc::screen_shares`),
//! not the file's.

use std::{cell::Cell, cell::RefCell, rc::Rc};

use adw::prelude::*;
use gtk::{gio, glib};
use pila_settings_model::{
    document::{at, Source},
    ipc,
    schema::{self, Table},
};
use toml_edit::Value;

use crate::{
    displays_page,
    i18n::{tr, tr_later, tr_with},
    rows::{self, combo_row},
    store::Store,
};

/// What a kind of rule is matched by, and says.
struct Kind {
    table: &'static Table,
    /// The keys that pick what it applies to.
    matchers: &'static [&'static str],
    title: &'static str,
    description: &'static str,
    add: &'static str,
    /// What a rule matching nothing in particular is said to apply to.
    everything: &'static str,
}

const WINDOWS: Kind = Kind {
    table: &schema::WINDOW_RULE,
    matchers: &["app-id", "title", "tag"],
    title: tr_later("Window rules"),
    description: tr_later(
        "For the windows an app id, title or tag matches (* stands for anything). \
                  A later rule overrides an earlier one.",
    ),
    add: tr_later("Add a window rule"),
    everything: tr_later("Every window"),
};

const LAYERS: Kind = Kind {
    table: &schema::LAYER_RULE,
    matchers: &["namespace"],
    title: tr_later("Bars, launchers and notifications"),
    description: tr_later("Rules for the surfaces of desktop tools, matched by namespace."),
    add: tr_later("Add a rule for a desktop tool"),
    everything: tr_later("Every bar, launcher and notification"),
};

// Translators: what goes between the items of a list on one line ("Open
// maximized, Opacity"): your language's own (Chinese's is 、).
const LIST_SEPARATOR: &str = tr_later(", ");

struct View {
    page: glib::WeakRef<adw::PreferencesPage>,
    store: Rc<Store>,
    groups: RefCell<Vec<adw::PreferencesGroup>>,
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
    // Its lists: the rules and the programs' permissions (`[permissions]`'
    // switches are rows that follow their own changes).
    let lists = [
        WINDOWS.table.name,
        LAYERS.table.name,
        schema::PERMISSION.name,
    ];
    store.connect_changed(move |change| {
        if view.page.upgrade().is_none() {
            return false;
        }
        if lists.contains(&change.table()) {
            view.refill();
        }
        true
    });
    page
}

/// A rule's text value.
fn text(store: &Store, path: &[&str]) -> Option<String> {
    store
        .get(path)
        .0
        .and_then(|v| v.as_str().map(str::to_string))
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
        let groups = vec![
            self.rules_group(&WINDOWS),
            self.rules_group(&LAYERS),
            self.capture_group(),
            self.programs_group(),
            shares_group(),
        ];
        for group in groups {
            page.add(&group);
            self.groups.borrow_mut().push(group);
        }
    }

    fn rules_group(self: &Rc<Self>, kind: &'static Kind) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::new();
        group.set_title(&tr(kind.title));
        group.set_description(Some(&tr(kind.description)));
        let add = add_button(&tr(kind.add));
        {
            let view = self.clone();
            add.connect_clicked(move |_| view.add_rule(kind));
        }
        group.set_header_suffix(Some(&add));
        let name = kind.table.name;
        let (count, source) = self.store.read(|c| {
            let (tables, source) = c.array(name);
            (tables.len(), source)
        });
        if count == 0 {
            let row = adw::ActionRow::new();
            row.set_title(&tr("None"));
            row.add_css_class("dim-label");
            group.add(&row);
        }
        for index in 0..count {
            let place = at(index);
            let matched: Vec<String> = kind
                .matchers
                .iter()
                .filter_map(|key| {
                    let value = text(&self.store, &[name, &place, key])?;
                    Some(match *key {
                        "app-id" | "namespace" => value,
                        "title" => tr_with("Title: {title}", &[("title", &value)]),
                        _ => tr_with("Tag: {tag}", &[("tag", &value)]),
                    })
                })
                .collect();
            let does: Vec<String> = kind
                .table
                .keys
                .iter()
                .filter(|k| !kind.matchers.contains(&k.name))
                .filter(|k| self.store.get(&[name, &place, k.name]).0.is_some())
                .map(|k| tr(k.label))
                .collect();
            let row = adw::ActionRow::new();
            row.set_title(&glib::markup_escape_text(&if matched.is_empty() {
                tr(kind.everything)
            } else {
                matched.join(&tr(LIST_SEPARATOR))
            }));
            row.set_subtitle(&glib::markup_escape_text(&if does.is_empty() {
                tr("Does nothing yet")
            } else {
                does.join(&tr(LIST_SEPARATOR))
            }));
            row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
            row.set_activatable(true);
            let view = self.clone();
            row.connect_activated(move |_| view.edit_rule(kind, index));
            group.add(&row);
        }
        if let Source::Include(path) = source {
            let file = path
                .file_name()
                .map(|f| f.to_string_lossy().into_owned())
                .unwrap_or_default();
            // The description is markup.
            group.set_description(Some(&tr_with(
                "From {file}: a change here makes your config's own copy of these rules.",
                &[("file", &glib::markup_escape_text(&file))],
            )));
        }
        group
    }

    /// Ask what a new rule matches, then make it and open it.
    fn add_rule(self: &Rc<Self>, kind: &'static Kind) {
        let Some(page) = self.page.upgrade() else {
            return;
        };
        let matcher = kind.matchers[0];
        let dialog = adw::AlertDialog::new(
            Some(&tr(kind.add)),
            Some(&if kind.table.name == schema::WINDOW_RULE.name {
                tr("The app id of the windows it's for: pick an open window, or write it.")
            } else {
                tr("The namespace of the tool's surfaces (scripts/layer-namespaces lists them).")
            }),
        );
        let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
        let list = gtk::ListBox::new();
        list.add_css_class("boxed-list");
        list.set_selection_mode(gtk::SelectionMode::None);
        let entry = adw::EntryRow::new();
        entry.set_title(&tr(schema::WINDOW_RULE
            .key(matcher)
            .or_else(|| schema::LAYER_RULE.key(matcher))
            .map_or(matcher, |k| k.label)));
        list.append(&entry);
        content.append(&list);
        if kind.table.name == schema::WINDOW_RULE.name {
            let windows = gtk::ListBox::new();
            windows.add_css_class("boxed-list");
            windows.set_selection_mode(gtk::SelectionMode::None);
            let scrolled = gtk::ScrolledWindow::new();
            scrolled.set_child(Some(&windows));
            scrolled.set_propagate_natural_height(true);
            scrolled.set_max_content_height(260);
            scrolled.set_hscrollbar_policy(gtk::PolicyType::Never);
            content.append(&scrolled);
            let entry = entry.clone();
            glib::spawn_future_local(async move {
                let found = gio::spawn_blocking(ipc::windows).await;
                let mut open: Vec<ipc::Window> = match found {
                    Ok(Ok(windows)) => windows,
                    _ => Vec::new(),
                };
                open.retain(|w| !w.app_id.is_empty());
                open.sort_by(|a, b| a.app_id.cmp(&b.app_id));
                open.dedup_by(|a, b| a.app_id == b.app_id);
                for window in open {
                    let row = adw::ActionRow::new();
                    row.set_title(&glib::markup_escape_text(&window.app_id));
                    row.set_subtitle(&glib::markup_escape_text(&window.title));
                    row.set_activatable(true);
                    let (entry, app_id) = (entry.clone(), window.app_id.clone());
                    row.connect_activated(move |_| entry.set_text(&app_id));
                    windows.append(&row);
                }
            });
        }
        dialog.set_extra_child(Some(&content));
        dialog.add_responses(&[("cancel", &tr("Cancel")), ("add", &tr("Add"))]);
        dialog.set_response_appearance("add", adw::ResponseAppearance::Suggested);
        dialog.set_response_enabled("add", false);
        dialog.set_default_response(Some("add"));
        dialog.set_close_response("cancel");
        {
            let dialog = dialog.clone();
            entry.connect_changed(move |entry| {
                dialog.set_response_enabled("add", !entry.text().trim().is_empty());
            });
        }
        let view = self.clone();
        let typed = entry.clone();
        dialog.connect_response(Some("add"), move |_, _| {
            let entry = &typed;
            let value = entry.text().trim().to_string();
            if value.is_empty() {
                return;
            }
            let name = kind.table.name;
            let index = view.store.read(|c| c.array(name).0.len());
            view.store
                .set(&[name, &at(index), matcher], Value::from(value));
            view.edit_rule(kind, index);
        });
        dialog.present(Some(&page));
        entry.grab_focus();
    }

    /// The dialog of rule `index`: what it matches, what it does.
    fn edit_rule(self: &Rc<Self>, kind: &'static Kind, index: usize) {
        let Some(page) = self.page.upgrade() else {
            return;
        };
        let name = kind.table.name;
        let place = at(index);
        let path = |key: &str| vec![name.to_string(), place.clone(), key.to_string()];
        let dialog = adw::Dialog::new();
        dialog.set_title(&tr(if name == schema::WINDOW_RULE.name {
            tr_later("Window rule")
        } else {
            tr_later("Rule")
        }));
        dialog.set_content_width(560);
        dialog.set_content_height(640);
        let content = adw::PreferencesPage::new();
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&adw::HeaderBar::new());
        toolbar.set_content(Some(&content));
        dialog.set_child(Some(&toolbar));

        let matches = adw::PreferencesGroup::new();
        matches.set_title(&tr("What it applies to"));
        matches.set_description(Some(&tr("* stands for any characters.")));
        let does = adw::PreferencesGroup::new();
        does.set_title(&tr("What it does"));
        for key in kind.table.keys {
            let row = if key.name == "open-on-output" {
                self.output_row(path(key.name), key)
            } else {
                rows::row_at(&self.store, path(key.name), key).upcast()
            };
            if kind.matchers.contains(&key.name) {
                matches.add(&row);
            } else {
                does.add(&row);
            }
        }
        content.add(&matches);
        content.add(&does);

        let remove_group = adw::PreferencesGroup::new();
        let remove = gtk::Button::with_label(&tr("Remove the rule"));
        remove.add_css_class("destructive-action");
        remove.set_halign(gtk::Align::Center);
        remove_group.add(&remove);
        content.add(&remove_group);
        {
            let (store, dialog) = (self.store.clone(), dialog.clone());
            remove.connect_clicked(move |button| {
                button.set_sensitive(false);
                store.remove_from_array(name, index);
                dialog.close();
            });
        }
        dialog.present(Some(&page));
    }

    /// The monitor a window opens on: one of those connected, or a name
    /// already written.
    fn output_row(&self, path: Vec<String>, key: &'static schema::Key) -> gtk::Widget {
        let monitors = displays_page::monitor_names();
        let strs: Vec<&str> = path.iter().map(String::as_str).collect();
        let current = text(&self.store, &strs);
        if monitors.is_empty() {
            return rows::row_at(&self.store, path, key).upcast();
        }
        let mut choices: Vec<(Option<String>, String)> =
            vec![(None, tr("Not changed by the rule"))];
        choices.extend(monitors.into_iter().map(|(n, label)| (Some(n), label)));
        if let Some(current) = &current {
            if !choices.iter().any(|(n, _)| n.as_ref() == Some(current)) {
                choices.push((Some(current.clone()), current.clone()));
            }
        }
        let labels: Vec<&str> = choices.iter().map(|(_, l)| l.as_str()).collect();
        let row = combo_row(&labels);
        row.set_title(&tr(key.label));
        let selected = choices.iter().position(|(n, _)| *n == current).unwrap_or(0);
        row.set_selected(selected as u32);
        let store = self.store.clone();
        row.connect_selected_notify(move |row| {
            let strs: Vec<&str> = path.iter().map(String::as_str).collect();
            match choices.get(row.selected() as usize) {
                Some((Some(name), _)) => store.set(&strs, Value::from(name.as_str())),
                _ => store.reset(&strs),
            }
        });
        row.upcast()
    }

    fn capture_group(&self) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::new();
        group.set_title(&tr("Screen capture"));
        group.set_description(Some(&tr(
            "Sandboxed apps, such as Flatpaks, can't capture directly: sharing and \
             screenshots through the portal always show Pila's picker.",
        )));
        for key in schema::PERMISSIONS.keys {
            group.add(&rows::key_row(&self.store, &schema::PERMISSIONS, key));
        }
        group
    }

    /// The programs allowed or refused direct captures.
    fn programs_group(self: &Rc<Self>) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::new();
        group.set_title(&tr("Programs"));
        group.set_description(Some(&tr(
            "What a program may do without asking, by its executable's full path.",
        )));
        let add = add_button(&tr("Add a program"));
        {
            let view = self.clone();
            add.connect_clicked(move |_| view.add_program());
        }
        group.set_header_suffix(Some(&add));
        let name = schema::PERMISSION.name;
        let count = self.store.read(|c| c.array(name).0.len());
        let Some(schema::Kind::Choice(accesses)) = schema::PERMISSION.key("access").map(|k| k.kind)
        else {
            return group;
        };
        let labels: Vec<String> = accesses.iter().map(|a| access_label(a)).collect();
        let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
        if count == 0 {
            let row = adw::ActionRow::new();
            row.set_title(&tr("None"));
            row.add_css_class("dim-label");
            group.add(&row);
        }
        for index in 0..count {
            let place = at(index);
            let program = text(&self.store, &[name, &place, "executable"]).unwrap_or_default();
            // Pila needs an access: chosen, never taken out.
            let row = combo_row(&labels);
            row.set_title(&glib::markup_escape_text(&program));
            let current = text(&self.store, &[name, &place, "access"]);
            if let Some(i) = accesses.iter().position(|a| Some(*a) == current.as_deref()) {
                row.set_selected(i as u32);
            }
            {
                let (store, place) = (self.store.clone(), place.clone());
                row.connect_selected_notify(move |row| {
                    if let Some(access) = accesses.get(row.selected() as usize) {
                        store.set(&[name, &place, "access"], Value::from(*access));
                    }
                });
            }
            let remove = gtk::Button::from_icon_name("user-trash-symbolic");
            remove.set_tooltip_text(Some(&tr("Remove")));
            remove.add_css_class("flat");
            remove.set_valign(gtk::Align::Center);
            let store = self.store.clone();
            // Once: the page is built again after, and a second click before
            // it would take out the next one, now at `index`.
            remove.connect_clicked(move |button| {
                button.set_sensitive(false);
                store.remove_from_array(name, index);
            });
            row.add_suffix(&remove);
            group.add(&row);
        }
        group
    }

    fn add_program(self: &Rc<Self>) {
        let Some(page) = self.page.upgrade() else {
            return;
        };
        let dialog = adw::AlertDialog::new(
            Some(&tr("Add a program")),
            Some(&tr("Its full path, such as /usr/bin/grim.")),
        );
        let list = gtk::ListBox::new();
        list.add_css_class("boxed-list");
        list.set_selection_mode(gtk::SelectionMode::None);
        let entry = adw::EntryRow::new();
        entry.set_title(&tr("Program"));
        list.append(&entry);
        dialog.set_extra_child(Some(&list));
        dialog.add_responses(&[
            ("cancel", &tr("Cancel")),
            ("deny", &tr("Refuse")),
            ("allow", &tr("Allow")),
        ]);
        dialog.set_response_appearance("allow", adw::ResponseAppearance::Suggested);
        dialog.set_close_response("cancel");
        for response in ["deny", "allow"] {
            dialog.set_response_enabled(response, false);
        }
        {
            let dialog = dialog.clone();
            entry.connect_changed(move |entry| {
                let ok = entry.text().starts_with('/');
                for response in ["deny", "allow"] {
                    dialog.set_response_enabled(response, ok);
                }
            });
        }
        let store = self.store.clone();
        let typed = entry.clone();
        dialog.connect_response(None, move |_, response| {
            let entry = &typed;
            if !matches!(response, "allow" | "deny") {
                return;
            }
            let name = schema::PERMISSION.name;
            let index = store.read(|c| c.array(name).0.len());
            let place = at(index);
            store.set(
                &[name, &place, "executable"],
                Value::from(entry.text().trim()),
            );
            store.set(&[name, &place, "access"], Value::from(response));
        });
        dialog.present(Some(&page));
        entry.grab_focus();
    }
}

/// The screen shares apps remembered (Remember in Pila's picker), each
/// with a button that forgets it; asked of Pila as the page is made (for
/// the search) and each time it's shown.
fn shares_group() -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::new();
    group.set_title(&tr("Remembered screen shares"));
    group.set_description(Some(&tr(
        "What apps share again without asking, since Remember was on in the picker. \
         Forget one and its app asks again.",
    )));
    let rows: Rc<RefCell<Vec<adw::ActionRow>>> = Rc::default();
    load_shares(&group, &rows);
    group.connect_map(move |group| load_shares(group, &rows));
    group
}

/// Ask Pila for the shares, then show them in `group` in place of `rows`.
fn load_shares(group: &adw::PreferencesGroup, rows: &Rc<RefCell<Vec<adw::ActionRow>>>) {
    let (group, rows) = (group.downgrade(), rows.clone());
    glib::spawn_future_local(async move {
        let found = gio::spawn_blocking(ipc::screen_shares).await;
        let Some(group) = group.upgrade() else {
            return;
        };
        for row in rows.borrow_mut().drain(..) {
            group.remove(&row);
        }
        let shares = match found {
            Ok(Ok(shares)) => shares,
            _ => {
                let row = adw::ActionRow::new();
                row.set_title(&tr("Pila doesn't answer"));
                row.add_css_class("dim-label");
                group.add(&row);
                rows.borrow_mut().push(row);
                return;
            }
        };
        if shares.is_empty() {
            let row = adw::ActionRow::new();
            row.set_title(&tr("None"));
            row.add_css_class("dim-label");
            group.add(&row);
            rows.borrow_mut().push(row);
        }
        for share in shares {
            let row = adw::ActionRow::new();
            let app = [&share.app, &share.app_id]
                .into_iter()
                .find(|name| !name.is_empty())
                .cloned()
                .unwrap_or_else(|| tr("An app"));
            row.set_title(&glib::markup_escape_text(&app));
            let shared = shared_label(&share.shared);
            row.set_subtitle(&glib::markup_escape_text(&if share.persistent {
                shared
            } else {
                tr_with("{shared}, while the app runs", &[("shared", &shared)])
            }));
            let forget = gtk::Button::from_icon_name("user-trash-symbolic");
            forget.set_tooltip_text(Some(&tr("Forget")));
            forget.add_css_class("flat");
            forget.set_valign(gtk::Align::Center);
            {
                let (group, rows, id) = (group.downgrade(), rows.clone(), share.id.clone());
                forget.connect_clicked(move |button| {
                    button.set_sensitive(false);
                    let (group, rows, id) = (group.clone(), rows.clone(), id.clone());
                    glib::spawn_future_local(async move {
                        let forgotten =
                            gio::spawn_blocking(move || ipc::forget_screen_share(&id)).await;
                        let Some(group) = group.upgrade() else {
                            return;
                        };
                        if let Ok(Err(err)) = forgotten {
                            group.set_description(Some(&glib::markup_escape_text(&tr_with(
                                "Pila didn't forget it: {error}",
                                &[("error", &err.to_string())],
                            ))));
                        }
                        load_shares(&group, &rows);
                    });
                });
            }
            row.add_suffix(&forget);
            group.add(&row);
            rows.borrow_mut().push(row);
        }
    });
}

/// What a remembered share shares, as its row says it.
fn shared_label(shared: &ipc::Shared) -> String {
    match shared {
        ipc::Shared::Output { output } => tr_with("Monitor {output}", &[("output", output)]),
        ipc::Shared::Region {
            output,
            x,
            y,
            width,
            height,
        } => tr_with(
            "A part of {output}: {width}×{height} at {x}, {y}",
            &[
                ("output", output),
                ("width", &width.to_string()),
                ("height", &height.to_string()),
                ("x", &x.to_string()),
                ("y", &y.to_string()),
            ],
        ),
        ipc::Shared::Window { app_id, title } => {
            let name = if title.is_empty() { app_id } else { title };
            tr_with("Window: {name}", &[("name", name)])
        }
        ipc::Shared::Other => tr("Something this version doesn't know"),
    }
}

/// What a program may do, as the list says it.
fn access_label(access: &str) -> String {
    tr(match access {
        "allow" => tr_later("Allow"),
        "deny" => tr_later("Refuse"),
        _ => tr_later("Ask"),
    })
}

fn add_button(label: &str) -> gtk::Button {
    let button = gtk::Button::new();
    button.set_child(Some(
        &adw::ButtonContent::builder()
            .icon_name("list-add-symbolic")
            .label(label)
            .build(),
    ));
    button.add_css_class("flat");
    button
}
