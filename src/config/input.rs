//! Input devices: the keyboard (`[keyboard]`, its keymap checked with xkbcommon) and pointers (`[input]`).

use serde::Deserialize;
use smithay::{backend::input::AxisSource, input::keyboard::xkb};

use super::{in_range, need, or_example};

/// The longest `repeat-delay`, in milliseconds.
const MAX_REPEAT_DELAY: i32 = 10_000;
/// The fastest `repeat-rate`, per second.
const MAX_REPEAT_RATE: i32 = 1000;

/// `[keyboard]`: passed to xkbcommon, plus key repeat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyboardConfig {
    /// Empty when unset (the layout, variant and model depend on the
    /// machine): xkbcommon's defaults (and `XKB_DEFAULT_*`).
    pub layout: String,
    pub variant: String,
    pub model: String,
    pub options: Option<String>,
    /// Milliseconds before a held key repeats.
    pub repeat_delay: i32,
    /// Repeats per second.
    pub repeat_rate: i32,
    /// Num Lock on at startup, and with each new keymap (a reload that
    /// changes `[keyboard]`): xkb starts every keymap with it off.
    pub numlock: bool,
}

impl KeyboardConfig {
    /// Whether `other` makes the same keymap (and Num Lock on it): only key
    /// repeat, if anything, differs.
    pub fn same_keymap(&self, other: &KeyboardConfig) -> bool {
        let without_repeat = |kb: &KeyboardConfig| KeyboardConfig {
            repeat_delay: 0,
            repeat_rate: 0,
            ..kb.clone()
        };
        without_repeat(self) == without_repeat(other)
    }
}

/// `[keyboard]` as written.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub(super) struct KeyboardFile {
    pub(super) layout: Option<String>,
    pub(super) variant: Option<String>,
    pub(super) model: Option<String>,
    pub(super) options: Option<String>,
    pub(super) repeat_delay: Option<i32>,
    pub(super) repeat_rate: Option<i32>,
    pub(super) numlock: Option<bool>,
}

impl KeyboardFile {
    pub(super) fn or_example(self, example: Self) -> Self {
        or_example!(
            self,
            example,
            KeyboardFile {
                layout,
                variant,
                model,
                options,
                repeat_delay,
                repeat_rate,
                numlock
            }
        )
    }

    pub(super) fn validate(self) -> Result<KeyboardConfig, String> {
        // xkbcommon panics on a name with a NUL in it ("\u0000").
        for (key, value) in [
            ("layout", &self.layout),
            ("variant", &self.variant),
            ("model", &self.model),
            ("options", &self.options),
        ] {
            if value.as_deref().is_some_and(|v| v.contains('\0')) {
                return Err(format!("keyboard.{key} has a NUL character in it"));
            }
        }
        Ok(KeyboardConfig {
            layout: self.layout.unwrap_or_default(),
            variant: self.variant.unwrap_or_default(),
            model: self.model.unwrap_or_default(),
            options: self.options,
            // The protocol's are unsigned; Pila's own repeat (bindings') a
            // timer of a rate's period.
            repeat_delay: in_range(
                need(self.repeat_delay, "keyboard.repeat-delay")?,
                "keyboard.repeat-delay",
                0..=MAX_REPEAT_DELAY,
                "ms",
            )?,
            repeat_rate: in_range(
                need(self.repeat_rate, "keyboard.repeat-rate")?,
                "keyboard.repeat-rate",
                0..=MAX_REPEAT_RATE,
                "per second",
            )?,
            numlock: need(self.numlock, "keyboard.numlock")?,
        })
    }
}

/// The keymap `[keyboard]` asks for, for messages: `layout "en"`, with the
/// variant, model and options when set.
pub fn keymap_description(kb: &KeyboardConfig) -> String {
    let mut parts = vec![format!("layout \"{}\"", kb.layout)];
    if !kb.variant.is_empty() {
        parts.push(format!("variant \"{}\"", kb.variant));
    }
    if !kb.model.is_empty() {
        parts.push(format!("model \"{}\"", kb.model));
    }
    if let Some(options) = kb.options.as_ref().filter(|o| !o.is_empty()) {
        parts.push(format!("options \"{options}\""));
    }
    parts.join(", ")
}

/// Whether xkbcommon can build the keymap `[keyboard]` asks for (empty
/// fields fall back to its defaults and `XKB_DEFAULT_*`, as when pila
/// starts). The file can't tell a misspelt layout; this can.
pub fn check_keymap(kb: &KeyboardConfig) -> Result<(), String> {
    let mut context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
    // The message below says what's wrong; xkbcommon's own lines (include
    // paths searched, ...) only when asked for (XKB_LOG_LEVEL).
    if std::env::var_os("XKB_LOG_LEVEL").is_none() {
        context.set_log_level(xkb::LogLevel::Critical);
    }
    // What Pila compiles (`state::xkb_config`), field for field.
    let names = crate::state::xkb_config(kb);
    xkb::Keymap::new_from_names(
        &context,
        names.rules,
        names.model,
        names.layout,
        names.variant,
        names.options,
        xkb::KEYMAP_COMPILE_NO_FLAGS,
    )
    .map(|_| ())
    .ok_or_else(|| {
        format!(
            "[keyboard]: {}: xkbcommon can't build that keymap",
            keymap_description(kb)
        )
    })
}

/// Pointer acceleration (`accel-profile`): libinput's adaptive curve, or a
/// constant factor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AccelProfile {
    Adaptive,
    Flat,
}

/// How a clickpad decides which button a click is (`click-method`): by
/// where it's pressed, or by how many fingers are down.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ClickMethod {
    ButtonAreas,
    Clickfinger,
}

/// When a device scrolls (`scroll-method`): with two fingers, along a
/// touchpad's edge, while a button is held (trackpoints), or never.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ScrollMethod {
    TwoFinger,
    Edge,
    OnButtonDown,
    NoScroll,
}

/// `[input.touchpad]` / `[input.mouse]` / `[input.trackpoint]`: libinput
/// settings for one kind of device, on a TTY (nested, the host handles
/// input), and `scroll-factor`, Pila's own. `None` leaves libinput's default;
/// options a device doesn't support are skipped.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct PointerConfig {
    /// Tap to click (touchpads; on in `EXAMPLE`).
    pub tap: Option<bool>,
    pub natural_scroll: Option<bool>,
    /// -1 (slowest) to 1 (fastest).
    pub accel_speed: Option<f64>,
    pub accel_profile: Option<AccelProfile>,
    /// Ignore the touchpad briefly while typing.
    pub disable_while_typing: Option<bool>,
    /// Ignore the touchpad while the trackpoint is used.
    pub disable_while_trackpointing: Option<bool>,
    /// Turn the touchpad off while a mouse is plugged in.
    pub disable_on_external_mouse: Option<bool>,
    pub click_method: Option<ClickMethod>,
    /// Pressing left and right together is a middle click.
    pub middle_emulation: Option<bool>,
    /// The buttons swapped, for the left hand.
    pub left_handed: Option<bool>,
    pub scroll_method: Option<ScrollMethod>,
    /// The button `on-button-down` scrolls with, as a Linux input event code
    /// (`BTN_MIDDLE` is 274).
    pub scroll_button: Option<u32>,
    /// What the scroll is multiplied by before apps get it
    /// (`input.rs::on_pointer_axis`); unset, 1.
    pub scroll_factor: Option<f64>,
}

/// The largest `scroll-factor`.
const MAX_SCROLL_FACTOR: f64 = 10.0;

impl PointerConfig {
    pub(super) fn or_example(self, example: Self) -> Self {
        or_example!(
            self,
            example,
            PointerConfig {
                tap,
                natural_scroll,
                accel_speed,
                accel_profile,
                disable_while_typing,
                disable_while_trackpointing,
                disable_on_external_mouse,
                click_method,
                middle_emulation,
                left_handed,
                scroll_method,
                scroll_button,
                scroll_factor
            }
        )
    }

    pub(super) fn validate(self, section: &str) -> Result<Self, String> {
        if let Some(speed) = self.accel_speed {
            if !(-1.0..=1.0).contains(&speed) {
                return Err(format!(
                    "[input.{section}] accel-speed {speed} is outside -1..1"
                ));
            }
        }
        if let Some(factor) = self.scroll_factor {
            if !(factor > 0.0 && factor <= MAX_SCROLL_FACTOR) {
                return Err(format!(
                    "[input.{section}] scroll-factor {factor} is outside 0..{MAX_SCROLL_FACTOR} \
                     (above 0)"
                ));
            }
        }
        Ok(self)
    }
}

/// `[input]`.
#[derive(Debug, Clone, PartialEq)]
pub struct InputConfig {
    pub touchpad: PointerConfig,
    pub mouse: PointerConfig,
    /// Pointing sticks (udev's `ID_INPUT_POINTINGSTICK`).
    pub trackpoint: PointerConfig,
    /// The least time between two runs of a mouse wheel binding, in
    /// milliseconds: the notches of a quick turn inside it are dropped
    /// (`input.rs::wheel_bindings`). 0 runs one a notch.
    pub wheel_binding_cooldown: u32,
}

impl InputConfig {
    /// What a scroll is multiplied by before apps get it (`scroll-factor`),
    /// by how it was made: a wheel's is the mouse's, fingers' the
    /// touchpad's, a held button's (continuous: a trackpoint's middle
    /// button) the trackpoint's. Not by device, so it holds on every backend.
    pub fn scroll_factor(&self, source: AxisSource) -> f64 {
        let section = match source {
            AxisSource::Finger => &self.touchpad,
            AxisSource::Continuous => &self.trackpoint,
            AxisSource::Wheel | AxisSource::WheelTilt => &self.mouse,
        };
        section.scroll_factor.unwrap_or(1.0)
    }
}

/// The longest `wheel-binding-cooldown`, in milliseconds.
pub(super) const MAX_WHEEL_BINDING_COOLDOWN: u32 = 1000;

/// `[input]` as written: unset ones are `EXAMPLE`'s.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct InputFile {
    pub(super) touchpad: Option<PointerConfig>,
    pub(super) mouse: Option<PointerConfig>,
    pub(super) trackpoint: Option<PointerConfig>,
    #[serde(rename = "wheel-binding-cooldown")]
    pub(super) wheel_binding_cooldown: Option<u32>,
}
