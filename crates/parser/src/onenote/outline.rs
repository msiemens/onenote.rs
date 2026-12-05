use crate::errors::{ErrorKind, Result};
use crate::fsshttpb::data::exguid::ExGuid;
use crate::one::property::layout_alignment::LayoutAlignment;
use crate::one::property_set::{PropertySetId, outline_element_node, outline_group, outline_node};
use crate::onenote::ParserContext;
use crate::onenote::content::{Content, parse_content};
use crate::onenote::list::{List, parse_list};
use crate::onestore::ObjectSpace;
use std::collections::HashSet;

/// A content outline.
///
/// See [\[MS-ONE\] 1.3.2.1] and [\[MS-ONE\] 2.2.20].
///
/// [\[MS-ONE\] 1.3.2.1]: https://docs.microsoft.com/en-us/openspecs/office_file_formats/ms-one/22e65fbe-01db-4c3f-8b00-101a6cd6f9c4
/// [\[MS-ONE\] 2.2.20]: https://docs.microsoft.com/en-us/openspecs/office_file_formats/ms-one/b25fa331-e07e-474e-99c9-b3603b7bf937
#[derive(Clone, Debug)]
pub struct Outline {
    pub(crate) child_level: u8,
    pub(crate) list_spacing: Option<f32>,
    pub(crate) indents: Vec<f32>,

    pub(crate) alignment_in_parent: Option<LayoutAlignment>,
    pub(crate) alignment_self: Option<LayoutAlignment>,

    pub(crate) layout_max_height: Option<f32>,
    pub(crate) layout_max_width: Option<f32>,
    pub(crate) layout_reserved_width: Option<f32>,
    pub(crate) layout_minimum_outline_width: Option<f32>,
    pub(crate) is_layout_size_set_by_user: bool,
    pub(crate) offset_horizontal: Option<f32>,
    pub(crate) offset_vertical: Option<f32>,

    pub(crate) items: Vec<OutlineItem>,
}

impl Outline {
    /// Contents of this outline.
    pub fn items(&self) -> &[OutlineItem] {
        &self.items
    }

    /// The nesting level of this outline's contents.
    ///
    /// See [\[MS-ONE\] 2.3.8].
    ///
    /// [\[MS-ONE\] 2.3.8]: https://docs.microsoft.com/en-us/openspecs/office_file_formats/ms-one/b631036a-9152-4385-8165-60fc324e5efd
    pub fn child_level(&self) -> u8 {
        self.child_level
    }

    /// The horizontal distance between a list index number or bullet and the outline content.
    ///
    /// See [\[MS-ONE\] 2.3.45].
    ///
    /// [\[MS-ONE\] 2.3.45]: https://docs.microsoft.com/en-us/openspecs/office_file_formats/ms-one/3139a52f-fc22-48a3-9765-cebc6774d109
    pub fn list_spacing(&self) -> Option<f32> {
        self.list_spacing
    }

    /// The indentation of each level in the outline.
    ///
    /// The contents are specified in [\[MS-ONE\] 2.2.2] but the semantics described there
    /// don't really match what the OneNote desktop and web applications seem to be doing.
    ///
    /// [\[MS-ONE\] 2.2.2]: https://docs.microsoft.com/en-us/openspecs/office_file_formats/ms-one/269a3e7b-d85a-4ba8-8e1d-d85e1c840772
    pub fn indents(&self) -> &[f32] {
        &self.indents
    }

    /// The outline's alignment relative to the parent element (if present).
    ///
    /// See [\[MS-ONE\] 2.3.27].
    ///
    /// [\[MS-ONE\] 2.3.27]: https://docs.microsoft.com/en-us/openspecs/office_file_formats/ms-one/61fa50be-c355-4b8d-ac01-761a2f7f66c0
    pub fn alignment_in_parent(&self) -> Option<LayoutAlignment> {
        self.alignment_in_parent
    }

    /// The outline's alignment.
    ///
    /// See [\[MS-ONE\] 2.3.33].
    ///
    /// [\[MS-ONE\] 2.3.33]: https://docs.microsoft.com/en-us/openspecs/office_file_formats/ms-one/4e7fe9db-2fdb-4239-b291-dc4b909c94ad
    pub fn alignment_self(&self) -> Option<LayoutAlignment> {
        self.alignment_self
    }

    /// The outline's max height in half-inch increments.
    ///
    /// See [\[MS-ONE\] 2.3.24].
    ///
    /// [\[MS-ONE\] 2.3.24]: https://docs.microsoft.com/en-us/openspecs/office_file_formats/ms-one/76ab7015-2c74-4783-8435-c68b17dd6882
    pub fn layout_max_height(&self) -> Option<f32> {
        self.layout_max_height
    }

    /// The outline's max width in half-inch increments.
    ///
    /// See [\[MS-ONE\] 2.3.22].
    ///
    /// [\[MS-ONE\] 2.3.22]: https://docs.microsoft.com/en-us/openspecs/office_file_formats/ms-one/a770ac4b-2225-4aa6-ba92-d3a51f97c405
    pub fn layout_max_width(&self) -> Option<f32> {
        self.layout_max_width
    }

    /// The outline's minimum width before the text wraps in half-inch increments.
    ///
    /// See [\[MS-ONE\] 2.3.46].
    ///
    /// [\[MS-ONE\] 2.3.46]: https://docs.microsoft.com/en-us/openspecs/office_file_formats/ms-one/e65a3ebc-da8b-4909-a423-b309e2457b36
    pub fn layout_reserved_width(&self) -> Option<f32> {
        self.layout_reserved_width
    }

    /// The outline's minimum width in half-inch increments.
    ///
    /// See [\[MS-ONE\] 2.3.49].
    ///
    /// [\[MS-ONE\] 2.3.49]: https://docs.microsoft.com/en-us/openspecs/office_file_formats/ms-one/ebeff222-f4e5-4c58-861c-e28b816d01ce
    pub fn layout_minimum_outline_width(&self) -> Option<f32> {
        self.layout_minimum_outline_width
    }

    /// Whether the [`layout_max_width()`](Self::layout_max_width()) value is set by the user.
    ///
    /// See [\[MS-ONE\] 2.3.44].
    ///
    /// [\[MS-ONE\] 2.3.44]: https://docs.microsoft.com/en-us/openspecs/office_file_formats/ms-one/19227b81-43ab-484c-aaae-d33cf13e2602
    pub fn is_layout_size_set_by_user(&self) -> bool {
        self.is_layout_size_set_by_user
    }

    /// The horizontal offset from the page origin in half-inch increments.
    ///
    /// See [\[MS-ONE\] 2.3.18].
    ///
    /// [\[MS-ONE\] 2.3.18]: https://docs.microsoft.com/en-us/openspecs/office_file_formats/ms-one/5fb9e84a-c9e9-4537-ab14-e5512f24669a
    pub fn offset_horizontal(&self) -> Option<f32> {
        self.offset_horizontal
    }

    /// The vertical offset from the page origin in half-inch increments.
    ///
    /// See [\[MS-ONE\] 2.3.19].
    ///
    /// [\[MS-ONE\] 2.3.19]: https://docs.microsoft.com/en-us/openspecs/office_file_formats/ms-one/5c4992ba-1db5-43e9-83dd-7299c562104d
    pub fn offset_vertical(&self) -> Option<f32> {
        self.offset_vertical
    }
}

/// An entry in an outline list.
#[allow(missing_docs)]
#[derive(Clone, Debug)]
pub enum OutlineItem {
    Group(OutlineGroup),
    Element(OutlineElement),
}

impl OutlineItem {
    /// Return the outline element if the item is an element.
    pub fn element(&self) -> Option<&OutlineElement> {
        if let OutlineItem::Element(element) = self {
            Some(element)
        } else {
            None
        }
    }
}

/// An outline group with a custom indentation level.
///
/// This is used to represent the case where the first [`OutlineElement`]
/// has a greater indentation level than the following outline elements.
///
/// See [\[MS-ONE\] 2.2.22].
///
/// [\[MS-ONE\] 2.2.22]: https://docs.microsoft.com/en-us/openspecs/office_file_formats/ms-one/7dcc1618-46ee-4912-b918-ab4df1b52315
#[derive(Clone, Debug)]
pub struct OutlineGroup {
    pub(crate) child_level: u8,
    pub(crate) outlines: Vec<OutlineItem>,
}

impl OutlineGroup {
    /// The nesting level of this outline group's contents.
    ///
    /// See [\[MS-ONE\] 2.3.8].
    ///
    /// [\[MS-ONE\] 2.3.8]: https://docs.microsoft.com/en-us/openspecs/office_file_formats/ms-one/b631036a-9152-4385-8165-60fc324e5efd
    pub fn child_level(&self) -> u8 {
        self.child_level
    }

    /// The contents of this outline group.
    pub fn outlines(&self) -> &[OutlineItem] {
        &self.outlines
    }
}

/// A container for an outline's content element.
///
/// See [\[MS-ONE\] 1.3.2.2] and [\[MS-ONE\] 2.2.21].
///
/// [\[MS-ONE\] 1.3.2.2]: https://docs.microsoft.com/en-us/openspecs/office_file_formats/ms-one/97bfd6bb-6ee4-43fd-aa1c-55646c0f6387
/// [\[MS-ONE\] 2.2.21]: https://docs.microsoft.com/en-us/openspecs/office_file_formats/ms-one/d47760a6-6f1f-4fd5-b2ad-a51fe5a72c21
#[derive(Clone, Debug)]
pub struct OutlineElement {
    pub(crate) contents: Vec<Content>,

    pub(crate) list_contents: Vec<List>,
    pub(crate) list_spacing: Option<f32>,

    pub(crate) child_level: u8,
    pub(crate) children: Vec<OutlineItem>,
}

impl OutlineElement {
    /// The outline element's contents.
    pub fn contents(&self) -> &[Content] {
        &self.contents
    }

    /// The list specification.
    ///
    /// From MS-ONE it's not really clear whether an outline element can have multiple
    /// list specifications so we're able to return multiple specifications just in case.
    ///
    /// See [\[MS-ONE\] 2.2.57].
    ///
    /// [\[MS-ONE\] 2.2.57]: https://docs.microsoft.com/en-us/openspecs/office_file_formats/ms-one/4c32f819-5885-4a53-bd2d-d020484c92ed
    pub fn list_contents(&self) -> &[List] {
        &self.list_contents
    }

    /// The horizontal distance between a list index number or bullet and the outline content.
    ///
    /// See [\[MS-ONE\] 2.3.45].
    ///
    /// [\[MS-ONE\] 2.3.45]: https://docs.microsoft.com/en-us/openspecs/office_file_formats/ms-one/3139a52f-fc22-48a3-9765-cebc6774d109
    pub fn list_spacing(&self) -> Option<f32> {
        self.list_spacing
    }

    /// The nesting level of this outline element's contents.
    ///
    /// See [\[MS-ONE\] 2.3.8].
    ///
    /// [\[MS-ONE\] 2.3.8]: https://docs.microsoft.com/en-us/openspecs/office_file_formats/ms-one/b631036a-9152-4385-8165-60fc324e5efd
    pub fn child_level(&self) -> u8 {
        self.child_level
    }

    /// Outline contents that are nested below this outline's contents.
    pub fn children(&self) -> &[OutlineItem] {
        &self.children
    }
}

pub(crate) fn parse_outline(
    outline_id: ExGuid,
    space: &(impl ObjectSpace + ?Sized),
    ctx: &mut ParserContext,
) -> Result<Outline> {
    let outline_object = space
        .get_object(outline_id)
        .ok_or_else(|| ErrorKind::MalformedOneNoteData("outline node is missing".into()))?;
    let data = outline_node::parse(outline_object)?;

    let parent_traversal = std::mem::take(&mut ctx.outline);
    let items = data
        .children
        .into_iter()
        .map(|item_id| parse_outline_item(item_id, space, ctx))
        .collect::<Result<_>>();
    ctx.outline = parent_traversal;
    let items = items?;

    let outline = Outline {
        items,
        child_level: data.child_level,
        list_spacing: data.list_spacing,
        indents: data.outline_indent_distance.into_value(),
        alignment_in_parent: data.layout_alignment_in_parent,
        alignment_self: data.layout_alignment_self,
        layout_max_height: data.layout_max_height,
        layout_max_width: data.layout_max_width,
        layout_reserved_width: data.layout_reserved_width,
        layout_minimum_outline_width: data.layout_minimum_outline_width,
        is_layout_size_set_by_user: data.is_layout_size_set_by_user,
        offset_horizontal: data.offset_from_parent_horiz,
        offset_vertical: data.offset_from_parent_vert,
    };

    Ok(outline)
}

/// Maximum nesting depth of outline groups and outline elements within an
/// outline, including outline elements nested in table cells.
///
/// Real notes nest far less deeply. The limit keeps a crafted chain of
/// distinct outline items from exhausting the stack.
pub(crate) const MAX_OUTLINE_NESTING_DEPTH: u32 = 64;

/// Traversal state of the outline currently being parsed.
///
/// Outline items form a tree, so each item may be visited only once per
/// outline. Rejecting repeated visits stops reference cycles (which would
/// otherwise recurse until the stack overflows) as well as items shared by
/// many parents (whose subtrees would otherwise be expanded exponentially).
#[derive(Debug, Default)]
pub(crate) struct OutlineTraversal {
    visited: HashSet<ExGuid>,
    depth: u32,
}

/// Parse an outline group or outline element with `parse`, enforcing the
/// [`OutlineTraversal`] limits.
fn visit_outline_item<T>(
    item_id: ExGuid,
    ctx: &mut ParserContext,
    parse: impl FnOnce(&mut ParserContext) -> Result<T>,
) -> Result<T> {
    if !ctx.outline.visited.insert(item_id) {
        return Err(ErrorKind::MalformedOneNoteData(
            format!("outline item {item_id:?} is referenced more than once").into(),
        )
        .into());
    }

    if ctx.outline.depth >= MAX_OUTLINE_NESTING_DEPTH {
        return Err(ErrorKind::MalformedOneNoteData(
            "maximum outline nesting depth exceeded".into(),
        )
        .into());
    }

    // `depth` is below MAX_OUTLINE_NESTING_DEPTH (checked above) and
    // restored after the nested parse, so neither operation saturates.
    ctx.outline.depth = ctx.outline.depth.saturating_add(1);
    let result = parse(ctx);
    ctx.outline.depth = ctx.outline.depth.saturating_sub(1);

    result
}

fn parse_outline_item(
    item_id: ExGuid,
    space: &(impl ObjectSpace + ?Sized),
    ctx: &mut ParserContext,
) -> Result<OutlineItem> {
    let content_type = space
        .get_object(item_id)
        .ok_or_else(|| ErrorKind::MalformedOneNoteData("outline item is missing".into()))?
        .id();
    let id = PropertySetId::from_jcid(content_type).ok_or_else(|| {
        ErrorKind::MalformedOneNoteData(
            format!("invalid property set id: 0x{:X}", content_type.0).into(),
        )
    })?;

    let item = match id {
        PropertySetId::OutlineGroup => {
            OutlineItem::Group(parse_outline_group(item_id, space, ctx)?)
        }
        PropertySetId::OutlineElementNode => {
            OutlineItem::Element(parse_outline_element(item_id, space, ctx)?)
        }
        _ => {
            return Err(ErrorKind::MalformedOneNoteData(
                format!("invalid outline item type: {:?}", id).into(),
            )
            .into());
        }
    };

    Ok(item)
}

fn parse_outline_group(
    group_id: ExGuid,
    space: &(impl ObjectSpace + ?Sized),
    ctx: &mut ParserContext,
) -> Result<OutlineGroup> {
    visit_outline_item(group_id, ctx, |ctx| {
        let group_object = space
            .get_object(group_id)
            .ok_or_else(|| ErrorKind::MalformedOneNoteData("outline group is missing".into()))?;
        let data = outline_group::parse(group_object)?;
        if data.last_modified.is_none() {
            warn!(
                ctx,
                "outline group has no last modified time; preserving its contents"
            );
        }

        let outlines = data
            .children
            .into_iter()
            .map(|item_id| parse_outline_item(item_id, space, ctx))
            .collect::<Result<_>>()?;

        let group = OutlineGroup {
            child_level: data.child_level,
            outlines,
        };

        Ok(group)
    })
}

pub(crate) fn parse_outline_element(
    element_id: ExGuid,
    space: &(impl ObjectSpace + ?Sized),
    ctx: &mut ParserContext,
) -> Result<OutlineElement> {
    visit_outline_item(element_id, ctx, |ctx| {
        let element_object = space
            .get_object(element_id)
            .ok_or_else(|| ErrorKind::MalformedOneNoteData("outline element is missing".into()))?;
        let data = outline_element_node::parse(element_object)?;
        if data.created_at.is_none() {
            warn!(
                ctx,
                "outline element has no creation timestamp; preserving its contents"
            );
        }

        let children = data
            .children
            .into_iter()
            .map(|item_id| parse_outline_item(item_id, space, ctx))
            .collect::<Result<_>>()?;

        let contents = data
            .contents
            .into_iter()
            .map(|content_id| parse_content(content_id, space, ctx))
            .collect::<Result<_>>()?;

        let list_contents = data
            .list_contents
            .into_iter()
            .map(|list_id| parse_list(list_id, space))
            .collect::<Result<_>>()?;

        let element = OutlineElement {
            child_level: data.child_level,
            list_spacing: data.list_spacing,
            children,
            contents,
            list_contents,
        };

        Ok(element)
    })
}

#[cfg(test)]
mod tests {
    use super::{MAX_OUTLINE_NESTING_DEPTH, Outline, parse_outline};
    use crate::errors::Result;
    use crate::fsshttpb::data::exguid::ExGuid;
    use crate::one::property::PropertyType;
    use crate::one::property_set::PropertySetId;
    use crate::onenote::test_support::{
        TestSpace, Value, item_id, object, parser_context, u32_value,
    };
    use crate::onestore::Object;

    /// An `RgOutlineIndentDistance` value without any indents.
    fn no_indents() -> Value {
        Value::Bytes(vec![4, 0, 0, 0, 0, 0, 0, 0])
    }

    fn outline(children: Vec<ExGuid>) -> Object {
        object(
            PropertySetId::OutlineNode,
            vec![
                (PropertyType::LastModifiedTime, u32_value(0)),
                (PropertyType::ElementChildNodes, Value::Refs(children)),
                (
                    PropertyType::OutlineElementChildLevel,
                    Value::Bytes(vec![1]),
                ),
                (PropertyType::RgOutlineIndentDistance, no_indents()),
            ],
        )
    }

    fn group(children: Vec<ExGuid>) -> Object {
        object(
            PropertySetId::OutlineGroup,
            vec![
                (PropertyType::LastModifiedTime, u32_value(0)),
                (PropertyType::ElementChildNodes, Value::Refs(children)),
                (
                    PropertyType::OutlineElementChildLevel,
                    Value::Bytes(vec![1]),
                ),
            ],
        )
    }

    fn element(children: Vec<ExGuid>, contents: Vec<ExGuid>) -> Object {
        object(
            PropertySetId::OutlineElementNode,
            vec![
                (PropertyType::CreationTimeStamp, u32_value(0)),
                (PropertyType::LastModifiedTime, u32_value(0)),
                (PropertyType::ElementChildNodes, Value::Refs(children)),
                (
                    PropertyType::OutlineElementChildLevel,
                    Value::Bytes(vec![1]),
                ),
                (PropertyType::ContentChildNodes, Value::Refs(contents)),
                (PropertyType::AuthorOriginal, Value::Ref(item_id(0))),
                (PropertyType::AuthorMostRecent, Value::Ref(item_id(0))),
            ],
        )
    }

    /// A table with a single cell containing `elements`.
    fn add_table(space: &mut TestSpace, id: u32, elements: Vec<ExGuid>) -> ExGuid {
        let cell = space.add(
            id + 2,
            object(
                PropertySetId::TableCellNode,
                vec![
                    (PropertyType::ElementChildNodes, Value::Refs(elements)),
                    (PropertyType::RgOutlineIndentDistance, no_indents()),
                ],
            ),
        );
        let row = space.add(
            id + 1,
            object(
                PropertySetId::TableRowNode,
                vec![(PropertyType::ElementChildNodes, Value::Refs(vec![cell]))],
            ),
        );
        space.add(
            id,
            object(
                PropertySetId::TableNode,
                vec![
                    (PropertyType::LastModifiedTime, u32_value(0)),
                    (PropertyType::ElementChildNodes, Value::Refs(vec![row])),
                    (PropertyType::RowCount, u32_value(1)),
                    (PropertyType::ColumnCount, u32_value(1)),
                ],
            ),
        )
    }

    /// An outline containing a chain of `depth` nested outline elements.
    fn nested_outline(depth: u32) -> (TestSpace, ExGuid) {
        let mut space = TestSpace::default();
        let mut children = vec![];
        for id in (1..=depth).rev() {
            children = vec![space.add(id, element(children, vec![]))];
        }
        let root = space.add(depth + 1, outline(children));

        (space, root)
    }

    fn parse(space: &TestSpace, root: ExGuid) -> Result<Outline> {
        parse_outline(root, space, &mut parser_context())
    }

    fn assert_error(result: Result<Outline>, message: &str) {
        let error = result.expect_err("outline should be rejected").to_string();
        assert!(error.contains(message), "unexpected error: {error}");
    }

    #[test]
    fn test_self_referencing_element_is_rejected() {
        let mut space = TestSpace::default();
        space.add(1, element(vec![item_id(1)], vec![]));
        let root = space.add(2, outline(vec![item_id(1)]));

        assert_error(parse(&space, root), "is referenced more than once");
    }

    #[test]
    fn test_cycle_through_group_is_rejected() {
        let mut space = TestSpace::default();
        space.add(1, group(vec![item_id(2)]));
        space.add(2, element(vec![item_id(1)], vec![]));
        let root = space.add(3, outline(vec![item_id(1)]));

        assert_error(parse(&space, root), "is referenced more than once");
    }

    #[test]
    fn test_cycle_through_table_cell_is_rejected() {
        let mut space = TestSpace::default();
        let table = add_table(&mut space, 10, vec![item_id(1)]);
        space.add(1, element(vec![], vec![table]));
        let root = space.add(2, outline(vec![item_id(1)]));

        assert_error(parse(&space, root), "is referenced more than once");
    }

    #[test]
    fn test_shared_item_is_rejected() {
        // Without this check, k references per level to the same child expand
        // to k^depth parsed items.
        let mut space = TestSpace::default();
        let shared = space.add(1, element(vec![], vec![]));
        let root = space.add(2, outline(vec![shared, shared]));

        assert_error(parse(&space, root), "is referenced more than once");
    }

    #[test]
    fn test_nesting_up_to_the_depth_limit_is_accepted() {
        let (space, root) = nested_outline(MAX_OUTLINE_NESTING_DEPTH);
        parse(&space, root).unwrap();
    }

    #[test]
    fn test_nesting_beyond_the_depth_limit_is_rejected() {
        let (space, root) = nested_outline(MAX_OUTLINE_NESTING_DEPTH + 1);
        assert_error(
            parse(&space, root),
            "maximum outline nesting depth exceeded",
        );
    }

    #[test]
    fn test_table_cell_nesting_counts_towards_the_depth_limit() {
        let (mut space, _) = nested_outline(MAX_OUTLINE_NESTING_DEPTH);
        let table = add_table(&mut space, 1000, vec![item_id(1)]);
        let wrapper = space.add(2000, element(vec![], vec![table]));
        let root = space.add(2001, outline(vec![wrapper]));

        assert_error(
            parse(&space, root),
            "maximum outline nesting depth exceeded",
        );
    }

    #[test]
    fn test_traversal_state_is_reset_between_outlines() {
        let mut space = TestSpace::default();
        let child = space.add(1, element(vec![], vec![]));
        let root = space.add(2, outline(vec![child]));

        let mut ctx = parser_context();
        parse_outline(root, &space, &mut ctx).unwrap();
        parse_outline(root, &space, &mut ctx).unwrap();
    }
}

/// Parse one child of a table cell into `out`.
///
/// [\[MS-ONE\] 2.2.55] says each child of a table cell MUST be an outline element, and that an
/// outline group inside a table cell "is undefined and SHOULD NOT be set". OneNote for Mac
/// writes them anyway. Rather than fail the whole page, flatten such a group into its elements.
///
/// [\[MS-ONE\] 2.2.55]: https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-one/77ac529f-17ae-4d5a-b1ef-88306b3ad989
pub(crate) fn parse_table_cell_child(
    child_id: ExGuid,
    space: &(impl ObjectSpace + ?Sized),
    ctx: &mut ParserContext,
    out: &mut Vec<OutlineElement>,
) -> Result<()> {
    let is_group = space
        .get_object(child_id)
        .is_some_and(|object| object.id() == PropertySetId::OutlineGroup.as_jcid());
    if !is_group {
        out.push(parse_outline_element(child_id, space, ctx)?);
        return Ok(());
    }

    warn!(
        ctx,
        "table cell contains an outline group; flattening it into the cell"
    );

    fn flatten(items: Vec<OutlineItem>, out: &mut Vec<OutlineElement>) {
        for item in items {
            match item {
                OutlineItem::Element(element) => out.push(element),
                OutlineItem::Group(group) => flatten(group.outlines, out),
            }
        }
    }

    flatten(parse_outline_group(child_id, space, ctx)?.outlines, out);

    Ok(())
}
