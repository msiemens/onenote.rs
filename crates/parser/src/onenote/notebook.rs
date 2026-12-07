use crate::errors::{ErrorKind, Result};
use crate::fsshttpb::data::exguid::ExGuid;
use crate::one::property_set::toc_container;
use crate::onenote::file_identity::FileIdentity;
use crate::onenote::section::SectionEntry;
use crate::onestore::ObjectSpace;
use crate::property::common::Color;
use crate::warn::Report;
use std::collections::HashSet;

/// A OneNote notebook.
#[derive(Clone, Debug)]
pub struct Notebook {
    pub(crate) file_identity: FileIdentity,
    pub(crate) entries: Vec<SectionEntry>,
    pub(crate) color: Option<Color>,
    pub(crate) report: Report,
}

impl Notebook {
    /// The identity stored in the notebook table-of-contents file.
    pub fn file_identity(&self) -> FileIdentity {
        self.file_identity
    }

    /// The section entries of this notebook.
    pub fn entries(&self) -> &[SectionEntry] {
        &self.entries
    }

    /// The color of this notebook.
    pub fn color(&self) -> Option<Color> {
        self.color
    }

    /// The notebook-level report of non-fatal issues.
    ///
    /// Currently captures one warning per section that failed to parse; the
    /// failing section is omitted from [`Notebook::entries`] rather than
    /// aborting the entire notebook. Password-protected sections that could
    /// not be unlocked are not failures: they are returned as
    /// [`SectionEntry::LockedSection`](crate::section::SectionEntry::LockedSection).
    pub fn report(&self) -> &Report {
        &self.report
    }
}

struct TocEntry {
    entries: Vec<(u32, String)>,
    color: Option<Color>,
}

pub(crate) fn parse_toc(
    space: &(impl ObjectSpace + ?Sized),
) -> Result<(Vec<String>, Option<Color>)> {
    let content_id = space
        .content_root()
        .ok_or_else(|| ErrorKind::MalformedOneNoteData("notebook has no content root".into()))?;

    let mut remaining_entries = MAX_TOC_ENTRIES;
    let entry = parse_toc_entry(content_id, space, 0, &mut remaining_entries)?;
    let toc = ordered_toc_entries(entry.entries);

    Ok((toc, entry.color))
}

fn ordered_toc_entries(entries: Vec<(u32, String)>) -> Vec<String> {
    // OneNote can retain older ordering snapshots in the same TOC. Later
    // references to a filename are authoritative.
    let mut seen = HashSet::new();
    let mut latest = entries
        .into_iter()
        .enumerate()
        .rev()
        .filter(|(_, (_, name))| seen.insert(name.clone()))
        .collect::<Vec<_>>();
    latest.sort_by_key(|(source_index, (ordering_id, _))| (*ordering_id, *source_index));
    latest.into_iter().map(|(_, (_, name))| name).collect()
}

/// Maximum nesting depth of table-of-contents entries.
///
/// Real tables of contents nest only a few levels deep. The limit stops
/// entries that (indirectly) contain themselves from exhausting the stack.
const MAX_TOC_NESTING_DEPTH: u32 = 16;

/// Maximum number of table-of-contents entries visited while parsing a
/// notebook.
///
/// Entries may be shared by several parents, for example by older ordering
/// snapshots. The limit keeps a crafted file whose entries reference the same
/// children many times from expanding them exponentially.
const MAX_TOC_ENTRIES: usize = 100_000;

fn parse_toc_entry(
    content_id: ExGuid,
    space: &(impl ObjectSpace + ?Sized),
    depth: u32,
    remaining_entries: &mut usize,
) -> Result<TocEntry> {
    if depth > MAX_TOC_NESTING_DEPTH {
        return Err(ErrorKind::MalformedOneNoteData(
            "maximum table of contents nesting depth exceeded".into(),
        )
        .into());
    }

    *remaining_entries = remaining_entries.checked_sub(1).ok_or_else(|| {
        ErrorKind::MalformedOneNoteData("table of contents has too many entries".into())
    })?;

    let content = space.get_object(content_id).ok_or_else(|| {
        ErrorKind::MalformedOneNoteData("notebook content root is missing".into())
    })?;

    let toc = toc_container::parse(content)?;

    if let Some(name) = toc.filename {
        let ordering_id = toc
            .ordering_id
            .ok_or_else(|| ErrorKind::MalformedOneNoteData("section has no order id".into()))?;

        Ok(TocEntry {
            entries: vec![(ordering_id, name)],
            color: toc.color,
        })
    } else {
        let children = toc
            .children
            .into_iter()
            // `depth` is at most MAX_TOC_NESTING_DEPTH here (checked above),
            // so this never saturates.
            .map(|content_id| {
                parse_toc_entry(
                    content_id,
                    space,
                    depth.saturating_add(1),
                    remaining_entries,
                )
            })
            .collect::<Result<Vec<_>>>()?
            .into_iter()
            .flat_map(|entry| entry.entries)
            .collect();

        Ok(TocEntry {
            entries: children,
            color: toc.color,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_TOC_NESTING_DEPTH, ordered_toc_entries, parse_toc};
    use crate::fsshttpb::data::exguid::ExGuid;
    use crate::one::property::PropertyType;
    use crate::one::property_set::PropertySetId;
    use crate::onenote::test_support::{TestSpace, Value, item_id, object, u32_value};
    use crate::onestore::Object;

    fn folder(children: Vec<ExGuid>) -> Object {
        object(
            PropertySetId::TocContainer,
            vec![(PropertyType::TocChildren, Value::Refs(children))],
        )
    }

    fn section(name: &str) -> Object {
        let mut filename: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let mut value = (filename.len() as u32).to_le_bytes().to_vec();
        value.append(&mut filename);

        object(
            PropertySetId::TocContainer,
            vec![
                (PropertyType::FolderChildFilename, Value::Bytes(value)),
                (PropertyType::NotebookElementOrderingId, u32_value(1)),
            ],
        )
    }

    #[test]
    fn test_shared_toc_entries_are_accepted() {
        let mut space = TestSpace::default();
        let section = space.add(1, section("Notes.one"));
        let root = space.add(2, folder(vec![section, section]));
        space.set_content_root(root);

        let (entries, _) = parse_toc(&space).unwrap();
        assert_eq!(entries, ["Notes.one"]);
    }

    #[test]
    fn test_cyclic_toc_entry_is_rejected() {
        let mut space = TestSpace::default();
        let root = space.add(1, folder(vec![item_id(1)]));
        space.set_content_root(root);

        let error = parse_toc(&space).unwrap_err().to_string();
        assert!(
            error.contains("maximum table of contents nesting depth exceeded"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn test_exponentially_shared_toc_entries_are_rejected() {
        // Every level references the next one four times, so the leaf would
        // be visited 4^MAX_TOC_NESTING_DEPTH times without the entry limit.
        let mut space = TestSpace::default();
        let mut child = space.add(0, section("Notes.one"));
        for id in 1..=MAX_TOC_NESTING_DEPTH {
            child = space.add(id, folder(vec![child; 4]));
        }
        space.set_content_root(child);

        let error = parse_toc(&space).unwrap_err().to_string();
        assert!(
            error.contains("table of contents has too many entries"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn later_toc_snapshot_entries_override_earlier_ordering() {
        let entries = vec![
            (1, "Notes.one".to_owned()),
            (5, "Training".to_owned()),
            (10, "Datasets.one".to_owned()),
            (1, "Notes.one".to_owned()),
            (2, "Datasets.one".to_owned()),
            (3, "Training".to_owned()),
        ];

        assert_eq!(
            ordered_toc_entries(entries),
            ["Notes.one", "Datasets.one", "Training"]
        );
    }
}
