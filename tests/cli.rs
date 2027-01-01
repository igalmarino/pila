//! The command line: --version, --help, bad arguments, --check-config.

mod common;

use common::TempDir;
use std::process::Command;

fn pila(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_pila"))
        .args(args)
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("DISPLAY")
        .output()
        .expect("run pila")
}

/// A config file in a directory of its own, removed with it.
struct TempConfig {
    path: std::path::PathBuf,
    _dir: TempDir,
}

impl std::ops::Deref for TempConfig {
    type Target = std::path::Path;

    fn deref(&self) -> &std::path::Path {
        &self.path
    }
}

fn temp_config(name: &str, text: &str) -> TempConfig {
    let dir = TempDir::new(&format!("cli-{name}"));
    let path = dir.join("config.toml");
    std::fs::write(&path, text).unwrap();
    TempConfig { path, _dir: dir }
}

#[test]
fn version_and_help() {
    let out = pila(&["--version"]);
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.starts_with(&format!("pila {}", env!("CARGO_PKG_VERSION"))),
        "{text}"
    );
    let out = pila(&["-h"]);
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    for flag in [
        "--command",
        "--config",
        "--backend",
        "--headless-outputs",
        "--check-config",
        "PILA_MOD",
    ] {
        assert!(text.contains(flag), "--help doesn't mention {flag}");
    }
}

#[test]
fn bad_arguments_exit_2() {
    for args in [
        &["--bogus"][..],
        &["--backend", "nope"],
        &["--backend"],
        &["-c"],
        &["--config"],
        &["--headless-outputs", "nonsense"],
        &["--headless-outputs"],
        // It quits with `-c`'s command, so it needs one.
        &["--quit-with-command"],
    ] {
        let out = pila(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("Usage"),
            "{args:?}"
        );
    }
}

#[test]
fn check_config_accepts_a_valid_file() {
    let path = temp_config("valid", "workspaces = 3\n[keyboard]\nlayout = \"us\"\n");
    let out = pila(&["--check-config", "--config", path.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&out.stdout).contains(": OK"));
}

/// A `RUST_LOG` that doesn't read (a typo) is said, not taken for unset;
/// unset or empty, it's quiet.
#[test]
fn a_rust_log_that_doesnt_read_is_said() {
    let path = temp_config("rust-log", "workspaces = 3\n");
    let check = |rust_log: Option<&str>| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_pila"));
        command.args(["--check-config", "--config", path.to_str().unwrap()]);
        match rust_log {
            Some(value) => command.env("RUST_LOG", value),
            None => command.env_remove("RUST_LOG"),
        };
        let out = command.output().expect("run pila");
        assert_eq!(out.status.code(), Some(0));
        String::from_utf8_lossy(&out.stderr).to_string()
    };
    let stderr = check(Some("pila=debugg"));
    assert!(
        stderr.contains("RUST_LOG") && stderr.contains("pila=debugg"),
        "{stderr}"
    );
    for quiet in [None, Some(""), Some("pila=debug")] {
        let stderr = check(quiet);
        assert!(!stderr.contains("RUST_LOG"), "{quiet:?}: {stderr}");
    }
}

/// `--check-config` runs no command, so the session's own flags along with
/// it (a greeter's `--quit-with-command`) change nothing.
#[test]
fn check_config_ignores_quit_with_command() {
    let path = temp_config("quit-with", "workspaces = 3\n");
    let out = pila(&[
        "--check-config",
        "--quit-with-command",
        "--config",
        path.to_str().unwrap(),
    ]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stdout).contains(": OK"));
}

/// The Noctalia preset installed next to config.example.toml is a valid
/// config as it stands (the keymap checked too).
#[test]
fn check_config_accepts_the_noctalia_preset() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/resources/noctalia.toml");
    let out = pila(&["--check-config", "--config", path]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stdout).contains(": OK"));
}

#[test]
fn check_config_refuses_an_invalid_file_and_says_why() {
    let path = temp_config("invalid", "workspaces = 99\n");
    let out = pila(&["--check-config", "--config", path.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(1));
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains("invalid") && text.contains("workspaces"),
        "{text}"
    );
}

/// Where the mistake is, shown: the file's line, a caret under the column,
/// in the config file or in a file it includes.
#[test]
fn check_config_shows_the_line_of_a_mistake() {
    let path = temp_config("snippet", "workspaces = 3\ngaps = \"wide\"\n");
    let out = pila(&["--check-config", "--config", path.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(1));
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains("  2 | gaps = \"wide\"\n    |        ^"),
        "{text}"
    );

    let included = temp_config("snippet-included", "[colors]\nbar = 12\n");
    let path = temp_config(
        "snippet-includes",
        &format!("include = [{:?}]\n", included.to_str().unwrap()),
    );
    let out = pila(&["--check-config", "--config", path.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(1));
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("  2 | bar = 12\n    |       ^"), "{text}");
}

/// An included file is trusted as the config file is (its commands run):
/// one anyone may write in is refused, naming it; the user's own, writable
/// by the user's own group too (a umask of 002), is read.
#[test]
fn check_config_refuses_an_include_others_may_write() {
    use std::os::unix::fs::PermissionsExt;
    let included = temp_config("include-mode", "[colors]\nbar = \"#112233\"\n");
    let path = temp_config(
        "include-mode-main",
        &format!("include = [{:?}]\n", included.to_str().unwrap()),
    );
    let check = |mode: u32| {
        std::fs::set_permissions(&*included, std::fs::Permissions::from_mode(mode)).unwrap();
        pila(&["--check-config", "--config", path.to_str().unwrap()])
    };
    let out = check(0o666);
    assert_eq!(out.status.code(), Some(1), "0666 read");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains(included.to_str().unwrap()) && text.contains("others may write"),
        "{text}"
    );
    for mode in [0o644, 0o664, 0o600] {
        let out = check(mode);
        assert_eq!(
            out.status.code(),
            Some(0),
            "{mode:o} refused: {}",
            String::from_utf8_lossy(&out.stdout)
        );
    }
}

/// A FIFO named as an included file isn't waited on (reading it would
/// block until something wrote in it): only a regular file is read.
#[test]
fn check_config_refuses_an_include_that_isnt_a_file() {
    let dir = TempDir::new("cli-include-fifo");
    let fifo = dir.join("fifo.toml");
    let name = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
    // SAFETY: `name` is a valid C string.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    let path = temp_config(
        "include-fifo-main",
        &format!("include = [{:?}]\n", fifo.to_str().unwrap()),
    );
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_pila"))
        .args(["--check-config", "--config", path.to_str().unwrap()])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let started = std::time::Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if started.elapsed() > std::time::Duration::from_secs(10) {
            child.kill().unwrap();
            panic!("waiting on the FIFO");
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    assert_eq!(status.code(), Some(1));
}

/// Two `[[output]]` sections for one monitor: only the first is used, so
/// the file is valid but the second one's settings would be lost silently.
#[test]
fn check_config_warns_about_an_output_named_twice() {
    let path = temp_config(
        "output-twice",
        "[[output]]\nname = \"DP-1\"\nscale = 1.5\n[[output]]\nname = \"DP-1\"\nmode = \"2560x1440@60\"\n",
    );
    let out = pila(&["--check-config", "--config", path.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(0));
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains(": OK") && text.contains("warning") && text.contains("\"DP-1\""),
        "{text}"
    );
}

#[test]
fn check_config_refuses_a_bad_keymap() {
    let path = temp_config("keymap", "[keyboard]\nlayout = \"no-such-layout\"\n");
    let out = pila(&["--check-config", "--config", path.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(1));
}

#[test]
fn check_config_of_a_missing_file_is_fine() {
    let out = pila(&["--check-config", "--config", "/nonexistent/pila.toml"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&out.stdout).contains("no such file"));
}

#[test]
fn the_example_config_checks() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/config.example.toml");
    let out = pila(&["--check-config", "--config", path]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
}

#[test]
fn the_udev_backend_without_a_seat_fails_cleanly() {
    // In a container or CI there's no seat: an error, not a crash.
    let runtime = TempDir::new("no-seat");
    let out = Command::new(env!("CARGO_BIN_EXE_pila"))
        .args(["--backend", "udev"])
        .env("XDG_RUNTIME_DIR", &runtime)
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("DISPLAY")
        .env_remove("XDG_SEAT")
        .env("LIBSEAT_BACKEND", "noop-for-tests")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stderr.contains("panicked"), "{stderr}");
}

/// A directory of `pila-report`'s own, as a tester's home.
fn report_home(name: &str) -> TempDir {
    let dir = TempDir::new(&format!("report-{name}"));
    std::fs::create_dir_all(dir.join("state/pila")).unwrap();
    dir
}

/// Run scripts/report in `home`, with this build first on the `PATH`.
fn report(home: &std::path::Path) -> std::process::Output {
    let path = std::env::var("PATH").unwrap();
    report_on_path(home, &path, "somebody")
}

/// Run scripts/report in `home` as `user`, with this build first on `path`.
fn report_on_path(home: &std::path::Path, path: &str, user: &str) -> std::process::Output {
    report_with(home, path, user, &[])
}

/// Run scripts/report as `report_on_path` does, with `env` too.
fn report_with(
    home: &std::path::Path,
    path: &str,
    user: &str,
    env: &[(&str, &std::path::Path)],
) -> std::process::Output {
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/report");
    let bin = std::path::Path::new(env!("CARGO_BIN_EXE_pila"))
        .parent()
        .unwrap();
    let path = format!("{}:{path}", bin.display());
    Command::new(script)
        .current_dir(home)
        .env("PATH", path)
        .env("HOME", home)
        .env("USER", user)
        .env("XDG_STATE_HOME", home.join("state"))
        .env_remove("XDG_CONFIG_HOME")
        .envs(env.iter().copied())
        .output()
        .expect("run scripts/report")
}

#[test]
fn the_report_has_the_system_and_the_log_without_private_names() {
    use std::os::unix::fs::PermissionsExt;
    let home = report_home("full");
    std::fs::write(
        home.join("state/pila/pila.log"),
        format!(
            "first line\nopened {}/secret.txt for somebody\nthe last line\n",
            home.display()
        ),
    )
    .unwrap();
    let out = report(&home);
    assert!(out.status.success(), "{out:?}");

    let file = home.join("pila-report.txt");
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(
        text.contains(&format!("pila {}", env!("CARGO_PKG_VERSION"))),
        "{text}"
    );
    for section in ["## System", "## GPU", "## Monitors", "## Config", "## Log"] {
        assert!(text.contains(section), "no {section}: {text}");
    }
    assert!(text.contains("the last line"), "{text}");
    assert!(text.contains("~/secret.txt"), "{text}");
    assert!(!text.contains(&home.display().to_string()), "{text}");
    assert!(!text.contains("somebody"), "{text}");
    // The user decides what leaves their machine.
    let mode = std::fs::metadata(&file).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(said.contains("pila-report.txt"), "{said}");
    assert!(
        said.contains("before"),
        "no warning to read it first: {said}"
    );
}

/// Given a directory, the report is written in it as pila-report.txt (not
/// left there under the hidden name it's written under first).
#[test]
fn the_report_given_a_directory_is_written_in_it() {
    let home = report_home("directory");
    let out_dir = home.join("reports");
    std::fs::create_dir_all(&out_dir).unwrap();
    let bin = std::path::Path::new(env!("CARGO_BIN_EXE_pila"))
        .parent()
        .unwrap();
    let out = Command::new(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/report"))
        .arg(&out_dir)
        .current_dir(&home)
        .env(
            "PATH",
            format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()),
        )
        .env("HOME", &home)
        .env("XDG_STATE_HOME", home.join("state"))
        .env_remove("XDG_CONFIG_HOME")
        .output()
        .unwrap();
    let names: Vec<String> = std::fs::read_dir(&out_dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(names, ["pila-report.txt"], "{out:?}");
}

/// Run where the user doesn't own what's there (an archive unpacked, /tmp),
/// the report takes no `pila-tty.log` that's a link or someone else's into
/// it, and writes its file anew, private: not through a link left in its
/// place, nor keeping the mode of a file that was there.
#[test]
fn the_report_follows_no_link_in_the_directory_it_runs_in() {
    use std::os::unix::fs::PermissionsExt;
    let home = report_home("links");
    std::fs::write(home.join("state/pila/pila.log"), "the session's log\n").unwrap();
    let secret = home.join("secret");
    std::fs::write(&secret, "SECRET-LINE\n").unwrap();
    std::os::unix::fs::symlink(&secret, home.join("pila-tty.log")).unwrap();
    let elsewhere = home.join("elsewhere");
    std::fs::write(&elsewhere, "kept\n").unwrap();
    std::os::unix::fs::symlink(&elsewhere, home.join("pila-report.txt")).unwrap();
    let out = report(&home);
    assert!(out.status.success(), "{out:?}");
    let file = home.join("pila-report.txt");
    assert!(!file.is_symlink(), "written through the link");
    assert_eq!(std::fs::read_to_string(&elsewhere).unwrap(), "kept\n");
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(!text.contains("SECRET-LINE"), "{text}");
    assert!(text.contains("the session's log"), "{text}");

    // A file there before, readable by all: the report isn't.
    std::fs::remove_file(&file).unwrap();
    std::fs::write(&file, "old\n").unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    let out = report(&home);
    assert!(out.status.success(), "{out:?}");
    let mode = std::fs::metadata(&file).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn the_report_says_which_gpu_pila_uses_however_long_the_log() {
    let home = report_home("gpu");
    // More than the report takes from the end of the log.
    let mut log =
        String::from("2026-11-06T16:18:39Z INFO pila::udev: using GPU gpu=/dev/dri/card1\n");
    log.push_str(
        "2026-11-06T16:18:40Z INFO pila::udev::secondary: using another GPU for its monitors \
         path=/dev/dri/card0 render_node=/dev/dri/renderD129\n",
    );
    log.push_str(&"something else\n".repeat(1000));
    std::fs::write(home.join("state/pila/pila.log"), log).unwrap();
    let out = report(&home);
    assert!(out.status.success(), "{out:?}");
    let text = std::fs::read_to_string(home.join("pila-report.txt")).unwrap();
    assert!(text.contains("In use by Pila: /dev/dri/card1"), "{text}");
    assert!(
        text.contains("Also for its monitors: /dev/dri/card0"),
        "{text}"
    );
}

#[test]
fn the_report_names_each_gpu_and_its_driver_without_lspci() {
    use std::os::unix::fs::symlink;
    let home = report_home("gpu-names");
    // A /sys of its own: a PCI GPU with a connector beside it, and one
    // that isn't PCI.
    let sys = home.join("sys");
    let drivers = sys.join("bus/pci/drivers");
    std::fs::create_dir_all(drivers.join("amdgpu")).unwrap();
    std::fs::create_dir_all(drivers.join("simpledrm")).unwrap();
    let pci = sys.join("devices/pci0000:00/0000:03:00.0");
    std::fs::create_dir_all(&pci).unwrap();
    for (name, value) in [
        ("vendor", "0x1002"),
        ("device", "0x1638"),
        ("revision", "0xd1"),
        ("label", "Onboard IGD"),
    ] {
        std::fs::write(pci.join(name), format!("{value}\n")).unwrap();
    }
    symlink(drivers.join("amdgpu"), pci.join("driver")).unwrap();
    let platform = sys.join("devices/platform/simple-framebuffer.0");
    std::fs::create_dir_all(&platform).unwrap();
    symlink(drivers.join("simpledrm"), platform.join("driver")).unwrap();
    let drm = sys.join("class/drm");
    for (card, device) in [("card1", &pci), ("card1-DP-1", &pci), ("card0", &platform)] {
        std::fs::create_dir_all(drm.join(card)).unwrap();
        symlink(device, drm.join(card).join("device")).unwrap();
    }
    // A monitor on DP-1, and Pila drawing on card1: the monitors and the
    // GPU in use come from this /sys too, not the machine's.
    std::fs::write(drm.join("card1-DP-1/status"), "connected\n").unwrap();
    std::fs::write(drm.join("card1-DP-1/modes"), "2560x1440\n1920x1080\n").unwrap();
    std::fs::write(
        home.join("state/pila/pila.log"),
        "2026-11-06T16:18:39Z INFO pila::udev: using GPU gpu=/dev/dri/card1\n",
    )
    .unwrap();
    let ids = home.join("pci.ids");
    std::fs::write(
        &ids,
        "# comment\n\
         1000  Another vendor\n\
         \t1638  Not this one\n\
         1002  Advanced Micro Devices, Inc. [AMD/ATI]\n\
         \t1636  Renoir\n\
         \t1638  Cezanne\n\
         \t\t1002 0123  A subsystem\n\
         1003  Next vendor\n",
    )
    .unwrap();
    let path = std::env::var("PATH").unwrap();
    let gpu_lines = |ids: &std::path::Path| {
        let env = [
            ("PILA_REPORT_SYSFS", sys.as_path()),
            ("PILA_REPORT_PCI_IDS", ids),
        ];
        let out = report_with(&home, &path, "somebody", &env);
        assert!(out.status.success(), "{out:?}");
        let text = std::fs::read_to_string(home.join("pila-report.txt")).unwrap();
        assert!(
            text.contains("In use by Pila: /dev/dri/card1 (driver amdgpu)"),
            "{text}"
        );
        let monitors = text.split("## Monitors\n").nth(1).unwrap();
        assert!(
            monitors.starts_with("DP-1: preferred mode 2560x1440\n"),
            "{monitors}"
        );
        let gpu = text.split("## GPU\n").nth(1).unwrap();
        let lines: Vec<String> = gpu
            .lines()
            .take_while(|line| !line.is_empty())
            .map(str::to_string)
            .collect();
        lines
    };
    assert_eq!(
        gpu_lines(&ids),
        [
            "card0: driver simpledrm",
            "card1: Advanced Micro Devices, Inc. [AMD/ATI] Cezanne \
             (PCI 1002:1638, rev d1, \"Onboard IGD\"), driver amdgpu",
            "In use by Pila: /dev/dri/card1 (driver amdgpu)",
        ]
    );
    // Without pci.ids, the IDs alone.
    assert_eq!(
        gpu_lines(&home.join("no-pci.ids")),
        [
            "card0: driver simpledrm",
            "card1: (PCI 1002:1638, rev d1, \"Onboard IGD\"), driver amdgpu",
            "In use by Pila: /dev/dri/card1 (driver amdgpu)",
        ]
    );
}

#[test]
fn the_report_says_whether_the_tools_bindings_and_apps_need_are_installed() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    for tool in ["xdg-open", "wpctl"] {
        // Every program on the PATH but this one, whatever this machine has.
        let home = report_home(tool);
        let bin = home.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        for dir in std::env::split_paths(&std::env::var_os("PATH").unwrap()) {
            for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                if entry.file_name() != tool {
                    let _ = symlink(entry.path(), bin.join(entry.file_name()));
                }
            }
        }
        let report_text = || {
            let out = report_on_path(&home, &bin.display().to_string(), "somebody");
            assert!(out.status.success(), "{out:?}");
            std::fs::read_to_string(home.join("pila-report.txt")).unwrap()
        };
        let text = report_text();
        assert!(text.contains(&format!("{tool}: missing")), "{text}");

        let program = bin.join(tool);
        std::fs::write(&program, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let text = report_text();
        assert!(text.contains(&format!("{tool}: installed")), "{text}");
    }
}

#[test]
fn the_report_hides_a_name_but_leaves_words_that_hold_it() {
    let home = report_home("words");
    std::fs::write(
        home.join("state/pila/pila.log"),
        "Failed to unsomebodyish a thing\n\
         somebody opened it, as somebody-else and somebody.old\n\
         the end for somebody\n",
    )
    .unwrap();
    let out = report(&home);
    assert!(out.status.success(), "{out:?}");
    let text = std::fs::read_to_string(home.join("pila-report.txt")).unwrap();
    // USER is somebody: an ordinary word that holds it stays as it is, and
    // doesn't show which part of it was the name.
    assert!(text.contains("Failed to unsomebodyish a thing"), "{text}");
    assert!(
        text.contains("<user> opened it, as <user>-else and <user>.old"),
        "{text}"
    );
    assert!(text.contains("the end for <user>"), "{text}");
}

#[test]
fn the_report_leaves_system_directories_named_like_the_user() {
    let home = report_home("dev");
    std::fs::write(
        home.join("state/pila/pila.log"),
        "2026-11-06T16:18:39Z INFO pila::udev: using GPU gpu=/dev/dri/card1\n\
         opened \"/dev/input/event3\" for dev\n\
         stats from network=/proc/net/dev\n\
         mounted /run/media/dev/disk\n",
    )
    .unwrap();
    let path = std::env::var("PATH").unwrap();
    let out = report_on_path(&home, &path, "dev");
    assert!(out.status.success(), "{out:?}");
    let text = std::fs::read_to_string(home.join("pila-report.txt")).unwrap();
    // USER is dev: the kernel's and the system's directories of that name
    // aren't the user; the word after "for" and a directory named after the
    // user elsewhere are.
    assert!(text.contains("In use by Pila: /dev/dri/card1"), "{text}");
    assert!(
        text.contains("opened \"/dev/input/event3\" for <user>"),
        "{text}"
    );
    assert!(text.contains("network=/proc/net/dev"), "{text}");
    assert!(text.contains("mounted /run/media/<user>/disk"), "{text}");
}

#[test]
fn the_report_works_with_no_log() {
    let home = report_home("nolog");
    let out = report(&home);
    assert!(out.status.success(), "{out:?}");
    let text = std::fs::read_to_string(home.join("pila-report.txt")).unwrap();
    assert!(text.contains("no log found"), "{text}");
}

#[test]
fn a_missing_egl_library_is_an_error_not_a_crash() {
    // A broken library found first fails to load just like a missing one.
    let dir = TempDir::new("no-egl");
    std::fs::write(dir.join("libEGL.so.1"), "not a library").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_pila"))
        .args(["--backend", "headless"])
        .env("LD_LIBRARY_PATH", &dir)
        .env("XDG_RUNTIME_DIR", &dir)
        .env("XDG_STATE_HOME", &dir)
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("DISPLAY")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stderr.contains("panicked"), "{stderr}");
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("libEGL.so.1"), "{stderr}");
    assert!(stderr.contains("LD_LIBRARY_PATH"), "{stderr}");
}

/// A copy of scripts/check and scripts/tty, which work from where they are and
/// leave their logs there.
fn scripts_copy(name: &str) -> TempDir {
    let dir = TempDir::new(&format!("scripts-{name}"));
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    for script in ["check", "tty", "stale-build"] {
        let from = format!("{}/scripts/{script}", env!("CARGO_MANIFEST_DIR"));
        std::fs::copy(from, dir.join("scripts").join(script)).unwrap();
    }
    dir
}

/// Run a script of a `scripts_copy` through bash, which only reads it. Executing
/// a file just written fails now and then with "Text file busy": another thread
/// forking at that moment holds it open for writing until it execs.
fn copied_script(dir: &std::path::Path, script: &str) -> Command {
    let mut command = Command::new("bash");
    command.arg(dir.join("scripts").join(script));
    command
}

/// Wait until `path`, just written, can be executed (see `copied_script`).
fn wait_until_executable(path: &std::path::Path) {
    while let Err(err) = Command::new(path).output() {
        assert_eq!(
            err.kind(),
            std::io::ErrorKind::ExecutableFileBusy,
            "{}: {err}",
            path.display()
        );
        std::thread::yield_now();
    }
}

#[test]
fn scripts_check_runs_the_binary_it_is_given() {
    use std::os::unix::fs::PermissionsExt;
    let dir = scripts_copy("given");
    let fake = dir.join("fake-pila");
    let ran = dir.join("ran");
    std::fs::write(
        &fake,
        format!("#!/bin/sh\necho \"$@\" > {}\n", ran.display()),
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    wait_until_executable(&fake);
    let _ = std::fs::remove_file(&ran);
    // It finds nothing to judge afterwards: only what it started matters here.
    copied_script(&dir, "check")
        .arg("--nested")
        .env("PILA_BIN", &fake)
        .env("XDG_CONFIG_HOME", &dir)
        .output()
        .unwrap();
    let args = std::fs::read_to_string(&ran).expect("it didn't run the given binary");
    assert!(args.contains("--config"), "{args}");
}

/// scripts/tty won't start Pila from a graphical session: the check stops
/// there, rather than judge the log an earlier run left as this one's.
#[test]
fn scripts_check_judges_no_older_log_when_pila_doesnt_start() {
    let dir = scripts_copy("older-log");
    let log = dir.join("pila-tty.log");
    std::fs::write(&log, "check: done\n").unwrap();
    let touched = Command::new("touch")
        .args(["-d", "2000-01-01"])
        .arg(&log)
        .status()
        .unwrap();
    assert!(touched.success());
    let out = copied_script(&dir, "check")
        .env("PILA_BIN", env!("CARGO_BIN_EXE_pila"))
        .env("WAYLAND_DISPLAY", "wayland-none")
        .env("XDG_CONFIG_HOME", &dir)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("graphical session"), "{stderr}");
    assert!(stderr.contains("Pila didn't start"), "{stderr}");
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(!stdout.contains("== Checks"), "{stdout}");
}

/// A base config Pila refuses stops the check before it runs Pila, with
/// Pila's error for that file: Pila would run on its defaults (the example's
/// autostart among them) and the run would judge those.
#[test]
fn scripts_check_refuses_a_base_config_pila_refuses() {
    use std::os::unix::fs::PermissionsExt;
    let dir = scripts_copy("refused");
    let base = dir.join("base.toml");
    let fake = dir.join("fake-pila");
    let ran = dir.join("ran");
    // The real Pila checks configs; any other run is written down.
    std::fs::write(
        &fake,
        format!(
            "#!/bin/sh\n[ \"$1\" = --check-config ] && exec {} \"$@\"\necho \"$@\" > {}\n",
            env!("CARGO_BIN_EXE_pila"),
            ran.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    wait_until_executable(&fake);
    let run = |config: &str| {
        std::fs::write(&base, config).unwrap();
        let _ = std::fs::remove_file(&ran);
        let out = copied_script(&dir, "check")
            .args(["--nested", "base.toml"])
            .current_dir(&dir)
            .env("PILA_BIN", &fake)
            .env("XDG_CONFIG_HOME", &dir)
            .output()
            .unwrap();
        (out, ran.exists())
    };
    let (out, ran_pila) = run("gaps = 8\nno-such-key = true\n");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(!ran_pila, "it ran Pila on a config Pila refuses: {stderr}");
    assert!(stderr.contains("no-such-key"), "{stderr}");
    assert!(stderr.contains(&base.display().to_string()), "{stderr}");
    // A config it accepts runs.
    let (out, ran_pila) = run("gaps = 8\n");
    assert!(ran_pila, "{out:?}");
}

/// From a TTY in a checkout, a build older than the sources may refuse a key
/// added since: the refusal says so, as the fix is then to rebuild. A build
/// as new as the sources only gets Pila's error.
#[test]
fn scripts_check_names_a_stale_build_that_refuses_the_config() {
    use std::os::unix::fs::PermissionsExt;
    let dir = scripts_copy("stale");
    let base = dir.join("base.toml");
    std::fs::write(&base, "no-such-key = true\n").unwrap();
    let bin = dir.join("target/release/pila");
    std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("src/lib.rs"), "").unwrap();
    // The real Pila checks configs; nothing else may run.
    std::fs::write(
        &bin,
        format!(
            "#!/bin/sh\n[ \"$1\" = --check-config ] && exec {} \"$@\"\nexit 99\n",
            env!("CARGO_BIN_EXE_pila")
        ),
    )
    .unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    wait_until_executable(&bin);
    let run = |built: &str| {
        let touched = Command::new("touch")
            .args(["-d", built])
            .arg(&bin)
            .status()
            .unwrap();
        assert!(touched.success());
        let out = copied_script(&dir, "check")
            .arg("base.toml")
            .current_dir(&dir)
            .env_remove("PILA_BIN")
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("DISPLAY")
            .env("XDG_CONFIG_HOME", &dir)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        String::from_utf8_lossy(&out.stderr).into_owned()
    };
    let stderr = run("2000-01-01");
    assert!(stderr.contains("no-such-key"), "{stderr}");
    assert!(
        stderr.contains("older than the sources (e.g. src/lib.rs)"),
        "{stderr}"
    );
    let stderr = run("2100-01-01");
    assert!(stderr.contains("no-such-key"), "{stderr}");
    assert!(!stderr.contains("older than the sources"), "{stderr}");
}

/// A fake `pila` for `scripts/check`: the real one checks configs; a run
/// keeps the directory of the config it's given in `keep` (the check's own,
/// gone when it exits), with what the real `pila --check-config` makes of
/// that config and the files it includes then, in `keep/check-config.out`.
fn fake_pila_keeping_the_config(fake: &std::path::Path, keep: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    let real = env!("CARGO_BIN_EXE_pila");
    let keep = keep.display();
    std::fs::write(
        fake,
        format!(
            "#!/bin/sh\n\
             [ \"$1\" = --check-config ] && exec {real} \"$@\"\n\
             config=\n\
             while [ $# -gt 0 ]; do [ \"$1\" = --config ] && config=$2; shift; done\n\
             [ -f \"$config\" ] || {{ echo \"no --config\" > {keep}.err; exit 1; }}\n\
             rm -rf {keep}; mkdir {keep}; cp \"$(dirname \"$config\")\"/*.toml {keep}/\n\
             RUST_LOG=pila::config=info {real} --check-config --config \"$config\" \
             > {keep}/check-config.out 2>&1\n\
             echo \"exit=$?\" >> {keep}/check-config.out\n\
             echo 'check: done' >&2\n"
        ),
    )
    .unwrap();
    std::fs::set_permissions(fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    wait_until_executable(fake);
}

/// The base config's included files reach the config the check makes, in
/// the order given, whatever way `include` names them (a quoted key, any
/// kind of string, a relative path, `~/`), and without what the check
/// leaves out of the base: animations, permissions, `workspaces`,
/// `render-late`. Pila takes that config.
#[test]
fn scripts_check_keeps_the_base_configs_includes_without_what_it_leaves_out() {
    let dir = scripts_copy("includes");
    let conf = dir.join("conf");
    // A `]` in a multi-line string mustn't end the list early.
    std::fs::create_dir_all(conf.join("more]")).unwrap();
    std::fs::write(
        conf.join("colors.toml"),
        "gaps = 23\n\n[animations]\nenabled = false\n",
    )
    .unwrap();
    std::fs::write(
        conf.join("more]/keys.toml"),
        "workspaces = 9\nrender-late = false\ncorner-radius = 6\n\n[permissions]\nenforce = true\n",
    )
    .unwrap();
    std::fs::write(dir.join("home-colors.toml"), "button-layout = \"close\"\n").unwrap();
    std::fs::write(
        conf.join("base.toml"),
        "\"include\" = [\n    '''colors.toml''',  # a \"comment\" with [brackets]\n    \"\"\"\nmore]/keys.toml\"\"\",\n    \"~/home-colors.toml\", \"missing.toml\",\n]\ncorner-radius = 4\n",
    )
    .unwrap();
    let fake = dir.join("fake-pila");
    let keep = dir.join("kept");
    fake_pila_keeping_the_config(&fake, &keep);
    let out = copied_script(&dir, "check")
        .args(["--nested", "conf/base.toml"])
        .current_dir(&dir)
        .env("PILA_BIN", &fake)
        .env("HOME", &dir)
        .output()
        .unwrap();
    let checked = std::fs::read_to_string(keep.join("check-config.out"))
        .unwrap_or_else(|_| panic!("it didn't run pila: {out:?}"));
    assert!(
        checked.contains(": OK\n") && checked.contains("exit=0"),
        "{checked}"
    );
    // Each one found by Pila, in order; the missing one still named.
    let loaded: Vec<&str> = checked
        .lines()
        .filter_map(|line| {
            line.split_once("loading included config path=")
                .map(|(_, p)| p)
        })
        .collect();
    assert_eq!(loaded.len(), 3, "{checked}");
    assert!(checked.contains("missing.toml"), "{checked}");
    let config = std::fs::read_to_string(keep.join("config.toml")).unwrap();
    let copy = |n: usize| {
        let name = std::path::Path::new(loaded[n]).file_name().unwrap();
        std::fs::read_to_string(keep.join(name)).unwrap()
    };
    let (colors, keys, home) = (copy(0), copy(1), copy(2));
    assert!(colors.contains("gaps = 23"), "{colors}");
    assert!(!colors.contains("animations"), "{colors}");
    assert!(keys.contains("corner-radius = 6"), "{keys}");
    for left_out in ["workspaces", "render-late", "permissions", "enforce"] {
        assert!(!keys.contains(left_out), "{left_out} in {keys}");
    }
    assert!(home.contains("button-layout"), "{home}");
    assert!(config.contains("corner-radius = 4"), "{config}");
}

/// What the check leaves out goes however TOML spells it: dotted keys
/// (`animations.enabled`), inline tables and arrays, quoted and spaced
/// headers, in the base and in what it includes; a multi-line string that
/// holds a header-like line is kept whole.
#[test]
fn scripts_check_leaves_out_what_it_should_however_it_is_written() {
    let dir = scripts_copy("dotted");
    let conf = dir.join("conf");
    std::fs::create_dir_all(&conf).unwrap();
    std::fs::write(
        conf.join("base.toml"),
        "include = [\"more.toml\"]\n\
         animations.enabled = false\n\
         permissions . enforce = true\n\
         'render-late' = false\n\
         \"workspaces\" = 9\n\
         window-rule = [\n    { app-id = \"dotted-x\", opacity = 0.5 },\n]\n\
         gaps = 7\n\
         launcher = \"\"\"fuzzel\n[animations]\n\"\"\"\n\n\
         [[ \"layer-rule\" ]]\nnamespace = \"dotted-y\"\nopacity = 0.5\n",
    )
    .unwrap();
    std::fs::write(
        conf.join("more.toml"),
        "corner-radius = 3\n\n[ \"animations\" ]\nslowness = 0.25\n\n\
         [[ permission ]]\nexecutable = \"/usr/bin/dotted-z\"\naccess = \"allow\"\n",
    )
    .unwrap();
    let fake = dir.join("fake-pila");
    let keep = dir.join("kept");
    fake_pila_keeping_the_config(&fake, &keep);
    let out = copied_script(&dir, "check")
        .args(["--nested", "conf/base.toml"])
        .current_dir(&dir)
        .env("PILA_BIN", &fake)
        .output()
        .unwrap();
    let checked = std::fs::read_to_string(keep.join("check-config.out"))
        .unwrap_or_else(|_| panic!("it didn't run pila: {out:?}"));
    assert!(checked.contains(": OK\nexit=0"), "{checked}");
    let config = std::fs::read_to_string(keep.join("config.toml")).unwrap();
    let copy = std::fs::read_to_string(keep.join("include-1.toml")).unwrap();
    let all = format!("{config}\n{copy}");
    for left_out in [
        "dotted-x",
        "dotted-y",
        "dotted-z",
        "enabled = false",
        "enforce",
        "slowness",
        "render-late",
        "= 9",
    ] {
        assert!(!all.contains(left_out), "{left_out} in:\n{all}");
    }
    assert!(config.contains("gaps = 7"), "{config}");
    assert!(
        config.contains("launcher = \"\"\"fuzzel\n[animations]\n\"\"\""),
        "{config}"
    );
    assert!(copy.contains("corner-radius = 3"), "{copy}");
}

/// Paths given relative to where it's run from: the base config and a log
/// to judge are found there, though the checkout's run works from its root.
#[test]
fn scripts_check_takes_paths_relative_to_where_it_is_run() {
    use std::os::unix::fs::PermissionsExt;
    let dir = scripts_copy("relative");
    let elsewhere = dir.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::write(elsewhere.join("base.toml"), "gaps = 31\n").unwrap();
    let fake = dir.join("fake-pila");
    let ran = dir.join("ran");
    // `--config FILE -c ...`: the config it's given, written down (and any
    // config valid to `--check-config`).
    std::fs::write(
        &fake,
        format!(
            "#!/bin/sh\n[ \"$1\" = --check-config ] && exit 0\ncat \"$2\" > {}\n",
            ran.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    wait_until_executable(&fake);
    copied_script(&dir, "check")
        .args(["--nested", "base.toml"])
        .current_dir(&elsewhere)
        .env("PILA_BIN", &fake)
        .output()
        .unwrap();
    let config = std::fs::read_to_string(&ran).expect("it didn't run pila");
    assert!(config.contains("gaps = 31"), "{config}");

    std::fs::write(
        elsewhere.join("run.log"),
        "INFO pila: starting pila backend=Udev\n\
         INFO pila::udev::outputs: monitor name=\"eDP-1\" make=\"AUO\" model=\"X\"\n\
         check: done\n",
    )
    .unwrap();
    let out = copied_script(&dir, "check")
        .args(["--judge", "run.log"])
        .current_dir(&elsewhere)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("PASS  monitors were identified (1)"),
        "{stdout}"
    );
    // A log that isn't there is said so.
    let out = copied_script(&dir, "check")
        .args(["--judge", "missing.log"])
        .current_dir(&elsewhere)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("missing.log"),
        "{out:?}"
    );

    // scripts/tty too (scripts/layer-namespaces passes its config on).
    for file in [
        "resources/xdg/xdg-desktop-portal/pila-portals.conf",
        "resources/portals/pila.portal",
    ] {
        std::fs::create_dir_all(dir.join(file).parent().unwrap()).unwrap();
        std::fs::copy(
            format!("{}/{file}", env!("CARGO_MANIFEST_DIR")),
            dir.join(file),
        )
        .unwrap();
    }
    std::fs::write(
        &fake,
        format!("#!/bin/sh\necho \"$@\" > {}\n", ran.display()),
    )
    .unwrap();
    wait_until_executable(&fake);
    let out = copied_script(&dir, "tty")
        .arg("base.toml")
        .current_dir(&elsewhere)
        .env("PILA_BIN", &fake)
        .env("XDG_RUNTIME_DIR", &dir)
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("DISPLAY")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let args = std::fs::read_to_string(&ran).unwrap();
    assert!(
        args.contains(&format!(
            "--config {}",
            elsewhere.join("base.toml").display()
        )),
        "{args}"
    );
}

#[test]
fn scripts_check_and_tty_say_when_the_given_binary_is_missing() {
    let dir = scripts_copy("missing");
    for args in [&["check", "--nested"][..], &["tty"][..]] {
        let out = copied_script(&dir, args[0])
            .args(&args[1..])
            .env("PILA_BIN", "/no/such/pila")
            .env("XDG_CONFIG_HOME", &dir)
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("DISPLAY")
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{args:?}: {stderr}");
        assert!(stderr.contains("/no/such/pila"), "{args:?}: {stderr}");
    }
}

/// scripts/tty points xdg-desktop-portal at a directory with Pila's own
/// backend and the portals' config, which the Pila it runs finds.
#[test]
fn scripts_tty_points_the_portal_to_pilas_backend() {
    use std::os::unix::fs::PermissionsExt;
    let dir = scripts_copy("portals");
    for file in [
        "resources/xdg/xdg-desktop-portal/pila-portals.conf",
        "resources/portals/pila.portal",
    ] {
        std::fs::create_dir_all(dir.join(file).parent().unwrap()).unwrap();
        std::fs::copy(
            format!("{}/{file}", env!("CARGO_MANIFEST_DIR")),
            dir.join(file),
        )
        .unwrap();
    }
    let fake = dir.join("fake-pila");
    std::fs::write(
        &fake,
        "#!/bin/sh\nls \"$XDG_DESKTOP_PORTAL_DIR\" > \"$XDG_RUNTIME_DIR/portals\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    wait_until_executable(&fake);
    let config = dir.join("config");
    let out = copied_script(&dir, "tty")
        .env("PILA_BIN", &fake)
        .env("XDG_CONFIG_HOME", &config)
        .env("XDG_RUNTIME_DIR", &dir)
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("DISPLAY")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let portals = std::fs::read_to_string(dir.join("portals")).unwrap();
    assert!(
        portals.lines().any(|l| l == "pila.portal")
            && portals.lines().any(|l| l == "pila-portals.conf"),
        "the portals' directory: {portals}"
    );
    // xdg-desktop-portal-wlr's settings are no longer made.
    assert!(!config.join("xdg-desktop-portal-wlr").exists());

    // A directory of an earlier run it can't write into (one run with sudo
    // left it root's) doesn't stop it.
    let stale = dir.join("pila-tty-portals");
    let _ = std::fs::remove_dir_all(&stale);
    std::fs::create_dir_all(&stale).unwrap();
    std::fs::write(stale.join("pila.portal"), "old").unwrap();
    std::fs::set_permissions(&stale, std::fs::Permissions::from_mode(0o500)).unwrap();
    let _ = std::fs::remove_file(dir.join("portals"));
    let out = copied_script(&dir, "tty")
        .env("PILA_BIN", &fake)
        .env("XDG_CONFIG_HOME", &config)
        .env("XDG_RUNTIME_DIR", &dir)
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("DISPLAY")
        .output()
        .unwrap();
    // As root (CI) the script could remove it, as it does what's its own.
    let _ = std::fs::set_permissions(&stale, std::fs::Permissions::from_mode(0o700));
    assert!(out.status.success(), "{out:?}");
    let portals = std::fs::read_to_string(dir.join("portals")).unwrap();
    assert!(portals.lines().any(|l| l == "pila.portal"), "{portals}");

    // With Pila installed, its pila.portal (read-only, root's) is among the
    // system's: the checkout's is used, and the installed one left alone.
    let installed = dir.join("share/xdg-desktop-portal/portals");
    std::fs::create_dir_all(&installed).unwrap();
    std::fs::write(installed.join("pila.portal"), "installed").unwrap();
    std::fs::write(installed.join("gtk.portal"), "gtk").unwrap();
    std::fs::set_permissions(
        installed.join("pila.portal"),
        std::fs::Permissions::from_mode(0o444),
    )
    .unwrap();
    let report = dir.join("fake-pila-report");
    std::fs::write(
        &report,
        "#!/bin/sh\ncat \"$XDG_DESKTOP_PORTAL_DIR/pila.portal\" > \"$XDG_RUNTIME_DIR/ours\"\nls \"$XDG_DESKTOP_PORTAL_DIR\" > \"$XDG_RUNTIME_DIR/portals\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&report, std::fs::Permissions::from_mode(0o755)).unwrap();
    wait_until_executable(&report);
    let out = copied_script(&dir, "tty")
        .env("PILA_BIN", &report)
        .env("XDG_CONFIG_HOME", &config)
        .env("XDG_RUNTIME_DIR", &dir)
        .env("XDG_DATA_DIRS", dir.join("share"))
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("DISPLAY")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let ours = std::fs::read_to_string(dir.join("ours")).unwrap();
    assert!(
        ours.contains("org.freedesktop.impl.portal.desktop.pila"),
        "{ours}"
    );
    assert_eq!(
        std::fs::read_to_string(installed.join("pila.portal")).unwrap(),
        "installed"
    );
    let portals = std::fs::read_to_string(dir.join("portals")).unwrap();
    assert!(portals.lines().any(|l| l == "gtk.portal"), "{portals}");
}

/// scripts/tty's portals directory is its own run's: another run's, on
/// another VT, stays; a run that's gone (killed) has its removed, and a run
/// removes its own as it ends.
#[test]
fn scripts_tty_leaves_another_runs_portal_directory_alone() {
    use std::os::unix::fs::PermissionsExt;
    let dir = scripts_copy("portals-runs");
    for file in [
        "resources/xdg/xdg-desktop-portal/pila-portals.conf",
        "resources/portals/pila.portal",
    ] {
        std::fs::create_dir_all(dir.join(file).parent().unwrap()).unwrap();
        std::fs::copy(
            format!("{}/{file}", env!("CARGO_MANIFEST_DIR")),
            dir.join(file),
        )
        .unwrap();
    }
    let fake = dir.join("fake-pila");
    std::fs::write(
        &fake,
        "#!/bin/sh\nprintf %s \"$XDG_DESKTOP_PORTAL_DIR\" > \"$XDG_RUNTIME_DIR/its-dir\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    wait_until_executable(&fake);
    let live = dir.join("pila-tty-portals.live");
    std::fs::create_dir_all(&live).unwrap();
    std::fs::write(live.join("pid"), format!("{}\n", std::process::id())).unwrap();
    let dead = dir.join("pila-tty-portals.dead");
    std::fs::create_dir_all(&dead).unwrap();
    // Above any pid_max.
    std::fs::write(dead.join("pid"), "999999999\n").unwrap();
    let out = copied_script(&dir, "tty")
        .env("PILA_BIN", &fake)
        .env("XDG_CONFIG_HOME", dir.join("config"))
        .env("XDG_RUNTIME_DIR", &dir)
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("DISPLAY")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(
        live.join("pid").exists(),
        "another run's directory was removed"
    );
    assert!(!dead.exists(), "a gone run's directory was left");
    let its = std::fs::read_to_string(dir.join("its-dir")).unwrap();
    assert!(its.contains("pila-tty-portals."), "{its}");
    assert!(
        !std::path::Path::new(&its).exists(),
        "its own was left: {its}"
    );
}

#[test]
fn scripts_check_refuses_an_option_it_doesnt_know() {
    let dir = scripts_copy("option");
    let out = copied_script(&dir, "check")
        .args(["--nested", "--no-such-option"])
        .env("XDG_CONFIG_HOME", &dir)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(stderr.contains("--no-such-option"), "{stderr}");
    assert!(stderr.contains("usage"), "{stderr}");
}

#[test]
fn scripts_check_refuses_a_build_older_than_the_sources() {
    use std::os::unix::fs::PermissionsExt;
    let dir = scripts_copy("stale");
    let release = dir.join("target/release");
    std::fs::create_dir_all(&release).unwrap();
    let bin = release.join("pila");
    let ran = dir.join("ran");
    std::fs::write(&bin, format!("#!/bin/sh\ntouch {}\n", ran.display())).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    // Newer than the build, whatever the clock's granularity.
    std::thread::sleep(std::time::Duration::from_millis(50));
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("src/main.rs"), "").unwrap();
    let out = copied_script(&dir, "check")
        .arg("--nested")
        .env_remove("PILA_BIN")
        .env("XDG_CONFIG_HOME", &dir)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{stderr}");
    assert!(stderr.contains("older than the sources"), "{stderr}");
    assert!(!ran.exists(), "it ran the old build");
}

#[test]
fn scripts_check_finds_the_monitors_in_a_bare_metal_log() {
    // As the log says it, from where the code logs it: moving that code once
    // made every bare-metal run fail this check.
    let source = concat!(env!("CARGO_MANIFEST_DIR"), "/src/udev/outputs.rs");
    let code = std::fs::read_to_string(source).unwrap();
    assert!(
        code.contains("\"monitor\""),
        "it's not logged there anymore"
    );
    let dir = scripts_copy("monitors");
    let log = dir.join("bare-metal.log");
    std::fs::write(
        &log,
        "INFO pila: starting pila backend=Udev\n\
         INFO pila::udev::outputs: monitor name=\"eDP-1\" make=\"AUO\" model=\"B140HTN02.4\"\n\
         check: done\n",
    )
    .unwrap();
    let out = copied_script(&dir, "check")
        .arg("--judge")
        .arg(&log)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("PASS  monitors were identified (1)"),
        "{stdout}"
    );
}

#[test]
fn scripts_check_gives_a_verdict_on_a_log_that_stops_early() {
    // pila crashed before the scenarios began: it says so, not nothing.
    let dir = scripts_copy("early");
    let log = dir.join("early.log");
    std::fs::write(&log, "INFO pila: starting pila backend=Winit\n").unwrap();
    let out = copied_script(&dir, "check")
        .arg("--judge")
        .arg(&log)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("FAIL  the scenarios finished"), "{stdout}");
    assert!(stdout.contains("Some checks failed"), "{stdout}");
    assert_eq!(out.status.code(), Some(1), "{stdout}");
    // Where to send it, failed or passed, with the checkout's report script.
    assert!(
        stdout.contains("issues/new?template=test_report.yml"),
        "{stdout}"
    );
    assert!(stdout.contains("`scripts/report`"), "{stdout}");
}

/// Frame statistics with no CPU times (an older log's, or a broken line)
/// don't pass the CPU budget: there's nothing to say it was kept. And the
/// times are compared as numbers whatever the locale's decimal sign.
#[test]
fn scripts_check_judges_the_cpu_budget_only_on_times_it_has() {
    let dir = scripts_copy("no-cpu");
    let log = dir.join("no-cpu.log");
    std::fs::write(
        &log,
        "INFO pila::frames: frames output=eDP-1 frames=60 missed=0\ncheck: done\n",
    )
    .unwrap();
    let out = copied_script(&dir, "check")
        .arg("--judge")
        .arg(&log)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("FAIL  CPU per frame on average within 4 ms"),
        "{stdout}"
    );
}

/// Drawn by the CPU (Mesa's software rendering, as in a container), frame
/// times say nothing of Pila's own work: reported, not judged. On a GPU the
/// same times fail.
#[test]
fn scripts_check_judges_no_frame_times_of_software_rendering() {
    let dir = scripts_copy("software");
    let judge = |renderer: &str| {
        let log = dir.join("run.log");
        std::fs::write(
            &log,
            format!(
                "INFO smithay::backend::renderer::gles: GL Renderer: \"{renderer}\"\n\
                 DEBUG pila::frames: frames output=\"winit\" frames=60 cpu_avg_ms=17.5 cpu_max_ms=30.0 missed=3 late=0\n\
                 DEBUG pila::frames: captures secs=5.0 passes=10 cpu_avg_ms=9.5 cpu_max_ms=12.0\n\
                 check: done\n"
            ),
        )
        .unwrap();
        let out = copied_script(&dir, "check")
            .arg("--judge")
            .arg(&log)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let budgets = [
        "no refresh missed",
        "CPU per frame on average within 4 ms",
        "captures' CPU per frame on average within 4 ms",
    ];
    let software = judge("llvmpipe (LLVM 20.1.2, 256 bits)");
    let gpu = judge("AMD Radeon Graphics (radeonsi, renoir, ACO)");
    for budget in budgets {
        assert!(!software.contains(budget), "{budget}:\n{software}");
        assert!(gpu.contains(&format!("FAIL  {budget}")), "{budget}:\n{gpu}");
    }
    // Its numbers are still there to read.
    for number in ["software rendering", "3 missed", "17.5 ms", "9.50 ms"] {
        assert!(software.contains(number), "{number}:\n{software}");
    }
}

/// Waybar 0.9 (Ubuntu 24.04's) quits without a session bus: where the session
/// has none, the layer rule's scenario gives it one. When it quits all the
/// same, the verdict says so, with its last words, not only that Pila's log
/// lacks its surfaces.
#[test]
fn scripts_check_gives_waybar_a_session_bus_and_says_when_it_quits() {
    use std::os::unix::fs::PermissionsExt;
    let dir = scripts_copy("waybar");
    // The programs the scenarios find: these alone, not the system's
    // terminals and tools, and no waiting between steps.
    let tools = dir.join("tools");
    std::fs::create_dir_all(&tools).unwrap();
    let script = |path: &std::path::Path, text: &str| {
        std::fs::write(path, format!("#!/bin/sh\n{text}")).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        wait_until_executable(path);
    };
    let path = std::env::var("PATH").unwrap_or_default();
    let real = |tool: &str| {
        std::env::split_paths(&path)
            .map(|d| d.join(tool))
            .find(|p| p.is_file())
            .unwrap_or_else(|| panic!("no {tool}"))
    };
    for tool in [
        "awk", "basename", "bash", "cat", "dirname", "mktemp", "readlink", "tail", "timeout",
    ] {
        std::os::unix::fs::symlink(real(tool), tools.join(tool)).unwrap();
    }
    script(&tools.join("sleep"), "exit 0\n");
    // What it makes goes with this test's directory (`TMPDIR`).
    script(&tools.join("rm"), "exit 0\n");
    script(
        &tools.join("dbus-run-session"),
        "[ \"$1\" = -- ] && shift\nDBUS_SESSION_BUS_ADDRESS=unix:path=/stub exec \"$@\"\n",
    );
    // Runs what `-c` gives, its output in the log. Named `pila`: the scenarios
    // end by quitting the nearest `pila` above them, which must be this one,
    // never a session the tests run in.
    let fake = dir.join("pila");
    script(
        &fake,
        &format!(
            "[ \"$1\" = --config ] || exit 0\n\
             read -r name </proc/$$/comm; [ \"$name\" = pila ] || exit 1\n\
             while [ \"$1\" != -c ]; do shift; done\n\
             TMPDIR={} PATH={} /bin/sh -c \"$2\" >&2\n",
            dir.display(),
            tools.display()
        ),
    );
    let run = |waybar: &str| {
        script(&tools.join("waybar"), waybar);
        let out = copied_script(&dir, "check")
            .arg("--nested")
            .env("PILA_BIN", &fake)
            .env("XDG_CONFIG_HOME", &dir)
            .env("XDG_RUNTIME_DIR", &dir)
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .output()
            .unwrap();
        let log = std::fs::read_to_string(dir.join("pila-check.log")).unwrap();
        assert!(log.contains("check: layer-rule end"), "{log}");
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let bus = dir.join("bus-address");
    let stdout = run(&format!(
        "[ $# -gt 0 ] || exit 0\necho \"$DBUS_SESSION_BUS_ADDRESS\" > {}\nexec {} 60\n",
        bus.display(),
        real("sleep").display()
    ));
    let address = std::fs::read_to_string(&bus).expect("waybar didn't run");
    assert_eq!(address.trim(), "unix:path=/stub", "{stdout}");
    assert!(!stdout.contains("waybar quit"), "{stdout}");

    let stdout = run("echo starting; echo 'no such module' >&2; exit 1\n");
    assert!(
        stdout.contains("waybar quit by itself: no such module"),
        "{stdout}"
    );
    assert!(
        stdout.contains("FAIL  waybar's surfaces match the waybar rule"),
        "{stdout}"
    );
}

/// The memory scenario's samples: what grows in both halves of the cycles
/// fails (a leak), what grows once and stays doesn't (a cache warming), and
/// GPU memory a run couldn't read is said, not judged.
#[test]
fn scripts_check_finds_memory_that_grows_cycle_after_cycle() {
    let dir = scripts_copy("memory");
    let judge = |name: &str, samples: [&str; 3]| {
        let log = dir.join(name);
        let mut text = String::from("check: memory begin\n");
        for (cycle, sample) in [3, 8, 13].into_iter().zip(samples) {
            text.push_str(&format!("check: memory sample cycle={cycle} {sample}\n"));
        }
        text.push_str("check: memory end\ncheck: done\n");
        std::fs::write(&log, text).unwrap();
        let out = copied_script(&dir, "check")
            .arg("--judge")
            .arg(&log)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };

    let leaking = judge(
        "leaking.log",
        [
            "rss_kb=100000 fds=40 gpu_kb=200000",
            "rss_kb=140000 fds=45 gpu_kb=260000",
            "rss_kb=180000 fds=50 gpu_kb=320000",
        ],
    );
    assert!(
        leaking.contains("FAIL  Pila's open files don't grow cycle after cycle (40 45 50)"),
        "{leaking}"
    );
    assert!(
        leaking
            .contains("FAIL  Pila's GPU memory doesn't grow cycle after cycle (195, 254, 312 MiB)"),
        "{leaking}"
    );
    assert!(
        leaking.contains("INFO  Pila's anonymous memory over the cycles: 98, 137, 176 MiB"),
        "{leaking}"
    );

    // A cache filled in the first half, then nothing more; an fd open at one
    // sample, gone at the next.
    let warming = judge(
        "warming.log",
        [
            "rss_kb=100000 fds=40 gpu_kb=200000",
            "rss_kb=140000 fds=41 gpu_kb=260000",
            "rss_kb=141000 fds=40 gpu_kb=262000",
        ],
    );
    assert!(
        warming.contains("PASS  Pila's open files don't grow cycle after cycle (40 41 40)"),
        "{warming}"
    );
    assert!(
        warming.contains("PASS  Pila's GPU memory doesn't grow cycle after cycle"),
        "{warming}"
    );

    let software = judge(
        "software.log",
        ["rss_kb=1 fds=40", "rss_kb=1 fds=40", "rss_kb=1 fds=40"],
    );
    assert!(
        software.contains("INFO  GPU memory not measured"),
        "{software}"
    );
    assert!(!software.contains("GPU memory doesn't grow"), "{software}");

    // A scenario cut short says so.
    let log = dir.join("short.log");
    std::fs::write(
        &log,
        "check: memory begin\ncheck: memory sample cycle=3 rss_kb=1 fds=40\ncheck: done\n",
    )
    .unwrap();
    let out = copied_script(&dir, "check")
        .arg("--judge")
        .arg(&log)
        .output()
        .unwrap();
    let short = String::from_utf8_lossy(&out.stdout);
    assert!(
        short.contains("FAIL  memory was sampled three times"),
        "{short}"
    );
}

/// scripts/check installed as `pila-check` with its helpers, laid out under
/// `root` as scripts/install (and the packages made from it) lays them out with
/// `PREFIX=/usr`, next to a fake `pila` that writes its arguments to `ran` and
/// a scenario's last line to its log. The built binary is left out: CI runs
/// the tests before the release build. Returns `root`.
fn installed_check(name: &str) -> TempDir {
    use std::os::unix::fs::PermissionsExt;
    let root = TempDir::new(&format!("installed-{name}"));
    let out = Command::new("bash")
        .arg("-c")
        .arg(
            r#"set -e; source scripts/install-paths
            for entry in "${install_files[@]}"; do
                IFS=: read -r source target mode <<<"$entry"
                [[ "$source" = *target/release/* ]] && continue
                install -D -m "$mode" "$source" "$DESTDIR$target"
            done"#,
        )
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .env("DESTDIR", &root)
        .env("PREFIX", "/usr")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let fake = root.join("usr/bin/pila");
    std::fs::write(
        &fake,
        format!(
            "#!/bin/sh\necho \"$@\" > {}\necho 'check: done' >&2\n",
            root.join("ran").display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    wait_until_executable(&fake);
    // That ran it once.
    let _ = std::fs::remove_file(root.join("ran"));
    std::fs::create_dir_all(root.join("home/state")).unwrap();
    std::fs::create_dir_all(root.join("elsewhere")).unwrap();
    root
}

/// Run the `pila-check` of an `installed_check` from `root/elsewhere`, as a
/// tester whose home is `root/home` (through bash: see `copied_script`).
fn run_installed_check(root: &std::path::Path, args: &[&str]) -> std::process::Output {
    Command::new("bash")
        .arg(root.join("usr/bin/pila-check"))
        .args(args)
        .current_dir(root.join("elsewhere"))
        .env("HOME", root.join("home"))
        .env("XDG_STATE_HOME", root.join("home/state"))
        .env("XDG_CONFIG_HOME", root.join("home"))
        .env_remove("PILA_BIN")
        .output()
        .unwrap()
}

#[test]
fn pila_check_runs_from_its_install_with_the_pila_next_to_it() {
    let root = installed_check("run");
    for helper in [
        "toplevel-action",
        "workspace-action",
        "capture-stream",
        "wayland_wire.py",
    ] {
        let path = root.join("usr/share/pila/check").join(helper);
        assert!(path.is_file(), "{} isn't installed", path.display());
    }
    let out = run_installed_check(&root, &["--nested"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let args = std::fs::read_to_string(root.join("ran"))
        .unwrap_or_else(|_| panic!("it didn't run the pila next to it: {stdout}{stderr}"));
    assert!(args.contains("--config"), "{args}");
    // The scenarios are its own, run by the installed script.
    let workload = format!("'{}' --workload", root.join("usr/bin/pila-check").display());
    assert!(args.contains(&workload), "{args}");
    // The log goes with Pila's own logs, not where it was run from (a
    // tester's home, or anywhere else).
    let log = root.join("home/state/pila/pila-check.log");
    let text = std::fs::read_to_string(&log).expect("no log in the state directory");
    assert!(text.contains("check: done"), "{text}");
    assert!(stdout.contains(&log.display().to_string()), "{stdout}");
    let left: Vec<_> = std::fs::read_dir(root.join("elsewhere")).unwrap().collect();
    assert!(left.is_empty(), "it left files where it was run: {left:?}");
}

/// Run an `installed_check` from a TTY (no option, or `--vrr`), no graphical
/// session around; `dbus-run-session` (Pila's own D-Bus session there) just
/// runs what it's given, as a system without D-Bus has none.
fn run_installed_check_on_a_tty(
    root: &std::path::Path,
    args: &[&str],
    config_home: &str,
) -> std::process::Output {
    use std::os::unix::fs::PermissionsExt;
    let bin = root.join("stub-bin");
    std::fs::create_dir_all(&bin).unwrap();
    let dbus = bin.join("dbus-run-session");
    std::fs::write(&dbus, "#!/bin/sh\n[ \"$1\" = -- ] && shift\nexec \"$@\"\n").unwrap();
    std::fs::set_permissions(&dbus, std::fs::Permissions::from_mode(0o755)).unwrap();
    wait_until_executable(&dbus);
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    Command::new("bash")
        .arg(root.join("usr/bin/pila-check"))
        .args(args)
        .current_dir(root.join("elsewhere"))
        .env("HOME", root.join("home"))
        .env("XDG_STATE_HOME", root.join("home/state"))
        .env("XDG_CONFIG_HOME", config_home)
        .env("PATH", path)
        .env_remove("PILA_BIN")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("DISPLAY")
        .output()
        .unwrap()
}

/// With `--vrr`, monitors set in an included file ask for adaptive sync too,
/// and keep their settings: the check's own `[[output]]` sections would
/// otherwise replace that file's whole list. However the header is spelled
/// (spaced, quoted), in the included file or the main one, and never a line
/// inside a value that only looks like one.
#[test]
fn pila_check_vrr_keeps_the_monitors_of_an_included_file() {
    let launcher = "launcher = \"\"\"fuzzel\n[[output]]\n\"\"\"\n";
    for (n, header, in_main) in [
        (1, "[[output]]", false),
        (2, "[[ output ]]", false),
        (3, "[[ \"output\" ]]", false),
        (4, "[[ output ]]", true),
    ] {
        let root = installed_check(&format!("vrr-includes-{n}"));
        let keep = root.join("kept");
        fake_pila_keeping_the_config(&root.join("usr/bin/pila"), &keep);
        let conf = root.join("home/pila");
        std::fs::create_dir_all(&conf).unwrap();
        let monitors = format!("{launcher}{header}\nname = \"PILA-TEST-1\"\nscale = 1.5\n");
        let (main, included) = if in_main {
            (format!("gaps = 5\n{monitors}"), String::new())
        } else {
            ("include = [\"monitors.toml\"]\ngaps = 5\n".into(), monitors)
        };
        std::fs::write(conf.join("config.toml"), main).unwrap();
        std::fs::write(conf.join("monitors.toml"), included).unwrap();
        let home = root.join("home").display().to_string();
        let out = run_installed_check_on_a_tty(&root, &["--vrr"], &home);
        let config = std::fs::read_to_string(keep.join("config.toml"))
            .unwrap_or_else(|_| panic!("{header}: it didn't run pila: {out:?}"));
        assert!(
            config.contains(&format!(
                "{header}\nadaptive-sync = true\nname = \"PILA-TEST-1\"\nscale = 1.5"
            )),
            "{header}, in the main file: {in_main}:\n{config}"
        );
        // Once, in the made config and its included copies: moved, not
        // copied; and the string holding a line like the header is as it
        // was. (A connected monitor gets an [[output]] of the check's own,
        // as a CI runner's virtual one does.)
        let mut all = String::new();
        for entry in std::fs::read_dir(&keep).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|e| e == "toml") {
                all += &std::fs::read_to_string(path).unwrap();
            }
        }
        assert_eq!(all.matches("PILA-TEST-1").count(), 1, "{header}:\n{all}");
        assert_eq!(all.matches(launcher).count(), 1, "{header}:\n{all}");
        let checked = std::fs::read_to_string(keep.join("check-config.out")).unwrap();
        assert!(
            checked.contains(": OK\nexit=0"),
            "{header}: no warning: {checked}"
        );
    }
}

/// A relative `XDG_CONFIG_HOME` is ignored, as Pila ignores it: the base is
/// `~/.config/pila/config.toml`, not one under wherever the check runs from.
#[test]
fn pila_check_ignores_a_relative_config_home() {
    let root = installed_check("relative-config-home");
    let keep = root.join("kept");
    fake_pila_keeping_the_config(&root.join("usr/bin/pila"), &keep);
    for (dir, gaps) in [
        ("home/.config/pila", 31),
        ("elsewhere/.config/pila", 77),
        ("usr/.config/pila", 78),
    ] {
        std::fs::create_dir_all(root.join(dir)).unwrap();
        std::fs::write(
            root.join(dir).join("config.toml"),
            format!("gaps = {gaps}\n"),
        )
        .unwrap();
    }
    let out = run_installed_check_on_a_tty(&root, &[], ".config");
    let config = std::fs::read_to_string(keep.join("config.toml"))
        .unwrap_or_else(|_| panic!("it didn't run pila: {out:?}"));
    assert!(config.contains("gaps = 31"), "{config}");
}

#[test]
fn pila_check_judges_a_log_says_how_to_use_it_and_needs_its_helpers() {
    let root = installed_check("judge");
    std::fs::write(
        root.join("elsewhere/early.log"),
        "INFO pila: starting pila backend=Winit\n",
    )
    .unwrap();
    // A log named from where it's run.
    let out = run_installed_check(&root, &["--judge", "early.log"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("FAIL  the scenarios finished"), "{stdout}");
    assert_eq!(out.status.code(), Some(1), "{stdout}");
    // Installed, the report command is the installed one.
    assert!(
        stdout.contains("issues/new?template=test_report.yml"),
        "{stdout}"
    );
    assert!(stdout.contains("`pila-report`"), "{stdout}");

    let out = run_installed_check(&root, &["--help"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{out:?}");
    assert!(stdout.contains("usage: pila-check"), "{stdout}");
    assert!(stdout.contains("--nested"), "{stdout}");

    std::fs::remove_dir_all(root.join("usr/share/pila/check")).unwrap();
    let out = run_installed_check(&root, &["--nested"]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{stderr}");
    assert!(stderr.contains("share/pila/check"), "{stderr}");
    assert!(
        !root.join("ran").exists(),
        "it ran pila without its helpers"
    );
}

/// Where a `session_copy` logs, in its directory.
const SESSION_LOG: &str = "state/pila/pila.log";

/// A copy of `pila-session` next to a fake pila running `body`, with no real
/// system log: (the session script, its directory, logging to `SESSION_LOG`).
fn session_copy(name: &str, body: &str) -> (Command, TempDir) {
    let dir = TempDir::new(&format!("session-{name}"));
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let script = dir.join("pila-session");
    std::fs::copy(
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/resources/session/pila-session"
        ),
        &script,
    )
    .unwrap();
    for (path, text) in [
        // Only the session's run does anything: see `wait_until_executable`.
        (
            dir.join("pila"),
            format!("#!/bin/sh\n[ \"$1\" = --backend ] || exit 0\n{body}\n"),
        ),
        (
            bin.join("systemd-cat"),
            "#!/bin/sh\nexec cat >/dev/null\n".to_string(),
        ),
        // No user manager, unless a test says otherwise (`systemd_stub`).
        (bin.join("systemctl"), "#!/bin/sh\nexit 1\n".to_string()),
        (
            bin.join("dbus-update-activation-environment"),
            "#!/bin/sh\nexit 0\n".to_string(),
        ),
    ] {
        write_executable(&path, &text);
    }
    let mut command = Command::new("bash");
    command
        .arg(&script)
        .env(
            "PATH",
            format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()),
        )
        .env("XDG_STATE_HOME", dir.join("state"))
        .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    (command, dir)
}

fn write_executable(path: &std::path::Path, text: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    wait_until_executable(path);
}

/// A `systemctl` for `session_copy`'s session (in `dir`) with a user manager
/// that has `pila.service`, running (`active`) or not: it writes each call's
/// arguments to `dir/systemctl`, and its `--wait start` runs `start` (the
/// service's life).
fn systemd_stub(dir: &std::path::Path, active: bool, start: &str) {
    let calls = dir.join("systemctl");
    write_executable(
        &dir.join("bin/systemctl"),
        &format!(
            // No arguments: `wait_until_executable`'s run.
            "#!/bin/sh\n\
             [ $# -gt 0 ] || exit 0\n\
             echo \"$*\" >> '{calls}'\n\
             case \"$*\" in\n\
             *is-active*) exit {active} ;;\n\
             *--wait\\ start*) {start} ;;\n\
             esac\n\
             exit 0\n",
            calls = calls.display(),
            active = if active { 0 } else { 1 },
        ),
    );
}

/// Wait for `text` in the session log; whether it came in time.
fn session_log_has(log: &std::path::Path, text: &str, timeout: std::time::Duration) -> bool {
    let started = std::time::Instant::now();
    while started.elapsed() < timeout {
        if std::fs::read(log).is_ok_and(|log| String::from_utf8_lossy(&log).contains(text)) {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    false
}

#[test]
fn the_session_log_is_written_as_it_happens() {
    let (mut command, dir) = session_copy("live", "echo the first line >&2\nexec sleep 30");
    let mut session = command.spawn().unwrap();
    // While the session runs, or a crash that takes the logger along loses it.
    let written = session_log_has(
        &dir.join(SESSION_LOG),
        "the first line",
        std::time::Duration::from_secs(5),
    );
    session.kill().unwrap();
    session.wait().unwrap();
    assert!(written, "the log is held back in a buffer");
}

/// The system log gets each line as it's logged, with its level: not held
/// back in the buffer of whichever awk marks them (mawk's).
#[test]
fn the_system_log_gets_the_lines_as_they_happen() {
    let (mut command, dir) = session_copy(
        "journal",
        "echo '2026-01-01T00:00:00Z  WARN pila: careful' >&2\nexec sleep 30",
    );
    let journal = dir.join("journal");
    write_executable(
        &dir.join("bin/systemd-cat"),
        &format!("#!/bin/sh\nexec cat >'{}'\n", journal.display()),
    );
    let mut session = command.spawn().unwrap();
    let written = session_log_has(
        &journal,
        "<4>2026-01-01T00:00:00Z  WARN pila: careful",
        std::time::Duration::from_secs(5),
    );
    session.kill().unwrap();
    session.wait().unwrap();
    assert!(written, "the system log's lines are held back in a buffer");
}

/// A session that ends below the limit leaves its log as it was written: no
/// note of a limit reached.
#[test]
fn the_session_log_ends_with_the_last_line_logged() {
    let (mut command, dir) = session_copy("end", "echo the last line >&2");
    command.env("PILA_NO_SYSTEMD", "1");
    let status = command.status().unwrap();
    let written = session_log_has(
        &dir.join(SESSION_LOG),
        "the last line",
        std::time::Duration::from_secs(5),
    );
    // The note would come after the line, once cat ends.
    std::thread::sleep(std::time::Duration::from_millis(200));
    let log = std::fs::read_to_string(dir.join(SESSION_LOG)).unwrap_or_default();
    assert!(status.success(), "{status}");
    assert!(written, "{log:?}");
    assert_eq!(log, "the last line\n");
}

#[test]
fn the_session_log_stops_at_its_limit() {
    const LIMIT: u64 = 50 * 1024 * 1024;
    let (mut command, dir) = session_copy(
        "limit",
        &format!(
            "yes \"$(printf %1000s)\" | head -c {} >&2",
            LIMIT + 1024 * 1024
        ),
    );
    assert!(command.status().unwrap().success());
    let log = dir.join(SESSION_LOG);
    let said = session_log_has(
        &log,
        "the rest is only in the system log",
        std::time::Duration::from_secs(30),
    );
    let size = std::fs::metadata(&log).unwrap().len();
    assert!(said, "no word of the limit in a log of {size} bytes");
    assert!((LIMIT..LIMIT + 4096).contains(&size), "{size} bytes");
}

#[test]
fn under_systemd_the_session_runs_as_pila_service_and_cleans_up_after_it() {
    let (mut command, dir) = session_copy("systemd", "touch \"$XDG_STATE_HOME/ran\"");
    systemd_stub(&dir, false, "exit 0");
    let status = command.env("XDG_SESSION_ID", "7").status().unwrap();
    let calls = std::fs::read_to_string(dir.join("systemctl")).unwrap_or_default();
    let ran = dir.join("state/ran").exists();
    assert!(status.success(), "{status}\n{calls}");
    assert!(!ran, "pila ran outside the service");
    let calls: Vec<&str> = calls.lines().collect();
    let position = |prefix: &str| {
        calls
            .iter()
            .position(|c| c.starts_with(prefix))
            .unwrap_or_else(|| panic!("no `systemctl {prefix}`: {calls:#?}"))
    };
    // The login's session reaches the manager (libseat looks for it there).
    let import = position("--user import-environment");
    assert!(
        calls[import].split(' ').any(|n| n == "XDG_SESSION_ID"),
        "{}",
        calls[import]
    );
    let start = position("--user --wait start pila.service");
    let shutdown = position("--user start --job-mode=replace-irreversibly pila-shutdown.target");
    let unset = position("--user unset-environment");
    assert!(
        import < start && start < shutdown && shutdown < unset,
        "{calls:#?}"
    );
    for name in [
        "WAYLAND_DISPLAY",
        "DISPLAY",
        "XDG_CURRENT_DESKTOP",
        "XDG_SESSION_TYPE",
        "PILA_SOCKET",
    ] {
        assert!(
            calls[unset].split(' ').any(|n| n == name),
            "{}",
            calls[unset]
        );
    }
}

#[test]
fn a_second_systemd_session_is_refused() {
    let (mut command, dir) = session_copy("second", "touch \"$XDG_STATE_HOME/ran\"");
    systemd_stub(&dir, true, "exit 0");
    let status = command.status().unwrap();
    let calls = std::fs::read_to_string(dir.join("systemctl")).unwrap_or_default();
    let ran = dir.join("state/ran").exists();
    assert_eq!(status.code(), Some(1), "{calls}");
    assert!(!ran);
    assert!(!calls.contains("start"), "{calls}");
}

#[test]
fn ending_the_login_session_stops_pila_service() {
    let (mut command, dir) = session_copy("terminate", "exit 0");
    // The service runs until `systemctl stop` ends it, as it ends: well.
    let pid = dir.join("service.pid");
    systemd_stub(
        &dir,
        false,
        &format!(
            "trap 'exit 0' TERM; echo $$ > '{}'; while :; do sleep 0.1; done",
            pid.display()
        ),
    );
    let stop = dir.join("bin/systemctl");
    let stub = std::fs::read_to_string(&stop).unwrap().replace(
        "esac",
        &format!(
            "*stop\\ pila.service*) kill \"$(cat '{}')\" ;;\nesac",
            pid.display()
        ),
    );
    write_executable(&stop, &stub);
    let mut session = command.spawn().unwrap();
    let started = std::time::Instant::now();
    while !pid.exists() && started.elapsed() < std::time::Duration::from_secs(10) {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    // What logind does to the session's scope.
    // SAFETY: only a signal, to this test's own child.
    unsafe { libc::kill(session.id() as i32, libc::SIGTERM) };
    let status = session.wait().unwrap();
    let calls = std::fs::read_to_string(dir.join("systemctl")).unwrap_or_default();
    let stopped = calls.find("--user stop pila.service");
    let shutdown = calls.find("pila-shutdown.target");
    assert!(stopped.is_some(), "{status}: {calls}");
    assert!(shutdown > stopped, "{calls}");
    // The service's status, not the signal's that interrupted the wait.
    assert!(status.success(), "{status}");
}

/// The apps Pila starts run in its service's cgroup: one the kernel kills
/// for running out of memory mustn't stop the service, and the session with
/// it (systemd's default `OOMPolicy=stop`).
#[test]
fn an_app_killed_for_memory_doesnt_stop_pila_service() {
    let unit = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/resources/session/pila.service"
    ))
    .unwrap();
    let policies: Vec<_> = unit
        .lines()
        .filter_map(|line| line.trim().strip_prefix("OOMPolicy="))
        .collect();
    assert_eq!(policies, ["continue"], "{unit}");
}

#[test]
fn pila_service_and_pila_no_systemd_run_pila_itself() {
    for (name, arg, env) in [
        ("service", Some("--service"), None),
        ("no-systemd", None, Some(("PILA_NO_SYSTEMD", "1"))),
    ] {
        let (mut command, dir) =
            session_copy(name, "echo to the log >&2; touch \"$XDG_STATE_HOME/ran\"");
        systemd_stub(&dir, false, "exit 0");
        command.args(arg);
        if let Some((key, value)) = env {
            command.env(key, value);
        }
        let status = command.status().unwrap();
        let ran = dir.join("state/ran").exists();
        let logged = session_log_has(
            &dir.join(SESSION_LOG),
            "to the log",
            std::time::Duration::from_secs(5),
        );
        let calls = std::fs::read_to_string(dir.join("systemctl")).unwrap_or_default();
        assert!(status.success(), "{name}: {status}");
        assert!(ran, "{name}: pila didn't run");
        assert!(logged, "{name}: nothing in pila.log");
        assert!(calls.is_empty(), "{name}: {calls:?}");
    }
}

/// The system log gets each line pila logs with its level, as the journal
/// and `logger --prio-prefix` read it (`<3>` error, `<4>` warning, `<7>`
/// debug; the rest is info): through `systemd-cat` for the login session, on
/// stderr for `pila.service`. `pila.log` keeps the lines as they are.
#[test]
fn the_system_log_gets_each_lines_level() {
    let lines = [
        "2026-12-04T15:54:51.322041Z ERROR pila::udev: no output",
        "2026-12-04T15:54:51.322041Z  WARN pila: careful",
        "2026-12-04T15:54:51.322041Z  INFO pila: started",
        "2026-12-04T15:54:51.322041Z DEBUG pila::frames: frames",
        // A client's line can't pass for one of a higher level.
        "<0>a client forging an emergency",
        "what a client prints",
    ];
    let body = lines
        .iter()
        .map(|line| format!("echo '{line}' >&2"))
        .collect::<Vec<_>>()
        .join("\n");
    let expected = [
        format!("<3>{}", lines[0]),
        format!("<4>{}", lines[1]),
        format!("<6>{}", lines[2]),
        format!("<7>{}", lines[3]),
        format!("<6>{}", lines[4]),
        format!("<6>{}", lines[5]),
    ];
    for service in [false, true] {
        let name = if service { "levels-service" } else { "levels" };
        let (mut command, dir) = session_copy(name, &body);
        let journal = dir.join("journal");
        write_executable(
            &dir.join("bin/systemd-cat"),
            &format!("#!/bin/sh\nexec cat >'{}'\n", journal.display()),
        );
        if service {
            command
                .arg("--service")
                .stderr(std::process::Stdio::piped());
        } else {
            command.env("PILA_NO_SYSTEMD", "1");
        }
        let out = command.output().unwrap();
        assert!(out.status.success(), "{name}: {out:?}");
        let logged = session_log_has(
            &dir.join(SESSION_LOG),
            "what a client prints",
            std::time::Duration::from_secs(5),
        );
        let file = std::fs::read_to_string(dir.join(SESSION_LOG)).unwrap_or_default();
        let system = if service {
            String::from_utf8_lossy(&out.stderr).into_owned()
        } else {
            let started = std::time::Instant::now();
            while !std::fs::read_to_string(&journal).is_ok_and(|j| j.contains("client"))
                && started.elapsed() < std::time::Duration::from_secs(5)
            {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            std::fs::read_to_string(&journal).unwrap_or_default()
        };
        assert!(logged, "{name}: {file:?}");
        assert_eq!(file.lines().collect::<Vec<_>>(), lines, "{name}: pila.log");
        assert_eq!(
            system.lines().collect::<Vec<_>>(),
            expected,
            "{name}: system log"
        );
    }
}

/// Stopping the session signals all its processes at once (systemd's
/// control group; a display manager's process group): what Pila logs as it
/// ends still reaches pila.log and the system log, its loggers not ended
/// before it.
#[test]
fn the_last_lines_are_logged_when_the_session_is_stopped() {
    use std::os::unix::process::CommandExt;
    let body = "trap 'echo \"last words\" >&2; exit 0' TERM\n\
                echo started >&2\n\
                while :; do sleep 0.1; done";
    for service in [false, true] {
        let name = if service {
            "stopped-service"
        } else {
            "stopped"
        };
        let (mut command, dir) = session_copy(name, body);
        let journal = dir.join("journal");
        write_executable(
            &dir.join("bin/systemd-cat"),
            &format!("#!/bin/sh\nexec cat >'{}'\n", journal.display()),
        );
        if service {
            command.arg("--service");
        } else {
            command.env("PILA_NO_SYSTEMD", "1");
        }
        command
            .stderr(std::process::Stdio::piped())
            .process_group(0);
        let mut child = command.spawn().unwrap();
        assert!(
            session_log_has(
                &dir.join(SESSION_LOG),
                "started",
                std::time::Duration::from_secs(5)
            ),
            "{name}: never started"
        );
        let group = format!("-{}", child.id());
        let killed = Command::new("kill")
            .args(["-TERM", "--", &group])
            .status()
            .unwrap();
        assert!(killed.success());
        let mut stderr = String::new();
        std::io::Read::read_to_string(&mut child.stderr.take().unwrap(), &mut stderr).unwrap();
        let _ = child.wait();
        let logged = session_log_has(
            &dir.join(SESSION_LOG),
            "last words",
            std::time::Duration::from_secs(2),
        );
        let system = if service {
            stderr
        } else {
            let started = std::time::Instant::now();
            while !std::fs::read_to_string(&journal).is_ok_and(|j| j.contains("last words"))
                && started.elapsed() < std::time::Duration::from_secs(2)
            {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            std::fs::read_to_string(&journal).unwrap_or_default()
        };
        let file = std::fs::read_to_string(dir.join(SESSION_LOG)).unwrap_or_default();
        assert!(logged, "{name}: pila.log: {file:?}");
        assert!(
            system.contains("last words"),
            "{name}: system log: {system:?}"
        );
    }
}

/// scripts/uninstall with a POSIX rmdir (BusyBox's, no GNU options):
/// the directories it made go if they're empty, stay otherwise; and an
/// installed file that's a dangling link goes too.
#[test]
fn scripts_uninstall_works_with_a_posix_rmdir() {
    let dir = TempDir::new("uninstall");
    let dest = dir.join("dest");
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    write_executable(
        &bin.join("rmdir"),
        "#!/bin/sh\ncase \"$1\" in --*) echo \"rmdir: unrecognized option $1\" >&2; exit 1 ;; esac\n\
         exec /usr/bin/env -u PATH /usr/bin/rmdir \"$@\"\n",
    );
    let empty = dest.join("usr/local/share/wayland-sessions");
    let kept = dest.join("usr/local/share/applications");
    std::fs::create_dir_all(&empty).unwrap();
    std::fs::create_dir_all(&kept).unwrap();
    std::fs::write(kept.join("someone-else.desktop"), "").unwrap();
    let pila = dest.join("usr/local/bin/pila");
    std::fs::create_dir_all(pila.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink("/nonexistent/pila", &pila).unwrap();
    let out = Command::new("bash")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/uninstall"))
        .env("DESTDIR", &dest)
        .env("PREFIX", "/usr/local")
        .env("SYSCONFDIR", "/etc")
        .env(
            "PATH",
            format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()),
        )
        .env_remove("XDG_SESSION_DESKTOP")
        .output()
        .unwrap();
    let left_empty = empty.exists();
    let left_kept = kept.join("someone-else.desktop").exists();
    let left_link = pila.symlink_metadata().is_ok();
    assert!(out.status.success(), "{out:?}");
    assert!(!left_empty, "an empty directory stayed");
    assert!(left_kept, "another's file went");
    assert!(!left_link, "the dangling link stayed");
}

/// The session entry and pila.service name the wrapper by its installed
/// path, `BINDIR` written in as it is: a `|`, `&` or `\\` in it (special to
/// sed) stays itself.
#[test]
fn the_session_files_name_the_bindir_as_it_is() {
    let bindir = r"/opt/a|b&c\d/bin";
    for file in ["pila.desktop", "pila.service"] {
        let out = Command::new("bash")
            .arg("-c")
            .arg(format!(
                "set -e; source scripts/install-paths; fill_bindir resources/session/{file}"
            ))
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .env("BINDIR", bindir)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(text.contains(&format!("{bindir}/")), "{file}: {text}");
        assert!(!text.contains("@BINDIR@"), "{file}: {text}");
    }
}

/// Run scripts/install as a source build on a system whose `pkg-config`
/// knows every library but `lacking`, with libclang only where
/// `LIBCLANG_PATH` says (`libclang`: whether it's there), and a fake `cargo`
/// that notes it ran and fails (so nothing gets installed). Its output, and
/// whether cargo ran.
fn install_with_build_deps(
    name: &str,
    lacking: &str,
    libclang: bool,
) -> (std::process::Output, bool) {
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new(&format!("build-deps-{name}"));
    let bin = dir.join("bin");
    let clang = dir.join("clang");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(&clang).unwrap();
    if libclang {
        std::fs::write(clang.join("libclang.so.23.1"), "").unwrap();
    }
    let ran = dir.join("cargo-ran");
    for (tool, script) in [
        (
            "cargo",
            format!("#!/bin/sh\ntouch {}\nexit 1\n", ran.display()),
        ),
        (
            "pkg-config",
            format!("#!/bin/sh\n[ \"$1\" = --exists ] && [ \"$2\" != \"{lacking}\" ]\n"),
        ),
    ] {
        let path = bin.join(tool);
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        wait_until_executable(&path);
    }
    let _ = std::fs::remove_file(&ran);
    let out = Command::new("bash")
        .arg("scripts/install")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .env_clear()
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .env("HOME", &dir)
        .env("DESTDIR", dir.join("stage"))
        .env("LIBCLANG_PATH", &clang)
        .output()
        .unwrap();
    (out, ran.exists())
}

/// A source build missing what it needs stops before cargo runs and names
/// what to install (not a build script's panic deep in the build); with
/// everything there, it builds.
#[test]
fn install_names_the_missing_build_dependencies() {
    let (out, cargo_ran) = install_with_build_deps("missing", "libpipewire-0.3", false);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(!cargo_ran, "cargo ran: {stderr}");
    assert!(
        stderr.contains("libpipewire's development files"),
        "{stderr}"
    );
    assert!(stderr.contains("libclang"), "{stderr}");
    assert!(!stderr.contains("libseat"), "{stderr}");
    assert!(stderr.contains("docs/INSTALL.md"), "{stderr}");

    let (out, cargo_ran) = install_with_build_deps("present", "", true);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(cargo_ran, "cargo didn't run: {stderr}");
    assert!(!stderr.contains("Missing"), "{stderr}");
}

/// Without XDG_RUNTIME_DIR (run with sudo, or outside a login session) Pila
/// says so and how to start it, rather than crashing with a backtrace.
#[test]
fn without_a_runtime_dir_pila_says_so() {
    let dir = TempDir::new("no-runtime");
    let out = Command::new(env!("CARGO_BIN_EXE_pila"))
        .args(["--backend", "headless"])
        .env_remove("XDG_RUNTIME_DIR")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("DISPLAY")
        .env("XDG_CONFIG_HOME", &dir)
        .env("XDG_STATE_HOME", &dir)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{stderr}");
    assert!(stderr.contains("XDG_RUNTIME_DIR"), "{stderr}");
    assert!(!stderr.contains("panicked"), "a crash: {stderr}");
}
