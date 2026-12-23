//! Reloading the config file when it changes.
//!
//! pila watches the config file's directory with inotify (editors often
//! replace the file instead of writing it, which a watch on the file itself
//! would lose) and reloads shortly after a change to the file, so a burst of
//! writes is one reload. A symlinked config's target is watched in its own
//! directory, followed when the link is pointed elsewhere, and so is the
//! config's directory replaced by another (`ConfigWatch::follow_dir`); a queue
//! that overflowed reloads too, as the config's change may be among the events
//! lost. An invalid file is reported (log and a desktop notification) and
//! the running config stays.
//!
//! The files the config includes are watched the same way, in their own
//! directories (one written later, as a theme tool's first one, counts too),
//! and followed after each reload as `include` changes
//! (`ConfigWatch::watch_includes`). A reload that only they asked for doesn't
//! say so, but for a problem: Noctalia rewrites its colors at each wallpaper.
//!
//! What applies live: bindings, Mod, terminal and launcher (read when used),
//! the keyboard (keymap and repeat), `[input]` on connected devices, and
//! `[[output]]` (mode, scale and position on a TTY; the nested output's
//! scale). `autostart` only runs at startup.

use crate::i18n::{tr, tr_with};
use std::{
    ffi::OsString,
    mem::MaybeUninit,
    os::{
        fd::{AsFd, BorrowedFd, OwnedFd},
        unix::ffi::OsStrExt,
    },
    path::{Path, PathBuf},
    time::Duration,
};

use smithay::{
    desktop::layer_map_for_output,
    output::Scale,
    reexports::{
        calloop::{
            generic::Generic,
            timer::{TimeoutAction, Timer},
            Interest, Mode, PostAction,
        },
        rustix::{fs::inotify, io::Errno},
    },
};
use tracing::{info, warn};

use crate::{config::Config, notifications::Replace, Pila};

/// How long after the first change to reload: the changes that come
/// meanwhile go with it.
const SETTLE: Duration = Duration::from_millis(250);
/// How long a notification that all went well stays.
const NOTICE_MS: u32 = 3000;
/// How long a notification of a problem stays: an error can be long.
const ERROR_MS: u32 = 10_000;

impl Pila {
    /// Start watching `config_path` for changes. Without a config directory
    /// there's nothing to watch (it may be created later; restart pila then).
    pub fn watch_config(&mut self) {
        let Some(path) = self.config_path.clone() else {
            return;
        };
        let Some(file) = path.file_name() else {
            return;
        };
        let dir = directory(&path);
        let fd = match inotify::init(inotify::CreateFlags::CLOEXEC | inotify::CreateFlags::NONBLOCK)
        {
            Ok(fd) => fd,
            Err(err) => {
                warn!(?err, "can't watch the config file");
                return;
            }
        };
        let dir_wd = match inotify::add_watch(&fd, dir, watch_flags()) {
            Ok(wd) => wd,
            Err(err) => {
                info!(dir = %dir.display(), ?err, "not watching the config (no such directory?)");
                return;
            }
        };
        // A second fd on the same inotify instance, for adding and removing
        // watches outside the event source (`watch_includes`).
        let own_fd = match fd.try_clone() {
            Ok(own_fd) => own_fd,
            Err(err) => {
                warn!(?err, "can't watch the config file");
                return;
            }
        };
        let mut watch = ConfigWatch {
            fd: own_fd,
            path: path.clone(),
            file: file.to_owned(),
            dir_wd,
            parent: None,
            target: None,
            includes: Vec::new(),
        };
        watch.watch_parent();
        watch.follow_target();
        watch.watch_includes();
        let source = Generic::new(fd, Interest::READ, Mode::Level);
        let inserted = self.loop_handle.insert_source(source, move |_, fd, state| {
            let Some(mut watch) = state.config_watch.take() else {
                return Ok(PostAction::Remove);
            };
            let post = on_ready(fd.as_fd(), &mut watch, state, Pila::schedule_config_reload);
            // No longer watching: its inotify fd goes with it.
            if !matches!(post, PostAction::Remove) {
                state.config_watch = Some(watch);
            }
            Ok(post)
        });
        match inserted {
            Ok(_) => {
                info!(path = %path.display(), "watching the config for changes");
                self.config_watch = Some(watch);
            }
            Err(err) => warn!(?err, "can't watch the config file"),
        }
    }

    /// Reload once the files have settled; `loud` if the config file itself
    /// changed (or may have), not only what it includes.
    fn schedule_config_reload(&mut self, loud: bool) {
        self.config_reload_loud |= loud;
        if self.config_reload_pending {
            return;
        }
        self.config_reload_pending = true;
        let timer = Timer::from_duration(SETTLE);
        let inserted = self.loop_handle.insert_source(timer, |_, _, state| {
            state.config_reload_pending = false;
            let loud = std::mem::take(&mut state.config_reload_loud);
            state.reload_config(loud);
            TimeoutAction::Drop
        });
        if let Err(err) = inserted {
            self.config_reload_pending = false;
            warn!(?err, "can't schedule the config reload");
        }
    }

    /// Read the config again and apply what changed. Unless `loud`, only a
    /// problem is told (a desktop notification).
    pub fn reload_config(&mut self, loud: bool) {
        let path = self.config_path.clone();
        let read = Config::read(path.as_deref(), self.config.default_mod);
        // The includes the file names now, whether it's valid or not.
        if let Some(watch) = self.config_watch.as_mut() {
            watch.watch_includes();
        }
        match read {
            Ok(config) => {
                let warnings = config.warnings.join("\n");
                self.config_error = None;
                self.apply_config(config);
                info!("config reloaded");
                if warnings.is_empty() {
                    if loud {
                        self.notify_reload(tr("Config reloaded"), "", NOTICE_MS);
                    }
                } else {
                    warn!(%warnings, "config warning");
                    self.notify_reload(tr("Config reloaded with a warning"), &warnings, ERROR_MS);
                }
            }
            Err(err) => {
                warn!(%err, "config not reloaded; keeping the running one");
                self.notify_reload(tr("Config not reloaded"), &err, ERROR_MS);
                self.config_error = Some(err);
            }
        }
        self.send_config_event();
    }

    fn apply_config(&mut self, config: Config) {
        let old = std::mem::replace(&mut self.config, config);
        // A locale variable `[environment]` sets is Pila's language too:
        // first, so that what follows (the tray's texts) has it; the panels
        // are measured for it again.
        if old.environment != self.config.environment
            && crate::i18n::use_language(|name| self.config.variable(name))
        {
            self.queue_redraw();
            self.measure_panel_texts();
        }
        if old.keyboard.same_keymap(&self.config.keyboard) {
            // Repeat alone: the keymap, and the locks on in it, stay.
            if let Some(keyboard) = self.seat.get_keyboard() {
                let kb = &self.config.keyboard;
                keyboard.change_repeat_info(kb.repeat_rate, kb.repeat_delay);
            }
        } else {
            self.apply_keyboard_config();
        }
        // Hiding when typing is read when a key comes.
        self.arm_cursor_hide_timer();
        // The wheel's cooldown is read when used; the rest is libinput's.
        if old.input.touchpad != self.config.input.touchpad
            || old.input.mouse != self.config.input.mouse
            || old.input.trackpoint != self.config.input.trackpoint
        {
            if let Some(backend) = &mut self.backend {
                backend.apply_input_config(&self.config.input);
            }
        }
        if old.workspaces != self.config.workspaces {
            self.apply_workspace_count();
        }
        if old.gaps != self.config.gaps {
            self.refit_to_usable_area();
        }
        if old.xwayland != self.config.xwayland {
            self.xwayland_config_changed();
        }
        if old.window_rules != self.config.window_rules
            || old.layer_rules != self.config.layer_rules
        {
            self.refresh_rule_props();
        }
        if old.permissions != self.config.permissions
            || old.permission_rules != self.config.permission_rules
        {
            self.permissions_config_changed();
        }
        // Turned on or off, or a new accent for its icon, or another bus.
        if old.permissions.tray != self.config.permissions.tray
            || old.colors.snap_preview != self.config.colors.snap_preview
            || old.environment != self.config.environment
        {
            self.update_tray();
        }
        let outputs_changed = old.outputs != self.config.outputs;
        if outputs_changed {
            // An edited [[output]] section takes over from what a display
            // tool set for that monitor; untouched sections don't.
            let connected: Vec<String> = self.output_heads().into_iter().map(|h| h.name).collect();
            let (monitors, config) = (&self.outputs.monitors, &self.config);
            let edited_live = |name: &str| {
                let monitor = monitors.get(name);
                old.output(name, monitor) != config.output(name, monitor)
            };
            let edited_saved: Vec<(String, String)> = self
                .outputs
                .saved
                .iter()
                .flat_map(|(set_key, set)| {
                    set.keys()
                        .filter(|name| {
                            crate::saved_outputs::saved_output_changed(
                                set_key,
                                name,
                                monitors.get(name.as_str()),
                                &old,
                                config,
                            )
                        })
                        .map(|name| (set_key.clone(), name.clone()))
                })
                .collect();
            // One connected is told by its own section alone (`monitors` lists
            // only those with an EDID): another monitor's, saved on the same
            // connector, isn't it.
            self.outputs.overrides.retain(|name, _| {
                !edited_live(name)
                    && (connected.contains(name) || !edited_saved.iter().any(|(_, n)| n == name))
            });
            self.forget_saved_outputs(|set_key, name| {
                edited_saved.iter().any(|(k, n)| k == set_key && n == name)
            });
        }
        if old.other_gpus != self.config.other_gpus {
            crate::backend::apply_other_gpus(self);
        }
        if outputs_changed {
            self.apply_outputs();
        }
        if !self.config.cursor.shake_to_find && self.shake_cursor.magnified() {
            self.reset_shake_cursor();
        }
        // A new theme or size: Pila's cursor at once (the redraw below), and
        // the apps started from now on (`session_env`).
        let cursor_changed = (&old.cursor.theme, old.cursor.size)
            != (&self.config.cursor.theme, self.config.cursor.size);
        if cursor_changed {
            self.cursor_theme =
                crate::cursor::CursorTheme::load(&self.config.cursor, self.cursor_loaded.clone());
        }
        // What Pila starts from now on gets it (`session_env`); on bare
        // metal, the bus and systemd too.
        if should_export_environment(&old, &self.config) {
            self.export_environment(false);
        }
        // Clients that look like Pila take them up (`pila msg subscribe colors`).
        if old.colors != self.config.colors {
            self.send_colors_event();
        }
        // The tools' too, for their next start (`tool_configs.rs`), including
        // when `tool-configs` is turned back on after `[colors]` changed.
        if self.config.tool_configs
            && (old.colors != self.config.colors || !old.tool_configs)
            && matches!(self.tool_configs_dir.get(), Some(Some(_)))
        {
            crate::tool_configs::rewrite_in_background(self.config.colors);
        }
        // Turned on: written now, off the event loop (the font directories
        // read, a wallpaper drawn); a tool started meanwhile runs as written.
        if self.config.tool_configs && self.tool_configs_dir.get().is_none() {
            let colors = self.config.colors;
            self.off_loop(
                "pila-tool-configs",
                move || crate::tool_configs::prepare_for_session(&colors),
                move |state, dir| {
                    let ok = dir.is_some();
                    let _ = state.tool_configs_dir.set(dir);
                    if ok && state.config.tool_configs && state.config.colors != colors {
                        crate::tool_configs::rewrite_in_background(state.config.colors);
                    }
                },
            );
        }
        // The shortcuts shown: its keys, colors and corners as they are now.
        self.shortcuts_config_changed();
        // Every panel shown: its text in the colors as they are now.
        self.draw_panels_text();
        self.queue_redraw();
    }

    /// Re-apply the outputs' settings (`[[output]]` with the runtime
    /// overrides on top) and fit everything to the result. Whether the
    /// backend could do all of it.
    pub(crate) fn apply_outputs(&mut self) -> bool {
        let applied = crate::backend::apply_output_config(self);
        self.fit_to_outputs();
        applied
    }

    /// Fit layer surfaces, windows, lock surfaces and the heads clients
    /// see to the outputs' current modes, scales and places: after
    /// `apply_outputs`, or a mode the backend had to change by itself (a
    /// lighter one when an output came back on, `udev::outputs`).
    pub(crate) fn fit_to_outputs(&mut self) {
        for output in self.space.outputs().cloned().collect::<Vec<_>>() {
            layer_map_for_output(&output).arrange();
        }
        // Also refits maximized and fullscreen windows.
        self.fixup_windows();
        self.configure_lock_surfaces();
        self.refresh_output_heads();
        // Modes, scales and outputs on or off: the room for uploads and
        // its limit.
        self.reserve_uploads();
        self.queue_redraw();
    }

    pub(crate) fn apply_keyboard_config(&mut self) {
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };
        // Replaces a virtual keyboard's keymap too (`virtual_keyboard.rs`):
        // the user's goes back first, for a config xkbcommon doesn't take to
        // keep that one.
        self.restore_configured_keymap();
        self.input.configured_keymap = None;
        let kb = self.config.keyboard.clone();
        if let Err(err) = keyboard.set_xkb_config(self, crate::state::xkb_config(&kb)) {
            warn!(
                ?err,
                ?kb,
                "invalid keyboard config; keeping the current keymap"
            );
            self.notify_error(
                tr("Keyboard config not applied"),
                &tr_with(
                    "{keymap}: xkbcommon doesn't know it; keeping the current keymap.",
                    &[("keymap", &crate::config::keymap_description(&kb))],
                ),
            );
        }
        keyboard.change_repeat_info(kb.repeat_rate, kb.repeat_delay);
        // A new keymap starts with every lock off.
        if kb.numlock && crate::state::lock_num_lock(&keyboard) {
            // `set_modifier_state` tells neither the client nor the LEDs.
            keyboard.advertise_modifier_state(self);
            if let Some(backend) = &mut self.backend {
                backend.update_leds(keyboard.led_state());
            }
        }
    }

    /// Nested: only the scale of the `winit` output applies.
    pub(crate) fn apply_nested_scale(&mut self) {
        let scale = self.effective_output_config("winit").scale();
        for output in self.space.outputs() {
            output.change_current_state(None, None, Some(Scale::Fractional(scale)), None);
        }
    }

    /// A reload's desktop notification, in place of the last reload's (a
    /// settings app saves at each change): `NOTICE_MS` for one that went
    /// well, `ERROR_MS` for a problem.
    fn notify_reload(&mut self, summary: &str, body: &str, milliseconds: u32) {
        self.send_notification(summary, body, milliseconds, Some(Replace::ConfigReload));
    }

    /// A desktop notification of a problem, with time to read what it says.
    pub(crate) fn notify_error(&mut self, summary: &str, body: &str) {
        self.send_notification(summary, body, ERROR_MS, None);
    }

    /// The output config would leave no output on (each turned off, or the
    /// ones it turns on failing): `kept` stays on, as each backend's
    /// `apply_output_config` does, and the user is told why.
    pub(crate) fn no_output_left_on(&mut self, kept: &str) {
        warn!(
            output = kept,
            "the output config leaves no output on: this one stays on"
        );
        let body = tr_with(
            "{output} stays on: the config would turn every screen off.",
            &[("output", kept)],
        );
        self.notify_error(tr("No screen would be on"), &body);
    }

    /// A desktop notification, over D-Bus if there's a notification daemon
    /// such as mako (`notifications.rs`: the log says once if there isn't);
    /// also in the log. On the session bus Pila's programs get: an
    /// `[environment]` one first.
    fn send_notification(
        &mut self,
        summary: &str,
        body: &str,
        milliseconds: u32,
        replace: Option<Replace>,
    ) {
        info!(summary, body, "notification");
        let bus = self.session_bus_address();
        self.notifier
            .send(bus, summary, body, milliseconds, replace);
    }

    /// The session bus Pila's programs get, where their notification daemon
    /// and tray are: an `[environment]` one first, else Pila's own; `None`
    /// without one.
    pub(crate) fn session_bus_address(&self) -> Option<String> {
        self.config.variable("DBUS_SESSION_BUS_ADDRESS")
    }
}

/// What the watch on the config follows: the file in its directory, for a
/// symlink the file it points to, in that one's directory, and the files it
/// includes, in theirs.
pub(crate) struct ConfigWatch {
    /// The inotify instance the event source reads.
    fd: OwnedFd,
    path: PathBuf,
    /// The config's file name, in the directory watched as `dir_wd`.
    file: OsString,
    dir_wd: i32,
    /// The directory that one is in and its name there (it may be a link), to
    /// watch what takes its place: `None` where it has none (`.`).
    parent: Option<(i32, OsString)>,
    /// A symlinked config's target: its directory, that one's watch and the
    /// target's file name.
    target: Option<(PathBuf, i32, OsString)>,
    /// The included files: each one's directory's watch and its file name
    /// (inotify gives a directory watched twice the same watch).
    includes: Vec<(i32, OsString)>,
}

/// The directory `path` is in: the current one for a bare name (`--config
/// foo.toml`).
fn directory(path: &Path) -> &Path {
    path.parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

/// The changes that can touch the config: written, moved or linked in
/// (editors and dotfiles managers replace it), deleted.
fn watch_flags() -> inotify::WatchFlags {
    inotify::WatchFlags::CLOSE_WRITE
        | inotify::WatchFlags::MOVED_TO
        | inotify::WatchFlags::CREATE
        | inotify::WatchFlags::DELETE
}

impl ConfigWatch {
    /// Watch the directory the config's one is in, for another taking its
    /// place (`follow_dir`).
    fn watch_parent(&mut self) {
        let dir = directory(&self.path);
        let Some(name) = dir.file_name() else {
            return;
        };
        match inotify::add_watch(self.fd.as_fd(), directory(dir), watch_flags()) {
            Ok(wd) => self.parent = Some((wd, name.to_owned())),
            Err(err) => info!(dir = %dir.display(), ?err, "not watching for it to be replaced"),
        }
    }

    /// Watch the config's directory again, another now by its name (deleted
    /// and made again, or a link pointed elsewhere). None there: the watch on
    /// its parent says when one is.
    fn follow_dir(&mut self) {
        let dir = directory(&self.path);
        let Ok(wd) = inotify::add_watch(self.fd.as_fd(), dir, watch_flags()) else {
            return;
        };
        let old = std::mem::replace(&mut self.dir_wd, wd);
        if old != wd {
            info!(dir = %dir.display(), "watching the config's new directory");
            self.unwatch_unused(old);
        }
    }

    /// Watch the directory of the file a symlinked config points to now
    /// (dotfiles managers keep it elsewhere, and point the link elsewhere
    /// again on each change: stow, home-manager), and stop watching the one
    /// it pointed to before.
    fn follow_target(&mut self) {
        let fd = self.fd.as_fd();
        let is_link = self.path.is_symlink();
        let target = is_link
            .then(|| std::fs::canonicalize(&self.path).ok())
            .flatten();
        let parts = target
            .as_deref()
            .and_then(|t| Some((t.parent()?.to_owned(), t.file_name()?.to_owned())));
        if is_link && parts.is_none() {
            info!(path = %self.path.display(), "the config is a broken symlink");
        }
        let old = self.target.take();
        let new = parts.and_then(|(dir, name)| {
            if let Some((_, wd, _)) = old.as_ref().filter(|(old_dir, ..)| *old_dir == dir) {
                return Some((dir, *wd, name));
            }
            match inotify::add_watch(fd, &dir, watch_flags()) {
                Ok(wd) => {
                    info!(dir = %dir.display(), "watching the config's target");
                    Some((dir, wd, name))
                }
                Err(err) => {
                    info!(dir = %dir.display(), ?err, "not watching the config's target");
                    None
                }
            }
        });
        self.target = new;
        if let Some((_, old_wd, _)) = old {
            self.unwatch_unused(old_wd);
        }
    }

    /// Watch the directories of the files the config includes now (as far as
    /// it can be read: `Config::include_paths`; a link's and its target's),
    /// and stop watching those only the ones it no longer includes were in.
    pub(crate) fn watch_includes(&mut self) {
        let fd = self.fd.as_fd();
        let mut includes = Vec::new();
        // An included link (to a theme tool's output) is followed to its
        // file too: that one's directory sees it written. A link changed
        // reloads, and this runs again.
        let paths = Config::include_paths(&self.path)
            .into_iter()
            .flat_map(|path| {
                let target = path
                    .is_symlink()
                    .then(|| std::fs::canonicalize(&path).ok())
                    .flatten();
                std::iter::once(path).chain(target)
            });
        for path in paths {
            let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
                continue;
            };
            match inotify::add_watch(fd, dir, watch_flags()) {
                Ok(wd) => includes.push((wd, name.to_owned())),
                Err(err) => {
                    info!(dir = %dir.display(), ?err, "not watching an included config file");
                }
            }
        }
        let old = std::mem::replace(&mut self.includes, includes);
        for (wd, _) in old {
            self.unwatch_unused(wd);
        }
    }

    /// Stop watching `wd` if nothing followed is in that directory now.
    fn unwatch_unused(&self, wd: i32) {
        let used = wd == self.dir_wd
            || self
                .parent
                .as_ref()
                .is_some_and(|(parent, _)| *parent == wd)
            || self
                .target
                .as_ref()
                .is_some_and(|(_, target, _)| *target == wd)
            || self.includes.iter().any(|(include, _)| *include == wd);
        if !used {
            let _ = inotify::remove_watch(self.fd.as_fd(), wd);
        }
    }
}

/// Read the inotify events waiting on `fd` and schedule a reload with
/// `reload` if one touches the config or what it includes (`true` if the
/// config file itself). A read that fails for good (not a wait or an
/// interruption) would wake the loop again and again, the fd staying
/// readable: the watch stops then, said once.
fn on_ready<D>(
    fd: BorrowedFd<'_>,
    watch: &mut ConfigWatch,
    data: &mut D,
    reload: impl FnOnce(&mut D, bool),
) -> PostAction {
    let events = read_events(fd, watch);
    if events.changed || events.included {
        reload(data, events.changed);
    }
    match events.failed {
        Some(err) => {
            warn!(
                ?err,
                "reading config file events failed; no longer watching the config"
            );
            PostAction::Remove
        }
        None => PostAction::Continue,
    }
}

/// What the events read at once said.
struct Events {
    /// One touched the config (or some were lost: it may have).
    changed: bool,
    /// One touched a file the config includes.
    included: bool,
    /// The read failed for good.
    failed: Option<Errno>,
}

/// Read the inotify events waiting on `fd`: whether one touches the config,
/// following it to what takes its directory's place and, a symlink, to its new
/// target as the link changes.
fn read_events(fd: BorrowedFd<'_>, watch: &mut ConfigWatch) -> Events {
    let mut buf = [MaybeUninit::<u8>::uninit(); 4096];
    let mut reader = inotify::Reader::new(fd, &mut buf);
    let mut changed = false;
    let mut included = false;
    let mut link_changed = false;
    let mut dir_changed = false;
    let mut failed = None;
    loop {
        match reader.next() {
            Ok(event) => {
                if event.events().contains(inotify::ReadFlags::QUEUE_OVERFLOW) {
                    // Events were lost, the config's among them maybe.
                    info!("config file events overflowed; reloading");
                    changed = true;
                    link_changed = true;
                    continue;
                }
                let Some(name) = event.file_name() else {
                    continue;
                };
                let name = name.to_bytes();
                if (watch.parent.as_ref())
                    .is_some_and(|(wd, dir)| event.wd() == *wd && name == dir.as_bytes())
                {
                    changed = true;
                    link_changed = true;
                    dir_changed = true;
                    continue;
                }
                if event.wd() == watch.dir_wd && name == watch.file.as_bytes() {
                    changed = true;
                    link_changed = true;
                } else if watch
                    .target
                    .as_ref()
                    .is_some_and(|(_, wd, target)| event.wd() == *wd && name == target.as_bytes())
                {
                    changed = true;
                } else if watch
                    .includes
                    .iter()
                    .any(|(wd, include)| event.wd() == *wd && name == include.as_bytes())
                {
                    included = true;
                }
            }
            Err(Errno::WOULDBLOCK | Errno::INTR) => break,
            Err(err) => {
                failed = Some(err);
                break;
            }
        }
    }
    if dir_changed && failed.is_none() {
        watch.follow_dir();
    }
    if link_changed && failed.is_none() {
        watch.follow_target();
    }
    Events {
        changed,
        included,
        failed,
    }
}

/// Whether a config reload changed something `export_environment` hands the
/// session bus (`[cursor]` theme/size, `[environment]`, or `[xwayland]`).
fn should_export_environment(old: &Config, new: &Config) -> bool {
    (&old.cursor.theme, old.cursor.size) != (&new.cursor.theme, new.cursor.size)
        || old.environment != new.environment
        || old.xwayland.enabled != new.xwayland.enabled
}

#[cfg(test)]
mod tests {
    use std::{
        os::{fd::AsFd, unix::net::UnixStream},
        time::Duration,
    };

    use smithay::reexports::calloop::{generic::Generic, EventLoop, Interest, Mode};

    use super::{on_ready, should_export_environment, ConfigWatch};
    use crate::config::Config;

    #[test]
    fn xwayland_reload_triggers_environment_export() {
        let off = Config::from_toml("[xwayland]\nenabled = false\n", &|_| None).unwrap();
        let on = Config::from_toml("[xwayland]\nenabled = true\n", &|_| None).unwrap();
        assert!(!should_export_environment(&off, &off));
        assert!(should_export_environment(&off, &on));
        assert!(should_export_environment(&on, &off));
    }

    /// A read that fails for good stops the watch at once: in `Mode::Level`
    /// the fd stays readable, and the loop would spin on it, logging each
    /// time. A socket whose other end is closed reads as end of file, which
    /// an inotify fd never does (`EINVAL`).
    #[test]
    fn a_read_that_fails_for_good_stops_the_watch() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        ours.set_nonblocking(true).unwrap();
        drop(theirs);
        let mut event_loop: EventLoop<(usize, usize)> = EventLoop::try_new().unwrap();
        let mut watch = ConfigWatch {
            fd: std::os::fd::OwnedFd::from(ours.try_clone().unwrap()),
            path: "/nonexistent/config.toml".into(),
            file: "config.toml".into(),
            dir_wd: 1,
            parent: None,
            target: None,
            includes: Vec::new(),
        };
        let source = Generic::new(
            std::os::fd::OwnedFd::from(ours),
            Interest::READ,
            Mode::Level,
        );
        event_loop
            .handle()
            .insert_source(source, move |_, fd, (calls, reloads)| {
                *calls += 1;
                Ok(on_ready(fd.as_fd(), &mut watch, reloads, |r, _| *r += 1))
            })
            .unwrap();
        let mut counts = (0, 0);
        for _ in 0..5 {
            event_loop
                .dispatch(Some(Duration::ZERO), &mut counts)
                .unwrap();
        }
        assert_eq!(counts, (1, 0), "(reads, reloads)");
    }
}
