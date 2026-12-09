//! What pila-settings knows of Pila's config, apart from its window: the
//! keys and what they take (`schema`), the user's file edited in place
//! (`document`), checked and written (`save`), Pila's socket (`ipc`), the
//! window's size (`window_size`), and the choices the system offers
//! (`xkb`, `keyboard`, `cursors`, `actions`), the bindings in effect
//! (`bindings`) and the monitors connected (`outputs`).

pub mod actions;
pub mod bindings;
pub mod cursors;
pub mod document;
pub mod ipc;
pub mod keyboard;
pub mod outputs;
pub mod save;
pub mod schema;
pub mod window_size;
pub mod xkb;
