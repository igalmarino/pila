//! What pila-settings knows of Pila's config, apart from its window: the
//! keys and what they take (`schema`), the user's file edited in place
//! (`document`), checked and written (`save`), Pila's socket (`ipc`), and
//! the choices the system offers (`xkb`, `cursors`, `actions`).

pub mod actions;
pub mod cursors;
pub mod document;
pub mod ipc;
pub mod keyboard;
pub mod save;
pub mod schema;
pub mod xkb;
