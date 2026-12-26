//! The screen-share picker drawn by Pila itself: when an app asks the portal
//! Pila serves to share a screen or a window (`portal.rs`), a panel in the
//! middle of the output under the pointer names the app and shows what it may
//! share, live: every output, drawn as they're laid out, and every window, a
//! list of rows with a small preview and the title (most recently used
//! first, minimized ones and those on other workspaces too), on two tabs,
//! Screens and Windows, when it may share both (Tab or a click switches, each
//! tab keeping its selection). The panel is the same size whatever it
//! offers. The user picks one (a click, the arrows or the wheel) and shares
//! it (Share, Enter), or cancels (Cancel, Escape). Nothing is shared without
//! it: this is the consent.
//!
//! Where it may share a screen, it offers a region of one too (Region, a
//! button under the outputs, as All screens is for a screenshot with more
//! than one): picking it hides the panel for the user to drag one
//! (`share_region.rs`).
//!
//! An app that asks for its share to be remembered gets a Remember toggle
//! under the tiles (R, or a click; off unless the app had one remembered):
//! with it on, the app gets what's picked again next time without asking
//! (`screen_grants.rs`).
//!
//! While it's shown it's modal: every key goes to it (`input.rs`), a click
//! does nothing but on its controls, the wheel moves its selection, and
//! every output is dimmed under it.
//! Requests wait their turn in `ScreenCasts::waiting`; locking the screen
//! cancels them all, and the app closing its session takes its request away.
//!
//! Its texts are drawn on a thread into one image the size of the panel, as
//! the cheatsheet's are (`panel::draw_text`); the panel shows from
//! the start, its text once it's there. Each preview is its output's scene
//! drawn small into a texture of its own with its own damage tracker
//! (`render::OffscreenWindow`), from `after_frames` like captures
//! (`Pila::update_share_previews`): an output that didn't change costs no
//! drawing, and one that did redraws the picker's output. A window's preview
//! is the switcher's (`switcher_view::preview`): drawn as the panel is, the
//! window drawing for the panel's output while it's shown.

use crate::i18n::{tr, tr_with};
use crate::render::Canvas;
use std::{cell::RefCell, collections::HashMap, rc::Rc};

use smithay::{
    backend::renderer::{element::solid::SolidColorBuffer, gles::GlesRenderer},
    input::keyboard::Keysym,
    utils::{Logical, Physical, Point, Rectangle, Scale, Size},
};
use tracing::{info, warn};

use smithay::{desktop::Window, utils::IsAlive};

use crate::{
    config::Colors,
    desktop_entry::{app_name, data_dirs},
    panel::{
        Align, ContentImage, FrameBuffers, Item, TextKey, BUTTON_GAP, BUTTON_HEIGHT, LINE_HEIGHT,
    },
    portal::Refused,
    render::{OffscreenWindow, PilaRenderElement},
    screencast::Share,
    Pila,
};

/// The panel's room around its content (Pila's titled panels').
const PADDING: i32 = crate::panel::PADDING;
/// Where the content starts: the tabs (with both kinds), the sources under
/// them, else the sources.
const TILES_AT: i32 = 100;
/// The panel's width (before it grows for a longer language): the same
/// whatever it offers, on either tab, as its sources' box's height (`ROWS`
/// of the windows' rows); narrower and shorter only on an output too small
/// for it, down to `MIN_WIDTH` and one row.
const WIDTH: i32 = 760;
const MIN_WIDTH: i32 = 420;
/// The outputs, as they're laid out: each one inset, so that none touches
/// another, the selected one's edge in the room left.
const OUTPUT_INSET: i32 = 4;
const SELECTED_EDGE: i32 = 3;
/// An output's label on a plate at its bottom, in the middle.
const PLATE: (i32, i32) = (200, 28);
const PLATE_BOTTOM: i32 = 10;
const PLATE_ALPHA: f32 = 0.85;
/// The buttons under the outputs (All screens, Region): their width, the
/// room above them.
const SOURCE_BUTTON_WIDTH: i32 = 150;
const SOURCE_BUTTONS_GAP: i32 = 16;
/// The windows: rows of a small preview and the title, `ROWS` shown
/// (`rows_shown`; the selected one's kept in view).
const ROW_HEIGHT: i32 = 60;
const ROWS: usize = 5;
/// The preview's box inset as much on every side, 16:9.
const ROW_INSET: i32 = 8;
const ROW_PREVIEW: (i32, i32) = (
    (ROW_HEIGHT - 2 * ROW_INSET) * 16 / 9,
    ROW_HEIGHT - 2 * ROW_INSET,
);
/// The selected row on a veil of the accent.
const ROW_VEIL_ALPHA: f32 = 0.35;
/// The tabs (with both kinds): as tall as the buttons, side by side in the
/// middle, the room under them.
const TAB_WIDTH: i32 = 120;
const TABS_GAP: i32 = 28;
/// The Remember row (an app asking for its share to be remembered): under
/// the sources, its box at its left, the label beside it.
const REMEMBER_GAP: i32 = 20;
const REMEMBER_HEIGHT: i32 = 28;
const REMEMBER_BOX: i32 = 20;
const REMEMBER_LABEL_AT: i32 = 32;

/// A tab of the picker that offers both kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    /// The outputs and the region.
    Screens,
    Windows,
}

impl Tab {
    pub fn name(self) -> &'static str {
        match self {
            Tab::Screens => tr("Screens"),
            Tab::Windows => tr("Windows"),
        }
    }

    fn other(self) -> Tab {
        match self {
            Tab::Screens => Tab::Windows,
            Tab::Windows => Tab::Screens,
        }
    }
}

/// The picker while it's shown (`Pila::share_picker`).
#[derive(Default)]
pub struct SharePicker {
    shown: Option<Shown>,
    /// Selecting a region (Region picked), the panel hidden meanwhile.
    pub(crate) region: Option<crate::share_region::Selecting>,
    /// The buffers of the shared regions' outlines (`Pila::shared_regions`).
    pub(crate) outline_buffers: Rc<RefCell<HashMap<String, SolidColorBuffer>>>,
    /// The content being drawn on a thread (`Pila::draw_share_picker_text`).
    pending: Option<TextKey>,
    buffers: Rc<RefCell<Buffers>>,
}

struct Shown {
    ask: Ask,
    /// Who asks, as the panel names it: the portal's name for the app, else
    /// the app id of the window it asked from (`Ask::parent`), then its
    /// desktop entry's name once read (`Pila::name_share_picker_app`).
    app: Option<String>,
    /// The output the panel is on, by name.
    output: String,
    /// What there is to pick: the outputs, left to right, a region of one,
    /// then the windows.
    sources: Vec<Source>,
    selected: usize,
    /// The kind shown (with both: its tab), and what's selected on the
    /// other tab, back when it's shown again.
    tab: Tab,
    other_selected: usize,
    /// The Remember toggle, if the app asks for its share to be remembered.
    remember: Option<bool>,
    /// The wheel's turn not yet a whole notch (`Pila::share_picker_scroll`).
    scroll: f64,
    /// Share and Remember wait `permissions::ALLOW_DELAY` from when it's
    /// seen, as the capture permission prompt's Allow does.
    arming: crate::permissions::Arming,
}

impl Shown {
    fn armed(&self) -> bool {
        self.arming.armed()
    }
}

/// What the picker asks about: a share, or a screenshot.
pub enum Ask {
    /// To share (`screencast.rs`).
    Cast(Share),
    /// To take a screenshot (`screenshot.rs`).
    Screenshot(crate::screenshot::Shot),
}

impl Ask {
    /// Who asks, as the picker names it.
    fn app(&self) -> Option<&str> {
        match self {
            Ask::Cast(share) => share.app.as_deref(),
            Ask::Screenshot(shot) => shot.app.as_deref(),
        }
    }

    /// Its app's id, as the portal said it: empty for an app that isn't
    /// sandboxed (xdg-desktop-portal finds none).
    fn app_id(&self) -> &str {
        match self {
            Ask::Cast(share) => &share.app_id,
            Ask::Screenshot(shot) => &shot.app_id,
        }
    }

    /// The window it was asked from, as the portal said it.
    fn parent(&self) -> Option<&crate::portal::ParentWindow> {
        match self {
            Ask::Cast(share) => share.parent.as_ref(),
            Ask::Screenshot(shot) => shot.parent.as_ref(),
        }
    }

    /// What may be picked: a screenshot may be of either.
    fn sources(&self) -> crate::portal::Sources {
        match self {
            Ask::Cast(share) => share.sources,
            Ask::Screenshot(_) => crate::portal::Sources {
                monitors: true,
                windows: true,
            },
        }
    }

    /// The portal session it's for (a share's).
    pub(crate) fn session(&self) -> Option<&str> {
        match self {
            Ask::Cast(share) => Some(&share.session),
            Ask::Screenshot(_) => None,
        }
    }

    /// Whether its app gave up on it (`portal::Request::GivenUp`).
    pub(crate) fn given_up(&self) -> bool {
        match self {
            Ask::Cast(share) => share.reply.given_up(),
            Ask::Screenshot(shot) => shot.reply.given_up(),
        }
    }

    /// Nothing was picked: the app is told.
    pub(crate) fn cancel(self) {
        match self {
            Ask::Cast(share) => share.reply.send(Err(Refused::Cancelled)),
            Ask::Screenshot(shot) => shot.reply.send(Err(Refused::Cancelled)),
        }
    }

    /// Refused unasked (`Pila::queue_ask`).
    fn refuse(self) {
        match self {
            Ask::Cast(share) => share.reply.send(Err(Refused::Failed)),
            Ask::Screenshot(shot) => shot.reply.send(Err(Refused::Failed)),
        }
    }
}

/// Requests that wait for the picker, all apps together: past them, one
/// more is refused (`Pila::queue_ask`).
const MAX_WAITING: usize = 8;

/// Something the picker offers.
#[derive(Clone, PartialEq)]
enum Source {
    /// An output, by name.
    Output(String),
    /// Every output, as they're laid out: offered to a screenshot, with
    /// more than one output.
    AllOutputs,
    /// A region of an output, to drag once picked (`share_region.rs`).
    Region,
    Window(Window),
}

impl Shown {
    /// How many screens (the outputs, all of them and the region), then
    /// windows, it offers.
    fn counts(&self) -> (usize, usize) {
        let outputs = self
            .sources
            .iter()
            .filter(|s| matches!(s, Source::Output(_) | Source::AllOutputs | Source::Region))
            .count();
        (outputs, self.sources.len() - outputs)
    }

    /// Whether it offers both kinds, on tabs.
    fn tabbed(&self) -> bool {
        let (outputs, windows) = self.counts();
        outputs > 0 && windows > 0
    }

    /// The sources on the tab shown (all of them without tabs).
    fn on_tab(&self) -> std::ops::Range<usize> {
        let (outputs, _) = self.counts();
        match self.tab {
            _ if !self.tabbed() => 0..self.sources.len(),
            Tab::Screens => 0..outputs,
            Tab::Windows => outputs..self.sources.len(),
        }
    }

    /// The selected window, as the windows' rows count, if it's one.
    fn selected_window(&self) -> Option<usize> {
        self.selected.checked_sub(self.counts().0)
    }
}

/// Kept between frames while it's shown: an unchanged panel adds no damage.
#[derive(Default)]
struct Buffers {
    frame: FrameBuffers,
    /// The panel's other solids, by their place in `elements`.
    solids: HashMap<&'static str, SolidColorBuffer>,
    /// The tabs' (named as the buttons are: `panel::buttons`).
    tabs: HashMap<&'static str, SolidColorBuffer>,
    /// The dim over each output, by name.
    dims: HashMap<String, SolidColorBuffer>,
    text: Option<ContentImage>,
    /// Each output's preview, by name (`Pila::update_share_previews`), and
    /// the background drawn behind it (kept: a new one would be damage).
    previews: HashMap<String, OffscreenWindow>,
    backgrounds: HashMap<String, SolidColorBuffer>,
    /// The outputs' labels' plates, by their place.
    plates: HashMap<usize, SolidColorBuffer>,
    /// Each window's preview shown (`switcher_view::preview`).
    windows: Vec<(Window, OffscreenWindow)>,
}

/// Where the panel and its parts are, global.
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    pub panel: Rectangle<i32, Logical>,
    /// What's shown to pick (a click there picks it): the outputs where
    /// they're laid out, the buttons under them (All screens, Region), or
    /// the windows' rows shown.
    pub tiles: Vec<Tile>,
    /// The outputs together, as they're laid out (on Screens).
    pub outputs_box: Option<Rectangle<i32, Logical>>,
    /// The sources' box, under the tabs.
    pub content: Rectangle<i32, Logical>,
    /// The tabs and where they are (none with one kind of source), and the
    /// one shown.
    pub tabs: Vec<(Tab, Rectangle<i32, Logical>)>,
    pub tab: Option<Tab>,
    pub share: Rectangle<i32, Logical>,
    pub cancel: Rectangle<i32, Logical>,
    /// The Remember row, with the toggle.
    pub remember: Option<Rectangle<i32, Logical>>,
}

/// A place to pick: where it is, the source it is, and what kind of place.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tile {
    pub rect: Rectangle<i32, Logical>,
    pub source: usize,
    pub place: Place,
}

/// What a place to pick is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Output,
    /// A button under the outputs: All screens, Region.
    Button,
    /// A window's row.
    Row,
}

/// Where the sources' box starts in the panel: under the tabs, if any.
fn sources_at(tabbed: bool) -> i32 {
    if tabbed {
        TILES_AT + BUTTON_HEIGHT + TABS_GAP
    } else {
        TILES_AT
    }
}

/// The panel under the sources' box: the Remember row, if shown, and the
/// footer.
fn below_sources(remember: bool) -> i32 {
    let remember_row = if remember {
        REMEMBER_GAP + REMEMBER_HEIGHT
    } else {
        0
    };
    remember_row + crate::panel::FOOTER_GAP + BUTTON_HEIGHT + PADDING
}

/// How many of the windows' rows show (the sources' box that many tall):
/// `ROWS`, fewer on an output too short for them (the footer, Share, must
/// be on it), one at least.
fn rows_shown(area: Rectangle<i32, Logical>, tabbed: bool, remember: bool) -> usize {
    let room = area.size.h - 2 * PADDING - sources_at(tabbed) - below_sources(remember);
    (room / ROW_HEIGHT).clamp(1, ROWS as i32) as usize
}

/// The panel for the outputs at `outputs` (each with its source's index,
/// global), the buttons `buttons` after them (All screens, Region: their
/// sources) and the windows `windows` (their sources; rows of them shown
/// from the top, until `selected_window`'s would fall off), in the middle of
/// `area`. With
/// both kinds, they're on tabs, `tab` shown. Its size is the same whatever
/// it offers, on either tab: the outputs fitted in its sources' box as
/// they're laid out, the buttons under them, the windows a list. With
/// `remember`, the Remember row under them. `grow` wider for its text in a
/// longer language (`panel::fit`), as far as `area` has room.
#[expect(
    clippy::too_many_arguments,
    reason = "what the picker lists: outputs, buttons, windows, tab and selection"
)]
pub fn layout(
    area: Rectangle<i32, Logical>,
    outputs: &[(usize, Rectangle<i32, Logical>)],
    buttons: &[usize],
    windows: std::ops::Range<usize>,
    tab: Tab,
    selected_window: Option<usize>,
    remember: bool,
    grow: i32,
) -> Layout {
    let screens = !outputs.is_empty() || !buttons.is_empty();
    let tabbed = screens && !windows.is_empty();
    // The kind shown.
    let shows = match tab {
        _ if tabbed => tab,
        _ if !screens => Tab::Windows,
        _ => Tab::Screens,
    };
    let width = crate::panel::dialog_width(WIDTH, grow, area, MIN_WIDTH);
    let top = sources_at(tabbed);
    let rows = rows_shown(area, tabbed, remember);
    let content_height = rows as i32 * ROW_HEIGHT;
    let height = top + content_height + below_sources(remember);
    let panel = crate::panel::centered(area, Size::from((width, height)));
    let content = Rectangle::new(
        panel.loc + Point::from((PADDING, top)),
        Size::from((width - 2 * PADDING, content_height)),
    );
    let mut tiles = Vec::new();
    let mut outputs_box = None;
    match shows {
        Tab::Screens => {
            // The buttons in a row at the bottom, in the middle; the outputs
            // above, as they're laid out.
            let mut above = content;
            if !buttons.is_empty() {
                above.size.h -= BUTTON_HEIGHT + SOURCE_BUTTONS_GAP;
            }
            let geos: Vec<_> = outputs.iter().map(|(_, geo)| *geo).collect();
            let placed = laid_out(above, &geos);
            outputs_box = placed.iter().copied().reduce(|a, b| a.merge(b));
            for (rect, (index, _)) in placed.into_iter().zip(outputs) {
                tiles.push(Tile {
                    rect: Rectangle::new(
                        rect.loc + Point::from((OUTPUT_INSET, OUTPUT_INSET)),
                        rect.size - Size::from((2 * OUTPUT_INSET, 2 * OUTPUT_INSET)),
                    ),
                    source: *index,
                    place: Place::Output,
                });
            }
            let count = buttons.len() as i32;
            let row = count * (SOURCE_BUTTON_WIDTH + BUTTON_GAP) - BUTTON_GAP;
            for (i, index) in (0..count).zip(buttons) {
                let x = content.loc.x
                    + (content.size.w - row) / 2
                    + i * (SOURCE_BUTTON_WIDTH + BUTTON_GAP);
                let y = content.loc.y + content.size.h - BUTTON_HEIGHT;
                tiles.push(Tile {
                    rect: Rectangle::new(
                        (x, y).into(),
                        (SOURCE_BUTTON_WIDTH, BUTTON_HEIGHT).into(),
                    ),
                    source: *index,
                    place: Place::Button,
                });
            }
        }
        Tab::Windows => {
            let first_row = crate::switcher_view::first_shown(windows.len(), rows, selected_window);
            for (i, index) in windows.skip(first_row).take(rows).enumerate() {
                tiles.push(Tile {
                    rect: Rectangle::new(
                        content.loc + Point::from((0, i as i32 * ROW_HEIGHT)),
                        Size::from((content.size.w, ROW_HEIGHT)),
                    ),
                    source: index,
                    place: Place::Row,
                });
            }
        }
    }
    // The tabs side by side in the middle, above the sources.
    let tabs = if tabbed {
        let x = (width - 2 * TAB_WIDTH - BUTTON_GAP) / 2;
        [Tab::Screens, Tab::Windows]
            .into_iter()
            .enumerate()
            .map(|(i, tab)| {
                let at = Point::from((x + i as i32 * (TAB_WIDTH + BUTTON_GAP), TILES_AT));
                (
                    tab,
                    Rectangle::new(panel.loc + at, Size::from((TAB_WIDTH, BUTTON_HEIGHT))),
                )
            })
            .collect()
    } else {
        Vec::new()
    };
    let (share, cancel) = crate::panel::footer_buttons(panel);
    let remember = remember.then(|| {
        Rectangle::new(
            Point::from((content.loc.x, content.loc.y + content_height + REMEMBER_GAP)),
            Size::from((content.size.w, REMEMBER_HEIGHT)),
        )
    });
    Layout {
        panel,
        tiles,
        outputs_box,
        content,
        tabs,
        tab: tabbed.then_some(shows),
        share,
        cancel,
        remember,
    }
}

/// The outputs at `outputs` (global) where they show in `area`: as they're
/// laid out, as large as the whole fits, in the middle.
fn laid_out(
    area: Rectangle<i32, Logical>,
    outputs: &[Rectangle<i32, Logical>],
) -> Vec<Rectangle<i32, Logical>> {
    let Some(whole) = outputs.iter().copied().reduce(|a, b| a.merge(b)) else {
        return Vec::new();
    };
    let fitted = preview_rect(area, whole.size);
    let fit = f64::from(fitted.size.w) / f64::from(whole.size.w.max(1));
    let at = |v: i32| (f64::from(v) * fit).round() as i32;
    outputs
        .iter()
        .map(|geo| {
            let from = geo.loc - whole.loc;
            let loc = fitted.loc + Point::from((at(from.x), at(from.y)));
            let end = fitted.loc + Point::from((at(from.x + geo.size.w), at(from.y + geo.size.h)));
            Rectangle::from_extremities(loc, end)
        })
        .collect()
}

/// Where a window's preview goes in its `row`: at its left.
fn row_preview(row: Rectangle<i32, Logical>) -> Rectangle<i32, Logical> {
    Rectangle::new(
        row.loc + Point::from((ROW_INSET, (row.size.h - ROW_PREVIEW.1) / 2)),
        Size::from(ROW_PREVIEW),
    )
}

/// Where an output's label goes on its `tile`: a plate at its bottom, in
/// the middle (narrower on a small one).
fn label_plate(tile: Rectangle<i32, Logical>) -> Rectangle<i32, Logical> {
    let w = PLATE.0.min(tile.size.w - 2 * PLATE_BOTTOM).max(0);
    Rectangle::new(
        tile.loc
            + Point::from((
                (tile.size.w - w) / 2,
                (tile.size.h - PLATE_BOTTOM - PLATE.1).max(0),
            )),
        Size::from((w, PLATE.1.min(tile.size.h))),
    )
}

/// The Remember toggle's box, in its `row`.
fn remember_box(row: Rectangle<i32, Logical>) -> Rectangle<i32, Logical> {
    Rectangle::new(
        row.loc + Point::from((0, (row.size.h - REMEMBER_BOX) / 2)),
        Size::from((REMEMBER_BOX, REMEMBER_BOX)),
    )
}

/// Where a preview of a `source`-sized output goes in its `tile`: as large
/// as fits, its shape kept, centered.
pub fn preview_rect(
    tile: Rectangle<i32, Logical>,
    source: Size<i32, Logical>,
) -> Rectangle<i32, Logical> {
    let (sw, sh) = (f64::from(source.w.max(1)), f64::from(source.h.max(1)));
    let fit = (f64::from(tile.size.w) / sw).min(f64::from(tile.size.h) / sh);
    let size = Size::from(((sw * fit).round() as i32, (sh * fit).round() as i32));
    Rectangle::new(
        tile.loc + Point::from(((tile.size.w - size.w) / 2, (tile.size.h - size.h) / 2)),
        size,
    )
}

/// A key's effect on the picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyEffect {
    Previous,
    Next,
    /// Tab and Shift+Tab: the other tab, or without tabs, as Next and
    /// Previous.
    NextTab,
    PreviousTab,
    Share,
    Cancel,
    /// The Remember toggle, where it's shown.
    Remember,
    Nothing,
}

pub fn key_effect(sym: Keysym) -> KeyEffect {
    match sym {
        Keysym::Left | Keysym::Up => KeyEffect::Previous,
        Keysym::Right | Keysym::Down => KeyEffect::Next,
        Keysym::Tab => KeyEffect::NextTab,
        Keysym::ISO_Left_Tab => KeyEffect::PreviousTab,
        Keysym::Return | Keysym::KP_Enter | Keysym::space => KeyEffect::Share,
        Keysym::Escape => KeyEffect::Cancel,
        Keysym::r | Keysym::R => KeyEffect::Remember,
        _ => KeyEffect::Nothing,
    }
}

/// What `Pila::scene` gives the renderer of the picker shown.
#[derive(Clone)]
pub struct ScenePicker {
    /// The output the panel is on, by name.
    pub output: String,
    pub layout: Layout,
    /// The outputs' previews: output name and where it shows.
    pub previews: Vec<(String, Rectangle<i32, Logical>)>,
    /// The windows shown and where each one's preview fits in its row.
    pub windows: Vec<(Window, Rectangle<i32, Logical>)>,
    /// In a capture's scene, those blocked out of captures
    /// (`block_out::mark`): a black box where their previews are.
    pub blocked_out: Vec<Window>,
    pub selected: usize,
    /// All screens is selected: the outputs are, together.
    pub all_selected: bool,
    /// The Remember toggle, if it's shown: on or off.
    pub remember: Option<bool>,
    /// Share takes input (`permissions::ALLOW_DELAY`; with Region
    /// selected, at once): until then it's veiled.
    pub share_armed: bool,
    /// Remember takes input: until then it's veiled.
    pub remember_armed: bool,
    /// The windows' corners (`corner-radius`, `rounded-corners`); `None`:
    /// square.
    pub rounding: Option<(f64, crate::rounded::Corners)>,
    /// Selecting a region: drawn instead of the panel.
    pub region: Option<crate::share_region::SceneRegion>,
    buffers: Rc<RefCell<Buffers>>,
}

impl ScenePicker {
    /// The windows it shows: they draw for its output while it's shown.
    pub fn windows(&self) -> impl Iterator<Item = &Window> {
        // None draw for it while a region is selected: the panel's hidden.
        self.windows
            .iter()
            .filter(|_| self.region.is_none())
            .map(|(window, _)| window)
    }
}

impl Pila {
    /// Queue `ask` for the picker, shown now if nothing else is. Refused
    /// at once instead past `MAX_WAITING`, or when its app (a sandboxed one:
    /// those not sandboxed have no app id, and could do anything anyway) has
    /// one waiting already: an app asking again and again would hold the
    /// screen with picker after picker.
    pub(crate) fn queue_ask(&mut self, ask: Ask) {
        let app_id = ask.app_id();
        let full = self.screencast.waiting.len() >= MAX_WAITING;
        let again = !app_id.is_empty()
            && self
                .screencast
                .waiting
                .iter()
                .any(|waiting| waiting.app_id() == app_id);
        if full || again {
            warn!(app_id, full, "portal: request refused, too many waiting");
            return ask.refuse();
        }
        self.screencast.waiting.push_back(ask);
        self.show_share_picker();
    }

    /// Show the picker for the first request waiting, unless one is shown.
    /// Never while locked: the requests are cancelled. While another of
    /// Pila's panels that takes every key is open (the color picker, an
    /// app's shortcuts), the requests wait for it to close.
    pub(crate) fn show_share_picker(&mut self) {
        if self.share_picker.shown.is_some() || self.screencast.waiting.is_empty() {
            return;
        }
        // Its own isn't (just above): another one.
        if !self.is_locked() && self.modal_panel_open() {
            return;
        }
        if self.is_locked() {
            for ask in self.screencast.waiting.drain(..) {
                ask.cancel();
            }
            return;
        }
        let mut outputs: Vec<_> = self
            .space
            .outputs()
            .filter_map(|o| Some((self.space.output_geometry(o)?, o.name())))
            .collect();
        outputs.sort_by_key(|(geo, _)| (geo.loc.x, geo.loc.y));
        let Some(ask) = self.screencast.waiting.pop_front() else {
            return;
        };
        if outputs.is_empty() {
            return ask.cancel();
        }
        let wanted = ask.sources();
        let pointer = self.pointer_location();
        let under = outputs
            .iter()
            .position(|(geo, _)| geo.to_f64().contains(pointer))
            .unwrap_or(0);
        let output = outputs[under].1.clone();
        // What it may share: the outputs, then the windows that can be
        // (a foreign-toplevel identifier, a size), most recently used first.
        let mut sources: Vec<Source> = Vec::new();
        if wanted.monitors {
            sources.extend(outputs.iter().map(|(_, name)| Source::Output(name.clone())));
            if matches!(ask, Ask::Screenshot(_)) && outputs.len() > 1 {
                sources.push(Source::AllOutputs);
            }
            sources.push(Source::Region);
        }
        let screens = sources.len();
        if wanted.windows {
            let windows = self
                .windows
                .focus_history
                .iter()
                .filter(|window| crate::screen_grants::shareable(window));
            sources.extend(windows.cloned().map(Source::Window));
        }
        if sources.is_empty() {
            info!("portal: nothing the app may pick");
            ask.cancel();
            return self.show_share_picker();
        }
        // The output under the pointer selected first, else the window used
        // last; with both, the window used last is the Windows tab's.
        let (selected, tab) = if wanted.monitors {
            (under, Tab::Screens)
        } else {
            (0, Tab::Windows)
        };
        // The first window, on the other tab.
        let other_selected = if wanted.monitors { screens } else { 0 };
        // Modal, in front of everything: nothing else of Pila's stays open.
        self.close_transient_panels();
        // An app the portal doesn't name (one outside a sandbox) goes by the
        // window it asked from, if it said which.
        let mut app = ask.app().map(str::to_string);
        let mut look_up = None;
        if app.is_none() {
            let window = ask
                .parent()
                .and_then(|parent| self.window_of_parent(parent));
            if let Some(window) = window {
                let app_id = crate::foreign_toplevel::app_id(&window);
                if !app_id.is_empty() {
                    app = Some(app_id.clone());
                    look_up = Some(app_id);
                }
            }
        }
        info!(
            app = app.as_deref().unwrap_or("?"),
            screenshot = matches!(ask, Ask::Screenshot(_)),
            "portal: asking what to share"
        );
        // Offered if the app asks for the share to be remembered: on if it
        // had one remembered (that isn't there now).
        let remember = match &ask {
            Ask::Cast(share) if share.persist > crate::screen_grants::PERSIST_NONE => Some(
                share
                    .restore
                    .as_ref()
                    .is_some_and(|id| self.screen_grant(id, &share.app_id).is_some()),
            ),
            _ => None,
        };
        self.share_picker.shown = Some(Shown {
            ask,
            app,
            output,
            sources,
            selected,
            tab,
            other_selected,
            remember,
            scroll: 0.0,
            arming: crate::permissions::Arming::default(),
        });
        *self.share_picker.buffers.borrow_mut() = Buffers::default();
        self.share_picker.pending = None;
        // The previews are drawn after the next frames, the first now.
        self.capture_due = true;
        self.wake.ping();
        self.queue_redraw();
        self.draw_share_picker_text();
        if let Some(app_id) = look_up {
            self.name_share_picker_app(app_id);
        }
    }

    /// The window a portal request says it comes from: the one exported as
    /// its xdg-foreign handle, or the X11 window of its id (any X11 client
    /// could name another's, but one outside a sandbox, the only kind named
    /// this way, can do as much harm on its own).
    pub(crate) fn window_of_parent(&self, parent: &crate::portal::ParentWindow) -> Option<Window> {
        match parent {
            crate::portal::ParentWindow::Wayland(handle) => {
                let surface = self.globals.xdg_foreign.exported_surface(handle)?;
                self.window_for_surface(surface)
            }
            crate::portal::ParentWindow::X11(id) => self
                .all_windows()
                .find(|w| w.x11_surface().is_some_and(|x| x.window_id() == *id))
                .cloned(),
        }
    }

    /// Name the app asking by `app_id`'s desktop entry, read on a thread
    /// (files aren't read on the event loop): the panel says it once it's
    /// there, if it still asks for that app.
    fn name_share_picker_app(&mut self, app_id: String) {
        let looked_up = app_id.clone();
        self.off_loop(
            "pila-app-name",
            move || app_name(&looked_up, &data_dirs()),
            move |state, name| {
                let Some(name) = name else {
                    return;
                };
                let Some(shown) = state.share_picker.shown.as_mut() else {
                    return;
                };
                if shown.app.as_deref() == Some(app_id.as_str()) && name != app_id {
                    shown.app = Some(name);
                    state.draw_share_picker_text();
                }
            },
        );
    }

    pub fn share_picker_open(&self) -> bool {
        self.share_picker.shown.is_some()
    }

    /// Hide the picker, giving back its request; the next one waiting is
    /// shown by the caller.
    fn take_share_picker(&mut self) -> Option<Shown> {
        let shown = self.share_picker.shown.take()?;
        self.end_region_select();
        self.share_picker.pending = None;
        *self.share_picker.buffers.borrow_mut() = Buffers::default();
        self.queue_redraw();
        Some(shown)
    }

    /// The user cancelled (Cancel, Escape), or the screen locked: the app
    /// is told, and the next request is asked.
    pub fn cancel_share_picker(&mut self) {
        let Some(shown) = self.take_share_picker() else {
            return;
        };
        info!("portal: sharing cancelled");
        shown.ask.cancel();
        self.show_waiting_panels();
    }

    /// The app closed the session whose picker is shown: it goes, and the
    /// next request is asked.
    pub(crate) fn close_share_picker_of(&mut self, session: &str) {
        if self
            .share_picker
            .shown
            .as_ref()
            .is_some_and(|shown| shown.ask.session() == Some(session))
        {
            self.take_share_picker();
            self.show_waiting_panels();
        }
    }

    /// An app gave up on a request (`portal::Request::GivenUp`): it leaves
    /// those waiting, or the panel that asks for it goes, as if cancelled.
    pub(crate) fn drop_given_up_asks(&mut self) {
        // Those waiting first: the panel going shows the next.
        self.screencast.waiting.retain(|ask| !ask.given_up());
        let shown = self.share_picker.shown.as_ref();
        if shown.is_some_and(|shown| shown.ask.given_up()) {
            self.cancel_share_picker();
        }
        if self.color_pick_given_up() {
            self.cancel_color_pick();
        }
        if self.app_shortcuts_given_up() {
            self.cancel_app_shortcuts();
        }
    }

    /// Share what's selected (Share, Enter); the region, once dragged.
    fn pick_share(&mut self) {
        let Some(shown) = self.share_picker.shown.as_ref() else {
            return;
        };
        // Region only starts a drag, which shares nothing until it's let go.
        let region = matches!(shown.sources.get(shown.selected), Some(Source::Region));
        if !region && !shown.armed() {
            return;
        }
        let target = match shown.sources.get(shown.selected) {
            Some(Source::Region) => return self.start_region_select(),
            Some(Source::AllOutputs) => return self.take_all_outputs(),
            Some(Source::Output(name)) => self
                .space
                .outputs()
                .find(|o| &o.name() == name)
                .map(|o| crate::capture::Target::Output(o.downgrade())),
            Some(Source::Window(window)) => crate::foreign_toplevel::identifier(window)
                .filter(|_| window.alive())
                .map(crate::capture::Target::Toplevel),
            None => None,
        };
        self.finish_share_pick(target);
    }

    /// Every output picked: a screenshot of them all, as they're laid out
    /// (a share isn't offered it), and the next request asked.
    fn take_all_outputs(&mut self) {
        let Some(shown) = self.take_share_picker() else {
            return;
        };
        match shown.ask {
            Ask::Screenshot(shot) => self.take_screenshot(None, shot.reply),
            ask @ Ask::Cast(_) => ask.cancel(),
        }
        self.show_waiting_panels();
    }

    /// Share or take `target`, picked (`None`: it went meanwhile, and the
    /// app is told it was cancelled), and ask the next request.
    pub(crate) fn finish_share_pick(&mut self, target: Option<crate::capture::Target>) {
        let Some(shown) = self.take_share_picker() else {
            return;
        };
        match (target, shown.ask) {
            (Some(target), Ask::Cast(share)) => {
                // Remembered if the toggle's on; otherwise the grant the app
                // asked to restore, not there, goes.
                let remembered = match shown.remember {
                    Some(true) => self.new_screen_grant(&share, shown.app.as_deref(), &target),
                    _ => {
                        if let Some(id) = &share.restore {
                            if self.screen_grant(id, &share.app_id).is_some() {
                                self.forget_screen_grant(id);
                            }
                        }
                        None
                    }
                };
                self.start_cast(share, target, remembered)
            }
            (Some(target), Ask::Screenshot(shot)) => self.take_screenshot(Some(target), shot.reply),
            (None, ask) => ask.cancel(),
        }
        self.show_waiting_panels();
    }

    /// Show `tab` (with both kinds), what was selected on it selected again.
    fn show_share_tab(&mut self, tab: Tab) {
        let Some(shown) = self.share_picker.shown.as_mut() else {
            return;
        };
        if !shown.tabbed() || shown.tab == tab {
            return;
        }
        shown.tab = tab;
        std::mem::swap(&mut shown.selected, &mut shown.other_selected);
        let output = shown.output.clone();
        self.queue_redraw_named_output(&output);
        // Other tiles and labels; the outputs' previews drawn after the next
        // frames, now.
        self.draw_share_picker_text();
        self.capture_due = true;
        self.wake.ping();
    }

    /// An output gone (already off the `Space`) while the picker's shown:
    /// it's no longer offered (nor All screens, with one output left), the
    /// picker moves off it if it was there, a selection on it (on either
    /// tab) goes to the first screen, and a region dragged on it is dropped.
    pub(crate) fn share_picker_output_removed(&mut self, output: &smithay::output::Output) {
        let gone = output.name();
        self.region_output_removed(&gone);
        let first = self.output_named_or_first(None).map(|(o, _)| o.name());
        let Some(shown) = self.share_picker.shown.as_mut() else {
            return;
        };
        if shown.output == gone {
            if let Some(first) = first {
                shown.output = first;
            }
        }
        // Selections by index: kept by what they select.
        let selected = shown.sources.get(shown.selected).cloned();
        let other_selected = shown.sources.get(shown.other_selected).cloned();
        shown
            .sources
            .retain(|source| !matches!(source, Source::Output(name) if *name == gone));
        let outputs = shown
            .sources
            .iter()
            .filter(|source| matches!(source, Source::Output(_)))
            .count();
        if outputs < 2 {
            shown
                .sources
                .retain(|source| !matches!(source, Source::AllOutputs));
        }
        let index_of = |source: Option<Source>| {
            source
                .and_then(|source| shown.sources.iter().position(|s| *s == source))
                .unwrap_or(0)
        };
        shown.selected = index_of(selected);
        shown.other_selected = index_of(other_selected);
        let output = shown.output.clone();
        self.queue_redraw_named_output(&output);
        self.draw_share_picker_text();
    }

    fn select_share(&mut self, index: usize) {
        let Some(shown) = self.share_picker.shown.as_mut() else {
            return;
        };
        if index < shown.sources.len() && index != shown.selected {
            shown.selected = index;
            let output = shown.output.clone();
            self.queue_redraw_named_output(&output);
            // The windows' rows may scroll, and a button selected has its
            // label on the accent: other labels.
            self.draw_share_picker_text();
        }
    }

    /// Turn the Remember toggle on or off, where it's shown.
    fn toggle_share_remember(&mut self) {
        let Some(shown) = self.share_picker.shown.as_mut() else {
            return;
        };
        if !shown.armed() {
            return;
        }
        let Some(remember) = shown.remember.as_mut() else {
            return;
        };
        *remember = !*remember;
        let output = shown.output.clone();
        self.queue_redraw_named_output(&output);
    }

    /// Whether what it asks for is a screenshot.
    pub(crate) fn share_picker_screenshot(&self) -> bool {
        self.share_picker
            .shown
            .as_ref()
            .is_some_and(|shown| matches!(shown.ask, Ask::Screenshot(_)))
    }

    /// A key pressed while it's shown (it takes them all: `input.rs`), with
    /// the modifiers held.
    pub fn share_picker_key(
        &mut self,
        sym: Keysym,
        mods: &smithay::input::keyboard::ModifiersState,
    ) {
        if self.region_selecting() {
            return self.region_key(sym, mods);
        }
        let Some(shown) = self.share_picker.shown.as_ref() else {
            return;
        };
        // Round the tab shown.
        let range = shown.on_tab();
        let (first, count) = (range.start, range.len().max(1));
        let at = shown.selected.saturating_sub(first) % count;
        let (tabbed, tab) = (shown.tabbed(), shown.tab);
        match key_effect(sym) {
            KeyEffect::NextTab | KeyEffect::PreviousTab if tabbed => {
                self.show_share_tab(tab.other())
            }
            KeyEffect::Previous | KeyEffect::PreviousTab => {
                self.select_share(first + (at + count - 1) % count)
            }
            KeyEffect::Next | KeyEffect::NextTab => self.select_share(first + (at + 1) % count),
            KeyEffect::Share => self.pick_share(),
            KeyEffect::Cancel => self.cancel_share_picker(),
            KeyEffect::Remember => self.toggle_share_remember(),
            KeyEffect::Nothing => {}
        }
    }

    /// The wheel turned `notches` while it's shown (it takes it): the
    /// selection moves a source a notch, down for the next, within the tab
    /// shown (not round it, as the arrows go).
    pub(crate) fn share_picker_scroll(&mut self, notches: f64) {
        if self.region_selecting() {
            return;
        }
        let Some(shown) = self.share_picker.shown.as_mut() else {
            return;
        };
        shown.scroll += notches;
        let steps = shown.scroll.trunc();
        shown.scroll -= steps;
        let range = shown.on_tab();
        if steps == 0.0 || range.is_empty() {
            return;
        }
        let to = (shown.selected as f64 + steps).clamp(range.start as f64, (range.end - 1) as f64);
        self.select_share(to as usize);
    }

    /// A press at `location` while it's shown (it takes them all): a tab
    /// shows it, a tile selects its source, the buttons share or cancel,
    /// the Remember row turns it on or off, elsewhere nothing.
    pub fn share_picker_press(&mut self, location: Point<f64, Logical>) {
        if self.region_selecting() {
            return self.region_press(location);
        }
        let Some(view) = self.scene_share_picker() else {
            return;
        };
        let layout = &view.layout;
        if layout.share.to_f64().contains(location) {
            self.pick_share();
        } else if layout.cancel.to_f64().contains(location) {
            self.cancel_share_picker();
        } else if layout
            .remember
            .is_some_and(|row| row.to_f64().contains(location))
        {
            self.toggle_share_remember();
        } else if let Some((tab, _)) = layout
            .tabs
            .iter()
            .find(|(_, rect)| rect.to_f64().contains(location))
        {
            self.show_share_tab(*tab);
        } else if let Some(tile) =
            (layout.tiles.iter()).find(|tile| tile.rect.to_f64().contains(location))
        {
            self.select_share(tile.source);
        }
    }

    /// The pointer moved while it's shown: a region being selected follows
    /// it.
    pub(crate) fn share_picker_moved(&mut self, location: Point<f64, Logical>) {
        if self.region_selecting() {
            self.region_moved(location);
        }
    }

    /// A button let go while it's shown (its press was the picker's).
    pub(crate) fn share_picker_release(&mut self) {
        if self.region_selecting() {
            self.region_release();
        }
    }

    /// The picker for `Pila::scene`, while it's shown and not locked.
    pub(crate) fn scene_share_picker(&self) -> Option<ScenePicker> {
        let shown = self.share_picker.shown.as_ref()?;
        let (output, area) = self.output_named_or_first(Some(&shown.output))?;
        let (screens, _) = shown.counts();
        // The outputs offered, where they are now (one gone shows nowhere),
        // and the buttons after them.
        let mut outputs = Vec::new();
        let mut buttons = Vec::new();
        for (index, source) in shown.sources.iter().enumerate().take(screens) {
            match source {
                Source::Output(name) => {
                    let geo = self
                        .space
                        .outputs()
                        .find(|o| &o.name() == name)
                        .and_then(|o| self.space.output_geometry(o));
                    if let Some(geo) = geo {
                        outputs.push((index, geo));
                    }
                }
                _ => buttons.push(index),
            }
        }
        let (layout, _) = crate::panel::fit(
            |grow| {
                layout(
                    area,
                    &outputs,
                    &buttons,
                    screens..shown.sources.len(),
                    shown.tab,
                    shown.selected_window(),
                    shown.remember.is_some(),
                    grow,
                )
            },
            |l| l.panel,
            |l| {
                items(
                    l,
                    shown.app.as_deref(),
                    shown.ask.sources(),
                    matches!(shown.ask, Ask::Screenshot(_)),
                    &[],
                    None,
                    &self.config.colors,
                )
            },
        );
        let mut previews = Vec::new();
        let mut shown_windows = Vec::new();
        for tile in &layout.tiles {
            match (tile.place, shown.sources.get(tile.source)) {
                (Place::Output, Some(Source::Output(name))) => {
                    if let Some((_, geo)) = outputs.iter().find(|(i, _)| *i == tile.source) {
                        previews.push((name.clone(), preview_rect(tile.rect, geo.size)));
                    }
                }
                (Place::Row, Some(Source::Window(window))) if window.alive() => {
                    shown_windows.push((window.clone(), row_preview(tile.rect)));
                }
                _ => {}
            }
        }
        Some(ScenePicker {
            output: output.name(),
            layout,
            previews,
            windows: shown_windows,
            blocked_out: Vec::new(),
            selected: shown.selected,
            all_selected: matches!(shown.sources.get(shown.selected), Some(Source::AllOutputs)),
            share_armed: shown.armed()
                || matches!(shown.sources.get(shown.selected), Some(Source::Region)),
            remember_armed: shown.armed(),
            remember: shown.remember,
            rounding: crate::panel::rounding(&self.config),
            region: self.scene_region(),
            buffers: self.share_picker.buffers.clone(),
        })
    }

    /// A window committed: if the picker shows it, its output is redrawn,
    /// so the preview stays live.
    pub(crate) fn share_picker_committed(&mut self, window: &Window) {
        let Some(view) = self.scene_share_picker() else {
            return;
        };
        if view.windows().any(|w| w == window) {
            self.queue_redraw_named_output(&view.output);
        }
    }

    /// Draw the previews whose outputs changed, from `after_frames` (`input`
    /// is the scene of this pass, shared with the captures), and redraw the
    /// picker's output if one did.
    pub fn update_share_previews(&mut self, input: &mut Option<crate::render::FrameInput>) {
        let Some(view) = self.scene_share_picker() else {
            return;
        };
        let Some(panel_output) = self
            .space
            .outputs()
            .find(|o| o.name() == view.output)
            .cloned()
        else {
            return;
        };
        let panel_scale = crate::scale::output_scale(&panel_output);
        let sources: Vec<_> = view
            .previews
            .iter()
            .filter_map(|(name, rect)| {
                let output = self.space.outputs().find(|o| &o.name() == name)?;
                Some((name.clone(), *rect, self.space.output_geometry(output)?))
            })
            .collect();
        let input = &*input.get_or_insert_with(|| self.capture_input());
        let background = crate::render::clear_color(&input.scene);
        let Some(backend) = self.backend.as_mut() else {
            return;
        };
        let Some(mut renderer) = backend.renderer() else {
            return;
        };
        let renderer = &mut *renderer;
        let mut changed = false;
        let mut buffers = view.buffers.borrow_mut();
        for (name, rect, geo) in sources {
            let size: Size<i32, Physical> =
                rect.size.to_f64().to_physical(panel_scale).to_i32_round();
            if size.w <= 0 || size.h <= 0 {
                continue;
            }
            let scale = Scale::from(f64::from(size.w) / f64::from(geo.size.w.max(1)));
            let fits = buffers
                .previews
                .get(&name)
                .is_some_and(|preview| preview.size() == size);
            if !fits {
                match OffscreenWindow::new(renderer, size, scale) {
                    Some(preview) => {
                        buffers.previews.insert(name.clone(), preview);
                    }
                    None => continue,
                }
            }
            let mut elements = crate::render::scene_elements(
                renderer,
                &input.scene,
                Canvas {
                    origin: geo.loc,
                    scale,
                },
                &mut |_, _, _, _| {},
                Some(geo),
            );
            elements.push(crate::panel::keyed_solid(
                &mut buffers.backgrounds,
                name.clone(),
                Rectangle::from_size((size.w, size.h).into()),
                background,
                1.0,
                Canvas {
                    origin: Point::default(),
                    scale: Scale::from(1.0),
                },
            ));
            let Some(preview) = buffers.previews.get_mut(&name) else {
                continue;
            };
            if preview.draw_damaged(renderer, &elements) == Some(true) {
                changed = true;
            }
        }
        // A gone output's preview isn't kept.
        let there = |name: &String| self.space.outputs().any(|o| &o.name() == name);
        buffers.previews.retain(|name, _| there(name));
        buffers.backgrounds.retain(|name, _| there(name));
        drop(buffers);
        if changed {
            self.queue_redraw_output(&panel_output);
        }
    }

    /// Draw the panel's texts if what they say changed: on a thread, into
    /// one image the panel shows once it's back.
    pub(crate) fn draw_share_picker_text(&mut self) {
        let Some(view) = self.scene_share_picker() else {
            return;
        };
        let Some(shown) = self.share_picker.shown.as_ref() else {
            return;
        };
        // The labels of the tiles shown: an output's name and size, a
        // window's title (its app id without one).
        let labels: Vec<String> = view
            .layout
            .tiles
            .iter()
            .map(|tile| match shown.sources.get(tile.source) {
                Some(Source::Output(name)) => {
                    let size = self
                        .space
                        .outputs()
                        .find(|o| &o.name() == name)
                        .and_then(|o| o.current_mode())
                        .map(|mode| format!("  {} × {}", mode.size.w, mode.size.h))
                        .unwrap_or_default();
                    format!("{name}{size}")
                }
                Some(Source::AllOutputs) => tr("All screens").to_string(),
                Some(Source::Region) => tr("Region").to_string(),
                Some(Source::Window(window)) => crate::switcher_view::caption(
                    &crate::foreign_toplevel::title(window),
                    &crate::foreign_toplevel::app_id(window),
                ),
                None => String::new(),
            })
            .collect();
        let items = items(
            &view.layout,
            shown.app.as_deref(),
            shown.ask.sources(),
            matches!(shown.ask, Ask::Screenshot(_)),
            &labels,
            Some(shown.selected),
            &self.config.colors,
        );
        let size = (view.layout.panel.size.w, view.layout.panel.size.h);
        let key = self.panel_text_key(&view.output, items, size);
        self.draw_panel_text(
            key,
            view.buffers.borrow().text.as_ref(),
            "pila-share-picker",
            |state| &mut state.share_picker.pending,
            Self::draw_share_picker_text,
            |state, text| {
                state.share_picker.buffers.borrow_mut().text = Some(text);
                // Seen from its next frame: Share counts from now, and is
                // drawn again when it takes input.
                if let Some(shown) = state.share_picker.shown.as_mut() {
                    if shown.arming.seen() {
                        state.redraw_when_armed(|state| {
                            if let Some(view) = state.scene_share_picker() {
                                state.queue_redraw_named_output(&view.output);
                            }
                        });
                    }
                }
                if let Some(view) = state.scene_share_picker() {
                    state.queue_redraw_named_output(&view.output);
                }
            },
        );
    }

    /// For the state dump: whether it's shown, for whom, where, its sources
    /// and controls.
    pub fn share_picker_json(&self) -> serde_json::Value {
        let rect = crate::introspect::rect;
        let (Some(view), Some(shown)) =
            (self.scene_share_picker(), self.share_picker.shown.as_ref())
        else {
            return serde_json::json!({
                "shown": false,
                "waiting": self.screencast.waiting.len(),
                "region": self.region_json(),
            });
        };
        serde_json::json!({
            "shown": true,
            "app": shown.app,
            "screenshot": matches!(shown.ask, Ask::Screenshot(_)),
            "output": view.output,
            // Outputs by name, windows by app id.
            "sources": shown.sources.iter().map(|source| match source {
                Source::Output(name) => name.clone(),
                Source::AllOutputs => "all".to_string(),
                Source::Region => "region".to_string(),
                Source::Window(window) => crate::foreign_toplevel::app_id(window),
            }).collect::<Vec<_>>(),
            "kinds": shown.sources.iter().map(|source| match source {
                Source::Output(_) => "output",
                Source::AllOutputs => "all",
                Source::Region => "region",
                Source::Window(_) => "window",
            }).collect::<Vec<_>>(),
            "region": self.region_json(),
            "selected": view.selected,
            "panel": rect(view.layout.panel),
            "tiles": view.layout.tiles.iter().map(|t| rect(t.rect)).collect::<Vec<_>>(),
            "tile_sources": view.layout.tiles.iter().map(|t| t.source).collect::<Vec<_>>(),
            "tabs": view.layout.tabs.iter().map(|(tab, _)| tab.name()).collect::<Vec<_>>(),
            "tab_rects": view.layout.tabs.iter().map(|(_, r)| rect(*r)).collect::<Vec<_>>(),
            "tab": view.layout.tab.map(Tab::name),
            "window_previews": view.buffers.borrow().windows.len(),
            "share": rect(view.layout.share),
            "cancel": rect(view.layout.cancel),
            "remember": shown.remember,
            "remember_rect": view.layout.remember.map(rect),
            "text": view.buffers.borrow().text.is_some(),
            "armed": shown.armed(),
            "previews": view.buffers.borrow().previews.len(),
            "waiting": self.screencast.waiting.len(),
        })
    }
}

/// The panel's texts, at places from its top-left.
fn items(
    layout: &Layout,
    app: Option<&str>,
    sources: crate::portal::Sources,
    screenshot: bool,
    labels: &[String],
    selected: Option<usize>,
    colors: &Colors,
) -> Vec<Item> {
    use crate::panel::BODY;
    let panel = layout.panel;
    let local = |r: Rectangle<i32, Logical>| (r.loc.x - panel.loc.x, r.loc.y - panel.loc.y);
    let (text, _, _) = crate::panel::text_colors(colors);
    // Whole sentences, for translations.
    let title = match (screenshot, sources.monitors, sources.windows, app) {
        (true, .., Some(app)) => tr_with("Take a screenshot for {app}", &[("app", app)]),
        (true, .., None) => tr("An app asks for a screenshot").to_string(),
        (false, true, false, Some(app)) => tr_with("Share a screen with {app}", &[("app", app)]),
        (false, false, true, Some(app)) => tr_with("Share a window with {app}", &[("app", app)]),
        (false, _, _, Some(app)) => tr_with("Share with {app}", &[("app", app)]),
        (false, true, false, None) => tr("An app asks to share a screen").to_string(),
        (false, false, true, None) => tr("An app asks to share a window").to_string(),
        (false, _, _, None) => tr("An app asks to share a screen or a window").to_string(),
    };
    let note = if screenshot {
        tr("It will get a picture of what you pick, without the pointer.")
    } else if sources.windows {
        tr("It will see everything in what you pick until it stops sharing.")
    } else {
        tr("It will see everything the screen shows until it stops sharing.")
    };
    let mut items = vec![
        crate::panel::title(&title, panel.size.w, colors),
        crate::panel::note(note, crate::panel::NOTE_AT, panel.size.w, colors),
    ];
    // Share's label on the accent, as the switcher's selected title, and
    // the tab shown's, and the button selected's.
    let on_accent = crate::panel::on_accent(colors);
    for (
        &Tile {
            rect: tile,
            source,
            place,
        },
        label,
    ) in layout.tiles.iter().zip(labels)
    {
        let item = match place {
            // An output's on its plate.
            Place::Output => {
                let plate = label_plate(tile);
                let (x, y) = local(plate);
                Item::Text {
                    text: label.clone(),
                    at: (x, y + (plate.size.h - LINE_HEIGHT) / 2),
                    w: plate.size.w,
                    h: LINE_HEIGHT,
                    font: BODY,
                    align: Align::Center,
                    color: text,
                }
            }
            Place::Button => {
                let color = if selected == Some(source) {
                    on_accent
                } else {
                    text
                };
                crate::panel::button_label(panel, tile, label, color)
            }
            // A window's title beside its preview.
            Place::Row => {
                let (x, y) = local(tile);
                let at = 2 * ROW_INSET + ROW_PREVIEW.0;
                Item::Text {
                    text: label.clone(),
                    at: (x + at, y + (tile.size.h - LINE_HEIGHT) / 2),
                    w: tile.size.w - at - ROW_INSET,
                    h: LINE_HEIGHT,
                    font: BODY,
                    align: Align::Left,
                    color: text,
                }
            }
        };
        items.push(item);
    }
    let act = if screenshot { tr("Take") } else { tr("Share") };
    let tabs = layout.tabs.iter().map(|(tab, rect)| {
        let color = if Some(*tab) == layout.tab {
            on_accent
        } else {
            text
        };
        (*rect, tab.name(), color)
    });
    items.extend(crate::panel::button_labels(
        panel,
        (layout.share, act),
        (layout.cancel, tr("Cancel")),
        colors,
    ));
    items.extend(
        tabs.map(|(rect, label, color)| crate::panel::button_label(panel, rect, label, color)),
    );
    if let Some(row) = layout.remember {
        let (x, y) = local(row);
        let label = match app {
            Some(app) => tr_with(
                "Remember: share this with {app} again without asking",
                &[("app", app)],
            ),
            None => tr("Remember: share this with the app again without asking").to_string(),
        };
        items.push(Item::Text {
            text: label,
            at: (
                x + REMEMBER_LABEL_AT,
                y + (REMEMBER_HEIGHT - LINE_HEIGHT) / 2,
            ),
            w: row.size.w - REMEMBER_LABEL_AT,
            h: LINE_HEIGHT,
            font: BODY,
            align: Align::Left,
            color: text,
        });
    }
    items
}

/// The picker's elements for the output `output_name`, front to back,
/// relative to `origin`: the panel on its output, and the dim on every one.
pub fn elements(
    renderer: &mut GlesRenderer,
    view: &ScenePicker,
    colors: &Colors,
    output_name: &str,
    output_geo: Rectangle<i32, Logical>,
    scale: Scale<f64>,
) -> Vec<PilaRenderElement> {
    if let Some(region) = &view.region {
        return crate::share_region::elements(
            renderer,
            region,
            colors,
            output_name,
            output_geo,
            scale,
        );
    }
    let canvas = Canvas {
        origin: output_geo.loc,
        scale,
    };
    let mut buffers = view.buffers.borrow_mut();
    let buffers = &mut *buffers;
    let dim = crate::panel::dim(&mut buffers.dims, output_name, output_geo, 1.0, canvas);
    if output_name != view.output {
        return vec![dim];
    }
    let layout = &view.layout;
    // Share and Remember veiled, in front of their labels, until they take
    // input.
    let veiled = [
        (!view.share_armed).then_some(("share-veil", layout.share)),
        layout
            .remember
            .filter(|_| !view.remember_armed)
            .map(|row| ("remember-veil", row)),
    ];
    let mut elements: Vec<PilaRenderElement> = veiled
        .into_iter()
        .flatten()
        .map(|(key, rect)| {
            crate::panel::unarmed_veil(&mut buffers.solids, key, rect, colors, canvas)
        })
        .collect();
    if let Some(text) = buffers.text.as_mut() {
        elements.extend(text.element(renderer, layout.panel, canvas));
    }
    // The outputs' labels on their plates, over their previews.
    let plate = crate::panel::opaque(colors.bar_inactive);
    for (i, tile) in layout.tiles.iter().enumerate() {
        if tile.place == Place::Output {
            elements.push(crate::panel::keyed_solid(
                &mut buffers.plates,
                i,
                label_plate(tile.rect),
                plate,
                PLATE_ALPHA,
                canvas,
            ));
        }
    }
    for (name, rect) in &view.previews {
        if let Some(preview) = buffers.previews.get(name) {
            elements.push(crate::render::texture_element(
                preview.buffer(),
                preview.size(),
                rect.to_f64(),
                1.0,
                canvas,
            ));
        }
    }

    // The windows' previews, drawn now, each fitted in its place in its
    // row; those no longer shown go.
    buffers
        .windows
        .retain(|(window, _)| view.windows.iter().any(|(w, _)| w == window));
    for (window, tile) in &view.windows {
        if view.blocked_out.contains(window) {
            elements.push(crate::block_out::preview_element(
                renderer, window, *tile, canvas,
            ));
        } else if let Some(element) =
            crate::switcher_view::preview(renderer, &mut buffers.windows, window, *tile, canvas)
        {
            elements.push(element);
        }
    }

    // What's selected: an output edged in the accent, All screens all of
    // them, a button in the accent, a window's row on a veil of it.
    let accent = crate::panel::accent(colors);
    let selected = (layout.tiles.iter())
        .find(|tile| tile.source == view.selected)
        .map(|tile| (tile.rect, tile.place));
    let edged = match selected {
        Some((tile, Place::Output)) => Some(tile),
        _ => layout
            .outputs_box
            .filter(|_| view.all_selected)
            .map(|whole| {
                Rectangle::new(
                    whole.loc + Point::from((SELECTED_EDGE, SELECTED_EDGE)),
                    whole.size - Size::from((2 * SELECTED_EDGE, 2 * SELECTED_EDGE)),
                )
            }),
    };
    let edges = edged.into_iter().flat_map(|rect| {
        ["edge-top", "edge-bottom", "edge-left", "edge-right"]
            .into_iter()
            .zip(crate::panel::outline_sides(rect, SELECTED_EDGE))
            .map(move |(name, side)| (name, side, accent, None))
    });
    let veil = match selected {
        Some((row, Place::Row)) => {
            let [r, g, b, _] = accent;
            let a = ROW_VEIL_ALPHA;
            Some(("row-veil", row, [r * a, g * a, b * a, a], None))
        }
        _ => None,
    };
    // The buttons under the outputs: the one selected as Share, the others
    // as Cancel.
    const SOURCE_BUTTONS: [[&str; 3]; 2] = [
        ["source-0", "source-0-fill", "source-0-edge"],
        ["source-1", "source-1-fill", "source-1-edge"],
    ];
    let key = Some((
        f64::from(crate::panel::CAP_RADIUS),
        crate::rounded::Corners::All,
    ));
    let source_buttons = (layout.tiles.iter())
        .filter(|tile| tile.place == Place::Button)
        .zip(SOURCE_BUTTONS)
        .flat_map(|(tile, [on, fill, edge])| {
            if tile.source == view.selected {
                vec![(on, tile.rect, accent, key)]
            } else {
                crate::panel::secondary_button([fill, edge], tile.rect, colors).to_vec()
            }
        });
    // The windows' list on a block of the buttons' fill.
    let list = layout.tiles.iter().any(|t| t.place == Place::Row).then(|| {
        (
            "list",
            layout.content,
            crate::panel::opaque(colors.bar),
            None,
        )
    });
    // The Remember toggle's box: edged as Cancel, the accent inside when
    // it's on.
    let toggle = layout
        .remember
        .map(remember_box)
        .into_iter()
        .flat_map(|square| {
            let mark = Rectangle::new(
                square.loc + Point::from((5, 5)),
                square.size - Size::from((10, 10)),
            );
            let on = view.remember == Some(true);
            let fill = if on {
                crate::panel::accent(colors)
            } else {
                crate::panel::opaque(colors.bar)
            };
            let [fill_box, edge] =
                crate::panel::secondary_button(["remember-fill", "remember-edge"], square, colors);
            [
                (
                    "remember-mark",
                    mark,
                    fill,
                    Some((2.0, crate::rounded::Corners::All)),
                ),
                fill_box,
                edge,
            ]
        });
    let solids = edges
        .chain(veil)
        .chain(source_buttons)
        .chain(toggle)
        .chain(crate::panel::buttons(layout.share, layout.cancel, colors))
        .chain(list);
    elements.extend(crate::panel::solids(
        renderer,
        &mut buffers.solids,
        solids,
        canvas,
    ));
    // The tabs as the buttons: the one shown as Share, the other as Cancel.
    let active = layout.tabs.iter().find(|(tab, _)| Some(*tab) == layout.tab);
    let inactive = layout.tabs.iter().find(|(tab, _)| Some(*tab) != layout.tab);
    if let (Some((_, active)), Some((_, inactive))) = (active, inactive) {
        elements.extend(crate::panel::solids(
            renderer,
            &mut buffers.tabs,
            crate::panel::buttons(*active, *inactive, colors),
            canvas,
        ));
    }
    elements.extend(crate::panel::frame(
        renderer,
        &mut buffers.frame,
        layout.panel,
        view.rounding,
        colors,
        canvas,
    ));
    elements.push(dim);
    elements
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Layout {
        fn rects(&self) -> Vec<Rectangle<i32, Logical>> {
            self.tiles.iter().map(|t| t.rect).collect()
        }

        fn sources(&self) -> Vec<usize> {
            self.tiles.iter().map(|t| t.source).collect()
        }

        fn places(&self) -> Vec<Place> {
            self.tiles.iter().map(|t| t.place).collect()
        }
    }

    /// The picker's title and type are the other titled panels'
    /// (`panel.rs`): its title where theirs is, in the same font.
    #[test]
    fn it_has_the_titled_panels_title() {
        let colors = crate::config::Config::parse("", &|_| None, crate::config::ModKey::Super)
            .unwrap()
            .colors;
        let monitors = crate::portal::Sources {
            monitors: true,
            windows: false,
        };
        let picker = items(
            &screens(&[LAPTOP], 0),
            Some("App"),
            monitors,
            false,
            &["A".into()],
            None,
            &colors,
        );
        let Some(Item::Text { at, font, .. }) = picker.first() else {
            panic!("no title first: {picker:?}");
        };
        assert_eq!(*at, (crate::panel::PADDING, crate::panel::TITLE_AT));
        assert_eq!(*font, crate::panel::TITLE);
    }

    fn area() -> Rectangle<i32, Logical> {
        Rectangle::new((0, 0).into(), (1920, 1080).into())
    }

    /// A laptop's screen at the left, a larger monitor at its right, their
    /// tops level (as `HEADLESS-1:1920x1080,HEADLESS-2:2560x1440` are).
    const LAPTOP: (i32, i32, i32, i32) = (0, 0, 1920, 1080);
    const MONITOR: (i32, i32, i32, i32) = (1920, 0, 2560, 1440);

    fn geos(outputs: &[(i32, i32, i32, i32)]) -> Vec<(usize, Rectangle<i32, Logical>)> {
        outputs
            .iter()
            .enumerate()
            .map(|(i, (x, y, w, h))| (i, Rectangle::new((*x, *y).into(), (*w, *h).into())))
            .collect()
    }

    /// The outputs alone with `buttons` buttons (no windows), on 1920x1080.
    fn screens(outputs: &[(i32, i32, i32, i32)], buttons: usize) -> Layout {
        let n = outputs.len();
        let buttons: Vec<_> = (n..n + buttons).collect();
        layout(
            area(),
            &geos(outputs),
            &buttons,
            0..0,
            Tab::Screens,
            None,
            false,
            0,
        )
    }

    /// The panel's parts inside it, none on another.
    fn assert_inside(layout: &Layout, what: &str) {
        let panel = layout.panel;
        let tabs = layout.tabs.iter().map(|(_, rect)| *rect);
        let controls: Vec<_> = [layout.share, layout.cancel]
            .into_iter()
            .chain(tabs)
            .chain(layout.remember)
            .collect();
        for rect in &controls {
            assert!(panel.contains_rect(*rect), "{what}: {rect:?} in {panel:?}");
        }
        for (i, a) in controls.iter().enumerate() {
            for b in &controls[i + 1..] {
                assert!(!a.overlaps(*b), "{what}: {a:?} on {b:?}");
            }
        }
        assert!(panel.contains_rect(layout.content), "{what}: content");
        for (i, tile) in layout.rects().iter().enumerate() {
            assert!(layout.content.contains_rect(*tile), "{what}: {tile:?}");
            for rect in &controls {
                assert!(!tile.overlaps(*rect), "{what}: {tile:?} on {rect:?}");
            }
            for other in &layout.rects()[i + 1..] {
                assert!(!tile.overlaps(*other), "{what}: {tile:?} on {other:?}");
            }
        }
    }

    /// The panel is the same size whatever it offers: one output or three,
    /// a button or two, a window or a dozen.
    #[test]
    fn the_panel_has_one_size() {
        let mut sizes = Vec::new();
        for outputs in [&[LAPTOP][..], &[LAPTOP, MONITOR], &[(0, 0, 800, 600); 1]] {
            for buttons in [1, 2] {
                let l = screens(outputs, buttons);
                assert!(l.tabs.is_empty(), "no tabs with one kind");
                assert_eq!(l.panel.loc.x * 2 + l.panel.size.w, 1920, "centered");
                assert_inside(&l, &format!("{outputs:?}, {buttons} buttons"));
                sizes.push(l.panel.size);
            }
        }
        for windows in [1, 3, 12] {
            let l = layout(area(), &[], &[], 0..windows, Tab::Windows, None, false, 0);
            assert_inside(&l, &format!("{windows} windows"));
            sizes.push(l.panel.size);
        }
        assert!(sizes.windows(2).all(|w| w[0] == w[1]), "{sizes:?}");
    }

    /// On an output too small for it (a 1280x800 one at scale 2, or a
    /// 640x480 one), the panel fits: narrower, and fewer window rows.
    #[test]
    fn the_panel_fits_a_small_output() {
        for (w, h) in [(640, 400), (640, 480), (960, 540)] {
            let small = Rectangle::new((0, 0).into(), (w, h).into());
            for tab in [Tab::Screens, Tab::Windows] {
                let what = format!("{w}x{h}, {tab:?}");
                let l = layout(small, &geos(&[LAPTOP]), &[1], 2..12, tab, None, true, 0);
                assert!(small.contains_rect(l.panel), "{what}: {:?}", l.panel);
                assert_inside(&l, &what);
                if tab == Tab::Windows {
                    let rows = l.places().iter().filter(|k| **k == Place::Row).count();
                    assert!((1..=ROWS).contains(&rows), "{what}: {rows} rows");
                    assert_eq!(l.content.size.h, rows as i32 * ROW_HEIGHT, "{what}");
                }
            }
        }
        // Scrolled to the last window, its row's shown.
        let small = Rectangle::new((0, 0).into(), (640, 400).into());
        let rows = rows_shown(small, true, true);
        assert!(rows < ROWS);
        let l = layout(
            small,
            &geos(&[LAPTOP]),
            &[1],
            2..12,
            Tab::Windows,
            Some(9),
            true,
            0,
        );
        assert_eq!(l.sources().last(), Some(&11));
    }

    /// The outputs as they're laid out: in their order and proportions,
    /// their tops level as theirs are, the buttons in a row under them.
    #[test]
    fn the_outputs_show_as_they_are_laid_out() {
        let l = screens(&[LAPTOP, MONITOR], 2);
        assert_eq!(
            l.places(),
            [Place::Output, Place::Output, Place::Button, Place::Button]
        );
        assert_eq!(l.sources(), [0, 1, 2, 3]);
        let (laptop, monitor) = (l.rects()[0], l.rects()[1]);
        assert!(laptop.loc.x + laptop.size.w < monitor.loc.x, "side by side");
        assert_eq!(laptop.loc.y, monitor.loc.y, "tops level");
        let ratio =
            |a: i32, b: i32| f64::from(a + 2 * OUTPUT_INSET) / f64::from(b + 2 * OUTPUT_INSET);
        assert!((ratio(laptop.size.w, monitor.size.w) - 0.75).abs() < 0.01);
        assert!((ratio(laptop.size.h, monitor.size.h) - 0.75).abs() < 0.01);
        let whole = l.outputs_box.expect("the outputs' box");
        assert!(whole.contains_rect(laptop) && whole.contains_rect(monitor));
        // The buttons under them, side by side in the middle.
        let (all, region) = (l.rects()[2], l.rects()[3]);
        assert_eq!(all.loc.y, region.loc.y);
        assert!(all.loc.y > whole.loc.y + whole.size.h);
        let left = all.loc.x - l.content.loc.x;
        let right = l.content.loc.x + l.content.size.w - (region.loc.x + region.size.w);
        assert!((left - right).abs() <= 1, "centered: {left} and {right}");
        // One output alone, in the middle.
        let one = screens(&[LAPTOP], 1);
        let tile = one.rects()[0];
        let left = tile.loc.x - one.content.loc.x;
        let right = one.content.loc.x + one.content.size.w - (tile.loc.x + tile.size.w);
        assert!((left - right).abs() <= 1, "centered: {left} and {right}");
    }

    /// The Remember row, where it's offered: under the sources, above the
    /// footer, the panel taller by it.
    #[test]
    fn the_remember_row_is_between_the_sources_and_the_footer() {
        for windows in [0..0, 3..10] {
            let tab = if windows.is_empty() {
                Tab::Screens
            } else {
                Tab::Windows
            };
            let outputs = geos(&[LAPTOP]);
            let make = |remember| {
                layout(
                    area(),
                    &outputs,
                    &[1],
                    windows.clone(),
                    tab,
                    None,
                    remember,
                    0,
                )
            };
            let (without, with) = (make(false), make(true));
            assert_eq!(without.remember, None);
            let row = with.remember.expect("the row");
            assert_inside(&with, "with Remember");
            assert_eq!(
                with.panel.size.h,
                without.panel.size.h + REMEMBER_GAP + REMEMBER_HEIGHT
            );
            assert!(with.rects().iter().all(|t| t.loc.y + t.size.h < row.loc.y));
            assert!(row.loc.y + row.size.h < with.share.loc.y);
            assert!(row.contains_rect(remember_box(row)));
        }
    }

    /// With windows too, the outputs and the windows are on tabs, the panel
    /// the same on both: on Screens the outputs and the buttons, on Windows
    /// a list of rows, `ROWS` of them shown, scrolled to the selected one's;
    /// it fits a 1280x800 logical monitor (1920x1200 at 1.5), Remember too.
    #[test]
    fn outputs_and_windows_are_on_tabs() {
        let small = Rectangle::new((0, 0).into(), (1280, 800).into());
        let outputs = geos(&[LAPTOP, MONITOR]);
        let on = |tab, selected| layout(small, &outputs, &[2, 3], 4..16, tab, selected, true, 0);
        let (screens, windows) = (on(Tab::Screens, None), on(Tab::Windows, None));
        for (layout, tab) in [(&screens, Tab::Screens), (&windows, Tab::Windows)] {
            assert_eq!(
                layout.tabs.iter().map(|(t, _)| *t).collect::<Vec<_>>(),
                [Tab::Screens, Tab::Windows]
            );
            assert_eq!(layout.tab, Some(tab));
            assert!(small.contains_rect(layout.panel), "{:?}", layout.panel);
            assert_inside(layout, &format!("{tab:?}"));
            // The tabs above the sources.
            let tabs_bottom = layout.tabs[0].1.loc.y + layout.tabs[0].1.size.h;
            assert!(layout.content.loc.y > tabs_bottom);
        }
        assert_eq!(screens.panel, windows.panel, "the panel doesn't move");
        assert_eq!(screens.sources(), [0, 1, 2, 3]);
        // A list: rows across the sources' box, one under the other.
        assert_eq!(windows.sources(), (4..4 + ROWS).collect::<Vec<_>>());
        assert!(windows.places().iter().all(|k| *k == Place::Row));
        for (i, row) in windows.rects().iter().enumerate() {
            assert_eq!(row.size, Size::from((windows.content.size.w, ROW_HEIGHT)));
            assert_eq!(row.loc.y, windows.content.loc.y + i as i32 * ROW_HEIGHT);
            let preview = row_preview(*row);
            assert!(row.contains_rect(preview));
            let left = preview.loc.x - row.loc.x;
            let top = preview.loc.y - row.loc.y;
            let bottom = row.loc.y + row.size.h - (preview.loc.y + preview.size.h);
            assert_eq!((top, bottom), (left, left), "as much room on every side");
        }
        // Scrolled to the window selected: the eighth's row the last shown,
        // from the fourth; past the end, the last ones.
        assert_eq!(
            on(Tab::Windows, Some(3 + ROWS - 1)).sources(),
            (7..7 + ROWS).collect::<Vec<_>>()
        );
        assert_eq!(
            on(Tab::Windows, Some(40)).sources(),
            (16 - ROWS..16).collect::<Vec<_>>()
        );
    }

    /// Windows alone: no tabs, their list.
    #[test]
    fn windows_alone_have_no_tabs() {
        let layout = layout(area(), &[], &[], 0..3, Tab::Windows, None, false, 0);
        assert!(layout.tabs.is_empty());
        assert_eq!(layout.tab, None);
        assert_eq!(layout.sources(), [0, 1, 2]);
        assert_eq!(layout.outputs_box, None);
        assert_inside(&layout, "3 windows");
    }

    #[test]
    fn a_preview_keeps_its_outputs_shape() {
        let tile = Rectangle::new((100, 100).into(), (240, 135).into());
        let wide = preview_rect(tile, (2560, 1080).into());
        assert_eq!(wide.size.w, 240);
        assert!(wide.size.h < 135);
        let tall = preview_rect(tile, (1080, 1920).into());
        assert_eq!(tall.size.h, 135);
        assert!(tile.contains_rect(wide) && tile.contains_rect(tall));
    }

    /// An output's label sits on a plate inside it, at its bottom.
    #[test]
    fn an_outputs_label_plate_is_inside_it() {
        for tile in [
            screens(&[LAPTOP, MONITOR], 2).rects()[0],
            screens(&[LAPTOP], 1).rects()[0],
        ] {
            let plate = label_plate(tile);
            assert!(tile.contains_rect(plate), "{plate:?} in {tile:?}");
            assert_eq!(
                plate.loc.y + plate.size.h,
                tile.loc.y + tile.size.h - PLATE_BOTTOM
            );
        }
    }

    #[test]
    fn keys_move_share_or_cancel() {
        assert_eq!(key_effect(Keysym::Left), KeyEffect::Previous);
        assert_eq!(key_effect(Keysym::Right), KeyEffect::Next);
        assert_eq!(key_effect(Keysym::Tab), KeyEffect::NextTab);
        assert_eq!(key_effect(Keysym::ISO_Left_Tab), KeyEffect::PreviousTab);
        assert_eq!(key_effect(Keysym::Return), KeyEffect::Share);
        assert_eq!(key_effect(Keysym::Escape), KeyEffect::Cancel);
        assert_eq!(key_effect(Keysym::r), KeyEffect::Remember);
        assert_eq!(key_effect(Keysym::a), KeyEffect::Nothing);
    }
}
