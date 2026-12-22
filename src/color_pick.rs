//! The color picker the desktop portal's `PickColor` asks for (`portal.rs`,
//! the Screenshot interface: GTK's color chooser, GIMP, Inkscape): the
//! pointer becomes a crosshair, a panel at the top of the output under it
//! says what to do, and a click answers with the color of the pixel under
//! it, as the screen shows it; Escape answers cancelled. From the keyboard,
//! the arrows move the pointer and Enter (or Space) picks under it. Modal while it's
//! on: every key and press is its (`input.rs`), `Pila::under` hits nothing,
//! so no app gets the click. Locking cancels it; one at a time.
//!
//! The pixel is the output's scene drawn into a 1x1 texture with the
//! pointer at its origin and read back (`Captures::read_back`, finished by
//! `when_copied`): one pixel's worth of copying. Its panel is drawn as
//! Pila's other panels (`panel.rs`), its text on a thread.

use crate::i18n::tr;
use crate::render::Canvas;
use std::{cell::RefCell, rc::Rc};

use smithay::{
    backend::{allocator::Fourcc, renderer::gles::GlesRenderer},
    input::{keyboard::Keysym, pointer::CursorIcon, pointer::CursorImageStatus},
    utils::{Logical, Point, Rectangle, Size},
};
use tracing::{info, warn};

use crate::{
    capture::{Source, Write},
    config::Colors,
    panel::{self, ContentImage, FrameBuffers, Item, TextKey},
    portal::{Refused, Reply},
    render::{self, PilaRenderElement},
    scale::output_scale,
    Pila,
};

/// The panel's width (a `panel::banner`).
const WIDTH: i32 = 360;

/// A color, each channel from 0 to 1, as the portal answers it.
pub type Color = [f64; 3];

/// The color picker while it's on (`Pila::color_pick`).
#[derive(Default)]
pub struct ColorPick {
    reply: Option<Reply<Result<Color, Refused>>>,
    /// The output its panel was drawn on, redrawn when it goes.
    drawn: Option<String>,
    /// The content being drawn on a thread.
    pending: Option<TextKey>,
    buffers: Rc<RefCell<Buffers>>,
}

#[derive(Default)]
struct Buffers {
    frame: FrameBuffers,
    text: Option<ContentImage>,
}

/// What `Pila::scene` gives the renderer of its panel.
#[derive(Clone)]
pub struct ScenePick {
    pub output: String,
    pub rect: Rectangle<i32, Logical>,
    pub rounding: panel::Shape,
    buffers: Rc<RefCell<Buffers>>,
}

/// The panel's line.
fn line() -> &'static str {
    tr("Click, or move with the arrows and press Enter, to pick a color")
}

/// The panel's width: `WIDTH`, or what its line needs.
fn width() -> i32 {
    panel::banner_width(line(), WIDTH)
}

/// The panel's line, on one `width` wide.
fn items(colors: &Colors, width: i32) -> Vec<Item> {
    vec![panel::banner(line().into(), width, colors)]
}

impl Pila {
    /// The portal asks for a color: the picker is on until a click or
    /// Escape. Refused while locked or while another question is asked.
    pub(crate) fn start_color_pick(&mut self, reply: Reply<Result<Color, Refused>>) {
        if self.is_locked() || self.modal_panel_open() {
            return reply.send(Err(Refused::Cancelled));
        }
        if crate::text::unavailable() {
            info!("no fonts: the color picker isn't shown");
            return reply.send(Err(Refused::Cancelled));
        }
        self.close_transient_panels();
        info!("portal: picking a color");
        self.color_pick.reply = Some(reply);
        self.color_pick.pending = None;
        *self.color_pick.buffers.borrow_mut() = Buffers::default();
        // Shown though it was hidden (typing, at rest): it's what picks.
        self.cursor_pointer_input();
        self.set_cursor(CursorImageStatus::Named(CursorIcon::Crosshair));
        self.redraw_color_pick();
        self.draw_color_pick_text();
    }

    pub fn color_pick_open(&self) -> bool {
        self.color_pick.reply.is_some()
    }

    /// Whether the app that asked gave up (`portal::Request::GivenUp`).
    pub(crate) fn color_pick_given_up(&self) -> bool {
        self.color_pick
            .reply
            .as_ref()
            .is_some_and(|reply| reply.given_up())
    }

    /// End it: its panel goes, the pointer is the default again (the app
    /// under it sets its own as it re-enters).
    fn end_color_pick(&mut self) -> Option<Reply<Result<Color, Refused>>> {
        let reply = self.color_pick.reply.take()?;
        self.color_pick.pending = None;
        *self.color_pick.buffers.borrow_mut() = Buffers::default();
        self.set_cursor(CursorImageStatus::default_named());
        self.redraw_color_pick();
        Some(reply)
    }

    /// Escape, or the screen locked: answered cancelled.
    pub fn cancel_color_pick(&mut self) {
        if let Some(reply) = self.end_color_pick() {
            info!("portal: color picking cancelled");
            reply.send(Err(Refused::Cancelled));
            // A share or capture permission asked meanwhile waited for it.
            self.show_waiting_panels();
        }
    }

    /// A key while it's on (it takes them all): Escape cancels, Enter (or
    /// Space) picks the color under the pointer, and the arrows move it
    /// (`input::arrow_step`).
    pub fn color_pick_key(&mut self, sym: Keysym, mods: &smithay::input::keyboard::ModifiersState) {
        match sym {
            Keysym::Escape => self.cancel_color_pick(),
            Keysym::Return | Keysym::KP_Enter | Keysym::space => {
                self.color_pick_press(self.pointer_location())
            }
            sym => {
                if let Some(step) = crate::input::arrow_step(sym, mods) {
                    self.nudge_pointer(step.to_f64());
                }
            }
        }
    }

    /// A press at `location` while it's on (it takes them all): the color
    /// there is the answer.
    pub fn color_pick_press(&mut self, location: Point<f64, Logical>) {
        let Some(reply) = self.end_color_pick() else {
            return;
        };
        self.pick_color_at(location, reply);
        // A share or capture permission asked meanwhile waited for it, and
        // shows once the pixel is read: its panel dims the screen.
        self.show_waiting_panels();
    }

    /// Read the color at `location` for `reply`.
    fn pick_color_at(
        &mut self,
        location: Point<f64, Logical>,
        reply: Reply<Result<Color, Refused>>,
    ) {
        let Some(output) = self.output_at(location) else {
            return reply.send(Err(Refused::Cancelled));
        };
        let Some(geo) = self.space.output_geometry(&output) else {
            return reply.send(Err(Refused::Cancelled));
        };
        let scale = output_scale(&output);
        // The logical pixel under the pointer, whole: at a scale above 1
        // it's several of the output's, one of them under the pointer.
        let origin = location.to_i32_floor();
        let side = scale.x.max(scale.y).ceil().max(1.0) as i32;
        let within = (location - origin.to_f64()).to_physical(scale);
        let at = |v: f64| (v as i32).clamp(0, side - 1) as usize;
        let first = (at(within.y) * side as usize + at(within.x)) * 4;
        let input = self.capture_input();
        let clear = render::clear_color(&input.scene);
        let Pila {
            backend,
            blur,
            capture,
            ..
        } = self;
        let Some(backend) = backend.as_mut() else {
            return reply.send(Err(Refused::Failed));
        };
        let Some(mut renderer) = backend.renderer() else {
            return reply.send(Err(Refused::Failed));
        };
        let renderer: &mut GlesRenderer = &mut renderer;
        let elements: Vec<PilaRenderElement> = render::output_elements(
            renderer,
            blur,
            &input.scene,
            &output.name(),
            geo,
            Canvas { origin, scale },
        );
        let pixels = Rc::new(RefCell::new(vec![0u8; (side * side * 4) as usize]));
        let read = pixels.clone();
        let copied = capture.read_back(
            renderer,
            Size::from((side, side)),
            scale,
            Source::Elements {
                elements: &elements,
                clear,
                transform: smithay::utils::Transform::Normal,
            },
            Fourcc::Abgr8888,
            // A few pixels: on the event loop.
            Write::OnLoop(Box::new(move |pixels| {
                pixels.write_into(&mut read.borrow_mut()[..], 0, side as usize * 4)
            })),
        );
        self.when_copied_or(
            copied,
            || true,
            move |_, result| {
                if let Err(err) = result {
                    warn!(%err, "portal: can't read the color");
                    return reply.send(Err(Refused::Failed));
                }
                let color = [0, 1, 2].map(|c| f64::from(pixels.borrow()[first + c]) / 255.0);
                info!(?color, "portal: color picked");
                reply.send(Ok(color));
            },
        );
    }

    /// Its panel for `Pila::scene`, while it's on: at the top of the output
    /// under the pointer.
    pub(crate) fn scene_color_pick(&self) -> Option<ScenePick> {
        self.color_pick.reply.as_ref()?;
        let output = self.output_at(self.pointer_location())?;
        let area = self.space.output_geometry(&output)?;
        let rect = panel::banner_rect(area, width());
        Some(ScenePick {
            output: output.name(),
            rect,
            rounding: panel::rounding(&self.config),
            buffers: self.color_pick.buffers.clone(),
        })
    }

    /// Redraw the output its panel was on and the one it's on now (it
    /// follows the pointer from one to another).
    pub(crate) fn redraw_color_pick(&mut self) {
        let now = self.scene_color_pick().map(|view| view.output);
        for name in [self.color_pick.drawn.take(), now.clone()]
            .into_iter()
            .flatten()
        {
            self.queue_redraw_named_output(&name);
        }
        self.color_pick.drawn = now;
    }

    /// The pointer moved while it's on: its panel follows it to another
    /// output.
    pub(crate) fn color_pick_moved(&mut self) {
        if !self.color_pick_open() {
            return;
        }
        let now = self.scene_color_pick().map(|view| view.output);
        if now != self.color_pick.drawn {
            self.redraw_color_pick();
            self.draw_color_pick_text();
        }
    }

    /// Draw its panel's text on a thread, if what it says (its palette, its
    /// output's scale) changed.
    pub(crate) fn draw_color_pick_text(&mut self) {
        let Some(view) = self.scene_color_pick() else {
            return;
        };
        let key = self.panel_text_key(
            &view.output,
            items(&self.config.colors, view.rect.size.w),
            (view.rect.size.w, panel::BANNER_HEIGHT),
        );
        self.draw_panel_text(
            key,
            view.buffers.borrow().text.as_ref(),
            "pila-color-pick",
            |state| &mut state.color_pick.pending,
            Self::draw_color_pick_text,
            |state, text| {
                state.color_pick.buffers.borrow_mut().text = Some(text);
                state.redraw_color_pick();
            },
        );
    }

    /// For the state dump: whether it's on, and its panel.
    pub fn color_pick_json(&self) -> serde_json::Value {
        match self.scene_color_pick() {
            None => serde_json::json!({ "open": false }),
            Some(view) => {
                serde_json::json!({
                    "open": true,
                    "output": view.output,
                    "rect": crate::introspect::rect(view.rect),
                    "text": view.buffers.borrow().text.is_some(),
                })
            }
        }
    }
}

/// Its panel's elements, front to back, relative to `origin`: drawn once
/// its text is there.
pub fn elements(
    renderer: &mut GlesRenderer,
    view: &ScenePick,
    colors: &Colors,
    canvas: Canvas,
) -> Vec<PilaRenderElement> {
    let mut buffers = view.buffers.borrow_mut();
    let buffers = &mut *buffers;
    let Some(text) = buffers.text.as_mut() else {
        return Vec::new();
    };
    panel::body(
        renderer,
        text,
        [],
        &mut buffers.frame,
        (view.rect, view.rounding),
        colors,
        canvas,
    )
}
