//! What's on screen and under the pointer: `Pila::scene`, front to back,
//! which every backend renders, and `Pila::under`, the hit testing that must
//! agree with it; the modal panels sit above both.

use smithay::{
    desktop::{LayerSurface, Window, WindowSurfaceType},
    input::pointer::CursorImageStatus,
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Logical, Point, Rectangle},
    wayland::{seat::WaylandFocus, shell::wlr_layer::Layer},
};

use crate::{
    animation::SceneGhost,
    decoration::{self, Decoration, TitleBarPart},
    fill::fill_state,
    render::{FrameInput, Scene, SceneLayer, SceneTitleBar, SceneWindow},
    state::Pila,
};

impl Pila {
    /// The client surface under `pos` (with its origin), for pointer focus.
    /// `None` over pila's own decorations. While locked, only lock surfaces.
    pub fn surface_under(
        &self,
        pos: Point<f64, Logical>,
    ) -> Option<(WlSurface, Point<f64, Logical>)> {
        match self.under(pos)? {
            Under::Layer(_, surface, origin)
            | Under::Window(_, Hit::Surface(surface, origin))
            | Under::Lock(surface, origin) => Some((surface, origin)),
            Under::Window(_, Hit::Decoration(_) | Hit::Backdrop) => None,
        }
    }

    /// The modal panel shown, if one is: it takes all input, and nothing
    /// opens over or behind it (each waits, or refuses, while another is).
    pub(crate) fn modal_panel(&self) -> Option<ModalPanel> {
        [
            (self.share_picker_open(), ModalPanel::SharePicker),
            (self.color_pick_open(), ModalPanel::ColorPick),
            (self.app_shortcuts_open(), ModalPanel::AppShortcuts),
            (
                self.capture_permission_open(),
                ModalPanel::CapturePermission,
            ),
            (self.quit_dialog_open(), ModalPanel::QuitDialog),
        ]
        .into_iter()
        .find_map(|(open, panel)| open.then_some(panel))
    }

    /// One of Pila's modal panels is shown (`modal_panel`).
    pub fn modal_panel_open(&self) -> bool {
        self.modal_panel().is_some()
    }

    /// The modal panel shown, as the scene draws it.
    fn scene_modal(&self) -> Option<crate::render::SceneModal> {
        use crate::render::SceneModal;
        match self.modal_panel()? {
            ModalPanel::SharePicker => self.scene_share_picker().map(SceneModal::SharePicker),
            ModalPanel::ColorPick => self.scene_color_pick().map(SceneModal::ColorPick),
            ModalPanel::AppShortcuts => self.scene_app_shortcuts().map(SceneModal::AppShortcuts),
            ModalPanel::CapturePermission => self
                .scene_capture_permission()
                .map(SceneModal::CapturePermission),
            ModalPanel::QuitDialog => self.scene_quit_dialog().map(SceneModal::QuitDialog),
        }
    }

    /// A key pressed while a modal panel is shown, for the one shown: the
    /// shortcuts panel and the quit dialog read the key as the keymap's
    /// latin layout has it, with the modifiers (the shortcuts panel no
    /// modifier alone: they make up the keys it's given), the others the
    /// keysym it types.
    pub(crate) fn modal_panel_key(&mut self, key: crate::input::ModalKey) {
        let crate::input::ModalKey {
            modified,
            raw,
            mods,
        } = key;
        match self.modal_panel() {
            Some(ModalPanel::AppShortcuts) => {
                if let Some(sym) = raw.filter(|sym| !sym.is_modifier_key()) {
                    self.app_shortcuts_key(sym, &mods);
                }
            }
            Some(ModalPanel::ColorPick) => self.color_pick_key(modified, &mods),
            Some(ModalPanel::CapturePermission) => self.capture_permission_key(modified),
            Some(ModalPanel::QuitDialog) => {
                if let Some(sym) = raw {
                    self.quit_dialog_key(sym, &mods);
                }
            }
            Some(ModalPanel::SharePicker) => self.share_picker_key(modified, &mods),
            None => {}
        }
    }

    /// Whether the arrows move something in the modal panel shown, a step
    /// a press (`input::arrow_step`), so they repeat when held: the color
    /// picker's pointer, or the region selected.
    pub(crate) fn panel_arrows_move(&self) -> bool {
        match self.modal_panel() {
            Some(ModalPanel::ColorPick) => true,
            Some(ModalPanel::SharePicker) => self.region_selecting(),
            _ => false,
        }
    }

    /// A press at `location` while a modal panel is shown, for the one
    /// shown.
    pub(crate) fn modal_panel_press(&mut self, location: Point<f64, Logical>) {
        match self.modal_panel() {
            Some(ModalPanel::AppShortcuts) => self.app_shortcuts_press(location),
            Some(ModalPanel::ColorPick) => self.color_pick_press(location),
            Some(ModalPanel::QuitDialog) => self.quit_dialog_press(location),
            Some(ModalPanel::CapturePermission) => self.capture_permission_press(location),
            Some(ModalPanel::SharePicker) => self.share_picker_press(location),
            None => {}
        }
    }

    /// The wheel turned `notches` (down: more) while a modal panel is
    /// shown: the share picker's selection moves; the others take it and
    /// do nothing.
    pub(crate) fn modal_panel_scroll(&mut self, notches: f64) {
        if self.modal_panel() == Some(ModalPanel::SharePicker) {
            self.share_picker_scroll(notches);
        }
    }

    /// A modal panel opens: what of Pila's own is open and would sit under
    /// it goes (the switcher, the cheatsheet, the overview, a window menu),
    /// along with any active grab or pointer constraint so the pointer is
    /// free to use the panel.
    pub(crate) fn close_transient_panels(&mut self) {
        self.end_switch();
        self.hide_shortcuts();
        self.close_overview();
        self.close_window_menu();
        self.dismiss_popup_grab();
        if let Some(pointer) = self.seat.get_pointer().filter(|p| p.is_grabbed()) {
            let time = smithay::backend::input::InputTime::now();
            pointer.unset_grab(self, smithay::utils::SERIAL_COUNTER.next_serial(), time);
        }
        self.release_constraint();
    }

    /// A modal panel closed: a share or a capture permission asked
    /// meanwhile, which waited for it, is asked now (each waits while the
    /// other is shown).
    pub(crate) fn show_waiting_panels(&mut self) {
        self.show_share_picker();
        self.show_capture_permission();
    }

    /// The window and the part of its title bar at `pos`, if that's what's
    /// there (`Pila::under`).
    pub fn title_bar_part_at(&self, pos: Point<f64, Logical>) -> Option<(Window, TitleBarPart)> {
        match self.under(pos) {
            Some(Under::Window(window, Hit::Decoration(Decoration::TitleBar(part)))) => {
                Some((window, part))
            }
            _ => None,
        }
    }

    /// Whether one of Pila's own panels keeps the pointer from what's under
    /// it at `pos`: the switcher and the cheatsheet, in front of everything,
    /// where they are; a modal panel everywhere.
    pub(crate) fn panel_covers(&self, pos: Point<f64, Logical>) -> bool {
        self.modal_panel_open() || self.switcher_view_covers(pos) || self.shortcuts_view_covers(pos)
    }

    /// What's under `pos`, in stacking order: layer surfaces above the
    /// windows, the popups of those below them, the windows, then layer
    /// surfaces below them. While locked,
    /// only the lock surface of the output under it: nothing else can be hit.
    pub fn under(&self, pos: Point<f64, Logical>) -> Option<Under> {
        if self.is_locked() {
            return self
                .lock_surface_under(pos)
                .map(|(surface, origin)| Under::Lock(surface, origin));
        }
        if self.panel_covers(pos) {
            return None;
        }
        let layer = |layers| {
            crate::layers::layer_surface_under(layers, pos)
                .map(|(layer, surface, origin)| Under::Layer(layer, surface, origin))
        };
        // The overview's windows are its own: only panels above it are hit.
        if self.overview_open() {
            return layer(self.upper_layers());
        }
        // The popups of Bottom/Background layers are above windows, as
        // they're drawn (`render::lower_layer_popups`): a bottom panel's menu
        // over a maximized window. Covered `Top` layers and animating layers
        // keep their popups with them.
        let now = self.animation_time();
        let lower_popup = || {
            self.lower_layers().into_iter().find_map(|(layer, loc)| {
                if layer.layer() == Layer::Top || self.layer_effect(&layer, loc, now).is_some() {
                    return None;
                }
                let (surface, origin) =
                    layer.surface_under(pos - loc.to_f64(), WindowSurfaceType::POPUP)?;
                Some(Under::Layer(layer, surface, (origin + loc).to_f64()))
            })
        };
        layer(self.upper_layers())
            .or_else(lower_popup)
            .or_else(|| {
                self.window_under(pos)
                    .map(|(window, hit)| Under::Window(window, hit))
            })
            .or_else(|| layer(self.lower_layers()))
    }

    /// The topmost window under `pos` and what part of it was hit. Per window,
    /// front to back as it's drawn: client surfaces (incl. popups), title bar,
    /// resize border, the black around it in fullscreen.
    /// Ignores layer surfaces; use `under` for anything input-related.
    /// Passes over the window an app's drag carries (`toplevel_drag.rs`):
    /// always under the pointer, it's never the drop target.
    fn window_under(&self, pos: Point<f64, Logical>) -> Option<(Window, Hit)> {
        let dragged = self.toplevel_drags.dragged();
        self.space.elements().rev().find_map(|window| {
            if Some(window) == dragged {
                return None;
            }
            let loc = self.space.element_location(window)?;
            let render_loc = loc - window.geometry().loc;
            if let Some((surface, origin)) =
                window.surface_under(pos - render_loc.to_f64(), WindowSurfaceType::ALL)
            {
                let origin = (origin + render_loc).to_f64();
                return Some((window.clone(), Hit::Surface(surface, origin)));
            }
            if let Some(bar) = decoration::title_bar_rect(window, loc) {
                if bar.to_f64().contains(pos) {
                    let part = decoration::title_bar_part(
                        bar,
                        pos,
                        crate::fill::resizable(window),
                        &self.config.button_layout,
                    );
                    return Some((window.clone(), Hit::Decoration(Decoration::TitleBar(part))));
                }
            }
            if let Some(edges) = decoration::border_edges(window, loc, pos) {
                return Some((window.clone(), Hit::Decoration(Decoration::Border(edges))));
            }
            self.fullscreen_backdrop(window)
                .filter(|black| black.to_f64().contains(pos))
                .map(|_| (window.clone(), Hit::Backdrop))
        })
    }

    /// Where the pointer is, in global logical coordinates.
    pub fn pointer_location(&self) -> Point<f64, Logical> {
        self.seat
            .get_pointer()
            .map(|p| p.current_location())
            .unwrap_or_default()
    }

    /// The scene and the cursor, for a frame or a capture (`render::FrameInput`).
    pub fn frame_input(&self) -> FrameInput {
        let pointer = self.pointer_location();
        let magnification = self.cursor_magnification();
        // Only if the backend draws it (nested, while it's magnified).
        let draws_named = self.backend.as_ref().is_some_and(|backend| {
            backend.draws_cursor(&self.cursor_status, magnification.is_some())
        });
        FrameInput {
            scene: self.scene(),
            pointer,
            cursor_surface: crate::cursor::surface_position(&self.cursor_status, pointer),
            named_cursor: match &self.cursor_status {
                CursorImageStatus::Named(icon) if draws_named => Some(*icon),
                _ => None,
            },
            magnification,
        }
    }

    /// Layer surfaces and mapped windows front to back, with what's needed to
    /// draw title bars. Collected up front so a backend can render without
    /// borrowing `self`.
    #[profiling::function]
    pub fn scene(&self) -> Scene {
        if self.is_locked() {
            let lock_surfaces = self
                .space
                .outputs()
                .filter_map(|output| {
                    let surface = self.lock_surface(output)?;
                    let location = self.space.output_geometry(output)?.loc;
                    Some((surface.wl_surface().clone(), location))
                })
                .collect();
            return Scene {
                locked: true,
                lock_surfaces,
                ..Scene::blank(self.config.colors)
            };
        }
        let now = self.animation_time();
        let (mut windows, mut ghosts) = self.scene_windows(now);
        let overview = self.scene_overview();
        if overview.is_some() {
            windows = self.overview_scene_windows(windows, self.focused_window().as_ref());
            // They're of windows where they are on the desktop, full size.
            ghosts.clear();
        }
        let slide = self.scene_slide(now);
        if let Some(slide) = &slide {
            for entry in &mut windows {
                if !slide.carried.contains(&entry.window) {
                    entry.slid = Some(self.window_output(&entry.window));
                }
            }
        }
        // Only upper layer surfaces are blurred behind, their popups too.
        let layers = |layers: Vec<(LayerSurface, Point<i32, Logical>)>, upper: bool| {
            layers
                .into_iter()
                .map(|(layer, location)| SceneLayer {
                    blur: crate::blur::blur_rects(&layer),
                    popup_blur: if upper {
                        crate::blur::layer_popup_blurs(&layer, location)
                    } else {
                        Vec::new()
                    },
                    effect: self.layer_effect(&layer, location, now),
                    opacity: crate::rules::layer_props(&layer).opacity.unwrap_or(1.0) as f32,
                    layer,
                    location,
                    blocked_out: None,
                })
                .collect()
        };
        Scene {
            upper: layers(self.upper_layers(), true),
            layer_ghosts: self.scene_layer_ghosts(now),
            slide,
            snap_preview: self
                .snap_preview
                .map(|rect| (self.snap_preview_buffer.clone(), rect)),
            windows,
            ghosts,
            lower: layers(self.lower_layers(), false),
            dnd_icon: self
                .dnd_icon
                .as_ref()
                .map(|icon| (icon.surface.clone(), icon.location(self.pointer_location()))),
            window_menu: self.window_menu.as_ref().map(|menu| menu.scene()),
            hidden_windows: if self.blur.is_empty() {
                Vec::new()
            } else {
                self.off_space_windows()
                    .filter_map(|window| Some(window.wl_surface()?.into_owned()))
                    .collect()
            },
            corner_radius: self.config.corner_radius,
            rounded_corners: self.config.rounded_corners,
            switcher: self.scene_switcher(),
            shortcuts: self.scene_shortcuts(),
            modal: self.scene_modal(),
            shared_regions: self.shared_regions(),
            capture_lights: self.capture_indicator.lights.clone(),
            ripple: self.scene_ripple(now),
            outline_buffers: self.share_picker.outline_buffers.clone(),
            overview,
            ..Scene::blank(self.config.colors)
        }
    }

    pub(crate) fn scene_windows(
        &self,
        now: std::time::Duration,
    ) -> (Vec<SceneWindow>, Vec<SceneGhost>) {
        let focused = self.focused_window();
        let pointer = self.pointer_location();
        // A window fading out as a ghost isn't drawn itself.
        let windows: Vec<Window> = self
            .space
            .elements()
            .rev()
            .filter(|w| !self.is_ghost(w))
            .cloned()
            .collect();
        // Full hit testing (layers, subsurfaces, popups) is only needed when
        // the pointer lies over some window's title bar.
        let over_title_bar = windows.iter().any(|window| {
            self.space
                .element_location(window)
                .and_then(|loc| decoration::title_bar_rect(window, loc))
                .is_some_and(|bar| bar.to_f64().contains(pointer))
        });
        let hovered = if over_title_bar {
            self.title_bar_part_at(pointer)
        } else {
            None
        };
        // A button held down is lit only while the pointer is on it.
        let hovered = match &self.input.held_title_button {
            Some(held) => hovered.filter(|hovered| hovered == held),
            None => hovered,
        };
        let ghosts = self.scene_ghosts(&windows, now);
        let windows = windows
            .iter()
            .filter_map(|window| {
                self.scene_window(window, focused.as_ref(), hovered.as_ref(), Some(now))
            })
            .collect();
        (windows, ghosts)
    }

    /// How a mapped `window` is drawn: its title bar (`focused` and
    /// `hovered` decide its look), flash, corners and, given the time,
    /// its animation.
    pub(crate) fn scene_window(
        &self,
        window: &Window,
        focused: Option<&Window>,
        hovered: Option<&(Window, TitleBarPart)>,
        now: Option<std::time::Duration>,
    ) -> Option<SceneWindow> {
        let loc = self.space.element_location(window)?;
        Some(self.scene_window_at(window, loc, focused, hovered, now))
    }

    /// `window`'s shape with its geometry at `loc`, and that of a blur
    /// behind it (`SceneWindow::rounding`, `SceneWindow::backdrop_rounding`).
    pub(crate) fn window_roundings(
        &self,
        window: &Window,
        loc: Point<i32, Logical>,
    ) -> (
        Option<crate::rounded::Rounding>,
        Option<crate::rounded::Rounding>,
    ) {
        let bar_rect = decoration::title_bar_rect(window, loc);
        let fills_output = self.fills_output(window);
        // Past its geometry a client draws what a shadow would be (GTK), and
        // its own corners with it: the global radius leaves it to them, or
        // Pila's rounded cut and the client's shadow make a double corner.
        // A rule's radius still rounds it.
        let draws_own_shadow = draws_own_shadow(window);
        let rule_radius = crate::rules::with_window_props(window, |props| props.corner_radius);
        let shape = |radius, corners| {
            crate::rounded::Rounding::new(
                Rectangle::new(loc, window.geometry().size),
                bar_rect,
                radius,
                corners,
                fills_output,
            )
        };
        let corners = self.config.rounded_corners;
        let radius = rule_radius.unwrap_or(self.config.corner_radius);
        let rounding = shape(
            if draws_own_shadow && rule_radius.is_none() {
                0
            } else {
                radius
            },
            corners,
        );
        // A blur behind it still has rounded corners: the app leaves its own
        // corners clear, and a square backdrop would show there; all four of
        // them, as such an app (libadwaita's) rounds its bottom ones too.
        let backdrop_rounding = shape(
            radius,
            if draws_own_shadow {
                crate::rounded::Corners::All
            } else {
                corners
            },
        );
        (rounding, backdrop_rounding)
    }

    /// `scene_window` for a window whose geometry is at `loc`, on the
    /// `Space` or not (a minimized one the overview shows).
    pub(crate) fn scene_window_at(
        &self,
        window: &Window,
        loc: Point<i32, Logical>,
        focused: Option<&Window>,
        hovered: Option<&(Window, TitleBarPart)>,
        now: Option<std::time::Duration>,
    ) -> SceneWindow {
        let bar_rect = decoration::title_bar_rect(window, loc);
        let (_, fullscreen) = fill_state(window);
        let fills_output = self.fills_output(window);
        let draws_own_shadow = draws_own_shadow(window);
        let (alpha, shadow_rule) = crate::rules::with_window_props(window, |props| {
            (props.opacity.unwrap_or(1.0) as f32, props.shadow)
        });
        let (rounding, backdrop_rounding) = self.window_roundings(window, loc);
        let hover = hovered.filter(|(w, _)| w == window).map(|(_, part)| *part);
        let title_bar = bar_rect.map(|rect| SceneTitleBar {
            rect,
            focused: focused == Some(window),
            hover,
            pressed: self
                .input
                .held_title_button
                .as_ref()
                .is_some_and(|(w, part)| w == window && hover == Some(*part)),
            colors: self.config.colors,
            buttons: self.config.button_layout,
            icon: (self.config.button_layout.has_icon())
                .then(|| self.window_icon(window))
                .flatten(),
        });
        let render_location = loc - window.geometry().loc;
        let frame = bar_rect.map_or(Rectangle::new(loc, window.geometry().size), |bar| {
            bar.merge(Rectangle::new(loc, window.geometry().size))
        });
        let opaque = alpha >= 1.0 && crate::blur::is_opaque(window);
        let config = &self.config.shadow;
        let wanted = shadow_rule.unwrap_or(config.enabled && !draws_own_shadow);
        let shadow = (wanted
            && config.size > 0
            && !fills_output
            && !crate::workspaces::is_override_redirect(window))
        .then(|| crate::rounded::Shadow {
            frame,
            radii: rounding.map_or([0.0; 4], |r| r.corners.radii(r.radius)),
            size: config.size,
            offset: config.offset.into(),
            color: if focused == Some(window) {
                config.color
            } else {
                config.inactive_color
            },
        });
        SceneWindow {
            window: window.clone(),
            render_location,
            blur: if opaque {
                Vec::new()
            } else {
                crate::blur::window_blur_rects(window, render_location, frame)
            },
            popup_blur: crate::blur::window_popup_blurs(window, render_location),
            opaque,
            title_bar,
            flash: crate::bell::flash(window, loc),
            // Where it is on screen only: not a preview of it elsewhere.
            black: (self.space.element_location(window) == Some(loc))
                .then(|| self.fullscreen_black(window))
                .flatten(),
            rounding,
            backdrop_rounding,
            shadow,
            alpha,
            effect: now.and_then(|now| self.window_effect(window, now)),
            slid: None,
            bounds: self.window_visual_rect(window).unwrap_or(frame),
            tearing: fullscreen
                && self.config.tearing
                && window
                    .wl_surface()
                    .is_some_and(|surface| crate::tearing::wants_async(&surface)),
            blocked_out: None,
        }
    }
}

/// Pila's modal panels (`Pila::modal_panel`): one is shown at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ModalPanel {
    SharePicker,
    ColorPick,
    AppShortcuts,
    CapturePermission,
    QuitDialog,
}

/// What's under a point: a layer surface (with the surface hit and its origin
/// in global coordinates), or a window and the part of it that was hit; while
/// locked, only a lock surface.
pub enum Under {
    Layer(LayerSurface, WlSurface, Point<f64, Logical>),
    Window(Window, Hit),
    /// While locked, the (sub)surface of a lock surface, and nothing else.
    Lock(WlSurface, Point<f64, Logical>),
}

impl Under {
    /// The layer it's on, for a layer surface.
    pub fn layer(&self) -> Option<Layer> {
        match self {
            Under::Layer(layer, ..) => Some(layer.layer()),
            Under::Window(..) | Under::Lock(..) => None,
        }
    }
}

/// What part of a window is under a point: a client surface (with its origin
/// in global coordinates), or a part that pila draws or handles itself.
pub enum Hit {
    Surface(WlSurface, Point<f64, Logical>),
    Decoration(Decoration),
    /// The black around a fullscreen window smaller than its output
    /// (`Pila::fullscreen_backdrop`): a click there is the window's, and
    /// reaches nothing below it.
    Backdrop,
}

/// Whether a client draws past `window`'s geometry what a shadow would be
/// (GTK), and its own corners with it.
fn draws_own_shadow(window: &Window) -> bool {
    !window.geometry().contains_rect(window.bbox())
}
