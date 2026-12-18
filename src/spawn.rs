//! Starting programs: the startup commands once the session is ready, the
//! environment they and every spawned command get (also handed to the session
//! bus), and reaping them when they exit.

use std::{
    os::{fd::AsFd, unix::process::CommandExt},
    process::{Command, Stdio},
};

use smithay::reexports::calloop::{
    timer::{TimeoutAction, Timer},
    LoopHandle,
};
use tracing::{debug, info, warn};

use crate::{backend::Backend, state::Pila};

/// `--quit-with-command`: Pila quits when `-c`'s command exits, with its
/// exit status (`Pila::reap_children`; `main.rs` returns it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuitWith {
    /// Not asked for.
    Nothing,
    /// The command is still to start (`Pila::start_session`).
    Waiting,
    /// Running, as this process id.
    Running(u32),
    /// It exited with this status, and Pila quits.
    Exited(u8),
}

/// A program's exit status as a shell gives it: its code, or 128 and the
/// signal's number if a signal ended it.
fn shell_status(status: std::process::ExitStatus) -> u8 {
    use std::os::unix::process::ExitStatusExt;
    let code = status
        .code()
        .unwrap_or_else(|| 128 + status.signal().unwrap_or_default());
    (code & 0xff) as u8
}

/// How long after startup a problem found then is shown as a notification
/// (the session's notification daemon starts with the autostart programs).
const STARTUP_NOTICE_DELAY: std::time::Duration = std::time::Duration::from_secs(6);

/// Show a problem found at startup as a notification, once the session has had
/// time to start its notification daemon.
pub fn notify_after_startup(
    loop_handle: &LoopHandle<'static, Pila>,
    summary: &'static str,
    body: String,
) {
    let timer = Timer::from_duration(STARTUP_NOTICE_DELAY);
    let inserted = loop_handle.insert_source(timer, move |_, _, state: &mut Pila| {
        state.notify_error(summary, &body);
        TimeoutAction::Drop
    });
    if let Err(err) = inserted {
        warn!(?err, summary, "can't schedule the notification");
    }
}

/// `XDG_CURRENT_DESKTOP` for everything pila starts; xdg-desktop-portal
/// picks its backends from `pila-portals.conf` by it.
const DESKTOP_NAME: &str = "pila";
/// What `export_environment` hands the session bus.
pub const SESSION_ENV: [&str; 6] = [
    "WAYLAND_DISPLAY",
    "DISPLAY",
    "XAUTHORITY",
    "XDG_CURRENT_DESKTOP",
    "XDG_SESSION_TYPE",
    // For a shell started by systemd or D-Bus to find `pila msg`'s socket.
    "PILA_SOCKET",
];

/// Other compositors' IPC sockets and markers, which pila's children don't
/// inherit when it's started from inside another session (nested, or a TTY
/// run from one of its terminals): desktop shells pick their compositor
/// backend by them, and would drive that compositor.
pub const OTHER_COMPOSITORS_ENV: [&str; 11] = [
    "NIRI_SOCKET",
    "SWAYSOCK",
    "I3SOCK",
    "HYPRLAND_INSTANCE_SIGNATURE",
    "MANGO_INSTANCE_SIGNATURE",
    "UMBRIEL_SOCKET",
    "LABWC_PID",
    "MIRACLESOCK",
    "AQUEOUS_SOCKET",
    "SCROLLSOCK",
    "KDE_FULL_SESSION",
];

/// How long the startup programs wait for the session bus to take pila's
/// environment (`export_environment`).
const EXPORT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// Whether the D-Bus address `bus` is the systemd user bus of the runtime
/// directory `runtime` (`unix:path=$XDG_RUNTIME_DIR/bus`, maybe followed by
/// more `,key=value` pairs such as a guid).
fn is_user_bus(bus: &str, runtime: &str) -> bool {
    let Some(rest) = bus.strip_prefix("unix:path=") else {
        return false;
    };
    let path = rest.split(',').next().unwrap_or(rest);
    !runtime.is_empty() && path == format!("{runtime}/bus")
}

/// The limit of open files Pila was started with, which the programs it starts
/// get back (`session_env`, `raise_file_limit`).
static STARTING_FILE_LIMIT: std::sync::OnceLock<libc::rlimit> = std::sync::OnceLock::new();

/// Raise the soft limit of open files to the hard one: Pila holds a descriptor
/// or more per client, shm pool, dma-buf and fence, and a busy session goes past
/// the usual 1024. What it starts gets the old limit back (`session_env`), since
/// programs using `select()` break past 1024. Call once at startup.
pub fn raise_file_limit() {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `limit` is a valid rlimit for the call to fill.
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } != 0 {
        warn!(err = %std::io::Error::last_os_error(), "can't read the open files limit");
        return;
    }
    let _ = STARTING_FILE_LIMIT.set(limit);
    if limit.rlim_cur >= limit.rlim_max {
        return;
    }
    let raised = libc::rlimit {
        rlim_cur: limit.rlim_max,
        rlim_max: limit.rlim_max,
    };
    // SAFETY: `raised` is a valid rlimit.
    if unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &raised) } != 0 {
        warn!(err = %std::io::Error::last_os_error(), "can't raise the open files limit");
        return;
    }
    info!(
        from = limit.rlim_cur,
        to = raised.rlim_cur,
        "raised the open files limit"
    );
}

impl Pila {
    /// The startup programs, after the session bus knows pila's environment
    /// (for portals), or `EXPORT_TIMEOUT` if that hangs. The X display is
    /// reserved already (`reserve_xwayland`), so X11 apps among them work.
    /// They also wait for Pila to serve the portal (`start_portal`): an app
    /// among them could start xdg-desktop-portal, which reads what a backend
    /// offers when it starts.
    pub fn start_session(&mut self, autostart: Vec<String>, command: Option<String>) {
        self.pending_startup = autostart;
        self.pending_command = command;
        self.startup_waits =
            u8::from(self.start_portal()) + u8::from(self.export_environment(true));
        if self.startup_waits == 0 {
            self.run_pending_startup();
        }
    }

    /// One of the things the startup commands wait for is done
    /// (`start_session`); the last one starts them.
    pub(crate) fn startup_step_done(&mut self) {
        self.startup_waits = self.startup_waits.saturating_sub(1);
        if self.startup_waits == 0 {
            self.run_pending_startup();
        }
    }

    /// The startup programs still waiting, if any (`start_session`): the
    /// autostart ones, then `-c`'s, the one `--quit-with-command` quits with.
    /// Spawned in that order, which doesn't make their surfaces map in it: a
    /// bar's exclusive zone may come after the command's first window.
    /// The first call is when the session is ready: the environment is
    /// exported (or that timed out), so systemd hears it now
    /// (`sd_notify::ready`, once) and starts `graphical-session.target` with it.
    fn run_pending_startup(&mut self) {
        crate::sd_notify::ready();
        for command in std::mem::take(&mut self.pending_startup) {
            self.spawn(&command);
        }
        if let Some(command) = self.pending_command.take() {
            let quits = self.quit_with == QuitWith::Waiting;
            self.spawn_as(&command, quits);
        }
    }

    /// Give the D-Bus session bus pila's `WAYLAND_DISPLAY`, `DISPLAY` (and
    /// its `XAUTHORITY`) and desktop name, so services it activates (xdg-desktop-portal and its
    /// wlr backend, for screen sharing) talk to pila.
    ///
    /// Only on bare metal; nested, apps use the host's portals. On the
    /// systemd user bus (a login session, `scripts/install`) the variables go
    /// to `systemd --user` too, which is what starts the portals and pipewire
    /// there. A private bus (`scripts/tty` under `dbus-run-session`) has no
    /// systemd: that's how a test instance on another VT leaves the login
    /// session's services alone.
    ///
    /// The export runs on a thread (`session_bus::export`: D-Bus itself, no
    /// program; a stuck bus mustn't freeze pila); `run_pending_startup`
    /// follows when it's done or after `EXPORT_TIMEOUT`. Returns false if
    /// nothing was started. A reload that changes `[environment]` or
    /// `[cursor]`'s theme or size exports again (nothing then waits for it).
    pub(crate) fn export_environment(&mut self, startup: bool) -> bool {
        if !self.backend.as_ref().is_some_and(Backend::is_session) {
            return false;
        }
        let Some(bus) = std::env::var_os("DBUS_SESSION_BUS_ADDRESS") else {
            info!("no D-Bus session bus; screen sharing through portals won't work");
            return false;
        };
        let bus = bus.to_string_lossy().into_owned();
        let runtime = std::env::var_os("XDG_RUNTIME_DIR").unwrap_or_default();
        let systemd = is_user_bus(&bus, &runtime.to_string_lossy());
        let vars = self.exported_env();
        // Exports run one at a time, and one overtaken by a newer reload's
        // is skipped: the bus ends with the latest, never an older one.
        static EXPORTING: std::sync::Mutex<()> = std::sync::Mutex::new(());
        static STARTED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let generation = STARTED.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        let started = self.off_loop(
            "pila-dbus-env",
            move || {
                use crate::sync::Locked;
                let _one_at_a_time = EXPORTING.locked();
                if STARTED.load(std::sync::atomic::Ordering::Relaxed) > generation {
                    return Ok(false);
                }
                crate::session_bus::export(&bus, systemd, &vars, EXPORT_TIMEOUT).map(|()| true)
            },
            move |state, result| {
                match result {
                    Ok(true) => info!(systemd, "exported the environment to the session bus"),
                    Ok(false) => debug!("an export overtaken by a newer one: skipped"),
                    Err(err) => warn!(err, "can't export the environment"),
                }
                // Only the startup's is a step the startup programs wait for.
                if startup {
                    state.startup_step_done();
                }
            },
        );
        if !started || !startup {
            return started;
        }
        let timeout = Timer::from_duration(EXPORT_TIMEOUT);
        let inserted = self.loop_handle.insert_source(timeout, |_, _, state| {
            // Still waiting (for the export, or another step), with programs
            // to start or not: systemd still has to hear the session's ready.
            if state.startup_waits > 0 {
                warn!("the session bus doesn't answer; starting the session anyway");
                state.startup_waits = 0;
                state.run_pending_startup();
            }
            TimeoutAction::Drop
        });
        // Without it, a bus that never answers would hold the session back.
        if let Err(err) = inserted {
            warn!(err = %err.error, "can't time the wait for the session bus; starting now");
            self.startup_waits = 0;
            self.run_pending_startup();
        }
        true
    }

    /// What `export_environment` hands the bus: `SESSION_ENV`, the variables
    /// `[environment]` sets and those `[cursor]` sets, with the values
    /// Pila's programs get. One a program doesn't get (no `DISPLAY` without
    /// Xwayland) isn't sent; one `[environment]` removes stays as the bus
    /// has it.
    fn exported_env(&self) -> Vec<(String, String)> {
        let mut names: Vec<&str> = SESSION_ENV.to_vec();
        names.extend(
            self.config
                .environment
                .iter()
                .filter(|(_, value)| value.is_some())
                .map(|(name, _)| name.as_str()),
        );
        if self.config.cursor.theme.is_some() {
            names.push("XCURSOR_THEME");
        }
        if self.config.cursor.size.is_some() {
            names.push("XCURSOR_SIZE");
        }
        exported_vars(&names, &self.spawned_env(), |name| std::env::var(name).ok())
    }

    /// A variable Pila sets or removes for what it starts, which
    /// `[environment]` must warn about rather than see it overridden in
    /// silence (`config::pila_owns`): debug builds check it.
    fn owned(&self, name: &str) {
        debug_assert!(
            crate::config::pila_owns(name, &self.config.cursor).is_some(),
            "Pila sets or removes {name} for what it starts, and [environment] doesn't warn about it"
        );
    }

    /// The variables everything Pila starts gets set (`Some`) or removed
    /// (`None`), on top of Pila's own environment, in order: a name can come
    /// twice, and the last one counts. `[environment]` comes first, so the
    /// variables Pila sets itself stay as Pila sets them; it can't name
    /// them (`config::pila_owns`, which `owned` checks of each).
    fn spawned_env(&self) -> Vec<(String, Option<String>)> {
        let mut env = self.config.environment.clone();
        let mut set = |name: &str, value: Option<String>| {
            self.owned(name);
            env.push((name.to_string(), value))
        };
        set(
            "WAYLAND_DISPLAY",
            Some(self.socket_name.to_string_lossy().into_owned()),
        );
        set("XDG_CURRENT_DESKTOP", Some(DESKTOP_NAME.to_string()));
        set("XDG_SESSION_TYPE", Some("wayland".to_string()));
        for var in OTHER_COMPOSITORS_ENV {
            set(var, None);
        }
        // systemd's socket for `pila.service` (or another service manager's
        // descriptor) is Pila's alone: a child that speaks the protocol would
        // answer for Pila.
        set(crate::sd_notify::NOTIFY_SOCKET, None);
        set(crate::sd_notify::NOTIFY_FD, None);
        let socket = self.ipc_socket.as_ref();
        set(
            "PILA_SOCKET",
            socket.map(|path| path.to_string_lossy().into_owned()),
        );
        // X11 apps go to pila's Xwayland, never the host's X server.
        set(
            "DISPLAY",
            self.x11_display().map(|display| format!(":{display}")),
        );
        // Its cookie, which Xwayland asks for (`xauth.rs`).
        set(
            "XAUTHORITY",
            self.x11_authority()
                .map(|path| path.to_string_lossy().into_owned()),
        );
        // Apps that draw their own cursor (X11 ones among them) use the
        // theme and size Pila draws its own with; unset, they inherit
        // Pila's XCURSOR_THEME and XCURSOR_SIZE, which Pila reads too.
        if let Some(theme) = &self.config.cursor.theme {
            set("XCURSOR_THEME", Some(theme.clone()));
        }
        if let Some(size) = self.config.cursor.size {
            set("XCURSOR_SIZE", Some(size.to_string()));
        }
        env
    }

    /// The environment of everything pila starts. Its output goes to pila's
    /// log (stderr) instead of the terminal pila was started from (on a TTY,
    /// the console), and it doesn't read that terminal. It starts with no
    /// signals blocked: pila blocks SIGINT, SIGTERM, SIGHUP and SIGCHLD for
    /// its signal source (`main.rs`), and a blocked mask survives exec, so
    /// programs would otherwise ignore `kill` and Ctrl+C, and so would
    /// everything they start. It gets the limit of open files Pila was
    /// started with (`raise_file_limit`), and the variables of
    /// `spawned_env`.
    pub(crate) fn session_env(&self, cmd: &mut Command) {
        let file_limit = STARTING_FILE_LIMIT.get().copied();
        // SAFETY: between fork and exec only async-signal-safe calls are
        // allowed; sigemptyset, sigprocmask and setrlimit are.
        unsafe {
            cmd.pre_exec(move || {
                let mut none = std::mem::zeroed::<libc::sigset_t>();
                libc::sigemptyset(&mut none);
                if libc::sigprocmask(libc::SIG_SETMASK, &none, std::ptr::null_mut()) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                // Lowering a soft limit can't fail; if it did, the program
                // would still run.
                if let Some(limit) = &file_limit {
                    libc::setrlimit(libc::RLIMIT_NOFILE, limit);
                }
                Ok(())
            });
        }
        cmd.stdin(Stdio::null());
        if let Ok(stderr) = std::io::stderr().as_fd().try_clone_to_owned() {
            cmd.stdout(Stdio::from(stderr));
        }
        for (name, value) in self.spawned_env() {
            match value {
                Some(value) => cmd.env(name, value),
                None => cmd.env_remove(name),
            };
        }
    }

    /// Run a shell command as a client of this compositor.
    pub fn spawn(&mut self, command: &str) {
        self.spawn_as(command, false);
    }

    /// `spawn`, of the command Pila quits with if `quits`
    /// (`--quit-with-command`): it's known by its process id before it's
    /// reaped, and one that can't start quits at once (as a shell's 127).
    fn spawn_as(&mut self, command: &str, quits: bool) {
        info!(command, "spawning");
        let mut cmd = Command::new(&self.shell);
        cmd.arg("-c").arg(self.with_tool_configs(command));
        self.session_env(&mut cmd);
        // The output under the pointer, for commands that act on "this
        // screen" (e.g. `grim -o "$PILA_OUTPUT"`).
        let pointer = self.seat.get_pointer().map(|p| p.current_location());
        self.owned("PILA_OUTPUT");
        match pointer.and_then(|pos| self.output_at(pos)) {
            Some(output) => cmd.env("PILA_OUTPUT", output.name()),
            None => cmd.env_remove("PILA_OUTPUT"),
        };
        // An xdg-activation token, for an app already running that it hands
        // the launch to; DESKTOP_STARTUP_ID too, which older toolkits read.
        let token = self.spawn_token();
        self.owned("XDG_ACTIVATION_TOKEN");
        self.owned("DESKTOP_STARTUP_ID");
        cmd.env("XDG_ACTIVATION_TOKEN", &token)
            .env("DESKTOP_STARTUP_ID", &token);
        match cmd.spawn() {
            Ok(child) => {
                if quits {
                    self.quit_with = QuitWith::Running(child.id());
                }
                self.children.push((child, Some(command.to_string())));
                // A SIGCHLD may have come before this one was listed.
                self.reap_children();
            }
            Err(err) if quits => {
                tracing::error!(
                    command,
                    ?err,
                    "failed to start the startup command; quitting"
                );
                self.quit_with = QuitWith::Exited(127);
                self.loop_signal.stop();
            }
            Err(err) => warn!(command, ?err, "failed to spawn"),
        }
    }

    /// `command` as Pila runs it: one of the example's own (as written) with
    /// Pila's configuration for its tools, where `tool-configs` is on and the
    /// user has none of their own (`tool_configs.rs`).
    fn with_tool_configs(&self, command: &str) -> String {
        if !self.config.tool_configs || !crate::config::is_example_command(command) {
            return command.to_string();
        }
        // Written at startup, or after the reload that turned them on, off
        // the event loop (`apply_config`): not yet, as written.
        let colors = self.config.colors;
        let Some(Some(dir)) = self.tool_configs_dir.get() else {
            return command.to_string();
        };
        let run = crate::tool_configs::with_configs(
            command,
            dir,
            &colors,
            crate::tool_configs::user_has_config,
        );
        if run != command {
            debug!(command = run.as_str(), "with Pila's tool configs");
        }
        run
    }

    /// Reap the programs pila started that exited (on SIGCHLD, `main.rs`).
    /// Only pila's own: Smithay waits for Xwayland itself. A spawned command
    /// the shell couldn't find a program of says which, once
    /// (`notify_missing_programs`).
    pub fn reap_children(&mut self) {
        let mut not_found = Vec::new();
        let quits_with = match self.quit_with {
            QuitWith::Running(pid) => Some(pid),
            _ => None,
        };
        let mut quit = None;
        self.children
            .retain_mut(|(child, command)| match child.try_wait() {
                Ok(None) => true,
                Ok(Some(status)) => {
                    if status.code() == Some(crate::missing_program::NOT_FOUND) {
                        not_found.extend(command.take());
                    }
                    if quits_with == Some(child.id()) {
                        quit = Some(shell_status(status));
                    }
                    false
                }
                Err(err) => {
                    // Gone, and its status with it: the command Pila quits
                    // with can't be waited for any more, so Pila quits now.
                    if quits_with == Some(child.id()) {
                        tracing::error!(?err, "lost the startup command's exit status");
                        quit = Some(1);
                    }
                    false
                }
            });
        for command in not_found {
            self.notify_missing_programs(&command);
        }
        if let Some(status) = quit {
            info!(status, "the startup command exited; quitting");
            self.quit_with = QuitWith::Exited(status);
            self.loop_signal.stop();
        }
    }
}

/// The value of each of `names` that a program Pila starts gets: the last
/// word on it in `spawned` (`Pila::spawned_env`; `None`, removed), else
/// `inherited`'s (Pila's own environment). A name it doesn't get is left out,
/// and each comes once.
fn exported_vars(
    names: &[&str],
    spawned: &[(String, Option<String>)],
    inherited: impl Fn(&str) -> Option<String>,
) -> Vec<(String, String)> {
    let mut vars: Vec<(String, String)> = Vec::new();
    for &name in names {
        if vars.iter().any(|(known, _)| known == name) {
            continue;
        }
        let value = match spawned.iter().rev().find(|(known, _)| known == name) {
            Some((_, value)) => value.clone(),
            None => inherited(name),
        };
        if let Some(value) = value {
            vars.push((name.to_string(), value));
        }
    }
    vars
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `pila-session` takes back from systemd, as the session ends, what
    /// Pila exported to it: a variable left would point the next session's
    /// programs at a socket or a cookie that's gone.
    #[test]
    fn the_session_script_takes_back_what_pila_exports() {
        let script = include_str!("../resources/session/pila-session");
        let line = script
            .lines()
            .find_map(|l| l.strip_prefix("session_env=("))
            .and_then(|l| l.strip_suffix(')'))
            .expect("session_env=(...) in pila-session");
        let taken_back: Vec<&str> = line.split_whitespace().collect();
        for name in super::SESSION_ENV {
            assert!(taken_back.contains(&name), "{name} not in {line}");
        }
    }

    /// What Pila exports to the bus is what it gives its programs, which
    /// `[environment]` can't change.
    #[test]
    fn the_session_env_is_pilas_own() {
        for name in super::SESSION_ENV {
            assert!(crate::config::PILA_ENV.contains(&name), "{name}");
        }
    }

    #[test]
    fn the_bus_gets_what_programs_get() {
        let set = |name: &str, value: Option<&str>| (name.to_string(), value.map(String::from));
        let spawned = [
            set("QT_QPA_PLATFORM", Some("wayland")),
            set("WAYLAND_DISPLAY", Some("wayland-1")),
            set("DISPLAY", Some(":1")),
            set("XAUTHORITY", Some("/run/user/1000/pila-xauthority-1")),
            set("PILA_SOCKET", None),
            // The last word counts.
            set("QT_QPA_PLATFORM", Some("wayland;xcb")),
        ];
        let host = |name: &str| match name {
            "PILA_SOCKET" => Some("/elsewhere".to_string()),
            "XDG_CURRENT_DESKTOP" => Some("host".to_string()),
            _ => None,
        };
        let names = [
            "WAYLAND_DISPLAY",
            "DISPLAY",
            "XAUTHORITY",
            "XDG_CURRENT_DESKTOP",
            "PILA_SOCKET",
            "QT_QPA_PLATFORM",
            "XDG_SESSION_TYPE",
            "DISPLAY",
        ];
        let vars = super::exported_vars(&names, &spawned, host);
        let pair = |name: &str, value: &str| (name.to_string(), value.to_string());
        assert_eq!(
            vars,
            [
                pair("WAYLAND_DISPLAY", "wayland-1"),
                pair("DISPLAY", ":1"),
                pair("XAUTHORITY", "/run/user/1000/pila-xauthority-1"),
                // Not set by Pila: as Pila has it.
                pair("XDG_CURRENT_DESKTOP", "host"),
                // PILA_SOCKET, removed for programs, isn't the host's
                // either; XDG_SESSION_TYPE is set nowhere; the last word
                // counts.
                pair("QT_QPA_PLATFORM", "wayland;xcb"),
            ]
        );
    }

    #[test]
    fn without_xwayland_the_bus_gets_no_display_or_cookie() {
        let spawned = [
            ("DISPLAY".to_string(), None),
            ("XAUTHORITY".to_string(), None),
        ];
        let host = |_: &str| Some("the host's".to_string());
        assert!(super::exported_vars(&["DISPLAY", "XAUTHORITY"], &spawned, host).is_empty());
    }

    #[test]
    fn the_user_bus_is_recognized_with_or_without_a_guid() {
        let runtime = "/run/user/1000";
        assert!(is_user_bus("unix:path=/run/user/1000/bus", runtime));
        assert!(is_user_bus(
            "unix:path=/run/user/1000/bus,guid=abc",
            runtime
        ));
        // dbus-run-session's private bus, another user's, or no runtime dir.
        assert!(!is_user_bus("unix:path=/tmp/dbus-XYZ,guid=abc", runtime));
        assert!(!is_user_bus("unix:path=/run/user/1001/bus", runtime));
        assert!(!is_user_bus("unix:abstract=/tmp/dbus-XYZ", runtime));
        assert!(!is_user_bus("unix:path=/bus", ""));
    }
}
