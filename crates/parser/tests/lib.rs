use bytes::Bytes;
use insta::assert_debug_snapshot;
use onenote_parser::Parser;
use onenote_parser::contents::{Content, OutlineElement, OutlineItem, TextHyperlink};
use onenote_parser::encryption::{Password, PasswordRequest};
use onenote_parser::errors::ErrorKind;
use onenote_parser::fs::native_fs::NativeFs;
use onenote_parser::fs::{FileSource, FileSystem};
use onenote_parser::section::{Section, SectionEntry};
use std::io;
use std::io::Read;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use typed_path::{TypedPath, TypedPathBuf};
use yare::parameterized;

fn tp(s: &str) -> TypedPath<'_> {
    TypedPath::derive(s)
}

#[test]
fn test_parse_section() {
    let path = tp("tests/samples/New Section 1.one");

    let parser = Parser::new();
    assert_debug_snapshot!(parser.parse_section(path).unwrap());
}

#[test]
fn test_parse_notebook() {
    let path = tp("tests/samples/Open Notebook.onetoc2");

    let parser = Parser::new();
    assert_debug_snapshot!(parser.parse_notebook(path).unwrap());
}

#[test]
fn test_parse_notebook_new() {
    let path = tp("tests/samples/non-legacy/Open Notebook.onetoc2");

    let parser = Parser::new();
    assert_debug_snapshot!(parser.parse_notebook(path).unwrap());
}

/// Regression test for parsing a `.onetoc2` exported from OneNote Desktop after copying pages
/// between sections. Such files describe their table of contents using object revisions
/// (`ObjectRevisionWithRefCountFNDX`, [MS-ONESTORE] 2.5.13) that inherit their GUID from a
/// dependency revision's global ID table via `GlobalIdTableEntry2FNDX` ([MS-ONESTORE] 2.5.11).
/// The parser used to reject those nodes outright. See issue #31.
#[test]
fn test_parse_notebook_object_revision() {
    let path = tp("tests/samples/object-revision/Open Notebook.onetoc2");

    let parser = Parser::new();
    assert_debug_snapshot!(parser.parse_notebook(path).unwrap());
}

#[test]
fn test_parse_section_with_image_missing_last_modified() {
    let path = tp("tests/samples/Schnelle Notizen.one");

    let parser = Parser::new();
    assert_debug_snapshot!(parser.parse_section(path).unwrap());
}

#[test]
fn test_readme_example_parse_notebook() {
    let parser = Parser::new();
    let notebook = parser
        .parse_notebook(tp("tests/samples/Open Notebook.onetoc2"))
        .unwrap();

    assert!(!notebook.entries().is_empty());
}

#[test]
fn file_identity_survives_section_rename() {
    let original = "tests/samples/New Section 1.one";
    let temp = tempfile::tempdir().unwrap();
    let renamed = temp.path().join("Renamed Section.one");
    std::fs::copy(original, &renamed).unwrap();

    let parser = Parser::new();
    let original = parser.parse_section(tp(original)).unwrap();
    let renamed = parser.parse_section(tp(renamed.to_str().unwrap())).unwrap();

    assert_eq!(original.file_identity(), renamed.file_identity());
    assert_eq!(original.file_identity().to_string().len(), 36);
}

#[test]
fn notebook_entries_expose_distinct_file_identities() {
    let notebook = Parser::new()
        .parse_notebook(tp(
            "tests/samples/joplin/Notebook created on OneNote App/Abrir Bloco de Anotações.onetoc2",
        ))
        .unwrap();

    let group = notebook
        .entries()
        .iter()
        .find_map(|entry| match entry {
            SectionEntry::SectionGroup(group) => Some(group),
            SectionEntry::Section(_) | SectionEntry::LockedSection(_) => None,
        })
        .expect("public fixture should contain a section group");

    assert_ne!(notebook.file_identity(), group.file_identity());
    assert!(group.entries().iter().all(|entry| match entry {
        SectionEntry::Section(section) => section.file_identity() != group.file_identity(),
        SectionEntry::SectionGroup(child) => child.file_identity() != group.file_identity(),
        SectionEntry::LockedSection(section) => section.file_identity() != group.file_identity(),
    }));
}

#[test]
fn password_provider_is_not_asked_for_unencrypted_sections() {
    let calls = Arc::new(AtomicU32::new(0));
    let parser = Parser::new().with_password_provider({
        let calls = calls.clone();
        move |_: &PasswordRequest<'_>| {
            calls.fetch_add(1, Ordering::SeqCst);
            Some(Password::new("unused"))
        }
    });

    let notebook = parser
        .parse_notebook(tp("tests/samples/Open Notebook.onetoc2"))
        .unwrap();

    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(notebook.entries().iter().all(|entry| match entry {
        SectionEntry::Section(section) => !section.is_encrypted(),
        SectionEntry::SectionGroup(_) => true,
        SectionEntry::LockedSection(_) => false,
    }));
}

const ENCRYPTED_NOTEBOOK: &str = "tests/samples/encrypted/Open Notebook.onetoc2";
const ENCRYPTED_SECTION: &str = "tests/samples/encrypted/Encrypted.one";

/// Supplies the throwaway passwords of the sections in `tests/samples/encrypted`.
fn sample_password(request: &PasswordRequest<'_>) -> Option<Password> {
    let password = if request.file.ends_with("Enc2.one") {
        "password2"
    } else {
        "password"
    };
    (request.attempt == 0).then(|| Password::new(password))
}

#[test]
fn test_parse_encrypted_notebook() {
    let path = tp(ENCRYPTED_NOTEBOOK);

    let parser = Parser::new().with_password_provider(sample_password);
    assert_debug_snapshot!(parser.parse_notebook(path).unwrap());
}

#[test]
fn encrypted_section_decrypts_images_and_attachments() {
    let encrypted = Parser::new()
        .with_password("password")
        .parse_section(tp(ENCRYPTED_SECTION))
        .unwrap();
    let unencrypted = Parser::new()
        .parse_section(tp("tests/samples/encrypted/Not encrypted.one"))
        .unwrap();

    let data = FileData::collect(&encrypted);
    let unencrypted_data = FileData::collect(&unencrypted);

    assert!(encrypted.is_encrypted());
    assert_eq!(data.images.len(), 1);
    assert!(data.images[0].starts_with(b"\x89PNG\r\n\x1a\n"));
    assert_eq!(data.images, unencrypted_data.images);
    assert_eq!(
        data.files,
        [(
            "sample_enc.txt".to_owned(),
            b"Some sample attachment\nin the encrypted section\n".to_vec()
        )]
    );
}

#[test]
fn encrypted_section_requires_password() {
    let err = Parser::new()
        .parse_section(tp(ENCRYPTED_SECTION))
        .unwrap_err();

    assert!(matches!(
        err.kind(),
        ErrorKind::PasswordRequired { file } if file.ends_with("Encrypted.one")
    ));
}

#[test]
fn encrypted_section_rejects_incorrect_password() {
    let err = Parser::new()
        .with_password("password2")
        .parse_section(tp(ENCRYPTED_SECTION))
        .unwrap_err();

    assert!(matches!(
        err.kind(),
        ErrorKind::IncorrectPassword { file } if file.ends_with("Encrypted.one")
    ));
}

#[test]
fn password_provider_is_asked_again_after_incorrect_password() {
    let attempts = Arc::new(Mutex::new(Vec::new()));
    let parser = Parser::new().with_password_provider({
        let attempts = attempts.clone();
        move |request: &PasswordRequest<'_>| {
            attempts.lock().unwrap().push(request.attempt);
            ["password", "password2"]
                .get(request.attempt as usize)
                .map(|password| Password::new(*password))
        }
    });

    let section = parser
        .parse_section(tp("tests/samples/encrypted/Enc2.one"))
        .unwrap();

    assert!(section.is_encrypted());
    assert_eq!(*attempts.lock().unwrap(), [0, 1]);
}

#[test]
fn notebook_returns_locked_sections_without_password() {
    let notebook = Parser::new()
        .parse_notebook(tp(ENCRYPTED_NOTEBOOK))
        .unwrap();

    let entries: Vec<_> = notebook
        .entries()
        .iter()
        .map(|entry| match entry {
            SectionEntry::Section(section) => format!("section {}", section.display_name()),
            SectionEntry::LockedSection(section) => format!("locked {}", section.display_name()),
            SectionEntry::SectionGroup(group) => format!("group {}", group.display_name()),
        })
        .collect();

    assert_eq!(
        entries,
        ["section Not encrypted", "locked Encrypted", "locked Enc2"]
    );
}

/// The images and embedded files of the outlines of a section.
#[derive(Default)]
struct FileData {
    images: Vec<Vec<u8>>,
    files: Vec<(String, Vec<u8>)>,
}

impl FileData {
    fn collect(section: &Section) -> Self {
        let mut data = Self::default();
        for page in section
            .page_series()
            .iter()
            .flat_map(|series| series.pages())
        {
            for outline in page
                .contents()
                .iter()
                .filter_map(|content| content.outline())
            {
                data.collect_outline(outline.items());
            }
        }
        data
    }

    fn collect_outline(&mut self, items: &[OutlineItem]) {
        for item in items {
            match item {
                OutlineItem::Element(element) => self.collect_element(element),
                OutlineItem::Group(group) => self.collect_outline(group.outlines()),
            }
        }
    }

    fn collect_element(&mut self, element: &OutlineElement) {
        for content in element.contents() {
            let mut data = Vec::new();
            match content {
                Content::Image(image) => {
                    image.read().unwrap().read_to_end(&mut data).unwrap();
                    self.images.push(data);
                }
                Content::EmbeddedFile(file) => {
                    file.read().read_to_end(&mut data).unwrap();
                    self.files.push((file.filename().to_owned(), data));
                }
                _ => {}
            }
        }
        self.collect_outline(element.children());
    }
}

#[test]
fn test_parse_section_handwriting_recognition() {
    let path = tp("tests/samples/handwriting_recognition.one");

    let parser = Parser::new();
    assert_debug_snapshot!(parser.parse_section(path).unwrap());
}

#[test]
fn test_onenote_2016_parse_notebook() {
    let path = tp("tests/samples/onenote-2016/OneWithFileData.one");
    let parser = Parser::new();

    assert_debug_snapshot!(parser.parse_section(path).unwrap())
}

#[parameterized(
    checkboxes_and_unicode = { "checkboxes_and_unicode.one" },
    math = { "Math.one" },
    onenote_desktop = { "onenote_desktop.one" },
    quick_notes = { "aaa/Quick Notes.one" },
    audio_test = { "audio-test/Quick Notes.one" },
    hyperlink_is_broken = { "hyperlink_is_broken/Quick Notes.one" },
    subsections_subpages = { "Notebook with subsections and subpages/Section 1.one" },
    notebook_with_chinese_char_on_link = { "notebook_with_chinese_char_on_link/Quick Notes.one" },
    simple_notebook = { "Simple notebook/Quick Notes.one" },
    new_section = { "new_section.one" },
    scaled_ink = { "scaled_ink.one" },
    desktop_missing_ink = { "desktop_missing_ink.one" }
)]
fn test_onenote_joplin_examples_section(path: &str) {
    let parser = Parser::new();
    let full = format!("tests/samples/joplin/{path}");
    assert_debug_snapshot!(parser.parse_section(tp(&full)).unwrap());
}

#[parameterized(
    default_edited = { "default-edited/Открыть записную книжку.onetoc2" },
    onenote_app = { "Notebook created on OneNote App/Abrir Bloco de Anotações.onetoc2" }
)]
fn test_onenote_joplin_examples_notebook(path: &str) {
    let parser = Parser::new();
    let full = format!("tests/samples/joplin/{path}");
    assert_debug_snapshot!(parser.parse_notebook(tp(&full)).unwrap());
}

/// Crafted sections that used to overflow the stack or exhaust memory must be
/// rejected with a normal error.
#[parameterized(
    file_node_list_cycle = { "file-node-list-cycle.one", "is referenced more than once" },
    transaction_log_cycle = { "transaction-log-cycle.one", "transaction log fragments form a cycle" },
)]
fn test_malformed_section_is_rejected(path: &str, message: &str) {
    let full = format!("tests/samples/malformed/{path}");
    let error = Parser::new().parse_section(tp(&full)).unwrap_err();
    assert!(
        error.to_string().contains(message),
        "unexpected error: {error}"
    );
}

/// A cycle within one page's outline fails only that page: the page is skipped
/// with a warning and the rest of the section is kept.
#[test]
fn test_outline_cycle_skips_the_page() {
    let section = Parser::new()
        .parse_section(tp("tests/samples/malformed/outline-self-cycle.one"))
        .unwrap();
    let skipped = section
        .report()
        .warnings()
        .iter()
        .filter(|warning| warning.message().contains("could not be parsed"))
        .collect::<Vec<_>>();
    assert_eq!(skipped.len(), 1, "warnings: {:?}", section.report());
    assert!(
        skipped[0]
            .message()
            .contains("is referenced more than once"),
        "unexpected warning: {}",
        skipped[0].message()
    );
}

#[test]
fn test_structured_hyperlinks_from_public_fixture() {
    let section = Parser::new()
        .parse_section(tp(
            "tests/samples/joplin/notebook_with_chinese_char_on_link/Quick Notes.one",
        ))
        .unwrap();
    let mut links = Vec::new();
    for page in section
        .page_series()
        .iter()
        .flat_map(|series| series.pages())
    {
        for outline in page
            .contents()
            .iter()
            .filter_map(|content| content.outline())
        {
            collect_outline_links(outline.items(), &mut links);
        }
    }

    assert!(links.len() >= 2);
    assert!(
        links
            .iter()
            .any(|link| link.target().starts_with("onenote:"))
    );
    assert!(
        links
            .iter()
            .any(|link| link.target().starts_with("https://"))
    );
    assert!(links.iter().all(|link| link.start() < link.end()));
}

fn collect_outline_links(items: &[OutlineItem], output: &mut Vec<TextHyperlink>) {
    for item in items {
        match item {
            OutlineItem::Element(element) => collect_element_links(element, output),
            OutlineItem::Group(group) => collect_outline_links(group.outlines(), output),
        }
    }
}

fn collect_element_links(element: &OutlineElement, output: &mut Vec<TextHyperlink>) {
    for content in element.contents() {
        if let Content::RichText(text) = content {
            output.extend(text.hyperlinks());
        }
    }
    collect_outline_links(element.children(), output);
}

// ---------------------------------------------------------------------------
// Lazy-source coverage
// ---------------------------------------------------------------------------
//
// Mirrors a hypothetical WASM consumer that holds the file's bytes elsewhere
// (e.g. a JS Blob) and only serves them on demand: `as_bytes()` returns
// `None`, so the parser exercises the `read_at`-only path in Reader and
// FileBlob. We then assert that the parsed output is byte-for-byte identical
// to the eager (NativeFs / mmap) path against the same fixtures.

/// A [`FileSource`] that holds the buffer but refuses to expose it via
/// `as_bytes`, forcing every read through `read_at`.
struct LazyBytesSource(Bytes);

impl FileSource for LazyBytesSource {
    fn byte_length(&self) -> u64 {
        self.0.len() as u64
    }

    fn read_at(&self, offset: u64, len: usize) -> Result<Bytes, io::Error> {
        let start = offset as usize;
        let end = start.checked_add(len).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "LazyBytesSource overflow")
        })?;
        if end > self.0.len() {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "LazyBytesSource read past end",
            ));
        }
        Ok(self.0.slice(start..end))
    }
    // Deliberately no `as_bytes` override — uses the trait default (`None`).
}

/// A `FileSystem` that delegates everything to [`NativeFs`] except
/// `open_file`, which wraps the file contents in a [`LazyBytesSource`].
#[derive(Clone, Copy)]
struct LazyFs;

impl FileSystem for LazyFs {
    fn is_directory(&self, path: TypedPath) -> io::Result<bool> {
        NativeFs {}.is_directory(path)
    }
    fn read_dir(&self, path: TypedPath) -> io::Result<Vec<TypedPathBuf>> {
        NativeFs {}.read_dir(path)
    }
    fn read_file(&self, path: TypedPath) -> io::Result<Vec<u8>> {
        NativeFs {}.read_file(path)
    }
    fn write_file(&self, path: TypedPath, data: &[u8]) -> io::Result<()> {
        NativeFs {}.write_file(path, data)
    }
    fn stream_to_file(&self, path: TypedPath, reader: &mut dyn io::Read) -> io::Result<()> {
        NativeFs {}.stream_to_file(path, reader)
    }
    fn make_dir(&self, path: TypedPath) -> io::Result<()> {
        NativeFs {}.make_dir(path)
    }
    fn canonicalize(&self, path: TypedPath) -> io::Result<TypedPathBuf> {
        NativeFs {}.canonicalize(path)
    }
    fn exists(&self, path: TypedPath) -> io::Result<bool> {
        NativeFs {}.exists(path)
    }
    fn open_file(&self, path: TypedPath) -> io::Result<Arc<dyn FileSource>> {
        let bytes = Bytes::from(self.read_file(path)?);
        Ok(Arc::new(LazyBytesSource(bytes)))
    }
}

#[parameterized(
    checkboxes_and_unicode = { "checkboxes_and_unicode.one" },
    math = { "Math.one" },
    onenote_desktop = { "onenote_desktop.one" },
    quick_notes = { "aaa/Quick Notes.one" },
    audio_test = { "audio-test/Quick Notes.one" },
    hyperlink_is_broken = { "hyperlink_is_broken/Quick Notes.one" },
    subsections_subpages = { "Notebook with subsections and subpages/Section 1.one" },
    notebook_with_chinese_char_on_link = { "notebook_with_chinese_char_on_link/Quick Notes.one" },
    simple_notebook = { "Simple notebook/Quick Notes.one" },
    new_section = { "new_section.one" },
    scaled_ink = { "scaled_ink.one" },
    desktop_missing_ink = { "desktop_missing_ink.one" }
)]
fn test_lazy_source_section_matches_eager(path: &str) {
    let full = format!("tests/samples/joplin/{path}");
    let eager = Parser::new().parse_section(tp(&full)).unwrap();
    let lazy = Parser::new_with_fs(LazyFs)
        .parse_section(tp(&full))
        .unwrap();
    assert_eq!(format!("{:#?}", eager), format!("{:#?}", lazy));
}

#[parameterized(
    default_edited = { "default-edited/Открыть записную книжку.onetoc2" },
    onenote_app = { "Notebook created on OneNote App/Abrir Bloco de Anotações.onetoc2" }
)]
fn test_lazy_source_notebook_matches_eager(path: &str) {
    let full = format!("tests/samples/joplin/{path}");
    let eager = Parser::new().parse_notebook(tp(&full)).unwrap();
    let lazy = Parser::new_with_fs(LazyFs)
        .parse_notebook(tp(&full))
        .unwrap();
    assert_eq!(format!("{:#?}", eager), format!("{:#?}", lazy));
}

#[test]
fn test_lazy_source_encrypted_section_matches_eager() {
    let eager = Parser::new()
        .with_password("password")
        .parse_section(tp(ENCRYPTED_SECTION))
        .unwrap();
    let lazy = Parser::new_with_fs(LazyFs)
        .with_password("password")
        .parse_section(tp(ENCRYPTED_SECTION))
        .unwrap();
    assert_eq!(format!("{:#?}", eager), format!("{:#?}", lazy));
}
