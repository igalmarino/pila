//! The window's size: the one it opens at the first time, made to fit the
//! monitors, and the one it had when last closed, kept in
//! `$XDG_STATE_HOME/pila-settings/window.json` and opened at again (made to
//! fit the monitors there are then).

use std::{
    io,
    path::{Path, PathBuf},
};

use serde_json::{json, Value};

/// The size the window opens at the first time, in logical pixels: the
/// sidebar beside a page, and room for a bar and the window's frame on a
/// 1280×720 screen (1920×1080 at 1.5).
pub const DEFAULT: Size = Size {
    width: 860,
    height: 620,
    maximized: false,
};

// Wide enough for the sidebar beside the page (it collapses below 600).
const _: () = assert!(DEFAULT.width > 600);

/// What a monitor leaves the window, across and down: a bar, gaps, its
/// shadow.
const MARGIN: (i32, i32) = (64, 96);

/// The least the window is made, however small the monitor: what its pages
/// still show (the sidebar collapses below 600).
const LEAST: (i32, i32) = (360, 300);

/// A window's size, and whether it was maximized (its size then: the one it
/// goes back to).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub width: i32,
    pub height: i32,
    pub maximized: bool,
}

impl Size {
    /// This size made to fit the smallest of `monitors` (logical width and
    /// height), its margin left: none known, as it is.
    pub fn fit(self, monitors: &[(i32, i32)]) -> Size {
        let Some(room_width) = monitors.iter().map(|m| m.0).min() else {
            return self;
        };
        let room_height = monitors.iter().map(|m| m.1).min().unwrap_or(room_width);
        Size {
            width: self
                .width
                .min(room_width - MARGIN.0)
                .max(LEAST.0.min(room_width)),
            height: self
                .height
                .min(room_height - MARGIN.1)
                .max(LEAST.1.min(room_height)),
            maximized: self.maximized,
        }
    }
}

/// `$XDG_STATE_HOME/pila-settings/window.json`, else `~/.local/state`'s.
pub fn path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local").join("state"))
        })?;
    Some(base.join("pila-settings").join("window.json"))
}

/// The size kept in `file`: none if there's none, or it isn't one (a size
/// too small to be one included).
pub fn read(file: &Path) -> Option<Size> {
    let text = std::fs::read_to_string(file).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    let side = |name: &str| {
        value[name]
            .as_i64()
            .and_then(|v| i32::try_from(v).ok())
            .filter(|v| *v > 0)
    };
    Some(Size {
        width: side("width")?,
        height: side("height")?,
        maximized: value["maximized"].as_bool().unwrap_or(false),
    })
}

/// Keep `size` in `file`, its directory made if it's missing.
pub fn write(file: &Path, size: Size) -> io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text = json!({
        "width": size.width,
        "height": size.height,
        "maximized": size.maximized,
    });
    std::fs::write(file, format!("{text}\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The first size fits a 1920×1080 monitor at 1.5 (1280×720), and a
    /// 1366×768 one, with room for a bar: as it is.
    #[test]
    fn the_first_size_fits_small_screens() {
        for monitor in [(1280, 720), (1366, 768)] {
            let fitted = DEFAULT.fit(&[monitor]);
            assert_eq!(fitted, DEFAULT, "made smaller for {monitor:?}");
            assert!(
                DEFAULT.width <= monitor.0 - MARGIN.0 && DEFAULT.height <= monitor.1 - MARGIN.1,
                "{DEFAULT:?} doesn't leave room on {monitor:?}"
            );
        }
    }

    /// A size too large for the smallest monitor is made to fit it; one
    /// that fits stays; on a tiny one, the least the pages need (or the
    /// monitor, if smaller still).
    #[test]
    fn a_size_is_made_to_fit_the_smallest_monitor() {
        let large = Size {
            width: 1800,
            height: 1000,
            maximized: true,
        };
        assert_eq!(
            large.fit(&[(2560, 1440), (960, 540)]),
            Size {
                width: 960 - MARGIN.0,
                height: 540 - MARGIN.1,
                maximized: true,
            }
        );
        assert_eq!(large.fit(&[(2560, 1440)]), large);
        assert_eq!(large.fit(&[]), large, "no monitor known");
        assert_eq!(
            large.fit(&[(400, 320)]),
            Size {
                width: LEAST.0,
                height: LEAST.1,
                maximized: true,
            }
        );
        let tiny = large.fit(&[(320, 240)]);
        assert_eq!((tiny.width, tiny.height), (320, 240));
    }

    /// A size written is read back; a missing file, or one that isn't a
    /// size, is none.
    #[test]
    fn a_size_kept_is_read_back() {
        let dir = std::env::temp_dir().join(format!("pila-settings-size-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = dir.join("pila-settings").join("window.json");
        assert_eq!(read(&file), None);
        let size = Size {
            width: 700,
            height: 500,
            maximized: true,
        };
        write(&file, size).unwrap();
        assert_eq!(read(&file), Some(size));
        for odd in [
            "",
            "{}",
            "{\"width\": 700}",
            "{\"width\": -1, \"height\": 500}",
            "{\"width\": \"700\", \"height\": 500}",
            "[700, 500]",
        ] {
            std::fs::write(&file, odd).unwrap();
            assert_eq!(read(&file), None, "{odd:?}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
