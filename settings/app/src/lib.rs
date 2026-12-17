//! The window of pila-settings and its pages, a library for the binary
//! (`main.rs`: its arguments, the application) and for the page tests
//! (`tests/pages.rs`), which build each page against a headless Pila and
//! change its rows as a person would.

pub mod displays_page;
pub mod i18n;
pub mod keyboard_page;
pub mod monitors;
pub mod pages;
pub mod rebuilt;
pub mod rows;
pub mod rules_page;
pub mod search;
pub mod shortcuts_page;
pub mod store;
pub mod window;
