//! The window: the pages in a sidebar, with a search of their rows, and a
//! banner for what Pila says of the last save.

use std::{cell::RefCell, path::PathBuf, rc::Rc};

use adw::prelude::*;
use gtk::glib;
use pila_settings_model::window_size::{self, Size};

use crate::{
    i18n::{tr, tr_with},
    pages::PAGES,
    search,
    store::{Status, Store},
};

/// The window, showing `store`'s config.
pub fn build(app: &adw::Application, store: Rc<Store>) -> adw::ApplicationWindow {
    let window = adw::ApplicationWindow::new(app);
    window.set_title(Some(&tr("Pila Settings")));
    // Before `keep_size`'s: a close put off doesn't keep the size yet.
    save_before_closing(Some(app), &window, &store);
    keep_size(&window, window_size::path());
    let split = contents(store);
    window.set_content(Some(&split));
    let breakpoint = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        600.0,
        adw::LengthUnit::Sp,
    ));
    breakpoint.add_setter(&split, "collapsed", Some(&true.to_value()));
    window.add_breakpoint(breakpoint);
    window
}

/// Closing `window` with changes not saved yet (in `SAVE_AFTER`, or a save
/// under way): it's hidden, and the app kept running, until they're saved
/// now; then it closes. One Pila refuses, or a save that fails, shows the
/// window again, with the banner saying why.
pub fn save_before_closing(
    app: Option<&adw::Application>,
    window: &impl IsA<gtk::Window>,
    store: &Rc<Store>,
) {
    let window: &gtk::Window = window.as_ref();
    // Some while a close waits for a save (the app held, if there's one).
    let held: Rc<RefCell<Option<Option<gtk::gio::ApplicationHoldGuard>>>> = Rc::default();
    let weak_store = Rc::downgrade(store);
    let weak_app = app.map(|app| app.downgrade());
    let held_by_close = held.clone();
    window.connect_close_request(move |window| {
        let Some(store) = weak_store.upgrade() else {
            return glib::Propagation::Proceed;
        };
        if store.settled() {
            held_by_close.borrow_mut().take();
            return glib::Propagation::Proceed;
        }
        held_by_close.borrow_mut().get_or_insert_with(|| {
            weak_app
                .as_ref()
                .and_then(|a| a.upgrade())
                .map(|a| a.hold())
        });
        window.set_visible(false);
        store.flush();
        glib::Propagation::Stop
    });
    let window = window.downgrade();
    let weak_store = Rc::downgrade(store);
    store.connect_status(move |status| {
        if held.borrow().is_none() {
            return;
        }
        let (Some(window), Some(store)) = (window.upgrade(), weak_store.upgrade()) else {
            return;
        };
        match status {
            // Hidden, `close` would do nothing: its handlers (the size kept)
            // run, then it goes.
            Status::Saved(_) if store.settled() => {
                if !window.emit_by_name::<bool>("close-request", &[]) {
                    window.destroy();
                }
            }
            // More waits (a change made as it closed): saved next.
            Status::Saved(_) => store.flush(),
            Status::Refused(_) | Status::Failed(_) => {
                held.borrow_mut().take();
                window.present();
            }
        }
    });
}

/// Open `window` at the size it had when last closed (kept in `file`), else
/// at `window_size::DEFAULT`, made to fit the monitors; keep its size in
/// `file` as it closes.
pub fn keep_size(window: &impl IsA<gtk::Window>, file: Option<PathBuf>) {
    let window = window.as_ref();
    let kept = file.as_deref().and_then(window_size::read);
    let size = kept.unwrap_or(window_size::DEFAULT).fit(&monitors(window));
    window.set_default_size(size.width, size.height);
    if size.maximized {
        window.maximize();
    }
    let Some(file) = file else {
        return;
    };
    window.connect_close_request(move |window| {
        // The size it goes back to when maximized: GTK keeps it there.
        let (width, height) = window.default_size();
        let size = Size {
            width,
            height,
            maximized: window.is_maximized(),
        };
        if let Err(err) = window_size::write(&file, size) {
            eprintln!(
                "pila-settings: can't keep the window's size in {}: {err}",
                file.display()
            );
        }
        glib::Propagation::Proceed
    });
}

/// The logical sizes of the monitors `window`'s display has.
fn monitors(window: &gtk::Window) -> Vec<(i32, i32)> {
    let monitors = WidgetExt::display(window).monitors();
    (0..monitors.n_items())
        .filter_map(|i| monitors.item(i).and_downcast::<gtk::gdk::Monitor>())
        .map(|m| {
            let geometry = m.geometry();
            (geometry.width(), geometry.height())
        })
        .collect()
}

/// What the window shows: the pages, the sidebar with its search, and the
/// banner; apart from the window so the page tests can show it too.
pub fn contents(store: Rc<Store>) -> adw::NavigationSplitView {
    let stack = gtk::Stack::new();
    stack.set_transition_type(gtk::StackTransitionType::Crossfade);
    fill(&stack, &store);

    let banner = adw::Banner::new("");
    let content = adw::ToolbarView::new();
    content.add_top_bar(&adw::HeaderBar::new());
    content.add_top_bar(&banner);
    content.set_content(Some(&stack));
    let content_page = adw::NavigationPage::new(&content, &tr(PAGES[0].title));

    let list = gtk::ListBox::new();
    list.add_css_class("navigation-sidebar");
    for page in PAGES {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        row.set_margin_top(6);
        row.set_margin_bottom(6);
        row.set_margin_start(6);
        row.append(&gtk::Image::from_icon_name(page.icon));
        row.append(&gtk::Label::new(Some(&tr(page.title))));
        list.append(&row);
    }
    let scrolled = gtk::ScrolledWindow::new();
    scrolled.set_child(Some(&list));
    let search = Search::new(&stack, &scrolled);
    let header = adw::HeaderBar::new();
    header.pack_end(&search.button);
    let sidebar = adw::ToolbarView::new();
    sidebar.add_top_bar(&header);
    sidebar.add_top_bar(&search.bar);
    sidebar.set_content(Some(&search.side));
    let split = adw::NavigationSplitView::new();
    split.set_sidebar(Some(&adw::NavigationPage::new(
        &sidebar,
        &tr("Pila Settings"),
    )));
    split.set_content(Some(&content_page));
    {
        let (stack, split, content_page) = (stack.clone(), split.clone(), content_page.clone());
        list.connect_row_selected(move |_, row| {
            let Some(page) = row.and_then(|r| PAGES.get(r.index() as usize)) else {
                return;
            };
            stack.set_visible_child_name(page.id);
            content_page.set_title(&tr(page.title));
            split.set_show_content(true);
        });
    }
    list.select_row(list.row_at_index(0).as_ref());
    {
        // Weak: the list and the split view hold this handler.
        let (weak, list, split) = (Rc::downgrade(&search), list.downgrade(), split.downgrade());
        search.results.connect_row_activated(move |_, row| {
            let (Some(search), Some(list), Some(split)) =
                (weak.upgrade(), list.upgrade(), split.upgrade())
            else {
                return;
            };
            search.show(row.index(), &list, &split);
        });
    }
    {
        // Ctrl+F: the search, from anywhere in the window but a dialog.
        let (bar, entry) = (search.bar.downgrade(), search.entry.downgrade());
        let controller = gtk::ShortcutController::new();
        controller.add_shortcut(gtk::Shortcut::new(
            gtk::ShortcutTrigger::parse_string("<Control>f"),
            Some(gtk::CallbackAction::new(move |split, _| {
                let (Some(bar), Some(entry)) = (bar.upgrade(), entry.upgrade()) else {
                    return glib::Propagation::Proceed;
                };
                bar.set_search_mode(true);
                if let Some(split) = split.downcast_ref::<adw::NavigationSplitView>() {
                    split.set_show_content(false);
                }
                entry.grab_focus();
                glib::Propagation::Stop
            })),
        ));
        split.add_controller(controller);
    }

    {
        let shown = banner.clone();
        let store_weak = Rc::downgrade(&store);
        store.connect_status(move |status| show_status(&shown, status));
        banner.connect_button_clicked(move |banner| {
            if let Some(store) = store_weak.upgrade() {
                store.discard();
            }
            banner.set_revealed(false);
        });
    }
    {
        let (stack, weak) = (stack.clone(), Rc::downgrade(&store));
        let search = search.clone();
        store.connect_reloaded(move || {
            if let Some(store) = weak.upgrade() {
                fill(&stack, &store);
                search.update();
            }
        });
    }

    split
}

/// The sidebar's search (`search.rs`): a bar under its header, and in place
/// of the pages' list, while something is asked, the rows found or "No
/// results".
struct Search {
    pages: gtk::Stack,
    button: gtk::ToggleButton,
    bar: gtk::SearchBar,
    entry: gtk::SearchEntry,
    /// The sidebar's content: "pages", "results" or "none".
    side: gtk::Stack,
    results: gtk::ListBox,
    /// What `results` shows, in its order.
    hits: RefCell<Vec<search::Hit>>,
}

impl Search {
    fn new(pages: &gtk::Stack, list: &gtk::ScrolledWindow) -> Rc<Search> {
        let entry = gtk::SearchEntry::new();
        entry.set_placeholder_text(Some(&tr("Search settings")));
        entry.set_hexpand(true);
        let bar = gtk::SearchBar::new();
        bar.set_child(Some(&entry));
        bar.connect_entry(&entry);
        let button = gtk::ToggleButton::new();
        button.set_icon_name("system-search-symbolic");
        button.set_tooltip_text(Some(&tr("Search")));
        button
            .bind_property("active", &bar, "search-mode-enabled")
            .bidirectional()
            .sync_create()
            .build();

        let results = gtk::ListBox::new();
        results.add_css_class("navigation-sidebar");
        let found = gtk::ScrolledWindow::new();
        found.set_child(Some(&results));
        let none = adw::StatusPage::new();
        none.set_icon_name(Some("edit-find-symbolic"));
        none.set_title(&tr("No results"));
        none.add_css_class("compact");
        let side = gtk::Stack::new();
        side.add_named(list, Some("pages"));
        side.add_named(&found, Some("results"));
        side.add_named(&none, Some("none"));

        let search = Rc::new(Search {
            pages: pages.clone(),
            button,
            bar,
            entry,
            side,
            results,
            hits: RefCell::new(Vec::new()),
        });
        let weak = Rc::downgrade(&search);
        search.entry.connect_search_changed(move |_| {
            if let Some(search) = weak.upgrade() {
                search.update();
            }
        });
        let weak = Rc::downgrade(&search);
        search.bar.connect_search_mode_enabled_notify(move |_| {
            if let Some(search) = weak.upgrade() {
                search.update();
            }
        });
        search
    }

    /// The results for what the entry asks now, or the pages' list when it
    /// asks nothing.
    fn update(&self) {
        let query = if self.bar.is_search_mode() {
            self.entry.text().to_string()
        } else {
            String::new()
        };
        let hits = search::hits(&self.pages, &query);
        while let Some(row) = self.results.first_child() {
            self.results.remove(&row);
        }
        for hit in &hits {
            let row = adw::ActionRow::new();
            row.set_title(&glib::markup_escape_text(&hit.title));
            let page = tr(hit.page.title);
            let place = match &hit.group {
                // Translators: where a row found by the search is: its page,
                // then its group ("Keyboard and mouse › Typing").
                Some(group) => tr_with("{page} › {group}", &[("page", &page), ("group", group)]),
                None => page,
            };
            row.set_subtitle(&glib::markup_escape_text(&place));
            row.set_activatable(true);
            self.results.append(&row);
        }
        self.side
            .set_visible_child_name(if query.trim().is_empty() {
                "pages"
            } else if hits.is_empty() {
                "none"
            } else {
                "results"
            });
        *self.hits.borrow_mut() = hits;
    }

    /// Result `index`'s page shown, and its row focused there, which
    /// scrolls it into view; a row gone since (its page made again) asks
    /// again.
    fn show(self: &Rc<Self>, index: i32, list: &gtk::ListBox, split: &adw::NavigationSplitView) {
        let hits = self.hits.borrow();
        let Some(hit) = usize::try_from(index).ok().and_then(|i| hits.get(i)) else {
            return;
        };
        let Some(page) = PAGES.iter().position(|p| p.id == hit.page.id) else {
            return;
        };
        list.select_row(list.row_at_index(page as i32).as_ref());
        split.set_show_content(true);
        let (row, weak) = (hit.row.clone(), Rc::downgrade(self));
        // Once the page is shown: a row on a hidden page can't take focus.
        glib::idle_add_local_once(move || {
            let shown = row.upgrade().filter(|row| row.root().is_some());
            let Some(row) = shown else {
                if let Some(search) = weak.upgrade() {
                    search.update();
                }
                return;
            };
            row.grab_focus();
            if let Some(window) = row.root().and_downcast::<gtk::Window>() {
                window.set_focus_visible(true);
            }
        });
    }
}

/// The pages, made again from the config as it is now; the page shown
/// stays.
fn fill(stack: &gtk::Stack, store: &Rc<Store>) {
    let shown = stack.visible_child_name();
    while let Some(child) = stack.first_child() {
        stack.remove(&child);
    }
    for page in PAGES {
        stack.add_named(&(page.build)(store), Some(page.id));
    }
    if let Some(shown) = shown {
        stack.set_visible_child_name(&shown);
    }
}

fn show_status(banner: &adw::Banner, status: &Status) {
    match status {
        Status::Saved(checked) if checked.warnings.is_empty() => banner.set_revealed(false),
        Status::Saved(checked) => {
            banner.set_title(&tr_with(
                "Saved; Pila warns: {warning}",
                &[("warning", &checked.warnings.join(" "))],
            ));
            banner.set_button_label(None);
            banner.set_revealed(true);
        }
        Status::Refused(why) => {
            banner.set_title(&tr_with(
                "Not saved: Pila refuses it. {why}",
                &[("why", &one_line(why))],
            ));
            banner.set_button_label(Some(&tr("Undo")));
            banner.set_revealed(true);
        }
        Status::Failed(why) => {
            banner.set_title(&tr_with("Not saved: {why}", &[("why", &one_line(why))]));
            banner.set_button_label(Some(&tr("Undo")));
            banner.set_revealed(true);
        }
    }
}

/// A message of Pila's on one line, for a banner: its snippet of the file
/// (the lines with `|`) left out.
fn one_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.contains(" | ") && !line.starts_with('|'))
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pila's message on one line: its lines joined, the snippet of the
    /// file (`|` lines) and blank lines left out.
    #[test]
    fn pilas_message_reads_on_one_line() {
        let said =
            "line 3: no such key\n\n  3 | gapz = 1\n    |   ^\n| also\n  did you mean gaps?  \n";
        assert_eq!(one_line(said), "line 3: no such key did you mean gaps?");
        assert_eq!(one_line(""), "");
        assert_eq!(one_line("a|b"), "a|b", "a bar in a word stays");
    }
}
