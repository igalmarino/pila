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
        name: "snap",
        argument: "<left|right|up|down>",
    },
    WithArgument {
        name: "overview",
        argument: "<open|close>",
    },
];

/// What unbinds a default binding or gesture.
pub const NONE: &str = "none";
