//! How Pila draws: `[colors]`, `[cursor]`, `[shadow]` and `[animations]`.

use serde::Deserialize;

use super::{in_range, need, or_example};

/// The animations pila can play (`animation.rs`), each with its own
/// `[animations]` entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnimationKind {
    /// A window appears.
    WindowOpen,
    /// A window closes.
    WindowClose,
    /// A window is minimized or restored.
    Minimize,
    /// A window is maximized, made fullscreen or snapped, or back.
    Maximize,
    /// A launcher or notification (layer surface) appears or goes.
    Layer,
    /// The workspace changes.
    Workspace,
    /// The overview opens or closes.
    Overview,
    /// The ripple in the overview's hot corner when it fires.
    HotCorner,
}

impl AnimationKind {
    pub(super) const ALL: [AnimationKind; 8] = [
        AnimationKind::WindowOpen,
        AnimationKind::WindowClose,
        AnimationKind::Minimize,
        AnimationKind::Maximize,
        AnimationKind::Layer,
        AnimationKind::Workspace,
        AnimationKind::Overview,
        AnimationKind::HotCorner,
    ];

    /// Its key in `[animations]`.
    fn key(self) -> &'static str {
        match self {
            AnimationKind::WindowOpen => "window-open",
            AnimationKind::WindowClose => "window-close",
            AnimationKind::Minimize => "minimize",
            AnimationKind::Maximize => "maximize",
            AnimationKind::Layer => "layer",
            AnimationKind::Workspace => "workspace",
            AnimationKind::Overview => "overview",
            AnimationKind::HotCorner => "hot-corner",
        }
    }
}

/// The longest an animation may be configured to last, in milliseconds.
pub const MAX_ANIMATION_MS: u32 = 1000;
/// The range of `[animations] slowness`.
pub(super) const ANIMATION_SLOWNESS: std::ops::RangeInclusive<f64> = 0.25..=4.0;

/// `[animations]`, validated.
#[derive(Debug, Clone, PartialEq)]
pub struct AnimationsConfig {
    /// Each kind's duration in milliseconds (`AnimationKind::ALL` order);
    /// 0 when it's off.
    durations: [u32; 8],
    /// Multiplies every duration (2: twice as slow).
    slowness: f64,
    /// `enabled`: off, everything that would animate changes at once.
    enabled: bool,
}

impl AnimationsConfig {
    /// How long `kind` lasts, or `None` if it's off.
    pub fn duration(&self, kind: AnimationKind) -> Option<std::time::Duration> {
        let index = AnimationKind::ALL.iter().position(|k| *k == kind)?;
        let ms = f64::from(self.durations[index]) * self.slowness;
        (ms >= 1.0).then(|| std::time::Duration::from_secs_f64(ms / 1000.0))
    }

    /// `ms` at the configured slowness, for a change with no `[animations]` entry
    /// of its own (the cursor growing, `shake_cursor.rs`); zero with
    /// animations off.
    pub fn scaled(&self, ms: u32) -> std::time::Duration {
        if !self.enabled {
            return std::time::Duration::ZERO;
        }
        self.slowed(ms)
    }

    /// `ms` at the configured slowness, animations on or off: how long
    /// something stays before it animates (the cursor stays big a moment).
    pub fn slowed(&self, ms: u32) -> std::time::Duration {
        std::time::Duration::from_secs_f64(f64::from(ms) * self.slowness / 1000.0)
    }
}

/// One animation's entry in `[animations]`, as written: its duration in
/// milliseconds, or `false` (off) / `true` (`EXAMPLE`'s duration).
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(
    untagged,
    expecting = "a duration in ms (e.g. 180), or false to turn it off"
)]
pub(super) enum AnimationFile {
    On(bool),
    Duration(u32),
}

/// `[animations]` as written.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub(super) struct AnimationsFile {
    pub(super) enabled: Option<bool>,
    /// `speed` before 0.16, its old name.
    #[serde(alias = "speed")]
    pub(super) slowness: Option<f64>,
    pub(super) window_open: Option<AnimationFile>,
    pub(super) window_close: Option<AnimationFile>,
    pub(super) minimize: Option<AnimationFile>,
    pub(super) maximize: Option<AnimationFile>,
    pub(super) layer: Option<AnimationFile>,
    pub(super) workspace: Option<AnimationFile>,
    pub(super) overview: Option<AnimationFile>,
    pub(super) hot_corner: Option<AnimationFile>,
}

impl AnimationsFile {
    pub(super) fn or_example(self, example: Self) -> Self {
        // `true`: the example's duration.
        let entry = |user: Option<AnimationFile>, example| match user {
            None | Some(AnimationFile::On(true)) => example,
            user => user,
        };
        AnimationsFile {
            enabled: self.enabled.or(example.enabled),
            slowness: self.slowness.or(example.slowness),
            window_open: entry(self.window_open, example.window_open),
            window_close: entry(self.window_close, example.window_close),
            minimize: entry(self.minimize, example.minimize),
            maximize: entry(self.maximize, example.maximize),
            layer: entry(self.layer, example.layer),
            workspace: entry(self.workspace, example.workspace),
            overview: entry(self.overview, example.overview),
            hot_corner: entry(self.hot_corner, example.hot_corner),
        }
    }

    pub(super) fn validate(self) -> Result<AnimationsConfig, String> {
        let slowness = need(self.slowness, "animations.slowness")?;
        if !ANIMATION_SLOWNESS.contains(&slowness) {
            return Err(format!(
                "[animations] slowness {slowness} is outside {}..{}",
                ANIMATION_SLOWNESS.start(),
                ANIMATION_SLOWNESS.end()
            ));
        }
        let all_on = need(self.enabled, "animations.enabled")?;
        let entries = [
            self.window_open,
            self.window_close,
            self.minimize,
            self.maximize,
            self.layer,
            self.workspace,
            self.overview,
            self.hot_corner,
        ];
        let mut durations = [0; 8];
        for ((kind, entry), duration) in AnimationKind::ALL.iter().zip(entries).zip(&mut durations)
        {
            let key = format!("animations.{}", kind.key());
            let ms = match need(entry, &key)? {
                AnimationFile::On(true) => {
                    return Err(format!("{key} = true: no duration to take"))
                }
                AnimationFile::On(false) => 0,
                AnimationFile::Duration(ms @ 1..=MAX_ANIMATION_MS) => ms,
                AnimationFile::Duration(ms) => {
                    return Err(format!(
                        "[animations] {} = {ms}: a duration is 1 to {MAX_ANIMATION_MS} ms \
                         (false turns it off)",
                        kind.key()
                    ))
                }
            };
            if all_on {
                *duration = ms;
            }
        }
        Ok(AnimationsConfig {
            durations,
            slowness,
            enabled: all_on,
        })
    }
}

/// A color from the config: `#rrggbb`, or `#rrggbbaa` if `alpha` allows it.
/// Premultiplied, as the renderer takes it.
pub(crate) fn parse_color(name: &str, text: &str, alpha: bool) -> Result<[f32; 4], String> {
    let invalid = || {
        let form = if alpha {
            "#rrggbb or #rrggbbaa"
        } else {
            "#rrggbb"
        };
        format!("{name} = {text:?}: must be {form}")
    };
    let digits = text.strip_prefix('#').ok_or_else(invalid)?;
    if !digits.is_ascii() || !(digits.len() == 6 || (alpha && digits.len() == 8)) {
        return Err(invalid());
    }
    let channel = |i: usize| {
        u8::from_str_radix(&digits[i..i + 2], 16)
            .map(|v| f32::from(v) / 255.0)
            .map_err(|_| invalid())
    };
    let a = if digits.len() == 8 { channel(6)? } else { 1.0 };
    Ok([channel(0)? * a, channel(2)? * a, channel(4)? * a, a])
}

/// The colors of what pila draws itself (`[colors]`). Premultiplied.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Colors {
    pub bar: [f32; 4],
    pub bar_inactive: [f32; 4],
    /// The title bar of an unfocused window asking for attention (`urgency.rs`).
    pub bar_urgent: [f32; 4],
    /// Title and buttons of the focused window, and the panels' text.
    pub text: [f32; 3],
    pub text_inactive: [f32; 3],
    /// A title bar button under the pointer.
    pub hover: [f32; 3],
    pub hover_icon: [f32; 3],
    pub close_hover: [f32; 3],
    pub close_hover_icon: [f32; 3],
    /// Behind all windows and layer surfaces.
    pub background: [f32; 4],
    /// Where a dragged window would snap to (`snap.rs`).
    pub snap_preview: [f32; 4],
}

impl Colors {
    /// Every color by its key in `[colors]`, premultiplied RGBA (those
    /// with no alpha of their own opaque).
    pub fn named(&self) -> [(&'static str, [f32; 4]); 11] {
        let opaque = |[r, g, b]: [f32; 3]| [r, g, b, 1.0];
        [
            ("bar", self.bar),
            ("bar-inactive", self.bar_inactive),
            ("bar-urgent", self.bar_urgent),
            ("text", opaque(self.text)),
            ("text-inactive", opaque(self.text_inactive)),
            ("hover", opaque(self.hover)),
            ("hover-icon", opaque(self.hover_icon)),
            ("close-hover", opaque(self.close_hover)),
            ("close-hover-icon", opaque(self.close_hover_icon)),
            ("background", self.background),
            ("snap-preview", self.snap_preview),
        ]
    }
}

/// `[colors]` as written: unset ones are `EXAMPLE`'s.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub(super) struct ColorsFile {
    pub(super) bar: Option<String>,
    pub(super) bar_inactive: Option<String>,
    pub(super) bar_urgent: Option<String>,
    /// `icon` and `icon-inactive` in 1.0.0-beta.1, their old names.
    #[serde(alias = "icon")]
    pub(super) text: Option<String>,
    #[serde(alias = "icon-inactive")]
    pub(super) text_inactive: Option<String>,
    pub(super) hover: Option<String>,
    pub(super) hover_icon: Option<String>,
    pub(super) close_hover: Option<String>,
    pub(super) close_hover_icon: Option<String>,
    pub(super) background: Option<String>,
    pub(super) snap_preview: Option<String>,
}

impl ColorsFile {
    pub(super) fn or_example(self, example: Self) -> Self {
        or_example!(
            self,
            example,
            ColorsFile {
                bar,
                bar_inactive,
                bar_urgent,
                text,
                text_inactive,
                hover,
                hover_icon,
                close_hover,
                close_hover_icon,
                background,
                snap_preview
            }
        )
    }

    pub(super) fn validate(self) -> Result<Colors, String> {
        let rgba = |name: &str, text: Option<String>, alpha: bool| {
            let name = format!("colors.{name}");
            parse_color(&name, &need(text, &name)?, alpha)
        };
        let rgb = |name: &str, text: Option<String>| {
            rgba(name, text, false).map(|[r, g, b, _]| [r, g, b])
        };
        Ok(Colors {
            bar: rgba("bar", self.bar, false)?,
            bar_inactive: rgba("bar-inactive", self.bar_inactive, false)?,
            bar_urgent: rgba("bar-urgent", self.bar_urgent, false)?,
            text: rgb("text", self.text)?,
            text_inactive: rgb("text-inactive", self.text_inactive)?,
            hover: rgb("hover", self.hover)?,
            hover_icon: rgb("hover-icon", self.hover_icon)?,
            close_hover: rgb("close-hover", self.close_hover)?,
            close_hover_icon: rgb("close-hover-icon", self.close_hover_icon)?,
            background: rgba("background", self.background, false)?,
            snap_preview: rgba("snap-preview", self.snap_preview, true)?,
        })
    }
}

/// The range of `[cursor] shake-magnification`.
pub const SHAKE_MAGNIFICATIONS: std::ops::RangeInclusive<f64> = 1.5..=5.0;

/// `[cursor]`, validated.
#[derive(Debug, Clone, PartialEq)]
pub struct CursorConfig {
    /// Shaking the pointer makes the cursor bigger for a moment
    /// (`shake_cursor.rs`).
    pub shake_to_find: bool,
    /// How many times bigger it gets at most.
    pub shake_magnification: f64,
    /// The xcursor theme; `None`: `XCURSOR_THEME`, else `default`
    /// (`cursor::CursorTheme::load`). Set, it's also the `XCURSOR_THEME` of
    /// what Pila starts.
    pub theme: Option<String>,
    /// The cursor's size in logical pixels; `None`: `XCURSOR_SIZE`, else 24.
    /// Set, it's also the `XCURSOR_SIZE` of what Pila starts.
    pub size: Option<u32>,
    /// A key a window gets hides the cursor until the pointer moves
    /// (`cursor_hide.rs`).
    pub hide_when_typing: bool,
    /// Milliseconds without pointer input that hide the cursor; 0 never.
    pub hide_after_inactive: u32,
}

/// The longest `hide-after-inactive`: an hour.
pub(super) const MAX_HIDE_AFTER_INACTIVE_MS: u32 = 3_600_000;

/// The cursor sizes `[cursor] size` takes, in logical pixels.
pub const CURSOR_SIZES: std::ops::RangeInclusive<u32> = 8..=256;

/// `[cursor]` as written: unset ones are `EXAMPLE`'s.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub(super) struct CursorFile {
    pub(super) shake_to_find: Option<bool>,
    pub(super) shake_magnification: Option<f64>,
    pub(super) theme: Option<String>,
    pub(super) size: Option<u32>,
    pub(super) hide_when_typing: Option<bool>,
    /// `hide-after-inactive-ms` before 0.16, its old name.
    #[serde(alias = "hide-after-inactive-ms")]
    pub(super) hide_after_inactive: Option<u32>,
}

impl CursorFile {
    pub(super) fn or_example(self, example: Self) -> Self {
        or_example!(
            self,
            example,
            CursorFile {
                shake_to_find,
                shake_magnification,
                theme,
                size,
                hide_when_typing,
                hide_after_inactive
            }
        )
    }

    pub(super) fn validate(self) -> Result<CursorConfig, String> {
        let key = "cursor.shake-magnification";
        let magnification = in_range(
            need(self.shake_magnification, key)?,
            key,
            SHAKE_MAGNIFICATIONS,
            "",
        )?;
        if let Some(theme) = self.theme.as_deref() {
            if theme.trim().is_empty() {
                return Err("cursor.theme is empty: name a theme, or leave it out".to_string());
            }
            if theme.contains('\0') {
                return Err("cursor.theme has a NUL character in it".to_string());
            }
        }
        if let Some(size) = self.size {
            in_range(size, "cursor.size", CURSOR_SIZES, "")?;
        }
        let key = "cursor.hide-after-inactive";
        let hide_after_inactive = in_range(
            need(self.hide_after_inactive, key)?,
            key,
            0..=MAX_HIDE_AFTER_INACTIVE_MS,
            "ms",
        )?;
        Ok(CursorConfig {
            shake_to_find: need(self.shake_to_find, "cursor.shake-to-find")?,
            shake_magnification: magnification,
            theme: self.theme,
            size: self.size,
            hide_when_typing: need(self.hide_when_typing, "cursor.hide-when-typing")?,
            hide_after_inactive,
        })
    }
}

/// The largest `[shadow]` `size` and, either way, `offset` (logical pixels).
pub(super) const MAX_SHADOW: i32 = 64;

/// The shadows pila draws under windows (`[shadow]`; `rounded.rs`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShadowConfig {
    pub enabled: bool,
    /// How far it reaches past the window, in logical pixels.
    pub size: i32,
    pub offset: (i32, i32),
    /// Premultiplied, under the focused window.
    pub color: [f32; 4],
    pub inactive_color: [f32; 4],
}

/// `[shadow]` as written: unset ones are `EXAMPLE`'s.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub(super) struct ShadowFile {
    pub(super) enabled: Option<bool>,
    pub(super) size: Option<i32>,
    pub(super) offset: Option<[i32; 2]>,
    pub(super) color: Option<String>,
    pub(super) inactive_color: Option<String>,
}

impl ShadowFile {
    pub(super) fn or_example(self, example: Self) -> Self {
        or_example!(
            self,
            example,
            ShadowFile {
                enabled,
                size,
                offset,
                color,
                inactive_color
            }
        )
    }

    pub(super) fn validate(self) -> Result<ShadowConfig, String> {
        let size = in_range(
            need(self.size, "shadow.size")?,
            "shadow.size",
            0..=MAX_SHADOW,
            "",
        )?;
        let [x, y] = need(self.offset, "shadow.offset")?;
        let offset = (x, y);
        if [offset.0, offset.1]
            .iter()
            .any(|v| !(-MAX_SHADOW..=MAX_SHADOW).contains(v))
        {
            return Err(format!(
                "shadow.offset = [{}, {}]: must be -{MAX_SHADOW} to {MAX_SHADOW}",
                offset.0, offset.1
            ));
        }
        let color = |name: &str, text: Option<String>| {
            let name = format!("shadow.{name}");
            parse_color(&name, &need(text, &name)?, true)
        };
        Ok(ShadowConfig {
            enabled: need(self.enabled, "shadow.enabled")?,
            size,
            offset,
            color: color("color", self.color)?,
            inactive_color: color("inactive-color", self.inactive_color)?,
        })
    }
}
