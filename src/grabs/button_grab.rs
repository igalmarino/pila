//! A title bar button held down (`TitleButtonGrab`): it acts when the button
//! that pressed it is let go over it, as GTK's and other desktops' do, so a
//! press moved off it before the release does nothing.
use crate::{decoration::TitleBarPart, Pila};
use smithay::{
    backend::input::ButtonState,
    desktop::Window,
    input::pointer::{
        ButtonEvent, GrabStartData as PointerGrabStartData, MotionEvent, PointerGrab,
        PointerInnerHandle,
    },
    utils::{IsAlive, Logical, Point},
};

pub struct TitleButtonGrab {
    pub start_data: PointerGrabStartData<Pila>,
    pub window: Window,
    /// Minimize, maximize or close.
    pub part: TitleBarPart,
    /// The press that started the grab reached it: it's installed before
    /// that press is delivered, and only a later one means a lost release.
    pub pressed: bool,
}

impl PointerGrab<Pila> for TitleButtonGrab {
    super::pass_on_to_pointer!();

    fn motion(
        &mut self,
        data: &mut Pila,
        handle: &mut PointerInnerHandle<'_, Pila>,
        _focus: Option<(crate::focus::PointerFocus, Point<f64, Logical>)>,
        event: &MotionEvent,
    ) {
        // While the grab is active, no client has pointer focus.
        handle.motion(data, None, event);
        // Closed, minimized or moved to another workspace meanwhile.
        if !self.window.alive() || data.space.element_location(&self.window).is_none() {
            handle.unset_grab(self, data, event.serial, event.time, true);
        }
    }

    fn button(
        &mut self,
        data: &mut Pila,
        handle: &mut PointerInnerHandle<'_, Pila>,
        event: &ButtonEvent,
    ) {
        handle.button(data, event);
        // A new press of the button means its release got lost (nested:
        // released over the host window's own title bar): no click then.
        if event.state == ButtonState::Pressed && event.button == self.start_data.button {
            if std::mem::replace(&mut self.pressed, true) {
                handle.unset_grab(self, data, event.serial, event.time, true);
            }
            return;
        }
        if handle.current_pressed().contains(&self.start_data.button) {
            return;
        }
        let over_it = data.title_button_at(handle.current_location())
            == Some((self.window.clone(), self.part));
        handle.unset_grab(self, data, event.serial, event.time, true);
        if over_it {
            // Once out of the grab: minimizing moves the pointer's focus,
            // which the grab holds now.
            let (window, part) = (self.window.clone(), self.part);
            data.loop_handle
                .insert_idle(move |data| data.title_button_clicked(&window, part));
            data.wake.ping();
        }
    }

    fn unset(&mut self, data: &mut Pila) {
        // Its look goes back to following the pointer.
        data.input.held_title_button = None;
        data.queue_redraw_window(&self.window);
    }
}
