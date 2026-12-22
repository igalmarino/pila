//! The overview's hot corner (`[overview] hot-corner`): the pointer pushed
//! into a corner of the screen (`hot-corner-position`; an output's corner
//! pixel with no output beyond it either way) opens or closes the overview,
//! once until it leaves the corner.
//!
//! Two settings make it harder to hit by accident: `hot-corner-pressure`,
//! how far relative motion must push the pointer past the corner (the part
//! clamping to the outputs drops, `Pila::hot_corner`'s `pushed`; absolute
//! input never pushes), and `hot-corner-delay`, how long the pointer must
//! stay there, counted from reaching the corner (`Visit::since`), not from
//! the push: a push slower than the delay fires as soon as it's far enough.
//! Once pushed far enough, a delay still to run is a timer
//! (`Visit::timer`), removed when the pointer leaves, and ending in
//! nothing if it's gone from the corner by other means. Nothing happens
//! with a button held or a grab running, over a fullscreen window, while
//! locked, or while picking a color or a region.
//!
//! When it opens or closes the overview, a ring of the accent color grows
//! from the corner and fades (`Ripple`, `[animations] hot-corner`), drawn on
//! the screen alone (`render::screen_elements`), above everything but the
//! pointer, by a pixel shader (`ripple_element`). Only the corner's output
//! redraws while it runs; locking drops it.

use std::time::{Duration, Instant};

use smithay::{
    backend::renderer::{
        element::Kind,
        gles::{
            element::PixelShaderElement, GlesPixelProgram, GlesRenderer, Uniform, UniformName,
            UniformType,
        },
    },
    output::Output,
    reexports::calloop::{
        timer::{TimeoutAction, Timer},
        RegistrationToken,
    },
    utils::{Logical, Point, Rectangle},
};

use crate::{
    animation::Animation,
    config::{AnimationKind, OverviewAction},
    render::PilaRenderElement,
    Pila,
};

/// How far the ripple's ring grows from the corner, in logical pixels.
const RIPPLE_RADIUS: f64 = 96.0;
/// Half the ring's width, in logical pixels.
const RIPPLE_HALF_WIDTH: f64 = 2.0;

/// The pointer's visit to the hot corner, and the ripple it left.
#[derive(Default)]
pub struct HotCorner {
    visit: Option<Visit>,
    ripple: Option<Ripple>,
}

/// The ring growing from the corner after the hot corner fired.
struct Ripple {
    output: Output,
    /// The corner it grows from (`Corner::outward`).
    outward: (f64, f64),
    /// 0 to 1 over `[animations] hot-corner`.
    progress: Animation,
}

/// The ripple as a frame draws it.
#[derive(Debug, Clone)]
pub struct SceneRipple {
    pub output: String,
    /// The square it's drawn in, at the corner, global.
    pub area: Rectangle<i32, Logical>,
    /// The corner, from `area`'s origin.
    pub center: (f32, f32),
    pub radius: f32,
    pub alpha: f32,
}

/// The ring: `center`, `radius` and `half_width` in logical pixels from
/// the element's origin (`v_coords` runs 0..1 over it, `size` is its
/// logical size). A soft glow inside, brighter toward the ring.
const RIPPLE_FRAG: &str = "
precision highp float;
uniform float alpha;
uniform vec2 size;
varying vec2 v_coords;
#if defined(DEBUG_FLAGS)
uniform float tint;
#endif
uniform vec4 color;
uniform vec2 center;
uniform float radius;
uniform float half_width;

void main() {
    float d = distance(v_coords * size, center);
    float ring = 1.0 - smoothstep(half_width * 0.5, half_width + 1.0, abs(d - radius));
    float glow = 0.3 * smoothstep(radius * 0.3, radius, d) * step(d, radius);
    vec4 c = color * max(ring, glow) * alpha;
#if defined(DEBUG_FLAGS)
    if (tint == 1.0)
        c = vec4(0.0, 0.2, 0.0, 0.2) + c * 0.8;
#endif
    gl_FragColor = c;
}
";

/// The ripple's shader (`render::compiled_once`); `None` if it failed to
/// compile (then there's no ripple).
pub fn ripple_shader(renderer: &mut GlesRenderer) -> Option<GlesPixelProgram> {
    #[derive(Clone)]
    struct RippleShader(GlesPixelProgram);
    crate::render::compiled_once(renderer, |renderer| {
        renderer
            .compile_custom_pixel_shader(
                RIPPLE_FRAG,
                &[
                    UniformName::new("color", UniformType::_4f),
                    UniformName::new("center", UniformType::_2f),
                    UniformName::new("radius", UniformType::_1f),
                    UniformName::new("half_width", UniformType::_1f),
                ],
            )
            .map_err(|err| tracing::warn!(?err, "hot corner ripple: shader compilation failed"))
            .ok()
            .map(RippleShader)
    })
    .map(|shader| shader.0)
}

/// `ripple` in `color`, on the output at `origin`.
pub fn ripple_element(
    renderer: &mut GlesRenderer,
    ripple: &SceneRipple,
    color: [f32; 4],
    origin: Point<i32, Logical>,
) -> Option<PilaRenderElement> {
    let shader = ripple_shader(renderer)?;
    let area = Rectangle::new(ripple.area.loc - origin, ripple.area.size);
    Some(PilaRenderElement::PixelShader(PixelShaderElement::new(
        shader,
        area,
        None,
        ripple.alpha,
        vec![
            Uniform::new("color", color),
            Uniform::new("center", [ripple.center.0, ripple.center.1]),
            Uniform::new("radius", ripple.radius),
            Uniform::new("half_width", RIPPLE_HALF_WIDTH as f32),
        ],
        Kind::Unspecified,
    )))
}

struct Visit {
    output: Output,
    /// When the pointer got there.
    since: Instant,
    /// How far it has been pushed past the corner since.
    pushed: f64,
    /// It acted (or was refused): nothing more until it leaves.
    done: bool,
    /// The delay still to run once pushed far enough.
    timer: Option<RegistrationToken>,
}

impl Pila {
    /// The pointer moved to `location`, `pushed` past it by relative
    /// motion clamped to the outputs: in the hot corner, pushed far enough
    /// and there long enough, it opens or closes the overview.
    pub(crate) fn hot_corner(
        &mut self,
        location: Point<f64, Logical>,
        pushed: Point<f64, Logical>,
    ) {
        let config = self.config.overview;
        let corner = config
            .hot_corner
            .then(|| self.hot_corner_output(location))
            .flatten();
        let Some(output) = corner else {
            self.leave_hot_corner();
            return;
        };
        if self
            .overview
            .hot_corner
            .visit
            .as_ref()
            .is_some_and(|visit| visit.output != output)
        {
            self.leave_hot_corner();
        }
        let visit = self.overview.hot_corner.visit.get_or_insert_with(|| Visit {
            output,
            since: Instant::now(),
            pushed: 0.0,
            done: false,
            timer: None,
        });
        if visit.done {
            return;
        }
        let (out_x, out_y) = config.hot_corner_position.outward();
        visit.pushed += (pushed.x * out_x).max(0.0) + (pushed.y * out_y).max(0.0);
        if visit.pushed < f64::from(config.hot_corner_pressure) {
            return;
        }
        let delay = Duration::from_millis(config.hot_corner_delay.into());
        let left = delay.saturating_sub(visit.since.elapsed());
        if left.is_zero() {
            self.hot_corner_act();
            return;
        }
        if visit.timer.is_some() {
            return;
        }
        visit.timer = self
            .loop_handle
            .insert_source(Timer::from_duration(left), |_, _, state| {
                if let Some(visit) = state.overview.hot_corner.visit.as_mut() {
                    visit.timer = None;
                }
                // Moved out by other than motion (a warp, its output gone),
                // which doesn't end the visit (`hot_corner`): it ends now.
                let here = state.hot_corner_output(state.pointer_location());
                let visit = state.overview.hot_corner.visit.as_ref();
                if !visit.is_some_and(|visit| here.as_ref() == Some(&visit.output)) {
                    state.leave_hot_corner();
                    return TimeoutAction::Drop;
                }
                state.hot_corner_act();
                TimeoutAction::Drop
            })
            .map_err(|err| tracing::warn!(err = %err.error, "can't time the hot corner"))
            .ok();
    }

    /// The pointer isn't in the hot corner (any more).
    fn leave_hot_corner(&mut self) {
        let Some(visit) = self.overview.hot_corner.visit.take() else {
            return;
        };
        if let Some(token) = visit.timer {
            self.loop_handle.remove(token);
        }
    }

    /// The output whose corner `location` is in, if it's a corner of the
    /// whole layout.
    fn hot_corner_output(&self, location: Point<f64, Logical>) -> Option<Output> {
        let (out_x, out_y) = self.config.overview.hot_corner_position.outward();
        let beyond = |x: f64, y: f64| {
            self.space
                .outputs()
                .filter_map(|o| self.space.output_geometry(o))
                .any(|g| g.to_f64().contains(Point::from((x, y))))
        };
        self.space.outputs().find_map(|output| {
            let geo = self.space.output_geometry(output)?.to_f64();
            // The corner pixel, and just past each edge that meets there.
            let x = if out_x < 0.0 {
                geo.loc.x
            } else {
                geo.loc.x + geo.size.w - 1.0
            };
            let y = if out_y < 0.0 {
                geo.loc.y
            } else {
                geo.loc.y + geo.size.h - 1.0
            };
            let inside =
                location.x >= x && location.y >= y && location.x < x + 1.0 && location.y < y + 1.0;
            let edge_x = if out_x < 0.0 {
                geo.loc.x - 0.5
            } else {
                geo.loc.x + geo.size.w + 0.5
            };
            let edge_y = if out_y < 0.0 {
                geo.loc.y - 0.5
            } else {
                geo.loc.y + geo.size.h + 0.5
            };
            let edge = !beyond(edge_x, location.y) && !beyond(location.x, edge_y);
            (inside && edge).then(|| output.clone())
        })
    }

    /// Pushed far enough and long enough: open or close the overview,
    /// unless something refuses it now. Either way, once per visit.
    fn hot_corner_act(&mut self) {
        // A press Pila took too (a window held in the overview), which grabs
        // no pointer.
        let held = !self.input.suppressed_buttons.is_empty()
            || self.seat.get_pointer().is_some_and(|p| p.is_grabbed());
        let Some(visit) = self.overview.hot_corner.visit.as_mut() else {
            return;
        };
        if std::mem::replace(&mut visit.done, true) {
            return;
        }
        let output = visit.output.clone();
        if held
            || !self.config.overview.hot_corner
            || self.is_locked()
            || self.color_pick_open()
            || self.region_selecting()
            || (!self.overview_open() && self.fullscreen_on_top(&output).is_some())
        {
            return;
        }
        tracing::debug!(output = output.name(), "hot corner");
        let was_open = self.overview_open();
        self.overview_action(OverviewAction::Toggle);
        if self.overview_open() != was_open {
            self.start_ripple(output);
        }
    }

    /// The hot corner of `output` opened or closed the overview: a ripple
    /// there, unless `[animations] hot-corner` is off.
    fn start_ripple(&mut self, output: Output) {
        let Some(duration) = self.animation_duration(AnimationKind::HotCorner) else {
            return;
        };
        let progress = Animation::new(self.animation_time(), duration, 0.0, 1.0);
        self.queue_redraw_output(&output);
        self.overview.hot_corner.ripple = Some(Ripple {
            output,
            outward: self.config.overview.hot_corner_position.outward(),
            progress,
        });
    }

    /// The ripple as frames draw it at `now`.
    pub(crate) fn scene_ripple(&self, now: Duration) -> Option<SceneRipple> {
        let ripple = self.overview.hot_corner.ripple.as_ref()?;
        let geo = self.space.output_geometry(&ripple.output)?;
        let side = ((RIPPLE_RADIUS + RIPPLE_HALF_WIDTH + 1.0).ceil() as i32)
            .min(geo.size.w)
            .min(geo.size.h);
        let (out_x, out_y) = ripple.outward;
        let x = if out_x < 0.0 { 0 } else { geo.size.w - side };
        let y = if out_y < 0.0 { 0 } else { geo.size.h - side };
        let corner = |out: f64| if out < 0.0 { 0.0 } else { side as f32 };
        let t = ripple.progress.value(now);
        Some(SceneRipple {
            output: ripple.output.name(),
            area: Rectangle::new(geo.loc + Point::from((x, y)), (side, side).into()),
            center: (corner(out_x), corner(out_y)),
            radius: (RIPPLE_RADIUS * (0.1 + 0.9 * t)) as f32,
            alpha: (1.0 - t * t) as f32,
        })
    }

    /// Whether the ripple is still growing at `now`.
    pub(crate) fn rippling(&self, now: Duration) -> bool {
        let ripple = self.overview.hot_corner.ripple.as_ref();
        ripple.is_some_and(|ripple| !ripple.progress.done(now))
    }

    /// Whether there's a ripple, its time up or not (`Pila::animations_held`).
    pub(crate) fn ripple_held(&self) -> bool {
        self.overview.hot_corner.ripple.is_some()
    }

    /// After a frame: the output the ripple is on, for its next frame (or
    /// the last, without it: one done at `now` goes).
    pub(crate) fn step_ripple(&mut self, now: Duration) -> Option<Output> {
        let hot_corner = &mut self.overview.hot_corner;
        let output = hot_corner.ripple.as_ref()?.output.clone();
        if hot_corner
            .ripple
            .as_ref()
            .is_some_and(|r| r.progress.done(now))
        {
            hot_corner.ripple = None;
        }
        Some(output)
    }

    /// Stop the ripple (the session locked).
    pub(crate) fn drop_ripple(&mut self) {
        self.overview.hot_corner.ripple = None;
    }

    /// `output` is gone: so is a ripple on it, which no frame would end.
    pub(crate) fn drop_ripple_on(&mut self, output: &Output) {
        let hot_corner = &mut self.overview.hot_corner;
        if hot_corner
            .ripple
            .as_ref()
            .is_some_and(|r| r.output == *output)
        {
            hot_corner.ripple = None;
        }
    }
}
