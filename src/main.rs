//! The `pila` command: the compositor (the library, `lib.rs`), `pila msg`
//! (`ipc_client.rs`) and `pila --check-config`.

// A panic ends the session (CLAUDE.md, "Panics end the session"): an
// `unwrap` or `expect` past startup is only for an invariant the code
// around it keeps, marked `#[expect(clippy::expect_used, reason = ...)]`.
// Tests may unwrap (`clippy.toml`).
#![warn(clippy::unwrap_used, clippy::expect_used)]

use std::io::IsTerminal;

use smithay::reexports::{calloop::EventLoop, wayland_server::Display};

use pila::config::{self, Config, ModKey};
use pila::{
    headless, ipc, ipc_client, spawn, test_control, text, tool_configs, udev, version, winit, Pila,
};

/// How much of what Pila sends a client may wait unread, past what its
/// socket holds, before the client is disconnected (`Display`'s default is
/// 4 KiB).
const MAX_CLIENT_BUFFER: usize = 1024 * 1024;

const USAGE: &str = "\
Usage: pila [-c|--command <CMD> [--quit-with-command]] [--config <FILE>]
            [--backend winit|udev|headless] [--headless-outputs <OUTPUTS>]
       pila --check-config [--config <FILE>]
       pila msg [--json] <request>    (pila msg --help)

Options:
  -c, --command <CMD>   Shell command to run at startup, after the config
                        file's own autostart (not the example's default)
  --quit-with-command   Quit when that command exits, with its exit status
                        (128 and the signal's number if a signal ended it;
                        127 if it can't start):
                        for a kiosk or a greeter
  --config <FILE>       Config file (default: $XDG_CONFIG_HOME/pila/config.toml
                        or ~/.config/pila/config.toml, written from
                        config.example.toml the first time it's missing)
  --backend <BACKEND>   winit: a window in another Wayland/X11 session;
                        udev: DRM/KMS on a TTY; headless: virtual outputs
                        and a control socket, for automated tests
                        ($XDG_RUNTIME_DIR/<WAYLAND_DISPLAY>.control). Default:
                        winit if WAYLAND_DISPLAY or DISPLAY is set, else udev
  --headless-outputs <OUTPUTS>
                        The headless backend's outputs,
                        NAME:WxH[@HZ][/fixed][=MAKE/MODEL[/SERIAL]] separated
                        by commas (/fixed: no adaptive sync)
                        (default: HEADLESS-1:1280x800@60)
  --check-config        Check the config file (as Pila would read it, the
                        keymap included) and exit: 0 if it's valid, 1 if not
  -V, --version         Show the version
  -h, --help            Show this help

Environment (overrides the config file):
  PILA_MOD       Modifier for bindings: super, alt, ctrl (default: super
                 on a TTY, alt nested)
  PILA_TERMINAL  Terminal for Mod+Return (default: the first
                 installed of kitty, foot, alacritty, ghostty, wezterm,
                 konsole, gnome-terminal, xterm)
  PILA_LAUNCHER  Command for Mod+D and tapping Mod alone (default:
                 fuzzel)
  XCURSOR_THEME  Cursor theme when [cursor] sets none (default: default;
                 nested, only the one grown by shaking it)
  XCURSOR_SIZE   Cursor size when [cursor] sets none (default: 24; nested,
                 likewise)
  XKB_DEFAULT_LAYOUT, _VARIANT, _MODEL, _OPTIONS
                 Keymap when the config's [keyboard] leaves it empty
  RUST_LOG       Log filter (default: info); pila::frames=debug logs frame
                 times and missed refreshes per output
  PILA_DEBUG_DAMAGE
                 1: each frame tints red what it redraws, until the next

The config file is reloaded when it changes (all but autostart and
render-gpu).

Programs Pila starts get XDG_CURRENT_DESKTOP=pila and PILA_SOCKET (pila msg),
and commands run by bindings PILA_OUTPUT, the name of the output under the
pointer. On a TTY, Pila exports WAYLAND_DISPLAY, DISPLAY, XAUTHORITY,
XDG_CURRENT_DESKTOP, XDG_SESSION_TYPE and PILA_SOCKET to the D-Bus session bus (and to
systemd --user when that's the bus), for the screen-sharing portals and shells
started as services: run it as a login
session (scripts/install) or under dbus-run-session (scripts/tty), with
resources/xdg/xdg-desktop-portal/pila-portals.conf installed in /etc/xdg or
~/.config.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BackendKind {
    Winit,
    Udev,
    Headless,
}

/// `--check-config`: read the config as pila would and say whether it's
/// valid. Returns the exit status.
fn run_config_check(path: Option<&std::path::Path>) -> i32 {
    let path = Config::path(path);
    let shown = path
        .as_deref()
        .map_or("(no config path)".to_string(), |p| p.display().to_string());
    let exists = path.as_deref().is_some_and(std::path::Path::exists);
    // The Mod default only matters for running; any will do.
    let config = match Config::read(path.as_deref(), ModKey::Super) {
        Ok(config) => config,
        Err(err) => {
            println!("{shown}: invalid\n{err}");
            if let Some(snippet) = config::error_snippet(&err, path.as_deref()) {
                println!("\n{snippet}");
            }
            return 1;
        }
    };
    if let Err(err) = config::check_keymap(&config.keyboard) {
        println!("{shown}: invalid\n{err}");
        return 1;
    }
    if exists {
        println!("{shown}: OK");
    } else {
        println!("{shown}: no such file; pila uses the defaults");
    }
    for warning in &config.warnings {
        println!("warning: {warning}");
    }
    0
}

/// Send panics to the log too, with their backtrace: in a login session
/// stderr is the log file or the journal, but the default message is
/// unstructured, has no timestamp and no backtrace without RUST_BACKTRACE,
/// which a session doesn't set (a tester's first report should say where it
/// happened). The default hook still runs.
fn log_panics() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let location = info
            .location()
            .map(|l| format!("{}:{}", l.file(), l.line()))
            .unwrap_or_default();
        let payload = info.payload();
        let message = payload
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
            .unwrap_or("(no message)");
        let backtrace = std::backtrace::Backtrace::force_capture();
        tracing::error!(%location, version = version(), "pila crashed: {message}\n{backtrace}");
        default_hook(info);
    }));
}

/// Why `name` can't be loaded at runtime, or `None` if it can. Smithay loads
/// EGL by itself when a backend starts and panics if it can't, so that's
/// checked first, to say what's wrong and leave cleanly.
fn missing_library(name: &str) -> Option<String> {
    let path = std::ffi::CString::new(name).ok()?;
    // SAFETY: `path` is a valid C string; a library opened is closed right
    // away (a library Smithay opens later is loaded again), and dlerror's
    // message is copied before anything else can change it.
    unsafe {
        let library = libc::dlopen(path.as_ptr(), libc::RTLD_LAZY);
        if !library.is_null() {
            libc::dlclose(library);
            return None;
        }
        let reason = libc::dlerror();
        let reason = if reason.is_null() {
            "no reason given".into()
        } else {
            std::ffi::CStr::from_ptr(reason).to_string_lossy()
        };
        Some(format!(
            "can't load {name}, which pila needs at runtime: {reason}. Install the package that \
             has it (libglvnd or Mesa, depending on the distro); if it's outside the standard \
             library paths, as on NixOS, add its directory to LD_LIBRARY_PATH"
        ))
    }
}

/// The command line, as `USAGE` has it; a mistake in it exits (status 2),
/// with the usage, and so do `--version` and `--help` (status 0), printed.
struct Args {
    startup_command: Option<String>,
    quit_with_command: bool,
    check_config: bool,
    config_path: Option<std::path::PathBuf>,
    backend: Option<BackendKind>,
    headless_outputs: Option<Vec<headless::OutputSpec>>,
}

fn parse_args() -> Args {
    let mut startup_command = None;
    let mut quit_with_command = false;
    let mut check_config = false;
    let mut config_path = None;
    let mut backend = None;
    let mut headless_outputs = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-c" | "--command" => match args.next() {
                Some(cmd) => startup_command = Some(cmd),
                None => {
                    eprintln!("{arg} needs a command\n\n{USAGE}");
                    std::process::exit(2);
                }
            },
            "--config" => match args.next() {
                Some(path) => config_path = Some(std::path::PathBuf::from(path)),
                None => {
                    eprintln!("--config needs a file\n\n{USAGE}");
                    std::process::exit(2);
                }
            },
            "--backend" => match args.next().as_deref() {
                Some("winit") => backend = Some(BackendKind::Winit),
                Some("udev") => backend = Some(BackendKind::Udev),
                Some("headless") => backend = Some(BackendKind::Headless),
                _ => {
                    eprintln!("--backend needs winit, udev or headless\n\n{USAGE}");
                    std::process::exit(2);
                }
            },
            "--headless-outputs" => match args.next().map(|s| headless::parse_output_specs(&s)) {
                Some(Ok(specs)) if !specs.is_empty() => headless_outputs = Some(specs),
                Some(Err(err)) => {
                    eprintln!("--headless-outputs: {err}\n\n{USAGE}");
                    std::process::exit(2);
                }
                _ => {
                    eprintln!("--headless-outputs needs outputs\n\n{USAGE}");
                    std::process::exit(2);
                }
            },
            "--quit-with-command" => quit_with_command = true,
            "--check-config" => check_config = true,
            "-V" | "--version" => {
                println!("pila {}", version());
                std::process::exit(0);
            }
            "-h" | "--help" => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            other => {
                eprintln!("unknown argument: {other}\n\n{USAGE}");
                std::process::exit(2);
            }
        }
    }

    // `--check-config` runs no command: the session's flags pass with it.
    if quit_with_command && startup_command.is_none() && !check_config {
        eprintln!("--quit-with-command needs -c, the command to quit with\n\n{USAGE}");
        std::process::exit(2);
    }

    Args {
        startup_command,
        quit_with_command,
        check_config,
        config_path,
        backend,
        headless_outputs,
    }
}

/// The log, on stderr: `RUST_LOG`'s, else `info` (`warn` for a check).
fn init_logging(check_config: bool) {
    // A check says only what's wrong, unless RUST_LOG asks for more.
    let default_level = if check_config { "warn" } else { "info" };
    let default = || tracing_subscriber::EnvFilter::new(default_level);
    let env_filter = match std::env::var("RUST_LOG") {
        Ok(value) if !value.is_empty() => tracing_subscriber::EnvFilter::try_new(&value)
            .unwrap_or_else(|err| {
                // Said, or a typo there would look like a quiet log.
                eprintln!(
                    "pila: RUST_LOG={value:?} doesn't read ({err}): logging at {default_level}"
                );
                default()
            }),
        _ => default(),
    };
    // stderr, so `pila 2> file` captures the log (stdout is the TTY or the
    // nested session's terminal, and clients inherit it). Colors only on a
    // terminal: a log file or the journal (a login session) gets plain text.
    tracing_subscriber::fmt()
        .with_env_filter(env_filter)
        .with_writer(std::io::stderr)
        .with_ansi(std::io::stderr().is_terminal())
        .init();
    log_panics();
}

fn main() -> Result<std::process::ExitCode, Box<dyn std::error::Error>> {
    // Talks to a running pila: nothing below applies.
    let all_args: Vec<String> = std::env::args().skip(1).collect();
    if all_args.first().is_some_and(|arg| arg == "msg") {
        std::process::exit(ipc_client::run(&all_args[1..]));
    }
    let Args {
        startup_command,
        quit_with_command,
        check_config,
        config_path,
        backend,
        headless_outputs,
    } = parse_args();
    init_logging(check_config);

    if check_config {
        std::process::exit(run_config_check(config_path.as_deref()));
    }
    spawn::raise_file_limit();
    // Before anything is started, which must not inherit it.
    pila::sd_notify::claim_notify_fd();

    // Ctrl+C, `kill` or a hangup (the end of a login session without
    // systemd) quit like Mod+Shift+E, so the cleanup below runs; SIGCHLD
    // reaps the programs pila started. Set up before any thread exists: the
    // source blocks these signals in this thread, threads inherit that, and
    // a thread that didn't block them could take one (process-directed)
    // instead of the event loop. What starts a program unblocks them for it
    // (`Pila::session_env`, `xwayland::with_signals_unblocked`, whose list
    // must name the same signals).
    let mut event_loop: EventLoop<'static, Pila> = EventLoop::try_new()?;
    let signals = calloop::signals::Signals::new(&[
        calloop::signals::Signal::SIGINT,
        calloop::signals::Signal::SIGTERM,
        calloop::signals::Signal::SIGHUP,
        calloop::signals::Signal::SIGCHLD,
    ])?;
    event_loop
        .handle()
        .insert_source(signals, |event, _, state: &mut Pila| {
            if event.signal() == calloop::signals::Signal::SIGCHLD {
                state.reap_children();
            } else {
                tracing::info!(signal = ?event.signal(), "quitting");
                state.loop_signal.stop();
            }
        })?;
    // Tracy's threads (`profile-with-tracy`): after the signals are blocked,
    // and before any profiling scope runs (they ask for a running client).
    #[cfg(feature = "profile-with-tracy")]
    tracy_client::Client::start();

    // Slow (system font scan), so it runs in the background; title bars get
    // their text once it's done, with a redraw it asks for.
    let (fonts_ready, fonts_source) = calloop::ping::make_ping()?;
    event_loop
        .handle()
        .insert_source(fonts_source, |_, _, state: &mut Pila| {
            // None at all: nothing new to draw, but a shortcuts panel shown
            // meanwhile would stay open with nothing on it.
            if text::unavailable() {
                state.hide_shortcuts();
                return;
            }
            // Every output: title bars, the window menu and notices on screen
            // may all show text. Logged for tests that count redraws. Panels
            // shown meanwhile draw theirs.
            tracing::debug!("fonts in place: redrawing every output");
            state.queue_redraw();
            state.draw_panels_text();
            // Then again at their sizes for the language's texts, if it isn't English.
            state.measure_panel_texts();
        })?;
    text::init(matches!(backend, Some(BackendKind::Headless)), move || {
        fonts_ready.ping()
    });
    // A title bar, label or caption that found the fonts taken by a thread
    // (`text::render_title` never waits on the loop) is drawn once they're
    // free: every output, as the fonts arriving.
    let (fonts_free, fonts_free_source) = calloop::ping::make_ping()?;
    event_loop
        .handle()
        .insert_source(fonts_free_source, |_, _, state: &mut Pila| {
            state.queue_redraw();
        })?;
    text::on_fonts_free(move || fonts_free.ping());

    // Nested if there's a host session to be a window in.
    let backend = backend.unwrap_or_else(|| {
        let host = ["WAYLAND_DISPLAY", "DISPLAY"]
            .iter()
            .any(|var| std::env::var_os(var).is_some_and(|v| !v.is_empty()));
        if host {
            BackendKind::Winit
        } else {
            BackendKind::Udev
        }
    });

    // Nested, the host desktop (e.g. GNOME) grabs Super.
    let default_mod = match backend {
        BackendKind::Winit => ModKey::Alt,
        BackendKind::Udev | BackendKind::Headless => ModKey::Super,
    };
    // No `--config` and no file yet: start the user's from the example (the
    // defaults, so nothing changes), and welcome them with the shortcuts. A
    // path given by hand may be a typo.
    let mut first_run = false;
    if config_path.is_none() {
        if let Some(path) = Config::default_path() {
            match config::create_default_file(&path) {
                Ok(true) => {
                    tracing::info!(path = %path.display(), "created the config from the example");
                    first_run = true;
                }
                Ok(false) => {}
                Err(err) => {
                    tracing::warn!(path = %path.display(), %err, "can't create the config from the example")
                }
            }
        }
    }
    let config_path = Config::path(config_path.as_deref());
    let (config, config_error) = Config::load(config_path.as_deref(), default_mod);
    tracing::info!(
        mod_key = ?config.mod_key,
        terminal = ?config.terminal_command(),
        launcher = ?config.launcher,
        autostart = ?config.autostart,
        bindings = config.bindings.len(),
        ?backend,
        version = version(),
        "starting pila"
    );

    if let Some(error) = missing_library("libEGL.so.1") {
        return Err(error.into());
    }
    // Its Wayland socket goes there: without it (started with sudo, or
    // outside a login session), say so rather than crash.
    if std::env::var_os("XDG_RUNTIME_DIR").is_none_or(|dir| dir.is_empty()) {
        return Err(
            "XDG_RUNTIME_DIR is not set, so Pila has nowhere for its Wayland socket: \
             start it from a login screen, or as your own user (not with sudo)"
                .into(),
        );
    }

    let display: Display<Pila> = Display::new()?;
    // What a client hasn't read yet waits for it up to a megabyte, past what
    // its socket holds, instead of 4 KiB: a client stalled for a moment while
    // a fast mouse's motions pile up keeps its connection.
    display
        .handle()
        .set_default_max_buffer_size(MAX_CLIENT_BUFFER);
    let mut state = Pila::new(&mut event_loop, display, config);
    // Before the event loop: it reads the font directories. The tools the
    // example starts get these by their command line (`Pila::spawn`).
    if state.config.tool_configs {
        let _ = state
            .tool_configs_dir
            .set(tool_configs::prepare_for_session(&state.config.colors));
    }
    state.config_path = config_path;
    state.config_error = config_error.clone();
    state.watch_config();
    // `[cursor] hide-after-inactive` counts from the start.
    state.arm_cursor_hide_timer();
    if first_run {
        state.show_shortcuts(pila::shortcuts_view::Heading::Welcome);
    }
    if let Some(err) = config_error {
        spawn::notify_after_startup(
            &state.loop_handle,
            pila::i18n::tr("Invalid config, using the defaults"),
            err,
        );
    } else if !state.config.warnings.is_empty() {
        let warnings = state.config.warnings.join("\n");
        tracing::warn!(%warnings, "config warning");
        spawn::notify_after_startup(
            &state.loop_handle,
            pila::i18n::tr("Config warning"),
            warnings,
        );
    }
    // What a Pila killed mid-save left in the state directory. Nested too:
    // only files of a process gone, a minute old, never a running Pila's.
    pila::state_file::remove_orphans();
    // Nested, a pila on the side mustn't touch the login session's file.
    if backend != BackendKind::Winit {
        state.session_management.load_and_persist();
        // Before the outputs are set up.
        state.load_saved_outputs();
    }

    ipc::init(&mut state);

    match backend {
        BackendKind::Winit => winit::init_winit(&mut event_loop, &mut state)?,
        BackendKind::Udev => udev::init_udev(&mut event_loop, &mut state)?,
        BackendKind::Headless => {
            #[expect(clippy::expect_used, reason = "the built-in default output spec")]
            let specs = headless_outputs.unwrap_or_else(|| {
                headless::parse_output_specs(headless::DEFAULT_OUTPUTS).expect("valid")
            });
            headless::init_headless(&mut state, &specs)?;
            test_control::init(&mut state)?;
            // The tests' shell that can't start, for a command that can't.
            if let Some(shell) = std::env::var_os("PILA_HEADLESS_SHELL") {
                state.shell = shell;
            }
        }
    }

    // The config's autostart (no terminal by itself: it's Mod+Return's),
    // less the example's own tools that aren't installed, then `-c`'s
    // command. With `-c`, only an autostart the user wrote runs: a file that
    // leaves it out (a greeter's, a kiosk's) or has the example's list as
    // Pila wrote it doesn't get the example's bar and idle daemon, on its
    // first run or any later one. They get the reserved X display, so they
    // can be X11 apps: the first to connect starts Xwayland.
    let autostart = if startup_command.is_some() && state.config.autostart_is_example {
        Vec::new()
    } else {
        state.autostart_installed()
    };
    if quit_with_command {
        state.quit_with = spawn::QuitWith::Waiting;
    }
    state.reserve_xwayland();
    state.start_session(autostart, startup_command);

    // Once per iteration, after any redraws (idle callbacks run last): the
    // post-frame housekeeping, then a flush, which events queued outside a
    // redraw (timers, deferred callbacks) need too.
    // An error ends the loop (the seat lost: seatd or logind gone), but
    // what follows still runs: the windows' sessions are saved.
    //
    // `--quit-with-command`'s command may have ended (or failed to start)
    // already, in `start_session`: its `stop` came before the loop, which
    // `run` forgets, so the loop doesn't run.
    let ended = if matches!(state.quit_with, spawn::QuitWith::Exited(_)) {
        Ok(())
    } else {
        event_loop.run(None, &mut state, |state| {
            state.after_frames();
            let _ = state.display_handle.flush_clients();
        })
    };
    if let Err(err) = &ended {
        tracing::error!(%err, "the event loop failed; exiting");
    }

    ipc::close(&state);
    state.report_frames();
    state.finish_sessions();
    state.stop_xwayland();
    // Leave the monitors as found: no night-light ramps for the next
    // compositor on this seat.
    if let Some(backend) = &mut state.backend {
        backend.reset_gamma();
    }
    // The last saves written before the process ends.
    pila::state_file::flush();

    ended?;
    if winit::host_lost() {
        return Err("lost the host compositor".into());
    }
    // `--quit-with-command`: the command's status.
    Ok(match state.quit_with {
        spawn::QuitWith::Exited(code) => std::process::ExitCode::from(code),
        _ => std::process::ExitCode::SUCCESS,
    })
}

#[cfg(test)]
mod tests {
    use super::{missing_library, USAGE};

    #[test]
    fn the_man_page_has_every_option_and_variable_of_the_usage() {
        let man = include_str!("../docs/pila.1").replace("\\-", "-");
        // `--flag`s and `-x`s, and the variables (all capitals, at least
        // one underscore, as PILA_MOD and XKB_DEFAULT_LAYOUT are written).
        // pila's own flags are those above the environment (below, "systemd
        // --user" is another program's).
        let options = USAGE.split("Environment").next().unwrap();
        let words = USAGE.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'));
        for word in words {
            let flag = word.starts_with('-')
                && word.len() > 1
                && !word.ends_with('-')
                && options.contains(word);
            let variable = word.contains('_')
                && word.chars().all(|c| c.is_ascii_uppercase() || c == '_')
                && !word.starts_with('_');
            if (flag || variable) && !man.contains(word) {
                panic!("docs/pila.1 doesn't mention {word} from USAGE");
            }
        }
    }

    /// The usage gives the defaults the code has: the terminals tried, in
    /// order, and the headless backend's outputs (the man page too).
    #[test]
    fn the_usage_gives_the_codes_defaults() {
        let usage = USAGE.split_whitespace().collect::<Vec<_>>().join(" ");
        let terminals = pila::config::TERMINALS.join(", ");
        assert!(usage.contains(&terminals), "USAGE doesn't list {terminals}");
        let outputs = format!("(default: {})", pila::headless::DEFAULT_OUTPUTS);
        assert!(usage.contains(&outputs), "USAGE doesn't say {outputs}");
        let man = include_str!("../docs/pila.1").replace("\\-", "-");
        assert!(man.contains(&outputs), "docs/pila.1 doesn't say {outputs}");
    }

    /// The usage names every variable Pila exports to the session bus.
    #[test]
    fn the_usage_names_what_is_exported() {
        let exported = USAGE.split("On a TTY, Pila exports").nth(1).unwrap();
        let exported = exported.split("to the D-Bus").next().unwrap();
        for name in pila::spawn::SESSION_ENV {
            assert!(exported.contains(name), "{name} isn't in USAGE's list");
        }
    }

    #[test]
    fn a_library_that_is_there_is_not_missing() {
        assert_eq!(missing_library("libc.so.6"), None);
    }

    #[test]
    fn a_missing_library_is_named_and_says_what_to_do() {
        let error = missing_library("libpila-no-such-library.so.1").expect("it's missing");
        assert!(error.contains("libpila-no-such-library.so.1"), "{error}");
        assert!(error.contains("LD_LIBRARY_PATH"), "{error}");
    }
}
