//! Server-side decorations: a title bar above the window (drag to move,
//! maximize and close buttons) and an invisible resize border around it.
//!
//! Only windows that agreed to server-side decorations get these (see
//! `XdgDecorationHandler` in `handlers/xdg_shell.rs`); fullscreen windows get
//! neither, maximized windows get no resize border. The window's position in
//! the `Space` stays its geometry origin; the title bar sits directly above it.
//!
//! Layout decisions (placement, maximize) use the *pending* decoration mode,
//! which pila decides; drawing and hit testing use the *committed* state, so a
//! bar only appears once the client has agreed to stop drawing its own.

use std::{cell::RefCell, sync::Arc};

use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            element::{
                memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement},
                solid::{SolidColorBuffer, SolidColorRenderElement},
                Element, Kind,
            },
            gles::GlesRenderer,
        },
    },
    desktop::Window,
    reexports::wayland_protocols::xdg::{
        decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode as DecorationMode,
        shell::server::xdg_toplevel,
    },
    utils::{Logical, Physical, Point, Rectangle, Scale, Size, Transform},
};
use tracing::warn;

use crate::{
    app_icons::AppIcon,
    config::Colors,
    grabs::resize_grab::ResizeEdge,
    render::PilaRenderElement,
    rounded::{self, Corners, RoundedSolid},
};

pub const TITLE_BAR_HEIGHT: i32 = 28;

/// The height in physical pixels of a title bar whose top is at `top` (relative
/// to the output): down to where the window below it starts. Its height
/// rounded by itself can be a pixel off at a fractional scale.
pub(crate) fn physical_bar_height(top: i32, scale: Scale<f64>) -> i32 {
    let edge = |y: i32| (f64::from(y) * scale.y).round() as i32;
    edge(top + TITLE_BAR_HEIGHT) - edge(top)
}

/// Width of each button cell (clickable and hover-highlighted), at either
/// end of the bar (`ButtonLayout`). Cells are the full bar height.
const BUTTON_WIDTH: i32 = 36;
/// The most buttons a bar has: minimize, maximize and close.
const BUTTONS: i32 = 3;
/// The app's icon, centered in a square cell: as far from the bar's end as
/// from its top, as elsewhere (KDE, Openbox).
const ICON_SIZE: i32 = 16;
const ICON_CELL_WIDTH: i32 = TITLE_BAR_HEIGHT;
/// Narrower than this (its buttons, the icon and the title's padding), a bar
/// has no icon: a window can be made as narrow as its buttons (`min_size`).
const MIN_WIDTH_WITH_ICON: i32 = BUTTONS * BUTTON_WIDTH + ICON_CELL_WIDTH + 2 * TITLE_PADDING;
/// Space between the bar's left end and the title, and between the title and
/// the buttons.
const TITLE_PADDING: i32 = 10;
/// Narrower than this, the title isn't drawn at all.
const MIN_TITLE_WIDTH: i32 = 24;
/// The widest title texture: more than any screen shows. A client can make
/// its window far wider (a subsurface stretches the geometry's bounds), and
/// the texture is width x height x 4 bytes.
const MAX_TITLE_WIDTH: i32 = 8192;
/// Width of the invisible resize border outside the window and title bar.
const BORDER: i32 = 6;
/// Distance from a corner, along each edge, that resizes diagonally.
const CORNER: i32 = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TitleBarPart {
    Drag,
    Minimize,
    Maximize,
    Close,
}

/// What a cell at an end of a title bar holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cell {
    /// The app's icon (`app_icons.rs`): only shown, the bar is dragged by it.
    Icon,
    Button(TitleBarPart),
}

/// What a title bar has at each end, in order from left to right
/// (`button-layout`, in GNOME's `button-layout` format: the left end's
/// names, a colon, the right end's).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ButtonLayout {
    /// The cells, the left end's first; `Icon` past `len`.
    cells: [Cell; BUTTONS as usize + 1],
    /// How many there are.
    len: u8,
    /// How many of them are at the left end.
    left: u8,
}

/// GNOME's names for what Pila's bar has no button for, which a layout
/// copied from GNOME may hold: left out.
const GNOME_ONLY_BUTTONS: [&str; 3] = ["appmenu", "menu", "spacer"];

impl ButtonLayout {
    /// `button-layout` as written: names separated by commas, the left
    /// end's before the colon and the right end's after it (no colon: all
    /// at the left end, as in GNOME). `minimize`, `maximize`, `close`
    /// and `icon`, each once at most; GNOME's names for buttons Pila doesn't draw are
    /// left out.
    pub fn parse(value: &str) -> Result<Self, String> {
        let (left, right) = value.split_once(':').unwrap_or((value, ""));
        let mut layout = ButtonLayout {
            cells: [Cell::Icon; BUTTONS as usize + 1],
            len: 0,
            left: 0,
        };
        for (end, names) in [(0, left), (1, right)] {
            for name in names.split(',').map(str::trim).filter(|n| !n.is_empty()) {
                let cell = match name {
                    "icon" => Cell::Icon,
                    "minimize" => Cell::Button(TitleBarPart::Minimize),
                    "maximize" => Cell::Button(TitleBarPart::Maximize),
                    "close" => Cell::Button(TitleBarPart::Close),
                    _ if GNOME_ONLY_BUTTONS.contains(&name) => continue,
                    _ => {
                        return Err(format!(
                            "button-layout = {value:?}: {name:?} isn't a button; \
                             the buttons are \"minimize\", \"maximize\" and \"close\", and \
                             \"icon\" the app's icon, like \":minimize,maximize,close\""
                        ))
                    }
                };
                if layout.all().contains(&cell) {
                    return Err(format!(
                        "button-layout = {value:?}: {name:?} is there twice"
                    ));
                }
                layout.cells[usize::from(layout.len)] = cell;
                layout.len += 1;
                if end == 0 {
                    layout.left += 1;
                }
            }
        }
        Ok(layout)
    }

    /// Whether it shows the app's icon.
    pub fn has_icon(&self) -> bool {
        self.all().contains(&Cell::Icon)
    }

    fn all(&self) -> &[Cell] {
        &self.cells[..usize::from(self.len)]
    }

    /// The cells at the left end, from left to right.
    fn left(&self) -> &[Cell] {
        &self.cells[..usize::from(self.left)]
    }

    /// The cells at the right end, from left to right.
    fn right(&self) -> &[Cell] {
        &self.cells[usize::from(self.left)..usize::from(self.len)]
    }
}

/// Whether a bar `width` wide has this cell: no maximize for a window that
/// can't change size (`fill::resizable`), no icon in a bar too narrow for it.
fn has_cell(cell: Cell, width: i32, maximize: bool) -> bool {
    match cell {
        Cell::Icon => width >= MIN_WIDTH_WITH_ICON,
        Cell::Button(part) => maximize || part != TitleBarPart::Maximize,
    }
}

fn cell_width(cell: Cell) -> i32 {
    match cell {
        Cell::Icon => ICON_CELL_WIDTH,
        Cell::Button(_) => BUTTON_WIDTH,
    }
}

/// A bar's cells, each with its x from the bar's left end, for a bar `width`
/// wide; without those it doesn't have (`has_cell`), the others at that end
/// closing up.
fn cells(
    layout: &ButtonLayout,
    width: i32,
    maximize: bool,
) -> impl Iterator<Item = (Cell, i32)> + '_ {
    // Nothing allocated: a hit test runs on every pointer motion.
    let (_, right_width) = cell_widths(layout, width, maximize);
    [(layout.left(), 0), (layout.right(), width - right_width)]
        .into_iter()
        .flat_map(move |(end, start)| {
            let mut next = start;
            end.iter()
                .copied()
                .filter(move |cell| has_cell(*cell, width, maximize))
                .map(move |cell| {
                    let x = next;
                    next += cell_width(cell);
                    (cell, x)
                })
        })
}

/// How wide the cells at each end of a bar `width` wide are: left, right.
fn cell_widths(layout: &ButtonLayout, width: i32, maximize: bool) -> (i32, i32) {
    let cells_width = |end: &[Cell]| {
        end.iter()
            .filter(|cell| has_cell(**cell, width, maximize))
            .map(|cell| cell_width(*cell))
            .sum()
    };
    (cells_width(layout.left()), cells_width(layout.right()))
}

/// A pila-drawn (or pila-handled) part of a window, as opposed to a client surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decoration {
    TitleBar(TitleBarPart),
    Border(ResizeEdge),
}

/// Whether pila has chosen server-side decorations for this window. For
/// layout; may be ahead of what the client has acked.
pub fn is_ssd(window: &Window) -> bool {
    // X11 windows get pila's decorations unless they draw their own
    // (Motif hints) or are menus/tooltips, override-redirect or managed.
    if let Some(x11) = window.x11_surface() {
        return !x11.is_decorated()
            && !x11.is_override_redirect()
            && !crate::xwayland::is_managed_popup(window);
    }
    bar_forced(window)
        || window.toplevel().is_some_and(|t| {
            t.with_pending_state(|state| state.decoration_mode == Some(DecorationMode::ServerSide))
        })
}

/// Whether a window rule hides pila's title bar (`title-bar = false`): the
/// window stays server-side decorated, so the client draws none either.
fn bar_hidden(window: &Window) -> bool {
    crate::rules::with_window_props(window, |props| props.title_bar == Some(false))
}

/// Whether a window rule puts pila's title bar on a Wayland window
/// (`title-bar = true`) whatever it asked for: one that negotiates its
/// decorations is told server-side (`Pila::apply_title_bar_rule`), one that doesn't
/// draws its own and gets pila's above it.
pub fn bar_forced(window: &Window) -> bool {
    window.toplevel().is_some()
        && crate::rules::with_window_props(window, |props| props.title_bar == Some(true))
}

/// Whether a title bar is drawn: the client acked server-side decorations (or
/// a rule puts one on it), isn't fullscreen and no rule hides it.
pub fn has_title_bar(window: &Window) -> bool {
    if bar_hidden(window) {
        return false;
    }
    if let Some(x11) = window.x11_surface() {
        return is_ssd(window) && !x11.is_fullscreen();
    }
    let forced = bar_forced(window);
    window.toplevel().is_some_and(|t| {
        t.with_committed_state(|state| {
            state.is_some_and(|state| {
                (forced || state.decoration_mode == Some(DecorationMode::ServerSide))
                    && !state.states.contains(xdg_toplevel::State::Fullscreen)
            })
        })
    })
}

/// Height taken above a window at `loc` (its geometry origin) by its title bar,
/// for layout: 0 unless the window is server-side decorated, not fullscreen
/// and its bar isn't hidden by a rule.
pub fn layout_offset(window: &Window, fullscreen: bool) -> i32 {
    if is_ssd(window) && !fullscreen && !bar_hidden(window) {
        TITLE_BAR_HEIGHT
    } else {
        0
    }
}

/// The smallest size a window laid out with Pila's title bar
/// (`layout_offset`) is resized to: as wide as the most buttons a bar has
/// and the title's padding (narrower, they'd be drawn left of the window, and
/// minimize couldn't be clicked), as tall as the bar. Nothing for one
/// without.
pub fn min_size(window: &Window) -> Size<i32, Logical> {
    if layout_offset(window, false) > 0 {
        (BUTTONS * BUTTON_WIDTH + 2 * TITLE_PADDING, TITLE_BAR_HEIGHT).into()
    } else {
        Size::default()
    }
}

/// The title bar of a window whose geometry origin is at `loc`, if it has one.
pub fn title_bar_rect(
    window: &Window,
    loc: Point<i32, Logical>,
) -> Option<Rectangle<i32, Logical>> {
    has_title_bar(window).then(|| {
        Rectangle::new(
            (loc.x, loc.y - TITLE_BAR_HEIGHT).into(),
            (window.geometry().size.w, TITLE_BAR_HEIGHT).into(),
        )
    })
}

/// Which part of a title bar `pos` is on. `pos` must be inside `bar`. The
/// buttons are where `layout` puts them; without a `maximize` button (a
/// window that can't change size, `fill::resizable`), the others at its end
/// close up (`cells`).
pub fn title_bar_part(
    bar: Rectangle<i32, Logical>,
    pos: Point<f64, Logical>,
    maximize: bool,
    layout: &ButtonLayout,
) -> TitleBarPart {
    let x = pos.x - f64::from(bar.loc.x);
    let on = |start: i32| (f64::from(start)..f64::from(start + BUTTON_WIDTH)).contains(&x);
    cells(layout, bar.size.w, maximize)
        .find_map(|(cell, start)| match cell {
            Cell::Button(part) if on(start) => Some(part),
            _ => None,
        })
        .unwrap_or(TitleBarPart::Drag)
}

/// The resize edge(s) for `pos` if it's on the invisible border around a
/// decorated, non-maximized window whose geometry origin is at `loc`.
pub fn border_edges(
    window: &Window,
    loc: Point<i32, Logical>,
    pos: Point<f64, Logical>,
) -> Option<ResizeEdge> {
    let bar = title_bar_rect(window, loc)?;
    if is_maximized(window) || !crate::fill::resizable(window) {
        return None;
    }
    // The window plus its title bar.
    let frame = Rectangle::new(
        bar.loc,
        (bar.size.w, bar.size.h + window.geometry().size.h).into(),
    )
    .to_f64();
    let outer = Rectangle::new(
        frame.loc - Point::from((BORDER as f64, BORDER as f64)),
        frame.size + (2.0 * BORDER as f64, 2.0 * BORDER as f64).into(),
    );
    if !outer.contains(pos) || frame.contains(pos) {
        return None;
    }

    // The band the pointer is in gives one edge; being within CORNER of a
    // corner along that band adds the other.
    Some(
        band_edges(
            pos.x,
            frame.loc.x,
            frame.size.w,
            ResizeEdge::LEFT,
            ResizeEdge::RIGHT,
        ) | band_edges(
            pos.y,
            frame.loc.y,
            frame.size.h,
            ResizeEdge::TOP,
            ResizeEdge::BOTTOM,
        ),
    )
}

/// One axis of `border_edges`: `low` if `p` is before the frame (or within
/// CORNER of its start), `high` if past it (or within CORNER of its end).
fn band_edges(p: f64, start: f64, len: f64, low: ResizeEdge, high: ResizeEdge) -> ResizeEdge {
    let end = start + len;
    let corner = CORNER as f64;
    if p < start + corner {
        low
    } else if p >= end - corner {
        high
    } else {
        ResizeEdge::empty()
    }
}

/// Which glyph a button shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Icon {
    Close,
    Minimize,
    Maximize,
    /// Shown on the maximize button of a maximized window.
    Restore,
}

/// A rasterized button and what it was drawn for, so it's only redrawn
/// (and re-uploaded) when the icon or its colors change.
struct ButtonTexture {
    /// Icon, background, icon color, buffer scale, the rounded corner it's
    /// cut by (in buffer pixels; a button at an end of the bar, the bar's
    /// corner there) and whether it's drawn pressed.
    key: (Icon, Option<[f32; 3]>, [f32; 3], i32, Corner, bool),
    buffer: MemoryRenderBuffer,
}

/// One window's title bar buffers, kept in its user data so the damage
/// tracker sees the same elements from frame to frame. Buffers can't be
/// shared between windows: element ids must be unique within a frame.
#[derive(Default)]
struct TitleBarBuffers {
    bar: SolidColorBuffer,
    /// The rasterized parts, per buffer scale, the one drawn last at the end:
    /// a window drawn on outputs of different scales keeps each's, so drawing
    /// one doesn't replace (and re-rasterize) another's.
    scaled: Vec<(i32, ScaledParts)>,
}

/// How many scales' parts a window keeps (`TitleBarBuffers::scaled`): more
/// than outputs of different scales one window spans.
const SCALES_KEPT: usize = 3;

/// A title bar's rasterized parts at one buffer scale.
#[derive(Default)]
struct ScaledParts {
    minimize: Vec<ButtonTexture>,
    maximize: Vec<ButtonTexture>,
    close: Vec<ButtonTexture>,
    title: Vec<TitleTexture>,
    /// The app's icon, and the picture it was drawn from.
    icon: Option<(Arc<AppIcon>, MemoryRenderBuffer)>,
}

/// How many looks of a button a window keeps (`variant`): focused,
/// unfocused, hovered, pressed. Focus going back and forth (Mod+Tab) and the
/// pointer passing over a button then rasterize nothing again.
const BUTTON_LOOKS: usize = 4;

/// How many titles a window keeps: focused and unfocused.
const TITLE_LOOKS: usize = 2;

/// The texture in `slot` that `fits`, else the one `make` makes (if it
/// can), kept with the last used at the end, at most `keep` of them.
fn variant<T>(
    slot: &mut Vec<T>,
    fits: impl Fn(&T) -> bool,
    keep: usize,
    make: impl FnOnce() -> Option<T>,
) -> Option<&T> {
    match slot.iter().position(fits) {
        Some(index) => {
            let texture = slot.remove(index);
            slot.push(texture);
        }
        None => {
            let texture = make()?;
            if slot.len() >= keep {
                slot.remove(0);
            }
            slot.push(texture);
        }
    }
    slot.last()
}

/// The rendered title and what it was rendered for (text, width, color,
/// buffer scale), so it's only re-shaped when one of those changes.
struct TitleTexture {
    /// The text, its color and the buffer scale.
    key: (String, [f32; 3], i32),
    /// The room it was drawn in (logical).
    max_width: i32,
    /// The whole text fit (`text::Title::whole`).
    whole: bool,
    buffer: MemoryRenderBuffer,
    /// Width of the rendered text in logical pixels, for centering.
    width: i32,
}

impl TitleTexture {
    /// Whether it's what `key` drawn in `max_width` would be: drawn so, or
    /// the whole text, which any room it fits in leaves as it is (a resize
    /// changes the room every frame).
    fn shows(&self, key: &(String, [f32; 3], i32), max_width: i32) -> bool {
        self.key == *key && (self.max_width == max_width || (self.whole && self.width <= max_width))
    }
}

/// Where a title `text_width` wide starts in a bar at `bar_x`, `bar_width`
/// wide with cells `left` and `right` wide at its ends
/// (`cell_widths`): centered on the bar, but slid as needed to clear the
/// buttons and their padding, and never left of the left end's.
fn title_x(bar_x: i32, bar_width: i32, text_width: i32, (left, right): (i32, i32)) -> i32 {
    let centered = bar_x + (bar_width - text_width) / 2;
    let rightmost = bar_x + bar_width - right - TITLE_PADDING - text_width;
    centered.min(rightmost).max(bar_x + left + TITLE_PADDING)
}

/// The rounded corner a button is cut by, in buffer pixels: the bar's top
/// left or top right, for a button at that end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Corner {
    None,
    TopLeft(i32),
    TopRight(i32),
}

/// Whether the window is drawn maximized (its committed xdg state, or X11's
/// `_NET_WM_STATE`).
fn is_maximized(window: &Window) -> bool {
    if let Some(x11) = window.x11_surface() {
        return x11.is_maximized();
    }
    window.toplevel().is_some_and(|t| {
        t.with_committed_state(|state| {
            state.is_some_and(|s| s.states.contains(xdg_toplevel::State::Maximized))
        })
    })
}

/// Render elements for a title bar at `rect` (relative to the output origin),
/// front to back, drawn at `scale`. The textures are rasterized at that
/// scale rounded up (`scale::buffer_scale`), so they stay sharp on HiDPI
/// outputs; a window spanning outputs of different scales re-rasterizes
/// them for each.
#[expect(
    clippy::too_many_arguments,
    reason = "the title bar's state: focus, hover, press, colors, layout and icon"
)]
pub fn title_bar_elements(
    renderer: &mut GlesRenderer,
    window: &Window,
    rect: Rectangle<i32, Logical>,
    focused: bool,
    hover: Option<TitleBarPart>,
    pressed: bool,
    colors: &Colors,
    layout: &ButtonLayout,
    app_icon: Option<&Arc<AppIcon>>,
    radius: Option<f64>,
    alpha: f32,
    scale: Scale<f64>,
) -> Vec<PilaRenderElement> {
    // Rounded top corners, if the shaders for them work (`rounded.rs`).
    let shaders = radius.and_then(|_| rounded::Shaders::get(renderer));
    let radius = radius.filter(|_| shaders.is_some());
    let mut buffers = window
        .user_data()
        .get_or_insert(|| RefCell::new(TitleBarBuffers::default()))
        .borrow_mut();
    let TitleBarBuffers { bar, scaled } = &mut *buffers;

    let maximized = is_maximized(window);
    let buffer_scale = crate::scale::buffer_scale(scale);
    // This scale's parts, taken out while drawing and put back last.
    let mut parts = scaled
        .iter()
        .position(|(s, _)| *s == buffer_scale)
        .map(|i| scaled.remove(i).1)
        .unwrap_or_default();
    let ScaledParts {
        minimize,
        maximize,
        close,
        title,
        icon: icon_texture,
    } = &mut parts;
    let (bar_color, icon_color) =
        title_bar_colors(colors, focused, crate::urgency::is_urgent(window));
    // Background (none: the bar shows through) and icon color.
    let button_colors = |part| match (hover == Some(part), part) {
        (true, TitleBarPart::Close) => (Some(colors.close_hover), colors.close_hover_icon),
        (true, _) => (Some(colors.hover), colors.hover_icon),
        (false, _) => (None, icon_color),
    };
    // No maximize button for a window that can't change size: the others
    // at its end close up (`title_bar_part`).
    let has_maximize = crate::fill::resizable(window);
    let ends = cell_widths(layout, rect.size.w, has_maximize);
    let maximize_icon = if maximized {
        Icon::Restore
    } else {
        Icon::Maximize
    };

    let mut elements = Vec::with_capacity(4);
    let upload =
        |renderer: &mut GlesRenderer, buffer: &MemoryRenderBuffer, loc: Point<i32, Logical>| {
            let loc: Point<f64, Physical> = loc.to_f64().to_physical(scale);
            MemoryRenderBufferRenderElement::from_buffer(
                renderer,
                loc,
                buffer,
                (alpha < 1.0).then_some(alpha),
                None,
                None,
                Kind::Unspecified,
            )
            .map_err(|err| warn!(?err, "failed to upload title bar texture"))
            .ok()
        };

    // The title: at most the space between the left padding and the buttons,
    // centered on the bar where it fits (see `title_x`).
    let title_width = (rect.size.w - ends.0 - ends.1 - 2 * TITLE_PADDING).min(MAX_TITLE_WIDTH);
    let text = crate::not_responding::title(window, crate::foreign_toplevel::title(window));
    if title_width >= MIN_TITLE_WIDTH && !text.is_empty() {
        let key = (text, icon_color, buffer_scale);
        let fits = |texture: &TitleTexture| texture.shows(&key, title_width);
        // None until the fonts have loaded; then the next frame draws it.
        let make = || {
            let drawn = crate::text::render_title(
                &key.0,
                icon_color,
                title_width,
                TITLE_BAR_HEIGHT,
                buffer_scale,
            )?;
            Some(TitleTexture {
                buffer: drawn.buffer(TITLE_BAR_HEIGHT, buffer_scale),
                width: drawn.width / buffer_scale,
                max_width: title_width,
                whole: drawn.whole,
                key: key.clone(),
            })
        };
        // Not drawn now (the fonts taken by a thread): the last one that fits
        // until it is, rather than none for a frame.
        let drawn = variant(title, fits, TITLE_LOOKS, make).is_some();
        let shown = if drawn {
            title.last()
        } else {
            title.iter().rev().find(|t| t.width <= title_width)
        };
        if let Some(texture) = shown {
            let x = title_x(rect.loc.x, rect.size.w, texture.width, ends);
            let loc = Point::from((x, rect.loc.y));
            elements.extend(upload(renderer, &texture.buffer, loc).map(Into::into));
        }
    } else {
        title.clear();
    }

    for (cell, x) in cells(layout, rect.size.w, has_maximize) {
        let part = match cell {
            Cell::Button(part) => part,
            Cell::Icon => {
                // None until it's found: its cell stays empty.
                let Some(app_icon) = app_icon else { continue };
                if icon_texture.as_ref().is_none_or(|(of, _)| of != app_icon) {
                    *icon_texture = Some((app_icon.clone(), icon_buffer(app_icon, buffer_scale)));
                }
                let margin = (
                    (ICON_CELL_WIDTH - ICON_SIZE) / 2,
                    (TITLE_BAR_HEIGHT - ICON_SIZE) / 2,
                );
                let loc = rect.loc + Point::from((x + margin.0, margin.1));
                if let Some((_, buffer)) = icon_texture {
                    elements.extend(upload(renderer, buffer, loc).map(Into::into));
                }
                continue;
            }
        };
        let (slot, icon) = match part {
            TitleBarPart::Close => (&mut *close, Icon::Close),
            TitleBarPart::Maximize => (&mut *maximize, maximize_icon),
            TitleBarPart::Minimize => (&mut *minimize, Icon::Minimize),
            TitleBarPart::Drag => continue,
        };
        let loc = Point::from((rect.loc.x + x, rect.loc.y));
        let radius = radius.map(|radius| (radius * f64::from(buffer_scale)).round() as i32);
        let corner = match radius {
            Some(radius) if x == 0 => Corner::TopLeft(radius),
            Some(radius) if x + BUTTON_WIDTH == rect.size.w => Corner::TopRight(radius),
            _ => Corner::None,
        };
        let (background, color) = button_colors(part);
        // The hovered one held down sinks (`sunken`), the icon a pixel lower.
        let sunk = pressed && hover == Some(part);
        let background = if sunk {
            Some(sunken(part, colors, bar_color))
        } else {
            background
        };
        let key = (icon, background, color, buffer_scale, corner, sunk);
        let make = || {
            Some(ButtonTexture {
                key,
                buffer: button_buffer(icon, background, color, buffer_scale, corner, sunk),
            })
        };
        if let Some(texture) = variant(slot, |texture| texture.key == key, BUTTON_LOOKS, make) {
            elements.extend(upload(renderer, &texture.buffer, loc).map(Into::into));
        }
    }

    bar.update(rect.size, bar_color);
    let mut physical: Rectangle<i32, Physical> = rect.to_physical_precise_round(scale);
    physical.size.h = physical_bar_height(rect.loc.y, scale);
    let bar =
        SolidColorRenderElement::from_buffer(bar, physical.loc, scale, alpha, Kind::Unspecified);
    let bar = SolidColorRenderElement::new(
        bar.id().clone(),
        physical,
        bar.current_commit(),
        bar.color(),
        Kind::Unspecified,
    );
    elements.push(match (radius, &shaders) {
        (Some(radius), Some(shaders)) => {
            RoundedSolid::new(bar, shaders, radius, Corners::Top, scale).into()
        }
        _ => bar.into(),
    });
    scaled.push((buffer_scale, parts));
    if scaled.len() > SCALES_KEPT {
        scaled.remove(0);
    }
    elements
}

/// How much darker a pressed close button's background is than its hover
/// one, and another pressed button's than the bar around it.
const SUNKEN: f32 = 0.8;

/// A pressed button's background: the close button's hover red, darker;
/// another's a well darker than the bar (`bar`, opaque), as its hover color
/// is too near the bar's for a darker one to show.
/// A title bar's color and its title's and buttons': the focused window's,
/// an urgent one's (its bar asks for attention, its title as readable as
/// the focused one's), or another's, dimmed.
fn title_bar_colors(colors: &Colors, focused: bool, urgent: bool) -> ([f32; 4], [f32; 3]) {
    match (focused, urgent) {
        (true, _) => (colors.bar, colors.text),
        (false, true) => (colors.bar_urgent, colors.text),
        (false, false) => (colors.bar_inactive, colors.text_inactive),
    }
}

fn sunken(part: TitleBarPart, colors: &Colors, bar: [f32; 4]) -> [f32; 3] {
    let base = match part {
        TitleBarPart::Close => colors.close_hover,
        _ => [bar[0], bar[1], bar[2]],
    };
    base.map(|c| c * SUNKEN)
}

/// Draw one button cell (`BUTTON_WIDTH` x `TITLE_BAR_HEIGHT` logical pixels,
/// at `scale` physical pixels each): a background (transparent unless
/// hovered, so the bar shows through) and an anti-aliased 10px glyph in the
/// middle. A nonzero `corner` (buffer pixels) rounds off the top-right
/// corner: the close button's, when windows have rounded corners.
fn button_buffer(
    icon: Icon,
    background: Option<[f32; 3]>,
    color: [f32; 3],
    scale: i32,
    corner: Corner,
    sunk: bool,
) -> MemoryRenderBuffer {
    let pixels = rasterize_button(icon, background, color, scale, corner, sunk);
    MemoryRenderBuffer::from_slice(
        &pixels,
        Fourcc::Argb8888,
        (BUTTON_WIDTH * scale, TITLE_BAR_HEIGHT * scale),
        scale,
        Transform::Normal,
        None,
    )
}

/// The app's icon, `ICON_SIZE` logical pixels at `scale` physical ones each.
fn icon_buffer(icon: &AppIcon, scale: i32) -> MemoryRenderBuffer {
    let side = ICON_SIZE * scale;
    MemoryRenderBuffer::from_slice(
        &icon.scaled(side.unsigned_abs()),
        Fourcc::Argb8888,
        (side, side),
        scale,
        Transform::Normal,
        None,
    )
}

/// A round close button `diameter` logical pixels across, as the overview
/// shows on the window under the pointer (`overview.rs`): a disc of
/// `background` with the title bar's × in `color`, `scale` physical pixels
/// per logical one.
pub(crate) fn round_close_button(
    diameter: i32,
    background: [f32; 3],
    color: [f32; 3],
    scale: i32,
) -> MemoryRenderBuffer {
    let pixels = rasterize_round_close(diameter, background, color, scale);
    let side = diameter * scale;
    MemoryRenderBuffer::from_slice(
        &pixels,
        Fourcc::Argb8888,
        (side, side),
        scale,
        Transform::Normal,
        None,
    )
}

/// `round_close_button`'s premultiplied ARGB8888 pixels.
fn rasterize_round_close(
    diameter: i32,
    background: [f32; 3],
    color: [f32; 3],
    scale: i32,
) -> Vec<u8> {
    let s = f64::from(scale);
    let side = diameter * scale;
    let r = f64::from(diameter) / 2.0;
    let mut pixels = Vec::with_capacity((side * side * 4) as usize);
    for y in 0..side {
        for x in 0..side {
            let p = ((f64::from(x) + 0.5) / s, (f64::from(y) + 0.5) / s);
            let dist = (p.0 - r).hypot(p.1 - r);
            let disc = ((r - dist) * s + 0.5).clamp(0.0, 1.0) as f32;
            let glyph = glyph_coverage(Icon::Close, p, (r, r), s) as f32 * disc;
            pixels.extend(over_bgra((color, glyph), (background, disc)));
        }
    }
    pixels
}

/// A pixel of `color` at its coverage over `back` at its alpha, as
/// premultiplied ARGB8888 (little-endian: B, G, R, A).
fn over_bgra((color, coverage): ([f32; 3], f32), (back, back_alpha): ([f32; 3], f32)) -> [u8; 4] {
    let channel = |i: usize| color[i] * coverage + back[i] * back_alpha * (1.0 - coverage);
    let alpha = coverage + back_alpha * (1.0 - coverage);
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    [
        byte(channel(2)),
        byte(channel(1)),
        byte(channel(0)),
        byte(alpha),
    ]
}

/// Premultiplied ARGB8888 pixels (little-endian: B, G, R, A) for a button,
/// `scale` physical pixels per logical one, with the `corner` it's cut by;
/// `sunk`, the icon a logical pixel lower (pressed).
fn rasterize_button(
    icon: Icon,
    background: Option<[f32; 3]>,
    color: [f32; 3],
    scale: i32,
    corner: Corner,
    sunk: bool,
) -> Vec<u8> {
    // The top-left corner is the top-right one mirrored.
    let (radius, mirrored) = match corner {
        Corner::None => (0, false),
        Corner::TopLeft(radius) => (radius, true),
        Corner::TopRight(radius) => (radius, false),
    };
    let radius = f64::from(radius) / f64::from(scale);
    let (w, h) = (BUTTON_WIDTH * scale, TITLE_BAR_HEIGHT * scale);
    let s = scale as f64;
    // Glyph center, in logical pixels. At scale 1, outline edges land on
    // pixel centers, so 1px strokes are crisp; at 2, on pixel edges, where
    // 2px strokes are.
    let (cx, cy) = (
        BUTTON_WIDTH as f64 / 2.0,
        TITLE_BAR_HEIGHT as f64 / 2.0 + if sunk { 1.0 } else { 0.0 },
    );
    let mut pixels = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let p = ((x as f64 + 0.5) / s, (y as f64 + 0.5) / s);
            let shape_p = if mirrored {
                (f64::from(BUTTON_WIDTH) - p.0, p.1)
            } else {
                p
            };
            let shape =
                rounded::top_right_coverage(shape_p, f64::from(BUTTON_WIDTH), radius, s) as f32;
            let coverage = glyph_coverage(icon, p, (cx, cy), s) as f32 * shape;
            let (bg, bg_alpha) = match background {
                Some(bg) => (bg, shape),
                None => ([0.0; 3], 0.0),
            };
            pixels.extend(over_bgra((color, coverage), (bg, bg_alpha)));
        }
    }
    pixels
}

/// How much of the pixel centered at `p` the glyph covers (0..=1). `p` is
/// in logical pixels; a physical pixel is `1 / scale` of one.
fn glyph_coverage(icon: Icon, p: (f64, f64), (cx, cy): (f64, f64), scale: f64) -> f64 {
    // A stroke `width` wide along a shape at distance `dist` from p,
    // anti-aliased over one physical pixel.
    let stroke = |dist: f64, width: f64| ((width / 2.0 - dist) * scale + 0.5).clamp(0.0, 1.0);
    match icon {
        Icon::Close => {
            let r = 4.5;
            let d1 = segment_distance(p, (cx - r, cy - r), (cx + r, cy + r));
            let d2 = segment_distance(p, (cx + r, cy - r), (cx - r, cy + r));
            stroke(d1.min(d2), 1.4)
        }
        Icon::Maximize => stroke(box_sdf(p, (cx, cy), 4.5).abs(), 1.0),
        // A line along the bottom of where the maximize square sits.
        Icon::Minimize => stroke(
            segment_distance(p, (cx - 4.5, cy + 4.5), (cx + 4.5, cy + 4.5)),
            1.0,
        ),
        Icon::Restore => {
            // A front square, and the part of a back square (up and right)
            // that isn't hidden behind it. Together they span the same 10px
            // as the maximize square, with edges on pixel centers.
            let front = box_sdf(p, (cx - 1.5, cy + 1.5), 3.0);
            let back = box_sdf(p, (cx + 1.5, cy - 1.5), 3.0);
            let back = if front < -0.5 / scale {
                0.0
            } else {
                stroke(back.abs(), 1.0)
            };
            stroke(front.abs(), 1.0).max(back)
        }
    }
}

/// Distance from `p` to the segment `a`-`b`.
fn segment_distance(p: (f64, f64), a: (f64, f64), b: (f64, f64)) -> f64 {
    let (abx, aby) = (b.0 - a.0, b.1 - a.1);
    let (apx, apy) = (p.0 - a.0, p.1 - a.1);
    let t = ((apx * abx + apy * aby) / (abx * abx + aby * aby)).clamp(0.0, 1.0);
    let (dx, dy) = (apx - abx * t, apy - aby * t);
    (dx * dx + dy * dy).sqrt()
}

/// Signed distance from `p` to a square centered at `c` with half-size
/// `half` (negative inside).
fn box_sdf(p: (f64, f64), c: (f64, f64), half: f64) -> f64 {
    let qx = (p.0 - c.0).abs() - half;
    let qy = (p.1 - c.1).abs() - half;
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    outside + qx.max(qy).min(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With the example's colors, a title reads on its bar as WCAG asks of
    /// text (4.5:1); an unfocused window's, dimmed, as it asks of what's
    /// inactive and of large text (3:1). An urgent window's was the dimmed
    /// title on the urgent bar, at 1.6:1.
    #[test]
    fn titles_read_on_their_bars_with_the_default_colors() {
        let colors = crate::config::Config::default().colors;
        for (focused, urgent, least) in [
            (true, false, 4.5),
            (true, true, 4.5),
            (false, true, 4.5),
            (false, false, 3.0),
        ] {
            let ([r, g, b, _], text) = title_bar_colors(&colors, focused, urgent);
            let ratio = crate::panel::contrast(text, [r, g, b]);
            assert!(
                ratio >= least,
                "focused {focused}, urgent {urgent}: {ratio:.2}:1, under {least}:1"
            );
        }
        // A hovered button's icon on its background.
        for (icon, background) in [
            (colors.hover_icon, colors.hover),
            (colors.close_hover_icon, colors.close_hover),
        ] {
            assert!(
                crate::panel::contrast(icon, background) >= 4.5,
                "{icon:?} on {background:?}"
            );
        }
    }

    #[test]
    fn the_round_close_button_is_a_disc_with_a_cross() {
        let (bg, fg) = ([0.0, 0.0, 1.0], [1.0, 1.0, 1.0]);
        for scale in [1, 2] {
            let pixels = rasterize_round_close(28, bg, fg, scale);
            let side = 28 * scale;
            let at = |x: f64, y: f64| {
                let (x, y) = ((x * f64::from(scale)) as i32, (y * f64::from(scale)) as i32);
                let i = ((y * side + x) * 4) as usize;
                [pixels[i], pixels[i + 1], pixels[i + 2], pixels[i + 3]]
            };
            // B, G, R, A.
            assert_eq!(at(14.0, 14.0), [255, 255, 255, 255], "the cross's middle");
            assert_eq!(at(14.0, 3.0), [255, 0, 0, 255], "the disc");
            assert_eq!(at(0.5, 0.5)[3], 0, "outside the disc");
        }
    }

    #[test]
    fn a_buttons_looks_are_kept_and_made_again_only_when_gone() {
        let mut slot: Vec<u32> = Vec::new();
        let mut made = 0;
        let mut get = |slot: &mut Vec<u32>, look: u32| {
            *variant(
                slot,
                |t| *t == look,
                3,
                || {
                    made += 1;
                    Some(look)
                },
            )
            .unwrap()
        };
        // Focused, unfocused, focused again (Mod+Tab), hovered: three made.
        for look in [1, 2, 1, 3, 2, 1] {
            assert_eq!(get(&mut slot, look), look);
        }
        assert_eq!(slot, [3, 2, 1]);
        // A fourth look drops the one used longest ago.
        get(&mut slot, 4);
        assert_eq!(slot, [2, 1, 4]);
        assert_eq!(made, 4);
        // One that can't be made yet (no fonts) leaves the others.
        assert!(variant(&mut slot, |t| *t == 5, 3, || None).is_none());
        assert_eq!(slot, [2, 1, 4]);
    }

    #[test]
    fn a_whole_titles_texture_serves_any_room_it_fits_in() {
        let key = ("Files".to_string(), [1.0; 3], 1);
        let texture = |whole| TitleTexture {
            key: key.clone(),
            max_width: 300,
            whole,
            buffer: MemoryRenderBuffer::new(Fourcc::Argb8888, (1, 1), 1, Transform::Normal, None),
            width: 40,
        };
        // A resize: the room changes, the whole text still fits.
        assert!(texture(true).shows(&key, 300));
        assert!(texture(true).shows(&key, 120));
        assert!(texture(true).shows(&key, 40));
        assert!(!texture(true).shows(&key, 39));
        // Cut short ("…"): only the room it was drawn in.
        assert!(!texture(false).shows(&key, 120));
        assert!(texture(false).shows(&key, 300));
        // Another text, color or scale is another texture.
        assert!(!texture(true).shows(&("Edit".to_string(), [1.0; 3], 1), 300));
        assert!(!texture(true).shows(&("Files".to_string(), [0.5; 3], 1), 300));
        assert!(!texture(true).shows(&("Files".to_string(), [1.0; 3], 2), 300));
    }

    fn bar() -> Rectangle<i32, Logical> {
        // A 300px-wide bar at (100, 50).
        Rectangle::new((100, 50).into(), (300, TITLE_BAR_HEIGHT).into())
    }

    /// The default layout, the buttons at the right end.
    fn right_end() -> ButtonLayout {
        ButtonLayout::parse(":minimize,maximize,close").unwrap()
    }

    fn title_bar_part_3(bar: Rectangle<i32, Logical>, pos: Point<f64, Logical>) -> TitleBarPart {
        title_bar_part(bar, pos, true, &right_end())
    }

    #[test]
    fn a_button_layout_reads_like_gnomes() {
        let [minimize, maximize, close] = [
            TitleBarPart::Minimize,
            TitleBarPart::Maximize,
            TitleBarPart::Close,
        ]
        .map(Cell::Button);
        let layout = ButtonLayout::parse("close,minimize:maximize").unwrap();
        assert_eq!(
            (layout.left(), layout.right()),
            (&[close, minimize][..], &[maximize][..])
        );
        let layout = right_end();
        assert_eq!(layout.left(), &[]);
        assert_eq!(layout.right(), &[minimize, maximize, close]);
        // No colon: all at the left end; spaces and empty names don't count.
        let layout = ButtonLayout::parse(" close , maximize ").unwrap();
        assert_eq!(
            (layout.left(), layout.right()),
            (&[close, maximize][..], &[][..])
        );
        // GNOME's names for buttons Pila doesn't draw are left out.
        let layout = ButtonLayout::parse("appmenu:minimize,spacer,close").unwrap();
        assert_eq!(
            (layout.left(), layout.right()),
            (&[][..], &[minimize, close][..])
        );
        // The app's icon.
        let layout = ButtonLayout::parse("icon:minimize,maximize,close").unwrap();
        assert_eq!(
            (layout.left(), layout.right()),
            (&[Cell::Icon][..], &[minimize, maximize, close][..])
        );
        assert!(layout.has_icon() && !right_end().has_icon());
        let err = ButtonLayout::parse("icon:icon").unwrap_err();
        assert!(err.contains("\"icon\" is there twice"), "{err}");
        // No buttons at all.
        assert_eq!(ButtonLayout::parse(":").unwrap().all(), &[]);
        assert_eq!(ButtonLayout::parse("").unwrap().all(), &[]);
        let err = ButtonLayout::parse(":minimise,close").unwrap_err();
        assert!(err.contains("\"minimise\" isn't a button"), "{err}");
        let err = ButtonLayout::parse("close:minimize,close").unwrap_err();
        assert!(err.contains("\"close\" is there twice"), "{err}");
    }

    #[test]
    fn buttons_go_to_the_end_the_layout_says() {
        let y = 50.0 + TITLE_BAR_HEIGHT as f64 / 2.0;
        let layout = ButtonLayout::parse("close,minimize:maximize").unwrap();
        let part = |x: f64, maximize| title_bar_part(bar(), (x, y).into(), maximize, &layout);
        let w = BUTTON_WIDTH as f64;
        assert_eq!(part(100.0, true), TitleBarPart::Close);
        assert_eq!(part(100.0 + w - 0.5, true), TitleBarPart::Close);
        assert_eq!(part(100.0 + w, true), TitleBarPart::Minimize);
        assert_eq!(part(100.0 + 2.0 * w, true), TitleBarPart::Drag);
        assert_eq!(part(399.0, true), TitleBarPart::Maximize);
        assert_eq!(part(400.0 - w - 1.0, true), TitleBarPart::Drag);
        // Without maximize, its end has nothing; the other end is the same.
        assert_eq!(part(399.0, false), TitleBarPart::Drag);
        assert_eq!(part(100.0 + w, false), TitleBarPart::Minimize);
        assert_eq!(
            cell_widths(&layout, 300, true),
            (2 * BUTTON_WIDTH, BUTTON_WIDTH)
        );
        assert_eq!(cell_widths(&layout, 300, false), (2 * BUTTON_WIDTH, 0));
        // Without maximize between them, the others close up.
        let layout = ButtonLayout::parse("minimize,maximize,close:").unwrap();
        let part = |x: f64| title_bar_part(bar(), (x, y).into(), false, &layout);
        assert_eq!(part(100.0 + w), TitleBarPart::Close);
        assert_eq!(part(100.0 + 2.0 * w), TitleBarPart::Drag);
        // No buttons: all of it drags.
        let none = ButtonLayout::parse(":").unwrap();
        assert_eq!(
            title_bar_part(bar(), (399.0, y).into(), true, &none),
            TitleBarPart::Drag
        );
    }

    /// The icon takes a cell and is no button; a bar too narrow for it and
    /// the buttons has none, and what's at its end closes up.
    #[test]
    fn the_icon_has_a_cell_the_bar_is_dragged_by() {
        let y = 50.0 + TITLE_BAR_HEIGHT as f64 / 2.0;
        let layout = ButtonLayout::parse("icon,close:minimize,maximize").unwrap();
        let (icon, w) = (ICON_CELL_WIDTH as f64, BUTTON_WIDTH as f64);
        let part = |x: f64| title_bar_part(bar(), (x, y).into(), true, &layout);
        assert_eq!(part(100.0 + icon - 0.5), TitleBarPart::Drag);
        assert_eq!(part(100.0 + icon), TitleBarPart::Close);
        assert_eq!(part(100.0 + icon + w - 0.5), TitleBarPart::Close);
        assert_eq!(part(100.0 + icon + w), TitleBarPart::Drag);
        assert_eq!(
            cell_widths(&layout, 300, true),
            (ICON_CELL_WIDTH + BUTTON_WIDTH, 2 * BUTTON_WIDTH)
        );

        let narrow = Rectangle::new(
            bar().loc,
            (MIN_WIDTH_WITH_ICON - 1, TITLE_BAR_HEIGHT).into(),
        );
        let part = |x: f64| title_bar_part(narrow, (x, y).into(), true, &layout);
        assert_eq!(part(100.0 + w / 2.0), TitleBarPart::Close);
        assert_eq!(part(100.0 + 1.5 * w), TitleBarPart::Drag);
    }

    #[test]
    fn a_button_at_the_left_end_is_cut_by_the_top_left_corner() {
        let colors = crate::config::Config::default().colors;
        let px = |corner| {
            rasterize_button(
                Icon::Close,
                Some(colors.close_hover),
                colors.close_hover_icon,
                1,
                corner,
                false,
            )
        };
        let left = px(Corner::TopLeft(8));
        assert_eq!(alpha_at(&left, 0, 0), 0);
        assert_eq!(alpha_at(&left, BUTTON_WIDTH - 1, 0), 255);
        let right = px(Corner::TopRight(8));
        assert_eq!(alpha_at(&right, 0, 0), 255);
        assert_eq!(alpha_at(&right, BUTTON_WIDTH - 1, 0), 0);
    }

    #[test]
    fn without_maximize_minimize_takes_its_place() {
        let y = 50.0 + TITLE_BAR_HEIGHT as f64 / 2.0;
        let right = 400.0;
        let part = |x: f64| title_bar_part(bar(), (x, y).into(), false, &right_end());
        assert_eq!(part(right - 1.0), TitleBarPart::Close);
        assert_eq!(
            part(right - BUTTON_WIDTH as f64 - 1.0),
            TitleBarPart::Minimize
        );
        assert_eq!(
            part(right - 2.0 * BUTTON_WIDTH as f64 - 1.0),
            TitleBarPart::Drag
        );
    }

    #[test]
    fn title_bar_buttons_are_at_the_right_end() {
        let y = 50.0 + TITLE_BAR_HEIGHT as f64 / 2.0;
        let right = 400.0;
        assert_eq!(
            title_bar_part_3(bar(), (right - 1.0, y).into()),
            TitleBarPart::Close
        );
        assert_eq!(
            title_bar_part_3(bar(), (right - BUTTON_WIDTH as f64 - 1.0, y).into()),
            TitleBarPart::Maximize
        );
        assert_eq!(
            title_bar_part_3(bar(), (right - 2.0 * BUTTON_WIDTH as f64 - 1.0, y).into()),
            TitleBarPart::Minimize
        );
        assert_eq!(
            title_bar_part_3(bar(), (right - 3.0 * BUTTON_WIDTH as f64 - 1.0, y).into()),
            TitleBarPart::Drag
        );
        assert_eq!(
            title_bar_part_3(bar(), (101.0, y).into()),
            TitleBarPart::Drag
        );
    }

    fn alpha_at(pixels: &[u8], x: i32, y: i32) -> u8 {
        pixels[((y * BUTTON_WIDTH + x) * 4 + 3) as usize]
    }

    fn alpha_at_2x(pixels: &[u8], x: i32, y: i32) -> u8 {
        pixels[((y * BUTTON_WIDTH * 2 + x) * 4 + 3) as usize]
    }

    /// A pressed button's icon is the same a logical pixel lower, on a
    /// darker background.
    #[test]
    fn a_pressed_button_sinks() {
        let colors = crate::config::Config::default().colors;
        for scale in [1, 2] {
            let up = rasterize_button(
                Icon::Maximize,
                None,
                colors.text,
                scale,
                Corner::None,
                false,
            );
            let down =
                rasterize_button(Icon::Maximize, None, colors.text, scale, Corner::None, true);
            let row = (BUTTON_WIDTH * scale * 4) as usize;
            let lower = &down[row * scale as usize..];
            assert_eq!(&up[..lower.len()], lower, "scale {scale}");
            assert_ne!(up, down);
        }
        let close = sunken(TitleBarPart::Close, &colors, colors.bar);
        assert!((0..3).all(|i| close[i] < colors.close_hover[i]));
        let other = sunken(TitleBarPart::Maximize, &colors, colors.bar);
        assert!((0..3).all(|i| other[i] < colors.bar[i]));
    }

    #[test]
    fn button_glyphs_are_crisp_and_centered() {
        let px = rasterize_button(
            Icon::Maximize,
            None,
            crate::config::Config::default().colors.text,
            1,
            Corner::None,
            false,
        );
        // The square's left edge (x = 13.5) lands on pixel column 13.
        assert_eq!(alpha_at(&px, 13, TITLE_BAR_HEIGHT / 2), 255);
        assert_eq!(alpha_at(&px, 12, TITLE_BAR_HEIGHT / 2), 0);
        // Inside the outline and the cell's corner stay transparent.
        assert_eq!(alpha_at(&px, BUTTON_WIDTH / 2, TITLE_BAR_HEIGHT / 2), 0);
        assert_eq!(alpha_at(&px, 0, 0), 0);

        let px = rasterize_button(
            Icon::Close,
            None,
            crate::config::Config::default().colors.text,
            1,
            Corner::None,
            false,
        );
        assert!(alpha_at(&px, BUTTON_WIDTH / 2, TITLE_BAR_HEIGHT / 2) > 200); // the cross
        assert_eq!(alpha_at(&px, 0, 0), 0);

        // Hovered buttons fill their whole cell.
        let colors = crate::config::Config::default().colors;
        let px = rasterize_button(
            Icon::Close,
            Some(colors.close_hover),
            colors.close_hover_icon,
            1,
            Corner::None,
            false,
        );
        assert!(px.chunks(4).all(|p| p[3] == 255));
    }

    #[test]
    fn buttons_at_scale_2_have_crisp_2px_strokes() {
        let px = rasterize_button(
            Icon::Maximize,
            None,
            crate::config::Config::default().colors.text,
            2,
            Corner::None,
            false,
        );
        assert_eq!(px.len() as i32, BUTTON_WIDTH * 2 * TITLE_BAR_HEIGHT * 2 * 4);
        // The left edge (logical x = 13.5, 1px wide) covers columns 26-27.
        let y = TITLE_BAR_HEIGHT;
        assert_eq!(alpha_at_2x(&px, 25, y), 0);
        assert_eq!(alpha_at_2x(&px, 26, y), 255);
        assert_eq!(alpha_at_2x(&px, 27, y), 255);
        assert_eq!(alpha_at_2x(&px, 28, y), 0);
    }

    #[test]
    fn titles_center_on_the_bar_but_clear_the_buttons() {
        let buttons = BUTTONS * BUTTON_WIDTH;
        let right = (0, buttons);
        // Short title on a wide bar: centered on the whole bar.
        assert_eq!(title_x(100, 600, 80, right), 100 + (600 - 80) / 2);
        // Wider title: centering would overlap the buttons, so it slides left
        // until it ends TITLE_PADDING before them.
        let x = title_x(100, 300, 140, right);
        assert_eq!(x + 140, 100 + 300 - buttons - TITLE_PADDING);
        assert!(x < 100 + (300 - 140) / 2);
        // A title filling all the space starts at the left padding.
        let full = 300 - buttons - 2 * TITLE_PADDING;
        assert_eq!(title_x(100, 300, full, right), 100 + TITLE_PADDING);
        // Buttons at the left end: it slides right, to clear them.
        let left = (buttons, 0);
        assert_eq!(title_x(100, 300, 140, left), 100 + buttons + TITLE_PADDING);
        assert_eq!(title_x(100, 600, 80, left), 100 + (600 - 80) / 2);
    }

    #[test]
    fn band_edges_pick_side_and_corners() {
        let (low, high) = (ResizeEdge::LEFT, ResizeEdge::RIGHT);
        // Frame spans 100..400 on this axis.
        assert_eq!(band_edges(97.0, 100.0, 300.0, low, high), low); // in the border, before the frame
        assert_eq!(band_edges(403.0, 100.0, 300.0, low, high), high); // past the frame
        assert_eq!(band_edges(110.0, 100.0, 300.0, low, high), low); // within CORNER of the start
        assert_eq!(band_edges(390.0, 100.0, 300.0, low, high), high); // within CORNER of the end
        assert_eq!(
            band_edges(250.0, 100.0, 300.0, low, high),
            ResizeEdge::empty()
        ); // middle
    }
}
