//! Structure-aware fuzzing of the object graph that sections and tables of
//! contents are built from.
//!
//! The byte-level fuzz targets mutate whole `.one` files. Random mutations
//! rarely turn into an object reference that points at an existing object of
//! the right type, so bugs in how the parser walks the object graph, such as
//! reference cycles, stay out of their reach. [`parse_object_graph`] instead
//! decodes the fuzz input into object spaces whose objects have known property
//! set types and properties, and reference each other by index. Then it runs
//! the section and table of contents parsers on them.
//!
//! To reach pages, an input has to describe a whole chain of valid objects
//! (section, page series, page space, page, ...). Random inputs rarely do, so
//! the fuzzer starts from seeds: the test samples, converted into this input
//! format by `seed::encode`. Write them to the fuzz corpus with
//! `cargo test -p onenote_parser --lib fuzzing::tests::write_seed_corpus -- --ignored`,
//! which also seeds the `section` and `notebook` targets with the raw samples.
//!
//! Only compiled for fuzzing (`--cfg fuzzing`, which `cargo fuzz` sets) and
//! for tests.
//!
//! # Input format
//!
//! Reads past the end of the input return zeros, so any input decodes to an
//! object graph. A *number* is one byte below `0x80`, or two bytes
//! `0x80 | high, low` for up to `0x7FFF`. Counts are taken modulo their
//! maximum plus one.
//!
//! - store: number of object spaces minus one, then each object space. The
//!   first object space is the data root.
//! - object space: number of objects minus one, each object, then the indices
//!   of the content root and of the metadata root.
//! - object: property set ID (an index into [`PROPERTY_SET_IDS`], or a byte
//!   past its end followed by a raw `u32` JCID), the property set, then a
//!   flag byte for file data followed by its length (a number) and bytes.
//! - property set: number of properties, then each property as its ID
//!   (an index into [`PROPERTY_TYPES`], or a byte past its end followed by a
//!   raw `u32` ID), a flag byte (bit 0: the boolean value, bit 1: another
//!   value type follows as an index into [`VALUE_TYPES`]) and its value.
//! - references are numbers: the index of an object in the same object space,
//!   or of an object space in the store. One past the last index refers to a
//!   missing object or object space.

#![allow(
    clippy::arithmetic_side_effects,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::panic_in_result_fn,
    clippy::string_slice,
    clippy::unwrap_used,
    reason = "test and fuzzing tooling, only compiled under `cfg(test)` or `cfg(fuzzing)`; \
              a panic here fails the test or fuzz run instead of reaching users"
)]

use crate::errors::Result;
use crate::fs::file_source::BytesSource;
use crate::fsshttpb::data::cell_id::CellId;
use crate::fsshttpb::data::exguid::ExGuid;
use crate::one::property::PropertyType;
use crate::one::property_set::PropertySetId;
use crate::onenote::notebook::parse_toc;
use crate::onenote::section::parse_section;
use crate::onestore::shared::compact_id::CompactId;
use crate::onestore::shared::file_blob::FileBlob;
use crate::onestore::shared::jcid::JcId;
use crate::onestore::shared::object_prop_set::ObjectPropSet;
use crate::onestore::shared::prop_set::PropertySet;
use crate::onestore::{MappingTable, Object, ObjectSpace, OneStore, OneStoreType};
use crate::reader::Reader;
use crate::shared::guid::Guid;
use bytes::Bytes;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

/// Maximum number of object spaces. The first one is the store's data root.
const MAX_SPACES: u16 = 64;
/// Maximum number of objects in an object space.
const MAX_OBJECTS: u16 = 4096;
/// Maximum number of properties in a property set.
const MAX_PROPERTIES: u16 = 64;
/// Maximum number of references in an array of references.
const MAX_REFERENCES: u16 = 256;
/// Maximum number of property sets in an array of property values.
const MAX_PROPERTY_VALUES: u16 = 64;
/// Maximum nesting depth of property sets within property values.
const MAX_NESTING: u32 = 4;

/// Flag byte of a property: the value of a boolean property.
const BOOL_FLAG: u8 = 0x1;
/// Flag byte of a property: store the value as another type than the
/// property's usual one.
const RETYPE_FLAG: u8 = 0x2;
/// Flag byte of an object: the object has file data.
const FILE_DATA_FLAG: u8 = 0x1;

/// The target of context references. Layer 4 doesn't resolve them.
const CONTEXT_REFERENCE: CompactId = CompactId {
    n: 0,
    guid_index: 0,
};

/// The property value types (bits 26 to 30 of a property ID) the parser
/// accepts.
const VALUE_TYPES: &[u32] = &[
    0x1, 0x2, 0x3, 0x4, 0x5, 0x6, 0x7, 0x8, 0x9, 0xA, 0xB, 0xC, 0xD, 0x10, 0x11,
];

/// Lists all variants of an enum in a constant. The list fails to compile
/// when a variant is missing from it.
macro_rules! all_variants {
    ($name:ident: $ty:ident { $($variant:ident),* $(,)? }) => {
        const $name: &[$ty] = &[$($ty::$variant),*];

        const _: () = {
            #[allow(dead_code)]
            fn exhaustive(value: $ty) {
                match value {
                    $($ty::$variant)|* => {}
                }
            }
        };
    };
}

all_variants!(PROPERTY_SET_IDS: PropertySetId {
    AuthorContainer, EmbeddedFileContainer, EmbeddedFileNode, ImageNode,
    NoteTagSharedDefinitionContainer, NumberListNode, OutlineElementNode, OutlineGroup,
    OutlineNode, PageManifestNode, PageMetadata, PageNode, PageSeriesNode, ParagraphStyleObject,
    PictureContainer, RevisionMetadata, RichTextNode, SectionMetadata, SectionNode,
    TableCellNode, TableNode, TableRowNode, TitleNode, TocContainer, VersionHistoryMetadata,
    VersionHistoryContent, XpsContainer, InkContainer, InkDataNode, InkStrokeNode,
    StrokePropertiesNode, IFrameNode, RecognizedTextRoot, RecognizedTextLine,
    RecognizedTextBlock, RecognizedTextWord,
});

all_variants!(PROPERTY_TYPES: PropertyType {
    ActionItemSchemaVersion, ActionItemStatus, ActionItemType, Author, AuthorMostRecent,
    AuthorOriginal, BodyTextAlignment, Bold, CachedTitleString, CachedTitleStringFromPage,
    CannotBeSelected, Charset, ChildGraphSpaceElementNodes, ColumnCount, ConflictingUserName,
    ContentChildNodes, CreationTimeStamp, Deletable, DescendantsCannotBeMoved,
    DisplayedPageNumber, EditRootRtl, ElementChildNodes, EmbeddedFileContainer,
    EmbeddedFileName, EnableHistory, EnforceOutlineStructure, FileAncestorIdentityGuid,
    FileIdentityGuid, FileLastCodeVersionThatWroteToIt, FileNameCrc, Font, FontColor, FontSize,
    HasVersionPages, Hidden, Highlight, Hyperlink, HyperlinkProtected, IRecordMedia,
    ImageAltText, ImageFilename, ImageUploadState, IsBackground, IsBoilerText,
    IsConflictObjectForRender, IsConflictObjectForSelection, IsConflictPage,
    IsDeletedGraphSpaceContent, IsLayoutSizeSetByUser, IsReadOnly, IsTitleDate, IsTitleText,
    IsTitleTime, Italic, LanguageId, LastModifiedTime, LastModifiedTimeStamp,
    LayoutAlignmentInParent, LayoutAlignmentSelf, LayoutCollisionPriority, LayoutMaxHeight,
    LayoutMaxWidth, LayoutMinimumOutlineWidth, LayoutOutlineReservedWidth,
    LayoutResolveChildCollisions, LayoutTightAlignment, LayoutTightLayout, ListFont,
    ListMsaaIndex, ListNodes, ListRestart, ListSpacingMu, MathFormatting,
    MetaDataObjectsAboveGraphSpace, NextStyle, NoteTagCompleted, NoteTagCreated,
    NoteTagDefinitionOid, NoteTagHighlightColor, NoteTagLabel, NoteTagPropertyStatus,
    NoteTagShape, NoteTagStates, NoteTagTextColor, NotebookManagementEntityGuid,
    NumberListFormat, OffsetFromParentHoriz, OffsetFromParentVert, OutlineElementChildLevel,
    OutlineElementRtl, PageHeight, PageLevel, PageMarginBottom, PageMarginLeft,
    PageMarginOriginX, PageMarginOriginY, PageMarginRight, PageMarginTop, PageSize, PageWidth,
    ParagraphAlignment, ParagraphLineSpacingExact, ParagraphSpaceAfter, ParagraphSpaceBefore,
    ParagraphStyle, ParagraphStyleId, PictureContainer, PictureHeight, PictureWidth,
    PortraitPage, ReadingOrderRtl, RgOutlineIndentDistance, RichEditTextLangId,
    RichEditTextUnicode, RowCount, SchemaRevisionInOrderToRead, SchemaRevisionInOrderToWrite,
    SectionDisplayName, SourceFilepath, Strikethrough, StructureElementChildNodes, Subscript,
    Superscript, TableBordersVisible, TableColumnWidths, TableColumnsLocked, TaskTagDueDat,
    TextExtendedAscii, TextRunData, TextRunDataObject, TextRunFormatting, TextRunIndex,
    TextRunIsEmbeddedObject, TopologyCreationTimeStamp, Underline, UnderlineType,
    VersionHistoryGraphSpaceContextNodes, WebPictureContainer14, WzHyperlinkUrl, TocChildren,
    FolderChildFilename, NotebookElementOrderingId, PictureFileExtension, NoteTags, NoteTag,
    SectionColor, CellBackgroundColor, InkBias, InkData, InkDimensions, InkPath,
    InkStrokeProperties, InkStrokes, InkAntialised, InkFitToCurve, InkIgnorePressure, InkPenTip,
    InkRasterOperation, InkTransparency, InkHeight, InkWidth, InkColor, InkScalingX,
    InkScalingY, InkBoundingBox, EmbeddedObjectType, EmbeddedInkStartX, EmbeddedInkStartY,
    EmbeddedInkWidth, EmbeddedInkHeight, EmbeddedInkOffsetHoriz, EmbeddedInkOffsetVert,
    EmbeddedInkSpaceWidth, EmbeddedInkSpaceHeight, ImageEmbedType, ImageEmbeddedUrl,
    MathInlineObjectType, MathInlineObjectCount, MathInlineObjectCol, MathInlineObjectAlign,
    MathInlineObjectChar, MathInlineObjectChar1, MathInlineObjectChar2,
    PageRecognizedTextContainer, RecognizedTextChildNodes, RecognizedText,
    RecognizedTextLanguageId, RecognizedTextStrokeReferences,
    PageBackgroundColor, RuleLinesHorizontalKind, RuleLinesHorizontalSpacing,
    RuleLinesHorizontalColor, RuleLinesVerticalKind, RuleLinesVerticalSpacing,
    RuleLinesVerticalColor,
});

/// Decode `data` into object spaces and parse them as a section and as a
/// table of contents. Errors are expected and ignored; only crashes, hangs
/// and excessive memory use are bugs.
pub fn parse_object_graph(data: &[u8]) {
    let store = FuzzStore::generate(&mut Input::new(data));

    let _ = parse_section(&store, "fuzz.one".to_string());
    let _ = parse_toc(store.data_root());
}

/// The value type (bits 26 to 30) of a property ID.
fn value_type(id: u32) -> u32 {
    (id >> 26) & 0x1F
}

fn with_value_type(id: u32, value_type: u32) -> u32 {
    (id & !(0x1F << 26)) | (value_type << 26)
}

/// Point one object or object space reference in `data` at another target,
/// in place. `seed` picks the reference and the target. Returns `false` if
/// `data` has no references.
///
/// libFuzzer's own mutations change bytes at random positions, so in a large
/// input they rarely hit a reference. Random targets also rarely close a
/// cycle, so a third of the mutations point an object's reference back at the
/// object itself, and another third at an object that references it.
pub fn mutate_reference(data: &mut [u8], seed: u32) -> bool {
    let references = {
        let mut input = Input::new(data);
        FuzzStore::generate(&mut input);
        input.references
    };
    if references.is_empty() {
        return false;
    }

    // splitmix64
    let mut state = u64::from(seed);
    let mut next = |bound: usize| {
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut value = state;
        value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((value ^ (value >> 31)) % bound as u64) as usize
    };

    let in_objects: Vec<_> = references
        .iter()
        .filter(|reference| reference.source.is_some())
        .collect();
    let back_edge = |reference: &ReferenceLocation| {
        let (space, object) = reference.source?;
        let parents: Vec<_> = references
            .iter()
            .filter_map(|parent| match parent.source {
                Some((parent_space, parent_object))
                    if parent_space == space && parent.target == object =>
                {
                    Some(parent_object)
                }
                _ => None,
            })
            .collect();
        (!parents.is_empty()).then_some(parents)
    };

    let (reference, target) = match next(3) {
        // A reference to the object that holds it.
        0 if !in_objects.is_empty() => {
            let reference = in_objects[next(in_objects.len())];
            (reference, reference.source.map(|(_, object)| object))
        }
        // A reference to an object that references the object holding it.
        1 if !in_objects.is_empty() => {
            let reference = in_objects[next(in_objects.len())];
            let target = back_edge(reference).map(|parents| parents[next(parents.len())]);
            (reference, target)
        }
        _ => (&references[next(references.len())], None),
    };
    let target = target.unwrap_or_else(|| next(usize::from(reference.max) + 1) as u16);

    match reference.len {
        1 => data[reference.offset] = (target % 0x80) as u8,
        _ => {
            data[reference.offset] = 0x80 | (target >> 8) as u8;
            data[reference.offset + 1] = target as u8;
        }
    }

    true
}

/// Where a reference is stored in the fuzz input.
struct ReferenceLocation {
    offset: usize,
    /// The length of the encoded number, 1 or 2 bytes.
    len: usize,
    /// The largest index the reference can take.
    max: u16,
    /// For a reference held by an object to another object: the indices of
    /// the object space and of the object that holds it.
    source: Option<(u16, u16)>,
    /// The index the reference points at.
    target: u16,
}

/// Fuzz input, read front to back.
struct Input<'a> {
    data: &'a [u8],
    offset: usize,
    /// The locations of the references read so far.
    references: Vec<ReferenceLocation>,
    /// The object space and object whose references are being read.
    object: Option<(u16, u16)>,
}

impl<'a> Input<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            offset: 0,
            references: Vec::new(),
            object: None,
        }
    }

    fn byte(&mut self) -> u8 {
        match self.data.get(self.offset) {
            Some(&byte) => {
                self.offset += 1;
                byte
            }
            None => 0,
        }
    }

    /// The index of a reference target in `0..=max`. `to_object` tells
    /// object references from object space references.
    fn reference(&mut self, max: u16, to_object: bool) -> u16 {
        let offset = self.offset;
        let first = self.data.get(offset).copied();
        let target = self.up_to(max);

        // Only record references that are fully stored in the input.
        let len = self.offset - offset;
        if len == 1 + usize::from(first.is_some_and(|first| first >= 0x80)) {
            self.references.push(ReferenceLocation {
                offset,
                len,
                max,
                source: self.object.filter(|_| to_object),
                target,
            });
        }

        target
    }

    /// A number up to `0x7FFF`, in one or two bytes.
    fn number(&mut self) -> u16 {
        let first = self.byte();
        if first < 0x80 {
            first.into()
        } else {
            (u16::from(first & 0x7F) << 8) | u16::from(self.byte())
        }
    }

    /// A number in `0..=max`.
    fn up_to(&mut self, max: u16) -> u16 {
        self.number() % (max + 1)
    }

    fn u32(&mut self) -> u32 {
        u32::from_le_bytes(self.fixed())
    }

    /// Exactly `N` bytes, padded with zeros at the end of the input.
    fn fixed<const N: usize>(&mut self) -> [u8; N] {
        let mut bytes = [0; N];
        let data = self.bytes(N);
        bytes[..data.len()].copy_from_slice(&data);
        bytes
    }

    /// Up to `len` bytes; fewer at the end of the input.
    fn bytes(&mut self, len: usize) -> Vec<u8> {
        let rest = &self.data[self.offset..];
        let bytes = &rest[..len.min(rest.len())];
        self.offset += bytes.len();
        bytes.to_vec()
    }

    fn choose<T: Copy>(&mut self, items: &[T]) -> T {
        items[usize::from(self.byte()) % items.len()]
    }
}

/// The ID of the object with the index `index` in its object space.
fn object_id(index: u16) -> ExGuid {
    // A nil `ExGuid` reads as a missing reference, so don't start at zero.
    ExGuid::from_guid(Guid::nil(), u32::from(index) + 1)
}

/// The ID of the object space with the index `index` in the store.
fn space_id(index: u16) -> CellId {
    let id = ExGuid::from_guid(Guid::nil(), u32::from(index) + 1);
    CellId(id, id)
}

#[derive(Debug)]
struct FuzzStore {
    spaces: Vec<FuzzSpace>,
}

impl FuzzStore {
    fn generate(input: &mut Input) -> Self {
        let space_count = 1 + input.up_to(MAX_SPACES - 1);
        let spaces = (0..space_count)
            .map(|space| FuzzSpace::generate(input, space, space_count))
            .collect();

        Self { spaces }
    }
}

impl OneStore for FuzzStore {
    fn file_identity(&self) -> Guid {
        Guid::nil()
    }

    fn get_type(&self) -> Result<OneStoreType> {
        Ok(OneStoreType::Section)
    }

    fn data_root(&self) -> &dyn ObjectSpace {
        &self.spaces[0]
    }

    fn object_space(&self, id: CellId) -> Option<&dyn ObjectSpace> {
        (0..self.spaces.len())
            .find(|&index| space_id(index as u16) == id)
            .map(|index| &self.spaces[index] as &dyn ObjectSpace)
    }
}

#[derive(Debug)]
struct FuzzSpace {
    objects: HashMap<ExGuid, Object>,
    content_root: ExGuid,
    metadata_root: ExGuid,
}

impl FuzzSpace {
    /// Generate the object space with the index `space`.
    fn generate(input: &mut Input, space: u16, space_count: u16) -> Self {
        let object_count = 1 + input.up_to(MAX_OBJECTS - 1);
        let mut generator = ObjectGenerator {
            input,
            space_count,
            object_count,
            references: References::default(),
        };

        let objects = (0..object_count)
            .map(|index| {
                generator.input.object = Some((space, index));
                let object = generator.object();
                generator.input.object = None;
                (object_id(index), object)
            })
            .collect();
        let content_root = object_id(generator.object_reference_index());
        let metadata_root = object_id(generator.object_reference_index());

        Self {
            objects,
            content_root,
            metadata_root,
        }
    }
}

impl ObjectSpace for FuzzSpace {
    fn get_object(&self, id: ExGuid) -> Option<&Object> {
        self.objects.get(&id)
    }

    fn content_root(&self) -> Option<ExGuid> {
        Some(self.content_root)
    }

    fn metadata_root(&self) -> Option<ExGuid> {
        Some(self.metadata_root)
    }
}

/// Resolves references by the target's index, which the generator stores in
/// the compact ID. Unlike a real mapping table, this doesn't depend on the
/// position of the reference in the object.
struct FuzzMapping;

impl MappingTable for FuzzMapping {
    fn resolve_id(&self, _index: usize, cid: &CompactId) -> Option<ExGuid> {
        Some(object_id(cid.guid_index as u16))
    }

    fn get_object_space(&self, _index: usize, cid: &CompactId) -> Option<CellId> {
        Some(space_id(cid.guid_index as u16))
    }
}

/// The references of an object, in the order its properties use them.
#[derive(Default)]
struct References {
    objects: Vec<CompactId>,
    spaces: Vec<CompactId>,
    contexts: Vec<CompactId>,
}

struct ObjectGenerator<'a, 'b> {
    input: &'a mut Input<'b>,
    space_count: u16,
    object_count: u16,
    references: References,
}

impl ObjectGenerator<'_, '_> {
    fn object(&mut self) -> Object {
        let selector = self.input.byte();
        let jc_id = match PROPERTY_SET_IDS.get(usize::from(selector)) {
            Some(id) => id.as_jcid(),
            None => JcId(self.input.u32()),
        };

        let bytes = self.property_set(0);
        let properties = PropertySet::parse(&mut Reader::new(&bytes))
            .expect("generated property sets are valid");
        let references = std::mem::take(&mut self.references);

        Object {
            context_id: ExGuid::default(),
            jc_id,
            props: ObjectPropSet {
                object_ids: references.objects,
                object_space_ids: references.spaces,
                context_ids: references.contexts,
                properties,
            },
            file_data: self.file_data(),
            mapping: Rc::new(FuzzMapping),
        }
    }

    fn file_data(&mut self) -> Option<FileBlob> {
        if self.input.byte() & FILE_DATA_FLAG == 0 {
            return None;
        }

        let len = self.input.number();
        let data = self.input.bytes(len.into());
        let size = data.len() as u64;
        let source = Arc::new(BytesSource::new(Bytes::from(data)));

        Some(FileBlob::from_source(source, 0, size))
    }

    /// Encode a property set nested `depth` levels deep in other property
    /// sets.
    fn property_set(&mut self, depth: u32) -> Vec<u8> {
        let count = self.input.up_to(MAX_PROPERTIES);

        let mut ids = Vec::new();
        let mut values = Vec::new();
        for _ in 0..count {
            let id = self.property_id();
            values.extend(self.property_value(id, depth));
            ids.push(id);
        }

        let mut bytes = count.to_le_bytes().to_vec();
        for id in ids {
            bytes.extend_from_slice(&id.to_le_bytes());
        }
        bytes.extend(values);
        bytes
    }

    fn property_id(&mut self) -> u32 {
        let selector = self.input.byte();
        let id = match PROPERTY_TYPES.get(usize::from(selector)) {
            Some(&property) => property as u32,
            None => self.input.u32(),
        };

        let flags = self.input.byte();
        let id = if flags & BOOL_FLAG != 0 {
            id | 1 << 31
        } else {
            id & !(1 << 31)
        };

        // A few known IDs (the ink flags, for example) have a value type the
        // parser can't decode; those always get another one.
        if flags & RETYPE_FLAG != 0 || !VALUE_TYPES.contains(&value_type(id)) {
            with_value_type(id, self.input.choose(VALUE_TYPES))
        } else {
            id
        }
    }

    fn property_value(&mut self, id: u32, depth: u32) -> Vec<u8> {
        match value_type(id) {
            0x3 => self.input.fixed::<1>().to_vec(),
            0x4 => self.input.fixed::<2>().to_vec(),
            0x5 => self.input.fixed::<4>().to_vec(),
            0x6 => self.input.fixed::<8>().to_vec(),
            0x7 => {
                let len = self.input.number();
                let data = self.input.bytes(len.into());
                let mut bytes = (data.len() as u32).to_le_bytes().to_vec();
                bytes.extend(data);
                bytes
            }
            0x8 => {
                let id = self.object_reference();
                self.references.objects.push(id);
                Vec::new()
            }
            0x9 => {
                let count = self.input.up_to(MAX_REFERENCES);
                for _ in 0..count {
                    let id = self.object_reference();
                    self.references.objects.push(id);
                }
                u32::from(count).to_le_bytes().to_vec()
            }
            0xA => {
                let id = self.space_reference();
                self.references.spaces.push(id);
                Vec::new()
            }
            0xB => {
                let count = self.input.up_to(MAX_REFERENCES);
                for _ in 0..count {
                    let id = self.space_reference();
                    self.references.spaces.push(id);
                }
                u32::from(count).to_le_bytes().to_vec()
            }
            0xC => {
                self.references.contexts.push(CONTEXT_REFERENCE);
                Vec::new()
            }
            0xD => {
                let count = self.input.up_to(MAX_REFERENCES);
                for _ in 0..count {
                    self.references.contexts.push(CONTEXT_REFERENCE);
                }
                u32::from(count).to_le_bytes().to_vec()
            }
            0x10 => {
                let count = if depth < MAX_NESTING {
                    self.input.up_to(MAX_PROPERTY_VALUES)
                } else {
                    0
                };
                let mut bytes = u32::from(count).to_le_bytes().to_vec();
                bytes.extend_from_slice(&self.input.u32().to_le_bytes());
                for _ in 0..count {
                    bytes.extend(self.property_set(depth + 1));
                }
                bytes
            }
            0x11 if depth < MAX_NESTING => self.property_set(depth + 1),
            0x11 => 0u16.to_le_bytes().to_vec(),
            // Empty and boolean values (0x1, 0x2) are stored in the ID only.
            _ => Vec::new(),
        }
    }

    fn object_reference(&mut self) -> CompactId {
        CompactId {
            n: 0,
            guid_index: self.object_reference_index().into(),
        }
    }

    /// The index of an object in the same object space. One past the last
    /// object refers to a missing object.
    fn object_reference_index(&mut self) -> u16 {
        self.input.reference(self.object_count, true)
    }

    /// A reference to an object space in the store. One past the last object
    /// space refers to a missing one.
    fn space_reference(&mut self) -> CompactId {
        CompactId {
            n: 0,
            guid_index: self.input.reference(self.space_count, false).into(),
        }
    }
}

/// Converts real object graphs into fuzz inputs, to seed the fuzzer.
#[cfg(test)]
pub(crate) mod seed {
    use super::{
        BOOL_FLAG, FILE_DATA_FLAG, MAX_NESTING, MAX_OBJECTS, MAX_PROPERTIES, MAX_PROPERTY_VALUES,
        MAX_REFERENCES, MAX_SPACES, PROPERTY_SET_IDS, PROPERTY_TYPES, RETYPE_FLAG, VALUE_TYPES,
        value_type,
    };
    use crate::fsshttpb::data::cell_id::CellId;
    use crate::fsshttpb::data::exguid::ExGuid;
    use crate::onestore::shared::prop_set::PropertySet;
    use crate::onestore::shared::property::PropertyValue;
    use crate::onestore::{Object, ObjectSpace, OneStore};
    use std::collections::{HashMap, VecDeque};
    use std::io::Read;

    /// Maximum number of bytes of file data to keep. Seeds stay small, and
    /// file data is only passed through.
    const MAX_FILE_DATA: u64 = 256;

    /// The largest number the input format can encode.
    const MAX_NUMBER: u16 = 0x7FFF;

    /// Bits 0 to 25 of a property ID: the ID without its type and boolean
    /// value.
    const PROPERTY_ID_MASK: u32 = 0x3FF_FFFF;

    /// Encode the objects reachable from the data root of `store` as fuzz
    /// input. Lists longer than the input format allows are cut short.
    pub(crate) fn encode(store: &dyn OneStore) -> Vec<u8> {
        let graph = Graph::discover(store);

        let mut output = Output::default();
        output.number(graph.spaces.len() - 1);
        for space in &graph.spaces {
            graph.encode_space(space, &mut output);
        }

        output.0
    }

    #[derive(Default)]
    struct Output(Vec<u8>);

    impl Output {
        fn byte(&mut self, value: u8) {
            self.0.push(value);
        }

        fn number(&mut self, value: usize) {
            let value = u16::try_from(value)
                .ok()
                .filter(|value| *value <= MAX_NUMBER)
                .expect("numbers are capped before they are encoded");
            if value < 0x80 {
                self.0.push(value as u8);
            } else {
                self.0.push(0x80 | (value >> 8) as u8);
                self.0.push(value as u8);
            }
        }

        fn bytes(&mut self, value: &[u8]) {
            self.0.extend_from_slice(value);
        }
    }

    struct Space<'a> {
        space: &'a dyn ObjectSpace,
        objects: Vec<&'a Object>,
        indices: HashMap<ExGuid, usize>,
    }

    impl<'a> Space<'a> {
        /// Collect the objects reachable from the roots of `space`.
        fn discover(space: &'a dyn ObjectSpace) -> Self {
            let mut objects = Vec::new();
            let mut indices = HashMap::new();

            let mut queue: VecDeque<_> = [space.content_root(), space.metadata_root()]
                .into_iter()
                .flatten()
                .collect();
            while let Some(id) = queue.pop_front() {
                if indices.contains_key(&id) || objects.len() >= MAX_OBJECTS.into() {
                    continue;
                }
                let Some(object) = space.get_object(id) else {
                    continue;
                };

                indices.insert(id, objects.len());
                objects.push(object);
                queue.extend(object_references(object).into_iter().flatten());
            }

            Self {
                space,
                objects,
                indices,
            }
        }

        /// The number of objects in the fuzz input. An object space has at
        /// least one object.
        fn object_count(&self) -> usize {
            self.objects.len().max(1)
        }

        fn object_index(&self, id: Option<ExGuid>) -> usize {
            id.and_then(|id| self.indices.get(&id).copied())
                .unwrap_or(self.object_count())
        }
    }

    struct Graph<'a> {
        spaces: Vec<Space<'a>>,
        space_indices: HashMap<CellId, usize>,
    }

    impl<'a> Graph<'a> {
        /// Collect the object spaces reachable from the data root of `store`.
        fn discover(store: &'a dyn OneStore) -> Self {
            let mut spaces = vec![Space::discover(store.data_root())];
            let mut space_indices = HashMap::new();

            let mut next = 0;
            while next < spaces.len() {
                let references: Vec<_> = spaces[next]
                    .objects
                    .iter()
                    .flat_map(|object| space_references(object))
                    .flatten()
                    .collect();
                for id in references {
                    if space_indices.contains_key(&id) || spaces.len() >= MAX_SPACES.into() {
                        continue;
                    }
                    if let Some(space) = store.object_space(id) {
                        space_indices.insert(id, spaces.len());
                        spaces.push(Space::discover(space));
                    }
                }

                next += 1;
            }

            Self {
                spaces,
                space_indices,
            }
        }

        fn encode_space(&self, space: &Space, output: &mut Output) {
            output.number(space.object_count() - 1);
            for object in &space.objects {
                self.encode_object(space, object, output);
            }
            if space.objects.is_empty() {
                // A placeholder object: the first property set ID, no
                // properties and no file data.
                output.bytes(&[0, 0, 0]);
            }

            output.number(space.object_index(space.space.content_root()));
            output.number(space.object_index(space.space.metadata_root()));
        }

        fn encode_object(&self, space: &Space, object: &Object, output: &mut Output) {
            match PROPERTY_SET_IDS
                .iter()
                .position(|id| id.as_jcid() == object.jc_id)
            {
                Some(index) => output.byte(index as u8),
                None => {
                    output.byte(u8::MAX);
                    output.bytes(&object.jc_id.0.to_le_bytes());
                }
            }

            let mut references = ReferenceCursor {
                objects: object_references(object)
                    .into_iter()
                    .map(|id| space.object_index(id))
                    .collect(),
                spaces: space_references(object)
                    .into_iter()
                    .map(|id| self.space_index(id))
                    .collect(),
                missing_object: space.object_count(),
                missing_space: self.spaces.len(),
                next_object: 0,
                next_space: 0,
            };
            encode_property_set(object.props.properties(), 0, &mut references, output);

            match &object.file_data {
                Some(data) => {
                    let mut bytes = Vec::new();
                    data.read()
                        .take(MAX_FILE_DATA)
                        .read_to_end(&mut bytes)
                        .expect("sample file data is readable");

                    output.byte(FILE_DATA_FLAG);
                    output.number(bytes.len());
                    output.bytes(&bytes);
                }
                None => output.byte(0),
            }
        }

        fn space_index(&self, id: Option<CellId>) -> usize {
            id.and_then(|id| self.space_indices.get(&id).copied())
                .unwrap_or(self.spaces.len())
        }
    }

    /// The targets of the object references of `object`, in order. Resolves
    /// each reference with its absolute index, like the parser.
    fn object_references(object: &Object) -> Vec<Option<ExGuid>> {
        object
            .props
            .object_ids()
            .iter()
            .enumerate()
            .map(|(index, id)| object.mapping.resolve_id(index, id))
            .collect()
    }

    /// The targets of the object space references of `object`, in order.
    ///
    /// The parser resolves the object space references of a top-level property
    /// with their index within that property, so this does the same.
    fn space_references(object: &Object) -> Vec<Option<CellId>> {
        let mut references = Vec::new();
        collect_space_references(object, object.props.properties(), true, &mut references);
        references
    }

    fn collect_space_references(
        object: &Object,
        properties: &PropertySet,
        top_level: bool,
        references: &mut Vec<Option<CellId>>,
    ) {
        let ids = object.props.object_space_ids();
        let resolve = |index_in_property: usize, references: &mut Vec<Option<CellId>>| {
            let index = references.len();
            let target = ids.get(index).and_then(|id| {
                let index = if top_level { index_in_property } else { index };
                object.mapping.get_object_space(index, id)
            });
            references.push(target);
        };

        for (_, value) in properties.entries() {
            match value {
                PropertyValue::ObjectSpaceId => resolve(0, references),
                PropertyValue::ObjectSpaceIds(count) => {
                    for index in 0..*count as usize {
                        resolve(index, references);
                    }
                }
                PropertyValue::PropertyValues(_, sets) => {
                    for set in sets {
                        collect_space_references(object, set, false, references);
                    }
                }
                PropertyValue::PropertySet(set) => {
                    collect_space_references(object, set, false, references);
                }
                _ => {}
            }
        }
    }

    /// The object and object space references of an object, as indices in
    /// the fuzz input, consumed in the order its properties use them.
    struct ReferenceCursor {
        objects: Vec<usize>,
        spaces: Vec<usize>,
        missing_object: usize,
        missing_space: usize,
        next_object: usize,
        next_space: usize,
    }

    impl ReferenceCursor {
        fn object(&mut self) -> usize {
            let index = self.objects.get(self.next_object).copied();
            self.next_object += 1;
            index.unwrap_or(self.missing_object)
        }

        fn space(&mut self) -> usize {
            let index = self.spaces.get(self.next_space).copied();
            self.next_space += 1;
            index.unwrap_or(self.missing_space)
        }

        /// Skip the references in a value that isn't encoded.
        fn skip(&mut self, value: &PropertyValue) {
            match value {
                PropertyValue::ObjectId => self.next_object += 1,
                PropertyValue::ObjectIds(count) => self.next_object += *count as usize,
                PropertyValue::ObjectSpaceId => self.next_space += 1,
                PropertyValue::ObjectSpaceIds(count) => self.next_space += *count as usize,
                PropertyValue::PropertyValues(_, sets) => {
                    sets.iter().for_each(|set| self.skip_set(set))
                }
                PropertyValue::PropertySet(set) => self.skip_set(set),
                _ => {}
            }
        }

        fn skip_set(&mut self, set: &PropertySet) {
            for (_, value) in set.entries() {
                self.skip(value);
            }
        }
    }

    fn encode_property_set(
        properties: &PropertySet,
        depth: u32,
        references: &mut ReferenceCursor,
        output: &mut Output,
    ) {
        let entries = properties.entries();
        let count = entries.len().min(MAX_PROPERTIES.into());

        output.number(count);
        for (id, value) in &entries[..count] {
            encode_property(*id, value, depth, references, output);
        }
        for (_, value) in &entries[count..] {
            references.skip(value);
        }
    }

    fn encode_property(
        id: u32,
        value: &PropertyValue,
        depth: u32,
        references: &mut ReferenceCursor,
        output: &mut Output,
    ) {
        let stored_type = stored_value_type(value);
        let bool_flag = if matches!(value, PropertyValue::Bool(true)) {
            BOOL_FLAG
        } else {
            0
        };

        // Prefer a known property with the same ID and value type.
        let known = PROPERTY_TYPES
            .iter()
            .position(|&known| {
                known as u32 & PROPERTY_ID_MASK == id && value_type(known as u32) == stored_type
            })
            .or_else(|| {
                PROPERTY_TYPES
                    .iter()
                    .position(|&known| known as u32 & PROPERTY_ID_MASK == id)
            });
        match known {
            Some(index) => {
                output.byte(index as u8);
                if value_type(PROPERTY_TYPES[index] as u32) == stored_type {
                    output.byte(bool_flag);
                } else {
                    output.byte(bool_flag | RETYPE_FLAG);
                    let type_index = VALUE_TYPES
                        .iter()
                        .position(|&value_type| value_type == stored_type)
                        .expect("property values have a known type");
                    output.byte(type_index as u8);
                }
            }
            None => {
                output.byte(u8::MAX);
                output.bytes(&(id | stored_type << 26).to_le_bytes());
                output.byte(bool_flag);
            }
        }

        match value {
            PropertyValue::Empty | PropertyValue::Bool(_) | PropertyValue::ContextId => {}
            PropertyValue::U8(value) => output.byte(*value),
            PropertyValue::U16(value) => output.bytes(&value.to_le_bytes()),
            PropertyValue::U32(value) => output.bytes(&value.to_le_bytes()),
            PropertyValue::U64(value) => output.bytes(&value.to_le_bytes()),
            PropertyValue::Vec(data) => {
                let len = data.len().min(MAX_NUMBER.into());
                output.number(len);
                output.bytes(&data[..len]);
            }
            PropertyValue::ObjectId => output.number(references.object()),
            PropertyValue::ObjectIds(count) => {
                let count = *count as usize;
                let encoded = count.min(MAX_REFERENCES.into());
                output.number(encoded);
                for _ in 0..encoded {
                    output.number(references.object());
                }
                references.next_object += count - encoded;
            }
            PropertyValue::ObjectSpaceId => output.number(references.space()),
            PropertyValue::ObjectSpaceIds(count) => {
                let count = *count as usize;
                let encoded = count.min(MAX_REFERENCES.into());
                output.number(encoded);
                for _ in 0..encoded {
                    output.number(references.space());
                }
                references.next_space += count - encoded;
            }
            PropertyValue::ContextIds(count) => {
                output.number((*count as usize).min(MAX_REFERENCES.into()));
            }
            PropertyValue::PropertyValues(id, sets) => {
                let encoded = if depth < MAX_NESTING {
                    let encoded = sets.len().min(MAX_PROPERTY_VALUES.into());
                    output.number(encoded);
                    encoded
                } else {
                    0
                };
                output.bytes(&id.value().to_le_bytes());

                for set in &sets[..encoded] {
                    encode_property_set(set, depth + 1, references, output);
                }
                for set in &sets[encoded..] {
                    references.skip_set(set);
                }
            }
            PropertyValue::PropertySet(set) => {
                if depth < MAX_NESTING {
                    encode_property_set(set, depth + 1, references, output);
                } else {
                    references.skip_set(set);
                }
            }
        }
    }

    /// The value type of a property ID that would store `value`.
    fn stored_value_type(value: &PropertyValue) -> u32 {
        match value {
            PropertyValue::Empty => 0x1,
            PropertyValue::Bool(_) => 0x2,
            PropertyValue::U8(_) => 0x3,
            PropertyValue::U16(_) => 0x4,
            PropertyValue::U32(_) => 0x5,
            PropertyValue::U64(_) => 0x6,
            PropertyValue::Vec(_) => 0x7,
            PropertyValue::ObjectId => 0x8,
            PropertyValue::ObjectIds(_) => 0x9,
            PropertyValue::ObjectSpaceId => 0xA,
            PropertyValue::ObjectSpaceIds(_) => 0xB,
            PropertyValue::ContextId => 0xC,
            PropertyValue::ContextIds(_) => 0xD,
            PropertyValue::PropertyValues(..) => 0x10,
            PropertyValue::PropertySet(_) => 0x11,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{FuzzStore, Input, ReferenceLocation, mutate_reference, parse_object_graph, seed};
    use crate::onenote::notebook::parse_toc;
    use crate::onenote::section::{Section, parse_section};
    use crate::onenote::with_store;
    use crate::onestore::OneStore;
    use std::path::{Path, PathBuf};

    fn samples() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/samples")
    }

    /// Run the parsers on pseudo-random inputs, as a smoke test for the
    /// generator. Real fuzzing runs through `cargo fuzz run object_graph`.
    #[test]
    fn test_random_object_graphs_parse_without_crashing() {
        let mut state = 0x2545_F491_4F6C_DD1Du64;
        let mut next = || {
            // xorshift64
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };

        for _ in 0..2_000 {
            let len = (next() % 2048) as usize;
            let data: Vec<u8> = (0..len).map(|_| next() as u8).collect();
            parse_object_graph(&data);
        }
    }

    /// The pages of `section` as their titles and number of content items.
    fn pages(section: &Section) -> Vec<(Option<String>, usize)> {
        section
            .page_series()
            .iter()
            .flat_map(|series| series.pages())
            .map(|page| (page.title_text().map(str::to_string), page.contents().len()))
            .collect()
    }

    #[test]
    fn test_seeds_decode_to_the_sections_they_were_encoded_from() {
        for path in [
            "New Section 1.one",
            "handwriting_recognition.one",
            "joplin/Math.one",
            "joplin/checkboxes_and_unicode.one",
            "joplin/onenote_desktop.one",
            "joplin/aaa/Quick Notes.one",
            "onenote-2016/OneWithFileData.one",
            "non-legacy/New Section 2.one",
        ] {
            let data = std::fs::read(samples().join(path)).unwrap();
            let (original, seed) = with_store(&data, |store| {
                let section = parse_section(store, path.to_string()).unwrap();
                (section, seed::encode(store))
            })
            .unwrap();

            let store = FuzzStore::generate(&mut Input::new(&seed));
            let decoded = parse_section(&store, path.to_string())
                .unwrap_or_else(|error| panic!("{path}: {error}"));

            assert!(!pages(&original).is_empty(), "{path} has no pages");
            assert_eq!(pages(&decoded), pages(&original), "{path}");
        }
    }

    #[test]
    fn test_seeds_decode_to_the_tables_of_contents_they_were_encoded_from() {
        for path in [
            "Open Notebook.onetoc2",
            "joplin/Second/Abrir Bloco de Anotações.onetoc2",
        ] {
            let data = std::fs::read(samples().join(path)).unwrap();
            let (original, seed) = with_store(&data, |store| {
                (parse_toc(store.data_root()).unwrap(), seed::encode(store))
            })
            .unwrap();

            let store = FuzzStore::generate(&mut Input::new(&seed));
            let decoded = parse_toc(store.data_root()).unwrap();

            assert_eq!(decoded, original, "{path}");
        }
    }

    fn references(data: &[u8]) -> Vec<ReferenceLocation> {
        let mut input = Input::new(data);
        FuzzStore::generate(&mut input);
        input.references
    }

    /// Mutating a real section creates outline items that reference
    /// themselves, which the parser then detects.
    #[test]
    fn test_mutated_references_create_outline_cycles() {
        let path = "New Section 1.one";
        let data = std::fs::read(samples().join(path)).unwrap();
        let seed = with_store(&data, |store| seed::encode(store)).unwrap();
        let original = references(&seed);

        let cycles = (0..1_000u32)
            .filter(|&mutation_seed| {
                let mut data = seed.clone();
                assert!(mutate_reference(&mut data, mutation_seed));

                // The mutation only changes reference targets.
                let mutated = references(&data);
                assert_eq!(mutated.len(), original.len());
                let self_reference = original.iter().zip(&mutated).any(|(before, after)| {
                    before.target != after.target
                        && after
                            .source
                            .is_some_and(|(_, object)| object == after.target)
                });

                let store = FuzzStore::generate(&mut Input::new(&data));
                let is_cycle = |message: &str| {
                    message.contains("outline item")
                        && message.contains("is referenced more than once")
                };
                // A cycle within a page skips that page with a warning; elsewhere it
                // fails the section.
                let detected = match parse_section(&store, path.to_string()) {
                    Ok(section) => section
                        .report()
                        .warnings()
                        .iter()
                        .any(|warning| is_cycle(warning.message())),
                    Err(error) => is_cycle(&error.to_string()),
                };

                self_reference && detected
            })
            .count();

        // At the time of writing, 6 of the 1000 mutations are such cycles.
        assert!(cycles > 0, "no outline cycle in 1000 mutations");
    }

    /// The largest sample used as a raw seed. libFuzzer sizes its inputs after
    /// the largest seed unless `-max_len` is given, so one of the 100 MB+
    /// samples would make every run work on inputs that size.
    const MAX_RAW_SEED_LEN: usize = 1 << 20;

    /// Write the samples as seeds to `fuzz/corpus/<target>`:
    ///
    /// - `section`: every `.one` sample up to [`MAX_RAW_SEED_LEN`], the
    ///   malformed ones included, as is.
    /// - `notebook`: every `.onetoc2` sample, as is.
    /// - `object_graph`: every sample that parses, converted by `seed::encode`.
    #[test]
    #[ignore = "writes the fuzz corpus; run it by hand"]
    fn write_seed_corpus() {
        let fuzz = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus");
        let corpus = |target: &str| {
            let dir = fuzz.join(target);
            std::fs::create_dir_all(&dir).unwrap();
            dir
        };
        let (section, notebook, object_graph) = (
            corpus("section"),
            corpus("notebook"),
            corpus("object_graph"),
        );

        let mut pending = vec![samples()];
        while let Some(dir) = pending.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    pending.push(path);
                    continue;
                }
                // Not `Path::extension`: several samples are named just
                // `.onetoc2`, which it reads as a file without an extension.
                let file_name = path.file_name().unwrap().to_string_lossy();
                let raw_target = if file_name.ends_with(".one") {
                    &section
                } else if file_name.ends_with(".onetoc2") {
                    &notebook
                } else {
                    continue;
                };

                let data = std::fs::read(&path).unwrap();
                let name = path
                    .strip_prefix(samples())
                    .unwrap()
                    .to_string_lossy()
                    .replace(['/', '\\', ' '], "_");
                let name = format!("seed-{name}");

                if data.len() <= MAX_RAW_SEED_LEN {
                    std::fs::write(raw_target.join(&name), &data).unwrap();
                }

                // The object graph starts from what a sample parses to, so a
                // malformed sample has nothing to give it.
                if path.components().any(|c| c.as_os_str() == "malformed") {
                    continue;
                }
                let Ok(seed) = with_store(&data, |store: &dyn OneStore| seed::encode(store)) else {
                    continue;
                };
                std::fs::write(object_graph.join(&name), seed).unwrap();
            }
        }
    }
}
