#![no_main]

//! Structure-aware target: decodes the input into an object graph instead of
//! a file, so that object references point at existing objects. See
//! `onenote_parser::fuzzing`.
//!
//! Seed the corpus from the test samples first:
//! `cargo test -p onenote_parser --lib fuzzing::tests::write_seed_corpus -- --ignored`

use libfuzzer_sys::{fuzz_mutator, fuzz_target, fuzzer_mutate};

fuzz_target!(|data: &[u8]| {
    onenote_parser::fuzzing::parse_object_graph(data);
});

fuzz_mutator!(|data: &mut [u8], size: usize, max_size: usize, seed: u32| {
    // Every other mutation points a reference at another object, which
    // libFuzzer's byte-level mutations rarely do.
    if seed % 2 == 0 && onenote_parser::fuzzing::mutate_reference(&mut data[..size], seed / 2) {
        return size;
    }

    fuzzer_mutate(data, size, max_size)
});
