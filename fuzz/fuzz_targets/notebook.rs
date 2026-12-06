#![no_main]

use libfuzzer_sys::fuzz_target;
use onenote_parser::Parser;
use std::path::PathBuf;
use std::sync::OnceLock;
use typed_path::TypedPath;

/// A directory private to this fuzzer process.
///
/// `parse_notebook` only reads from the file system, so the input is written
/// to a `.onetoc2` file with no sibling sections. That still exercises the
/// table-of-contents parsing.
fn work_dir() -> &'static PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("onenote-fuzz-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create fuzz work dir");
        dir
    })
}

fuzz_target!(|data: &[u8]| {
    let path = work_dir().join("fuzz.onetoc2");
    std::fs::write(&path, data).expect("write fuzz input");

    let path = path.to_str().expect("temp dir path is UTF-8");
    let _ = Parser::new().parse_notebook(TypedPath::derive(path));
});
