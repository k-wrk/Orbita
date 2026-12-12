#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    orbita::fuzzing::pg_placeholders(data);
});
