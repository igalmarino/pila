//! The window: the pages in a sidebar, and a banner for what Pila says of
//! the last save.

use std::rc::Rc;

use adw::prelude::*;

use crate::{
    i18n::{tr, tr_with},
    pages::PAGES,
    store::{Status, Store},
};

/// The window, showing `store`'s config.
pub fn build(app: &adw::Application, store: Rc<Store>) -> adw::ApplicationWindow {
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
    let sidebar = adw::ToolbarView::new();
    sidebar.add_top_bar(&adw::HeaderBar::new());
    let scrolled = gtk::ScrolledWindow::new();
    scrolled.set_child(Some(&list));
    sidebar.set_content(Some(&scrolled));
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
        store.connect_reloaded(move || {
            if let Some(store) = weak.upgrade() {
                fill(&stack, &store);
            }
        });
    }

    let window = adw::ApplicationWindow::new(app);
    window.set_title(Some(&tr("Pila Settings")));
    window.set_default_size(920, 720);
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
