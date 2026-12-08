pub mod button_grab;
pub use button_grab::TitleButtonGrab;

pub mod menu_grab;
pub use menu_grab::MenuPointerGrab;

pub mod move_grab;
pub use move_grab::MoveSurfaceGrab;

pub mod resize_grab;
pub use resize_grab::ResizeSurfaceGrab;

use crate::Pila;
use smithay::input::pointer::{ClickGrab, PointerHandle};

/// Whether one of Pila's grabs has the pointer (a move, a resize, a menu, a
/// drag): any but the one Smithay sets while a button is held on a surface,
/// which still lets its client have the pointer.
pub fn pilas_grab(pointer: &PointerHandle<Pila>) -> bool {
    pointer
        .with_grab(|_, grab| grab.downcast_ref::<ClickGrab<Pila>>().is_none())
        .unwrap_or(false)
}
