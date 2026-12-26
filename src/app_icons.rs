//! Apps' icons in Pila's title bars (`icon` in `button-layout`): which one a
//! window has, looked up and drawn on a thread (`Pila::window_icon`).
//!
//! In order: what the app sets with xdg-toplevel-icon-v1 (a name in the icon
//! theme, then its pixels), its desktop entry's `Icon`, an icon named as its
//! app id, and the theme's generic one. Each window keeps its own, looked up
//! again when what it depends on changes, `icon-theme` included.

use std::{
    cell::RefCell,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
};

use resvg::{tiny_skia, usvg};
use smithay::{
    desktop::Window,
    reexports::wayland_server::{
        protocol::{wl_buffer::WlBuffer, wl_shm, wl_surface::WlSurface},
        DisplayHandle,
    },
    wayland::{
        compositor::{with_states, Cacheable},
        shm::{with_buffer_contents, BufferData},
        xdg_toplevel_icon::ToplevelIconCachedState,
    },
};
use tracing::debug;

use crate::{
    desktop_entry::{data_dirs, is_file_name, lines, open_plain, read_text},
    Pila,
};

/// The size icons are kept at, in pixels: a title bar's (`decoration.rs`) at
/// a scale of 4. Smaller ones are kept as they are.
const SIDE: u32 = 64;
/// The largest PNG icon read, a side: a small file can hold a huge picture.
const MAX_SIDE: u32 = 1024;
/// The largest picture taken from a client, a side: it's copied and scaled on
/// the event loop.
const MAX_CLIENT_SIDE: u32 = 512;
/// The most read of an icon's file.
const MAX_FILE: u64 = 4 * 1024 * 1024;
/// The most read of a theme's `index.theme` (hicolor's is about 50 KiB).
const MAX_INDEX: u64 = 1024 * 1024;
/// The most themes looked in: a theme's parents, and theirs.
const MAX_THEMES: usize = 16;
/// The icon of a window with none of its own, in the freedesktop.org names.
const GENERIC: &str = "application-x-executable";

/// The sizes clients are told to send (logical, `icon_size`): the title
/// bar's, at the usual scales.
pub const CLIENT_SIZES: [i32; 3] = [16, 32, 64];

/// An icon's picture: a square of premultiplied ARGB8888 (little-endian: B,
/// G, R, A), `SIDE` at most.
#[derive(Debug, PartialEq, Eq)]
pub struct AppIcon {
    side: u32,
    pixels: Vec<u8>,
}

impl AppIcon {
    /// `width` x `height` pixels, four bytes each as in `AppIcon`: centered in
    /// a square, and no larger than `SIDE`. `None` for no pixels.
    fn new(width: u32, height: u32, pixels: &[u8]) -> Option<Self> {
        let side = width.max(height);
        if width == 0 || height == 0 || pixels.len() != (width * height * 4) as usize {
            return None;
        }
        let mut square = vec![0; (side * side * 4) as usize];
        let (left, top) = ((side - width) / 2, (side - height) / 2);
        for (y, row) in pixels.chunks_exact(width as usize * 4).enumerate() {
            let start = (((top as usize + y) * side as usize) + left as usize) * 4;
            square[start..start + row.len()].copy_from_slice(row);
        }
        let icon = AppIcon {
            side,
            pixels: square,
        };
        Some(if side > SIDE {
            AppIcon {
                side: SIDE,
                pixels: icon.scaled(SIDE),
            }
        } else {
            icon
        })
    }

    /// Its pixels at `side` x `side`: each the average of what it covers.
    pub fn scaled(&self, side: u32) -> Vec<u8> {
        if side == self.side {
            return self.pixels.clone();
        }
        let step = f64::from(self.side) / f64::from(side);
        // The source pixels a target one covers along an axis, and how much
        // of each.
        let covered = |i: u32| {
            let (start, end) = (f64::from(i) * step, f64::from(i + 1) * step);
            (start as u32..(end.ceil() as u32).min(self.side)).map(move |s| {
                let weight = end.min(f64::from(s + 1)) - start.max(f64::from(s));
                (s, weight.max(0.0))
            })
        };
        let mut out = Vec::with_capacity((side * side * 4) as usize);
        for y in 0..side {
            for x in 0..side {
                let mut sum = [0.0; 4];
                for (sy, wy) in covered(y) {
                    for (sx, wx) in covered(x) {
                        let i = ((sy * self.side + sx) * 4) as usize;
                        for (sum, byte) in sum.iter_mut().zip(&self.pixels[i..i + 4]) {
                            *sum += f64::from(*byte) * wx * wy;
                        }
                    }
                }
                out.extend(sum.map(|v| (v / (step * step)).round() as u8));
            }
        }
        out
    }
}

/// The icon a client gave its toplevel (xdg-toplevel-icon-v1), double-buffered
/// with the surface state. The pixels are copied as it's set: the client may
/// destroy its icon and buffers then, and the window keeps the icon.
#[derive(Debug, Default, Clone)]
struct ClientIcon {
    name: Option<String>,
    pixels: Option<Arc<AppIcon>>,
}

impl Cacheable for ClientIcon {
    fn commit(&mut self, _dh: &DisplayHandle) -> Self {
        self.clone()
    }
    fn merge_into(self, into: &mut Self, _dh: &DisplayHandle) {
        *into = self;
    }
}

/// `surface`'s client set its icon (or took it off), for its next commit.
pub fn client_icon_set(surface: &WlSurface) {
    with_states(surface, |states| {
        let set = {
            let mut icon = states.cached_state.get::<ToplevelIconCachedState>();
            let icon = icon.pending();
            ClientIcon {
                name: icon.icon_name().map(str::to_string),
                pixels: best_buffer(icon.buffers()).map(Arc::new),
            }
        };
        *states.cached_state.get::<ClientIcon>().pending() = set;
    });
}

/// The picture in the smallest of `buffers` with all the pixels kept (`SIDE`),
/// else in the largest.
fn best_buffer(buffers: &[(WlBuffer, i32)]) -> Option<AppIcon> {
    let side = |buffer: &WlBuffer| {
        let data = with_buffer_contents(buffer, |_, _, data| data).ok()?;
        let side = u32::try_from(data.width).ok()?;
        (side <= MAX_CLIENT_SIDE).then_some(side)
    };
    let (_, buffer) = buffers
        .iter()
        .filter_map(|(buffer, _)| Some((side(buffer)?, buffer)))
        .min_by_key(|(side, _)| size_rank(*side))?;
    with_buffer_contents(buffer, |data, len, layout| {
        // Safety: Smithay checked the pool holds `len` bytes, and guards
        // against a client shrinking it meanwhile.
        let pool = unsafe { std::slice::from_raw_parts(data, len) };
        shm_pixels(pool, layout)
    })
    .ok()?
}

/// How far a picture `side` pixels wide is from the one wanted, to compare:
/// the smallest with `SIDE` pixels first, then the largest.
fn size_rank(side: u32) -> (bool, u32) {
    if side >= SIDE {
        (false, side)
    } else {
        (true, SIDE - side)
    }
}

/// The picture of a shm buffer, `pool` its pool's bytes.
fn shm_pixels(pool: &[u8], layout: BufferData) -> Option<AppIcon> {
    let opaque = match layout.format {
        wl_shm::Format::Argb8888 => false,
        wl_shm::Format::Xrgb8888 => true,
        _ => return None,
    };
    let [width, height, stride, offset] =
        [layout.width, layout.height, layout.stride, layout.offset]
            .map(|v| usize::try_from(v).ok());
    let (width, height, stride, offset) = (width?, height?, stride?, offset?);
    let mut pixels = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        let start = offset + y * stride;
        pixels.extend_from_slice(pool.get(start..start + width * 4)?);
    }
    if opaque {
        pixels.iter_mut().skip(3).step_by(4).for_each(|a| *a = 255);
    }
    AppIcon::new(width as u32, height as u32, &pixels)
}

/// What a window's icon depends on.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Wanted {
    name: Option<String>,
    pixels: Option<Arc<AppIcon>>,
    app_id: String,
    theme: String,
}

/// A window's icon, in its user data.
#[derive(Default)]
struct WindowIcon {
    /// What the last lookup started was for.
    wanted: Option<Wanted>,
    /// A thread is looking it up: one at a time, however often the app
    /// changes it.
    loading: bool,
    /// The last one found, shown until the next is.
    icon: Option<Arc<AppIcon>>,
}

impl Pila {
    /// The icon to draw in `window`'s title bar; none until it's found, and a
    /// redraw is asked then.
    pub(crate) fn window_icon(&self, window: &Window) -> Option<Arc<AppIcon>> {
        let client = window
            .toplevel()
            .map(|toplevel| {
                with_states(toplevel.wl_surface(), |states| {
                    let mut icon = states.cached_state.get::<ClientIcon>();
                    icon.current().clone()
                })
            })
            .unwrap_or_default();
        let wanted = Wanted {
            name: client.name,
            pixels: client.pixels,
            app_id: crate::foreign_toplevel::app_id(window),
            theme: self.config.icon_theme.clone(),
        };
        let mut shown = slot(window).borrow_mut();
        if !shown.loading && shown.wanted.as_ref() != Some(&wanted) {
            shown.wanted = Some(wanted.clone());
            let window = window.clone();
            shown.loading = self.off_loop(
                "pila-app-icon",
                move || find(&wanted, &data_dirs()),
                move |state, icon| {
                    let mut shown = slot(&window).borrow_mut();
                    shown.loading = false;
                    shown.icon = icon;
                    drop(shown);
                    // Also looks up what changed meanwhile.
                    state.queue_redraw_window(&window);
                },
            );
        }
        shown.icon.clone()
    }
}

fn slot(window: &Window) -> &RefCell<WindowIcon> {
    window
        .user_data()
        .get_or_insert(|| RefCell::new(WindowIcon::default()))
}

/// The icon for `wanted`, its files under `data_dirs`.
fn find(wanted: &Wanted, data_dirs: &[PathBuf]) -> Option<Arc<AppIcon>> {
    let icons = IconDirs::new(&wanted.theme, data_dirs);
    let named = |name: &str| icons.load(name).map(Arc::new);
    wanted
        .name
        .as_deref()
        .and_then(named)
        .or_else(|| wanted.pixels.clone())
        .or_else(|| {
            let icon = crate::desktop_entry::app_icon(&wanted.app_id, data_dirs)?;
            // Installed with the app, it may name a file.
            let path = Path::new(&icon);
            if path.is_absolute() {
                load_file(path).map(Arc::new)
            } else {
                named(&icon)
            }
        })
        .or_else(|| named(&wanted.app_id))
        .or_else(|| named(GENERIC))
}

/// Where an icon is looked for, in order.
struct IconDirs(Vec<PathBuf>);

impl IconDirs {
    /// `theme`'s directories, its parents' and hicolor's (where apps install
    /// their own), each theme's nearest to the size wanted first; then those
    /// of icons in no theme.
    fn new(theme: &str, data_dirs: &[PathBuf]) -> Self {
        let home = std::env::var_os("HOME").map(|home| Path::new(&home).join(".icons"));
        let bases: Vec<PathBuf> = home
            .into_iter()
            .chain(data_dirs.iter().map(|dir| dir.join("icons")))
            .collect();
        let mut dirs = Vec::new();
        let mut themes = vec![theme.to_string()];
        let mut next = 0;
        while let Some(theme) = themes.get(next).cloned() {
            next += 1;
            let index = bases
                .iter()
                .find_map(|base| read_text(&base.join(&theme).join("index.theme"), MAX_INDEX));
            if let Some(index) = index {
                let Index { parents, subdirs } = Index::parse(&index);
                for subdir in subdirs {
                    dirs.extend(bases.iter().map(|b| b.join(&theme).join(&subdir)));
                }
                for parent in parents {
                    if themes.len() < MAX_THEMES && is_file_name(&parent) {
                        push_new(&mut themes, parent);
                    }
                }
            }
            if next == themes.len() {
                push_new(&mut themes, "hicolor".to_string());
            }
        }
        dirs.extend(bases);
        dirs.extend(data_dirs.iter().map(|dir| dir.join("pixmaps")));
        IconDirs(dirs)
    }

    /// The icon called `name`.
    fn load(&self, name: &str) -> Option<AppIcon> {
        if !is_file_name(name) {
            return None;
        }
        let files = ["svg", "png"].map(|extension| format!("{name}.{extension}"));
        self.0
            .iter()
            .flat_map(|dir| files.iter().map(move |file| dir.join(file)))
            .find_map(|path| load_file(&path))
    }
}

fn push_new(themes: &mut Vec<String>, theme: String) {
    if !themes.contains(&theme) {
        themes.push(theme);
    }
}

/// What an `index.theme` says.
#[derive(Debug, Default, PartialEq)]
struct Index {
    parents: Vec<String>,
    /// The directories with icons, the nearest to the size wanted first.
    subdirs: Vec<String>,
}

impl Index {
    fn parse(text: &str) -> Self {
        /// A directory's size in pixels.
        struct Size {
            size: u32,
            scale: u32,
            /// The largest it's for, if scalable.
            max: Option<u32>,
            scalable: bool,
        }
        let mut parents = Vec::new();
        let mut sizes: Vec<(&str, Size)> = Vec::new();
        for (group, key, value) in lines(text) {
            if group == "Icon Theme" {
                if key == "Inherits" {
                    parents = value.split(',').map(|p| p.trim().to_string()).collect();
                }
                continue;
            }
            if sizes.last().is_none_or(|(dir, _)| *dir != group) {
                let size = Size {
                    size: 0,
                    scale: 1,
                    max: None,
                    scalable: false,
                };
                sizes.push((group, size));
            }
            let Some((_, size)) = sizes.last_mut() else {
                continue;
            };
            let number = || value.parse::<u32>().ok().filter(|n| *n <= 4096);
            match key {
                "Size" => size.size = number().unwrap_or(0),
                "Scale" => size.scale = number().unwrap_or(1),
                "MaxSize" => size.max = number(),
                "Type" => size.scalable = value == "Scalable",
                _ => {}
            }
        }
        sizes.retain(|(_, size)| size.size > 0);
        sizes.sort_by_key(|(_, dir)| {
            let largest = dir.max.filter(|_| dir.scalable).unwrap_or(dir.size);
            size_rank(largest * dir.scale)
        });
        Index {
            parents,
            subdirs: sizes.iter().map(|(dir, _)| (*dir).to_string()).collect(),
        }
    }
}

/// The picture in an SVG or PNG file; `None` if there's none that can be
/// drawn (said in the debug log if the file is there).
fn load_file(path: &Path) -> Option<AppIcon> {
    let mut bytes = Vec::new();
    open_plain(path)?
        .take(MAX_FILE)
        .read_to_end(&mut bytes)
        .ok()?;
    let drawn = if path.extension().is_some_and(|e| e == "svg") {
        draw_svg(&bytes)
    } else {
        decode_png(&bytes)
    };
    match drawn {
        Ok(pixmap) => {
            let mut pixels = pixmap.data().to_vec();
            // R, G, B, A, premultiplied.
            for pixel in pixels.as_chunks_mut::<4>().0 {
                pixel.swap(0, 2);
            }
            AppIcon::new(pixmap.width(), pixmap.height(), &pixels)
        }
        Err(err) => {
            debug!(path = %path.display(), err, "can't draw an app's icon");
            None
        }
    }
}

/// An SVG file drawn as large as fits in `SIDE`.
fn draw_svg(bytes: &[u8]) -> Result<tiny_skia::Pixmap, String> {
    let resolvers = usvg::Resolvers {
        image_href: usvg::ImageHrefResolver {
            // No other file is read for it.
            resolve_string: Box::new(|_, _, _| None),
            ..Default::default()
        },
    };
    let tree = usvg::Tree::from_data(bytes, &usvg::Options::default(), &resolvers)
        .map_err(|err| err.to_string())?;
    let size = tree.size();
    let scale = SIDE as f32 / size.width().max(size.height());
    let side = |v: f32| ((v * scale).round() as u32).clamp(1, SIDE);
    let mut pixmap =
        tiny_skia::Pixmap::new(side(size.width()), side(size.height())).ok_or("no room for it")?;
    let scale = tiny_skia::Transform::from_scale(scale, scale);
    resvg::render(&tree, scale, &mut pixmap.as_mut());
    Ok(pixmap)
}

fn decode_png(bytes: &[u8]) -> Result<tiny_skia::Pixmap, String> {
    let reader = png::Decoder::new(std::io::Cursor::new(bytes))
        .read_info()
        .map_err(|err| err.to_string())?;
    let (width, height) = reader.info().size();
    if width.max(height) > MAX_SIDE {
        return Err(format!("{width}x{height}, over {MAX_SIDE} pixels a side"));
    }
    tiny_skia::Pixmap::decode_png(bytes).map_err(|err| err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: [u8; 4] = [0, 0, 255, 255];
    const CLEAR: [u8; 4] = [0; 4];

    #[test]
    fn a_picture_is_kept_square_and_small() {
        // Twice as wide as tall: clear above and below.
        let icon = AppIcon::new(4, 2, &RED.repeat(8)).unwrap();
        assert_eq!(icon.side, 4);
        let rows: Vec<_> = icon.pixels.chunks(16).collect();
        assert_eq!(rows[0], CLEAR.repeat(4));
        assert_eq!(rows[1], RED.repeat(4));
        assert_eq!(rows[2], RED.repeat(4));
        assert_eq!(rows[3], CLEAR.repeat(4));
        let large = AppIcon::new(200, 200, &RED.repeat(200 * 200)).unwrap();
        assert_eq!(large.side, SIDE);
        assert_eq!(large.pixels, RED.repeat((SIDE * SIDE) as usize));
        assert!(AppIcon::new(0, 4, &[]).is_none());
        assert!(AppIcon::new(2, 2, &[0; 4]).is_none());
    }

    #[test]
    fn a_picture_is_scaled_by_averaging() {
        let row = [RED, CLEAR, RED, CLEAR].concat();
        let icon = AppIcon::new(4, 4, &row.repeat(4)).unwrap();
        assert_eq!(icon.scaled(2), [0, 0, 128, 128].repeat(4));
        assert_eq!(icon.scaled(4), icon.pixels);
        // Across pixels, by how much of each; and larger.
        assert_eq!(&icon.scaled(3)[..4], [0, 0, 191, 191]);
        assert_eq!(&icon.scaled(8)[..16], [RED, RED, CLEAR, CLEAR].concat());
    }

    #[test]
    fn a_themes_directories_come_nearest_to_the_size_first() {
        let index = Index::parse(
            "[Icon Theme]\nName=T\nInherits=Papirus, Adwaita\nDirectories=16,48,64,big,scalable,32x2\n\n\
             [16]\nSize=16\nType=Fixed\n\n[48]\nSize=48\nMaxSize=512\n\n[128]\nSize=128\n\n\
             [64]\nSize=64\n\n[scalable]\nSize=16\nMaxSize=256\nType=Scalable\n\n\
             [32@2x]\nSize=32\nScale=2\n\n[bad]\nSize=x\n\n[none]\nContext=Apps\n",
        );
        assert_eq!(index.parents, ["Papirus", "Adwaita"]);
        assert_eq!(
            index.subdirs,
            ["64", "32@2x", "128", "scalable", "48", "16"]
        );
        assert_eq!(Index::parse(""), Index::default());
    }

    /// A small file can hold a picture too large to decode.
    #[test]
    fn a_huge_png_isnt_decoded() {
        let png = |side: u32| {
            let mut out = Vec::new();
            let mut encoder = png::Encoder::new(&mut out, side, side);
            encoder.set_color(png::ColorType::Grayscale);
            let mut writer = encoder.write_header().unwrap();
            writer
                .write_image_data(&vec![255; (side * side) as usize])
                .unwrap();
            writer.finish().unwrap();
            out
        };
        assert_eq!(decode_png(&png(MAX_SIDE)).unwrap().width(), MAX_SIDE);
        let err = decode_png(&png(MAX_SIDE + 1)).unwrap_err();
        assert!(err.contains("over 1024 pixels"), "{err}");
    }

    /// Nothing outside an SVG is read for it.
    #[test]
    fn an_svg_reads_no_other_file() {
        let dir = std::env::temp_dir().join(format!("pila-svg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let other = dir.join("other.svg");
        let svg = |inside: &str| {
            format!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" \
                 xmlns:xlink=\"http://www.w3.org/1999/xlink\" width=\"8\" height=\"4\">{inside}</svg>"
            )
        };
        let rect = "<rect width=\"8\" height=\"4\" fill=\"red\"/>";
        std::fs::write(&other, svg(rect)).unwrap();
        let drawn = draw_svg(svg(rect).as_bytes()).unwrap();
        assert_eq!((drawn.width(), drawn.height()), (SIDE, SIDE / 2));
        assert!(drawn.data().iter().any(|b| *b != 0));
        let image = format!(
            "<image width=\"8\" height=\"4\" xlink:href=\"{}\"/>",
            other.display()
        );
        let drawn = draw_svg(svg(&image).as_bytes()).unwrap();
        assert!(drawn.data().iter().all(|b| *b == 0));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_shm_buffer_outside_its_pool_is_no_picture() {
        let layout = |offset, format| BufferData {
            offset,
            width: 2,
            height: 2,
            stride: 12,
            format,
        };
        let pool = [1, 2, 3, 0].repeat(6);
        assert!(shm_pixels(&pool, layout(0, wl_shm::Format::Argb8888)).is_some());
        assert!(shm_pixels(&pool, layout(8, wl_shm::Format::Argb8888)).is_none());
        assert!(shm_pixels(&pool, layout(0, wl_shm::Format::Rgb565)).is_none());
        let opaque = shm_pixels(&pool, layout(0, wl_shm::Format::Xrgb8888)).unwrap();
        assert_eq!(opaque.pixels, [1, 2, 3, 255].repeat(4));
    }
}
