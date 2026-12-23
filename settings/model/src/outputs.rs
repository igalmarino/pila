//! The monitors: what's connected, from Pila through wlr-output-management
//! (`watch`: also the ones off, with their modes, make, model and serial),
//! and their `[[output]]` sections, found as Pila finds them
//! (`Config::output` in the compositor) and edited in place.

use std::{collections::HashMap, os::unix::net::UnixStream, path::Path};

use toml_edit::{ArrayOfTables, Item, Table, Value};
use wayland_client::{
    backend::ObjectId,
    event_created_child,
    globals::{registry_queue_init, GlobalListContents},
    protocol::{wl_output::Transform, wl_registry},
    Connection, Dispatch, Proxy, QueueHandle, WEnum,
};
use wayland_protocols_wlr::output_management::v1::client::{
    zwlr_output_head_v1::{self, AdaptiveSyncState, ZwlrOutputHeadV1},
    zwlr_output_manager_v1::{self, ZwlrOutputManagerV1},
    zwlr_output_mode_v1::{self, ZwlrOutputModeV1},
};

use crate::document::{Config, Source};

/// How Pila reads and picks a mode: its own code, so the two can't differ.
#[path = "../../../src/config/mode.rs"]
mod mode;

/// The array of the monitors' sections.
pub const ARRAY: &str = "output";

/// A video mode a monitor offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mode {
    pub width: i32,
    pub height: i32,
    /// mHz; 0 where unknown.
    pub refresh: i32,
    pub preferred: bool,
}

impl Mode {
    /// As `mode` is written: `"2560x1440@143.912"`.
    pub fn spec(&self) -> String {
        if self.refresh <= 0 {
            return format!("{}x{}", self.width, self.height);
        }
        format!("{}x{}@{}", self.width, self.height, hz(self.refresh))
    }
}

/// mHz as Hz, without the zeros at the end: `60`, `59.951`.
pub fn hz(refresh: i32) -> String {
    let text = format!("{:.3}", f64::from(refresh) / 1000.0);
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// Which monitor: what a section may name it by.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Monitor {
    /// The connector: `eDP-1`, `DP-1`, `winit` nested.
    pub connector: String,
    pub make: String,
    pub model: String,
    pub serial: Option<String>,
    /// Another one connected has the same make, model and serial (some
    /// makers give every monitor the same).
    pub twin: bool,
    /// The others connected of the same make and model (without theirs): one
    /// section may name them all (`own_section`).
    pub alike: Vec<Monitor>,
}

impl Monitor {
    /// The name a new section gets: make, model and serial, which follow
    /// the monitor to another connector, where it has a serial of its own;
    /// else the connector (a make and model alone may name the nested
    /// window's, which Pila doesn't know as a monitor).
    pub fn section_name(&self) -> String {
        match &self.serial {
            Some(serial) if !self.twin => format!("{} {} {serial}", self.make, self.model),
            _ => self.connector.clone(),
        }
    }

    /// The names a section may give it, in the order Pila tries them: make,
    /// model and serial; make and model; the connector.
    fn names(&self) -> Vec<String> {
        let mut names = Vec::new();
        if let Some(serial) = &self.serial {
            names.push(format!("{} {} {serial}", self.make, self.model));
        }
        if !self.make.is_empty() || !self.model.is_empty() {
            names.push(format!("{} {}", self.make, self.model));
        }
        names.push(self.connector.clone());
        names
    }

    /// Which of `sections` is this monitor's: the first naming it, by the
    /// most exact name first.
    pub fn section_in(&self, sections: &[&Table]) -> Option<usize> {
        self.names().iter().find_map(|name| {
            sections.iter().position(|section| {
                section.get("name").and_then(Item::as_str) == Some(name.as_str())
            })
        })
    }
}

/// A monitor connected, as Pila describes it.
#[derive(Debug, Clone, PartialEq)]
pub struct Head {
    pub monitor: Monitor,
    pub description: String,
    /// Millimetres.
    pub physical: (i32, i32),
    pub modes: Vec<Mode>,
    /// Index into `modes`.
    pub current: Option<usize>,
    pub enabled: bool,
    pub position: (i32, i32),
    /// As `transform` is written: `normal`, `90`, `flipped-90`, ...
    pub transform: String,
    pub scale: f64,
    /// `None` where the monitor can't do it.
    pub adaptive_sync: Option<bool>,
}

impl Head {
    /// The mode Pila picks for `spec` (`ModeSpec::pick`, the compositor's):
    /// the size asked for, at the refresh closest to the one asked; with no
    /// refresh, the preferred mode if it's that size, else the fastest. No
    /// spec: the preferred mode, else the first.
    pub fn pick(&self, spec: Option<&str>) -> Option<usize> {
        let preferred = self.modes.iter().position(|m| m.preferred);
        let Some(spec) = spec else {
            return preferred.or((!self.modes.is_empty()).then_some(0));
        };
        let modes: Vec<((i32, i32), i32)> = self
            .modes
            .iter()
            .map(|m| ((m.width, m.height), m.refresh))
            .collect();
        mode::ModeSpec::parse(spec).ok()?.pick(&modes, preferred)
    }

    /// Its size in the layout, in logical pixels, with `mode`, `scale` and
    /// `transform` (rounded up, as Pila does).
    pub fn logical_size(&self, mode: Option<usize>, scale: f64, transform: &str) -> (i32, i32) {
        let Some(mode) = mode.and_then(|m| self.modes.get(m)) else {
            return (0, 0);
        };
        let (w, h) = if sideways(transform) {
            (mode.height, mode.width)
        } else {
            (mode.width, mode.height)
        };
        let scale = if scale > 0.0 { scale } else { 1.0 };
        (
            (f64::from(w) / scale).ceil() as i32,
            (f64::from(h) / scale).ceil() as i32,
        )
    }
}

/// Whether `transform` turns the picture a quarter.
pub fn sideways(transform: &str) -> bool {
    matches!(transform, "90" | "270" | "flipped-90" | "flipped-270")
}

/// A monitor's place and size in the layout, in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    fn overlaps(&self, other: &Rect) -> bool {
        let end = |at: i32, size: i32| i64::from(at) + i64::from(size);
        i64::from(self.x) < end(other.x, other.w)
            && i64::from(other.x) < end(self.x, self.w)
            && i64::from(self.y) < end(other.y, other.h)
            && i64::from(other.y) < end(self.y, self.h)
    }
}

/// Where a monitor dropped at `rect` goes: beside one of `others`, edge to
/// edge, overlapping none, the nearest such place; its other edge lines up
/// with that monitor's when it's close. `rect`'s own place when there's no
/// other monitor or no room.
pub fn snap(rect: Rect, others: &[Rect]) -> (i32, i32) {
    // In i64: monitors far off (or with no size yet) mustn't overflow.
    let clamp32 = |v: i64| v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
    let mut best: Option<((i32, i32), i64)> = None;
    for o in others {
        let near = i64::from((rect.w.max(rect.h).max(o.w).max(o.h) / 10).max(1));
        // Along an edge: overlapping it, lined up with its ends if close.
        let along = |at: i32, size: i32, start: i32, length: i32| {
            let (at, size, start, length) = (
                i64::from(at),
                i64::from(size),
                i64::from(start),
                i64::from(length),
            );
            let (low, high) = (start - size + 1, start + length - 1);
            // No range (a size of 0): where it is.
            let at = if low <= high { at.clamp(low, high) } else { at };
            if (at - start).abs() <= near {
                start
            } else if (at + size - (start + length)).abs() <= near {
                start + length - size
            } else {
                at
            }
        };
        let y = along(rect.y, rect.h, o.y, o.h);
        let x = along(rect.x, rect.w, o.x, o.w);
        let (ox, oy, ow, oh) = (
            i64::from(o.x),
            i64::from(o.y),
            i64::from(o.w),
            i64::from(o.h),
        );
        let (rw, rh) = (i64::from(rect.w), i64::from(rect.h));
        for place in [(ox - rw, y), (ox + ow, y), (x, oy - rh), (x, oy + oh)] {
            let place = (clamp32(place.0), clamp32(place.1));
            let moved = Rect {
                x: place.0,
                y: place.1,
                ..rect
            };
            if others.iter().any(|other| moved.overlaps(other)) {
                continue;
            }
            let (dx, dy) = (
                i64::from(place.0) - i64::from(rect.x),
                i64::from(place.1) - i64::from(rect.y),
            );
            let distance = dx.saturating_mul(dx).saturating_add(dy.saturating_mul(dy));
            if best.is_none_or(|(_, d)| distance < d) {
                best = Some((place, distance));
            }
        }
    }
    best.map_or((rect.x, rect.y), |(place, _)| place)
}

/// Where the monitors at `rects` go as the one at `index` becomes `w` by `h`:
/// those past its right or bottom edge move with that edge, so that what's
/// beside it stays beside it.
pub fn resized(rects: &[Rect], index: usize, (w, h): (i32, i32)) -> Vec<(i32, i32)> {
    let Some(old) = rects.get(index) else {
        return rects.iter().map(|r| (r.x, r.y)).collect();
    };
    rects
        .iter()
        .map(|r| {
            let right = r.x >= old.x.saturating_add(old.w);
            let below = r.y >= old.y.saturating_add(old.h);
            (
                if right { r.x - old.w + w } else { r.x },
                if below { r.y - old.h + h } else { r.y },
            )
        })
        .collect()
}

/// `places` moved together so that their top-left corner is 0,0, as Pila
/// lays them out.
pub fn from_origin(places: &mut [(i32, i32)]) {
    let x = places.iter().map(|p| p.0).min().unwrap_or(0);
    let y = places.iter().map(|p| p.1).min().unwrap_or(0);
    for place in places {
        *place = (place.0 - x, place.1 - y);
    }
}

/// `"WxH"` or `"WxH@HZ"`, as Pila reads `mode` (`ModeSpec::parse`).
pub fn parse_mode(text: &str) -> Option<(i32, i32, Option<f64>)> {
    let mode = mode::ModeSpec::parse(text).ok()?;
    Some((mode.width, mode.height, mode.refresh_hz))
}

/// The section of `monitor` (whole: an array comes from one file) and
/// where it comes from.
pub fn section<'a>(config: &'a Config, monitor: &Monitor) -> (Option<&'a Table>, Source) {
    let (sections, source) = config.array(ARRAY);
    let found = monitor.section_in(&sections).map(|i| sections[i]);
    (found, source)
}

/// `monitor`'s section, to change: the one at `index`, unless it names others
/// connected too (by the serial they share or by their model). Then it's a
/// copy of it, by `Monitor::section_name`; where that's the connector, which
/// Pila looks at last, the others get theirs too and the shared one goes.
fn own_section(array: &mut ArrayOfTables, monitor: &Monitor, index: usize) -> usize {
    let sections: Vec<&Table> = array.iter().collect();
    let shared: Vec<&Monitor> = (monitor.alike.iter())
        .filter(|other| other.section_in(&sections) == Some(index))
        .collect();
    let Some(section) = array.get(index).filter(|_| !shared.is_empty()) else {
        return index;
    };
    // The comment above it stays with the first.
    let mut copy = section.clone();
    copy.decor_mut().clear();
    let named = |name: String| {
        let mut table = copy.clone();
        table.insert("name", toml_edit::value(name));
        table
    };
    if monitor.section_name() == monitor.connector {
        let others: Vec<Table> = (shared.iter().map(|m| named(m.section_name()))).collect();
        if let Some(section) = array.get_mut(index) {
            section.insert("name", toml_edit::value(monitor.section_name()));
        }
        others.into_iter().for_each(|table| array.push(table));
        return index;
    }
    array.push(named(monitor.section_name()));
    array.len() - 1
}

/// Set `key` in `monitor`'s section, made if it has none (named by
/// `Monitor::section_name`), or take it out with `None`: a section left
/// with its name alone goes too, unless it has a comment of its own
/// (`document::own_comment`).
pub fn set(config: &mut Config, monitor: &Monitor, key: &str, value: Option<Value>) {
    if value.is_some() {
        config.to_add_to(ARRAY);
    } else {
        // Nothing to take out: no copy of an included array made.
        let (sections, _) = config.array(ARRAY);
        let has = monitor
            .section_in(&sections)
            .is_some_and(|i| sections[i].contains_key(key));
        if !has {
            return;
        }
    }
    let Some(array) = config.array_mut(ARRAY) else {
        return;
    };
    let sections: Vec<&Table> = array.iter().collect();
    let index = match (monitor.section_in(&sections), &value) {
        (Some(index), _) => own_section(array, monitor, index),
        (None, None) => return,
        (None, Some(_)) => {
            let mut table = Table::new();
            table.insert("name", toml_edit::value(monitor.section_name()));
            array.push(table);
            array.len() - 1
        }
    };
    let Some(table) = array.get_mut(index) else {
        return;
    };
    match value {
        Some(mut value) => match table.get_mut(key) {
            Some(Item::Value(old)) => {
                *value.decor_mut() = old.decor().clone();
                *old = value;
            }
            _ => {
                table.insert(key, Item::Value(value));
            }
        },
        None => {
            config.reset(&[ARRAY, &crate::document::at(index), key]);
            let (sections, _) = config.array(ARRAY);
            let Some(table) = sections.get(index) else {
                return;
            };
            let own = crate::document::own_comment(table.decor());
            if table.len() == 1 && table.contains_key("name") && !own {
                config.remove_from_array(ARRAY, index);
            }
        }
    }
}

/// Watch the monitors through `socket` (else `$WAYLAND_DISPLAY`'s): `send`
/// gets them all at the start and after each change, until it returns
/// false. Blocks: for a thread of its own. An error if Pila doesn't offer
/// wlr-output-management to this client (a sandboxed one) or goes away.
pub fn watch(socket: Option<&Path>, mut send: impl FnMut(Vec<Head>) -> bool) -> Result<(), String> {
    let connection = match socket {
        Some(path) => {
            let stream =
                UnixStream::connect(path).map_err(|e| format!("{}: {e}", path.display()))?;
            Connection::from_socket(stream).map_err(|e| e.to_string())?
        }
        None => Connection::connect_to_env().map_err(|e| e.to_string())?,
    };
    let (globals, mut queue) =
        registry_queue_init::<State>(&connection).map_err(|e| e.to_string())?;
    let handle = queue.handle();
    let _manager: ZwlrOutputManagerV1 = globals
        .bind(&handle, 1..=4, ())
        .map_err(|_| "no wlr-output-management: not in Pila, or sandboxed".to_string())?;
    let mut state = State::default();
    loop {
        queue
            .blocking_dispatch(&mut state)
            .map_err(|e| e.to_string())?;
        if state.finished {
            return Err("Pila stopped telling about the monitors".into());
        }
        if std::mem::take(&mut state.done) && !send(state.heads()) {
            return Ok(());
        }
    }
}

/// A head as its events come in.
#[derive(Default)]
struct HeadState {
    head: Option<Head>,
    modes: Vec<ObjectId>,
    current: Option<ObjectId>,
}

#[derive(Default)]
struct State {
    /// In the order Pila told of them.
    heads: Vec<(ObjectId, HeadState)>,
    modes: HashMap<ObjectId, Mode>,
    done: bool,
    finished: bool,
}

impl State {
    fn head(&mut self, id: &ObjectId) -> Option<&mut HeadState> {
        self.heads
            .iter_mut()
            .find(|(h, _)| h == id)
            .map(|(_, state)| state)
    }

    fn heads(&self) -> Vec<Head> {
        let mut heads: Vec<Head> = self
            .heads
            .iter()
            .filter_map(|(_, state)| {
                let mut head = state.head.clone()?;
                let ids: Vec<&ObjectId> = state
                    .modes
                    .iter()
                    .filter(|id| self.modes.contains_key(id))
                    .collect();
                head.modes = ids
                    .iter()
                    .filter_map(|id| self.modes.get(id).copied())
                    .collect();
                head.current = state
                    .current
                    .as_ref()
                    .and_then(|c| ids.iter().position(|id| *id == c));
                Some(head)
            })
            .collect();
        tell_alike(&mut heads);
        heads
    }
}

/// Mark the monitors among `heads` that share their make, model and serial
/// (`Monitor::twin`), and tell each those of its make and model (`Monitor::alike`).
fn tell_alike(heads: &mut [Head]) {
    let names: Vec<_> = heads
        .iter()
        .map(|h| {
            let m = &h.monitor;
            (m.make.clone(), m.model.clone(), m.serial.clone())
        })
        .collect();
    for (i, head) in heads.iter_mut().enumerate() {
        head.monitor.twin = head.monitor.serial.is_some()
            && names
                .iter()
                .enumerate()
                .any(|(j, name)| j != i && *name == names[i]);
    }
    let monitors: Vec<Monitor> = heads.iter().map(|h| h.monitor.clone()).collect();
    for (i, head) in heads.iter_mut().enumerate() {
        head.monitor.alike = monitors
            .iter()
            .enumerate()
            .filter(|(j, m)| *j != i && (&m.make, &m.model) == (&names[i].0, &names[i].1))
            .map(|(_, m)| m.clone())
            .collect();
    }
}

fn blank_head() -> Head {
    Head {
        monitor: Monitor::default(),
        description: String::new(),
        physical: (0, 0),
        modes: Vec::new(),
        current: None,
        enabled: false,
        position: (0, 0),
        transform: "normal".into(),
        scale: 1.0,
        adaptive_sync: None,
    }
}

/// A transform as `[[output]]` writes it.
fn transform_name(transform: WEnum<Transform>) -> &'static str {
    match transform {
        WEnum::Value(Transform::_90) => "90",
        WEnum::Value(Transform::_180) => "180",
        WEnum::Value(Transform::_270) => "270",
        WEnum::Value(Transform::Flipped) => "flipped",
        WEnum::Value(Transform::Flipped90) => "flipped-90",
        WEnum::Value(Transform::Flipped180) => "flipped-180",
        WEnum::Value(Transform::Flipped270) => "flipped-270",
        _ => "normal",
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwlrOutputManagerV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &ZwlrOutputManagerV1,
        event: zwlr_output_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_output_manager_v1::Event::Head { head } => state.heads.push((
                head.id(),
                HeadState {
                    head: Some(blank_head()),
                    ..HeadState::default()
                },
            )),
            zwlr_output_manager_v1::Event::Done { .. } => state.done = true,
            zwlr_output_manager_v1::Event::Finished => state.finished = true,
            _ => {}
        }
    }

    event_created_child!(State, ZwlrOutputManagerV1, [
        zwlr_output_manager_v1::EVT_HEAD_OPCODE => (ZwlrOutputHeadV1, ()),
    ]);
}

impl Dispatch<ZwlrOutputHeadV1, ()> for State {
    fn event(
        state: &mut Self,
        proxy: &ZwlrOutputHeadV1,
        event: zwlr_output_head_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use zwlr_output_head_v1::Event;
        let id = proxy.id();
        if let Event::Finished = event {
            state.heads.retain(|(h, _)| *h != id);
            if proxy.version() >= 3 {
                proxy.release();
            }
            return;
        }
        let Some(entry) = state.head(&id) else {
            return;
        };
        if let Event::Mode { mode } = event {
            entry.modes.push(mode.id());
            return;
        }
        if let Event::CurrentMode { mode } = event {
            entry.current = Some(mode.id());
            return;
        }
        let Some(head) = entry.head.as_mut() else {
            return;
        };
        match event {
            Event::Name { name } => head.monitor.connector = name,
            Event::Description { description } => head.description = description,
            Event::PhysicalSize { width, height } => head.physical = (width, height),
            Event::Enabled { enabled } => head.enabled = enabled != 0,
            Event::Position { x, y } => head.position = (x, y),
            Event::Transform { transform } => head.transform = transform_name(transform).into(),
            Event::Scale { scale } => head.scale = scale,
            Event::Make { make } => head.monitor.make = make,
            Event::Model { model } => head.monitor.model = model,
            Event::SerialNumber { serial_number } => head.monitor.serial = Some(serial_number),
            Event::AdaptiveSync { state } => {
                head.adaptive_sync = Some(state == WEnum::Value(AdaptiveSyncState::Enabled));
            }
            _ => {}
        }
    }

    event_created_child!(State, ZwlrOutputHeadV1, [
        zwlr_output_head_v1::EVT_MODE_OPCODE => (ZwlrOutputModeV1, ()),
    ]);
}

impl Dispatch<ZwlrOutputModeV1, ()> for State {
    fn event(
        state: &mut Self,
        proxy: &ZwlrOutputModeV1,
        event: zwlr_output_mode_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use zwlr_output_mode_v1::Event;
        let id = proxy.id();
        if let Event::Finished = event {
            state.modes.remove(&id);
            if proxy.version() >= 3 {
                proxy.release();
            }
            return;
        }
        let mode = state.modes.entry(id).or_insert(Mode {
            width: 0,
            height: 0,
            refresh: 0,
            preferred: false,
        });
        match event {
            Event::Size { width, height } => (mode.width, mode.height) = (width, height),
            Event::Refresh { refresh } => mode.refresh = refresh,
            Event::Preferred => mode.preferred = true,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn monitor(connector: &str, serial: Option<&str>) -> Monitor {
        Monitor {
            connector: connector.into(),
            make: "GSM".into(),
            model: "27GL850".into(),
            serial: serial.map(str::to_string),
            ..Monitor::default()
        }
    }

    fn config(text: &str) -> Config {
        Config::from_text(Path::new("/nonexistent/config.toml"), text).unwrap()
    }

    #[test]
    fn a_new_section_names_the_monitor_by_its_serial_else_its_connector() {
        assert_eq!(monitor("DP-1", Some("A1")).section_name(), "GSM 27GL850 A1");
        assert_eq!(monitor("DP-1", None).section_name(), "DP-1");
    }

    /// Two monitors alike, serial too, each get a section of their own, by
    /// their connectors: one by the serial would be both's.
    #[test]
    fn monitors_with_the_same_serial_are_named_by_their_connectors() {
        let head = |connector, serial| Head {
            monitor: monitor(connector, serial),
            ..blank_head()
        };
        let mut heads = [
            head("DP-1", Some("0")),
            head("DP-2", Some("0")),
            head("DP-3", Some("A1")),
            head("DP-4", None),
        ];
        tell_alike(&mut heads);
        let names: Vec<_> = heads.iter().map(|h| h.monitor.section_name()).collect();
        assert_eq!(names, ["DP-1", "DP-2", "GSM 27GL850 A1", "DP-4"]);
        let mut c = config("");
        for (head, scale) in heads.iter().zip([1.5, 2.0]) {
            set(&mut c, &head.monitor, "scale", Some(Value::from(scale)));
        }
        for (head, scale) in heads.iter().zip(["1.5", "2.0"]) {
            let (section, _) = section(&c, &head.monitor);
            assert_eq!(section.unwrap()["scale"].to_string().trim(), scale);
        }
    }

    /// A section that names two monitors connected (by the serial they share,
    /// written while one was alone, or by their model): changing one gives it
    /// a section of its own, and the other keeps what it had.
    #[test]
    fn changing_one_of_two_monitors_that_share_a_section_leaves_the_other_alone() {
        for (name, serials, own) in [
            ("GSM 27GL850 0", ["0", "0"], ["DP-1", "DP-2"]),
            (
                "GSM 27GL850",
                ["A1", "B2"],
                ["GSM 27GL850", "GSM 27GL850 B2"],
            ),
            ("GSM 27GL850", ["0", "0"], ["DP-1", "DP-2"]),
        ] {
            let head = |connector, serial| Head {
                monitor: monitor(connector, Some(serial)),
                ..blank_head()
            };
            let mut heads = [head("DP-1", serials[0]), head("DP-2", serials[1])];
            tell_alike(&mut heads);
            let [first, second] = &heads;
            let of = |c: &Config, head: &Head| section(c, &head.monitor).0.unwrap().to_string();
            let mut c = config(&format!(
                "# The desk's.\n[[output]]\nname = \"{name}\"\nscale = 1.5\n\n[keyboard]\nlayout = \"us\"\n"
            ));
            set(&mut c, &second.monitor, "scale", Some(Value::from(2.0)));
            let [a, b] = own;
            assert_eq!(of(&c, first), format!("name = \"{a}\"\nscale = 1.5\n"));
            assert_eq!(of(&c, second), format!("name = \"{b}\"\nscale = 2.0\n"));
            assert_eq!(c.text().matches("# The desk's.").count(), 1, "{}", c.text());
            // Apart by now: edited where it is.
            set(&mut c, &first.monitor, "scale", Some(Value::from(1.0)));
            assert_eq!(of(&c, first), format!("name = \"{a}\"\nscale = 1.0\n"));
            assert_eq!(c.array(ARRAY).0.len(), 2, "{}", c.text());
        }
    }

    #[test]
    fn whats_beside_a_monitor_stays_beside_it_as_it_changes_size() {
        let rect = |x, y, w, h| Rect { x, y, w, h };
        // One in the middle, others to its left, right and below.
        let rects = [
            rect(1000, 0, 1920, 1080),
            rect(0, 0, 1000, 800),
            rect(2920, 100, 1280, 1024),
            rect(1200, 1080, 800, 600),
        ];
        assert_eq!(
            resized(&rects, 0, (960, 540)),
            [(1000, 0), (0, 0), (1960, 100), (1200, 540)]
        );
        assert_eq!(
            resized(&rects, 1, (500, 400)),
            [(500, 0), (0, 0), (2420, 100), (700, 1080 - 400)]
        );
    }

    #[test]
    fn a_section_is_found_by_the_most_exact_name_first() {
        let c = config(
            "[[output]]\nname = \"DP-1\"\n\n[[output]]\nname = \"GSM 27GL850\"\n\n\
             [[output]]\nname = \"GSM 27GL850 A1\"\n",
        );
        let (sections, _) = c.array(ARRAY);
        assert_eq!(monitor("DP-1", Some("A1")).section_in(&sections), Some(2));
        assert_eq!(monitor("DP-1", Some("B2")).section_in(&sections), Some(1));
        let other = Monitor {
            make: "AUO".into(),
            ..monitor("DP-1", None)
        };
        assert_eq!(other.section_in(&sections), Some(0));
        assert_eq!(monitor("HDMI-A-1", None).section_in(&sections), Some(1));
    }

    #[test]
    fn setting_a_key_makes_the_section_and_resetting_the_last_one_takes_it_out() {
        let mut c = config("# Mine.\n[keyboard]\nlayout = \"us\"\n");
        let m = monitor("DP-1", Some("A1"));
        set(&mut c, &m, "scale", Some(Value::from(1.5)));
        assert_eq!(
            c.text(),
            "# Mine.\n[keyboard]\nlayout = \"us\"\n\n[[output]]\nname = \"GSM 27GL850 A1\"\nscale = 1.5\n"
        );
        set(&mut c, &m, "scale", Some(Value::from(2.0)));
        assert!(c.text().contains("scale = 2.0\n"), "{}", c.text());
        set(&mut c, &m, "scale", None);
        assert_eq!(c.text(), "# Mine.\n[keyboard]\nlayout = \"us\"\n");
        // Nothing to take out: nothing made.
        set(&mut c, &m, "mode", None);
        assert_eq!(c.text(), "# Mine.\n[keyboard]\nlayout = \"us\"\n");
    }

    /// A key taken out leaves the comment above it, for the next key.
    #[test]
    fn a_key_taken_out_of_a_section_leaves_its_comment() {
        let mut c = config(
            "[[output]]\nname = \"DP-1\"\n# For my eyes\nscale = 1.5\nmode = \"1920x1080\"\n",
        );
        set(&mut c, &monitor("DP-1", None), "scale", None);
        assert_eq!(
            c.text(),
            "[[output]]\nname = \"DP-1\"\n# For my eyes\nmode = \"1920x1080\"\n"
        );
    }

    /// Taking out a key an included section lacks: no copy of the
    /// include's sections in the config.
    #[test]
    fn resetting_what_an_included_section_lacks_writes_nothing() {
        let dir =
            std::env::temp_dir().join(format!("pila-settings-outputs-noop-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("monitors.toml"),
            "[[output]]\nname = \"DP-1\"\nscale = 2.0\n",
        )
        .unwrap();
        let text = "include = [\"monitors.toml\"]\n";
        let mut c = Config::from_text(&dir.join("config.toml"), text).unwrap();
        let m = monitor("DP-1", None);
        set(&mut c, &m, "mode", None);
        set(&mut c, &monitor("HDMI-A-1", None), "scale", None);
        assert_eq!(c.text(), text);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_section_of_the_users_is_edited_where_it_is() {
        let text = "[[output]]\nname = \"eDP-1\"\nscale = 1.25 # sharp\n\n\
                    # The desk's.\n[[output]]\nname = \"GSM 27GL850\"\nmode = \"2560x1440\"\n";
        let mut c = config(text);
        set(&mut c, &monitor("DP-2", Some("A1")), "mode", None);
        // Its comment keeps it.
        assert_eq!(
            c.text(),
            "[[output]]\nname = \"eDP-1\"\nscale = 1.25 # sharp\n\n# The desk's.\n[[output]]\nname = \"GSM 27GL850\"\n"
        );
        let laptop = Monitor {
            connector: "eDP-1".into(),
            ..Monitor::default()
        };
        set(&mut c, &laptop, "scale", Some(Value::from(1.5)));
        assert!(c
            .text()
            .starts_with("[[output]]\nname = \"eDP-1\"\nscale = 1.5 # sharp\n"));
    }

    #[test]
    fn a_monitor_dropped_goes_edge_to_edge_with_the_nearest() {
        let laptop = Rect {
            x: 0,
            y: 0,
            w: 1536,
            h: 960,
        };
        let desk = |x, y| Rect {
            x,
            y,
            w: 2560,
            h: 1440,
        };
        // Dropped a little into the laptop, a little low: right of it, its
        // top lined up.
        assert_eq!(snap(desk(1400, 60), &[laptop]), (1536, 0));
        // Far below: under it, its left edge lined up.
        assert_eq!(snap(desk(-40, 1500), &[laptop]), (0, 960));
        // Halfway down the laptop's side: stays there, touching it.
        assert_eq!(snap(desk(-3000, 500), &[laptop]), (-2560, 500));
        // Bottoms lined up when close.
        assert_eq!(snap(desk(1600, -440), &[laptop]), (1536, -480));
        // Never on another monitor.
        let other = desk(1536, 0);
        let side = snap(desk(1536, 100), &[laptop, other]);
        assert!(
            ![laptop, other]
                .iter()
                .any(|r| desk(side.0, side.1).overlaps(r)),
            "{side:?}"
        );
        assert_eq!(snap(desk(5, 5), &[]), (5, 5));
        // A monitor with no size yet (no mode), or far off: a place all the
        // same, never a panic or an overflow.
        let none = Rect {
            x: 0,
            y: 0,
            w: 0,
            h: 0,
        };
        let _ = snap(none, &[none]);
        let far = Rect {
            x: i32::MAX - 10,
            y: i32::MIN + 10,
            w: 5,
            h: 5,
        };
        let _ = snap(
            Rect {
                x: i32::MIN + 10,
                y: i32::MAX - 10,
                w: 5,
                h: 5,
            },
            &[far],
        );
        let mut places = [(1536, -480), (0, 0)];
        from_origin(&mut places);
        assert_eq!(places, [(1536, 0), (0, 480)]);
    }

    #[test]
    fn modes_are_written_and_picked_as_pila_does() {
        let mode = |width, height, refresh, preferred| Mode {
            width,
            height,
            refresh,
            preferred,
        };
        let head = Head {
            modes: vec![
                mode(1920, 1080, 60_000, false),
                mode(2560, 1440, 59_951, true),
                mode(2560, 1440, 143_912, false),
                mode(1920, 1080, 120_000, false),
            ],
            ..blank_head()
        };
        assert_eq!(head.modes[2].spec(), "2560x1440@143.912");
        assert_eq!(head.modes[0].spec(), "1920x1080@60");
        assert_eq!(head.pick(None), Some(1));
        assert_eq!(head.pick(Some("2560x1440")), Some(1));
        assert_eq!(head.pick(Some("1920x1080")), Some(3));
        assert_eq!(head.pick(Some("2560x1440@144")), Some(2));
        assert_eq!(head.pick(Some(&head.modes[0].spec())), Some(0));
        assert_eq!(head.pick(Some("800x600")), None);
        // What Pila refuses picks nothing (`ModeSpec::parse`).
        for refused in [
            "2560x1440@NaN",
            "2560x1440@inf",
            "2560x1440@0",
            "0x1440",
            "2560x-1",
        ] {
            assert_eq!(parse_mode(refused), None, "{refused}");
        }
        assert_eq!(head.logical_size(Some(1), 1.5, "normal"), (1707, 960));
        assert_eq!(head.logical_size(Some(1), 2.0, "90"), (720, 1280));
    }
}
