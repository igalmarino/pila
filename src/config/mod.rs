//! Configuration: `~/.config/pila/config.toml` (or `$XDG_CONFIG_HOME/pila`,
//! or `--config PATH`), then `PILA_*` environment overrides. See
//! `config.example.toml` for every option; it's `EXAMPLE`, which `main`
//! writes to the default path when nothing is there (`create_default_file`).
//!
//! The defaults are `EXAMPLE`'s active values, and nowhere else: a setting
//! the user's file leaves out is taken from it (`Config::parse_with`), and
//! one neither sets is an error (`need`), not a value written here. Only what
//! depends on the machine (`mod`, `terminal`, the keymap) is worked out here
//! when unset. The default bindings and gestures are `EXAMPLE`'s `[bindings]`
//! and `[gestures]`, which come before the user's (Mod is Super on a TTY and
//! Alt nested, unless configured; see `mod`/`PILA_MOD`), told to users in
//! `docs/MANUAL.md` and the man page, which tests check list every one; the
//! actions are `NAMED_ACTIONS` and `ACTIONS_WITH_ARGUMENT`, which
//! `config.example.toml` lists (checked too).
//! The mouse bindings: Mod+left drag moves a window, Mod+right drag resizes it
//! from the nearest corner. A binding's key may also be a mouse wheel's notch
//! (`WheelScrollDown`, ...: `Trigger::Wheel`, run by `input.rs`).
//!
//! `[bindings]` in the config adds to or replaces the default bindings
//! (`"Mod+Shift+Return" = "spawn kitty -e htop"`, `"Mod+J" = "none"`); the
//! modifiers of a binding must match the pressed ones exactly. The VT switch
//! comes from the keymap (`XF86_Switch_VT_N` keysyms), so it's handled in the
//! keyboard filter and can't be rebound; the mouse bindings aren't
//! configurable yet.
//!
//! A bare modifier (`"Mod"`, `"Super"`, `"Alt"`, `"Ctrl"`) is a tap: it runs
//! when that key is released with no other key, button, scroll, gesture or
//! touch since its press (`input.rs`), never on the press (`action_for`
//! skips modifier keys; `tap_binding` looks taps up).
//!
//! Nested, Alt is the default because a host desktop such as GNOME grabs
//! Super while pila runs inside it.
//!
//! `include` names other files merged under the config file (`with_includes`):
//! a theme a tool writes, such as Noctalia's `[colors]`. Tables merge key by
//! key, the config file's values winning; an included file includes nothing
//! itself, and one that isn't there (yet) is skipped. The reload watches them
//! too (`Config::include_paths`, `config_reload.rs`).

mod bindings;
mod input;
mod look;
mod mode;
mod outputs;
mod paths;
mod renamed;
#[cfg(test)]
mod tests;

pub use bindings::*;
pub use input::*;
pub use look::*;
pub use mode::ModeSpec;
pub use outputs::*;
pub use paths::home;
pub use renamed::{renamed_action, spaced_action, RENAMED};

use paths::{absolute_dir, config_dir, resolve_include};

use crate::edid::Monitor;

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use serde::Deserialize;
use smithay::{
    input::keyboard::{Keysym, ModifiersState},
    utils::Transform,
};
use tracing::{info, warn};

/// The largest `corner-radius` (logical pixels). A window's corners are
/// further limited by its size and the title bar's height (`rounded.rs`).
pub const MAX_CORNER_RADIUS: u32 = 64;

/// The largest `gaps` (logical pixels).
pub const MAX_GAPS: u32 = 128;

/// The most workspaces `workspaces` may ask for.
pub const MAX_WORKSPACES: usize = 32;

/// A TOML error as one line that starts with where and what ("line 3,
/// column 3: unknown field ..."): notifications show only their first lines,
/// and toml's own text starts with a snippet of the file.
fn toml_error(text: &str, err: &toml::de::Error) -> String {
    let message = err.message().trim();
    let place = err.span().map(|span| {
        let before = &text[..span.start.min(text.len())];
        let line = before.matches('\n').count() + 1;
        let column = before.len() - before.rfind('\n').map_or(0, |i| i + 1) + 1;
        format!("line {line}, column {column}: ")
    });
    // A key combination outside [bindings], most likely from taking the `#`
    // off a binding above the table's header: the fields that table expected
    // don't help then.
    let misplaced = message
        .strip_prefix("unknown field `")
        .and_then(|rest| rest.split('`').next())
        .filter(|field| field.contains('+'))
        .map(|field| format!("unknown field `{field}`: key bindings go under [bindings]"));
    let message = misplaced.unwrap_or_else(|| message.to_string());
    format!("{}{message}", place.unwrap_or_default())
}

/// The line an error of `Config::read`'s points to, and a caret under its
/// column ("line 3, column 8: ...", in the config file at `path` or, after
/// its path, a file it includes), for `pila --check-config` to show; `None`
/// for an error that says no place, or a file that can't be read.
pub fn error_snippet(err: &str, path: Option<&Path>) -> Option<String> {
    let at = err.find("line ")?;
    let (file, place) = err.split_at(at);
    let place = place.strip_prefix("line ")?;
    let (line, place) = place.split_once(", column ")?;
    let (column, _) = place.split_once(':')?;
    let (line, column): (usize, usize) = (line.parse().ok()?, column.parse().ok()?);
    let file = match file.strip_suffix(": ") {
        Some(included) => PathBuf::from(included),
        None if file.is_empty() => path?.to_path_buf(),
        None => return None,
    };
    let text = std::fs::read_to_string(file).ok()?;
    let shown = text.lines().nth(line.checked_sub(1)?)?;
    // Columns count bytes (`toml_error`); the caret goes under characters.
    let before = shown.get(..column.saturating_sub(1)).unwrap_or(shown);
    let width = line.to_string().len().max(3);
    Some(format!(
        "{line:>width$} | {shown}\n{:>width$} | {}^",
        "",
        " ".repeat(before.chars().count())
    ))
}

/// `transform` in `[[output]]`: wl_output's names.
pub(crate) fn parse_transform(text: &str) -> Result<Transform, String> {
    Ok(match text {
        "normal" => Transform::Normal,
        "90" => Transform::_90,
        "180" => Transform::_180,
        "270" => Transform::_270,
        "flipped" => Transform::Flipped,
        "flipped-90" => Transform::Flipped90,
        "flipped-180" => Transform::Flipped180,
        "flipped-270" => Transform::Flipped270,
        other => {
            return Err(format!(
                "unknown transform {other:?} (normal, 90, 180, 270, flipped, flipped-90, \
                 flipped-180 or flipped-270)"
            ))
        }
    })
}

/// The name `parse_transform` reads as `transform`.
pub(crate) fn transform_name(transform: Transform) -> &'static str {
    match transform {
        Transform::Normal => "normal",
        Transform::_90 => "90",
        Transform::_180 => "180",
        Transform::_270 => "270",
        Transform::Flipped => "flipped",
        Transform::Flipped90 => "flipped-90",
        Transform::Flipped180 => "flipped-180",
        Transform::Flipped270 => "flipped-270",
    }
}

/// An `[environment]` value as written: the variable's value, or `false` to
/// remove it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(
    untagged,
    expecting = "a string (the variable's value), or false (to remove it)"
)]
enum EnvFile {
    Set(String),
    Remove(bool),
}

/// The variables Pila gives what it starts itself (`Pila::session_env`,
/// `Pila::spawn`), which `[environment]` can't change: the session needs
/// them as they are.
pub const PILA_ENV: [&str; 9] = [
    "WAYLAND_DISPLAY",
    "DISPLAY",
    "XAUTHORITY",
    "XDG_CURRENT_DESKTOP",
    "XDG_SESSION_TYPE",
    "PILA_SOCKET",
    "PILA_OUTPUT",
    "XDG_ACTIVATION_TOKEN",
    "DESKTOP_STARTUP_ID",
];

/// Why `[environment]` can't set or remove `name`, if it can't: Pila sets
/// it itself (`PILA_ENV`, and `[cursor]`'s `XCURSOR_*` when `cursor` sets
/// them) or takes it out of what it starts (`spawn::OTHER_COMPOSITORS_ENV`,
/// the service manager's). Every variable `Pila::spawned_env` and
/// `Pila::spawn` set or remove is one of them (debug builds check).
pub fn pila_owns(name: &str, cursor: &CursorConfig) -> Option<&'static str> {
    use crate::sd_notify::{NOTIFY_FD, NOTIFY_SOCKET};
    if PILA_ENV.contains(&name) {
        Some("Pila sets it itself for what it starts; left as Pila sets it")
    } else if (name == "XCURSOR_THEME" && cursor.theme.is_some())
        || (name == "XCURSOR_SIZE" && cursor.size.is_some())
    {
        Some("[cursor] sets it for what Pila starts; left as [cursor] sets it")
    } else if crate::spawn::OTHER_COMPOSITORS_ENV.contains(&name)
        || [NOTIFY_SOCKET, NOTIFY_FD].contains(&name)
    {
        Some("Pila takes it out of what it starts; left out")
    } else {
        None
    }
}

/// `[environment]`, validated: each variable with its value, `None` to
/// remove it; those Pila sets or removes itself (`pila_owns`) left out,
/// with a warning each.
fn environment(
    entries: BTreeMap<String, EnvFile>,
    cursor: &CursorConfig,
    warnings: &mut Vec<String>,
) -> Result<Vec<(String, Option<String>)>, String> {
    let mut environment = Vec::new();
    for (name, value) in entries {
        if name.is_empty() || name.contains(['=', '\0']) {
            return Err(format!(
                "[environment] {name:?}: a variable's name can't be empty or have \"=\""
            ));
        }
        let value = match value {
            EnvFile::Set(value) if value.contains('\0') => {
                return Err(format!("[environment] {name}: a value can't have a NUL"))
            }
            EnvFile::Set(value) => Some(value),
            EnvFile::Remove(false) => None,
            EnvFile::Remove(true) => {
                return Err(format!(
                    "[environment] {name} = true: a value is a string (\"true\"), or false \
                     to remove the variable"
                ))
            }
        };
        if let Some(why) = pila_owns(&name, cursor) {
            warnings.push(format!("[environment] {name}: {why}"));
            continue;
        }
        environment.push((name, value));
    }
    Ok(environment)
}

/// `user`'s fields, each one it leaves unset taken from `example`'s.
macro_rules! or_example {
    ($user:expr, $example:expr, $Type:ident { $($field:ident),* $(,)? }) => {{
        let (user, example) = ($user, $example);
        $Type { $($field: user.$field.or(example.$field)),* }
    }};
}
use or_example;

/// A setting's value, which the user's file or else `EXAMPLE` sets: there are
/// no defaults in the code, so one neither sets is an error (a test makes
/// sure `EXAMPLE` sets every one).
fn need<T>(value: Option<T>, key: &str) -> Result<T, String> {
    value.ok_or_else(|| {
        format!("{key} isn't set, and the built-in config.example.toml doesn't set it either")
    })
}

/// `render-gpu`: `"auto"` (`None`), or a DRM device's path under
/// `/dev/dri` (a card, a render node, or a `by-path` link): not out of it
/// by `..`, as it's opened through the seat.
fn parse_render_gpu(value: &str) -> Result<Option<std::path::PathBuf>, String> {
    let climbs = |path: &str| {
        std::path::Path::new(path)
            .components()
            .any(|part| part == std::path::Component::ParentDir)
    };
    match value.trim() {
        "auto" => Ok(None),
        path if path.starts_with("/dev/dri/") && !climbs(path) => Ok(Some(path.into())),
        other => Err(format!(
            "render-gpu = {other:?}: \"auto\", or a device under /dev/dri \
             (such as \"/dev/dri/by-path/pci-0000:01:00.0-card\")"
        )),
    }
}

/// `value` of `key` if it's within `range`; else an error that says the
/// range, in `unit` ("pixels"; empty: none).
fn in_range<T: PartialOrd + std::fmt::Display>(
    value: T,
    key: &str,
    range: std::ops::RangeInclusive<T>,
    unit: &str,
) -> Result<T, String> {
    if range.contains(&value) {
        return Ok(value);
    }
    let unit = if unit.is_empty() {
        String::new()
    } else {
        format!(" {unit}")
    };
    Err(format!(
        "{key} = {value}: must be {} to {}{unit}",
        range.start(),
        range.end()
    ))
}

/// The file's layout, before validation: everything optional, as the user's
/// file may leave anything out (`EXAMPLE` fills it in).
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
struct ConfigFile {
    /// Files merged under this one (`with_includes`).
    include: Option<Vec<String>>,
    #[serde(rename = "mod")]
    mod_key: Option<String>,
    terminal: Option<String>,
    launcher: Option<String>,
    autostart: Option<Vec<String>>,
    keyboard: KeyboardFile,
    default_bindings: Option<bool>,
    bindings: BTreeMap<String, BindingFile>,
    gestures: BTreeMap<String, String>,
    output: Vec<OutputFile>,
    input: InputFile,
    workspaces: Option<usize>,
    corner_radius: Option<u32>,
    rounded_corners: Option<crate::rounded::Corners>,
    button_layout: Option<String>,
    icon_theme: Option<String>,
    gaps: Option<u32>,
    other_gpus: Option<bool>,
    render_gpu: Option<String>,
    direct_scanout: Option<bool>,
    tearing: Option<bool>,
    render_late: Option<bool>,
    tool_configs: Option<bool>,
    shadow: ShadowFile,
    colors: ColorsFile,
    animations: AnimationsFile,
    cursor: CursorFile,
    xwayland: XwaylandFile,
    overview: OverviewFile,
    idle: IdleFile,
    wallpaper: WallpaperFile,
    environment: BTreeMap<String, EnvFile>,
    /// `[permissions]` and `[[permission]]` in 1.0.0-beta.1, their old names.
    #[serde(alias = "permissions")]
    capture: CaptureFile,
    #[serde(rename = "capture-rule", alias = "permission")]
    capture_rules: Vec<CaptureRuleFile>,
    #[serde(rename = "window-rule")]
    window_rules: Vec<crate::rules::WindowRuleFile>,
    #[serde(rename = "layer-rule")]
    layer_rules: Vec<crate::rules::LayerRule>,
}

/// The `[xwayland]` `idle-timeout`s Pila takes, in seconds.
pub const XWAYLAND_IDLE_TIMEOUTS: std::ops::RangeInclusive<u32> = 1..=3600;

/// `[xwayland]`: how Pila runs Xwayland (`xwayland.rs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct XwaylandConfig {
    /// X11 apps can run: an X display is reserved for them and Xwayland
    /// started when one connects. Off, nothing X is set up, and turned off
    /// while Xwayland runs it stays for its apps but isn't started again.
    pub enabled: bool,
    /// Stop Xwayland this long after its last X11 client leaves (it starts
    /// again with the next one). Unset, it runs until Pila exits once
    /// started.
    pub idle_timeout: Option<u32>,
}

/// `[xwayland]` as written.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
struct XwaylandFile {
    enabled: Option<bool>,
    idle_timeout: Option<u32>,
}

impl XwaylandFile {
    fn or_example(self, example: Self) -> Self {
        or_example!(
            self,
            example,
            XwaylandFile {
                enabled,
                idle_timeout
            }
        )
    }

    fn validate(self) -> Result<XwaylandConfig, String> {
        if let Some(seconds) = self.idle_timeout {
            in_range(
                seconds,
                "xwayland.idle-timeout",
                XWAYLAND_IDLE_TIMEOUTS,
                "seconds",
            )?;
        }
        Ok(XwaylandConfig {
            enabled: need(self.enabled, "xwayland.enabled")?,
            idle_timeout: self.idle_timeout,
        })
    }
}

/// `[overview]` (`overview.rs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OverviewConfig {
    /// The pointer pushed into a corner of the screen opens it (or closes
    /// it).
    pub hot_corner: bool,
    /// Which corner.
    pub hot_corner_position: Corner,
    /// How far (logical pixels of motion) the pointer must be pushed past
    /// the corner before it counts; 0: reaching it is enough.
    pub hot_corner_pressure: u32,
    /// How long (milliseconds) the pointer must stay in the corner.
    pub hot_corner_delay: u32,
    /// Where on a window's top edge its close button goes.
    pub close_button_position: ClosePosition,
}

/// Where on a window's top edge the overview puts its close button
/// (`close-button-position`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ClosePosition {
    TopLeft,
    TopCenter,
    TopRight,
}

/// A corner of the screen (`hot-corner-position`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl Corner {
    /// Which way out of the screen the corner is: -1 or 1 on each axis.
    pub fn outward(self) -> (f64, f64) {
        match self {
            Corner::TopLeft => (-1.0, -1.0),
            Corner::TopRight => (1.0, -1.0),
            Corner::BottomLeft => (-1.0, 1.0),
            Corner::BottomRight => (1.0, 1.0),
        }
    }
}

/// `hot-corner-pressure`'s range, in logical pixels.
pub const HOT_CORNER_PRESSURES: std::ops::RangeInclusive<u32> = 0..=2000;
/// `hot-corner-delay`'s range, in milliseconds.
pub const HOT_CORNER_DELAYS: std::ops::RangeInclusive<u32> = 0..=5000;

/// `[overview]` as written.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
struct OverviewFile {
    hot_corner: Option<bool>,
    hot_corner_position: Option<Corner>,
    hot_corner_pressure: Option<u32>,
    hot_corner_delay: Option<u32>,
    close_button_position: Option<ClosePosition>,
}

impl OverviewFile {
    fn or_example(self, example: Self) -> Self {
        or_example!(
            self,
            example,
            OverviewFile {
                hot_corner,
                hot_corner_position,
                hot_corner_pressure,
                hot_corner_delay,
                close_button_position
            }
        )
    }

    fn validate(self) -> Result<OverviewConfig, String> {
        let key = "overview.hot-corner-pressure";
        let pressure = in_range(
            need(self.hot_corner_pressure, key)?,
            key,
            HOT_CORNER_PRESSURES,
            "pixels",
        )?;
        let key = "overview.hot-corner-delay";
        let delay = in_range(
            need(self.hot_corner_delay, key)?,
            key,
            HOT_CORNER_DELAYS,
            "milliseconds",
        )?;
        Ok(OverviewConfig {
            hot_corner: need(self.hot_corner, "overview.hot-corner")?,
            hot_corner_position: need(self.hot_corner_position, "overview.hot-corner-position")?,
            hot_corner_pressure: pressure,
            hot_corner_delay: delay,
            close_button_position: need(
                self.close_button_position,
                "overview.close-button-position",
            )?,
        })
    }
}

/// `[capture]`, validated (`permissions.rs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptureConfig {
    /// Enforce screen capture permissions for direct Wayland capture protocols.
    pub enforce: bool,
    /// Light a monitor's top edge while it's captured (`capture_indicator.rs`).
    pub indicator: bool,
    /// Show what's captured in the system tray, with a Stop for each (`tray.rs`).
    pub tray: bool,
}

/// `[capture]` as written.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
struct CaptureFile {
    enforce: Option<bool>,
    indicator: Option<bool>,
    tray: Option<bool>,
}

impl CaptureFile {
    fn or_example(self, example: Self) -> Self {
        or_example!(
            self,
            example,
            CaptureFile {
                enforce,
                indicator,
                tray
            }
        )
    }

    fn validate(self) -> Result<CaptureConfig, String> {
        Ok(CaptureConfig {
            enforce: need(self.enforce, "capture.enforce")?,
            indicator: need(self.indicator, "capture.indicator")?,
            tray: need(self.tray, "capture.tray")?,
        })
    }
}

/// What a `[[capture-rule]]` decides for matching executables.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CaptureAccess {
    Allow,
    Ask,
    Deny,
}

/// A validated `[[capture-rule]]` (`permissions.rs`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureRule {
    /// Executable path pattern (`*` wildcards).
    pub executable: String,
    pub access: CaptureAccess,
}

/// `[[capture-rule]]` as written.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
struct CaptureRuleFile {
    executable: Option<String>,
    access: Option<CaptureAccess>,
}

impl CaptureRuleFile {
    fn validate(self, index: usize) -> Result<CaptureRule, String> {
        let executable = self
            .executable
            .filter(|e| !e.trim().is_empty())
            .ok_or_else(|| {
                format!("capture-rule {index}: no executable (e.g. executable = \"/usr/bin/grim\")")
            })?;
        let access = self
            .access
            .ok_or_else(|| format!("capture-rule {index}: no access (allow, ask or deny)"))?;
        Ok(CaptureRule { executable, access })
    }
}

/// A time in seconds as written, or `false` for never.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(
    untagged,
    expecting = "a time in seconds (e.g. 600), or false for never"
)]
enum SecondsFile {
    Never(bool),
    Seconds(u32),
}

/// `[idle]` as written: an old file's. Turning the monitors off after a
/// while is swayidle's job (the example's `autostart`); the key is still
/// read, so such a file keeps working, and a time in it gets a warning.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
struct IdleFile {
    monitors_off: Option<SecondsFile>,
}

impl IdleFile {
    /// The warning for a time Pila no longer acts on, with the swayidle
    /// command that does it.
    fn warning(&self) -> Option<String> {
        let seconds = match self.monitors_off? {
            SecondsFile::Never(false) => return None,
            SecondsFile::Never(true) => 600,
            SecondsFile::Seconds(seconds) => seconds,
        };
        Some(format!(
            "idle.monitors-off: Pila no longer turns the monitors off itself, swayidle does: \
             remove [idle] and put \"swayidle -w timeout {seconds} 'pila msg action \
             power-off-monitors'\" in `autostart` (the example's also locks the screen)"
        ))
    }
}

/// `[wallpaper]` as written: an old file's. The wallpaper is swaybg's job
/// (`autostart`); the section is still read, so such a file keeps working,
/// and an image in it gets a warning with the swaybg line that draws it.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
struct WallpaperFile {
    image: Option<String>,
    fit: Option<String>,
}

impl WallpaperFile {
    fn warning(&self) -> Option<String> {
        let image = self.image.as_deref().filter(|image| !image.is_empty())?;
        // `~/` outside the quotes, for the shell to expand.
        let (tilde, path) = match image.strip_prefix("~/") {
            Some(rest) => ("~/", rest),
            None => ("", image),
        };
        let quoted = format!("{tilde}'{}'", path.replace('\'', r"'\''"));
        // swaybg's modes have the names `fit` took.
        let mode = self.fit.as_deref().unwrap_or("fill");
        Some(format!(
            "[wallpaper]: Pila no longer draws the wallpaper, swaybg does: remove [wallpaper] \
             and put \"swaybg -i {quoted} -m {mode}\" in `autostart`"
        ))
    }
}

#[derive(Debug, Clone)]
pub struct Config {
    pub mod_key: ModKey,
    /// The Mod used when neither the file nor `PILA_MOD` sets one (depends on
    /// the backend; kept so a reload parses the same way).
    pub default_mod: ModKey,
    /// `None`: the first of `TERMINALS` that is installed (`terminal_command`).
    pub terminal: Option<String>,
    /// `None`: no launcher (`launcher = ""`; unset, `EXAMPLE`'s
    /// `fuzzel`).
    pub launcher: Option<String>,
    /// Commands run at startup, before `-c`'s (unset, `EXAMPLE`'s
    /// `waybar`).
    pub autostart: Vec<String>,
    /// `autostart` is `EXAMPLE`'s: the file leaves it out or has the example's
    /// list as it is (a file Pila wrote from it, or from an earlier one:
    /// `EARLIER_EXAMPLE_AUTOSTARTS`). `-c` doesn't run it: a
    /// greeter's or a kiosk's file gets no bar or idle daemon, on its first
    /// run or any later one.
    pub autostart_is_example: bool,
    pub keyboard: KeyboardConfig,
    pub bindings: Vec<Binding>,
    /// Touchpad swipes pila handles (the others reach the clients).
    pub gestures: Vec<(Gesture, Action)>,
    pub outputs: Vec<OutputConfig>,
    pub input: InputConfig,
    /// How many workspaces there are (`workspaces.rs`).
    pub workspaces: usize,
    /// Window corner radius in logical pixels; 0 is square (`rounded.rs`).
    pub corner_radius: u32,
    /// Which of a window's corners it rounds: the top ones (as GTK's own
    /// windows) or all four.
    pub rounded_corners: crate::rounded::Corners,
    /// Which title bar buttons are at which end (`button-layout`).
    pub button_layout: crate::decoration::ButtonLayout,
    /// The icon theme of the apps' icons in title bars (`icon-theme`,
    /// `app_icons.rs`).
    pub icon_theme: String,
    /// Room around maximized windows, and around and between snapped ones,
    /// in logical pixels (`snap::side_rect`, `snap::gapped`).
    pub gaps: u32,
    /// Whether monitors on the seat's other GPUs are used, drawn on the
    /// primary and copied over (`udev/secondary.rs`). Off in `EXAMPLE`:
    /// untried on real hardware.
    pub other_gpus: bool,
    /// The GPU that renders, as `render-gpu` names it: `None` for `auto`
    /// (`udev/primary.rs` picks one). Read at startup.
    pub render_gpu: Option<std::path::PathBuf>,
    /// Whether a client's buffer that is all an output shows (a fullscreen
    /// video or game) goes to the screen as it is, with no frame of Pila's
    /// own (`udev/draw.rs::frame_flags`).
    pub direct_scanout: bool,
    /// Whether a fullscreen window that asks for it (wp-tearing-control: a
    /// game with vsync off) has its frames shown at once, torn, rather than at
    /// the next vblank (`tearing.rs`).
    pub tearing: bool,
    /// Whether a frame is drawn as close to its vblank as it safely can be,
    /// for less latency (`udev/render_late.rs`).
    pub render_late: bool,
    /// Whether Pila writes its own configuration for the tools it starts
    /// where the user has none, at startup (`tool_configs.rs`).
    pub tool_configs: bool,
    pub shadow: ShadowConfig,
    pub colors: Colors,
    /// Which animations play and how long they last (`animation.rs`).
    pub animations: AnimationsConfig,
    /// `[cursor]`: shake to find it.
    pub cursor: CursorConfig,
    /// `[xwayland]`: stopping it when unused.
    pub xwayland: XwaylandConfig,
    /// `[overview]`: how it opens besides its binding (`overview.rs`).
    pub overview: OverviewConfig,
    /// `[capture]` and `[[capture-rule]]`: screen capture permissions
    /// (`permissions.rs`).
    pub capture: CaptureConfig,
    pub capture_rules: Vec<CaptureRule>,
    /// `[[window-rule]]` and `[[layer-rule]]`, in order (`rules.rs`).
    pub window_rules: Vec<crate::rules::WindowRule>,
    pub layer_rules: Vec<crate::rules::LayerRule>,
    /// Mistakes that leave the file valid but surely not doing what was
    /// meant (an `[[output]]` named twice): shown by `--check-config` and in
    /// a notification when it's loaded.
    pub warnings: Vec<String>,
    /// `[environment]`: variables for everything Pila starts, set (`Some`)
    /// or removed (`None`), before Pila's own (`pila_owns`).
    pub environment: Vec<(String, Option<String>)>,
}

/// Terminals tried in order when `terminal` isn't set.
pub const TERMINALS: &[&str] = &[
    "kitty",
    "foot",
    "alacritty",
    "ghostty",
    "wezterm",
    "konsole",
    "gnome-terminal",
    "xterm",
];

/// Whether `program` is an executable file in a `PATH` directory.
pub(crate) fn in_path(program: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|dir| {
        std::fs::metadata(dir.join(program))
            .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
    })
}

/// A non-empty `PILA_*` environment variable.
fn env_override(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

impl Default for Config {
    /// `EXAMPLE` as it is.
    #[expect(clippy::expect_used, reason = "the built-in example; a test parses it")]
    fn default() -> Self {
        Self::from_toml("", &|_| None).expect("the example is valid")
    }
}

/// `config.example.toml`: every option, the defaults active and the examples
/// commented out. It's the only place the defaults are written: what a user's
/// file leaves out is taken from it (`Config::parse_with`). Pila writes it to
/// the default path when nothing is there (`create_default_file`).
pub const EXAMPLE: &str = include_str!("../../config.example.toml");

/// `EXAMPLE` as a file, parsed once.
fn example_parsed() -> &'static ConfigFile {
    static PARSED: std::sync::OnceLock<ConfigFile> = std::sync::OnceLock::new();
    // Tested to parse (`example_config_is_valid`).
    PARSED.get_or_init(|| toml::from_str(EXAMPLE).unwrap_or_default())
}

/// Every `autostart` list `EXAMPLE` had before, a release's or a build's
/// between releases (`scripts/install` installs from a checkout): the files
/// Pila wrote from it (`create_default_file`) still hold them, and `-c`
/// leaves them out as it does the current one's
/// (`Config::autostart_is_example`). When the example's list changes, the
/// one it had goes here (`the_examples_autostart_is_the_one_known`).
const EARLIER_EXAMPLE_AUTOSTARTS: &[&[&str]] = &[
    // v0.7.
    &["pila-bar"],
    // Builds between v0.7 and v0.8 (but their `["waybar"]` alone, a list
    // users write as their own: `-c` runs it).
    &["pila-bar", "pila-switcher"],
    &["pila-wallpaper", "pila-bar", "pila-switcher"],
    &[
        "waybar",
        "mako",
        "swayidle -w timeout 300 'swaylock -f' timeout 600 'pila msg action power-off-monitors' before-sleep 'swaylock -f'",
    ],
    // v0.8 to v0.9.
    &[
        "swaybg",
        "waybar",
        "mako",
        "swayidle -w timeout 300 'swaylock -f' timeout 600 'pila msg action power-off-monitors' before-sleep 'swaylock -f'",
    ],
];

/// `EXAMPLE`'s own `autostart` commands: the defaults, which a file made from
/// it (`create_default_file`) holds too, as opposed to commands the user
/// chose (`Pila::autostart_installed`).
pub fn example_autostart() -> &'static [String] {
    example_parsed().autostart.as_deref().unwrap_or_default()
}

/// Whether `command` is, as written, one of the `autostart` commands
/// `EXAMPLE` has or had (`EARLIER_EXAMPLE_AUTOSTARTS`): a default a file
/// made from it holds, as opposed to a command the user chose
/// (`Pila::autostart_installed`).
pub fn is_example_autostart(command: &str) -> bool {
    example_autostart().iter().any(|c| c == command)
        || EARLIER_EXAMPLE_AUTOSTARTS
            .iter()
            .any(|list| list.contains(&command))
}

/// Whether `command` is, as written, one of `EXAMPLE`'s own commands: its
/// `launcher`, one of its `autostart` or one of its `[bindings]` spawns (the
/// lock key's swaylock: `tool_configs::with_configs`).
pub fn is_example_command(command: &str) -> bool {
    let example = example_parsed();
    let spawns = (example.bindings.values())
        .filter_map(|binding| binding.action.trim().strip_prefix("spawn "));
    example.launcher.as_deref() == Some(command)
        || example_autostart().iter().any(|c| c == command)
        || spawns.map(str::trim).any(|c| c == command)
}

/// Write `EXAMPLE` to `path`, creating its directories, unless something is
/// there already (a file, or a symlink, even a broken one). `Ok(true)` when it
/// wrote it.
pub fn create_default_file(path: &Path) -> std::io::Result<bool> {
    use std::io::Write;
    if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    // `create_new` (O_EXCL): never over what's there, a link included, even
    // one whose file isn't there yet (it's the user's).
    let mut file = match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
    {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => return Ok(false),
        Err(err) => return Err(err),
    };
    file.write_all(EXAMPLE.as_bytes())?;
    Ok(true)
}

/// The user's configuration directory: `$XDG_CONFIG_HOME`, else `~/.config`.
pub fn config_home() -> Option<PathBuf> {
    absolute_dir(std::env::var_os("XDG_CONFIG_HOME"))
        .or_else(|| home().map(|home| home.join(".config")))
}

/// A config file merged with what it includes (`with_includes`).
struct WithIncludes {
    file: ConfigFile,
    /// What an included file sets that the config file sets all of too
    /// (`overridden`).
    warnings: Vec<String>,
}

/// The config file `text` (at `path`) merged over the files its `include`
/// names, in order. Tables merge key by key; any other value, an array too,
/// is the config file's if it has one, else the last included file's. Each
/// file is checked on its own first, for errors that say where they are.
fn with_includes(text: &str, path: Option<&Path>) -> Result<WithIncludes, String> {
    let file: ConfigFile = toml::from_str(text).map_err(|err| toml_error(text, &err))?;
    let mut main: toml::Table = toml::from_str(text).map_err(|err| toml_error(text, &err))?;
    let mut warnings = old_names(&main, "");
    new_names(&mut main);
    let names = file.include.clone().unwrap_or_default();
    if names.is_empty() {
        return Ok(WithIncludes { file, warnings });
    }
    let dir = config_dir(path);
    let mut merged = toml::Table::new();
    for name in &names {
        let included = resolve_include(&dir, name);
        let shown = included.display().to_string();
        let text = match read_include(&included) {
            Ok(text) => text,
            // scripts/check reads these two lines, from `pila --check-config`
            // with `RUST_LOG=pila::config=info`, for the files a config includes.
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                info!(path = %shown, "included config file not there (yet); skipped");
                continue;
            }
            Err(err) => return Err(format!("include: can't read {shown}: {err}")),
        };
        info!(path = %shown, "loading included config");
        let checked: ConfigFile =
            toml::from_str(&text).map_err(|err| format!("{shown}: {}", toml_error(&text, &err)))?;
        if checked.include.is_some() {
            return Err(format!(
                "{shown}: include: an included file can't include others"
            ));
        }
        let mut table: toml::Table =
            toml::from_str(&text).map_err(|err| format!("{shown}: {}", toml_error(&text, &err)))?;
        warnings.extend(old_names(&table, &format!("{shown}: ")));
        new_names(&mut table);
        for key in overridden(&table, &main) {
            warnings.push(format!(
                "{shown}: the config file sets everything it sets in {key}, and the config file \
                 wins: comment those lines out there for the included file to apply"
            ));
        }
        merge_tables(&mut merged, table);
    }
    merge_tables(&mut merged, main);
    let file = toml::Value::Table(merged)
        .try_into::<ConfigFile>()
        .map_err(|err| format!("with what it includes: {}", err.message().trim()))?;
    Ok(WithIncludes { file, warnings })
}

/// A warning for each key or table `table` (a file's, `shown` before what's
/// said) names by its old name (`renamed.rs`).
fn old_names(table: &toml::Table, shown: &str) -> Vec<String> {
    let has = |value: &toml::Value, key: &str| match value {
        toml::Value::Table(table) => table.contains_key(key),
        toml::Value::Array(items) => items
            .iter()
            .any(|item| item.as_table().is_some_and(|t| t.contains_key(key))),
        _ => false,
    };
    renamed::RENAMED
        .iter()
        .filter_map(|(at, name, old)| {
            let (old, name) = if at.is_empty() {
                // A table of the file's own, as its header has it.
                match table.get(*old)? {
                    toml::Value::Array(_) => (format!("[[{old}]]"), format!("[[{name}]]")),
                    _ => (format!("[{old}]"), format!("[{name}]")),
                }
            } else {
                table.get(*at).filter(|value| has(value, old))?;
                (format!("[{at}] {old}"), name.to_string())
            };
            Some(format!(
                "{shown}{old} is now called {name}: rename it, as the old name may stop \
                 working in a later release"
            ))
        })
        .collect()
}

/// `table`'s renamed keys and tables (`renamed.rs`) by their new names,
/// before files merge: an include that names one by its old name and the
/// config file by its new (Pila Settings writes it so) set one key, the
/// later file's, not two that serde takes for one field twice. Each file
/// alone was checked not to name both. Not those in an array of tables,
/// which is one file's whole.
fn new_names(table: &mut toml::Table) {
    let rename = |table: &mut toml::Table, old: &str, name: &str| {
        if let Some(value) = table.remove(old) {
            table.insert(name.to_owned(), value);
        }
    };
    for (at, name, old) in renamed::RENAMED {
        if at.is_empty() {
            rename(table, old, name);
        } else if let Some(toml::Value::Table(table)) = table.get_mut(*at) {
            rename(table, old, name);
        }
    }
}

/// A warning for an action written by its old name (`renamed.rs`), bound
/// to `bound` (`binding "Mod+Left"`).
fn old_action(bound: &str, action: &str) -> Option<String> {
    let new = renamed_action(action)?;
    Some(format!(
        "{bound}: {action:?} is now written {new:?}: rename it, as the old name may stop \
         working in a later release"
    ))
}

/// An included file's text, if it's one to trust as the config file is (it
/// may name commands to run): a regular file (a FIFO would block on read),
/// root's or the user's, that others may not write in (`trusted_include`).
fn read_include(path: &Path) -> std::io::Result<String> {
    use std::io::Read;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)?;
    let metadata = file.metadata()?;
    // SAFETY: geteuid and getegid have no failure modes or preconditions.
    let (uid, gid) = unsafe { (libc::geteuid(), libc::getegid()) };
    if let Err(why) = trusted_include(
        metadata.is_file(),
        metadata.uid(),
        metadata.gid(),
        metadata.mode(),
        (uid, gid),
    ) {
        return Err(std::io::Error::other(why));
    }
    let mut text = String::new();
    file.read_to_string(&mut text)?;
    Ok(text)
}

/// Whether an included file of `owner` and `group`, with `mode`, may be
/// read by the user `me` (uid, gid), else why not. Writable by the group
/// only if that's the user's own group (a umask of 002 makes it so).
fn trusted_include(
    is_file: bool,
    owner: u32,
    group: u32,
    mode: u32,
    me: (u32, u32),
) -> Result<(), &'static str> {
    if !is_file {
        return Err("it isn't a regular file");
    }
    if owner != 0 && owner != me.0 {
        return Err("it belongs to another user");
    }
    if mode & 0o002 != 0 || (mode & 0o020 != 0 && group != me.1) {
        return Err("others may write in it; make it yours alone (chmod go-w)");
    }
    Ok(())
}

/// The top-level entries of an included file (`[colors]`, `terminal`) that
/// the config file `main` overrides whole: every value it sets, `main` sets
/// too. The `config.toml` Pila writes on first start sets every default, so
/// an `include` added to it does nothing until its lines are commented out.
fn overridden(included: &toml::Table, main: &toml::Table) -> Vec<String> {
    /// Whether every value `value` holds is set in `main`'s `value`.
    fn covered(value: &toml::Value, main: Option<&toml::Value>) -> bool {
        match (value, main) {
            (toml::Value::Table(table), Some(toml::Value::Table(main))) => table
                .iter()
                .all(|(key, value)| covered(value, main.get(key))),
            (toml::Value::Table(_), _) => false,
            (_, main) => main.is_some(),
        }
    }
    included
        .iter()
        .filter(|(_, value)| !matches!(value, toml::Value::Table(t) if t.is_empty()))
        .filter(|(key, value)| covered(value, main.get(*key)))
        .map(|(key, value)| match value {
            toml::Value::Table(_) => format!("[{key}]"),
            _ => format!("`{key}`"),
        })
        .collect()
}

/// `over` merged into `base`: tables key by key, anything else `over`'s.
/// But `[bindings]`' entries: each is one binding, `over`'s whole (none of
/// `base`'s `allow-when-locked` or `repeat` left on another file's action).
fn merge_tables(base: &mut toml::Table, over: toml::Table) {
    for (key, value) in over {
        match (base.get_mut(&key), value) {
            (Some(toml::Value::Table(base)), toml::Value::Table(over)) if key == "bindings" => {
                base.extend(over);
            }
            (Some(toml::Value::Table(base)), toml::Value::Table(over)) => merge_tables(base, over),
            (_, value) => {
                base.insert(key, value);
            }
        }
    }
}

impl Config {
    /// The config file pila reads without `--config`.
    pub fn default_path() -> Option<PathBuf> {
        Some(config_home()?.join("pila/config.toml"))
    }

    /// The file pila reads: `explicit` (`--config`) or the default path.
    pub fn path(explicit: Option<&Path>) -> Option<PathBuf> {
        explicit.map(Path::to_path_buf).or_else(Self::default_path)
    }

    /// Read `path`, the files its `include` names merged under it, and apply
    /// `PILA_*` overrides. A missing file means the defaults; an unreadable
    /// or invalid one is an error.
    pub fn read(path: Option<&Path>, default_mod: ModKey) -> Result<Self, String> {
        let text = match path {
            Some(path) => match std::fs::read_to_string(path) {
                Ok(text) => {
                    info!(path = %path.display(), "loading config");
                    text
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
                Err(err) => return Err(format!("can't read {}: {err}", path.display())),
            },
            None => String::new(),
        };
        if text.is_empty() {
            info!("no config file; using the defaults (see config.example.toml)");
        }
        let merged = with_includes(&text, path)?;
        let mut config = Self::from_file(merged.file, EXAMPLE, &env_override, default_mod)?;
        config.warnings.extend(merged.warnings);
        Ok(config)
    }

    /// The files the config at `path` includes, resolved, as far as `include`
    /// can be read from it: what the reload watches, an invalid config's too
    /// (fixing an included file then reloads).
    pub fn include_paths(path: &Path) -> Vec<PathBuf> {
        /// `include` alone, whatever else the file holds.
        #[derive(Deserialize)]
        struct IncludeOnly {
            #[serde(default)]
            include: Vec<String>,
        }
        let Ok(text) = std::fs::read_to_string(path) else {
            return Vec::new();
        };
        let Ok(file) = toml::from_str::<IncludeOnly>(&text) else {
            return Vec::new();
        };
        let dir = config_dir(Some(path));
        let names = file.include.iter();
        names.map(|name| resolve_include(&dir, name)).collect()
    }

    /// `read` at startup: an invalid file is logged and ignored, since a typo
    /// shouldn't leave you without a desktop. The error comes back too, to be
    /// shown once there's a desktop to show it on.
    pub fn load(path: Option<&Path>, default_mod: ModKey) -> (Self, Option<String>) {
        match Self::read(path, default_mod) {
            Ok(config) => (config, None),
            Err(err) => {
                warn!(%err, "invalid config; using defaults");
                // An environment variable may be what's wrong (`PILA_MOD`):
                // then without them, still with the backend's Mod.
                let config = Self::parse("", &env_override, default_mod)
                    .or_else(|_| Self::parse("", &|_| None, default_mod))
                    .unwrap_or_default();
                (config, Some(err))
            }
        }
    }

    /// Parse a config file's contents with Alt as the default Mod; `env`
    /// looks up `PILA_*` overrides.
    pub fn from_toml(text: &str, env: &dyn Fn(&str) -> Option<String>) -> Result<Self, String> {
        Self::parse(text, env, ModKey::Alt)
    }

    /// `from_toml` with the Mod to use when none is configured.
    pub fn parse(
        text: &str,
        env: &dyn Fn(&str) -> Option<String>,
        default_mod: ModKey,
    ) -> Result<Self, String> {
        Self::parse_with(text, EXAMPLE, env, default_mod)
    }

    /// `parse` with `example` for the defaults: every setting `text` leaves
    /// out is `example`'s, and the bindings and gestures are `example`'s and
    /// then `text`'s.
    fn parse_with(
        text: &str,
        example: &str,
        env: &dyn Fn(&str) -> Option<String>,
        default_mod: ModKey,
    ) -> Result<Self, String> {
        let file: ConfigFile = toml::from_str(text).map_err(|err| toml_error(text, &err))?;
        Self::from_file(file, example, env, default_mod)
    }

    /// `parse_with` for a file already parsed (and merged with what it
    /// includes: `with_includes`).
    fn from_file(
        file: ConfigFile,
        example: &str,
        env: &dyn Fn(&str) -> Option<String>,
        default_mod: ModKey,
    ) -> Result<Self, String> {
        let example: ConfigFile = toml::from_str(example).map_err(|err| {
            format!(
                "the built-in config.example.toml: {}",
                toml_error(example, &err)
            )
        })?;

        let mod_key = match env("PILA_MOD").or(file.mod_key).or(example.mod_key) {
            Some(name) => ModKey::parse(&name)?,
            None => default_mod,
        };
        let terminal = env("PILA_TERMINAL").or(file.terminal).or(example.terminal);
        // "" (or blank) is none.
        let launcher = env("PILA_LAUNCHER")
            .or(file.launcher)
            .or(example.launcher)
            .filter(|launcher| !launcher.trim().is_empty());
        // Unset in both: nothing to start.
        // Left out, or the example's list as it is (a file Pila made from it,
        // this release or an earlier one): the example's, whatever the file.
        let autostart_is_example = match &file.autostart {
            None => true,
            Some(list) => {
                file.autostart == example.autostart
                    || EARLIER_EXAMPLE_AUTOSTARTS
                        .iter()
                        .any(|earlier| list == earlier)
            }
        };
        let autostart = file.autostart.or(example.autostart).unwrap_or_default();

        let workspaces = in_range(
            need(file.workspaces.or(example.workspaces), "workspaces")?,
            "workspaces",
            1..=MAX_WORKSPACES,
            "",
        )?;
        let corner_radius = in_range(
            need(
                file.corner_radius.or(example.corner_radius),
                "corner-radius",
            )?,
            "corner-radius",
            0..=MAX_CORNER_RADIUS,
            "",
        )?;
        let gaps = in_range(
            need(file.gaps.or(example.gaps), "gaps")?,
            "gaps",
            0..=MAX_GAPS,
            "",
        )?;
        let rounded_corners = need(
            file.rounded_corners.or(example.rounded_corners),
            "rounded-corners",
        )?;
        let button_layout = crate::decoration::ButtonLayout::parse(&need(
            file.button_layout.or(example.button_layout),
            "button-layout",
        )?)?;
        let icon_theme = need(file.icon_theme.or(example.icon_theme), "icon-theme")?;
        if !crate::desktop_entry::is_file_name(&icon_theme) {
            return Err(format!(
                "icon-theme = {icon_theme:?} isn't a theme's name: the name of its directory in \
                 /usr/share/icons, like \"Adwaita\""
            ));
        }
        let flag = |user: Option<bool>, example: Option<bool>, key| need(user.or(example), key);
        let other_gpus = flag(file.other_gpus, example.other_gpus, "other-gpus")?;
        let render_gpu =
            parse_render_gpu(&need(file.render_gpu.or(example.render_gpu), "render-gpu")?)?;
        let direct_scanout = flag(
            file.direct_scanout,
            example.direct_scanout,
            "direct-scanout",
        )?;
        let tearing = flag(file.tearing, example.tearing, "tearing")?;
        let render_late = flag(file.render_late, example.render_late, "render-late")?;
        let tool_configs = flag(file.tool_configs, example.tool_configs, "tool-configs")?;

        let keyboard = file.keyboard.or_example(example.keyboard).validate()?;
        let shadow = file.shadow.or_example(example.shadow).validate()?;
        let colors = file.colors.or_example(example.colors).validate()?;
        let animations = file.animations.or_example(example.animations).validate()?;
        let cursor = file.cursor.or_example(example.cursor).validate()?;
        let xwayland = file.xwayland.or_example(example.xwayland).validate()?;
        let overview = file.overview.or_example(example.overview).validate()?;
        let capture = file.capture.or_example(example.capture).validate()?;
        let capture_rules = file
            .capture_rules
            .into_iter()
            .enumerate()
            .map(|(i, rule)| rule.validate(i + 1))
            .collect::<Result<Vec<_>, _>>()?;
        let idle_warning = file.idle.warning();
        let wallpaper_warning = file.wallpaper.warning();
        let window_rules = file
            .window_rules
            .into_iter()
            .enumerate()
            .map(|(i, rule)| rule.validate(i + 1, workspaces))
            .collect::<Result<Vec<_>, _>>()?;
        let layer_rules = file
            .layer_rules
            .into_iter()
            .enumerate()
            .map(|(i, rule)| rule.validate(i + 1))
            .collect::<Result<Vec<_>, _>>()?;

        // The example's first, then the user's: a user binding replaces one
        // of the example's for the same combo, and "none" removes it. Mod+N
        // and Mod+Shift+N only exist for the workspaces there are (up to 9),
        // so the other digits still reach the apps. `default-bindings =
        // false` leaves out the example's and the digits, gestures included:
        // only the user's are left (a greeter's compositor, a scheme of one's
        // own).
        let with_defaults = need(
            file.default_bindings.or(example.default_bindings),
            "default-bindings",
        )?;
        let mut bindings: Vec<Binding> = Vec::new();
        let workspace_bindings: Vec<(String, String)> = (1..=workspaces.min(9))
            .flat_map(|n| {
                [
                    (format!("Mod+{n}"), format!("workspace {n}")),
                    (format!("Mod+Shift+{n}"), format!("move-to-workspace {n}")),
                ]
            })
            .collect();
        let defaults = example
            .bindings
            .iter()
            .map(|(k, b)| {
                (
                    k.as_str(),
                    b.action.as_str(),
                    b.repeat,
                    b.allow_when_locked,
                    false,
                )
            })
            .chain(
                workspace_bindings
                    .iter()
                    .map(|(k, a)| (k.as_str(), a.as_str(), false, false, false)),
            )
            .filter(|_| with_defaults);
        let user = file.bindings.iter().map(|(k, b)| {
            let (action, repeat, locked) = (b.action.as_str(), b.repeat, b.allow_when_locked);
            (k.as_str(), action, repeat, locked, true)
        });
        // The file's own combos so far: the same keys written another way
        // ("Mod+L" and "Super+L") for something else would replace each
        // other in the alphabetical order of the keys, with nothing said.
        // The same action twice is meant ("Alt+Tab" next to "Mod+Tab").
        let mut written_by_user: Vec<(KeyCombo, &str, &str)> = Vec::new();
        let mut binding_warnings = Vec::new();
        for (written, action, repeat, when_locked, own) in defaults.chain(user) {
            let combo = KeyCombo::parse(written, mod_key)?;
            if own {
                let other = |(c, _, a): &&(KeyCombo, &str, &str)| *c == combo && *a != action;
                if let Some((_, first, _)) = written_by_user.iter().find(other) {
                    binding_warnings.push(format!(
                        "bindings {first:?} and {written:?} are the same keys: only {written:?} \
                         is used, keep one"
                    ));
                }
                written_by_user.push((combo, written, action));
            }
            binding_warnings.extend(old_action(&format!("binding {written:?}"), action));
            let action =
                Action::parse(action).map_err(|err| format!("binding {written:?}: {err}"))?;
            let held_key = matches!(combo.trigger, Trigger::Key(sym) if tap_sym(sym).is_none());
            if repeat && !held_key {
                return Err(format!(
                    "binding {written:?}: only a key can repeat, not a mouse wheel's notch \
                     or a modifier alone"
                ));
            }
            // Anything else would act on what the lock hides; switch-layout
            // and the monitors' power run while locked anyway.
            if when_locked && !matches!(action, Some(Action::Spawn(_))) {
                return Err(format!(
                    "binding {written:?}: allow-when-locked is for spawn bindings only"
                ));
            }
            bindings.retain(|b| b.combo != combo);
            if let Some(action) = action {
                bindings.push(Binding {
                    combo,
                    action,
                    repeat,
                    when_locked,
                });
            }
        }

        // Same for gestures.
        let mut gestures: Vec<(Gesture, Action)> = Vec::new();
        let defaults = example
            .gestures
            .iter()
            .map(|(g, a)| (g.as_str(), a.as_str()))
            .filter(|_| with_defaults);
        let user = file.gestures.iter().map(|(g, a)| (g.as_str(), a.as_str()));
        for (written, action) in defaults.chain(user) {
            let gesture = Gesture::parse(written)?;
            binding_warnings.extend(old_action(&format!("gesture {written:?}"), action));
            let action =
                Action::parse(action).map_err(|err| format!("gesture {written:?}: {err}"))?;
            gestures.retain(|(g, _)| *g != gesture);
            if let Some(action) = action {
                gestures.push((gesture, action));
            }
        }

        let outputs = file
            .output
            .into_iter()
            .map(OutputFile::validate)
            .collect::<Result<Vec<_>, _>>()?;
        let mut warnings = binding_warnings;
        // The example's, then the user's over them.
        let mut entries = example.environment;
        entries.extend(file.environment);
        let environment = environment(entries, &cursor, &mut warnings)?;
        warnings.extend(wallpaper_warning);
        warnings.extend(idle_warning);
        for (i, output) in outputs.iter().enumerate() {
            // Once a name, at its second section.
            let before = outputs[..i].iter().filter(|o| o.name == output.name);
            if before.count() == 1 {
                warnings.push(format!(
                    "[[output]] {:?} is there more than once: only the first is used, put its settings in one",
                    output.name
                ));
            }
        }

        // Each device's options one by one: an unset one is the example's.
        let pointer = |user: Option<PointerConfig>, example: Option<PointerConfig>, section| {
            let config = match (user, example) {
                (Some(user), Some(example)) => user.or_example(example),
                (user, example) => need(user.or(example), &format!("[input.{section}]"))?,
            };
            config.validate(section)
        };
        let input = InputConfig {
            touchpad: pointer(file.input.touchpad, example.input.touchpad, "touchpad")?,
            mouse: pointer(file.input.mouse, example.input.mouse, "mouse")?,
            trackpoint: pointer(
                file.input.trackpoint,
                example.input.trackpoint,
                "trackpoint",
            )?,
            wheel_binding_cooldown: in_range(
                need(
                    file.input
                        .wheel_binding_cooldown
                        .or(example.input.wheel_binding_cooldown),
                    "input.wheel-binding-cooldown",
                )?,
                "input.wheel-binding-cooldown",
                0..=MAX_WHEEL_BINDING_COOLDOWN,
                "ms",
            )?,
        };

        Ok(Self {
            mod_key,
            default_mod,
            terminal,
            launcher,
            autostart,
            autostart_is_example,
            keyboard,
            bindings,
            gestures,
            outputs,
            input,
            workspaces,
            corner_radius,
            rounded_corners,
            button_layout,
            icon_theme,
            gaps,
            other_gpus,
            render_gpu,
            direct_scanout,
            tearing,
            render_late,
            tool_configs,
            shadow,
            colors,
            animations,
            cursor,
            xwayland,
            overview,
            capture,
            capture_rules,
            window_rules,
            layer_rules,
            warnings,
            environment,
        })
    }

    /// A variable as the programs Pila starts get it: `[environment]`'s
    /// first, else Pila's own; `None` if unset or removed there.
    pub fn variable(&self, name: &str) -> Option<String> {
        match self.environment.iter().find(|(n, _)| n == name) {
            Some((_, value)) => value.clone(),
            None => std::env::var(name).ok(),
        }
    }

    /// The terminal to run: the configured one, else the first of
    /// `TERMINALS` that is installed (`None` if none is).
    pub fn terminal_command(&self) -> Option<String> {
        // "" (or blank) is none, like `launcher`.
        if let Some(terminal) = &self.terminal {
            return (!terminal.trim().is_empty()).then(|| terminal.clone());
        }
        let found = TERMINALS.iter().find(|t| in_path(t)).map(|t| t.to_string());
        if found.is_none() {
            warn!(
                tried = ?TERMINALS,
                "no terminal installed; set `terminal` in the config"
            );
        }
        found
    }

    /// The `[[output]]` settings for the output called `name` showing
    /// `monitor`, if any: the most specific section, the monitor itself
    /// before its model before the connector.
    pub fn output(&self, name: &str, monitor: Option<&Monitor>) -> Option<&OutputConfig> {
        let by_monitor = |matches: fn(&Monitor, &str) -> bool| {
            let monitor = monitor?;
            self.outputs.iter().find(|o| matches(monitor, &o.name))
        };
        by_monitor(Monitor::is_exactly)
            .or_else(|| by_monitor(Monitor::is_model))
            .or_else(|| self.outputs.iter().find(|o| o.name == name))
    }

    /// The action for a swipe, if pila handles it.
    pub fn gesture_action(&self, gesture: Gesture) -> Option<Action> {
        self.gestures
            .iter()
            .find(|(g, _)| *g == gesture)
            .map(|(_, action)| action.clone())
    }

    /// Whether pila handles any swipe with this many fingers (then it keeps
    /// the whole gesture from the clients).
    pub fn handles_swipes(&self, fingers: u32) -> bool {
        self.gestures.iter().any(|(g, _)| g.fingers == fingers)
    }

    /// The action bound to `sym` with exactly the pressed modifiers.
    ///
    /// `sym` is the unshifted (latin) keysym, so Shift comes from `mods`.
    pub fn action_for(&self, sym: Keysym, mods: &ModifiersState) -> Option<Action> {
        self.binding_for(sym, mods).map(|b| b.action.clone())
    }

    /// The binding of `sym` with exactly the pressed modifiers: its action,
    /// whether it runs again while the key is held (`repeat = true`) and on
    /// the lock screen too (`allow-when-locked = true`).
    pub fn binding_for(&self, sym: Keysym, mods: &ModifiersState) -> Option<&Binding> {
        // A modifier's press is never a binding: a tap runs on its release.
        if tap_sym(sym).is_some() {
            return None;
        }
        self.binding(KeyCombo {
            mods: mods.into(),
            trigger: Trigger::Key(sym),
        })
    }

    /// The binding of a wheel step that way with exactly the pressed
    /// modifiers.
    pub fn wheel_binding(
        &self,
        direction: WheelDirection,
        mods: &ModifiersState,
    ) -> Option<&Binding> {
        self.binding(KeyCombo {
            mods: mods.into(),
            trigger: Trigger::Wheel(direction),
        })
    }

    /// The binding of tapping the modifier key `sym` alone, `mods` being the
    /// modifiers its press left (its own).
    pub fn tap_binding(&self, sym: Keysym, mods: &ModifiersState) -> Option<&Binding> {
        self.binding(KeyCombo {
            mods: mods.into(),
            trigger: Trigger::Key(tap_sym(sym)?),
        })
    }

    fn binding(&self, combo: KeyCombo) -> Option<&Binding> {
        let binding = self.bindings.iter().find(|b| b.combo == combo)?;
        // Mod+D does nothing without a launcher (and isn't swallowed), nor
        // Mod+Return with `terminal = ""`.
        match binding.action {
            Action::Launcher if self.launcher.is_none() => None,
            Action::Terminal
                if self
                    .terminal
                    .as_deref()
                    .is_some_and(|t| t.trim().is_empty()) =>
            {
                None
            }
            _ => Some(binding),
        }
    }
}
