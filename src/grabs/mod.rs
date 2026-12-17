/// The `PointerGrab` methods a grab of Pila's (`TitleButtonGrab`,
/// `MoveSurfaceGrab`, `ResizeSurfaceGrab`) only passes on to the pointer as
/// they come, and its `start_data` field: written once here, inside each
/// `impl PointerGrab<Pila>`, beside the methods it handles itself.
macro_rules! pass_on_to_pointer {
    () => {
        fn relative_motion(
            &mut self,
            data: &mut crate::Pila,
            handle: &mut smithay::input::pointer::PointerInnerHandle<'_, crate::Pila>,
            focus: Option<(
                crate::focus::PointerFocus,
                smithay::utils::Point<f64, smithay::utils::Logical>,
            )>,
            event: &smithay::input::pointer::RelativeMotionEvent,
        ) {
            handle.relative_motion(data, focus, event);
        }

        fn axis(
            &mut self,
            data: &mut crate::Pila,
            handle: &mut smithay::input::pointer::PointerInnerHandle<'_, crate::Pila>,
            details: smithay::input::pointer::AxisFrame,
        ) {
            handle.axis(data, details)
        }

        fn frame(
            &mut self,
            data: &mut crate::Pila,
            handle: &mut smithay::input::pointer::PointerInnerHandle<'_, crate::Pila>,
        ) {
            handle.frame(data);
        }

        $crate::grabs::pass_on_to_pointer!(@gestures
            gesture_swipe_begin: GestureSwipeBeginEvent,
            gesture_swipe_update: GestureSwipeUpdateEvent,
            gesture_swipe_end: GestureSwipeEndEvent,
            gesture_pinch_begin: GesturePinchBeginEvent,
            gesture_pinch_update: GesturePinchUpdateEvent,
            gesture_pinch_end: GesturePinchEndEvent,
            gesture_hold_begin: GestureHoldBeginEvent,
            gesture_hold_end: GestureHoldEndEvent,
        );

        fn start_data(&self) -> &smithay::input::pointer::GrabStartData<crate::Pila> {
            &self.start_data
        }
    };
    (@gestures $($method:ident: $event:ident,)*) => {
        $(
            fn $method(
                &mut self,
                data: &mut crate::Pila,
                handle: &mut smithay::input::pointer::PointerInnerHandle<'_, crate::Pila>,
                event: &smithay::input::pointer::$event,
            ) {
                handle.$method(data, event)
            }
        )*
    };
}
pub(crate) use pass_on_to_pointer;

pub mod button_grab;
pub use button_grab::TitleButtonGrab;

pub mod menu_grab;
pub use menu_grab::MenuPointerGrab;

pub mod move_grab;
pub use move_grab::MoveSurfaceGrab;

pub mod resize_grab;
pub use resize_grab::ResizeSurfaceGrab;

use crate::Pila;
use smithay::{
    backend::input::ButtonState,
    desktop::Window,
    input::pointer::{ButtonEvent, ClickGrab, GrabStartData, PointerHandle, PointerInnerHandle},
    utils::IsAlive,
};

/// Whether one of Pila's grabs has the pointer (a move, a resize, a menu, a
/// drag): any but the one Smithay sets while a button is held on a surface,
/// which still lets its client have the pointer.
pub fn pilas_grab(pointer: &PointerHandle<Pila>) -> bool {
    pointer
        .with_grab(|_, grab| grab.downcast_ref::<ClickGrab<Pila>>().is_none())
        .unwrap_or(false)
}

/// Whether a move or resize is over after `event` (already given to the
/// pointer): the button that started it is released (left for a client's
/// move or resize, left or right for a modifier drag), or pressed again
/// once the pointer has `moved`, which means its release got lost (nested:
/// released over the host window's own title bar). The press that started a
/// drag reaches the grab after it's installed, before any motion.
pub(crate) fn start_button_done(
    start_data: &GrabStartData<Pila>,
    moved: bool,
    handle: &PointerInnerHandle<'_, Pila>,
    event: &ButtonEvent,
) -> bool {
    let pressed_again =
        moved && event.state == ButtonState::Pressed && event.button == start_data.button;
    pressed_again || !handle.current_pressed().contains(&start_data.button)
}

/// Whether the window a grab acts on is gone from the screen meanwhile:
/// closed, minimized or moved to another workspace. The grab is then over,
/// and must not map the window again.
pub(crate) fn window_left(window: &Window, data: &Pila) -> bool {
    !window.alive() || data.space.element_location(window).is_none()
}
