//! Bindings and gestures: key combos, mouse wheel notches, modifier taps and the actions they run (`[bindings]`, `[gestures]`).

use serde::Deserialize;
use smithay::input::keyboard::{xkb, Keysym, ModifiersState};

use super::MAX_WORKSPACES;
use crate::snap::{Direction, Side, KEYBOARD_STEP};

/// Which way a swipe went (the way the fingers moved).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwipeDirection {
    Left,
    Right,
    Up,
    Down,
}

/// A touchpad swipe pila handles itself, e.g. `swipe-3-left`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gesture {
    pub fingers: u32,
    pub direction: SwipeDirection,
}

impl Gesture {
    pub(super) fn parse(text: &str) -> Result<Self, String> {
        let bad = || {
            format!(
                "unknown gesture {text:?} (swipe-<fingers>-<left|right|up|down>, 3 to 5 fingers)"
            )
        };
        let rest = text.trim().strip_prefix("swipe-").ok_or_else(bad)?;
        let (fingers, direction) = rest.split_once('-').ok_or_else(bad)?;
        let fingers: u32 = fingers.parse().map_err(|_| bad())?;
        // Two-finger swipes are scrolling; libinput doesn't report them.
        if !(3..=5).contains(&fingers) {
            return Err(bad());
        }
        let direction = match direction {
            "left" => SwipeDirection::Left,
            "right" => SwipeDirection::Right,
            "up" => SwipeDirection::Up,
            "down" => SwipeDirection::Down,
            _ => return Err(bad()),
        };
        Ok(Self { fingers, direction })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModKey {
    Alt,
    Super,
    Ctrl,
}

impl ModKey {
    pub fn is_pressed(self, mods: &ModifiersState) -> bool {
        match self {
            ModKey::Alt => mods.alt,
            ModKey::Super => mods.logo,
            ModKey::Ctrl => mods.ctrl,
        }
    }

    pub(super) fn parse(name: &str) -> Result<Self, String> {
        match name.to_ascii_lowercase().as_str() {
            "alt" => Ok(ModKey::Alt),
            "super" | "logo" | "win" => Ok(ModKey::Super),
            "ctrl" | "control" => Ok(ModKey::Ctrl),
            other => Err(format!("unknown modifier {other:?} (alt, super or ctrl)")),
        }
    }

    /// The keysym a tap of this modifier is bound by (`tap_sym`).
    fn tap_sym(self) -> Keysym {
        match self {
            ModKey::Alt => Keysym::Alt_L,
            ModKey::Super => Keysym::Super_L,
            ModKey::Ctrl => Keysym::Control_L,
        }
    }
}

/// The modifiers of a binding. Caps Lock and Num Lock are ignored.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub logo: bool,
}

impl Mods {
    fn add(&mut self, key: ModKey) {
        match key {
            ModKey::Alt => self.alt = true,
            ModKey::Super => self.logo = true,
            ModKey::Ctrl => self.ctrl = true,
        }
    }
}

impl From<&ModifiersState> for Mods {
    fn from(m: &ModifiersState) -> Self {
        Mods {
            ctrl: m.ctrl,
            alt: m.alt,
            shift: m.shift,
            logo: m.logo,
        }
    }
}

/// The keysym a tap of the modifier key `sym` is bound by (both sides are
/// the same tap), or `None` if `sym` isn't Alt, Super or Ctrl.
pub fn tap_sym(sym: Keysym) -> Option<Keysym> {
    tap_modifier(sym).map(ModKey::tap_sym)
}

/// The modifier whose key `sym` is, if a tap of it can be bound.
fn tap_modifier(sym: Keysym) -> Option<ModKey> {
    match sym {
        Keysym::Alt_L | Keysym::Alt_R | Keysym::Meta_L | Keysym::Meta_R => Some(ModKey::Alt),
        Keysym::Super_L | Keysym::Super_R => Some(ModKey::Super),
        Keysym::Control_L | Keysym::Control_R => Some(ModKey::Ctrl),
        _ => None,
    }
}

/// A key binding of `[bindings]` (or a default one).
#[derive(Debug, Clone, PartialEq)]
pub struct Binding {
    pub combo: KeyCombo,
    pub action: Action,
    /// It runs again while its key is held (`repeat = true`), at the
    /// keyboard's repeat delay and rate.
    pub repeat: bool,
    /// A spawn binding that runs on the lock screen too
    /// (`allow-when-locked = true`: volume, brightness).
    pub when_locked: bool,
}

/// A key combination, e.g. `Mod+Shift+Q`, a modifier tapped alone (`Mod`:
/// its own modifier and `tap_sym`), or modifiers with a mouse wheel step
/// (`Mod+WheelScrollDown`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyCombo {
    pub mods: Mods,
    pub trigger: Trigger,
}

/// What completes a binding's modifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    /// The unshifted (latin) keysym, lowercase for letters.
    Key(Keysym),
    /// A step of a mouse wheel (`input.rs::wheel_bindings`).
    Wheel(WheelDirection),
}

/// Which way a wheel step goes, as bindings name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WheelDirection {
    Up,
    Down,
    Left,
    Right,
}

impl WheelDirection {
    fn parse(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "wheelscrollup" => Some(Self::Up),
            "wheelscrolldown" => Some(Self::Down),
            "wheelscrollleft" => Some(Self::Left),
            "wheelscrollright" => Some(Self::Right),
            _ => None,
        }
    }
}

/// The keysym a binding's or an app shortcut's key `name` stands for
/// (`NoSymbol` for none): case-insensitive, which gives the lowercase keysym
/// for letters, as the unshifted sym the keyboard filter compares against;
/// a key by its code (`0x41`, XK_A) the same way, through its name. A name
/// with a NUL in it is none: xkbcommon's lookup panics on it, and a config
/// or `app-shortcuts.json` may have one (`"\u0000"`).
pub fn key_by_name(name: &str) -> Keysym {
    if name.contains('\0') {
        return Keysym::NoSymbol;
    }
    let sym = xkb::keysym_from_name(name, xkb::KEYSYM_CASE_INSENSITIVE);
    if sym.raw() == 0 {
        return sym;
    }
    xkb::keysym_from_name(&xkb::keysym_get_name(sym), xkb::KEYSYM_CASE_INSENSITIVE)
}

impl KeyCombo {
    pub(super) fn parse(text: &str, mod_key: ModKey) -> Result<Self, String> {
        let mut parts: Vec<&str> = text.split('+').map(str::trim).collect();
        let key = parts.pop().filter(|k| !k.is_empty());
        let key = key.ok_or_else(|| format!("{text:?} has no key"))?;
        // A modifier alone is a tap of it (`tap_sym`).
        if parts.is_empty() {
            let modifier = match key.to_ascii_lowercase().as_str() {
                "mod" => Some(mod_key),
                name => ModKey::parse(name).ok(),
            };
            if let Some(modifier) = modifier {
                let mut mods = Mods::default();
                mods.add(modifier);
                return Ok(KeyCombo {
                    mods,
                    trigger: Trigger::Key(modifier.tap_sym()),
                });
            }
        }
        let mut mods = Mods::default();
        for part in parts {
            match part.to_ascii_lowercase().as_str() {
                "mod" => mods.add(mod_key),
                "shift" => mods.shift = true,
                name => match ModKey::parse(name) {
                    Ok(key) => mods.add(key),
                    Err(_) => return Err(format!("unknown modifier {part:?} in {text:?}")),
                },
            }
        }
        if let Some(direction) = WheelDirection::parse(key) {
            return Ok(KeyCombo {
                mods,
                trigger: Trigger::Wheel(direction),
            });
        }
        let sym = key_by_name(key);
        if sym.raw() == 0 {
            return Err(format!("unknown key {key:?} in {text:?}"));
        }
        // A press of one of these alone waits to be a tap (`tap_sym`), and
        // is never looked up as a key: "Alt+Alt_R" is the tap "Alt", any
        // other combo with it would never fire.
        if let Some(modifier) = tap_modifier(sym) {
            let mut tap = Mods::default();
            tap.add(modifier);
            if mods != tap {
                return Err(format!(
                    "{key:?} in {text:?} is a modifier, which never fires as a binding's key; \
                     bind \"Alt\", \"Super\" or \"Ctrl\" alone for a tap of one"
                ));
            }
            return Ok(KeyCombo {
                mods,
                trigger: Trigger::Key(modifier.tap_sym()),
            });
        }
        Ok(KeyCombo {
            mods,
            trigger: Trigger::Key(sym),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Spawn(String),
    /// Spawn the configured terminal / launcher (resolved when run, so a
    /// changed `terminal` keeps working with the default binding).
    Terminal,
    Launcher,
    CloseFocused,
    /// End the focused window's app, for one that doesn't answer a close
    /// request (`force_close.rs`).
    ForceClose,
    /// The focused window's menu, from the keyboard (`window_menu.rs`).
    WindowMenu,
    /// Mod+Tab: by recent use (`switcher.rs`); `CycleFocusBack` the other way.
    CycleFocus,
    CycleFocusBack,
    Minimize,
    /// Snap to a half or a quarter of the output (`snap.rs`).
    Snap(Side),
    /// One step on the grid of halves and quarters (`snap::step`).
    SnapToward(Direction),
    /// Undo a snap or a maximize, else bring back the window minimized
    /// last (`Pila::restore_last_minimized`), but over a fullscreen one.
    Restore,
    /// Move by (x, y) / resize by (w, h) logical pixels.
    MoveWindow(i32, i32),
    ResizeWindow(i32, i32),
    Center,
    ToggleMaximize,
    ToggleFullscreen,
    Quit,
    /// Ask first, in the quit dialog (`quit_dialog.rs`).
    ConfirmQuit,
    /// Go to a workspace, or move the focused window there (`workspaces.rs`),
    /// the view going along with it if `true` (`follow`).
    Workspace(WorkspaceTarget),
    MoveToWorkspace(WorkspaceTarget, bool),
    /// Keep the focused window above the others, or on all workspaces
    /// (`stacking.rs`).
    ToggleAlwaysOnTop,
    ToggleAllWorkspaces,
    /// Minimize the workspace's windows, or bring them back (`minimize.rs`).
    ShowDesktop,
    /// Show Pila's shortcuts cheatsheet, or hide it (`shortcuts_view.rs`).
    ShowShortcuts,
    /// Read the config file again now, as a save does after it settles
    /// (`config_reload.rs`).
    ReloadConfig,
    /// Give Pila its keys back from the focused window inhibiting shortcuts
    /// (keyboard-shortcuts-inhibit, an X11 keyboard grab), or give them to
    /// it again (`Pila::toggle_shortcuts_inhibit`).
    ToggleShortcutsInhibit,
    /// Open or close the overview (`overview.rs`).
    Overview(OverviewAction),
    /// Go to another output, or send the focused window there (`stacking.rs`).
    FocusOutput(OutputTarget),
    MoveToOutput(OutputTarget),
    /// Switch the keyboard layout (`keyboard_layout.rs`).
    SwitchLayout(LayoutTarget),
    /// Turn every monitor's display off until any input, or back on
    /// (`output_power.rs`).
    PowerOffMonitors,
    PowerOnMonitors,
    /// Switch to virtual terminal N (Ctrl+Alt+F<N> on a TTY; not configurable).
    ChangeVt(i32),
}

/// What `overview` does: open it if it's closed and close it if it's open,
/// or only one of them (`overview open`, `overview close`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverviewAction {
    Toggle,
    Open,
    Close,
}

/// Which output an output action goes to: by position, around the end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputTarget {
    Next,
    Prev,
}

/// Which keyboard layout `switch-layout` goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutTarget {
    /// Counted from 0 (the config counts from 1).
    Index(usize),
    /// The next / previous one, wrapping around.
    Next,
    Prev,
}

/// Which workspace a workspace action goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkspaceTarget {
    /// Counted from 0 (the config counts from 1).
    Index(usize),
    /// The next / previous one, without wrapping around.
    Next,
    Prev,
    /// The one shown before the active one (`Workspaces::previous`): going
    /// there twice comes back.
    Back,
}

impl WorkspaceTarget {
    /// `1`..`MAX_WORKSPACES`, `next`, `prev` or `back` (after `workspace`).
    fn parse(text: &str) -> Result<Self, String> {
        match text.trim() {
            "next" => Ok(Self::Next),
            "prev" => Ok(Self::Prev),
            "back" => Ok(Self::Back),
            number => match number.parse::<usize>() {
                Ok(n @ 1..=MAX_WORKSPACES) => Ok(Self::Index(n - 1)),
                _ => Err(format!(
                    "unknown workspace {number:?} (1 to {MAX_WORKSPACES}, next, prev or back)"
                )),
            },
        }
    }
}

impl Action {
    /// Whether `pila msg action` may run it with the session locked: what
    /// gets past nothing. Idling locks and then turns the monitors off, and
    /// a lock screen may switch the keyboard layout to type a password.
    pub(crate) fn runs_while_locked(&self) -> bool {
        matches!(
            self,
            Action::PowerOffMonitors | Action::PowerOnMonitors | Action::SwitchLayout(_)
        )
    }

    /// `quit` or `confirm-quit`: neither a client inhibiting shortcuts
    /// nor (in debug builds, to escape a nested session) the lock stops it.
    pub(crate) fn quits(&self) -> bool {
        matches!(self, Action::Quit | Action::ConfirmQuit)
    }

    /// What a window inhibiting shortcuts doesn't get: quitting, and the
    /// way out of its inhibitor.
    pub(crate) fn escapes_inhibitor(&self) -> bool {
        self.quits() || *self == Action::ToggleShortcutsInhibit
    }

    /// `None` for `"none"`, which removes a binding.
    pub(crate) fn parse(text: &str) -> Result<Option<Self>, String> {
        let text = text.trim();
        if let Some(command) = text.strip_prefix("spawn ") {
            return Ok(Some(Action::Spawn(command.trim().to_string())));
        }
        // By its old name ("snap-toward left"; `renamed.rs`).
        if let Some(text) = super::renamed_action(text) {
            return Self::parse(&text);
        }
        // "workspace-next", as Pila's configs had it.
        if let Some(text) = super::spaced_action(text) {
            return Self::parse(&text);
        }
        // "workspace 2", "move-to-workspace 3 follow", ...
        let after = |prefix: &str| {
            text.strip_prefix(prefix)
                .and_then(|rest| rest.strip_prefix(' '))
        };
        if let Some(target) = after("move-to-workspace") {
            let (target, follow) = match target.trim().strip_suffix(" follow") {
                Some(target) => (target, true),
                None => (target, false),
            };
            return WorkspaceTarget::parse(target)
                .map(|t| Some(Action::MoveToWorkspace(t, follow)));
        }
        if let Some(target) = after("workspace") {
            return WorkspaceTarget::parse(target).map(|t| Some(Action::Workspace(t)));
        }
        // "switch-layout next", "switch-layout 2".
        if let Some(target) = text.strip_prefix("switch-layout ") {
            return match target.trim() {
                "next" => Ok(Some(Action::SwitchLayout(LayoutTarget::Next))),
                "prev" => Ok(Some(Action::SwitchLayout(LayoutTarget::Prev))),
                n => match n.parse::<usize>() {
                    Ok(n) if n >= 1 => Ok(Some(Action::SwitchLayout(LayoutTarget::Index(n - 1)))),
                    _ => Err(format!(
                        "switch-layout {n:?}: must be next, prev or a number from 1"
                    )),
                },
            };
        }
        // "snap-toward left", ... ("snap-left" is a named action).
        if let Some(dir) = after("snap-toward") {
            return match dir.trim() {
                "left" => Ok(Some(Action::SnapToward(Direction::Left))),
                "right" => Ok(Some(Action::SnapToward(Direction::Right))),
                "up" => Ok(Some(Action::SnapToward(Direction::Up))),
                "down" => Ok(Some(Action::SnapToward(Direction::Down))),
                other => Err(format!(
                    "snap-toward {other:?}: must be left, right, up or down"
                )),
            };
        }
        // "focus-output next", "move-to-output prev".
        for (prefix, make) in [
            ("move-to-output", Action::MoveToOutput as fn(_) -> _),
            ("focus-output", Action::FocusOutput),
        ] {
            if let Some(target) = after(prefix) {
                return match target.trim() {
                    "next" => Ok(Some(make(OutputTarget::Next))),
                    "prev" => Ok(Some(make(OutputTarget::Prev))),
                    other => Err(format!("{prefix} {other:?}: must be next or prev")),
                };
            }
        }
        // "overview open", "overview close" ("overview" toggles).
        if let Some(what) = text.strip_prefix("overview ") {
            return match what.trim() {
                "open" => Ok(Some(Action::Overview(OverviewAction::Open))),
                "close" => Ok(Some(Action::Overview(OverviewAction::Close))),
                other => Err(format!("overview {other:?}: must be open or close")),
            };
        }
        if text == "none" {
            return Ok(None);
        }
        if let Some((_, action)) = NAMED_ACTIONS.iter().find(|(name, _)| *name == text) {
            return Ok(Some(action.clone()));
        }
        Err(format!("unknown action {text:?} ({})", action_list()))
    }
}

/// The actions a word alone names (`Action::parse`), in the order
/// `action_list` gives them. Adding one here is all parsing needs;
/// `every_action_is_in_the_example_config` makes sure `config.example.toml`
/// lists it too.
pub(super) const NAMED_ACTIONS: &[(&str, Action)] = &[
    ("terminal", Action::Terminal),
    ("launcher", Action::Launcher),
    ("close", Action::CloseFocused),
    ("force-close", Action::ForceClose),
    ("window-menu", Action::WindowMenu),
    ("cycle-focus", Action::CycleFocus),
    ("cycle-focus-back", Action::CycleFocusBack),
    ("minimize", Action::Minimize),
    ("maximize", Action::ToggleMaximize),
    ("fullscreen", Action::ToggleFullscreen),
    ("snap-left", Action::Snap(Side::Left)),
    ("snap-right", Action::Snap(Side::Right)),
    ("snap-top", Action::Snap(Side::Top)),
    ("snap-bottom", Action::Snap(Side::Bottom)),
    ("snap-top-left", Action::Snap(Side::TopLeft)),
    ("snap-top-right", Action::Snap(Side::TopRight)),
    ("snap-bottom-left", Action::Snap(Side::BottomLeft)),
    ("snap-bottom-right", Action::Snap(Side::BottomRight)),
    ("restore", Action::Restore),
    ("move-left", Action::MoveWindow(-KEYBOARD_STEP, 0)),
    ("move-right", Action::MoveWindow(KEYBOARD_STEP, 0)),
    ("move-up", Action::MoveWindow(0, -KEYBOARD_STEP)),
    ("move-down", Action::MoveWindow(0, KEYBOARD_STEP)),
    ("grow-width", Action::ResizeWindow(KEYBOARD_STEP, 0)),
    ("shrink-width", Action::ResizeWindow(-KEYBOARD_STEP, 0)),
    ("grow-height", Action::ResizeWindow(0, KEYBOARD_STEP)),
    ("shrink-height", Action::ResizeWindow(0, -KEYBOARD_STEP)),
    ("center", Action::Center),
    ("toggle-always-on-top", Action::ToggleAlwaysOnTop),
    ("toggle-all-workspaces", Action::ToggleAllWorkspaces),
    ("show-desktop", Action::ShowDesktop),
    ("show-shortcuts", Action::ShowShortcuts),
    ("reload-config", Action::ReloadConfig),
    ("toggle-shortcuts-inhibit", Action::ToggleShortcutsInhibit),
    ("overview", Action::Overview(OverviewAction::Toggle)),
    ("power-off-monitors", Action::PowerOffMonitors),
    ("power-on-monitors", Action::PowerOnMonitors),
    ("quit", Action::Quit),
    ("confirm-quit", Action::ConfirmQuit),
];

/// The actions that take an argument, as written (`Action::parse` reads
/// them by their prefix).
pub(super) const ACTIONS_WITH_ARGUMENT: &[&str] = &[
    "spawn <command>",
    "focus-output <next|prev>",
    "move-to-output <next|prev>",
    "workspace <n|next|prev|back>",
    "move-to-workspace <n|next|prev|back> [follow]",
    "switch-layout <n|next|prev>",
    "snap-toward <left|right|up|down>",
    "overview <open|close>",
];

/// Every action as a config may write it, for messages.
pub(super) fn action_list() -> String {
    let names: Vec<&str> = ACTIONS_WITH_ARGUMENT[..1]
        .iter()
        .copied()
        .chain(NAMED_ACTIONS.iter().map(|(name, _)| *name))
        .chain(ACTIONS_WITH_ARGUMENT[1..].iter().copied())
        .collect();
    format!("{} or none", names.join(", "))
}

/// One example of each kind of action (`Action::examples`, for a test that
/// runs them all: `tests/lock.rs`), from the same table as an exhaustive
/// match, so a new kind of action doesn't build until it's in the table.
macro_rules! action_examples {
    ($($kind:pat => $example:expr,)*) => {
        impl Action {
            pub(crate) fn examples() -> Vec<Action> {
                vec![$($example),*]
            }
        }

        #[allow(dead_code)]
        fn every_kind_of_action_has_an_example(action: &Action) {
            match action {
                $($kind)|* => {}
            }
        }
    };
}

action_examples! {
    Action::Spawn(_) => Action::Spawn("true".into()),
    Action::Terminal => Action::Terminal,
    Action::Launcher => Action::Launcher,
    Action::CloseFocused => Action::CloseFocused,
    Action::ForceClose => Action::ForceClose,
    Action::WindowMenu => Action::WindowMenu,
    Action::CycleFocus => Action::CycleFocus,
    Action::CycleFocusBack => Action::CycleFocusBack,
    Action::Minimize => Action::Minimize,
    Action::Snap(_) => Action::Snap(Side::Left),
    Action::SnapToward(_) => Action::SnapToward(Direction::Up),
    Action::Restore => Action::Restore,
    Action::MoveWindow(..) => Action::MoveWindow(KEYBOARD_STEP, 0),
    Action::ResizeWindow(..) => Action::ResizeWindow(KEYBOARD_STEP, 0),
    Action::Center => Action::Center,
    Action::ToggleMaximize => Action::ToggleMaximize,
    Action::ToggleFullscreen => Action::ToggleFullscreen,
    Action::Quit => Action::Quit,
    Action::ConfirmQuit => Action::ConfirmQuit,
    Action::Workspace(_) => Action::Workspace(WorkspaceTarget::Index(1)),
    Action::MoveToWorkspace(..) => Action::MoveToWorkspace(WorkspaceTarget::Index(1), true),
    Action::ToggleAlwaysOnTop => Action::ToggleAlwaysOnTop,
    Action::ToggleAllWorkspaces => Action::ToggleAllWorkspaces,
    Action::ShowDesktop => Action::ShowDesktop,
    Action::ShowShortcuts => Action::ShowShortcuts,
    Action::ReloadConfig => Action::ReloadConfig,
    Action::ToggleShortcutsInhibit => Action::ToggleShortcutsInhibit,
    Action::Overview(_) => Action::Overview(OverviewAction::Toggle),
    Action::FocusOutput(_) => Action::FocusOutput(OutputTarget::Next),
    Action::MoveToOutput(_) => Action::MoveToOutput(OutputTarget::Next),
    Action::SwitchLayout(_) => Action::SwitchLayout(LayoutTarget::Next),
    Action::PowerOffMonitors => Action::PowerOffMonitors,
    Action::PowerOnMonitors => Action::PowerOnMonitors,
    Action::ChangeVt(_) => Action::ChangeVt(2),
}

/// A `[bindings]` value: the action (`"Mod+X" = "close"`), or a table with
/// it, whether it repeats while the key is held and whether it runs on the
/// lock screen (`"XF86AudioRaiseVolume" = { action = "spawn ...", repeat =
/// true, allow-when-locked = true }`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct BindingFile {
    pub(super) action: String,
    pub(super) repeat: bool,
    pub(super) allow_when_locked: bool,
}

impl<'de> Deserialize<'de> for BindingFile {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Table {
            action: String,
            #[serde(default)]
            repeat: bool,
            #[serde(default, rename = "allow-when-locked")]
            allow_when_locked: bool,
        }

        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = BindingFile;

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("an action, or a table with `action`, `repeat` and `allow-when-locked`")
            }

            fn visit_str<E: serde::de::Error>(self, action: &str) -> Result<BindingFile, E> {
                Ok(BindingFile {
                    action: action.to_string(),
                    repeat: false,
                    allow_when_locked: false,
                })
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                map: A,
            ) -> Result<BindingFile, A::Error> {
                let table = Table::deserialize(serde::de::value::MapAccessDeserializer::new(map))?;
                Ok(BindingFile {
                    action: table.action,
                    repeat: table.repeat,
                    allow_when_locked: table.allow_when_locked,
                })
            }
        }
        deserializer.deserialize_any(Visitor)
    }
}
