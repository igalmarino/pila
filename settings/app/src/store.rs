//! The config the window shows and edits, and its saving.
//!
//! A change shows at once and goes into the file shortly after the last one
//! (`SAVE_AFTER`: a slider dragged is one save, not sixty), on a thread:
//! the file is read again there, the changes not saved yet are applied to
//! it, Pila checks the result (`save::save`) and it's renamed into place,
//! where Pila's watch reloads it. A file changed meanwhile by someone else
//! (an editor) keeps their change with ours on top, and the window shows
//! it; a file changed while nothing is waiting is shown as it is now.

use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    rc::{Rc, Weak},
    time::Duration,
};

use gtk::{gio, glib, prelude::*};
use pila_settings_model::{
    bindings,
    document::{Config, OpenError, Source},
    outputs::{self, Monitor},
    save::{self, Checked, SaveError},
};
use toml_edit::Value;

/// How long after the last change to save.
const SAVE_AFTER: Duration = Duration::from_millis(400);

/// A change to the config, kept until it's in the file.
#[derive(Debug, Clone)]
pub enum Change {
    Set(Vec<String>, Value),
    Reset(Vec<String>),
    /// A key of a monitor's `[[output]]` section (`outputs::set`).
    Output(Monitor, String, Option<Value>),
    /// A binding or a gesture (`bindings::Change`).
    Binding(bindings::Change),
    /// The table at a place of an array (a rule) taken out.
    RemoveFromArray(String, usize),
}

impl Change {
    /// The top-level key or table it changes (`gaps`, `bindings`,
    /// `window-rule`): what a page listening for changes looks at.
    pub fn table(&self) -> &str {
        match self {
            Change::Set(path, _) | Change::Reset(path) => {
                path.first().map(String::as_str).unwrap_or_default()
            }
            Change::Output(..) => outputs::ARRAY,
            Change::Binding(change) => change.table(),
            Change::RemoveFromArray(name, _) => name,
        }
    }

    fn apply(&self, config: &mut Config) {
        match self {
            Change::Set(path, value) => config.set(&strs(path), value.clone()),
            Change::Reset(path) => config.reset(&strs(path)),
            Change::Output(monitor, key, value) => {
                outputs::set(config, monitor, key, value.clone());
            }
            Change::Binding(change) => change.apply(config),
            Change::RemoveFromArray(name, index) => config.remove_from_array(name, *index),
        }
    }
}

fn strs(path: &[String]) -> Vec<&str> {
    path.iter().map(String::as_str).collect()
}

/// How the last save went.
#[derive(Debug, Clone)]
pub enum Status {
    /// In the file; Pila may have warnings about it.
    Saved(Checked),
    /// Pila refuses the changes: why. They stay waiting until another
    /// change fixes them, or they're dropped (`Store::discard`).
    Refused(String),
    /// The file couldn't be read or written.
    Failed(String),
}

type Listener<T> = RefCell<Vec<Box<dyn Fn(&T)>>>;

/// A listener for changes made here (`Store::connect_changed`).
type ChangeListener = Box<dyn Fn(&Change) -> bool>;

/// The config, its changes not saved yet and who to tell about saves.
pub struct Store {
    path: PathBuf,
    pila: PathBuf,
    config: RefCell<Config>,
    /// The file's text as last read or written.
    disk: RefCell<String>,
    pending: RefCell<Vec<Change>>,
    /// Counts the saves scheduled: one that finds it moved on was put off.
    scheduled: Cell<u64>,
    /// Counts the discards: a save under way across one wrote changes
    /// that aren't in `pending` any more.
    generation: Cell<u64>,
    saving: Cell<bool>,
    /// The file's own monitors, and those of the files it includes.
    monitors: Monitors,
    include_monitors: Monitors,
    on_status: Listener<Status>,
    /// Told when the config shown changed under the window (read again).
    on_reloaded: Listener<()>,
    /// Told after each change made here; one returning false is dropped.
    on_changed: RefCell<Vec<ChangeListener>>,
}

/// The files followed, and their monitors.
type Monitors = RefCell<Vec<(PathBuf, gio::FileMonitor)>>;

impl Store {
    /// The config at `path`, checked with `pila` when saved.
    pub fn open(path: &Path, pila: PathBuf) -> Result<Rc<Store>, OpenError> {
        let text = read(path).map_err(|err| OpenError::Io(path.to_path_buf(), err))?;
        let config = Config::from_text(path, &text)?;
        let store = Rc::new(Store {
            path: path.to_path_buf(),
            pila,
            config: RefCell::new(config),
            disk: RefCell::new(text),
            pending: RefCell::new(Vec::new()),
            scheduled: Cell::new(0),
            generation: Cell::new(0),
            saving: Cell::new(false),
            monitors: Monitors::default(),
            include_monitors: Monitors::default(),
            on_status: RefCell::new(Vec::new()),
            on_reloaded: RefCell::new(Vec::new()),
            on_changed: RefCell::new(Vec::new()),
        });
        store.follow();
        Ok(store)
    }

    /// The value at `path`, as shown (unsaved changes in), and its source.
    pub fn get(&self, path: &[&str]) -> (Option<Value>, Source) {
        let config = self.config.borrow();
        let (value, source) = config.value(path);
        (value.cloned(), source)
    }

    /// Read the config as shown (unsaved changes in).
    pub fn read<R>(&self, f: impl FnOnce(&Config) -> R) -> R {
        f(&self.config.borrow())
    }

    /// Set `key` of `monitor`'s section, or take it out (`None`).
    pub fn set_output(self: &Rc<Self>, monitor: &Monitor, key: &str, value: Option<Value>) {
        self.change(Change::Output(monitor.clone(), key.to_string(), value));
    }

    /// Take out the table at `index` of the array `name`.
    pub fn remove_from_array(self: &Rc<Self>, name: &str, index: usize) {
        self.change(Change::RemoveFromArray(name.to_string(), index));
    }

    /// Change a binding or a gesture.
    pub fn change_binding(self: &Rc<Self>, change: bindings::Change) {
        self.change(Change::Binding(change));
    }

    /// Call `listener` with each change made here, until it returns false.
    pub fn connect_changed(&self, listener: impl Fn(&Change) -> bool + 'static) {
        self.on_changed.borrow_mut().push(Box::new(listener));
    }

    /// Set the value at `path`.
    pub fn set(self: &Rc<Self>, path: &[&str], value: Value) {
        self.change(Change::Set(owned(path), value));
    }

    /// Take the value at `path` out of the file: the default again.
    pub fn reset(self: &Rc<Self>, path: &[&str]) {
        self.change(Change::Reset(owned(path)));
    }

    fn change(self: &Rc<Self>, change: Change) {
        change.apply(&mut self.config.borrow_mut());
        self.pending.borrow_mut().push(change.clone());
        self.schedule();
        // Taken out while they run: one may change the config again.
        let listeners = std::mem::take(&mut *self.on_changed.borrow_mut());
        let mut kept: Vec<ChangeListener> = listeners
            .into_iter()
            .filter(|listener| listener(&change))
            .collect();
        let mut on_changed = self.on_changed.borrow_mut();
        kept.append(&mut on_changed);
        *on_changed = kept;
    }

    /// Nothing waiting to be saved, and no save under way.
    pub fn settled(&self) -> bool {
        !self.saving.get() && self.pending.borrow().is_empty()
    }

    /// Save what's waiting now, rather than `SAVE_AFTER` from the last
    /// change (the window closing).
    pub fn flush(self: &Rc<Self>) {
        self.scheduled.set(self.scheduled.get() + 1);
        self.save();
    }

    /// Drop the changes not saved yet, and show the file as it is.
    pub fn discard(&self) {
        self.generation.set(self.generation.get() + 1);
        self.pending.borrow_mut().clear();
        self.scheduled.set(self.scheduled.get() + 1);
        self.reload();
    }

    /// Call `listener` after each save.
    pub fn connect_status(&self, listener: impl Fn(&Status) + 'static) {
        self.on_status.borrow_mut().push(Box::new(listener));
    }

    /// Call `listener` when the config shown is read again.
    pub fn connect_reloaded(&self, listener: impl Fn() + 'static) {
        self.on_reloaded
            .borrow_mut()
            .push(Box::new(move |()| listener()));
    }

    fn tell<T>(listeners: &Listener<T>, what: &T) {
        for listener in listeners.borrow().iter() {
            listener(what);
        }
    }

    /// Save `SAVE_AFTER` from now, and not before (on the thread's own
    /// main context).
    fn schedule(self: &Rc<Self>) {
        let scheduled = self.scheduled.get() + 1;
        self.scheduled.set(scheduled);
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            glib::timeout_future(SAVE_AFTER).await;
            if let Some(store) = weak.upgrade().filter(|s| s.scheduled.get() == scheduled) {
                store.save();
            }
        });
    }

    /// Save the changes waiting, on a thread.
    fn save(self: &Rc<Self>) {
        if self.saving.get() {
            // After the save under way.
            self.schedule();
            return;
        }
        let changes = self.pending.borrow().clone();
        if changes.is_empty() {
            return;
        }
        self.saving.set(true);
        let generation = self.generation.get();
        let (path, pila) = (self.path.clone(), self.pila.clone());
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let saved = gio::spawn_blocking(move || save_changes(&path, &pila, &changes)).await;
            let Some(store) = weak.upgrade() else {
                return;
            };
            store.saving.set(false);
            let status = match saved {
                // Its changes were dropped meanwhile (`discard`): what's
                // waiting now came after, and the file is as it wrote it.
                Ok(Ok(saved)) if store.generation.get() != generation => {
                    store.reload_keeping_pending();
                    Status::Saved(saved.checked)
                }
                Ok(Ok(saved)) => {
                    let checked = saved.checked.clone();
                    store.saved(saved);
                    Status::Saved(checked)
                }
                Ok(Err(status)) => status,
                Err(_) => Status::Failed("the save stopped halfway".into()),
            };
            store.follow();
            Store::tell(&store.on_status, &status);
            if matches!(status, Status::Saved(_)) && !store.pending.borrow().is_empty() {
                store.schedule();
            }
        });
    }

    /// A save done: its changes are in the file; the window shows the file
    /// again if someone else had changed it.
    fn saved(&self, saved: Saved) {
        let count = saved.changes;
        {
            let mut pending = self.pending.borrow_mut();
            let count = count.min(pending.len());
            pending.drain(..count);
        }
        let changed_elsewhere = saved.before != *self.disk.borrow();
        *self.disk.borrow_mut() = saved.text;
        if changed_elsewhere {
            let mut config = saved.config;
            for change in self.pending.borrow().iter() {
                change.apply(&mut config);
            }
            *self.config.borrow_mut() = config;
            Store::tell(&self.on_reloaded, &());
        }
    }

    /// Read the file again, with the changes still waiting on top.
    fn reload_keeping_pending(&self) {
        let Ok(text) = read(&self.path) else {
            return;
        };
        let Ok(mut config) = Config::from_text(&self.path, &text) else {
            return;
        };
        for change in self.pending.borrow().iter() {
            change.apply(&mut config);
        }
        *self.disk.borrow_mut() = text;
        *self.config.borrow_mut() = config;
        Store::tell(&self.on_reloaded, &());
    }

    /// Read the file again, as it is now.
    fn reload(&self) {
        let Ok(text) = read(&self.path) else {
            return;
        };
        let Ok(config) = Config::from_text(&self.path, &text) else {
            return;
        };
        *self.disk.borrow_mut() = text;
        *self.config.borrow_mut() = config;
        Store::tell(&self.on_reloaded, &());
    }

    /// Follow the file, and those the config includes as it does now: one
    /// changed by someone else, with nothing waiting here, is shown. (A
    /// change waiting is saved on what they say then: `save_changes` reads
    /// them.)
    fn follow(self: &Rc<Self>) {
        self.follow_files(&self.monitors, with_target(self.path.clone()), |store| {
            if read(&store.path).is_ok_and(|text| text != *store.disk.borrow()) {
                store.reload();
            }
            store.follow();
        });
        let includes = self.config.borrow().include_paths();
        let includes = includes.into_iter().flat_map(with_target).collect();
        self.follow_files(&self.include_monitors, includes, |store| {
            store.reload();
            store.follow();
        });
    }

    /// Follow the files `wanted` with `monitors`, running `changed` for one
    /// that is.
    fn follow_files(
        self: &Rc<Self>,
        monitors: &Monitors,
        wanted: Vec<PathBuf>,
        changed: fn(&Rc<Store>),
    ) {
        if wanted
            .iter()
            .eq(monitors.borrow().iter().map(|(path, _)| path))
        {
            return;
        }
        let new = wanted
            .into_iter()
            .filter_map(|path| {
                let monitor = self.monitor(&path, changed)?;
                Some((path, monitor))
            })
            .collect();
        monitors.replace(new);
    }

    /// A monitor of the file at `path` that runs `changed` once it's done
    /// changing, unless this store is saving or has changes waiting (a
    /// change of its own, or one it will save over); `None` if the file
    /// can't be followed.
    fn monitor(self: &Rc<Self>, path: &Path, changed: fn(&Rc<Store>)) -> Option<gio::FileMonitor> {
        let file = gio::File::for_path(path);
        let monitor = file
            .monitor_file(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
            .ok()?;
        let weak: Weak<Store> = Rc::downgrade(self);
        monitor.connect_changed(move |_, _, _, event| {
            if !done_changing(event) {
                return;
            }
            let Some(store) = weak.upgrade() else {
                return;
            };
            if store.saving.get() || !store.pending.borrow().is_empty() {
                return;
            }
            changed(&store);
        });
        Some(monitor)
    }
}

/// `path`, and the file it leads to where it's a link: a monitor of the link
/// says nothing of a change to that file.
fn with_target(path: PathBuf) -> Vec<PathBuf> {
    let is_link = std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink());
    let target = is_link.then(|| std::fs::canonicalize(&path).ok()).flatten();
    [Some(path), target].into_iter().flatten().collect()
}

/// Whether a file monitor's `event` is a file done changing (written,
/// put in place, taken away), not one under way.
fn done_changing(event: gio::FileMonitorEvent) -> bool {
    use gio::FileMonitorEvent as E;
    matches!(
        event,
        E::ChangesDoneHint | E::Created | E::MovedIn | E::Renamed | E::Deleted
    )
}

fn owned(path: &[&str]) -> Vec<String> {
    path.iter().map(|p| p.to_string()).collect()
}

/// The file's text; a file not there yet is empty.
fn read(path: &Path) -> std::io::Result<String> {
    match pila_settings_model::document::read_file(path) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        read => read,
    }
}

/// What a save on the thread did.
struct Saved {
    /// How many of the changes waiting it saved.
    changes: usize,
    /// The file's text before, and after.
    before: String,
    text: String,
    /// The file after, as a config.
    config: Config,
    checked: Checked,
}

/// The file at `path` read again, `changes` applied, checked and written.
fn save_changes(path: &Path, pila: &Path, changes: &[Change]) -> Result<Saved, Status> {
    let before = read(path).map_err(|err| Status::Failed(format!("{}: {err}", path.display())))?;
    let mut config =
        Config::from_text(path, &before).map_err(|err| Status::Failed(err.to_string()))?;
    for change in changes {
        change.apply(&mut config);
    }
    let text = config.text();
    let checked = if text == before {
        // Back to what the file has: nothing to write.
        Checked::default()
    } else {
        save::save(path, &text, pila).map_err(|err| match err {
            SaveError::Invalid(why) => Status::Refused(why),
            err => Status::Failed(err.to_string()),
        })?
    };
    Ok(Saved {
        changes: changes.len(),
        before,
        text,
        config,
        checked,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn pila() -> PathBuf {
        if let Some(bin) = std::env::var_os("PILA_BIN") {
            return bin.into();
        }
        let built = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/pila");
        assert!(
            built.is_file(),
            "no {}: run `cargo build` at the repository's root",
            built.display()
        );
        built
    }

    fn dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("pila-settings-store-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Run `test` with a main context of its own, as the app's.
    fn with_loop(test: impl FnOnce(&glib::MainContext)) {
        let context = glib::MainContext::new();
        context.with_thread_default(|| test(&context)).unwrap();
    }

    /// Iterate `context` until `done`, or fail after 10 s.
    fn until(context: &glib::MainContext, what: &str, done: impl Fn() -> bool) {
        let started = Instant::now();
        while !done() {
            assert!(started.elapsed() < Duration::from_secs(10), "no {what}");
            context.iteration(false);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The statuses `store` told, as they come.
    fn statuses(store: &Store) -> Rc<RefCell<Vec<Status>>> {
        let told = Rc::new(RefCell::new(Vec::new()));
        let sink = told.clone();
        store.connect_status(move |status| sink.borrow_mut().push(status.clone()));
        told
    }

    #[test]
    fn a_burst_of_changes_is_one_save_that_keeps_the_rest() {
        with_loop(|context| {
            let dir = dir("burst");
            let path = dir.join("config.toml");
            std::fs::write(&path, "# Mine.\ngaps = 1  # air\n").unwrap();
            let store = Store::open(&path, pila()).unwrap();
            let told = statuses(&store);
            for gaps in 2..=6 {
                store.set(&["gaps"], Value::from(gaps));
            }
            store.set(&["colors", "bar"], Value::from("#102030"));
            until(context, "save", || !told.borrow().is_empty());
            assert!(matches!(told.borrow()[0], Status::Saved(_)), "{told:?}");
            assert_eq!(
                std::fs::read_to_string(&path).unwrap(),
                "# Mine.\ngaps = 6  # air\n\n[colors]\nbar = \"#102030\"\n"
            );
            let settle = Instant::now();
            until(context, "a while", || settle.elapsed() > SAVE_AFTER * 2);
            assert_eq!(told.borrow().len(), 1, "{told:?}");
            std::fs::remove_dir_all(&dir).ok();
        });
    }

    /// Dotfiles kept elsewhere: the config and a file it includes are links,
    /// and an editor changes the files they lead to.
    #[test]
    fn a_change_to_the_file_a_link_leads_to_is_shown() {
        with_loop(|context| {
            let dir = dir("links");
            let real = dir.join("dotfiles");
            std::fs::create_dir(&real).unwrap();
            std::fs::write(
                real.join("pila.toml"),
                "include = [\"more.toml\"]\ngaps = 1\n",
            )
            .unwrap();
            std::fs::write(real.join("more.toml"), "border-width = 1\n").unwrap();
            for (link, file) in [("config.toml", "pila.toml"), ("more.toml", "more.toml")] {
                std::os::unix::fs::symlink(real.join(file), dir.join(link)).unwrap();
            }
            let store = Store::open(&dir.join("config.toml"), pila()).unwrap();
            let number = |key| store.get(&[key]).0.and_then(|v| v.as_integer());
            assert_eq!((number("gaps"), number("border-width")), (Some(1), Some(1)));
            std::fs::write(
                real.join("pila.toml"),
                "include = [\"more.toml\"]\ngaps = 2\n",
            )
            .unwrap();
            until(context, "the config's change", || number("gaps") == Some(2));
            std::fs::write(real.join("more.toml"), "border-width = 3\n").unwrap();
            until(context, "the include's change", || {
                number("border-width") == Some(3)
            });
            std::fs::remove_dir_all(&dir).ok();
        });
    }

    #[test]
    fn a_file_changed_elsewhere_keeps_that_change_with_ours() {
        with_loop(|context| {
            let dir = dir("elsewhere");
            let path = dir.join("config.toml");
            std::fs::write(&path, "gaps = 1\n").unwrap();
            let store = Store::open(&path, pila()).unwrap();
            let told = statuses(&store);
            let reloaded = Rc::new(Cell::new(false));
            let flag = reloaded.clone();
            store.connect_reloaded(move || flag.set(true));
            store.set(&["gaps"], Value::from(5));
            // An editor's save, before ours.
            std::fs::write(&path, "workspaces = 3\ngaps = 1\n").unwrap();
            until(context, "save", || !told.borrow().is_empty());
            assert_eq!(
                std::fs::read_to_string(&path).unwrap(),
                "workspaces = 3\ngaps = 5\n"
            );
            assert!(reloaded.get());
            assert_eq!(
                store.get(&["workspaces"]).0.and_then(|v| v.as_integer()),
                Some(3)
            );
            std::fs::remove_dir_all(&dir).ok();
        });
    }

    #[test]
    fn a_file_changed_elsewhere_with_nothing_waiting_is_shown() {
        with_loop(|context| {
            let dir = dir("watched");
            let path = dir.join("config.toml");
            std::fs::write(&path, "gaps = 1\n").unwrap();
            let store = Store::open(&path, pila()).unwrap();
            let reloaded = Rc::new(Cell::new(false));
            let flag = reloaded.clone();
            store.connect_reloaded(move || flag.set(true));
            let tmp = dir.join("config.toml.tmp");
            std::fs::write(&tmp, "gaps = 9\n").unwrap();
            std::fs::rename(&tmp, &path).unwrap();
            until(context, "reload", || reloaded.get());
            assert_eq!(store.get(&["gaps"]).0.and_then(|v| v.as_integer()), Some(9));
            std::fs::remove_dir_all(&dir).ok();
        });
    }

    /// An included file changed elsewhere is shown too, and so is one
    /// the config has just started including.
    #[test]
    fn an_included_file_changed_elsewhere_is_shown() {
        with_loop(|context| {
            let dir = dir("included");
            let path = dir.join("config.toml");
            std::fs::write(&path, "include = [\"extra.toml\"]\n").unwrap();
            std::fs::write(dir.join("extra.toml"), "gaps = 1\n").unwrap();
            let store = Store::open(&path, pila()).unwrap();
            let gaps = |store: &Store| store.get(&["gaps"]).0.and_then(|v| v.as_integer());
            assert_eq!(gaps(&store), Some(1));
            std::fs::write(dir.join("extra.toml"), "gaps = 7\n").unwrap();
            until(context, "the include's change shown", || {
                gaps(&store) == Some(7)
            });
            std::fs::write(dir.join("more.toml"), "workspaces = 2\n").unwrap();
            std::fs::write(&path, "include = [\"extra.toml\", \"more.toml\"]\n").unwrap();
            let workspaces =
                |store: &Store| store.get(&["workspaces"]).0.and_then(|v| v.as_integer());
            until(context, "the new include read", || {
                workspaces(&store) == Some(2)
            });
            std::fs::write(dir.join("more.toml"), "workspaces = 4\n").unwrap();
            until(context, "the new include followed", || {
                workspaces(&store) == Some(4)
            });
            std::fs::remove_dir_all(&dir).ok();
        });
    }

    #[test]
    fn a_change_pila_refuses_isnt_written_and_can_be_undone() {
        with_loop(|context| {
            let dir = dir("refused");
            let path = dir.join("config.toml");
            std::fs::write(&path, "gaps = 1\n").unwrap();
            let store = Store::open(&path, pila()).unwrap();
            let told = statuses(&store);
            store.set(&["keyboard", "layout"], Value::from("no-such-layout"));
            until(context, "save", || !told.borrow().is_empty());
            let first = told.borrow()[0].clone();
            let Status::Refused(why) = &first else {
                panic!("{first:?}");
            };
            assert!(why.contains("layout"), "{why}");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "gaps = 1\n");
            store.discard();
            assert_eq!(store.get(&["keyboard", "layout"]).1, Source::Unset);
            // A later change saves alone.
            store.set(&["gaps"], Value::from(2));
            until(context, "second save", || told.borrow().len() == 2);
            assert!(matches!(told.borrow()[1], Status::Saved(_)), "{told:?}");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "gaps = 2\n");
            std::fs::remove_dir_all(&dir).ok();
        });
    }

    /// A change made while a save is under way waits for it, then saves:
    /// both are in the file, each told.
    #[test]
    fn a_change_made_while_saving_is_saved_after_it() {
        use std::os::unix::fs::PermissionsExt;
        with_loop(|context| {
            let dir = dir("while-saving");
            let path = dir.join("config.toml");
            std::fs::write(&path, "gaps = 1\n").unwrap();
            // A pila slow to check: a save is under way a while.
            let slow = dir.join("slow-pila");
            std::fs::write(&slow, "#!/bin/sh\nsleep 1\necho \"$3: OK\"\n").unwrap();
            std::fs::set_permissions(&slow, std::fs::Permissions::from_mode(0o755)).unwrap();
            // Past any process another test thread started as it was
            // written (it would find the script busy).
            std::thread::sleep(Duration::from_millis(100));
            let store = Store::open(&path, slow).unwrap();
            let told = statuses(&store);
            store.set(&["gaps"], Value::from(2));
            let started = Instant::now();
            until(context, "the save under way", || {
                started.elapsed() > SAVE_AFTER + Duration::from_millis(200)
            });
            assert!(told.borrow().is_empty(), "{told:?}");
            store.set(&["workspaces"], Value::from(3));
            until(context, "two saves", || told.borrow().len() == 2);
            assert!(
                told.borrow().iter().all(|s| matches!(s, Status::Saved(_))),
                "{told:?}"
            );
            assert_eq!(
                std::fs::read_to_string(&path).unwrap(),
                "gaps = 2\nworkspaces = 3\n"
            );
            std::fs::remove_dir_all(&dir).ok();
        });
    }

    /// Changes dropped while a save is under way: a change made after
    /// isn't taken for one that save wrote, and is saved; the window shows
    /// the file as that save left it.
    #[test]
    fn a_change_after_a_discard_during_a_save_is_saved() {
        use std::os::unix::fs::PermissionsExt;
        with_loop(|context| {
            let dir = dir("discard-while-saving");
            let path = dir.join("config.toml");
            std::fs::write(&path, "gaps = 1\n").unwrap();
            let slow = dir.join("slow-pila");
            std::fs::write(&slow, "#!/bin/sh\nsleep 1\necho \"$3: OK\"\n").unwrap();
            std::fs::set_permissions(&slow, std::fs::Permissions::from_mode(0o755)).unwrap();
            std::thread::sleep(Duration::from_millis(100));
            let store = Store::open(&path, slow).unwrap();
            let told = statuses(&store);
            store.set(&["gaps"], Value::from(2));
            let started = Instant::now();
            until(context, "the save under way", || {
                started.elapsed() > SAVE_AFTER + Duration::from_millis(200)
            });
            store.discard();
            store.set(&["workspaces"], Value::from(3));
            until(context, "the change saved", || {
                std::fs::read_to_string(&path)
                    .unwrap()
                    .contains("workspaces = 3")
            });
            until(context, "settled", || store.settled());
            assert_eq!(
                std::fs::read_to_string(&path).unwrap(),
                "gaps = 2\nworkspaces = 3\n"
            );
            assert_eq!(store.get(&["gaps"]).0.and_then(|v| v.as_integer()), Some(2));
            assert!(
                told.borrow().iter().all(|s| matches!(s, Status::Saved(_))),
                "{told:?}"
            );
            std::fs::remove_dir_all(&dir).ok();
        });
    }

    /// `flush` saves at once what's waiting, without waiting `SAVE_AFTER`.
    #[test]
    fn a_flush_saves_at_once() {
        with_loop(|context| {
            let dir = dir("flush");
            let path = dir.join("config.toml");
            std::fs::write(&path, "gaps = 1\n").unwrap();
            let store = Store::open(&path, pila()).unwrap();
            store.set(&["gaps"], Value::from(4));
            assert!(!store.settled());
            store.flush();
            assert!(!store.settled(), "under way");
            until(context, "settled", || store.settled());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "gaps = 4\n");
            std::fs::remove_dir_all(&dir).ok();
        });
    }

    /// A file someone else leaves invalid isn't shown (what was stays),
    /// until it's valid again.
    #[test]
    fn a_file_made_invalid_elsewhere_keeps_what_is_shown() {
        with_loop(|context| {
            let dir = dir("invalid-elsewhere");
            let path = dir.join("config.toml");
            std::fs::write(&path, "gaps = 1\n").unwrap();
            let store = Store::open(&path, pila()).unwrap();
            let reloaded = Rc::new(Cell::new(0));
            let count = reloaded.clone();
            store.connect_reloaded(move || count.set(count.get() + 1));
            let replace = |text: &str| {
                let tmp = dir.join("config.toml.tmp");
                std::fs::write(&tmp, text).unwrap();
                std::fs::rename(&tmp, &path).unwrap();
            };
            replace("gaps = [\n");
            let started = Instant::now();
            until(context, "a while", || {
                started.elapsed() > Duration::from_millis(500)
            });
            assert_eq!(reloaded.get(), 0);
            assert_eq!(store.get(&["gaps"]).0.and_then(|v| v.as_integer()), Some(1));
            replace("gaps = 7\n");
            until(context, "the valid file shown", || reloaded.get() == 1);
            assert_eq!(store.get(&["gaps"]).0.and_then(|v| v.as_integer()), Some(7));
            std::fs::remove_dir_all(&dir).ok();
        });
    }

    #[test]
    fn a_change_back_to_the_file_writes_nothing() {
        with_loop(|context| {
            let dir = dir("back");
            let path = dir.join("config.toml");
            std::fs::write(&path, "gaps = 1\n").unwrap();
            let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
            let store = Store::open(&path, pila()).unwrap();
            let told = statuses(&store);
            store.set(&["gaps"], Value::from(4));
            store.set(&["gaps"], Value::from(1));
            until(context, "save", || !told.borrow().is_empty());
            assert_eq!(
                std::fs::metadata(&path).unwrap().modified().unwrap(),
                modified
            );
            std::fs::remove_dir_all(&dir).ok();
        });
    }

    #[test]
    fn read_refuses_non_regular_files() {
        let err = read(Path::new("/dev/null")).unwrap_err();
        assert!(err.to_string().contains("not a regular file"), "{err}");
    }
}
