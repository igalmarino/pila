//! The actions a binding or a gesture runs, as Pila's config names them
//! (`src/config/bindings.rs` in the compositor: `NAMED_ACTIONS`,
//! `ACTIONS_WITH_ARGUMENT`). `tests/contract.rs` checks the lists against
//! the ones `pila --check-config` gives in its "unknown action" error.

/// The actions a word alone names, in Pila's order.
pub const NAMED: &[&str] = &[
    "terminal",
    "launcher",
    "close",
    "force-close",
    "window-menu",
    "cycle-focus",
    "cycle-focus-back",
    "minimize",
    "maximize",
    "fullscreen",
    "snap-left",
    "snap-right",
    "snap-top",
    "snap-bottom",
    "snap-top-left",
    "snap-top-right",
    "snap-bottom-left",
    "snap-bottom-right",
    "restore",
    "move-left",
    "move-right",
    "move-up",
    "move-down",
    "grow-width",
    "shrink-width",
    "grow-height",
    "shrink-height",
    "center",
    "toggle-always-on-top",
    "toggle-all-workspaces",
    "show-desktop",
    "show-shortcuts",
    "reload-config",
    "toggle-shortcuts-inhibit",
    "overview",
    "power-off-monitors",
    "power-on-monitors",
    "quit",
    "confirm-quit",
];

/// An action that takes an argument: its name, and the argument's form as
/// Pila's messages write it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WithArgument {
    pub name: &'static str,
    pub argument: &'static str,
}

/// The actions that take an argument, in Pila's order.
pub const WITH_ARGUMENT: &[WithArgument] = &[
    WithArgument {
        name: "spawn",
        argument: "<command>",
    },
    WithArgument {
        name: "focus-output",
        argument: "<next|prev>",
    },
    WithArgument {
        name: "move-to-output",
        argument: "<next|prev>",
    },
    WithArgument {
        name: "workspace",
        argument: "<n|next|prev|back>",
    },
    WithArgument {
        name: "move-to-workspace",
        argument: "<n|next|prev|back> [follow]",
    },
    WithArgument {
        name: "switch-layout",
        argument: "<n|next|prev>",
    },
    WithArgument {
        name: "snap-toward",
        argument: "<left|right|up|down>",
    },
    WithArgument {
        name: "overview",
        argument: "<open|close>",
    },
];

/// What unbinds a default binding or gesture.
pub const NONE: &str = "none";

/// Where a binding shows on the Shortcuts page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    /// Terminal, launcher and commands.
    Apps,
    Windows,
    /// Workspaces, monitors and the overview.
    Workspaces,
    /// Pila itself, the session and the hardware.
    Pila,
}

/// The actions offered in a list, written as a binding has them, and what
/// each does (English: the app translates it). An action with an argument
/// is there with the arguments that make sense in a list; a workspace's
/// number and `spawn`'s command are written in.
pub const CHOICES: &[(&str, &str)] = &[
    ("terminal", "Open a terminal"),
    ("launcher", "Open the launcher"),
    ("cycle-focus", "Switch windows"),
    ("cycle-focus-back", "Switch windows, backwards"),
    ("close", "Close the window"),
    ("force-close", "End the window's app"),
    ("window-menu", "The window's menu"),
    ("minimize", "Minimize"),
    ("maximize", "Maximize or restore"),
    ("fullscreen", "Fullscreen"),
    (
        "restore",
        "Restore the window's size, or the window minimized last",
    ),
    ("snap-toward left", "Snap left: halves, then quarters"),
    ("snap-toward right", "Snap right: halves, then quarters"),
    ("snap-toward up", "Snap up: maximize"),
    ("snap-toward down", "Snap down: restore"),
    ("snap-left", "Left half"),
    ("snap-right", "Right half"),
    ("snap-top", "Top half"),
    ("snap-bottom", "Bottom half"),
    ("snap-top-left", "Top left quarter"),
    ("snap-top-right", "Top right quarter"),
    ("snap-bottom-left", "Bottom left quarter"),
    ("snap-bottom-right", "Bottom right quarter"),
    ("move-left", "Move the window left"),
    ("move-right", "Move the window right"),
    ("move-up", "Move the window up"),
    ("move-down", "Move the window down"),
    ("grow-width", "Make the window wider"),
    ("shrink-width", "Make the window narrower"),
    ("grow-height", "Make the window taller"),
    ("shrink-height", "Make the window shorter"),
    ("center", "Center the window"),
    ("toggle-always-on-top", "Always on top"),
    ("toggle-all-workspaces", "On all workspaces"),
    ("show-desktop", "Show the desktop"),
    ("overview", "Overview"),
    ("overview open", "Open the overview"),
    ("overview close", "Close the overview"),
    ("workspace next", "Next workspace"),
    ("workspace prev", "Previous workspace"),
    ("workspace back", "The workspace shown before"),
    (
        "move-to-workspace next",
        "Move the window to the next workspace",
    ),
    (
        "move-to-workspace prev",
        "Move the window to the previous workspace",
    ),
    (
        "move-to-workspace back",
        "Move the window to the workspace shown before",
    ),
    ("focus-output next", "Next monitor"),
    ("focus-output prev", "Previous monitor"),
    ("move-to-output next", "Move the window to the next monitor"),
    (
        "move-to-output prev",
        "Move the window to the previous monitor",
    ),
    ("switch-layout next", "Next keyboard layout"),
    ("switch-layout prev", "Previous keyboard layout"),
    ("power-off-monitors", "Turn the monitors off"),
    ("power-on-monitors", "Turn the monitors on"),
    ("show-shortcuts", "Show the shortcuts"),
    ("reload-config", "Read the config again"),
    (
        "toggle-shortcuts-inhibit",
        "Take the keys back from a window",
    ),
    ("confirm-quit", "Quit Pila, asking first"),
    ("quit", "Quit Pila at once"),
];

/// The actions whose argument Pila also takes after a dash
/// (`workspace-3`, `focus-output-next`, `snap-toward-left`: `Action::parse`'s
/// `after`).
const DASHED: [&str; 5] = [
    "move-to-workspace",
    "workspace",
    "snap-toward",
    "move-to-output",
    "focus-output",
];

/// `action` as `CHOICES` writes it: its words separated by one space, the
/// argument after a space where Pila also takes a dash. `spawn` commands keep
/// their internal whitespace intact, matching `Action::parse`.
pub fn normal(action: &str) -> String {
    let trimmed = action.trim();
    if let Some(command) = trimmed.strip_prefix("spawn ") {
        let command = command.trim();
        return if command.is_empty() {
            "spawn".to_string()
        } else {
            format!("spawn {command}")
        };
    }
    let words = trimmed.split_whitespace().collect::<Vec<_>>().join(" ");
    for name in DASHED {
        if let Some(rest) = words.strip_prefix(name).and_then(|r| r.strip_prefix('-')) {
            return format!("{name} {rest}");
        }
    }
    words
}

/// The sentences `describe` fills in, for the app's translations.
pub const TEMPLATES: &[&str] = &[RUN, WORKSPACE, MOVE_TO, MOVE_FOLLOW, LAYOUT];
const RUN: &str = "Run {command}";
const WORKSPACE: &str = "Workspace {n}";
const MOVE_TO: &str = "Move the window to workspace {n}";
const MOVE_FOLLOW: &str = "Move the window to workspace {n} and go along";
const LAYOUT: &str = "Keyboard layout {n}";

/// What `action` does: an English sentence and the values to put in it
/// (`{n}`, `{command}`). `None` for one the app doesn't know (Pila's
/// check will say what's wrong with it).
pub fn describe(action: &str) -> Option<(&'static str, Vec<(&'static str, String)>)> {
    let action = normal(action);
    if let Some((_, text)) = CHOICES.iter().find(|(a, _)| *a == action) {
        return Some((text, Vec::new()));
    }
    let (name, argument) = action.split_once(' ')?;
    let words: Vec<&str> = argument.split(' ').collect();
    match (name, words.as_slice()) {
        ("spawn", _) => Some((RUN, vec![("command", argument.to_string())])),
        ("workspace", [n]) => Some((WORKSPACE, vec![("n", n.to_string())])),
        ("move-to-workspace", [n]) => Some((MOVE_TO, vec![("n", n.to_string())])),
        ("move-to-workspace", [n, "follow"]) => Some((MOVE_FOLLOW, vec![("n", n.to_string())])),
        ("switch-layout", [n]) => Some((LAYOUT, vec![("n", n.to_string())])),
        _ => None,
    }
}

/// The group `action` shows in.
pub fn group(action: &str) -> Group {
    let action = normal(action);
    let name = action.split(' ').next().unwrap_or_default();
    match name {
        "spawn" | "terminal" | "launcher" => Group::Apps,
        "workspace" | "move-to-workspace" | "focus-output" | "move-to-output" | "overview"
        | "show-desktop" => Group::Workspaces,
        "switch-layout"
        | "power-off-monitors"
        | "power-on-monitors"
        | "show-shortcuts"
        | "reload-config"
        | "toggle-shortcuts-inhibit"
        | "confirm-quit"
        | "quit" => Group::Pila,
        _ => Group::Windows,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_action_has_a_choice_or_a_sentence() {
        for name in NAMED {
            assert!(describe(name).is_some(), "{name}");
        }
        for (action, _) in CHOICES {
            assert_eq!(normal(action), *action);
        }
        assert_eq!(describe("workspace-next"), describe("workspace  next"));
        // Every form Pila's Action::parse takes with a dash for the space.
        for (dashed, spaced) in [
            ("workspace-3", "workspace 3"),
            ("workspace-back", "workspace back"),
            ("move-to-workspace-2 follow", "move-to-workspace 2 follow"),
            ("move-to-workspace-next", "move-to-workspace next"),
            ("focus-output-next", "focus-output next"),
            ("move-to-output-prev", "move-to-output prev"),
            ("snap-toward-left", "snap-toward left"),
            ("snap-toward-right", "snap-toward right"),
        ] {
            assert_eq!(normal(dashed), spaced, "{dashed}");
        }
        assert_eq!(normal("spawn workspace-3"), "spawn workspace-3");
        assert_eq!(normal("spawn  echo \"a  b\"  "), "spawn echo \"a  b\"");
        assert_eq!(
            describe("spawn echo \"a  b\""),
            Some((
                "Run {command}",
                vec![("command", "echo \"a  b\"".to_string())]
            ))
        );
        assert_eq!(
            describe("spawn grim -g \"$(slurp)\""),
            Some((
                "Run {command}",
                vec![("command", "grim -g \"$(slurp)\"".to_string())]
            ))
        );
        assert_eq!(
            describe("move-to-workspace 2 follow").map(|d| d.0),
            Some("Move the window to workspace {n} and go along")
        );
        assert_eq!(describe("teleport"), None);
        assert_eq!(group("spawn kitty"), Group::Apps);
        assert_eq!(group("workspace-next"), Group::Workspaces);
        assert_eq!(group("snap-toward left"), Group::Windows);
        assert_eq!(group("quit"), Group::Pila);
    }
}
