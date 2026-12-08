//! The screen shares remembered for apps, `screen-shares.json`
//! (`screen_grants::parse_store`), which anything may have written: read
//! without a panic, and a store read saves and reads back the same.
#![no_main]

use libfuzzer_sys::fuzz_target;
use pila::screen_grants::parse_store;

fuzz_target!(|text: &str| {
    let Ok(store) = parse_store(text) else {
        return;
    };
    let saved = serde_json::json!({ "grants": store }).to_string();
    let read = parse_store(&saved).expect("a store saved reads back");
    assert_eq!(read, store, "{text:?} saved as {saved:?} reads back otherwise");
});
