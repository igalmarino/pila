//! The programs a binding's or `autostart`'s command line runs
//! (`missing_program::programs`), read from the config at every load: any
//! text, quotes left open and operators anywhere included, without a panic,
//! and only words written out (no expansion's).
#![no_main]

use libfuzzer_sys::fuzz_target;
use pila::missing_program::programs;

fuzz_target!(|command: &str| {
    for program in programs(command) {
        assert!(
            !program.contains(['$', '`']),
            "{command:?} gave {program:?}, which the shell would expand"
        );
    }
});
