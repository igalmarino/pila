//! Windows carried by a drag (xdg-toplevel-drag-v1): an app attaches one of
//! its toplevels to the data source of a drag and drop (a browser's tab
//! dragged out of its window, as a new window), and Pila moves it with the
//! pointer until the drop, as a move would. Under the pointer the whole
//! time, it's no drop target: `Pila::window_under` passes over it, so the
//! drop can land on the window it came from. Not `is_privileged`: a client
//! only moves its own windows, as `xdg_toplevel.move` does.

use smithay::{
    desktop::Window,
    reexports::{
        wayland_protocols::xdg::toplevel_drag::v1::server::{
            xdg_toplevel_drag_manager_v1::{self, XdgToplevelDragManagerV1},
            xdg_toplevel_drag_v1::{self, XdgToplevelDragV1},
        },
        wayland_server::{
            backend::ClientId, protocol::wl_data_source::WlDataSource, Client, DataInit, Dispatch,
            DisplayHandle, GlobalDispatch, New, Resource,
        },
    },
    utils::{Logical, Point},
    wayland::{seat::WaylandFocus, shell::xdg::ToplevelSurface},
};
use tracing::debug;

use crate::{surface_limits::MAX_EXTENT, Pila};

const VERSION: u32 = 1;

pub fn init_global(dh: &DisplayHandle) {
    dh.create_global::<Pila, XdgToplevelDragManagerV1, ()>(VERSION, ());
}

/// The clients' drag objects (`Pila::toplevel_drags`).
#[derive(Default)]
pub struct ToplevelDrags {
    drags: Vec<Drag>,
}

struct Drag {
    object: XdgToplevelDragV1,
    source: WlDataSource,
    phase: Phase,
    attached: Option<Attached>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    /// Its drag hasn't started (`wl_data_device.start_drag`).
    Waiting,
    /// Its drag started and hasn't ended.
    Ongoing,
    /// Its drag ended: the object is inert, an attach after it ignored
    /// (else a window attached later would open under the pointer).
    Ended,
}

/// The toplevel a drag carries.
struct Attached {
    toplevel: ToplevelSurface,
    /// Where the pointer is on the window, from its geometry's top left.
    offset: Point<i32, Logical>,
    /// The window once it's mapped (attached before, `place_new_window`
    /// sets it). Unmapping it detaches it: its next mapping is a new
    /// `Window`, which the drag doesn't move.
    window: Option<Window>,
}

impl ToplevelDrags {
    /// The window the ongoing drag carries, if it has one.
    pub fn dragged(&self) -> Option<&Window> {
        self.drags
            .iter()
            .filter(|drag| drag.phase == Phase::Ongoing)
            .find_map(|drag| drag.attached.as_ref()?.window.as_ref())
    }

    fn get_mut(&mut self, object: &XdgToplevelDragV1) -> Option<&mut Drag> {
        self.drags.iter_mut().find(|drag| drag.object == *object)
    }
}

impl Pila {
    /// A drag started with `source`: if it has a drag object, the window
    /// attached to it (now or later) follows the pointer from here.
    pub fn toplevel_drag_started(&mut self, source: &WlDataSource) {
        let Some(drag) = (self.toplevel_drags.drags.iter_mut()).find(|d| d.source == *source)
        else {
            return;
        };
        drag.phase = Phase::Ongoing;
        let window = drag.attached.as_ref().and_then(|a| a.window.clone());
        if let Some(window) = window {
            self.pick_up(&window);
        }
    }

    /// The drag ended (dropped or cancelled): its window stays where it is,
    /// as at the end of a move, and nothing is attached any more.
    pub fn toplevel_drag_ended(&mut self) {
        for drag in &mut self.toplevel_drags.drags {
            if drag.phase == Phase::Ongoing {
                drag.phase = Phase::Ended;
                drag.attached = None;
            }
        }
    }

    /// The pointer moved to `location` during a drag: the window it carries
    /// follows, unless it's been taken off the screen (unmapped, minimized),
    /// which detaches it.
    pub fn toplevel_drag_motion(&mut self, location: Point<f64, Logical>) {
        let Some(window) = self.toplevel_drags.dragged().cloned() else {
            return;
        };
        if self.is_locked() {
            return;
        }
        if self.space.element_location(&window).is_none() {
            debug!("toplevel drag: its window left the screen, detached");
            for drag in &mut self.toplevel_drags.drags {
                if drag.attached.as_ref().and_then(|a| a.window.as_ref()) == Some(&window) {
                    drag.attached = None;
                }
            }
            return;
        }
        // Filled or snapped since it was picked up: out of it again.
        if crate::snap::is_placed(&window) {
            self.restore_for_drag(&window, location, location);
        }
        let Some(location) = self.toplevel_drag_location(&window, location) else {
            return;
        };
        if self.space.element_location(&window) != Some(location) {
            self.move_window(&window, location);
        }
    }

    /// Where a new window goes if it's attached to a drag: under the
    /// pointer at its offset, if the drag is ongoing (one not started yet
    /// picks it up as it starts). From here on the drag moves it.
    pub fn toplevel_drag_place(&mut self, window: &Window) -> Option<Point<i32, Logical>> {
        let surface = window.wl_surface()?;
        let drag = (self.toplevel_drags.drags.iter_mut()).find(|drag| {
            drag.attached
                .as_ref()
                .is_some_and(|a| a.window.is_none() && *a.toplevel.wl_surface() == *surface)
        })?;
        let ongoing = drag.phase == Phase::Ongoing;
        if let Some(attached) = drag.attached.as_mut() {
            attached.window = Some(window.clone());
        }
        if !ongoing {
            return None;
        }
        self.toplevel_drag_location(window, self.pointer_location())
    }

    /// Where the window attached to a drag goes with the pointer at
    /// `pointer`: at its offset, its title bar kept where the pointer can
    /// grab it again (as a move keeps it).
    fn toplevel_drag_location(
        &self,
        window: &Window,
        pointer: Point<f64, Logical>,
    ) -> Option<Point<i32, Logical>> {
        let offset = self
            .toplevel_drags
            .drags
            .iter()
            .filter_map(|drag| drag.attached.as_ref())
            .find(|a| a.window.as_ref() == Some(window))?
            .offset;
        let location = pointer.to_i32_round() - offset;
        Some(self.reachable_location(window, pointer, location))
    }

    /// A mapped window is picked up by a drag: out of a fill state or a
    /// snap, raised with its dialogs above it, under the pointer.
    fn pick_up(&mut self, window: &Window) {
        if self.is_locked() || self.space.element_location(window).is_none() {
            return;
        }
        let pointer = self.pointer_location();
        self.restore_for_drag(window, pointer, pointer);
        self.raise_window(window);
        // Ends in `keep_on_top`.
        self.keep_transients_above(window);
        self.toplevel_drag_motion(pointer);
    }

    /// Whether the toplevel is still attached: not yet mapped, or mapped and
    /// on the screen.
    fn attached_alive(&self, attached: &Attached) -> bool {
        match &attached.window {
            None => attached.toplevel.alive(),
            Some(window) => self.space.element_location(window).is_some(),
        }
    }
}

impl GlobalDispatch<XdgToplevelDragManagerV1, ()> for Pila {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<XdgToplevelDragManagerV1>,
        _: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<XdgToplevelDragManagerV1, ()> for Pila {
    fn request(
        state: &mut Self,
        _: &Client,
        manager: &XdgToplevelDragManagerV1,
        request: xdg_toplevel_drag_manager_v1::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        let xdg_toplevel_drag_manager_v1::Request::GetXdgToplevelDrag { id, data_source } = request
        else {
            return;
        };
        let object = data_init.init(id, ());
        let drags = &mut state.toplevel_drags.drags;
        drags.retain(|drag| drag.object.is_alive());
        if drags.iter().any(|drag| drag.source == data_source) {
            manager.post_error(
                xdg_toplevel_drag_manager_v1::Error::InvalidSource,
                "the data source already has a toplevel drag",
            );
            return;
        }
        drags.push(Drag {
            object,
            source: data_source,
            phase: Phase::Waiting,
            attached: None,
        });
    }
}

impl Dispatch<XdgToplevelDragV1, ()> for Pila {
    fn request(
        state: &mut Self,
        _: &Client,
        object: &XdgToplevelDragV1,
        request: xdg_toplevel_drag_v1::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        match request {
            xdg_toplevel_drag_v1::Request::Destroy => {
                let ongoing = state
                    .toplevel_drags
                    .get_mut(object)
                    .is_some_and(|d| d.phase == Phase::Ongoing);
                if ongoing {
                    object.post_error(
                        xdg_toplevel_drag_v1::Error::OngoingDrag,
                        "destroyed before its drag ended",
                    );
                    return;
                }
                state.toplevel_drags.drags.retain(|d| d.object != *object);
            }
            xdg_toplevel_drag_v1::Request::Attach {
                toplevel,
                x_offset,
                y_offset,
            } => {
                let Some(toplevel) = state.protocols.xdg_shell.get_toplevel(&toplevel) else {
                    return;
                };
                let Some(drag) = state.toplevel_drags.get_mut(object) else {
                    return;
                };
                if drag.phase == Phase::Ended {
                    debug!("toplevel drag: attach after the drag ended, ignored");
                    return;
                }
                let previous = drag.attached.take();
                let ongoing = drag.phase == Phase::Ongoing;
                if let Some(previous) = previous {
                    if previous.toplevel != toplevel && state.attached_alive(&previous) {
                        object.post_error(
                            xdg_toplevel_drag_v1::Error::ToplevelAttached,
                            "another toplevel is attached",
                        );
                        return;
                    }
                }
                // A hint, kept to where windows can be.
                let offset = Point::from((
                    x_offset.clamp(-MAX_EXTENT, MAX_EXTENT),
                    y_offset.clamp(-MAX_EXTENT, MAX_EXTENT),
                ));
                let window = state
                    .window_for_surface(toplevel.wl_surface())
                    .filter(|w| state.space.element_location(w).is_some());
                debug!(
                    ?offset,
                    mapped = window.is_some(),
                    ongoing,
                    "toplevel drag: attach"
                );
                if let Some(drag) = state.toplevel_drags.get_mut(object) {
                    drag.attached = Some(Attached {
                        toplevel,
                        offset,
                        window: window.clone(),
                    });
                }
                if let (true, Some(window)) = (ongoing, window) {
                    state.pick_up(&window);
                }
            }
            _ => {}
        }
    }

    fn destroyed(state: &mut Self, _: ClientId, object: &XdgToplevelDragV1, _: &()) {
        state.toplevel_drags.drags.retain(|d| d.object != *object);
    }
}
