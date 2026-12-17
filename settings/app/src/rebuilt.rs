//! A page built again whenever what it lists changes (the rules, the
//! shortcuts, the monitors): its groups are made anew, all at once, after the
//! signal that asked for it, however many times it was asked meanwhile.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use adw::prelude::*;
use gtk::glib;

use crate::store::Store;

/// The page a view shows, and the groups on it now.
pub struct Shown {
    /// Not kept alive by the view, which lives as long as the page does
    /// (the listener that follows its changes holds it until then).
    page: glib::WeakRef<adw::PreferencesPage>,
    groups: RefCell<Vec<adw::PreferencesGroup>>,
    /// A rebuild asked for and not done yet: several changes, one rebuild.
    refill_asked: Cell<bool>,
}

impl Shown {
    pub fn new(page: &adw::PreferencesPage) -> Self {
        Self {
            page: page.downgrade(),
            groups: RefCell::new(Vec::new()),
            refill_asked: Cell::new(false),
        }
    }

    /// The page, while it's open.
    pub fn page(&self) -> Option<adw::PreferencesPage> {
        self.page.upgrade()
    }
}

/// A view whose page is built again as a whole.
pub trait Rebuilt: 'static {
    fn shown(&self) -> &Shown;

    /// The page's groups, as things are now.
    fn groups(self: &Rc<Self>) -> Vec<adw::PreferencesGroup>;

    /// Put the page's groups in place of those it had.
    fn fill(self: &Rc<Self>) {
        let Some(page) = self.shown().page() else {
            return;
        };
        for group in self.shown().groups.borrow_mut().drain(..) {
            page.remove(&group);
        }
        let groups = self.groups();
        for group in &groups {
            page.add(group);
        }
        self.shown().groups.replace(groups);
    }

    /// `fill`, after the signal under way (its row may be one that goes).
    fn refill(self: &Rc<Self>) {
        if self.shown().refill_asked.replace(true) {
            return;
        }
        let view = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            if let Some(view) = view.upgrade() {
                view.shown().refill_asked.set(false);
                view.fill();
            }
        });
    }
}

/// Fill `view`'s page, and again whenever a change made here is to one of
/// `tables`, for as long as the page is open.
pub fn follow<V: Rebuilt>(view: Rc<V>, store: &Store, tables: &'static [&'static str]) {
    view.fill();
    store.connect_changed(move |change| {
        if view.shown().page().is_none() {
            return false;
        }
        if tables.contains(&change.table()) {
            view.refill();
        }
        true
    });
}
