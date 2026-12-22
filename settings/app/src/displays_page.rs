//! The Displays page: each monitor connected, as Pila tells of them
//! (`monitors.rs`), with its `[[output]]`
//! section, and their arrangement to drag. A change that could leave a
//! screen dark (on or off, mode, scale, rotation) goes back by itself unless
//! kept within `KEEP_FOR`.

use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
    time::Duration,
};

use adw::prelude::*;
use gtk::{glib, pango};
use pila_settings_model::outputs::{self, Head, Monitor, Rect};
use toml_edit::Value;

use crate::{
    i18n::{tr, tr_with},
    monitors::{self, heads, seen, Seen},
    rebuilt::{Rebuilt, Shown},
    rows::{self, combo_row},
    store::Store,
};

/// How long a change that may leave a screen dark waits to be kept.
const KEEP_FOR: u32 = 15;

/// What makes the page's rows: each monitor, its modes and whether it
/// can do adaptive sync. The page is built again only when it changes (a
/// monitor plugged in), not when Pila applies a setting.
type Shape = Option<Result<Vec<(Monitor, Vec<outputs::Mode>, bool)>, String>>;

/// Places written, by connector.
type Places = Vec<(String, (i32, i32))>;

fn shape(seen: &Seen) -> Shape {
    seen.as_ref().map(|seen| {
        seen.as_ref()
            .map(|heads| {
                heads
                    .iter()
                    .map(|h| {
                        (
                            h.monitor.clone(),
                            h.modes.clone(),
                            h.adaptive_sync.is_some(),
                        )
                    })
                    .collect()
            })
            .map_err(Clone::clone)
    })
}

/// The changes to take back if they aren't kept.
#[derive(Default)]
struct Pending {
    dialog: Option<adw::AlertDialog>,
    /// Each key's value before the first change: in the order changed.
    undo: Vec<(Monitor, String, Option<Value>)>,
    left: u32,
}

struct View {
    /// Kept alive by the watch's listener as long as the page is open.
    shown: Shown,
    store: Rc<Store>,
    shape: RefCell<Shape>,
    arrangement: RefCell<Option<gtk::DrawingArea>>,
    /// A monitor being dragged: its index among the ones on, and how far.
    drag: Cell<Option<(usize, f64, f64)>>,
    /// Places written and not yet applied by Pila: drawn meanwhile.
    placed: RefCell<Option<Places>>,
    pending: RefCell<Pending>,
}

pub fn page(store: &Rc<Store>) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::new();
    let view = Rc::new(View {
        shown: Shown::new(&page),
        store: store.clone(),
        shape: RefCell::new(None),
        arrangement: RefCell::new(None),
        drag: Cell::new(None),
        placed: RefCell::new(None),
        pending: RefCell::new(Pending::default()),
    });
    view.fill();
    monitors::listen(move || {
        if view.shown.page().is_none() {
            return false;
        }
        view.update();
        true
    });
    page
}

/// A key of `monitor`'s section, as shown.
fn value(store: &Store, monitor: &Monitor, key: &str) -> Option<Value> {
    store.read(|config| {
        let (section, _) = outputs::section(config, monitor);
        section
            .and_then(|s| s.get(key))
            .and_then(|i| i.as_value())
            .cloned()
    })
}

/// `head`'s size in the layout as its section sets it.
fn set_size(store: &Store, head: &Head) -> (i32, i32) {
    let get = |key| value(store, &head.monitor, key);
    let mode = get("mode");
    let transform = get("transform");
    head.logical_size(
        head.pick(mode.as_ref().and_then(Value::as_str)),
        rows::number(get("scale").as_ref()).unwrap_or(1.0),
        transform
            .as_ref()
            .and_then(Value::as_str)
            .unwrap_or("normal"),
    )
}

/// A place as `position` is written.
fn position((x, y): (i32, i32)) -> Value {
    Value::Array(
        [Value::from(i64::from(x)), Value::from(i64::from(y))]
            .into_iter()
            .collect(),
    )
}

impl View {
    /// After a change Pila told of: the rows again if the monitors aren't
    /// the same, else the arrangement as it is now.
    fn update(self: &Rc<Self>) {
        let now = shape(&seen());
        if *self.shape.borrow() != now {
            self.fill();
            return;
        }
        self.placed.replace(None);
        if let Some(area) = self.arrangement.borrow().as_ref() {
            area.queue_draw();
        }
    }
}

impl Rebuilt for View {
    fn shown(&self) -> &Shown {
        &self.shown
    }

    fn groups(self: &Rc<Self>) -> Vec<adw::PreferencesGroup> {
        self.arrangement.replace(None);
        let seen = seen();
        self.shape.replace(shape(&seen));
        match seen {
            None => vec![message(&tr("Looking for the monitors…"), None)],
            Some(Err(err)) => vec![message(
                &tr("Pila doesn't tell this app about the monitors"),
                Some(&err),
            )],
            Some(Ok(heads)) => {
                let mut groups = Vec::new();
                if heads.len() > 1 {
                    groups.push(self.arrangement_group());
                }
                for head in &heads {
                    groups.push(self.monitor_group(head));
                }
                groups
            }
        }
    }
}

impl View {
    /// Change `key` of `head`'s section; `risky`: one that could leave a
    /// screen dark, to keep or take back.
    fn change(self: &Rc<Self>, monitor: &Monitor, key: &str, value: Option<Value>, risky: bool) {
        let old = self::value(&self.store, monitor, key);
        let unchanged = match (&old, &value) {
            (Some(old), Some(value)) => rows::same(old, value),
            (None, None) => true,
            _ => false,
        };
        if unchanged {
            return;
        }
        self.store.set_output(monitor, key, value);
        if risky {
            self.ask_to_keep(monitor, key, old);
        }
    }

    /// `change`, of a key that may change the monitor's size: those placed
    /// beside it stay so. (Ones with no place written are placed by Pila.)
    fn change_size(self: &Rc<Self>, head: &Head, key: &str, value: Option<Value>) {
        let mut rects = self.rects();
        let index = rects
            .iter()
            .position(|(h, _)| h.monitor == head.monitor)
            .filter(|_| {
                rects
                    .iter()
                    .any(|(h, _)| self::value(&self.store, &h.monitor, "position").is_some())
            });
        // As set before: Pila may not have applied it yet.
        let old = set_size(&self.store, head);
        self.change(&head.monitor, key, value, true);
        let (Some(index), new) = (index, set_size(&self.store, head)) else {
            return;
        };
        if new == old {
            return;
        }
        (rects[index].1.w, rects[index].1.h) = old;
        let all: Vec<Rect> = rects.iter().map(|(_, rect)| *rect).collect();
        let mut placed = Vec::new();
        for ((head, rect), place) in rects.iter().zip(outputs::resized(&all, index, new)) {
            if place != (rect.x, rect.y) {
                self.change(&head.monitor, "position", Some(position(place)), true);
            }
            placed.push((head.monitor.connector.clone(), place));
        }
        self.placed.replace(Some(placed));
    }

    fn ask_to_keep(self: &Rc<Self>, monitor: &Monitor, key: &str, old: Option<Value>) {
        let mut pending = self.pending.borrow_mut();
        if !pending
            .undo
            .iter()
            .any(|(m, k, _)| m == monitor && k == key)
        {
            pending.undo.push((monitor.clone(), key.to_string(), old));
        }
        pending.left = KEEP_FOR;
        if let Some(dialog) = &pending.dialog {
            dialog.set_body(&left_text(KEEP_FOR));
            return;
        }
        let dialog = adw::AlertDialog::new(
            Some(&tr("Keep these display settings?")),
            Some(&left_text(KEEP_FOR)),
        );
        dialog.add_responses(&[("back", &tr("Go back")), ("keep", &tr("Keep"))]);
        dialog.set_response_appearance("keep", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("keep"));
        dialog.set_close_response("back");
        let weak = Rc::downgrade(self);
        dialog.connect_response(None, move |_, response| {
            if let Some(view) = weak.upgrade() {
                view.answered(response == "keep");
            }
        });
        pending.dialog = Some(dialog.clone());
        drop(pending);
        dialog.present(self.shown.page().as_ref());
        let weak: Weak<View> = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            loop {
                glib::timeout_future(Duration::from_secs(1)).await;
                let Some(view) = weak.upgrade() else {
                    return;
                };
                let mut pending = view.pending.borrow_mut();
                // This question's countdown alone: one answered within the
                // second, and asked again, has a countdown of its own.
                if pending.dialog.as_ref() != Some(&dialog) {
                    return;
                }
                pending.left = pending.left.saturating_sub(1);
                let left = pending.left;
                drop(pending);
                if left == 0 {
                    // Its response, "back", takes them back.
                    dialog.close();
                    return;
                }
                dialog.set_body(&left_text(left));
            }
        });
    }

    fn answered(self: &Rc<Self>, keep: bool) {
        let pending = std::mem::take(&mut *self.pending.borrow_mut());
        if keep {
            return;
        }
        for (monitor, key, old) in pending.undo.into_iter().rev() {
            self.store.set_output(&monitor, &key, old);
        }
        self.refill();
    }

    fn monitor_group(self: &Rc<Self>, head: &Head) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::new();
        let title = if head.description.is_empty() {
            head.monitor.connector.clone()
        } else {
            head.description.clone()
        };
        group.set_title(&glib::markup_escape_text(&title));
        let monitor = &head.monitor;
        let get = |key: &str| value(&self.store, monitor, key);
        let on = get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);

        let enabled = adw::SwitchRow::new();
        enabled.set_title(&tr("On"));
        enabled.set_active(on);
        {
            let (view, monitor) = (self.clone(), monitor.clone());
            enabled.connect_active_notify(move |row| {
                let value = (!row.is_active()).then(|| Value::from(false));
                view.change(&monitor, "enabled", value, true);
                view.refill();
            });
        }
        group.add(&enabled);

        let mode = get("mode").and_then(|v| v.as_str().map(str::to_string));
        for row in self.mode_rows(head, mode.as_deref()) {
            row.set_sensitive(on);
            group.add(&row);
        }

        let scale = get("scale")
            .and_then(|v| v.as_float().or(v.as_integer().map(|i| i as f64)))
            .unwrap_or(1.0);
        let mut scales = vec![1.0, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0];
        if !scales.iter().any(|s| (s - scale).abs() < 1e-6) {
            scales.push(scale);
            scales.sort_by(f64::total_cmp);
        }
        let labels: Vec<String> = scales
            .iter()
            .map(|s| format!("{}%", (s * 100.0).round()))
            .collect();
        let row = combo_row(&labels.iter().map(String::as_str).collect::<Vec<_>>());
        row.set_title(&tr("Scale"));
        row.set_subtitle(&tr("Bigger text and windows on a sharp screen"));
        row.set_sensitive(on);
        if let Some(i) = scales.iter().position(|s| (s - scale).abs() < 1e-6) {
            row.set_selected(i as u32);
        }
        {
            let (view, head) = (self.clone(), head.clone());
            row.connect_selected_notify(move |row| {
                let Some(scale) = scales.get(row.selected() as usize).copied() else {
                    return;
                };
                let value = ((scale - 1.0).abs() > 1e-6).then(|| Value::from(scale));
                view.change_size(&head, "scale", value);
            });
        }
        group.add(&row);

        let transforms = [
            ("normal", tr("None")),
            ("90", tr("Turned left")),
            ("180", tr("Upside down")),
            ("270", tr("Turned right")),
            ("flipped", tr("Mirrored")),
            ("flipped-90", tr("Mirrored, turned left")),
            ("flipped-180", tr("Mirrored, upside down")),
            ("flipped-270", tr("Mirrored, turned right")),
        ];
        let transform = get("transform")
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_else(|| "normal".into());
        let labels: Vec<&str> = transforms.iter().map(|(_, l)| l.as_str()).collect();
        let row = combo_row(&labels);
        row.set_title(&tr("Rotation"));
        row.set_sensitive(on);
        if let Some(i) = transforms.iter().position(|(t, _)| *t == transform) {
            row.set_selected(i as u32);
        }
        {
            let (view, head) = (self.clone(), head.clone());
            row.connect_selected_notify(move |row| {
                let Some((name, _)) = transforms.get(row.selected() as usize) else {
                    return;
                };
                let value = (*name != "normal").then(|| Value::from(*name));
                view.change_size(&head, "transform", value);
            });
        }
        group.add(&row);

        let primary = adw::SwitchRow::new();
        primary.set_title(&tr("Main monitor for X11 apps"));
        primary.set_subtitle(&tr(
            "Where games and Wine open; the leftmost monitor when none is chosen",
        ));
        primary.set_active(get("primary").and_then(|v| v.as_bool()) == Some(true));
        primary.set_sensitive(on);
        {
            let (view, monitor) = (self.clone(), monitor.clone());
            primary.connect_active_notify(move |row| {
                if row.is_active() {
                    // One main monitor: the others' choice goes.
                    for other in heads().iter().map(|h| &h.monitor) {
                        if *other != monitor {
                            view.change(other, "primary", None, false);
                        }
                    }
                    view.change(&monitor, "primary", Some(Value::from(true)), false);
                    view.refill();
                } else {
                    view.change(&monitor, "primary", None, false);
                }
            });
        }
        group.add(&primary);

        if head.adaptive_sync.is_some() {
            let vrr = adw::SwitchRow::new();
            vrr.set_title(&tr("Variable refresh rate"));
            vrr.set_subtitle(&tr("Smoother games and video where the monitor can"));
            vrr.set_active(get("adaptive-sync").and_then(|v| v.as_bool()) == Some(true));
            vrr.set_sensitive(on);
            let (view, monitor) = (self.clone(), monitor.clone());
            vrr.connect_active_notify(move |row| {
                let value = row.is_active().then(|| Value::from(true));
                view.change(&monitor, "adaptive-sync", value, false);
            });
            group.add(&vrr);
        }
        group
    }

    /// The resolution, and the refresh rates of the one shown.
    fn mode_rows(self: &Rc<Self>, head: &Head, mode: Option<&str>) -> Vec<adw::ComboRow> {
        let mut sizes: Vec<(i32, i32)> = Vec::new();
        for m in &head.modes {
            if !sizes.contains(&(m.width, m.height)) {
                sizes.push((m.width, m.height));
            }
        }
        sizes.sort_by_key(|(w, h)| std::cmp::Reverse(i64::from(*w) * i64::from(*h)));
        let chosen = mode.and_then(outputs::parse_mode);
        let automatic = head.pick(None).and_then(|i| head.modes.get(i)).copied();
        let mut labels = vec![match automatic {
            Some(m) => tr_with(
                "Automatic ({size})",
                &[("size", &size_text(m.width, m.height))],
            ),
            None => tr("Automatic"),
        }];
        labels.extend(sizes.iter().map(|(w, h)| size_text(*w, *h)));
        let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
        let resolution = combo_row(&labels);
        resolution.set_title(&tr("Resolution"));
        let size = chosen.map(|(w, h, _)| (w, h));
        if let Some(i) = size.and_then(|s| sizes.iter().position(|z| *z == s)) {
            resolution.set_selected(i as u32 + 1);
        }
        {
            let (view, head, sizes) = (self.clone(), head.clone(), sizes.clone());
            resolution.connect_selected_notify(move |row| {
                let value = (row.selected() as usize)
                    .checked_sub(1)
                    .and_then(|i| sizes.get(i))
                    .map(|(w, h)| Value::from(format!("{w}x{h}")));
                view.change_size(&head, "mode", value);
                view.refill();
            });
        }

        // The rates of the size chosen, else of the automatic mode's.
        let shown = size.or(automatic.map(|m| (m.width, m.height)));
        let mut rates: Vec<i32> = head
            .modes
            .iter()
            .filter(|m| Some((m.width, m.height)) == shown && m.refresh > 0)
            .map(|m| m.refresh)
            .collect();
        rates.sort_by_key(|r| std::cmp::Reverse(*r));
        rates.dedup();
        let mut labels = vec![tr("Automatic")];
        labels.extend(
            rates
                .iter()
                .map(|r| tr_with("{hz} Hz", &[("hz", &outputs::hz(*r))])),
        );
        let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
        let refresh = combo_row(&labels);
        refresh.set_title(&tr("Refresh rate"));
        if chosen.is_some_and(|(_, _, hz)| hz.is_some()) {
            let picked = head.pick(mode).and_then(|i| head.modes.get(i));
            if let Some(i) = picked.and_then(|m| rates.iter().position(|r| *r == m.refresh)) {
                refresh.set_selected(i as u32 + 1);
            }
        }
        {
            let (view, monitor) = (self.clone(), head.monitor.clone());
            refresh.connect_selected_notify(move |row| {
                let Some((w, h)) = shown else {
                    return;
                };
                let value = match (row.selected() as usize).checked_sub(1) {
                    Some(i) => rates
                        .get(i)
                        .map(|r| Value::from(format!("{w}x{h}@{}", outputs::hz(*r)))),
                    // The size alone; none if it's the automatic one anyway.
                    None => size.map(|_| Value::from(format!("{w}x{h}"))),
                };
                view.change(&monitor, "mode", value, true);
            });
        }
        vec![resolution, refresh]
    }

    /// The monitors on, as drawn: where Pila has them, or where they were
    /// just dropped.
    fn rects(&self) -> Vec<(Head, Rect)> {
        let placed = self.placed.borrow();
        heads()
            .into_iter()
            .filter(|h| h.enabled)
            .map(|h| {
                let (w, h_) = h.logical_size(h.current, h.scale, &h.transform);
                let (x, y) = placed
                    .as_ref()
                    .and_then(|p| p.iter().find(|(c, _)| *c == h.monitor.connector))
                    .map_or(h.position, |(_, place)| *place);
                (h, Rect { x, y, w, h: h_ })
            })
            .collect()
    }

    fn arrangement_group(self: &Rc<Self>) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::new();
        group.set_title(&tr("Arrangement"));
        group.set_description(Some(&tr("Drag a monitor to place it beside another.")));
        let area = gtk::DrawingArea::new();
        area.set_content_height(220);
        area.add_css_class("card");
        let weak = Rc::downgrade(self);
        area.set_draw_func(move |area, cr, width, height| {
            if let Some(view) = weak.upgrade() {
                view.draw(area, cr, width, height);
            }
        });
        let drag = gtk::GestureDrag::new();
        {
            let weak = Rc::downgrade(self);
            drag.connect_drag_begin(move |gesture, x, y| {
                let Some(view) = weak.upgrade() else {
                    return;
                };
                let Some(area) = gesture.widget() else {
                    return;
                };
                let rects = view.rects();
                let fit = Fit::new(&rects, area.width(), area.height());
                let hit = rects.iter().position(|(_, r)| {
                    let (rx, ry, rw, rh) = fit.rect(r);
                    (rx..rx + rw).contains(&x) && (ry..ry + rh).contains(&y)
                });
                view.drag.set(hit.map(|i| (i, 0.0, 0.0)));
            });
        }
        {
            let weak = Rc::downgrade(self);
            drag.connect_drag_update(move |gesture, dx, dy| {
                let Some(view) = weak.upgrade() else {
                    return;
                };
                if let Some((i, _, _)) = view.drag.get() {
                    view.drag.set(Some((i, dx, dy)));
                    if let Some(area) = gesture.widget() {
                        area.queue_draw();
                    }
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            drag.connect_drag_end(move |gesture, dx, dy| {
                let Some(view) = weak.upgrade() else {
                    return;
                };
                let Some((i, _, _)) = view.drag.take() else {
                    return;
                };
                let Some(area) = gesture.widget() else {
                    return;
                };
                view.dropped(i, dx, dy, &area);
                area.queue_draw();
            });
        }
        area.add_controller(drag);
        group.add(&area);
        self.arrangement.replace(Some(area));
        group
    }

    /// Monitor `index` dropped `dx`,`dy` (widget pixels) away: placed
    /// beside the others, and every monitor's place written, from 0,0.
    fn dropped(self: &Rc<Self>, index: usize, dx: f64, dy: f64, area: &gtk::Widget) {
        let rects = self.rects();
        let fit = Fit::new(&rects, area.width(), area.height());
        let Some((_, rect)) = rects.get(index) else {
            return;
        };
        let moved = Rect {
            x: rect.x + (dx / fit.scale).round() as i32,
            y: rect.y + (dy / fit.scale).round() as i32,
            ..*rect
        };
        let others: Vec<Rect> = rects
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != index)
            .map(|(_, (_, r))| *r)
            .collect();
        let place = outputs::snap(moved, &others);
        if place == (rect.x, rect.y) {
            return;
        }
        let mut places: Vec<(i32, i32)> = rects
            .iter()
            .enumerate()
            .map(|(i, (_, r))| if i == index { place } else { (r.x, r.y) })
            .collect();
        outputs::from_origin(&mut places);
        let mut placed = Vec::new();
        for ((head, _), place) in rects.iter().zip(places) {
            self.change(&head.monitor, "position", Some(position(place)), false);
            placed.push((head.monitor.connector.clone(), place));
        }
        self.placed.replace(Some(placed));
    }

    fn draw(&self, area: &gtk::DrawingArea, cr: &gtk::cairo::Context, width: i32, height: i32) {
        let rects = self.rects();
        let fit = Fit::new(&rects, width, height);
        let color = area.color();
        let (r, g, b) = (
            f64::from(color.red()),
            f64::from(color.green()),
            f64::from(color.blue()),
        );
        let drag = self.drag.get();
        for (i, (head, rect)) in rects.iter().enumerate() {
            let (mut x, mut y, w, h) = fit.rect(rect);
            let dragged = drag.is_some_and(|(d, _, _)| d == i);
            if let Some((_, dx, dy)) = drag.filter(|_| dragged) {
                x += dx;
                y += dy;
            }
            let (x, y, w, h) = (x + 2.0, y + 2.0, w - 4.0, h - 4.0);
            cr.rectangle(x, y, w, h);
            cr.set_source_rgba(r, g, b, if dragged { 0.25 } else { 0.1 });
            let _ = cr.fill_preserve();
            cr.set_source_rgba(r, g, b, 0.6);
            cr.set_line_width(1.0);
            let _ = cr.stroke();
            let name = if head.monitor.model.is_empty() {
                head.monitor.connector.clone()
            } else {
                format!("{}\n{}", head.monitor.model, head.monitor.connector)
            };
            let layout = area.create_pango_layout(Some(&name));
            layout.set_alignment(pango::Alignment::Center);
            layout.set_width((w.max(0.0) * f64::from(pango::SCALE)) as i32);
            layout.set_ellipsize(pango::EllipsizeMode::End);
            let (_, text_h) = layout.pixel_size();
            cr.set_source_rgba(r, g, b, 1.0);
            cr.move_to(x, y + (h - f64::from(text_h)) / 2.0);
            pangocairo::functions::show_layout(cr, &layout);
        }
    }
}

/// The layout fitted into the drawing: a scale and an offset.
struct Fit {
    scale: f64,
    x: f64,
    y: f64,
}

impl Fit {
    fn new(rects: &[(Head, Rect)], width: i32, height: i32) -> Fit {
        let left = rects.iter().map(|(_, r)| r.x).min().unwrap_or(0);
        let top = rects.iter().map(|(_, r)| r.y).min().unwrap_or(0);
        let right = rects.iter().map(|(_, r)| r.x + r.w).max().unwrap_or(1);
        let bottom = rects.iter().map(|(_, r)| r.y + r.h).max().unwrap_or(1);
        let (lw, lh) = (
            f64::from((right - left).max(1)),
            f64::from((bottom - top).max(1)),
        );
        // Room around, for a monitor dragged out to a side.
        let margin = 24.0;
        let scale = ((f64::from(width) - 2.0 * margin) / lw)
            .min((f64::from(height) - 2.0 * margin) / lh)
            .max(0.001);
        Fit {
            scale,
            x: (f64::from(width) - lw * scale) / 2.0 - f64::from(left) * scale,
            y: (f64::from(height) - lh * scale) / 2.0 - f64::from(top) * scale,
        }
    }

    fn rect(&self, r: &Rect) -> (f64, f64, f64, f64) {
        (
            self.x + f64::from(r.x) * self.scale,
            self.y + f64::from(r.y) * self.scale,
            f64::from(r.w) * self.scale,
            f64::from(r.h) * self.scale,
        )
    }
}

fn size_text(width: i32, height: i32) -> String {
    format!("{width} × {height}")
}

fn left_text(seconds: u32) -> String {
    tr_with(
        "They go back in {seconds} s unless kept.",
        &[("seconds", &seconds.to_string())],
    )
}

/// A group saying why there's nothing else.
fn message(title: &str, detail: Option<&str>) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::new();
    let row = adw::ActionRow::new();
    row.set_title(title);
    if let Some(detail) = detail {
        row.set_subtitle(&glib::markup_escape_text(detail));
    }
    group.add(&row);
    group
}
