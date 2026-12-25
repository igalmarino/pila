//! What the keyboard can be focused on: a Wayland surface (toplevel, popup,
//! layer surface, lock surface) or an X11 window. X11 windows need more than
//! a `wl_keyboard.enter` on their surface: Smithay's `X11Surface` also sets
//! the X input focus (`XSetInputFocus` / `WM_TAKE_FOCUS`), so the keyboard
//! focus is this enum rather than a bare `WlSurface`. The pointer focus is a
//! surface too (Xwayland routes pointer events from it), in a type of Pila's
//! (`PointerFocus`), but a drag over an X11 window goes to the window, as
//! XDND (`DndOffer`).
//!
//! Both are where input reaches clients, whatever path sent it (Pila's or a
//! Smithay grab's), so that's where the session lock is enforced: while
//! locked, nothing but a lock surface (`Pila::is_lock_surface`) gets an enter,
//! a key, modifiers, motion, a button, a scroll, a gesture or a drag
//! (`Pila::refused_while_locked`, which logs the attempt and, in debug
//! builds, panics to show the path that tried: every such path is a bug).
//! Leaving is always allowed.

use std::{borrow::Cow, sync::Arc};

use smithay::{
    backend::input::InputTime,
    backend::input::KeyState,
    desktop::PopupKind,
    input::{
        dnd::{DndFocus, OfferData, Source},
        keyboard::{KeyboardTarget, KeysymHandle, ModifiersState},
        Seat,
    },
    reexports::wayland_server::{
        backend::ObjectId, protocol::wl_surface::WlSurface, DisplayHandle,
    },
    utils::{IsAlive, Logical, Point, Serial},
    wayland::{
        input_method::InputMethodSeat, seat::WaylandFocus, selection::data_device::WlOfferData,
        text_input::TextInputSeat,
    },
    xwayland::{xwm::XwmOfferData, X11Surface},
};

use smithay::input::pointer::{
    AxisFrame, ButtonEvent, GestureHoldBeginEvent, GestureHoldEndEvent, GesturePinchBeginEvent,
    GesturePinchEndEvent, GesturePinchUpdateEvent, GestureSwipeBeginEvent, GestureSwipeEndEvent,
    GestureSwipeUpdateEvent, MotionEvent, PointerTarget, RelativeMotionEvent,
};

use crate::Pila;

// `X11Surface` is large (over 400 bytes), but focus targets are cloned on
// input paths, where a `Box` would add an allocation to every clone.
#[expect(
    clippy::large_enum_variant,
    reason = "cloned on input paths, where a `Box` would allocate"
)]
#[derive(Debug, Clone, PartialEq)]
pub enum KeyboardFocus {
    Surface(WlSurface),
    X11(X11Surface),
}

impl KeyboardFocus {
    /// The Wayland surface behind the focus. An X11 window only has one once
    /// Xwayland has associated it (always the case for mapped windows).
    pub fn surface(&self) -> Option<WlSurface> {
        match self {
            KeyboardFocus::Surface(surface) => Some(surface.clone()),
            KeyboardFocus::X11(window) => window.wl_surface(),
        }
    }
}

impl From<WlSurface> for KeyboardFocus {
    fn from(surface: WlSurface) -> Self {
        KeyboardFocus::Surface(surface)
    }
}

impl From<X11Surface> for KeyboardFocus {
    fn from(window: X11Surface) -> Self {
        KeyboardFocus::X11(window)
    }
}

impl From<PopupKind> for KeyboardFocus {
    fn from(popup: PopupKind) -> Self {
        KeyboardFocus::Surface(popup.wl_surface().clone())
    }
}

impl IsAlive for KeyboardFocus {
    fn alive(&self) -> bool {
        match self {
            KeyboardFocus::Surface(surface) => surface.alive(),
            KeyboardFocus::X11(window) => window.alive(),
        }
    }
}

impl WaylandFocus for KeyboardFocus {
    fn wl_surface(&self) -> Option<Cow<'_, WlSurface>> {
        match self {
            KeyboardFocus::Surface(surface) => Some(Cow::Borrowed(surface)),
            KeyboardFocus::X11(window) => window.wl_surface().map(Cow::Owned),
        }
    }

    fn same_client_as(&self, object_id: &ObjectId) -> bool {
        match self {
            KeyboardFocus::Surface(surface) => surface.same_client_as(object_id),
            KeyboardFocus::X11(window) => window.same_client_as(object_id),
        }
    }
}

impl KeyboardTarget<Pila> for KeyboardFocus {
    fn enter(
        &self,
        seat: &Seat<Pila>,
        data: &mut Pila,
        keys: Vec<KeysymHandle<'_>>,
        serial: Serial,
    ) {
        if data.refused_while_locked(self.surface().as_ref(), "keyboard focus") {
            return;
        }
        data.keyboard_entered(self.surface().as_ref(), serial);
        match self {
            KeyboardFocus::Surface(surface) => {
                KeyboardTarget::enter(surface, seat, data, keys, serial)
            }
            KeyboardFocus::X11(window) => KeyboardTarget::enter(window, seat, data, keys, serial),
        }
        // Smithay gave the surface the text input: a lock surface doesn't
        // get it, so the input method never sees, nor types into, the lock
        // screen (`input_method.rs`).
        if data.is_locked() {
            let text_input = seat.text_input();
            // A `leave` only after the `enter` Smithay sent, as it does.
            if seat.input_method().has_instance() || text_input.compositor_input_method() {
                text_input.leave();
            }
            text_input.set_focus(None);
        }
    }

    fn leave(&self, seat: &Seat<Pila>, data: &mut Pila, serial: Serial) {
        match self {
            KeyboardFocus::Surface(surface) => KeyboardTarget::leave(surface, seat, data, serial),
            KeyboardFocus::X11(window) => KeyboardTarget::leave(window, seat, data, serial),
        }
    }

    fn key(
        &self,
        seat: &Seat<Pila>,
        data: &mut Pila,
        key: KeysymHandle<'_>,
        state: KeyState,
        serial: Serial,
        time: InputTime,
    ) {
        if data.refused_while_locked(self.surface().as_ref(), "keyboard focus") {
            return;
        }
        match self {
            KeyboardFocus::Surface(surface) => {
                KeyboardTarget::key(surface, seat, data, key, state, serial, time)
            }
            KeyboardFocus::X11(window) => {
                KeyboardTarget::key(window, seat, data, key, state, serial, time)
            }
        }
    }

    fn key_repeat(
        &self,
        seat: &Seat<Pila>,
        data: &mut Pila,
        key: KeysymHandle<'_>,
        serial: Serial,
        time: InputTime,
    ) {
        if data.refused_while_locked(self.surface().as_ref(), "keyboard focus") {
            return;
        }
        match self {
            KeyboardFocus::Surface(surface) => {
                KeyboardTarget::key_repeat(surface, seat, data, key, serial, time)
            }
            KeyboardFocus::X11(window) => {
                KeyboardTarget::key_repeat(window, seat, data, key, serial, time)
            }
        }
    }

    fn modifiers(
        &self,
        seat: &Seat<Pila>,
        data: &mut Pila,
        modifiers: ModifiersState,
        serial: Serial,
    ) {
        if data.refused_while_locked(self.surface().as_ref(), "keyboard focus") {
            return;
        }
        match self {
            KeyboardFocus::Surface(surface) => {
                KeyboardTarget::modifiers(surface, seat, data, modifiers, serial)
            }
            KeyboardFocus::X11(window) => {
                KeyboardTarget::modifiers(window, seat, data, modifiers, serial)
            }
        }
    }
}

/// What the pointer can be focused on: a surface, or nothing at all (an X11
/// window Xwayland hasn't given a surface yet, when a popup grab hands it
/// the pointer: there's nothing to point at, and events to it go nowhere).
#[derive(Debug, Clone, PartialEq)]
pub enum PointerFocus {
    Surface(WlSurface),
    Nothing,
}

impl PointerFocus {
    pub fn surface(&self) -> Option<&WlSurface> {
        match self {
            PointerFocus::Surface(surface) => Some(surface),
            PointerFocus::Nothing => None,
        }
    }

    /// The surface to send an event to: none for `Nothing`, nor while the
    /// session is locked for one that isn't a lock surface (refused).
    fn target(&self, data: &mut Pila) -> Option<WlSurface> {
        let surface = self.surface()?;
        (!data.refused_while_locked(Some(surface), "pointer focus")).then(|| surface.clone())
    }
}

impl From<WlSurface> for PointerFocus {
    fn from(surface: WlSurface) -> Self {
        PointerFocus::Surface(surface)
    }
}

/// Popup grabs give the pointer to what has the keyboard.
impl From<KeyboardFocus> for PointerFocus {
    fn from(focus: KeyboardFocus) -> Self {
        focus
            .surface()
            .map_or(PointerFocus::Nothing, PointerFocus::Surface)
    }
}

impl IsAlive for PointerFocus {
    fn alive(&self) -> bool {
        self.surface().is_some_and(IsAlive::alive)
    }
}

impl WaylandFocus for PointerFocus {
    fn wl_surface(&self) -> Option<Cow<'_, WlSurface>> {
        self.surface().map(Cow::Borrowed)
    }

    fn same_client_as(&self, object_id: &ObjectId) -> bool {
        self.surface()
            .is_some_and(|surface| surface.same_client_as(object_id))
    }
}

/// Every event but `leave` goes through `target`.
macro_rules! pointer_events {
    ($($method:ident($event:ty)),* $(,)?) => {
        $(
            fn $method(&self, seat: &Seat<Pila>, data: &mut Pila, event: $event) {
                if let Some(surface) = self.target(data) {
                    PointerTarget::<Pila>::$method(&surface, seat, data, event);
                }
            }
        )*
    };
}

impl PointerTarget<Pila> for PointerFocus {
    pointer_events! {
        enter(&MotionEvent),
        motion(&MotionEvent),
        relative_motion(&RelativeMotionEvent),
        button(&ButtonEvent),
        axis(AxisFrame),
        gesture_swipe_begin(&GestureSwipeBeginEvent),
        gesture_swipe_update(&GestureSwipeUpdateEvent),
        gesture_swipe_end(&GestureSwipeEndEvent),
        gesture_pinch_begin(&GesturePinchBeginEvent),
        gesture_pinch_update(&GesturePinchUpdateEvent),
        gesture_pinch_end(&GesturePinchEndEvent),
        gesture_hold_begin(&GestureHoldBeginEvent),
        gesture_hold_end(&GestureHoldEndEvent),
    }

    fn frame(&self, seat: &Seat<Pila>, data: &mut Pila) {
        if let Some(surface) = self.target(data) {
            PointerTarget::<Pila>::frame(&surface, seat, data);
        }
    }

    fn leave(&self, seat: &Seat<Pila>, data: &mut Pila, serial: Serial, time: InputTime) {
        if let Some(surface) = self.surface() {
            PointerTarget::<Pila>::leave(surface, seat, data, serial, time);
        }
    }
}

/// A drag's offer to what's under the pointer. An X11 window takes a drag
/// through XDND, which Smithay's window manager speaks for it (`X11Surface`'s
/// `DndFocus`), not through its surface: Xwayland passes no Wayland drag
/// on to its apps. Its offer keeps the window, for the
/// drag's leave and drop wherever the pointer is then. `None` for a drag it
/// isn't offered: one from its own X server, which X carries between its
/// windows itself (the window manager hides its proxy for Wayland windows
/// while the pointer is over X's), or one it doesn't take (no `XdndAware`).
#[derive(Debug)]
pub enum DndOffer<S: Source> {
    Wayland(WlOfferData<S>),
    X11(Box<X11Surface>, Option<XwmOfferData<S>>),
}

impl<S: Source> OfferData for DndOffer<S> {
    fn disable(&self) {
        match self {
            DndOffer::Wayland(offer) => offer.disable(),
            DndOffer::X11(_, offer) => offer.iter().for_each(OfferData::disable),
        }
    }

    fn drop(&self) {
        match self {
            DndOffer::Wayland(offer) => OfferData::drop(offer),
            DndOffer::X11(_, offer) => offer.iter().for_each(OfferData::drop),
        }
    }

    fn validated(&self) -> bool {
        match self {
            DndOffer::Wayland(offer) => offer.validated(),
            DndOffer::X11(_, offer) => offer.as_ref().is_some_and(OfferData::validated),
        }
    }
}

impl PointerFocus {
    /// The X11 window this is the surface of, if it is one's.
    fn x11_window(&self, data: &Pila) -> Option<X11Surface> {
        let window = data.window_for_surface(self.surface()?)?;
        window.x11_surface().cloned()
    }
}

/// A drag over a surface, or over an X11 window through XDND (`DndOffer`):
/// refused like any pointer event while locked.
impl DndFocus<Pila> for PointerFocus {
    type OfferData<S: Source> = DndOffer<S>;

    fn enter<S: Source>(
        &self,
        data: &mut Pila,
        dh: &DisplayHandle,
        source: Arc<S>,
        seat: &Seat<Pila>,
        location: Point<f64, Logical>,
        serial: &Serial,
    ) -> Option<Self::OfferData<S>> {
        let surface = self.target(data)?;
        if let Some(window) = self.x11_window(data) {
            let offer = DndFocus::enter(&window, data, dh, source, seat, location, serial);
            return Some(DndOffer::X11(Box::new(window), offer));
        }
        DndFocus::enter(&surface, data, dh, source, seat, location, serial).map(DndOffer::Wayland)
    }

    fn motion<S: Source>(
        &self,
        data: &mut Pila,
        offer: Option<&mut Self::OfferData<S>>,
        seat: &Seat<Pila>,
        location: Point<f64, Logical>,
        time: InputTime,
    ) {
        let Some(surface) = self.target(data) else {
            return;
        };
        match offer {
            Some(DndOffer::X11(window, offer)) => {
                DndFocus::motion(&**window, data, offer.as_mut(), seat, location, time);
            }
            Some(DndOffer::Wayland(offer)) => {
                DndFocus::motion(&surface, data, Some(offer), seat, location, time);
            }
            None => DndFocus::motion(
                &surface,
                data,
                None::<&mut WlOfferData<S>>,
                seat,
                location,
                time,
            ),
        }
    }

    fn leave<S: Source>(
        &self,
        data: &mut Pila,
        offer: Option<&mut Self::OfferData<S>>,
        seat: &Seat<Pila>,
    ) {
        match offer {
            Some(DndOffer::X11(window, offer)) => {
                DndFocus::leave(&**window, data, offer.as_mut(), seat);
            }
            Some(DndOffer::Wayland(offer)) => {
                if let Some(surface) = self.surface() {
                    DndFocus::leave(surface, data, Some(offer), seat);
                }
            }
            None => {
                if let Some(surface) = self.surface() {
                    DndFocus::leave(surface, data, None::<&mut WlOfferData<S>>, seat);
                }
            }
        }
    }

    fn drop<S: Source>(
        &self,
        data: &mut Pila,
        offer: Option<&mut Self::OfferData<S>>,
        seat: &Seat<Pila>,
    ) {
        let Some(surface) = self.target(data) else {
            return;
        };
        match offer {
            Some(DndOffer::X11(window, offer)) => {
                DndFocus::drop(&**window, data, offer.as_mut(), seat);
            }
            Some(DndOffer::Wayland(offer)) => DndFocus::drop(&surface, data, Some(offer), seat),
            None => DndFocus::drop(&surface, data, None::<&mut WlOfferData<S>>, seat),
        }
    }
}
