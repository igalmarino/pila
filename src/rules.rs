//! Window rules and layer rules: `[[window-rule]]` and `[[layer-rule]]` in
//! the config. A rule matches windows by app id (xdg `app_id`, or the class
//! of an X11 window's WM_CLASS), title and tag (xdg-toplevel-tag; an X11
//! window has none, like a Wayland one that sets none: its tag is empty), or
//! layer surfaces by namespace,
//! with `*` standing for any run of characters; every matcher a rule gives
//! must match, and a rule without matchers matches everything. Matching
//! rules apply in order, the last one winning field by field.
//!
//! What they set is resolved when a window or layer surface appears and
//! kept in its user data (`WindowRuleProps`, `LayerRuleProps`), so nothing
//! is matched per frame; a config reload resolves it again for everything
//! already there (`Pila::refresh_rule_props`), and a window's title or app
//! id changing does for that window (`rules_maybe_changed`). What applies only
//! when a window opens (size, position, workspace, fill, on top) stays.

use std::cell::RefCell;

use serde::Deserialize;
use smithay::{
    desktop::{LayerSurface, Window},
    output::Output,
    wayland::{compositor::with_states, xdg_toplevel_tag::XdgToplevelTagSurfaceData},
};
use tracing::debug;

use crate::{config::AnimationKind, edid::Monitor, Pila};

/// Whether `text` matches `pattern`, where `*` stands for any run of
/// characters (possibly none) and everything else for itself.
pub fn wildcard_match(pattern: &str, text: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = text.strip_prefix(first) else {
        return false;
    };
    let parts: Vec<&str> = parts.collect();
    let Some((last, middle)) = parts.split_last() else {
        // No `*`: the whole text.
        return rest.is_empty();
    };
    for part in middle {
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }
    rest.len() >= last.len() && rest.ends_with(last)
}

/// A rule's matcher: `None` matches anything.
fn matches(pattern: &Option<String>, text: &str) -> bool {
    pattern.as_ref().is_none_or(|p| wildcard_match(p, text))
}

/// `animations = false`, or per animation: `{ open = false, ... }`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
enum AnimationsFile {
    All(bool),
    Each(WindowAnimations),
}

/// `[[window-rule]]` as written.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct WindowRuleFile {
    app_id: Option<String>,
    title: Option<String>,
    tag: Option<String>,
    animations: Option<AnimationsFile>,
    open_on_workspace: Option<usize>,
    open_on_output: Option<String>,
    open_focused: Option<bool>,
    open_maximized: Option<bool>,
    open_fullscreen: Option<bool>,
    // The old names (`config::RENAMED`).
    #[serde(alias = "size")]
    open_size: Option<[i32; 2]>,
    #[serde(alias = "position")]
    open_position: Option<[i32; 2]>,
    title_bar: Option<bool>,
    corner_radius: Option<u32>,
    opacity: Option<f64>,
    blur: Option<bool>,
    popup_blur: Option<bool>,
    popup_corner_radius: Option<u32>,
    shadow: Option<bool>,
    #[serde(alias = "always-on-top")]
    open_always_on_top: Option<bool>,
    #[serde(alias = "all-workspaces")]
    open_on_all_workspaces: Option<bool>,
    block_out_from: Option<BlockOutFrom>,
}

/// What a window or layer surface is drawn as a black box in
/// (`block-out-from`): screen captures of every kind (`Pila::capture_input`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BlockOutFrom {
    Capture,
}

/// The range of `opacity`: never fully transparent.
const OPACITIES: std::ops::RangeInclusive<f64> = 0.1..=1.0;

/// The largest `open-size` a rule may give (logical pixels).
const MAX_RULE_SIZE: i32 = 16384;

/// A window's animations as rules set them (`None`: not set, they play).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowAnimations {
    pub open: Option<bool>,
    pub close: Option<bool>,
    pub minimize: Option<bool>,
    pub maximize: Option<bool>,
}

impl WindowAnimations {
    fn merge(&mut self, other: &WindowAnimations) {
        self.open = other.open.or(self.open);
        self.close = other.close.or(self.close);
        self.minimize = other.minimize.or(self.minimize);
        self.maximize = other.maximize.or(self.maximize);
    }
}

/// What the matching window rules set, merged (`None`: not set).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WindowProps {
    pub animations: WindowAnimations,
    /// The workspace it opens on (from 0).
    pub open_on_workspace: Option<usize>,
    /// The output it opens on, named as an `[[output]]` section is
    /// (`Pila::output_named`); the pointer's if that one isn't there.
    pub open_on_output: Option<String>,
    /// `false`: it opens without the keyboard focus, which stays where it was.
    pub open_focused: Option<bool>,
    pub open_maximized: Option<bool>,
    pub open_fullscreen: Option<bool>,
    /// Its size when it opens (logical; the client may adjust it).
    pub open_size: Option<(i32, i32)>,
    /// Where its top-left (title bar included) goes when it opens,
    /// relative to the usable area of the output it opens on.
    pub open_position: Option<(i32, i32)>,
    /// `false`: pila draws no title bar (the client doesn't either).
    pub title_bar: Option<bool>,
    /// Instead of `corner-radius`.
    pub corner_radius: Option<u32>,
    /// Of everything it draws, title bar included.
    pub opacity: Option<f64>,
    /// `true`: blur behind all of it; `false`: never; unset: where the
    /// client asks (ext-background-effect).
    pub blur: Option<bool>,
    /// Of its popups (menus): `true`: blur behind each one's geometry, in the
    /// shape its input region gives (`blur::window_popup_blurs`); `false`:
    /// never; unset: where the client asks, unless `blur = false`.
    pub popup_blur: Option<bool>,
    /// The corners of a blur behind its popups (`popup-blur = true`), for
    /// an app that gives no shape (unset: square).
    pub popup_corner_radius: Option<u32>,
    /// `true`: pila draws one, even if the client draws its own; `false`:
    /// never; unset: `[shadow]`, for a window that doesn't draw its own.
    pub shadow: Option<bool>,
    /// When it opens: above the others, or on all workspaces (`stacking.rs`).
    pub open_always_on_top: Option<bool>,
    pub open_on_all_workspaces: Option<bool>,
    /// Black in captures, as it and its popups are.
    pub block_out_from: Option<BlockOutFrom>,
    /// Where its app asked it to open, in global coordinates (an X11
    /// window's USPosition or PPosition: `map_window_request`): never from a
    /// rule, whose `open-position` wins over it.
    pub app_position: Option<smithay::utils::Point<i32, smithay::utils::Logical>>,
}

impl WindowProps {
    fn merge(&mut self, other: &WindowProps) {
        self.animations.merge(&other.animations);
        self.open_on_workspace = other.open_on_workspace.or(self.open_on_workspace);
        self.open_on_output = other.open_on_output.clone().or(self.open_on_output.take());
        self.open_focused = other.open_focused.or(self.open_focused);
        self.open_maximized = other.open_maximized.or(self.open_maximized);
        self.open_fullscreen = other.open_fullscreen.or(self.open_fullscreen);
        self.open_size = other.open_size.or(self.open_size);
        self.open_position = other.open_position.or(self.open_position);
        self.title_bar = other.title_bar.or(self.title_bar);
        self.corner_radius = other.corner_radius.or(self.corner_radius);
        self.opacity = other.opacity.or(self.opacity);
        self.blur = other.blur.or(self.blur);
        self.popup_blur = other.popup_blur.or(self.popup_blur);
        self.popup_corner_radius = other.popup_corner_radius.or(self.popup_corner_radius);
        self.shadow = other.shadow.or(self.shadow);
        self.open_always_on_top = other.open_always_on_top.or(self.open_always_on_top);
        self.open_on_all_workspaces = other.open_on_all_workspaces.or(self.open_on_all_workspaces);
        self.block_out_from = other.block_out_from.or(self.block_out_from);
    }

    /// Whether `kind` plays for this window.
    pub fn animates(&self, kind: AnimationKind) -> bool {
        let a = &self.animations;
        match kind {
            AnimationKind::WindowOpen => a.open,
            AnimationKind::WindowClose => a.close,
            AnimationKind::Minimize => a.minimize,
            AnimationKind::Maximize => a.maximize,
            AnimationKind::Layer
            | AnimationKind::Workspace
            | AnimationKind::Overview
            | AnimationKind::HotCorner => None,
        }
        .unwrap_or(true)
    }
}

/// What the matching layer rules set, merged (`None`: not set).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LayerProps {
    /// `false`: it neither fades in nor out.
    pub animations: Option<bool>,
    /// Its surfaces' (its popups' too) opacity; unset, as the app draws it.
    /// Not its blur's, nor a black box in its place in captures.
    pub opacity: Option<f64>,
    /// `true`: blur behind all of it; `false`: never; unset: where the
    /// client asks (ext-background-effect).
    pub blur: Option<bool>,
    /// Black in captures.
    pub block_out_from: Option<BlockOutFrom>,
}

impl LayerProps {
    fn merge(&mut self, other: &LayerProps) {
        self.animations = other.animations.or(self.animations);
        self.opacity = other.opacity.or(self.opacity);
        self.blur = other.blur.or(self.blur);
        self.block_out_from = other.block_out_from.or(self.block_out_from);
    }
}

/// A validated `[[window-rule]]`.
#[derive(Debug, Clone, PartialEq)]
pub struct WindowRule {
    app_id: Option<String>,
    title: Option<String>,
    tag: Option<String>,
    props: WindowProps,
}

/// A `[[layer-rule]]` (`validate` checks it).
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct LayerRule {
    namespace: Option<String>,
    animations: Option<bool>,
    opacity: Option<f64>,
    blur: Option<bool>,
    block_out_from: Option<BlockOutFrom>,
}

impl LayerRule {
    /// The rule, or what's wrong with it (`index` counts from 1, for the
    /// message).
    pub fn validate(self, index: usize) -> Result<LayerRule, String> {
        if let Some(opacity) = self.opacity {
            if !OPACITIES.contains(&opacity) {
                return Err(format!(
                    "layer-rule {index}: opacity = {opacity}: must be {} to {}",
                    OPACITIES.start(),
                    OPACITIES.end()
                ));
            }
        }
        Ok(self)
    }
}

impl WindowRuleFile {
    /// The rule, or what's wrong with it (`index` counts from 1, for the
    /// message; `workspaces`: how many there are).
    pub fn validate(self, index: usize, workspaces: usize) -> Result<WindowRule, String> {
        let open_on_workspace = match self.open_on_workspace {
            None => None,
            Some(n @ 1..) if n <= workspaces => Some(n - 1),
            Some(n) => {
                return Err(format!(
                    "window-rule {index}: open-on-workspace = {n}: workspaces are 1 to {workspaces}"
                ))
            }
        };
        if self
            .open_on_output
            .as_ref()
            .is_some_and(|name| name.trim().is_empty())
        {
            return Err(format!(
                "window-rule {index}: open-on-output is empty: give an output's name (\"eDP-1\") or its monitor's (\"Make Model\")"
            ));
        }
        if let Some(opacity) = self.opacity {
            if !OPACITIES.contains(&opacity) {
                return Err(format!(
                    "window-rule {index}: opacity = {opacity}: must be {} to {}",
                    OPACITIES.start(),
                    OPACITIES.end()
                ));
            }
        }
        for (key, radius) in [
            ("corner-radius", self.corner_radius),
            ("popup-corner-radius", self.popup_corner_radius),
        ] {
            if let Some(radius) = radius.filter(|r| *r > crate::config::MAX_CORNER_RADIUS) {
                return Err(format!(
                    "window-rule {index}: {key} = {radius}: must be 0 to {}",
                    crate::config::MAX_CORNER_RADIUS
                ));
            }
        }
        if let Some([w, h]) = self.open_size {
            if !(1..=MAX_RULE_SIZE).contains(&w) || !(1..=MAX_RULE_SIZE).contains(&h) {
                return Err(format!(
                    "window-rule {index}: open-size = [{w}, {h}]: each must be 1 to {MAX_RULE_SIZE}"
                ));
            }
        }
        // As far as an output may be placed (`[[output]] position`).
        if let Some([x, y]) = self.open_position {
            let max = crate::config::MAX_OUTPUT_POSITION;
            if !(-max..=max).contains(&x) || !(-max..=max).contains(&y) {
                return Err(format!(
                    "window-rule {index}: open-position = [{x}, {y}]: each must be -{max} to {max}"
                ));
            }
        }
        let animations = match self.animations {
            None => WindowAnimations::default(),
            Some(AnimationsFile::All(on)) => WindowAnimations {
                open: Some(on),
                close: Some(on),
                minimize: Some(on),
                maximize: Some(on),
            },
            Some(AnimationsFile::Each(each)) => each,
        };
        Ok(WindowRule {
            app_id: self.app_id,
            title: self.title,
            tag: self.tag,
            props: WindowProps {
                animations,
                open_on_workspace,
                open_on_output: self.open_on_output,
                open_focused: self.open_focused,
                open_maximized: self.open_maximized,
                open_fullscreen: self.open_fullscreen,
                open_size: self.open_size.map(|[w, h]| (w, h)),
                open_position: self.open_position.map(|[x, y]| (x, y)),
                title_bar: self.title_bar,
                corner_radius: self.corner_radius,
                opacity: self.opacity,
                blur: self.blur,
                popup_blur: self.popup_blur,
                popup_corner_radius: self.popup_corner_radius,
                shadow: self.shadow,
                open_always_on_top: self.open_always_on_top,
                open_on_all_workspaces: self.open_on_all_workspaces,
                block_out_from: self.block_out_from,
                app_position: None,
            },
        })
    }
}

/// What `rules` set for a window with this app id, title and tag.
pub fn resolve_window(rules: &[WindowRule], app_id: &str, title: &str, tag: &str) -> WindowProps {
    let mut props = WindowProps::default();
    for rule in rules {
        if matches(&rule.app_id, app_id) && matches(&rule.title, title) && matches(&rule.tag, tag) {
            props.merge(&rule.props);
        }
    }
    props
}

/// What `rules` set for a layer surface with this namespace.
pub fn resolve_layer(rules: &[LayerRule], namespace: &str) -> LayerProps {
    let mut props = LayerProps::default();
    for rule in rules {
        if matches(&rule.namespace, namespace) {
            props.merge(&LayerProps {
                animations: rule.animations,
                opacity: rule.opacity,
                blur: rule.blur,
                block_out_from: rule.block_out_from,
            });
        }
    }
    props
}

/// A window's resolved rules, in its user data.
#[derive(Default)]
struct WindowRuleProps(RefCell<WindowProps>);

/// A layer surface's resolved rules, in its user data.
#[derive(Default)]
struct LayerRuleProps(RefCell<LayerProps>);

/// What the rules set for `window`, as last resolved (nothing before).
pub fn window_props(window: &Window) -> WindowProps {
    with_window_props(window, WindowProps::clone)
}

/// `f` of what the rules set for `window`, without copying it (for what's
/// asked often, e.g. per frame or pointer motion).
pub fn with_window_props<R>(window: &Window, f: impl FnOnce(&WindowProps) -> R) -> R {
    match window.user_data().get::<WindowRuleProps>() {
        Some(props) => f(&props.0.borrow()),
        None => f(&WindowProps::default()),
    }
}

/// What the rules set for `layer`, as last resolved (nothing before).
pub fn layer_props(layer: &LayerSurface) -> LayerProps {
    layer
        .user_data()
        .get::<LayerRuleProps>()
        .map(|p| *p.0.borrow())
        .unwrap_or_default()
}

/// The tag `window` set with xdg-toplevel-tag, or an empty one.
pub fn window_tag(window: &Window) -> String {
    window
        .toplevel()
        .and_then(|toplevel| {
            with_states(toplevel.wl_surface(), |states| {
                states
                    .data_map
                    .get::<XdgToplevelTagSurfaceData>()
                    .and_then(|data| data.tag())
            })
        })
        .map(|tag| tag.to_string())
        .unwrap_or_default()
}

impl Pila {
    /// Match `window` against the window rules again and keep the result.
    pub fn resolve_window_rules(&self, window: &Window) -> WindowProps {
        let (title, app_id) = crate::foreign_toplevel::title_and_app_id(window);
        let tag = window_tag(window);
        let mut props = resolve_window(&self.config.window_rules, &app_id, &title, &tag);
        // An X11 menu or tooltip, often of no class of its own, is blocked
        // out of captures with its app (`block_out.rs`).
        if props.block_out_from.is_none() {
            props.block_out_from = self.x11_app_blocks_out(window);
        }
        debug!(target: "pila::rules", app_id, title, tag, ?props, "window rules");
        let stored = window.user_data().get_or_insert(WindowRuleProps::default);
        *stored.0.borrow_mut() = props.clone();
        props
    }

    /// A new xdg toplevel is about to get its first configure: give it the
    /// size and fill state its rules ask for, so it draws that way from its
    /// first buffer. (A window placed on another workspace or at a position
    /// is handled when it's mapped, `place_new_window`.)
    pub fn apply_initial_rules(&mut self, window: &Window) {
        let props = self.resolve_window_rules(window);
        self.apply_title_bar_rule(window);
        let app_id = crate::foreign_toplevel::app_id(window);
        if let (Some((w, h)), Some(toplevel)) = (props.open_size, window.toplevel()) {
            debug!(target: "pila::rules", app_id, w, h, "initial size");
            toplevel.with_pending_state(|state| state.size = Some((w, h).into()));
        }
        let _ = self.apply_open_fill(window, &props);
    }

    /// Maximize or fullscreen a window opening, if its rules say so (on top
    /// of what the client asked for). Returns whether it's filled, and so
    /// placed.
    pub fn apply_open_fill(&mut self, window: &Window, props: &WindowProps) -> bool {
        let (maximized, fullscreen) = crate::fill::fill_state(window);
        let wanted = (
            maximized || props.open_maximized == Some(true),
            fullscreen || props.open_fullscreen == Some(true),
        );
        if wanted == (false, false) {
            return false;
        }
        if wanted != (maximized, fullscreen) {
            let app_id = crate::foreign_toplevel::app_id(window);
            debug!(
                target: "pila::rules",
                app_id,
                maximized = wanted.0,
                fullscreen = wanted.1,
                "opens filled"
            );
        }
        // Asked for by the client before its initial commit, the size was
        // worked out then, maybe before it asked for server-side decorations
        // (a title bar): again, now that it's all known.
        self.set_fill_state(window, wanted.0, wanted.1);
        true
    }

    /// The output called `name` the way an `[[output]]` section names one
    /// (`Config::output`): its monitor's make, model and serial, else make
    /// and model, else its connector (`eDP-1`). Only one that's on: a window
    /// isn't opened on a screen nobody sees.
    pub fn output_named(&self, name: &str) -> Option<Output> {
        let on: Vec<&Output> = self
            .space
            .outputs()
            .filter(|output| {
                self.backend.as_ref().and_then(|b| b.output_power(output)) != Some(false)
            })
            .collect();
        let by_monitor = |matches: fn(&Monitor, &str) -> bool| {
            on.iter().find(|output| {
                self.outputs
                    .monitors
                    .get(&output.name())
                    .is_some_and(|monitor| matches(monitor, name))
            })
        };
        by_monitor(Monitor::is_exactly)
            .or_else(|| by_monitor(Monitor::is_model))
            .or_else(|| on.iter().find(|output| output.name() == name))
            .map(|output| (*output).clone())
    }

    /// The output a window not placed yet will open on, when it's not the
    /// pointer's: the one its rules name (`open-on-output`, if that one is
    /// there and on), else the one its session restores it to.
    pub fn opening_output(&self, window: &Window) -> Option<Output> {
        self.rule_output(window)
            .or_else(|| self.session_output(window))
    }

    /// The output `open-on-output` names for `window`, if it's there and on.
    pub fn rule_output(&self, window: &Window) -> Option<Output> {
        let name = with_window_props(window, |props| props.open_on_output.clone())?;
        let output = self.output_named(&name);
        if output.is_none() {
            let app_id = crate::foreign_toplevel::app_id(window);
            debug!(target: "pila::rules", app_id, name, "open-on-output: no such output on, the pointer's instead");
        }
        output
    }

    /// Match `layer` against the layer rules again and keep the result.
    pub fn resolve_layer_rules(&self, layer: &LayerSurface) -> LayerProps {
        let props = resolve_layer(&self.config.layer_rules, layer.namespace());
        debug!(target: "pila::rules", namespace = layer.namespace(), ?props, "layer rules");
        let stored = layer.user_data().get_or_insert(LayerRuleProps::default);
        *stored.0.borrow_mut() = props;
        props
    }

    /// A window's title or app id changed: resolve its rules again (a rule
    /// may match its new title), and lay it out again if they changed.
    pub fn rules_maybe_changed(&mut self, window: &Window) {
        let before = window
            .user_data()
            .get::<WindowRuleProps>()
            .map(|stored| stored.0.borrow().clone());
        // Measured before resolving: a rule hiding the title bar drops it
        // from `window_visual_rect`, and the bar may have sat on another
        // output.
        let before_rect = self.window_visual_rect(window);
        let after = self.resolve_window_rules(window);
        if before.as_ref() == Some(&after) {
            return;
        }
        if let Some(rect) = before_rect {
            self.queue_redraw_rect(rect);
        }
        if before
            .as_ref()
            .is_some_and(|before| before.title_bar != after.title_bar)
        {
            self.apply_title_bar_rule(window);
            // A title bar shown or hidden changes where filled windows go.
            self.refit_to_usable_area();
        }
        // Open X11 menus and tooltips (override-redirect) inherit
        // `block-out-from` from their app's managed window
        // (`x11_app_blocks_out`): resolve them again if that changed.
        if window
            .x11_surface()
            .is_some_and(|surface| !surface.is_override_redirect())
            && before.as_ref().map(|b| b.block_out_from) != Some(after.block_out_from)
        {
            let popups: Vec<Window> = self
                .all_windows()
                .filter(|other| {
                    other
                        .x11_surface()
                        .is_some_and(|surface| surface.is_override_redirect())
                })
                .cloned()
                .collect();
            for popup in popups {
                let popup_before = popup
                    .user_data()
                    .get::<WindowRuleProps>()
                    .map(|stored| stored.0.borrow().clone());
                let popup_after = self.resolve_window_rules(&popup);
                if popup_before.as_ref() != Some(&popup_after) {
                    self.queue_redraw_window(&popup);
                }
            }
        }
        self.queue_redraw_window(window);
    }

    /// The config changed: resolve the rules again for every window and
    /// layer surface there is (what applies only when they open stays).
    pub fn refresh_rule_props(&mut self) {
        // X11 override-redirect windows last: they take `block-out-from`
        // from their app's window (`Pila::x11_app_blocks_out`).
        let mut windows: Vec<Window> = self
            .space
            .elements()
            .chain(self.windows.unmapped.iter())
            .chain(self.off_space_windows())
            .cloned()
            .collect();
        windows.sort_by_key(|window| {
            window
                .x11_surface()
                .is_some_and(|surface| surface.is_override_redirect())
        });
        for window in &windows {
            self.resolve_window_rules(window);
            self.apply_title_bar_rule(window);
        }
        let layers: Vec<LayerSurface> = self
            .space
            .outputs()
            .flat_map(|output| {
                smithay::desktop::layer_map_for_output(output)
                    .layers()
                    .cloned()
                    .collect::<Vec<_>>()
            })
            .collect();
        for layer in &layers {
            self.resolve_layer_rules(layer);
        }
        // A title bar shown or hidden changes where filled windows go.
        self.refit_to_usable_area();
        self.queue_redraw();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window_rules(toml_text: &str) -> Vec<WindowRule> {
        #[derive(Deserialize)]
        struct File {
            #[serde(rename = "window-rule")]
            rules: Vec<WindowRuleFile>,
        }
        let file: File = toml::from_str(toml_text).unwrap();
        file.rules
            .into_iter()
            .enumerate()
            .map(|(i, r)| r.validate(i + 1, 4).unwrap())
            .collect()
    }

    #[test]
    fn wildcards_match_runs_of_anything() {
        assert!(wildcard_match("shell-*", "shell-panel"));
        assert!(wildcard_match("shell-*", "shell-"));
        assert!(!wildcard_match("shell-*", "shell"));
        assert!(wildcard_match("*", ""));
        assert!(wildcard_match("launcher", "launcher"));
        assert!(!wildcard_match("launcher", "launcher2"));
        assert!(wildcard_match("*-panel", "shell-panel"));
        assert!(wildcard_match("a*b*c", "a-x-b-y-c"));
        assert!(!wildcard_match("a*b*c", "a-x-c"));
        assert!(!wildcard_match("ab*ba", "aba"));
    }

    #[test]
    fn every_matcher_must_match() {
        let rules = window_rules(
            r#"
            [[window-rule]]
            app-id = "firefox"
            title = "*Picture-in-Picture*"
            animations = false
            "#,
        );
        assert!(!resolve_window(&rules, "firefox", "Picture-in-Picture", "")
            .animates(AnimationKind::WindowOpen));
        assert!(resolve_window(&rules, "firefox", "Mozilla Firefox", "")
            .animates(AnimationKind::WindowOpen));
        assert!(resolve_window(&rules, "chromium", "Picture-in-Picture", "")
            .animates(AnimationKind::WindowOpen));
    }

    #[test]
    fn later_rules_win_field_by_field() {
        let rules = window_rules(
            r#"
            [[window-rule]]
            animations = false

            [[window-rule]]
            app-id = "foot"
            animations = { close = true }
            "#,
        );
        // A rule without matchers applies to every window.
        let other = resolve_window(&rules, "kitty", "", "");
        assert!(!other.animates(AnimationKind::WindowOpen));
        assert!(!other.animates(AnimationKind::WindowClose));
        let foot = resolve_window(&rules, "foot", "", "");
        assert!(!foot.animates(AnimationKind::WindowOpen));
        assert!(foot.animates(AnimationKind::WindowClose));
        assert!(!foot.animates(AnimationKind::Minimize));
        // No rules: everything plays.
        assert!(resolve_window(&[], "foot", "", "").animates(AnimationKind::Minimize));
    }

    #[test]
    fn open_properties_merge_and_are_checked() {
        let rules = window_rules(
            r#"
            [[window-rule]]
            app-id = "mpv"
            open-on-workspace = 3
            open-on-output = "eDP-1"
            open-size = [800, 450]
            open-position = [20, 30]

            [[window-rule]]
            app-id = "mpv"
            title = "*fullscreen*"
            open-fullscreen = true
            open-focused = false
            open-size = [1280, 720]
            "#,
        );
        let mpv = resolve_window(&rules, "mpv", "film", "");
        assert_eq!(mpv.open_on_workspace, Some(2));
        assert_eq!(mpv.open_size, Some((800, 450)));
        assert_eq!(mpv.open_position, Some((20, 30)));
        assert_eq!(mpv.open_fullscreen, None);
        assert_eq!(mpv.open_on_output.as_deref(), Some("eDP-1"));
        assert_eq!(mpv.open_focused, None);
        let full = resolve_window(&rules, "mpv", "fullscreen film", "");
        assert_eq!(full.open_size, Some((1280, 720)));
        assert_eq!(full.open_fullscreen, Some(true));
        assert_eq!(full.open_on_workspace, Some(2));
        assert_eq!(full.open_on_output.as_deref(), Some("eDP-1"));
        assert_eq!(full.open_focused, Some(false));

        let invalid = |text: &str| {
            #[derive(Deserialize)]
            struct File {
                #[serde(rename = "window-rule")]
                rules: Vec<WindowRuleFile>,
            }
            let file: File = toml::from_str(text).unwrap();
            file.rules
                .into_iter()
                .next()
                .unwrap()
                .validate(1, 4)
                .unwrap_err()
        };
        assert!(invalid("[[window-rule]]\nopen-on-workspace = 5").contains("1 to 4"));
        assert!(invalid("[[window-rule]]\nopen-on-workspace = 0").contains("1 to 4"));
        assert!(invalid("[[window-rule]]\nopen-size = [0, 300]").contains("open-size"));
        // As far as an output may be placed.
        assert!(
            invalid("[[window-rule]]\nopen-position = [0, 2147483647]").contains("open-position")
        );
        assert!(invalid("[[window-rule]]\nopen-position = [-1000001, 0]").contains("open-position"));
        assert!(invalid("[[window-rule]]\nopen-on-output = \" \"").contains("open-on-output"));
        assert!(invalid("[[window-rule]]\nopacity = 0").contains("opacity"));
        assert!(invalid("[[window-rule]]\nopacity = 1.5").contains("opacity"));
        let invalid_layer = |toml_text: &str| {
            #[derive(Deserialize)]
            struct File {
                #[serde(rename = "layer-rule")]
                rules: Vec<LayerRule>,
            }
            let file: File = toml::from_str(toml_text).unwrap();
            let mut rules = file.rules.into_iter();
            rules.next().unwrap().validate(1).unwrap_err()
        };
        assert!(invalid_layer("[[layer-rule]]\nopacity = 0").contains("layer-rule 1: opacity"));
        assert!(invalid_layer("[[layer-rule]]\nopacity = 1.5").contains("opacity"));
        assert!(invalid("[[window-rule]]\ncorner-radius = 100").contains("corner-radius"));
        assert!(invalid("[[window-rule]]\npopup-corner-radius = 100")
            .contains("popup-corner-radius = 100"));
    }

    #[test]
    fn layer_rules_match_namespaces() {
        let rules = [
            LayerRule {
                namespace: Some("shell-*".into()),
                animations: Some(false),
                opacity: Some(0.9),
                ..LayerRule::default()
            },
            LayerRule {
                namespace: Some("shell-bar-*".into()),
                blur: Some(true),
                opacity: Some(0.5),
                ..LayerRule::default()
            },
        ];
        let bar = resolve_layer(&rules, "shell-bar-main");
        assert_eq!(bar.animations, Some(false));
        assert_eq!(bar.blur, Some(true));
        // The later rule wins.
        assert_eq!(bar.opacity, Some(0.5));
        let panel = resolve_layer(&rules, "shell-panel");
        assert_eq!(panel.blur, None);
        assert_eq!(panel.opacity, Some(0.9));
        assert_eq!(resolve_layer(&rules, "launcher"), LayerProps::default());
    }

    #[test]
    fn bad_animation_keys_are_refused() {
        #[derive(Deserialize)]
        struct File {
            #[serde(rename = "window-rule")]
            _rules: Vec<WindowRuleFile>,
        }
        assert!(toml::from_str::<File>("[[window-rule]]\nanimations = { opne = false }").is_err());
        assert!(toml::from_str::<File>("[[window-rule]]\napp_id = \"x\"").is_err());
    }
}
