use bytes::Bytes;
use insta::assert_debug_snapshot;
use onenote_parser::Parser;
use onenote_parser::contents::{Content, OutlineElement, OutlineItem, TextHyperlink};
use onenote_parser::fs::native_fs::NativeFs;
use onenote_parser::fs::{FileSource, FileSystem};
use onenote_parser::page::{RuleLineKind, RuleLines};
use onenote_parser::property::common::{Color, ColorRef};
use onenote_parser::section::SectionEntry;
use std::io;
use std::sync::Arc;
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
            SectionEntry::Section(_) => None,
        })
        .expect("public fixture should contain a section group");

    assert_ne!(notebook.file_identity(), group.file_identity());
    assert!(group.entries().iter().all(|entry| match entry {
        SectionEntry::Section(section) => section.file_identity() != group.file_identity(),
        SectionEntry::SectionGroup(child) => child.file_identity() != group.file_identity(),
    }));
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
fn test_parse_section_page_backgrounds() {
    let path = tp("tests/samples/page-backgrounds.one");

    let parser = Parser::new();
    assert_debug_snapshot!(parser.parse_section(path).unwrap());
}

/// A line set as OneNote's `GetPageContent` XML reports it: spacing in points
/// and the colour as `#RRGGBB`.
type Lines = Option<(f32, &'static str)>;

/// (title, page colour, horizontal lines, vertical grid lines, margin line colour)
type Expected = (
    &'static str,
    Option<&'static str>,
    Lines,
    Lines,
    Option<&'static str>,
);

fn hex(color: Color) -> String {
    assert_eq!(color.alpha(), 0xff);
    format!("#{:02X}{:02X}{:02X}", color.r(), color.g(), color.b())
}

fn lines_of(lines: Option<&RuleLines>, kind: RuleLineKind) -> Option<(f32, String)> {
    let lines = lines.filter(|lines| lines.kind() == kind)?;
    // Spacing is stored in half-inch increments.
    Some((lines.spacing().unwrap() * 36.0, hex(lines.color().unwrap())))
}

/// The expected values are OneNote's own `PageSettings` for each page of the
/// sample, read with the OneNote COM API (`GetPageContent`).
#[test]
fn test_page_backgrounds_match_onenote() {
    let section = Parser::new()
        .parse_section(tp("tests/samples/page-backgrounds.one"))
        .unwrap();
    let pages: Vec<_> = section
        .page_series()
        .iter()
        .flat_map(|series| series.pages())
        .collect();
    assert_eq!(pages.len(), 16);

    const BLUE: &str = "#CAEBFD";
    const RED: &str = "#FF5050";
    #[rustfmt::skip]
    let expected: [Expected; 16] = [
        ("01 none", None, None, None, None),
        ("02 rule lines size 1 (13.43 pt)", None, Some((13.427715, BLUE)), None, Some(RED)),
        ("03 rule lines size 2 (23.76 pt)", None, Some((23.76, BLUE)), None, Some(RED)),
        ("04 rule lines size 3 (33.12 pt)", None, Some((33.12, BLUE)), None, Some(RED)),
        ("05 rule lines size 4 (46.80 pt)", None, Some((46.8, BLUE)), None, Some(RED)),
        ("06 grid size 1 (12 pt)", None, Some((12.0, BLUE)), Some((12.0, BLUE)), None),
        ("07 grid size 2 (1 cm)", None, Some((28.3464, BLUE)), Some((28.3464, BLUE)), None),
        ("08 grid size 3 (1.5 cm)", None, Some((42.5196, BLUE)), Some((42.5196, BLUE)), None),
        ("09 grid size 4 (2 cm)", None, Some((56.6928, BLUE)), Some((56.6928, BLUE)), None),
        ("10 rule lines size 2 without margin line", None, Some((23.76, BLUE)), None, None),
        ("11 rule lines size 2 green lines, blue margin", None, Some((23.76, "#00B050")), None, Some("#0070C0")),
        ("12 grid size 2 red lines", None, Some((28.3464, "#FF0000")), Some((28.3464, "#FF0000")), None),
        ("13 page colour yellow, no lines", Some("#FFF2CC"), None, None, None),
        ("14 page colour blue, rule lines size 2", Some("#DEEBF7"), Some((23.76, BLUE)), None, Some(RED)),
        ("15 A4 paper size, grid size 2", None, Some((28.3464, BLUE)), Some((28.3464, BLUE)), None),
        ("16 rule lines size 2 with ink", None, Some((23.76, BLUE)), None, Some(RED)),
    ];

    for (page, (title, color, horizontal, vertical, margin)) in pages.iter().zip(expected) {
        assert_eq!(page.title_text(), Some(title));
        let background = page.background();
        let actual_color = background
            .and_then(|bg| bg.color())
            .map(|color| match color {
                ColorRef::Manual { r, g, b } => format!("#{r:02X}{g:02X}{b:02X}"),
                ColorRef::Auto => "automatic".to_owned(),
            });
        let actual_horizontal = lines_of(
            background.and_then(|bg| bg.horizontal()),
            RuleLineKind::Lines,
        );
        let actual_vertical =
            lines_of(background.and_then(|bg| bg.vertical()), RuleLineKind::Lines);
        let actual_margin = background
            .and_then(|bg| bg.vertical())
            .filter(|lines| lines.kind() == RuleLineKind::Margin)
            .map(|lines| hex(lines.color().unwrap()));

        let close = |actual: &Option<(f32, String)>, expected: Lines| match (actual, expected) {
            (Some((a, ac)), Some((e, ec))) => (a - e).abs() < 0.001 && ac == ec,
            (None, None) => true,
            _ => false,
        };
        assert_eq!(actual_color.as_deref(), color, "{title}: page colour");
        assert!(
            close(&actual_horizontal, horizontal),
            "{title}: horizontal {actual_horizontal:?} != {horizontal:?}"
        );
        assert!(
            close(&actual_vertical, vertical),
            "{title}: vertical {actual_vertical:?} != {vertical:?}"
        );
        assert_eq!(actual_margin.as_deref(), margin, "{title}: margin line");
        assert_eq!(
            background.is_none(),
            color.is_none() && horizontal.is_none(),
            "{title}: background presence"
        );
    }
}
