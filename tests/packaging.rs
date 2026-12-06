//! The packages agree with each other: `pila-desktop`'s tools are written in
//! the AUR's `PKGBUILD`, nfpm's `.deb` and `.rpm`, `flake.nix` and the
//! commands of `docs/INSTALL.md` (the `release` skill: "update all four
//! places together").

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
        other => other,
    }
}

/// The tools of a list, by their Arch names, without `pila` itself.
fn tools<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    names
        .into_iter()
        .filter(|name| *name != "pila")
        .map(|name| arch_name(name).to_string())
        .collect()
}

/// `pila-desktop` pulls in the same tools in every package, and
/// `docs/INSTALL.md`'s commands install them, plus the recommended
/// session packages it names alongside.
#[test]
fn the_desktop_packages_pull_in_the_same_tools() {
    let pkgbuild = read("packaging/aur/pila-desktop/PKGBUILD");
    let arch = tools(lines_after(&pkgbuild, "depends=(", |l| l == ")"));

    let nfpm = read("packaging/nfpm-desktop.yaml");
    let nfpm_list = |section: &str| {
        let after = nfpm
            .split(&format!("\n  {section}:\n    depends:\n"))
            .nth(1);
        let after = after.unwrap_or_else(|| panic!("no {section} depends in nfpm-desktop.yaml"));
        tools(
            after
                .lines()
                .map(str::trim)
                .filter(|l| !l.starts_with('#'))
                .map_while(|l| l.strip_prefix("- ")),
        )
    };
    let deb = nfpm_list("deb");
    let rpm = nfpm_list("rpm");

    let flake = read("flake.nix");
    let flake = flake.split("pila-desktop = pkgs.buildEnv").nth(1).unwrap();
    let flake = tools(
        lines_after(flake, "paths = [", |l| l == "];")
            .into_iter()
            .map(|l| l.strip_prefix("pkgs.").unwrap_or(l)),
    );

    let sorted = |list: &[String]| list.iter().cloned().collect::<BTreeSet<_>>();
    assert_eq!(arch.len(), sorted(&arch).len(), "a tool twice: {arch:?}");
    for (name, list) in [("deb", &deb), ("rpm", &rpm), ("flake.nix", &flake)] {
        assert_eq!(sorted(list), sorted(&arch), "{name} against the PKGBUILD");
    }

    let install = read("docs/INSTALL.md");
    let install = install
        .split("To install all of these manually without `pila-desktop`:")
        .nth(1)
        .expect("docs/INSTALL.md's manual install");
    let recommended = ["xdg-desktop-portal-gtk", "xdg-utils"];
    for command in ["sudo pacman -S ", "sudo apt install ", "sudo dnf install "] {
        let line = install
            .lines()
            .find_map(|l| l.strip_prefix(command))
            .unwrap_or_else(|| panic!("no {command:?} in docs/INSTALL.md"));
        let listed: BTreeSet<String> = tools(line.split_whitespace()).into_iter().collect();
        let mut expected = sorted(&arch);
        expected.extend(recommended.map(String::from));
        assert_eq!(listed, expected, "docs/INSTALL.md's {command:?}");
    }
}
