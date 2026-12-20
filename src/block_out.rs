//! `block-out-from = "capture"` (`[[window-rule]]`, `[[layer-rule]]`): what a
//! rule blocks out shows on the screen as usual and is a black box in every
//! capture: output, region and window captures (ext-image-copy-capture,
//! wlr-screencopy), the portal's screen casts and screenshots, the color
//! picker and the share picker's previews.
//!
//! The screen's scene is never marked. Captures draw from a scene of their
//! own (`Pila::capture_input`) where blocked windows and layer surfaces carry
//! the black boxes they're drawn as (`SceneWindow::blocked_out`,
//! `SceneLayer::blocked_out`): a window's frame (title bar included) and each
//! of its popups, moved and scaled where an effect draws it (the overview,
//! opening, closing), and their previews' boxes in the switcher and the share
//! picker (`SceneTile::blocked_out`, `ScenePicker::blocked_out`), whose
//! textures, shared with the screen, stay as they are. What would show them
//! otherwise goes from that scene: their closing or resizing ghosts, a
//! workspace slide while any window is blocked, on the scene or off it (the
//! slide is drawn from pictures of the screen; the capture shows where it
//! ends), and a drag's icon from an app with a blocked window
//! (`Pila::dnd_icon_blocked`: an icon is its client's, which no rule
//! matches). `mark` names every field of `Scene`, so a new one is decided on
//! there. Each
//! box is a `SolidColorBuffer` kept in the surface's user data
//! (`BlackBoxes`), so a capture's damage tracker sees the same element from
//! one frame to the next. Such a scene's blurred backdrops and overview
//! thumbnails are kept apart from the screen's (`Scene::blocked_out`). A window captured alone is black all over
//! (`capture::window_elements`), and on bare metal an output capture doesn't
//! reuse the frame just shown while the screen shows something blocked out
//! (`Pila::shows_blocked`). An X11 menu or tooltip (override-redirect) is
//! blocked with its app (`Pila::x11_app_blocks_out`), whose rule it often
//! can't match itself.

use std::cell::RefCell;

use smithay::{
    backend::renderer::{element::solid::SolidColorBuffer, gles::GlesRenderer},
    desktop::{LayerSurface, PopupManager, Window},
    reexports::wayland_server::{protocol::wl_surface::WlSurface, Resource},
    utils::{Logical, Point, Rectangle, Scale},
    wayland::seat::WaylandFocus,
};

use crate::render::Canvas;
use crate::{
    render::{FrameInput, PilaRenderElement, Scene, SceneLayer, SceneModal, SceneWindow},
    rules::BlockOutFrom,
    Pila,
};

const BLACK: [f32; 4] = [0.0, 0.0, 0.0, 1.0];

/// The black boxes a blocked surface was last drawn as in a scene, in its
/// user data.
#[derive(Default)]
struct BlackBoxes(RefCell<Vec<SolidColorBuffer>>);

/// The black box a blocked window is captured alone as, in its user data
/// (apart from `BlackBoxes`: both may be drawn in the same iteration).
#[derive(Default)]
struct AloneBox(RefCell<SolidColorBuffer>);

/// The black box a blocked window's preview is captured as (its tile in the
/// switcher, its row in the share picker), in its user data (apart from
/// `BlackBoxes`: both may be drawn in the same capture).
#[derive(Default)]
struct PreviewBox(RefCell<SolidColorBuffer>);

/// Whether a rule blocks `window` out of captures.
pub fn window_blocked(window: &Window) -> bool {
    crate::rules::with_window_props(window, |props| {
        props.block_out_from == Some(BlockOutFrom::Capture)
    })
}

/// Whether a rule blocks `layer` out of captures.
pub fn layer_blocked(layer: &LayerSurface) -> bool {
    crate::rules::layer_props(layer).block_out_from == Some(BlockOutFrom::Capture)
}

/// What `scene` shows of a capture: blocked windows and layer surfaces
/// black, and what would show them otherwise left out. `blocked_elsewhere`:
/// a window off the scene is blocked (one on the workspace a slide leaves
/// is in its pictures). `icon_blocked`: the drag's icon is from an app with
/// a blocked window (`Pila::dnd_icon_blocked`). Returns whether anything is
/// blocked; then the scene is `Scene::blocked_out`, with blurred backdrops
/// and thumbnails of its own.
pub fn mark(scene: &mut Scene, blocked_elsewhere: bool, icon_blocked: bool) -> bool {
    // Every field named, none left to `..`: a new one doesn't build here
    // until it's decided whether it can show a blocked window and how a
    // capture hides it; the sweep in tests/capture.rs then draws it too.
    let Scene {
        windows,
        upper,
        lower,
        ghosts,
        layer_ghosts,
        switcher,
        overview,
        slide,
        modal,
        dnd_icon,
        blocked_out,
        // Pila's own, or no window's pixels: drawn as they are.
        locked: _,
        lock_surfaces: _,
        snap_preview: _,
        window_menu: _,
        hidden_windows: _,
        corner_radius: _,
        rounded_corners: _,
        shortcuts: _,
        shared_regions: _,
        capture_lights: _,
        ripple: _,
        outline_buffers: _,
        colors: _,
    } = scene;
    let mut any = mark_windows(windows);
    any |= mark_layers(upper.iter_mut().chain(lower));
    any |= ghosts.iter().any(|ghost| ghost.blocked_out)
        || layer_ghosts.iter().any(|ghost| ghost.blocked_out);
    ghosts.retain(|ghost| !ghost.blocked_out);
    layer_ghosts.retain(|ghost| !ghost.blocked_out);
    if let Some(switcher) = switcher {
        for tile in &mut switcher.tiles {
            tile.blocked_out = window_blocked(&tile.window);
            any |= tile.blocked_out;
        }
    }
    if let Some(SceneModal::SharePicker(picker)) = modal {
        picker.blocked_out = picker
            .windows
            .iter()
            .map(|(window, _)| window)
            .filter(|window| window_blocked(window))
            .cloned()
            .collect();
        any |= !picker.blocked_out.is_empty();
    }
    // A drag's icon is its app's, matched by no rule: blocked with the app.
    if icon_blocked && dnd_icon.take().is_some() {
        any = true;
    }
    if let Some(overview) = overview {
        let mut thumbs = false;
        for thumb in &mut overview.thumbs {
            thumbs |= mark_windows(&mut thumb.windows);
            thumbs |= mark_layers(thumb.layers.iter_mut());
        }
        if thumbs {
            overview.use_capture_thumbnails();
        }
        any |= thumbs;
    }
    if (any || blocked_elsewhere) && slide.is_some() {
        *slide = None;
        for entry in windows.iter_mut() {
            entry.slid = None;
        }
        any = true;
    }
    *blocked_out = any;
    any
}

/// Give the blocked windows of `windows` their boxes: the frame and each
/// popup. Whether any is.
fn mark_windows(windows: &mut [SceneWindow]) -> bool {
    let mut any = false;
    for entry in windows
        .iter_mut()
        .filter(|entry| window_blocked(&entry.window))
    {
        let mut boxes = vec![entry.frame_rect()];
        if let Some(surface) = entry.window.wl_surface() {
            let base = entry.render_location + entry.window.geometry().loc;
            boxes.extend(popup_boxes(&surface, base));
        }
        entry.blocked_out = Some(boxes);
        // No backdrop to blur behind it: it isn't drawn.
        entry.blur.clear();
        entry.popup_blur.clear();
        any = true;
    }
    any
}

/// Give the blocked layer surfaces of `layers` their boxes. Whether any is.
fn mark_layers<'a>(layers: impl Iterator<Item = &'a mut SceneLayer>) -> bool {
    let mut any = false;
    for entry in layers.filter(|entry| layer_blocked(&entry.layer)) {
        let geometry = entry.layer.geometry();
        let mut boxes = vec![Rectangle::new(entry.location + geometry.loc, geometry.size)];
        boxes.extend(popup_boxes(entry.layer.wl_surface(), entry.location));
        entry.blocked_out = Some(boxes);
        entry.blur.clear();
        entry.popup_blur.clear();
        any = true;
    }
    any
}

/// Where `root`'s popups are, global, its own geometry's origin at `base`.
fn popup_boxes(root: &WlSurface, base: Point<i32, Logical>) -> Vec<Rectangle<i32, Logical>> {
    PopupManager::popups_for_surface(root)
        .map(|(popup, offset)| crate::render::popup_rect(&popup, base, offset))
        .collect()
}

/// The black boxes `rects` (global) of the surface whose user data is
/// `data`, relative to `output_location`.
pub(crate) fn elements(
    renderer: &mut GlesRenderer,
    data: &smithay::utils::user_data::UserDataMap,
    rects: &[Rectangle<i32, Logical>],
    canvas: Canvas,
) -> Vec<PilaRenderElement> {
    let Canvas {
        origin: output_location,
        scale,
    } = canvas;
    let boxes = data.get_or_insert(BlackBoxes::default);
    let mut buffers = boxes.0.borrow_mut();
    buffers.resize_with(rects.len(), Default::default);
    rects
        .iter()
        .zip(buffers.iter_mut())
        .map(|(rect, buffer)| {
            buffer.update(rect.size, BLACK);
            crate::render::solid_element(
                renderer,
                buffer,
                rect.loc - output_location,
                None,
                1.0,
                scale,
            )
        })
        .collect()
}

/// Whether `scene` (the screen's) shows something blocked out of captures
/// anywhere (not per output: rare enough not to be worth placing popups and
/// ghosts), a slide's pictures aside (`Pila::shows_blocked`).
fn shows_any(scene: &Scene) -> bool {
    scene
        .windows
        .iter()
        .any(|entry| window_blocked(&entry.window))
        || scene
            .upper
            .iter()
            .chain(&scene.lower)
            .any(|entry| layer_blocked(&entry.layer))
        || scene
            .ghosts
            .iter()
            .chain(&scene.layer_ghosts)
            .any(|ghost| ghost.blocked_out)
        || scene.switcher.as_ref().is_some_and(|switcher| {
            switcher
                .tiles
                .iter()
                .any(|tile| window_blocked(&tile.window))
        })
        || matches!(&scene.modal, Some(SceneModal::SharePicker(picker))
            if picker.windows.iter().any(|(window, _)| window_blocked(window)))
        || scene.overview.as_ref().is_some_and(|overview| {
            overview.thumbs.iter().any(|thumb| {
                thumb
                    .windows
                    .iter()
                    .any(|entry| window_blocked(&entry.window))
                    || thumb.layers.iter().any(|entry| layer_blocked(&entry.layer))
            })
        })
}

/// The black box over `rect` (global) where blocked `window`'s preview
/// would be, relative to `origin`.
pub(crate) fn preview_element(
    renderer: &mut GlesRenderer,
    window: &Window,
    rect: Rectangle<i32, Logical>,
    canvas: Canvas,
) -> PilaRenderElement {
    let Canvas { origin, scale } = canvas;
    let preview = window.user_data().get_or_insert(PreviewBox::default);
    let mut buffer = preview.0.borrow_mut();
    buffer.update(rect.size, BLACK);
    crate::render::solid_element(renderer, &buffer, rect.loc - origin, None, 1.0, scale)
}

/// `window`, blocked out, captured alone: black over its geometry, the
/// buffer's origin at its top-left.
pub(crate) fn alone_element(
    renderer: &mut GlesRenderer,
    window: &Window,
    scale: Scale<f64>,
) -> PilaRenderElement {
    let alone = window.user_data().get_or_insert(AloneBox::default);
    let mut buffer = alone.0.borrow_mut();
    buffer.update(window.geometry().size, BLACK);
    crate::render::solid_element(renderer, &buffer, Point::default(), None, 1.0, scale)
}

impl Pila {
    /// The scene and cursor for a capture: `frame_input` with what rules
    /// block out of captures marked (`mark`).
    pub fn capture_input(&mut self) -> FrameInput {
        let mut input = self.frame_input();
        let elsewhere = self.blocked_off_scene(&input.scene);
        let icon = self.dnd_icon_blocked(&input.scene);
        // `shows_blocked` decides only on bare metal, on the screen's scene
        // (`udev/draw.rs`): checked here against what `mark` finds, in every
        // capture the tests take.
        let shown = cfg!(debug_assertions).then(|| self.shows_blocked(&input.scene));
        let marked = mark(&mut input.scene, elsewhere, icon);
        debug_assert!(
            shown.is_none_or(|shown| shown == marked),
            "shows_blocked says {shown:?}, mark found {marked}: one of them misses a part \
             of the scene"
        );
        if !marked {
            // What captures kept apart while something was blocked.
            self.blur.forget_captures();
            self.overview.forget_capture_thumbnails();
        }
        input
    }

    /// For an X11 override-redirect `window` (a menu, a tooltip), the
    /// `block-out-from` of its app: the managed X11 window of the same
    /// `_NET_WM_PID`, or the one it's transient for (toolkits set either).
    pub(crate) fn x11_app_blocks_out(&self, window: &Window) -> Option<BlockOutFrom> {
        let surface = window.x11_surface()?;
        if !surface.is_override_redirect() {
            return None;
        }
        let (pid, transient_for) = (surface.pid(), surface.is_transient_for());
        self.all_windows()
            .filter(|other| {
                other.x11_surface().is_some_and(|app| {
                    !app.is_override_redirect()
                        && ((pid.is_some() && app.pid() == pid)
                            || transient_for == Some(app.window_id()))
                })
            })
            .any(window_blocked)
            .then_some(BlockOutFrom::Capture)
    }

    /// Whether `scene` slides between workspaces while a window is blocked,
    /// on it or off it, or with pictures that hold one (a ghost's, which
    /// outlasts it): the slide's pictures may show it.
    fn blocked_off_scene(&self, scene: &Scene) -> bool {
        scene
            .slide
            .as_ref()
            .is_some_and(|slide| slide.holds_blocked || self.all_windows().any(window_blocked))
    }

    /// Whether `scene` shows a drag's icon from an app (a client) with a
    /// window blocked out of captures.
    fn dnd_icon_blocked(&self, scene: &Scene) -> bool {
        let Some(client) = scene.dnd_icon.as_ref().and_then(|(icon, _)| icon.client()) else {
            return false;
        };
        self.all_windows()
            .filter(|window| window_blocked(window))
            .any(|window| {
                window
                    .wl_surface()
                    .is_some_and(|surface| surface.client().as_ref() == Some(&client))
            })
    }

    /// Whether the screen's `scene` shows something blocked out of
    /// captures: then a capture can't be a frame shown on the screen.
    pub fn shows_blocked(&self, scene: &Scene) -> bool {
        shows_any(scene) || self.blocked_off_scene(scene) || self.dnd_icon_blocked(scene)
    }
}
