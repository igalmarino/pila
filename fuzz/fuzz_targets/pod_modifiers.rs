//! A format a screen share's consumer offers through PipeWire, as a SPA pod
//! (`screencast_buffers::format_modifiers`, which walks it with libspa's
//! deserializer): any bytes, as long as their header's size fits them, read
//! without a panic or a bad read (run under AddressSanitizer, as
//! `cargo fuzz` does).
#![no_main]

use libfuzzer_sys::fuzz_target;
use pila::screencast_buffers::format_modifiers;
use pipewire::spa::pod::Pod;

fuzz_target!(|data: &[u8]| {
    // Aligned as PipeWire's pods are (libspa reads the header in place).
    let mut words = vec![0u64; data.len().div_ceil(8)];
    let bytes: &mut [u8] = bytemuck_bytes(&mut words);
    bytes[..data.len()].copy_from_slice(data);
    let Some(pod) = Pod::from_bytes(&bytes[..data.len()]) else {
        return;
    };
    let _ = format_modifiers(pod);
});

/// `words` as bytes.
fn bytemuck_bytes(words: &mut [u64]) -> &mut [u8] {
    let len = std::mem::size_of_val(words);
    // SAFETY: u64s are plain bytes, and the slice is borrowed for as long.
    unsafe { std::slice::from_raw_parts_mut(words.as_mut_ptr().cast(), len) }
}
