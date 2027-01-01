//! The packages agree with each other: `pila-desktop`'s tools are written in
//! the AUR's `PKGBUILD`, nfpm's `.deb` and `.rpm`, `flake.nix` and the
//! commands of `docs/INSTALL.md` (the `release` skill: "update all four
//! places together"); `pila-settings`' files are `scripts/install`'s in each
//! of its packages, and its version is Pila's; the AUR packages share one, and
//! a pre-release's is spelled for each package manager;
//! the third-party license files they install list the crates built in.

use std::collections::BTreeSet;

fn read(path: &str) -> String {
    std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(path))
        .unwrap_or_else(|err| panic!("{path}: {err}"))
}

/// The lines of `text` after the one equal to `start` (trimmed), up to the
/// first one `end` says ends the list.
fn lines_after<'a>(text: &'a str, start: &str, end: impl Fn(&str) -> bool) -> Vec<&'a str> {
    let mut lines = text.lines().skip_while(|l| l.trim() != start);
    assert!(lines.next().is_some(), "no {start:?}");
    lines
        .map(str::trim)
        .take_while(|l| !end(l))
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect()
}

/// A tool by its Arch name, whatever the distro calls it.
fn arch_name(name: &str) -> &str {
    match name {
        "mako-notifier" => "mako",
        "fonts-font-awesome" | "fontawesome-6-free-fonts" | "font-awesome" => "otf-font-awesome",
        "xwayland" | "xorg-x11-server-Xwayland" => "xorg-xwayland",
        other => other,
    }
}

/// Pila's own packages, which no distro has: the desktop's tools are the rest.
const OWN: [&str; 2] = ["pila", "pila-settings"];

/// What apps expect of a session, no tool of Pila's defaults: X11, portals and
/// xdg-open. Arch's `pila-desktop` depends on them, as pacman installs no
/// optional dependency; elsewhere `pila` recommends them, and apt and dnf
/// install what's recommended.
const SESSION: [&str; 5] = [
    "pipewire",
    "xdg-desktop-portal",
    "xdg-desktop-portal-gtk",
    "xdg-utils",
    "xorg-xwayland",
];

/// The tools of a list, by their Arch names, without Pila's own packages.
fn tools<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    names
        .into_iter()
        .filter(|name| !OWN.contains(name))
        .map(|name| arch_name(name).to_string())
        .collect()
}

/// A list of a package's `overrides` in an nfpm file: `section` is `deb` or
/// `rpm`, `list` `depends`, `recommends`, ...
fn nfpm_names<'a>(nfpm: &'a str, section: &str, list: &str) -> Vec<&'a str> {
    let overrides = nfpm.split(&format!("\n  {section}:\n")).nth(1);
    let overrides = overrides.unwrap_or_else(|| panic!("no {section} overrides"));
    // Up to the next section, whose lists have the same names.
    let mut lines = overrides
        .lines()
        .take_while(|l| l.is_empty() || l.starts_with("    ") || l.trim().starts_with('#'))
        .map(str::trim);
    let start = format!("{list}:");
    assert!(lines.any(|l| l == start), "no {section} {list}");
    lines
        .filter(|l| !l.starts_with('#'))
        .map_while(|l| l.strip_prefix("- "))
        .collect()
}

/// `pila-desktop` pulls in the same tools in every package, and
/// `docs/INSTALL.md`'s commands install them. The session's packages
/// (`SESSION`) come with them on Arch, and with `pila` itself in the .deb and
/// .rpm.
#[test]
fn the_desktop_packages_pull_in_the_same_tools() {
    let pkgbuild = read("packaging/aur/pila-desktop/PKGBUILD");
    let depends = lines_after(&pkgbuild, "depends=(", |l| l == ")");
    assert!(depends.contains(&"pila-settings"), "{depends:?}");
    let arch_all = tools(depends);
    let (session, arch): (Vec<String>, Vec<String>) = arch_all
        .iter()
        .cloned()
        .partition(|name| SESSION.contains(&name.as_str()));

    let nfpm = read("packaging/nfpm-desktop.yaml");
    let nfpm_list = |section: &str| {
        let names = nfpm_names(&nfpm, section, "depends");
        assert!(names.contains(&"pila-settings"), "{section}: {names:?}");
        tools(names)
    };
    let deb = nfpm_list("deb");
    let rpm = nfpm_list("rpm");

    let flake = read("flake.nix");
    let flake = flake.split("pila-desktop = pkgs.buildEnv").nth(1).unwrap();
    let paths = lines_after(flake, "paths = [", |l| l == "];");
    assert!(paths.contains(&"pila-settings"), "flake.nix: {paths:?}");
    let flake = tools(
        paths
            .into_iter()
            .map(|l| l.strip_prefix("pkgs.").unwrap_or(l)),
    );

    let sorted = |list: &[String]| list.iter().cloned().collect::<BTreeSet<_>>();
    assert_eq!(
        arch_all.len(),
        sorted(&arch_all).len(),
        "a package twice: {arch_all:?}"
    );
    let expected = BTreeSet::from(SESSION.map(String::from));
    assert_eq!(sorted(&session), expected, "pila-desktop's PKGBUILD");
    let pila = read("packaging/nfpm.yaml");
    for section in ["deb", "rpm"] {
        let recommends = tools(nfpm_names(&pila, section, "recommends"));
        assert_eq!(sorted(&recommends), expected, "nfpm.yaml's {section}");
    }
    let optional = read("packaging/aur/pila-git/PKGBUILD");
    for name in SESSION {
        assert!(
            optional.contains(&format!("\n    '{name}: ")),
            "pila-git's optdepends lack {name}"
        );
    }
    for (name, list) in [("deb", &deb), ("rpm", &rpm), ("flake.nix", &flake)] {
        assert_eq!(sorted(list), sorted(&arch), "{name} against the PKGBUILD");
    }

    let install = read("docs/INSTALL.md");
    let install = install
        .split("To install all of these manually without `pila-desktop`:")
        .nth(1)
        .expect("docs/INSTALL.md's manual install");
    for command in ["sudo pacman -S ", "sudo apt install ", "sudo dnf install "] {
        let line = install
            .lines()
            .find_map(|l| l.strip_prefix(command))
            .unwrap_or_else(|| panic!("no {command:?} in docs/INSTALL.md"));
        let listed: BTreeSet<String> = tools(line.split_whitespace()).into_iter().collect();
        assert_eq!(listed, sorted(&arch_all), "docs/INSTALL.md's {command:?}");
    }
}

/// The commands of a Markdown text's `bash` blocks, one line each, without
/// their comments.
fn commands(markdown: &str) -> BTreeSet<String> {
    markdown
        .split("```bash\n")
        .skip(1)
        .flat_map(|block| block.split("```").next().unwrap().lines())
        .map(|line| line.split("  #").next().unwrap().trim().to_string())
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .collect()
}

/// The README's commands to install the packages are `docs/INSTALL.md`'s, and
/// the release both pin the Nix flake to is this one.
#[test]
fn the_readme_installs_as_the_install_guide_does() {
    let readme = read("README.md");
    let guide = read("docs/INSTALL.md");
    let started = readme
        .split("\n## Get started\n")
        .nth(1)
        .and_then(|after| after.split("\n### From source\n").next())
        .expect("README.md's Get started");
    let listed = commands(started);
    assert!(listed.len() >= 8, "{listed:?}");
    let missing: Vec<_> = listed.difference(&commands(&guide)).cloned().collect();
    assert!(missing.is_empty(), "not in docs/INSTALL.md: {missing:?}");

    let tag = concat!("v", env!("CARGO_PKG_VERSION"));
    for (name, text) in [("README.md", &readme), ("docs/INSTALL.md", &guide)] {
        let pinned: Vec<&str> = text
            .split("github:igalmarino/pila/")
            .skip(1)
            .map(|after| after.split(['#', '"', ' ', '`', '\n']).next().unwrap())
            .collect();
        assert!(!pinned.is_empty(), "{name} pins no release");
        assert!(
            pinned.iter().all(|p| *p == tag),
            "{name}: {pinned:?}, not {tag}"
        );
    }
    assert!(guide.contains(&format!("`{tag}` is the tag")), "{tag}");
}

/// `scripts/install-paths`' `settings_files`: each one's source in the tree
/// and where it goes, with `PREFIX=/usr`.
fn settings_files() -> Vec<(String, String)> {
    let paths = read("scripts/install-paths");
    lines_after(&paths, "settings_files=(", |l| l == ")")
        .into_iter()
        .map(|line| {
            let entry = line.trim_matches('"');
            let mut parts = entry.split(':');
            let (source, target) = (parts.next().unwrap(), parts.next().unwrap());
            let target = target
                .replace("$BINDIR", "/usr/bin")
                .replace("$DATADIR", "/usr/share");
            (source.to_string(), target)
        })
        .collect()
}

/// pila-settings' packages install what scripts/install does, where it does.
#[test]
fn the_settings_packages_install_the_files_scripts_install_does() {
    let files = settings_files();
    assert_eq!(files.len(), 4, "{files:?}");
    let nfpm = read("packaging/nfpm-settings.yaml");
    let pkgbuild = read("packaging/aur/pila-settings-git/PKGBUILD");
    let nix = read("package-settings.nix");
    let srcinfo = read("packaging/aur/pila-settings-git/.SRCINFO");
    assert!(srcinfo.contains("pkgbase = pila-settings-git"));
    for (source, target) in &files {
        assert!(
            nfpm.contains(&format!("- src: {source}\n    dst: {target}\n")),
            "nfpm-settings.yaml: {source} → {target}"
        );
        let dir = target.rsplit_once('/').unwrap().0;
        let name = target.rsplit_once('/').unwrap().1;
        assert!(
            pkgbuild.contains(source.as_str())
                && (pkgbuild.contains(&format!("$pkgdir{target}"))
                    || pkgbuild.contains(&format!("$pkgdir{dir}\""))),
            "PKGBUILD: {source} → {target}"
        );
        if !source.starts_with("settings/target/") {
            assert!(
                nix.contains(&format!("./{}", source.rsplit_once('/').unwrap().0))
                    || nix.contains(&format!("./{source}")),
                "package-settings.nix's sources: {source}"
            );
            let nix_dir = dir.replace("/usr", "$out");
            assert!(
                nix.contains(source.as_str()) && nix.contains(&nix_dir),
                "package-settings.nix: {source} → {nix_dir}/{name}"
            );
        }
    }
}

/// A file of Pila's that pila-settings' code includes (`#[path]`, outside its
/// tests) is in the sources package-settings.nix builds from, which are
/// `settings/` and the few files named there.
#[test]
fn the_settings_nix_package_has_the_files_the_app_includes() {
    let nix = read("package-settings.nix");
    let mut included = Vec::new();
    for entry in
        std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/settings/app/src")).unwrap()
    {
        let path = entry.unwrap().path();
        let source = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = source.lines().map(str::trim).collect();
        for (index, line) in lines.iter().enumerate() {
            let Some(relative) = line
                .strip_prefix("#[path = \"")
                .and_then(|rest| rest.strip_suffix("\"]"))
            else {
                continue;
            };
            if index > 0 && lines[index - 1] == "#[cfg(test)]" {
                continue;
            }
            let file = path.parent().unwrap().join(relative);
            let file = file.canonicalize().unwrap();
            let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .canonicalize()
                .unwrap();
            included.push(file.strip_prefix(root).unwrap().display().to_string());
        }
    }
    assert!(
        included.contains(&"src/i18n/locale.rs".to_string()),
        "{included:?}"
    );
    for file in included {
        assert!(
            nix.contains(&format!("./{file}\n")),
            "package-settings.nix's sources lack {file}, which pila-settings includes"
        );
    }
}

/// Pila's .deb/.rpm (nfpm, from a staged scripts/install) and Nix package
/// install every file of `scripts/install-paths`' `install_files` (the AUR
/// package runs scripts/install itself): one added there, and not to them,
/// fails here.
#[test]
fn the_packages_install_the_files_scripts_install_does() {
    let paths = read("scripts/install-paths");
    let files: Vec<(String, String)> = lines_after(&paths, "install_files=(", |l| l == ")")
        .into_iter()
        .filter(|line| !line.starts_with('#'))
        .map(|line| {
            let entry = line.trim_matches('"');
            let mut parts = entry.split(':');
            let (source, target) = (parts.next().unwrap(), parts.next().unwrap());
            let target = target
                .replace("$BINDIR", "/usr/bin")
                .replace("$CHECKDIR", "/usr/share/pila/check")
                .replace("$DATADIR", "/usr/share")
                .replace("$SYSTEMDUSERUNITDIR", "/usr/lib/systemd/user")
                .replace("$SYSCONFDIR", "/etc");
            (source.to_string(), target)
        })
        .collect();
    assert!(files.len() >= 15, "{files:?}");
    let nfpm = read("packaging/nfpm.yaml");
    let destinations: Vec<&str> = nfpm
        .lines()
        .filter_map(|l| l.trim().strip_prefix("dst: "))
        .collect();
    let nix = read("package.nix");
    let pkgbuild = read("packaging/aur/pila-git/PKGBUILD");
    assert!(pkgbuild.contains("scripts/install --no-build"));
    for (source, target) in &files {
        assert!(
            !target.contains('$'),
            "{target}: a directory this test doesn't know"
        );
        assert!(
            destinations.iter().any(|d| target.starts_with(d)),
            "nfpm.yaml installs nothing at {target}"
        );
        // The binary is the build's own there.
        if source != "target/release/pila" {
            assert!(nix.contains(source.as_str()), "package.nix: no {source}");
        }
    }
}

/// pila-settings is released with Pila, at its version: the packages take
/// Pila's, the app says its own (`pila-settings --version`).
#[test]
fn the_settings_app_has_pilas_version() {
    let version = |path: &str| {
        let text = read(path);
        text.lines()
            .find_map(|l| l.strip_prefix("version = \""))
            .and_then(|v| v.strip_suffix('"'))
            .unwrap_or_else(|| panic!("no version in {path}"))
            .to_string()
    };
    assert_eq!(version("settings/Cargo.toml"), version("Cargo.toml"));
}

/// The AUR packages carry one version, `pila-git`'s, set at each release,
/// with epoch 1 (`pila-desktop` needs it, as its versions were 1 to 3 before,
/// which pacman takes as newer than 0.x; the others have it to show the same
/// version), in the `PKGBUILD` and the `.SRCINFO` alike.
#[test]
fn the_aur_packages_have_one_version() {
    let field = |text: &str, name: &str| {
        text.lines()
            .find_map(|line| {
                let (key, value) = line.trim().split_once('=')?;
                (key.trim() == name).then(|| value.trim().to_string())
            })
            .unwrap_or_else(|| panic!("no {name}"))
    };
    let version = |dir: &str| {
        let pkgbuild = read(&format!("packaging/aur/{dir}/PKGBUILD"));
        let srcinfo = read(&format!("packaging/aur/{dir}/.SRCINFO"));
        let version = format!(
            "{}:{}",
            field(&pkgbuild, "epoch"),
            field(&pkgbuild, "pkgver")
        );
        let listed = format!("{}:{}", field(&srcinfo, "epoch"), field(&srcinfo, "pkgver"));
        assert_eq!(listed, version, "{dir}: .SRCINFO");
        version
    };
    let pila = version("pila-git");
    assert_eq!(version("pila-settings-git"), pila, "pila-settings-git");
    assert_eq!(version("pila-desktop"), pila, "pila-desktop");
    assert!(pila.starts_with("1:"), "epoch 1: {pila}");
}

/// A pre-release (`1.0.0-beta.1`) is spelled as each package manager sorts it
/// before the release: with `~` in the .deb and .rpm (`scripts/package-version`,
/// also what `pila-settings` depends on `pila` by), without the hyphen, which a
/// `pkgver` can't have, in the AUR's. A release's version stays as it is.
#[test]
fn a_pre_release_is_spelled_as_each_package_manager_sorts_it() {
    let bash = |script: &str, dir: &std::path::Path| {
        let output = std::process::Command::new("bash")
            .args(["-euc", script])
            .env("REPO", env!("CARGO_MANIFEST_DIR"))
            .current_dir(dir)
            .output()
            .expect("bash");
        assert!(output.status.success(), "{script}: {output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_string()
    };
    let dir = std::env::temp_dir().join(format!("pila-versions-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("pila")).unwrap();
    for (version, packages, aur) in [
        ("1.0.0-beta.1", "1.0.0~beta.1", "1.0.0beta.1"),
        ("1.0.0", "1.0.0", "1.0.0"),
    ] {
        let spelled = bash(
            &format!("\"$REPO/scripts/package-version\" {version}"),
            &dir,
        );
        assert_eq!(spelled, packages);
        std::fs::write(
            dir.join("pila/Cargo.toml"),
            format!("[package]\nversion = \"{version}\"\n"),
        )
        .unwrap();
        for package in ["pila-git", "pila-settings-git"] {
            // `git` stands in for the repository's: 7 commits, or the hash.
            let script = format!(
                "source \"$REPO/packaging/aur/{package}/PKGBUILD\"
                 git() {{ if [ \"$1\" = rev-list ]; then echo 7; else echo abcdef0; fi; }}
                 pkgver"
            );
            assert_eq!(
                bash(&script, &dir),
                format!("{aur}.r7.gabcdef0"),
                "{package}"
            );
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The dev container installs the cargo-about `scripts/third-party-licenses`
/// asks for: another version writes other files.
#[test]
fn the_dev_container_has_the_cargo_about_the_license_script_asks_for() {
    let script = read("scripts/third-party-licenses");
    let version = script
        .lines()
        .find_map(|l| l.strip_prefix("about_version="))
        .expect("about_version= in scripts/third-party-licenses");
    let dockerfile = read(".devcontainer/Dockerfile");
    assert!(
        dockerfile.contains(&format!(
            "cargo install cargo-about --locked --features cli --version {version} "
        )),
        "the Dockerfile doesn't install cargo-about {version}"
    );
}

/// The third-party license files (`resources/licenses/`, which the packages
/// install) list the crates each lock file builds into its program, for the
/// architectures packaged: a lock file changed without
/// `scripts/third-party-licenses` fails here.
#[test]
fn the_license_files_list_the_crates_built_in() {
    let root = env!("CARGO_MANIFEST_DIR");
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    for (manifest, file) in [
        ("Cargo.toml", "resources/licenses/pila.txt"),
        (
            "settings/Cargo.toml",
            "resources/licenses/pila-settings.txt",
        ),
    ] {
        let text = read(file);
        let listed: BTreeSet<&str> = text
            .lines()
            .skip_while(|l| !l.starts_with("Crates ("))
            .skip(2)
            .take_while(|l| !l.is_empty())
            .map(|l| l.split_once(':').unwrap().0)
            .collect();
        let tree = std::process::Command::new(&cargo)
            .args(["tree", "--locked", "--manifest-path", manifest])
            .args(["-e", "normal,build", "--prefix", "none", "--format", "{p}"])
            .args(["--target", "x86_64-unknown-linux-gnu"])
            .args(["--target", "aarch64-unknown-linux-gnu"])
            .current_dir(root)
            .output()
            .unwrap();
        let stdout = String::from_utf8(tree.stdout).unwrap();
        assert!(
            tree.status.success(),
            "cargo tree: {}",
            String::from_utf8_lossy(&tree.stderr)
        );
        // `name vVERSION (source)`; the workspace's own crates are paths.
        let built: BTreeSet<String> = stdout
            .lines()
            .filter(|l| !l.is_empty() && !l.contains(" (/"))
            .map(|l| {
                let mut words = l.split(' ');
                let (name, version) = (words.next().unwrap(), words.next().unwrap());
                format!("{name} {}", version.trim_start_matches('v'))
            })
            .collect();
        let built: BTreeSet<&str> = built.iter().map(String::as_str).collect();
        assert_eq!(
            listed, built,
            "{file} lists other crates than {manifest}'s lock builds: run scripts/third-party-licenses"
        );
    }
}
