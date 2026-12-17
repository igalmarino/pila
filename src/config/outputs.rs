//! Monitors: `[[output]]` sections, their modes and positions.

use serde::{Deserialize, Serialize};
use smithay::utils::Transform;

use super::{parse_transform, transform_name, ModeSpec};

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
