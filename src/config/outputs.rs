//! Monitors: `[[output]]` sections, their modes and positions.

use serde::{Deserialize, Serialize};
use smithay::utils::Transform;

use super::{parse_transform, transform_name};

/// `[[output]]`: settings for one monitor, matched by connector name
/// (`eDP-1`, `DP-1`, `HDMI-A-1`, ...; `winit` is the nested window) or by the
/// monitor's make and model, with or without its serial (`GSM 27GL850`).
#[derive(Debug, Clone, PartialEq)]
pub struct OutputConfig {
    pub name: String,
    /// The mode to set instead of the monitor's preferred one (TTY only).
    pub mode: Option<ModeSpec>,
    /// Logical pixels are this many physical ones; a multiple of 1/120 (what
    /// fractional-scale can express), from 0.5 to 8.
    pub scale: Option<f64>,
    /// Top-left corner in the global logical space (TTY only). Outputs
    /// without one go right of the others.
    pub position: Option<(i32, i32)>,
    /// Rotation (counter-clockwise, as in wl_output) and flipping, for a
    /// monitor mounted sideways (TTY only).
    pub transform: Option<Transform>,
    /// `false` leaves the monitor off: no `wl_output`, no windows (TTY only).
    pub enabled: Option<bool>,
    /// Variable refresh rate, where the monitor supports it (TTY only).
    pub adaptive_sync: Option<bool>,
    /// The monitor X11 apps take as primary (RandR; `x11_primary.rs`).
    pub primary: Option<bool>,
}

impl OutputConfig {
    /// Its scale: 1 unless set. Outputs have no section in the example
    /// config, so what one leaves unset is unchanged: at 1, and on.
    pub fn scale(&self) -> f64 {
        self.scale.unwrap_or(1.0)
    }

    /// Whether it's on: unless set off (see `scale`).
    pub fn enabled(&self) -> bool {
        self.enabled.unwrap_or(true)
    }

    /// Whether it asks for adaptive sync: only if set on (see `scale`).
    pub fn adaptive_sync(&self) -> bool {
        self.adaptive_sync.unwrap_or(false)
    }

    /// A section with nothing set: the defaults.
    pub fn named(name: &str) -> Self {
        OutputConfig {
            name: name.to_string(),
            mode: None,
            scale: None,
            position: None,
            transform: None,
            enabled: None,
            adaptive_sync: None,
            primary: None,
        }
    }

    /// This section with `over`'s set fields on top (what a client set
    /// through wlr-output-management over what the file says).
    pub fn overridden_by(&self, over: &OutputConfig) -> OutputConfig {
        OutputConfig {
            name: self.name.clone(),
            mode: over.mode.or(self.mode),
            scale: over.scale.or(self.scale),
            position: over.position.or(self.position),
            transform: over.transform.or(self.transform),
            enabled: over.enabled.or(self.enabled),
            adaptive_sync: over.adaptive_sync.or(self.adaptive_sync),
            primary: over.primary.or(self.primary),
        }
    }
}

/// A video mode: `"2560x1440"` or `"2560x1440@59.95"` (refresh in Hz).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ModeSpec {
    pub width: i32,
    pub height: i32,
    pub refresh_hz: Option<f64>,
}

impl ModeSpec {
    pub(super) fn parse(text: &str) -> Result<Self, String> {
        let bad = || format!("bad mode {text:?} (e.g. \"1920x1080\" or \"1920x1080@60\")");
        let (size, refresh) = match text.split_once('@') {
            Some((size, refresh)) => (size, Some(refresh)),
            None => (text, None),
        };
        let (w, h) = size.split_once('x').ok_or_else(bad)?;
        let width = w.trim().parse().map_err(|_| bad())?;
        let height = h.trim().parse().map_err(|_| bad())?;
        let refresh_hz = match refresh {
            Some(r) => Some(
                r.trim()
                    .trim_end_matches("Hz")
                    .parse::<f64>()
                    .ok()
                    .filter(|r| r.is_finite() && *r > 0.0)
                    .ok_or_else(bad)?,
            ),
            None => None,
        };
        if width <= 0 || height <= 0 {
            return Err(bad());
        }
        Ok(Self {
            width,
            height,
            refresh_hz,
        })
    }

    /// Which of `modes` (size and refresh in mHz) this asks for: the right
    /// size, at the refresh closest to the one given, else the `preferred`
    /// one if it has the right size, else the fastest.
    pub fn pick(&self, modes: &[((i32, i32), i32)], preferred: Option<usize>) -> Option<usize> {
        let fits = |i: &usize| modes[*i].0 == (self.width, self.height);
        let candidates = (0..modes.len()).filter(fits);
        match self.refresh_hz {
            Some(hz) => candidates.min_by(|a, b| {
                let off = |i: &usize| (modes[*i].1 as f64 / 1000.0 - hz).abs();
                off(a).total_cmp(&off(b))
            }),
            None => preferred
                .filter(fits)
                .or_else(|| candidates.max_by_key(|i| modes[*i].1)),
        }
    }
}

/// The farthest an output may be placed from the origin, on each axis, in
/// logical pixels: far past any desk, and far from where adding an output's
/// size to its position overflows. `[[output]]` and display tools are held
/// to it.
pub const MAX_OUTPUT_POSITION: i32 = 1_000_000;

/// An output's scale as Pila takes it, from a config file or a client
/// (wlr-output-management): from 0.5 to 8 (`None` outside), in the 1/120ths
/// clients get it in, so they render at exactly what they're told.
pub fn checked_output_scale(scale: f64) -> Option<f64> {
    (0.5..=8.0)
        .contains(&scale)
        .then(|| (scale * 120.0).round() / 120.0)
}

/// Whether an output position is within `MAX_OUTPUT_POSITION`.
pub fn output_position_in_range((x, y): (i32, i32)) -> bool {
    let range = -MAX_OUTPUT_POSITION..=MAX_OUTPUT_POSITION;
    range.contains(&x) && range.contains(&y)
}

/// `[[output]]` as written in the file, and as what display tools set is
/// kept (`saved_outputs.rs`).
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct OutputFile {
    pub(super) name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) scale: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) position: Option<[i32; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) transform: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) enabled: Option<bool>,
    #[serde(rename = "adaptive-sync", skip_serializing_if = "Option::is_none")]
    pub(super) adaptive_sync: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) primary: Option<bool>,
}

impl From<&OutputConfig> for OutputFile {
    /// A section written as it would be in the file: read back by
    /// `validate`, it's `config` again.
    fn from(config: &OutputConfig) -> Self {
        OutputFile {
            name: config.name.clone(),
            mode: config.mode.map(|mode| match mode.refresh_hz {
                Some(hz) => format!("{}x{}@{hz}", mode.width, mode.height),
                None => format!("{}x{}", mode.width, mode.height),
            }),
            scale: config.scale,
            position: config.position.map(|(x, y)| [x, y]),
            transform: config.transform.map(|t| transform_name(t).to_string()),
            enabled: config.enabled,
            adaptive_sync: config.adaptive_sync,
            primary: config.primary,
        }
    }
}

impl OutputFile {
    /// The section, checked as the config file's are.
    pub fn validate(self) -> Result<OutputConfig, String> {
        if self.name.is_empty() {
            return Err("an [[output]] has no name".into());
        }
        let scale = match self.scale {
            Some(scale) => Some(checked_output_scale(scale).ok_or_else(|| {
                format!("output {:?}: scale {scale} is outside 0.5..8", self.name)
            })?),
            None => None,
        };
        if let Some([x, y]) = self.position {
            if !output_position_in_range((x, y)) {
                return Err(format!(
                    "output {:?}: position [{x}, {y}] is outside -{MAX_OUTPUT_POSITION}..{MAX_OUTPUT_POSITION}",
                    self.name
                ));
            }
        }
        let mode = match &self.mode {
            Some(mode) => Some(
                ModeSpec::parse(mode).map_err(|err| format!("output {:?}: {err}", self.name))?,
            ),
            None => None,
        };
        let transform = match &self.transform {
            Some(text) => Some(
                parse_transform(text).map_err(|err| format!("output {:?}: {err}", self.name))?,
            ),
            None => None,
        };
        Ok(OutputConfig {
            name: self.name,
            mode,
            scale,
            position: self.position.map(|[x, y]| (x, y)),
            transform,
            enabled: self.enabled,
            adaptive_sync: self.adaptive_sync,
            primary: self.primary,
        })
    }
}
