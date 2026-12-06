#![no_main]

use libfuzzer_sys::fuzz_target;
use onenote_parser::Parser;
use typed_path::TypedPath;

fuzz_target!(|data: &[u8]| {
    let _ = Parser::new().parse_section_buffer(data, TypedPath::derive("fuzz.one"));
});
