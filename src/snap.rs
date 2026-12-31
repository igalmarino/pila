//! Snapping windows to half the screen, and moving/resizing them from the
//! keyboard.
//!
//! A snapped window fills a half of its output's usable area (left, right, top
//! or bottom) or a quarter (below its title bar). It remembers where it was before (`SnapState`), so
//! snapping the same side again, `restore`, or dragging it away restores that. The arrows
//! (`snap-toward <direction>`, Mod+arrows) step from a half to a quarter and around (`step`).
//! xdg windows are told they're tiled (`TiledLeft`/`TiledRight` plus top and
//! bottom), so client-side decorations can drop their shadows.
//!
//! Dragging a window with the pointer at the left/right edge of an output
//! previews the half it would snap to (`Pila::snap_preview`, drawn above the
//! windows), a quarter of the height at either end of it the quarter; the
//! bottom edge previews the bottom half, the top edge maximizing. Releasing applies it
//! (`move_grab.rs`).

use std::cell::Cell;

use smithay::{
    desktop::Window,
    output::Output,
    reexports::wayland_protocols::xdg::shell::server::xdg_toplevel,
    utils::{Logical, Point, Rectangle, Size},
};

use crate::{
    decoration,
    fill::{fill_state, is_filled},
    Pila,
};

/// How far keyboard moves and resizes go per press.
pub const KEYBOARD_STEP: i32 = 40;
/// Pointer distance from an output's side edges that counts as "at the edge".
const EDGE: f64 = 2.0;
/// The same for the top edge, wider: nested, winit draws the pila window's
/// title bar right above the output, and a button released over it never
/// reaches pila, so the preview must show before the pointer gets there.
const EDGE_TOP: f64 = 10.0;
/// The same for any edge where another output goes on: the pointer isn't
/// stopped there, so a thinner strip is all but impossible to drop on.
const EDGE_SHARED: f64 = 24.0;
/// How near a corner, along the top or bottom edge, a drag asks for a
/// quarter. Along a side, a quarter of the output's height does
/// (`edge_target`).
const CORNER: f64 = 64.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    Top,
    Bottom,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl Side {
    /// As `pila msg` and the action names say it.
    pub fn name(self) -> &'static str {
        match self {
            Side::Left => "left",
            Side::Right => "right",
            Side::Top => "top",
            Side::Bottom => "bottom",
            Side::TopLeft => "top-left",
            Side::TopRight => "top-right",
            Side::BottomLeft => "bottom-left",
            Side::BottomRight => "bottom-right",
        }
    }

    fn touches_left(self) -> bool {
        !matches!(self, Side::Right | Side::TopRight | Side::BottomRight)
    }

    fn touches_right(self) -> bool {
        !matches!(self, Side::Left | Side::TopLeft | Side::BottomLeft)
    }

    fn touches_top(self) -> bool {
        !matches!(self, Side::Bottom | Side::BottomLeft | Side::BottomRight)
    }

    fn touches_bottom(self) -> bool {
        !matches!(self, Side::Top | Side::TopLeft | Side::TopRight)
    }

    /// Which part of the width and of the height it takes.
    fn spans(self) -> (Span, Span) {
        let span = |start, end| match (start, end) {
            (true, true) => Span::Whole,
            (true, false) => Span::Start,
            _ => Span::End,
        };
        (
            span(self.touches_left(), self.touches_right()),
            span(self.touches_top(), self.touches_bottom()),
        )
    }

    /// The side that takes these parts; `None` for the whole output.
    fn from_spans(h: Span, v: Span) -> Option<Side> {
        use Span::*;
        Some(match (h, v) {
            (Whole, Whole) => return None,
            (Start, Whole) => Side::Left,
            (End, Whole) => Side::Right,
            (Whole, Start) => Side::Top,
            (Whole, End) => Side::Bottom,
            (Start, Start) => Side::TopLeft,
            (End, Start) => Side::TopRight,
            (Start, End) => Side::BottomLeft,
            (End, End) => Side::BottomRight,
        })
    }
}

/// Part of a width or height: the first half, all of it, the second half.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Span {
    Start,
    Whole,
    End,
}

/// The arrow of `snap-toward <direction>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

/// Where a window is, for `step`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    Floating,
    Maximized,
    Fullscreen,
    Snapped(Side),
}

/// What `snap-toward <direction>` does to a window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Snap(Side),
    Maximize,
    /// Back to the size from before the snap or maximize.
    Restore,
    Nothing,
}

/// One arrow's step on the grid of halves and quarters: left and right take
/// that half of the width (keeping the top or bottom of a quarter or half),
/// up and down go one row up or down (a half to a quarter, a quarter to a
/// half); toward the side a window is already against restores it, up past
/// the top maximizes and down past the bottom restores. From a floating
/// window up maximizes, as from a maximized one down restores.
pub fn step(from: Placement, dir: Direction) -> Step {
    use Direction::*;
    use Span::*;
    let (h, v) = match (from, dir) {
        (Placement::Snapped(side), _) => side.spans(),
        (_, Left) => return Step::Snap(Side::Left),
        (_, Right) => return Step::Snap(Side::Right),
        (Placement::Floating, Up) => return Step::Maximize,
        (Placement::Maximized, Down) => return Step::Restore,
        _ => return Step::Nothing,
    };
    let to = |h, v| Side::from_spans(h, v).map_or(Step::Maximize, Step::Snap);
    match (dir, v) {
        (Left, _) if h == Start => Step::Restore,
        (Left, _) => to(Start, v),
        (Right, _) if h == End => Step::Restore,
        (Right, _) => to(End, v),
        (Up, Start) => Step::Maximize,
        (Up, Whole) => to(h, Start),
        (Up, End) => to(h, Whole),
        (Down, End) => Step::Restore,
        (Down, Whole) => to(h, End),
        (Down, Start) if h == Whole => Step::Restore,
        (Down, Start) => to(h, Whole),
    }
}

/// Where a dragged window would go if released now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapTarget {
    Side(Side),
    Maximize,
}

/// A snapped window's side and where it was before.
#[derive(Default)]
struct SnapState(Cell<Option<(Side, Rectangle<i32, Logical>)>>);

/// Where a snapped window was before snapping; `None` if it isn't snapped.
pub fn snapped_from(window: &Window) -> Option<Rectangle<i32, Logical>> {
    snap_state(window).map(|(_, before)| before)
}

fn snap_state(window: &Window) -> Option<(Side, Rectangle<i32, Logical>)> {
    window
        .user_data()
        .get::<SnapState>()
        .and_then(|s| s.0.get())
}

fn set_snap_state(window: &Window, state: Option<(Side, Rectangle<i32, Logical>)>) {
    window
        .user_data()
        .get_or_insert(SnapState::default)
        .0
        .set(state);
}

/// A snapped window's side, where it was before and where the snap has it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Snapped {
    side: Side,
    before: Rectangle<i32, Logical>,
    at: Rectangle<i32, Logical>,
}

/// Whether a window is placed by Pila rather than where it was put:
/// maximized, fullscreen or snapped.
pub fn is_placed(window: &Window) -> bool {
    crate::fill::is_filled(window) || snapped_side(window).is_some()
}

/// The side a window is snapped to, if any.
pub fn snapped_side(window: &Window) -> Option<Side> {
    snap_state(window).map(|(side, _)| side)
}

/// `area` less `gap` on each side (`gaps`): what a maximized window fills.
pub fn gapped(area: Rectangle<i32, Logical>, gap: u32) -> Rectangle<i32, Logical> {
    let gap = gap as i32;
    Rectangle::new(
        (area.loc.x + gap, area.loc.y + gap).into(),
        (
            (area.size.w - 2 * gap).max(1),
            (area.size.h - 2 * gap).max(1),
        )
            .into(),
    )
}

/// No side of `state` tiled (xdg-shell's `tiled_*`): not snapped.
fn unset_tiled(state: &mut smithay::wayland::shell::xdg::ToplevelState) {
    use xdg_toplevel::State::*;
    for s in [TiledLeft, TiledRight, TiledTop, TiledBottom] {
        state.states.unset(s);
    }
}

/// `state` tiled on the edges `side` touches, and only those.
pub(crate) fn set_tiled(state: &mut smithay::wayland::shell::xdg::ToplevelState, side: Side) {
    use xdg_toplevel::State::*;
    unset_tiled(state);
    if side.touches_top() {
        state.states.set(TiledTop);
    }
    if side.touches_bottom() {
        state.states.set(TiledBottom);
    }
    if side.touches_left() {
        state.states.set(TiledLeft);
    }
    if side.touches_right() {
        state.states.set(TiledRight);
    }
}

/// A snapped window gone fullscreen: its side and where it was before
/// snapping, to snap it again as it leaves fullscreen
/// (`Pila::snap_after_fullscreen`).
#[derive(Default)]
struct SnapUnderFullscreen(Cell<Option<(Side, Rectangle<i32, Logical>)>>);

/// The side `window` had before fullscreen, and where it was before that.
pub(crate) fn snap_under_fullscreen(window: &Window) -> Option<(Side, Rectangle<i32, Logical>)> {
    let kept = window.user_data().get::<SnapUnderFullscreen>()?;
    kept.0.get()
}

pub(crate) fn set_snap_under_fullscreen(
    window: &Window,
    state: Option<(Side, Rectangle<i32, Logical>)>,
) {
    window
        .user_data()
        .get_or_insert(SnapUnderFullscreen::default)
        .0
        .set(state);
}

/// Change where a snapped window (or one snapped under fullscreen) goes
/// back to when unsnapped: it follows its output, or comes back onto one.
pub(crate) fn map_snap_restore_geometry(
    window: &Window,
    mut change: impl FnMut(&mut Rectangle<i32, Logical>),
) {
    if let Some(state) = window.user_data().get::<SnapState>() {
        if let Some((side, mut before)) = state.0.get() {
            change(&mut before);
            state.0.set(Some((side, before)));
        }
    }
    if let Some(state) = window.user_data().get::<SnapUnderFullscreen>() {
        if let Some((side, mut before)) = state.0.get() {
            change(&mut before);
            state.0.set(Some((side, before)));
        }
    }
}

impl Pila {
    /// `side_rect` of `area` for `window`: under its title bar, with the
    /// configured gaps; no smaller than its minimum size, against the edges
    /// the side touches (from the right, it reaches over the left half, not
    /// off the output), but its top left corner stays in `area`.
    fn window_side_rect(
        &self,
        window: &Window,
        area: Rectangle<i32, Logical>,
        side: Side,
    ) -> Rectangle<i32, Logical> {
        let bar = decoration::layout_offset(window, false);
        let rect = side_rect(area, side, bar, self.config.gaps);
        at_least(rect, crate::fill::min_size(window), area, side, bar)
    }
}

/// The rectangle (window geometry, below a `bar`-high title bar) for the
/// half or quarter of `area` that `side` names, `gap` from the area's edges
/// and from the other halves (`gaps`).
pub fn side_rect(
    area: Rectangle<i32, Logical>,
    side: Side,
    bar: i32,
    gap: u32,
) -> Rectangle<i32, Logical> {
    let area = gapped(area, gap);
    let gap = gap as i32;
    // Each at least a pixel, whatever the gap (`MAX_GAPS` on a small output).
    let left_w = ((area.size.w - gap) / 2).max(1);
    let top_h = ((area.size.h - gap) / 2).max(1);
    let (x, w) = match (side.touches_left(), side.touches_right()) {
        (true, true) => (area.loc.x, area.size.w),
        (true, false) => (area.loc.x, left_w),
        (false, _) => (
            area.loc.x + left_w + gap,
            (area.size.w - left_w - gap).max(1),
        ),
    };
    let (y, h) = match (side.touches_top(), side.touches_bottom()) {
        (true, true) => (area.loc.y, area.size.h),
        (true, false) => (area.loc.y, top_h),
        (false, _) => (area.loc.y + top_h + gap, (area.size.h - top_h - gap).max(1)),
    };
    Rectangle::new((x, y + bar).into(), (w, (h - bar).max(1)).into())
}

/// `rect`, `side_rect`'s of `area`, grown to `min` away from the edges `side`
/// touches, as far as `area` goes (a `bar` above it) and past it on the
/// right or below.
fn at_least(
    rect: Rectangle<i32, Logical>,
    min: Size<i32, Logical>,
    area: Rectangle<i32, Logical>,
    side: Side,
    bar: i32,
) -> Rectangle<i32, Logical> {
    let size = Size::from((rect.size.w.max(min.w), rect.size.h.max(min.h)));
    let mut loc = rect.loc;
    if !side.touches_left() {
        loc.x = (loc.x - (size.w - rect.size.w)).max(area.loc.x);
    }
    if !side.touches_top() {
        loc.y = (loc.y - (size.h - rect.size.h)).max(area.loc.y + bar);
    }
    Rectangle::new(loc, size)
}

/// Which snap the pointer at `pos` asks for, given the output it's on.
/// `on_output` tells whether any output is at a point: past an edge, that
/// it's shared there (`EDGE_SHARED`).
pub fn edge_target(
    output: Rectangle<i32, Logical>,
    pos: Point<f64, Logical>,
    on_output: impl Fn(Point<f64, Logical>) -> bool,
) -> Option<SnapTarget> {
    let geo = output.to_f64();
    let (right, bottom) = (geo.loc.x + geo.size.w - 1.0, geo.loc.y + geo.size.h - 1.0);
    // How near an edge counts, given the point just past it.
    let reach = |x: f64, y: f64, outer: f64| {
        if on_output((x, y).into()) {
            EDGE_SHARED
        } else {
            outer
        }
    };
    let at_left = pos.x <= geo.loc.x + reach(geo.loc.x - 1.0, pos.y, EDGE);
    let at_right = pos.x >= right - reach(right + 1.0, pos.y, EDGE);
    let at_top = pos.y <= geo.loc.y + reach(pos.x, geo.loc.y - 1.0, EDGE_TOP);
    let at_bottom = pos.y >= bottom - reach(pos.x, bottom + 1.0, EDGE);
    let near_left = pos.x <= geo.loc.x + CORNER;
    let near_right = pos.x >= right - CORNER;
    let near_top = pos.y <= geo.loc.y + CORNER;
    let near_bottom = pos.y >= bottom - CORNER;
    // Along a side, the quarters take a quarter of the height at either end,
    // as easy to hit as the half between them.
    let end = geo.size.h / 4.0;
    let upper = pos.y < geo.loc.y + end;
    let lower = pos.y >= geo.loc.y + geo.size.h - end;
    let corner = |side| Some(SnapTarget::Side(side));
    if (at_left && (upper || near_top)) || (at_top && near_left) {
        corner(Side::TopLeft)
    } else if (at_right && (upper || near_top)) || (at_top && near_right) {
        corner(Side::TopRight)
    } else if (at_left && (lower || near_bottom)) || (at_bottom && near_left) {
        corner(Side::BottomLeft)
    } else if (at_right && (lower || near_bottom)) || (at_bottom && near_right) {
        corner(Side::BottomRight)
    } else if at_left {
        corner(Side::Left)
    } else if at_right {
        corner(Side::Right)
    } else if at_top {
        Some(SnapTarget::Maximize)
    } else if at_bottom {
        // Not left under a bottom bar, out of reach.
        corner(Side::Bottom)
    } else {
        None
    }
}

impl Pila {
    /// The window's current rectangle: its location and the size it was
    /// last asked to have (or has).
    pub fn window_rect(&self, window: &Window) -> Option<Rectangle<i32, Logical>> {
        let loc = self.space.element_location(window)?;
        // What it may not have drawn yet (two quick keyboard resizes).
        Some(Rectangle::new(loc, crate::fill::asked_size(window)))
    }

    /// Give a window this geometry (location and size), tiled to `side` or
    /// floating, and raise it.
    fn apply_rect(&mut self, window: &Window, rect: Rectangle<i32, Logical>, side: Option<Side>) {
        self.place_rect(window, rect, side, true);
    }

    /// `apply_rect`, raising the window only with `raise`.
    fn place_rect(
        &mut self,
        window: &Window,
        rect: Rectangle<i32, Logical>,
        side: Option<Side>,
        raise: bool,
    ) {
        if let Some(toplevel) = window.toplevel() {
            toplevel.with_pending_state(|state| {
                match side {
                    Some(side) => set_tiled(state, side),
                    None => unset_tiled(state),
                }
                state.size = Some(rect.size);
            });
            if toplevel.is_initial_configure_sent() {
                toplevel.send_pending_configure();
            }
            crate::grabs::resize_grab::placed_otherwise(window);
        } else if let Some(x11) = window.x11_surface() {
            crate::xwayland::configure_shown(x11, rect);
        }
        self.place_window(window, rect.loc, raise);
        self.x11_window_moved(window);
        self.queue_redraw_window(window);
    }

    /// Snap `window` to `side`, or restore it if it's already there.
    pub fn snap_window(&mut self, window: &Window, side: Side) {
        self.snap_window_on(window, side, None);
    }

    /// `snap_window`, to `side` of `output` instead of the output the
    /// window is on (dropped at the edge of the pointer's output).
    pub(crate) fn snap_window_on(&mut self, window: &Window, side: Side, output: Option<&Output>) {
        if self.is_locked() || !crate::fill::resizable(window) {
            return;
        }
        if snapped_side(window) == Some(side) {
            self.unsnap_window(window, None);
            return;
        }
        // Where it goes back to: what it remembered before an earlier snap
        // or maximize, else where it is now.
        let before = match (snap_state(window), fill_state(window)) {
            (Some((_, before)), _) => Some(before),
            (None, (false, false)) => self.window_rect(window),
            (None, _) => crate::fill::restore_geometry(window).or_else(|| self.window_rect(window)),
        };
        let Some(before) = before else {
            return;
        };
        self.animate_geometry(window);
        if is_filled(window) {
            self.clear_fill_state(window);
        }
        let area = match output {
            Some(output) => self.output_area(output, true),
            None => self.usable_area_for(window),
        };
        let Some(area) = area else {
            return;
        };
        let rect = self.window_side_rect(window, area, side);
        set_snap_state(window, Some((side, before)));
        self.apply_rect(window, rect, Some(side));
    }

    /// Snapped windows on the `Space` to their half or quarter of the usable
    /// area again, after it changed (a panel came, resized or went; the
    /// output was resized), as `refit_to_usable_area` does maximized ones:
    /// an app snapped at login before the bar was up stays under it
    /// otherwise. Where they are in the stack stays.
    pub(crate) fn refit_snapped(&mut self) {
        let windows: Vec<(Window, Side)> = self
            .space
            .elements()
            .filter_map(|window| snapped_side(window).map(|side| (window.clone(), side)))
            .collect();
        for (window, side) in windows {
            let Some(area) = self.usable_area_for(&window) else {
                continue;
            };
            let rect = self.window_side_rect(&window, area, side);
            if self.window_rect(&window) != Some(rect) {
                self.place_rect(&window, rect, Some(side), false);
            }
        }
    }

    /// If `window` is snapped: the same side of `area`, on another output, and it
    /// goes back to `moved(where it was before)`. Whether it was snapped.
    pub(crate) fn move_snapped_to(
        &mut self,
        window: &Window,
        area: Rectangle<i32, Logical>,
        moved: impl Fn(Rectangle<i32, Logical>) -> Point<i32, Logical>,
    ) -> bool {
        let Some((side, mut before)) = snap_state(window) else {
            return false;
        };
        before.loc = moved(before);
        self.animate_geometry(window);
        set_snap_state(window, Some((side, before)));
        let rect = self.window_side_rect(window, area, side);
        self.apply_rect(window, rect, Some(side));
        true
    }

    /// Back to the size it had before snapping, at `at` (or where it was).
    pub fn unsnap_window(&mut self, window: &Window, at: Option<Point<i32, Logical>>) {
        let Some((_, before)) = snap_state(window) else {
            return;
        };
        set_snap_state(window, None);
        // Dragged out (`at`): it follows the pointer, no animation.
        if at.is_none() {
            self.animate_geometry(window);
        }
        let rect = Rectangle::new(at.unwrap_or(before.loc), before.size);
        self.apply_rect(window, rect, None);
    }

    /// The window stops being snapped but keeps its current geometry (it
    /// was resized, maximized, ...). Returns where it was before snapping.
    pub fn forget_snap(&mut self, window: &Window) -> Option<Rectangle<i32, Logical>> {
        let (_, before) = snap_state(window)?;
        set_snap_state(window, None);
        if let Some(toplevel) = window.toplevel() {
            toplevel.with_pending_state(unset_tiled);
        }
        Some(before)
    }

    /// How `window` is snapped, if it is (`snap_again`).
    pub(crate) fn snapped(&self, window: &Window) -> Option<Snapped> {
        let (side, before) = snap_state(window)?;
        let at = self.window_rect(window)?;
        Some(Snapped { side, before, at })
    }

    /// Snap `window` as it was: a drag that unsnapped it was given up.
    pub(crate) fn snap_again(&mut self, window: &Window, was: Snapped) {
        set_snap_state(window, Some((was.side, was.before)));
        self.place_rect(window, was.at, Some(was.side), false);
        self.keep_transients_above(window);
    }

    /// `window`, snapped, goes fullscreen: it stops being snapped but keeps
    /// its side, to be snapped again as it leaves fullscreen
    /// (`snap_after_fullscreen`). Where it was before snapping, as
    /// `forget_snap`; `None` if it wasn't snapped.
    pub(crate) fn keep_snap_under_fullscreen(
        &mut self,
        window: &Window,
    ) -> Option<Rectangle<i32, Logical>> {
        // Floating: nothing to go back to, whatever an earlier time in
        // fullscreen left.
        let Some((side, before)) = snap_state(window) else {
            self.forget_snap_under_fullscreen(window);
            return None;
        };
        self.forget_snap(window);
        set_snap_under_fullscreen(window, Some((side, before)));
        Some(before)
    }

    /// `window` filled otherwise (maximized): it won't go back to the side
    /// it was snapped to before fullscreen.
    pub(crate) fn forget_snap_under_fullscreen(&mut self, window: &Window) {
        if window.user_data().get::<SnapUnderFullscreen>().is_some() {
            set_snap_under_fullscreen(window, None);
        }
    }

    /// `window` leaves fullscreen: snapped again to the side it had before
    /// going fullscreen, if it had one. Its side and the rect it takes there
    /// (the caller places it and sets its states, `set_tiled`).
    pub(crate) fn snap_after_fullscreen(
        &mut self,
        window: &Window,
    ) -> Option<(Side, Rectangle<i32, Logical>)> {
        let (side, before) = window
            .user_data()
            .get::<SnapUnderFullscreen>()
            .and_then(|s| s.0.take())?;
        let area = self.usable_area_for(window)?;
        let rect = self.window_side_rect(window, area, side);
        set_snap_state(window, Some((side, before)));
        Some((side, rect))
    }

    /// `snap-toward <direction>` (Mod+arrows): one `step` from where it is.
    pub fn snap_toward(&mut self, window: &Window, dir: Direction) {
        if self.is_locked() {
            return;
        }
        let (maximized, fullscreen) = fill_state(window);
        let from = match snapped_side(window) {
            Some(side) => Placement::Snapped(side),
            None if fullscreen => Placement::Fullscreen,
            None if maximized => Placement::Maximized,
            None => Placement::Floating,
        };
        match step(from, dir) {
            Step::Snap(side) => self.snap_window(window, side),
            Step::Maximize => self.set_fill_state(window, true, false),
            Step::Restore => {
                self.restore_window_size(window);
            }
            Step::Nothing => {}
        }
    }

    /// The `restore` action on a window: undo a snap or a maximize; false
    /// if it had neither.
    pub fn restore_window_size(&mut self, window: &Window) -> bool {
        if snapped_side(window).is_some() {
            self.unsnap_window(window, None);
        } else if let (true, fullscreen) = fill_state(window) {
            self.set_fill_state(window, false, fullscreen);
        } else {
            return false;
        }
        true
    }

    /// Mod+Shift+arrows: move by `delta`. A snapped window is unsnapped
    /// first (keeping its place); maximized/fullscreen ones don't move.
    /// Past any edge, as a Mod + drag: only a step that would take it off
    /// every output isn't taken.
    pub fn move_window_by(&mut self, window: &Window, delta: Point<i32, Logical>) {
        if is_filled(window) || self.is_locked() {
            return;
        }
        let Some(rect) = self.window_rect(window) else {
            return;
        };
        let bar = decoration::layout_offset(window, false);
        let to = rect.loc + delta;
        let shown = Rectangle::new(
            to - Point::from((0, bar)),
            (rect.size.w, rect.size.h + bar).into(),
        );
        if self.output_overlapping(shown).is_none() {
            return;
        }
        if snapped_side(window).is_some() {
            self.unsnap_window(window, Some(to));
        } else {
            self.apply_rect(window, Rectangle::new(to, rect.size), None);
        }
    }

    /// Mod+Ctrl+arrows: grow or shrink by `delta` (width, height; right and
    /// bottom edge). Not a `Size`: shrinking makes it negative.
    /// Within the window's limits and by its increments, as the pointer's
    /// resize (`fill::resize_size`); one of a fixed size isn't resized.
    pub fn resize_window_by(&mut self, window: &Window, delta: (i32, i32)) {
        if is_filled(window) || self.is_locked() || !crate::fill::resizable(window) {
            return;
        }
        self.forget_snap(window);
        if let Some(rect) = self.window_rect(window) {
            let size = crate::fill::resize_size(
                window,
                (
                    (rect.size.w + delta.0).max(KEYBOARD_STEP),
                    (rect.size.h + delta.1).max(KEYBOARD_STEP),
                )
                    .into(),
            );
            self.apply_rect(window, Rectangle::new(rect.loc, size), None);
        }
    }

    /// Mod+C: center in the output's usable area.
    pub fn center_window(&mut self, window: &Window) {
        if is_filled(window) || self.is_locked() {
            return;
        }
        self.forget_snap(window);
        let (Some(area), Some(rect)) = (self.usable_area_for(window), self.window_rect(window))
        else {
            return;
        };
        let bar = decoration::layout_offset(window, false);
        let loc = crate::placement::centered_location(area, rect.size, bar);
        self.apply_rect(window, Rectangle::new(loc, rect.size), None);
    }

    /// The rectangle the window would get for `target` on `output` (for the
    /// preview).
    pub fn snap_target_rect(
        &self,
        window: &Window,
        target: SnapTarget,
        output: &Output,
    ) -> Option<Rectangle<i32, Logical>> {
        let area = self.output_area(output, true)?;
        let bar = decoration::layout_offset(window, false);
        match target {
            SnapTarget::Side(side) => {
                // The preview covers the title bar too.
                let rect = self.window_side_rect(window, area, side);
                Some(Rectangle::new(
                    (rect.loc.x, rect.loc.y - bar).into(),
                    (rect.size.w, rect.size.h + bar).into(),
                ))
            }
            // Maximized, the bar is inside the area already.
            SnapTarget::Maximize => Some(gapped(area, self.config.gaps)),
        }
    }

    /// Release at the end of a drag: apply what the preview showed, on
    /// `output`.
    pub fn apply_snap_target(&mut self, window: &Window, target: SnapTarget, output: &Output) {
        tracing::debug!(?target, rect = ?self.window_rect(window), "drop at an output edge");
        match target {
            SnapTarget::Side(side) => self.snap_window_on(window, side, Some(output)),
            // Maximizing a snapped window keeps where it was before the snap.
            SnapTarget::Maximize => self.set_fill_state_on(window, true, false, Some(output)),
        }
        tracing::debug!(fill = ?fill_state(window), rect = ?self.window_rect(window), "after the drop");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halves_split_the_area_below_the_title_bar() {
        let area = Rectangle::new((0, 30).into(), (1921, 1050).into());
        let left = side_rect(area, Side::Left, 28, 0);
        let right = side_rect(area, Side::Right, 28, 0);
        assert_eq!(left, Rectangle::new((0, 58).into(), (960, 1022).into()));
        assert_eq!(right, Rectangle::new((960, 58).into(), (961, 1022).into()));
        // Top and bottom: the whole width, each its title bar.
        let top = side_rect(area, Side::Top, 28, 0);
        let bottom = side_rect(area, Side::Bottom, 28, 0);
        assert_eq!(top, Rectangle::new((0, 58).into(), (1921, 497).into()));
        assert_eq!(bottom, Rectangle::new((0, 583).into(), (1921, 497).into()));
    }

    #[test]
    fn gaps_go_around_and_between_halves_and_quarters() {
        let area = Rectangle::new((0, 30).into(), (1920, 1050).into());
        assert_eq!(
            gapped(area, 10),
            Rectangle::new((10, 40).into(), (1900, 1030).into())
        );
        let left = side_rect(area, Side::Left, 28, 10);
        let right = side_rect(area, Side::Right, 28, 10);
        // 1900 less the gap between them, in two.
        assert_eq!(left, Rectangle::new((10, 68).into(), (945, 1002).into()));
        assert_eq!(right, Rectangle::new((965, 68).into(), (945, 1002).into()));
        let top_left = side_rect(area, Side::TopLeft, 28, 10);
        let bottom_left = side_rect(area, Side::BottomLeft, 28, 10);
        assert_eq!(top_left, Rectangle::new((10, 68).into(), (945, 482).into()));
        assert_eq!(
            bottom_left,
            Rectangle::new((10, 588).into(), (945, 482).into())
        );
        // Never smaller than a pixel, however large the gap.
        let tiny = Rectangle::new((0, 0).into(), (100, 100).into());
        assert!(!side_rect(tiny, Side::Left, 28, 128).is_empty());
    }

    #[test]
    fn edges_pick_the_snap_target() {
        let output = Rectangle::new((1920, 0).into(), (2560, 1440).into());
        let at = |x, y| edge_target(output, (x, y).into(), |_| false);
        assert_eq!(at(1920.0, 700.0), Some(SnapTarget::Side(Side::Left)));
        assert_eq!(at(4479.0, 700.0), Some(SnapTarget::Side(Side::Right)));
        assert_eq!(at(3000.0, 0.0), Some(SnapTarget::Maximize));
        assert_eq!(at(3000.0, 9.0), Some(SnapTarget::Maximize));
        assert_eq!(at(3000.0, 700.0), None);
        // Near a corner, along either edge.
        let corner = |side| Some(SnapTarget::Side(side));
        assert_eq!(at(1920.0, 0.0), corner(Side::TopLeft));
        assert_eq!(at(1920.0, 60.0), corner(Side::TopLeft));
        assert_eq!(at(1980.0, 0.0), corner(Side::TopLeft));
        assert_eq!(at(4479.0, 0.0), corner(Side::TopRight));
        assert_eq!(at(1920.0, 1439.0), corner(Side::BottomLeft));
        assert_eq!(at(1980.0, 1439.0), corner(Side::BottomLeft));
        assert_eq!(at(4479.0, 1439.0), corner(Side::BottomRight));
        // Along a side, a quarter of the height at either end (360 of
        // 1440) asks for a quarter, the half between for a half.
        assert_eq!(at(1920.0, 359.0), corner(Side::TopLeft));
        assert_eq!(at(1920.0, 360.0), corner(Side::Left));
        assert_eq!(at(4479.0, 359.0), corner(Side::TopRight));
        assert_eq!(at(4479.0, 1079.0), corner(Side::Right));
        assert_eq!(at(1920.0, 1080.0), corner(Side::BottomLeft));
        assert_eq!(at(4479.0, 1080.0), corner(Side::BottomRight));
        // Along the top and bottom, only near the corners: elsewhere the
        // top maximizes and the bottom snaps to the bottom half.
        assert_eq!(at(2100.0, 0.0), Some(SnapTarget::Maximize));
        assert_eq!(at(3000.0, 1439.0), corner(Side::Bottom));
        assert_eq!(at(3000.0, 1437.0), corner(Side::Bottom));
        assert_eq!(at(3000.0, 1436.0), None);
    }

    #[test]
    fn an_edge_is_wider_only_where_another_output_goes_on() {
        let output = Rectangle::new((1920, 0).into(), (2560, 1440).into());
        // Shorter, on the left; and one below, under the left part.
        let others = [
            Rectangle::<i32, Logical>::new((0, 0).into(), (1920, 1080).into()),
            Rectangle::new((1920, 1440).into(), (1280, 800).into()),
        ]
        .map(|r| r.to_f64());
        let at = |x, y| {
            edge_target(output, (x, y).into(), |p| {
                others.iter().any(|o| o.contains(p))
            })
        };
        let side = |side| Some(SnapTarget::Side(side));
        assert_eq!(at(1944.0, 700.0), side(Side::Left));
        assert_eq!(at(1945.0, 700.0), None);
        assert_eq!(at(2500.0, 1415.0), side(Side::Bottom));
        assert_eq!(at(2500.0, 1414.0), None);
        // Past where the others end, and on the outer edges, as thin as ever.
        assert_eq!(at(1940.0, 1100.0), None);
        assert_eq!(at(3500.0, 1420.0), None);
        assert_eq!(at(4460.0, 700.0), None);
        assert_eq!(at(3000.0, 20.0), None);
    }

    #[test]
    fn arrows_step_through_halves_and_quarters() {
        use Direction::{Down, Left as L, Right as R, Up};
        use Placement::*;
        use Side::*;
        use Step::{Maximize, Nothing, Restore, Snap};
        let cases = [
            // Floating, maximized, fullscreen: left and right take a half.
            (Floating, [Snap(Left), Snap(Right), Maximize, Nothing]),
            (Maximized, [Snap(Left), Snap(Right), Nothing, Restore]),
            (Fullscreen, [Snap(Left), Snap(Right), Nothing, Nothing]),
            // Halves.
            (
                Snapped(Left),
                [Restore, Snap(Right), Snap(TopLeft), Snap(BottomLeft)],
            ),
            (
                Snapped(Right),
                [Snap(Left), Restore, Snap(TopRight), Snap(BottomRight)],
            ),
            (
                Snapped(Top),
                [Snap(TopLeft), Snap(TopRight), Maximize, Restore],
            ),
            (
                Snapped(Bottom),
                [Snap(BottomLeft), Snap(BottomRight), Maximize, Restore],
            ),
            // Quarters.
            (
                Snapped(TopLeft),
                [Restore, Snap(TopRight), Maximize, Snap(Left)],
            ),
            (
                Snapped(TopRight),
                [Snap(TopLeft), Restore, Maximize, Snap(Right)],
            ),
            (
                Snapped(BottomLeft),
                [Restore, Snap(BottomRight), Snap(Left), Restore],
            ),
            (
                Snapped(BottomRight),
                [Snap(BottomLeft), Restore, Snap(Right), Restore],
            ),
        ];
        for (from, expected) in cases {
            for (dir, want) in [L, R, Up, Down].into_iter().zip(expected) {
                assert_eq!(step(from, dir), want, "{from:?} {dir:?}");
            }
        }
    }
}
