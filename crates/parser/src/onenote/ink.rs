use crate::errors::{ErrorKind, Result};
use crate::fsshttpb::data::exguid::ExGuid;
use crate::one::property::ink_dimensions::InkDimension;
use crate::one::property_set::{
    ink_container, ink_data_node, ink_stroke_node, stroke_properties_node,
};
use crate::onenote::ParserContext;
use crate::onenote::ink_recognition::InkRecognizedWord;
use crate::onestore::ObjectSpace;
use crate::shared::guid::Guid;

/// An ink object.
#[derive(Clone, Debug)]
pub struct Ink {
    pub(crate) content: InkContent,
    pub(crate) bounding_box: Option<InkBoundingBox>,

    pub(crate) offset_horizontal: Option<f32>,
    pub(crate) offset_vertical: Option<f32>,

    pub(crate) scaling_x: Option<f32>,
    pub(crate) scaling_y: Option<f32>,
}

/// The contents of an [`Ink`] object.
///
/// An ink container is either a leaf with concrete strokes or an intermediate
/// group of nested ink objects.
#[derive(Clone, Debug)]
pub enum InkContent {
    /// A group of nested ink objects.
    InkGroup(Vec<Ink>),
    /// A leaf set of ink strokes.
    Strokes(Vec<InkStroke>),
}

impl Ink {
    /// The ink strokes contained in this ink object.
    ///
    /// Empty for group containers; see [`Ink::child_groups`] for nested ink.
    pub fn ink_strokes(&self) -> &[InkStroke] {
        match &self.content {
            InkContent::InkGroup(_) => &[],
            InkContent::Strokes(strokes) => strokes,
        }
    }

    /// The nested ink groups contained in this ink object.
    ///
    /// Empty for leaf containers; see [`Ink::ink_strokes`] for stroke data.
    pub fn child_groups(&self) -> &[Ink] {
        match &self.content {
            InkContent::InkGroup(children) => children,
            InkContent::Strokes(_) => &[],
        }
    }

    /// The ink object's bounding box.
    pub fn bounding_box(&self) -> Option<InkBoundingBox> {
        self.bounding_box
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

    /// The container's horizontal ink scaling factor (`InkScalingX`), if set.
    ///
    /// The parser already applies a leaf container's factor to its strokes'
    /// points and to its bounding box. A group container's factor is not
    /// applied to the nested ink objects, which carry their own factors.
    pub fn scaling_x(&self) -> Option<f32> {
        self.scaling_x
    }

    /// The container's vertical ink scaling factor (`InkScalingY`), if set.
    ///
    /// See [`Ink::scaling_x`] for how the factor is applied.
    pub fn scaling_y(&self) -> Option<f32> {
        self.scaling_y
    }
}

/// An ink stroke.
#[derive(Clone, Debug)]
pub struct InkStroke {
    pub(crate) path: Vec<InkPoint>,
    pub(crate) pen_tip: Option<u8>,
    pub(crate) transparency: Option<u8>,
    pub(crate) height: f32,
    pub(crate) width: f32,
    pub(crate) color: Option<u32>,
    pub(crate) recognized_word: Option<InkRecognizedWord>,
    pub(crate) ignore_pressure: bool,
    pub(crate) fit_to_curve: bool,
    pub(crate) antialiased: bool,
    pub(crate) raster_operation: Option<u8>,
    pub(crate) dimensions: Vec<InkDimension>,
    /// One entry per dimension; `None` for X and Y, which `path` holds.
    pub(crate) dimension_values: Vec<Option<Vec<i64>>>,
}

impl InkStroke {
    /// The ink stroke's path.
    ///
    /// The path is delta-encoded: the first point holds the absolute start
    /// coordinates and every following point holds its offset from the
    /// previous point. This is the same model as an SVG path made of an `M`
    /// command followed by `l` commands. Use [`InkStroke::absolute_path`] to
    /// get absolute coordinates instead.
    ///
    /// Only X and Y are delta-encoded here: [`InkPoint::pressure`] is always
    /// absolute, like [`InkStroke::dimension_values`].
    ///
    /// Values are in ink units (see [`InkPoint`]).
    pub fn path(&self) -> &[InkPoint] {
        &self.path
    }

    /// The stroke's path as absolute coordinates.
    ///
    /// This accumulates the offsets returned by [`InkStroke::path`], so the
    /// first point is the stroke's start and every following point is its
    /// absolute position. Values are in ink units (see [`InkPoint`]).
    pub fn absolute_path(&self) -> Vec<InkPoint> {
        let mut absolute = Vec::with_capacity(self.path.len());
        let mut x = 0.0_f32;
        let mut y = 0.0_f32;
        for point in &self.path {
            x += point.x();
            y += point.y();
            absolute.push(InkPoint {
                x,
                y,
                pressure: point.pressure,
            });
        }
        absolute
    }

    /// The pen tip used for the ink path.
    ///
    /// The exact meaning is not specified.
    pub fn pen_tip(&self) -> Option<u8> {
        self.pen_tip
    }

    /// The path's transparency
    ///
    /// The exact meaning is not specified. It seems like 0 means translucent and 255 means opaque.
    pub fn transparency(&self) -> Option<u8> {
        self.transparency
    }

    /// The ink stroke's total height.
    pub fn height(&self) -> f32 {
        self.height
    }

    /// The ink stroke's total width.
    ///
    /// The exact meaning is not specified.
    pub fn width(&self) -> f32 {
        self.width
    }

    /// The ink stroke's color.
    ///
    /// The exact meaning is not specified.
    pub fn color(&self) -> Option<u32> {
        self.color
    }

    /// The handwriting-recognition word this stroke is part of, if OneNote for
    /// Windows recognized it.
    ///
    /// Multiple strokes that form the same word share an equal value here. The
    /// same words are also reachable page-wide, in the recognizer's order, via
    /// [`Page::ink_recognition`]. Returns `None` for strokes that are drawing
    /// rather than recognized handwriting.
    ///
    /// [`Page::ink_recognition`]: crate::page::Page::ink_recognition
    pub fn recognized_word(&self) -> Option<&InkRecognizedWord> {
        self.recognized_word.as_ref()
    }

    /// Whether the stroke should be drawn without pressure modulation.
    ///
    /// This does not change [`InkPoint::pressure`]; it is up to the caller
    /// whether to apply the pressure.
    pub fn ignore_pressure(&self) -> bool {
        self.ignore_pressure
    }

    /// Whether the stroke's path should be drawn as a smoothed curve fitted
    /// through the points instead of straight segments.
    pub fn fit_to_curve(&self) -> bool {
        self.fit_to_curve
    }

    /// Whether the stroke should be drawn antialiased.
    pub fn antialiased(&self) -> bool {
        self.antialiased
    }

    /// The raster operation used to draw the stroke.
    ///
    /// The exact meaning is not specified. Highlighter strokes seem to use `9`.
    pub fn raster_operation(&self) -> Option<u8> {
        self.raster_operation
    }

    /// The dimensions (channels) stored for every point of the stroke's path,
    /// such as X, Y and pressure, in storage order.
    pub fn dimensions(&self) -> &[InkDimension] {
        &self.dimensions
    }

    /// The absolute values of the dimension at `index` in
    /// [`InkStroke::dimensions`], one per point of the path.
    ///
    /// Only dimensions other than X and Y have values here: for X and Y this
    /// returns `None`, use [`InkStroke::path`] or [`InkStroke::absolute_path`]
    /// instead. The values are not scaled by the ink container's scaling
    /// factors. Returns `None` if there is no dimension at `index`.
    pub fn dimension_values(&self, index: usize) -> Option<&[i64]> {
        self.dimension_values.get(index)?.as_deref()
    }
}

/// A point in an ink path.
///
/// Coordinates are in ink units. Before scaling, `1 unit = 0.01 mm`, which is
/// `0.0378 px` at 96 DPI. If the ink specifies `InkScalingX`/`InkScalingY`,
/// these factors are already applied, so the physical size of a unit only
/// holds for a scale of `1`. Coordinates are **not** expressed in any
/// page/outline layout unit (e.g. half-inch); that conversion is the caller's
/// responsibility.
#[derive(Copy, Clone, PartialEq, PartialOrd, Debug)]
pub struct InkPoint {
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) pressure: Option<f32>,
}

impl InkPoint {
    /// The point's X coordinate in ink units (`0.01 mm` each).
    pub fn x(&self) -> f32 {
        self.x
    }

    /// The point's Y coordinate in ink units (`0.01 mm` each).
    pub fn y(&self) -> f32 {
        self.y
    }

    /// The point's pressure, normalized from the limits of the stroke's
    /// pressure dimension to `0.0..=1.0`.
    ///
    /// Only the ISF normal pressure dimension
    /// (`7307502d-f9f4-4e18-b3f2-2ce1b1a3610c`) is used. Returns `None` if the
    /// stroke has no such dimension or its limits are empty. The value is
    /// given even if [`InkStroke::ignore_pressure`] is set.
    pub fn pressure(&self) -> Option<f32> {
        self.pressure
    }
}

/// The bounding box of an ink object.
#[derive(Clone, Copy, Debug)]
pub struct InkBoundingBox {
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) height: f32,
    pub(crate) width: f32,
}

impl InkBoundingBox {
    /// The initial X coordinate of the bounding box.
    ///
    /// The exact meaning and unit are not specified.
    pub fn x(&self) -> f32 {
        self.x
    }

    /// The initial Y coordinate of the bounding box.
    ///
    /// The exact meaning and unit are not specified.
    pub fn y(&self) -> f32 {
        self.y
    }

    /// The height of the bounding box.
    ///
    /// The exact meaning and unit are not specified.
    pub fn height(&self) -> f32 {
        self.height
    }

    /// The width of the bounding box.
    ///
    /// The exact meaning and unit are not specified.
    pub fn width(&self) -> f32 {
        self.width
    }

    /// Scale the bounding box by a constant factor.
    pub fn scale(&self, factor: f32) -> InkBoundingBox {
        InkBoundingBox {
            x: self.x * factor,
            y: self.y * factor,
            height: self.height * factor,
            width: self.width * factor,
        }
    }

    fn union(&self, other: Option<InkBoundingBox>) -> InkBoundingBox {
        let Some(other) = other else {
            return *self;
        };

        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        let x2 = (self.x + self.width).max(other.x + other.width);
        let y2 = (self.y + self.height).max(other.y + other.height);

        InkBoundingBox {
            x,
            y,
            height: y2 - y,
            width: x2 - x,
        }
    }
}

pub(crate) fn parse_ink(
    ink_container_id: ExGuid,
    space: &(impl ObjectSpace + ?Sized),
    ctx: &mut ParserContext,
) -> Result<Ink> {
    parse_ink_rec(ink_container_id, space, ctx, 0)
}

// ISF packet property GUIDs of the dimensions the parser interprets.
const X_DIMENSION: Guid = guid!("598a6a8f-52c0-4ba0-93af-af357411a561");
const Y_DIMENSION: Guid = guid!("b53f9f75-04e0-4498-a7ee-c30dbb5a9011");
const NORMAL_PRESSURE_DIMENSION: Guid = guid!("7307502d-f9f4-4e18-b3f2-2ce1b1a3610c");

// Cut maximum recursion depth at 16 to guard against cycles (e.g. an ink node
// declared to recursively contain itself). An explicit error is easier to
// debug than the stack overflow that would otherwise occur.
const MAX_INK_NESTING_DEPTH: u32 = 16;

fn parse_ink_rec(
    ink_container_id: ExGuid,
    space: &(impl ObjectSpace + ?Sized),
    ctx: &mut ParserContext,
    depth: u32,
) -> Result<Ink> {
    if depth > MAX_INK_NESTING_DEPTH {
        return Err(
            ErrorKind::MalformedOneNoteData("maximum ink nesting depth exceeded".into()).into(),
        );
    }

    let container_object = space
        .get_object(ink_container_id)
        .ok_or_else(|| ErrorKind::MalformedOneNoteData("ink container is missing".into()))?;
    let container = ink_container::parse(container_object)?;

    let Some(ink_data_id) = container.ink_data else {
        let Some(children) = container.children else {
            return Ok(Ink {
                content: InkContent::Strokes(vec![]),
                bounding_box: None,
                offset_horizontal: None,
                offset_vertical: None,
                scaling_x: container.ink_scaling_x,
                scaling_y: container.ink_scaling_y,
            });
        };

        let (bounding_box, content) = parse_ink_group(children, space, ctx, depth)?;
        return Ok(Ink {
            bounding_box,
            offset_horizontal: container.offset_from_parent_horiz,
            offset_vertical: container.offset_from_parent_vert,
            scaling_x: container.ink_scaling_x,
            scaling_y: container.ink_scaling_y,
            content,
        });
    };

    let (ink_strokes, bounding_box) = parse_ink_data(
        ink_data_id,
        space,
        container.ink_scaling_x,
        container.ink_scaling_y,
        ctx,
    )?;

    Ok(Ink {
        content: InkContent::Strokes(ink_strokes),
        bounding_box,
        offset_horizontal: container.offset_from_parent_horiz,
        offset_vertical: container.offset_from_parent_vert,
        scaling_x: container.ink_scaling_x,
        scaling_y: container.ink_scaling_y,
    })
}

fn parse_ink_group(
    children: Vec<ExGuid>,
    space: &(impl ObjectSpace + ?Sized),
    ctx: &mut ParserContext,
    depth: u32,
) -> Result<(Option<InkBoundingBox>, InkContent)> {
    let mut ink_contents = Vec::with_capacity(children.len());
    let mut bbox = None;

    for child_id in children {
        // `depth` is at most MAX_INK_NESTING_DEPTH here, so this never saturates.
        let child = parse_ink_rec(child_id, space, ctx, depth.saturating_add(1))?;
        if let Some(child_bbox) = &child.bounding_box {
            bbox = Some(child_bbox.union(bbox));
        }
        ink_contents.push(child);
    }

    Ok((bbox, InkContent::InkGroup(ink_contents)))
}

pub(crate) fn parse_ink_data(
    ink_data_id: ExGuid,
    space: &(impl ObjectSpace + ?Sized),
    scale_x: Option<f32>,
    scale_y: Option<f32>,
    ctx: &mut ParserContext,
) -> Result<(Vec<InkStroke>, Option<InkBoundingBox>)> {
    let Some(ink_data_object) = space.get_object(ink_data_id) else {
        warn!(
            ctx,
            "ink data object {:?} not found, skipping ink", ink_data_id
        );
        return Ok((vec![], None));
    };
    let ink_data = ink_data_node::parse(ink_data_object, ctx)?;

    let strokes = ink_data
        .strokes
        .iter()
        .copied()
        .map(|ink_stroke_id| parse_ink_stroke(ink_stroke_id, space, scale_x, scale_y, ctx))
        .collect::<Result<_>>()?;

    let scale_x = scale_x.unwrap_or(1.0);
    let scale_y = scale_y.unwrap_or(1.0);

    let bounding_box = ink_data
        .bounding_box
        .map(|[x_min, y_min, x_max, y_max]| InkBoundingBox {
            x: x_min as f32 * scale_x,
            y: y_min as f32 * scale_y,
            width: (x_max as f32 - x_min as f32) * scale_x,
            height: (y_max as f32 - y_min as f32) * scale_y,
        });

    Ok((strokes, bounding_box))
}

fn parse_ink_stroke(
    ink_stroke_id: ExGuid,
    space: &(impl ObjectSpace + ?Sized),
    scale_x: Option<f32>,
    scale_y: Option<f32>,
    ctx: &mut ParserContext,
) -> Result<InkStroke> {
    let object = space
        .get_object(ink_stroke_id)
        .ok_or_else(|| ErrorKind::MalformedOneNoteData("ink stroke node is missing".into()))?;
    let data = ink_stroke_node::parse(object, ctx)?;

    let props_object = space.get_object(data.properties).ok_or_else(|| {
        ErrorKind::MalformedOneNoteData("ink stroke properties node is missing".into())
    })?;
    let props = stroke_properties_node::parse(props_object)?;

    let recognized_word = ctx.recognized_words.get(&ink_stroke_id).cloned();

    build_ink_stroke(data.path, props, scale_x, scale_y, recognized_word)
}

fn build_ink_stroke(
    data: Vec<i64>,
    props: stroke_properties_node::Data,
    scale_x: Option<f32>,
    scale_y: Option<f32>,
    recognized_word: Option<InkRecognizedWord>,
) -> Result<InkStroke> {
    let dimension_values = parse_dimension_values(&data, &props.dimensions)?;
    let path = parse_ink_path(&data, &props, &dimension_values, scale_x, scale_y)?;

    Ok(InkStroke {
        path,
        pen_tip: props.pen_tip,
        transparency: props.transparency,
        height: props.ink_height,
        width: props.ink_width,
        color: props.color,
        recognized_word,
        ignore_pressure: props.ignore_pressure,
        fit_to_curve: props.fit_to_curve,
        antialiased: props.antialiased,
        raster_operation: props.raster_operation,
        dimensions: props.dimensions,
        dimension_values,
    })
}

/// Splits the stored path into one column per dimension. The path stores all
/// values of one dimension after another, in the order of `dimensions`.
fn dimension_column<'a>(
    data: &'a [i64],
    dimensions: &[InkDimension],
    index: usize,
) -> Result<&'a [i64]> {
    let len = data.len().checked_div(dimensions.len()).unwrap_or_default();

    index
        .checked_mul(len)
        .and_then(|start| data.get(start..start.checked_add(len)?))
        .ok_or_else(|| {
            ErrorKind::MalformedOneNoteData("ink stroke path is too short".into()).into()
        })
}

/// Accumulates every dimension's delta-encoded values to absolute values.
/// X and Y are checked but not kept, the path holds them.
fn parse_dimension_values(
    data: &[i64],
    dimensions: &[InkDimension],
) -> Result<Vec<Option<Vec<i64>>>> {
    dimensions
        .iter()
        .enumerate()
        .map(|(index, dimension)| {
            let mut value: i64 = 0;
            let values = dimension_column(data, dimensions, index)?
                .iter()
                .map(|delta| {
                    value = value.checked_add(*delta).ok_or_else(|| {
                        ErrorKind::MalformedOneNoteData(
                            "ink stroke dimension value overflows".into(),
                        )
                    })?;
                    Ok(value)
                })
                .collect::<Result<Vec<_>>>()?;

            let is_xy = dimension.id == X_DIMENSION || dimension.id == Y_DIMENSION;
            Ok((!is_xy).then_some(values))
        })
        .collect()
}

fn parse_ink_path(
    data: &[i64],
    props: &stroke_properties_node::Data,
    dimension_values: &[Option<Vec<i64>>],
    scale_x: Option<f32>,
    scale_y: Option<f32>,
) -> Result<Vec<InkPoint>> {
    // Find dimension indexes
    let idx_x = props
        .dimensions
        .iter()
        .position(|d| d.id == X_DIMENSION)
        .ok_or_else(|| {
            ErrorKind::MalformedOneNoteData("ink stroke properties has no x dimension".into())
        })?;
    let idx_y = props
        .dimensions
        .iter()
        .position(|d| d.id == Y_DIMENSION)
        .ok_or_else(|| {
            ErrorKind::MalformedOneNoteData("ink stroke properties has no y dimension".into())
        })?;

    let pressure = props
        .dimensions
        .iter()
        .zip(dimension_values)
        .find(|(d, _)| d.id == NORMAL_PRESSURE_DIMENSION)
        .and_then(|(d, values)| Some((d, values.as_ref()?)));

    let x = dimension_column(data, &props.dimensions, idx_x)?;
    let y = dimension_column(data, &props.dimensions, idx_y)?;

    let scale_x = scale_x.unwrap_or(1.0);
    let scale_y = scale_y.unwrap_or(1.0);

    let path = x
        .iter()
        .zip(y)
        .enumerate()
        .map(|(i, (x, y))| InkPoint {
            x: scale_x * *x as f32,
            y: scale_y * *y as f32,
            pressure: pressure.and_then(|(dim, values)| {
                normalize_pressure(*values.get(i)?, dim.limit_lower, dim.limit_upper)
            }),
        })
        .collect();

    Ok(path)
}

/// Maps an absolute pressure value from `lower..=upper` to `0.0..=1.0`.
fn normalize_pressure(value: i64, lower: i32, upper: i32) -> Option<f32> {
    let range = i64::from(upper).checked_sub(i64::from(lower))?;
    if range <= 0 {
        return None;
    }
    let offset = value.saturating_sub(i64::from(lower));

    Some((offset as f32 / range as f32).clamp(0.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::one::property_set::stroke_properties_node::Data;

    fn dimension(id: Guid, limit_lower: i32, limit_upper: i32) -> InkDimension {
        InkDimension {
            id,
            limit_lower,
            limit_upper,
            units: 0,
            resolution: 0.0,
        }
    }

    /// A synthetic stroke-properties node carrying exactly the two well-known
    /// ISF dimension records the parser looks up (X first, then Y).
    fn stroke_properties() -> Data {
        Data {
            antialiased: false,
            fit_to_curve: false,
            ignore_pressure: false,
            pen_tip: None,
            raster_operation: None,
            transparency: None,
            ink_height: 0.0,
            ink_width: 0.0,
            color: None,
            dimensions: vec![dimension(X_DIMENSION, 0, 0), dimension(Y_DIMENSION, 0, 0)],
        }
    }

    fn build(data: Vec<i64>, props: Data) -> Result<InkStroke> {
        build_ink_stroke(data, props, None, None, None)
    }

    /// Parses a stroke from dimension-first storage: all X values, then all Y
    /// values (x = [500, 12, 15], y = [300, -3, 2]).
    fn stroke() -> InkStroke {
        build(vec![500, 12, 15, 300, -3, 2], stroke_properties()).expect("parses")
    }

    #[test]
    fn path_keeps_the_stored_delta_encoding() {
        assert_eq!(
            stroke().path(),
            [
                InkPoint {
                    x: 500.0,
                    y: 300.0,
                    pressure: None
                },
                InkPoint {
                    x: 12.0,
                    y: -3.0,
                    pressure: None
                },
                InkPoint {
                    x: 15.0,
                    y: 2.0,
                    pressure: None
                },
            ]
        );
    }

    #[test]
    fn absolute_path_accumulates_the_stored_deltas() {
        assert_eq!(
            stroke().absolute_path(),
            [
                InkPoint {
                    x: 500.0,
                    y: 300.0,
                    pressure: None
                },
                InkPoint {
                    x: 512.0,
                    y: 297.0,
                    pressure: None
                },
                InkPoint {
                    x: 527.0,
                    y: 299.0,
                    pressure: None
                },
            ]
        );
    }

    fn pressure_properties(lower: i32, upper: i32) -> Data {
        let mut props = stroke_properties();
        props
            .dimensions
            .push(dimension(NORMAL_PRESSURE_DIMENSION, lower, upper));
        props
    }

    /// X, Y and pressure, three points each: x = [0, 1, 1], y = [0, 1, 1],
    /// followed by the given pressure deltas.
    fn pressure_data(pressure: [i64; 3]) -> Vec<i64> {
        let mut data = vec![0, 1, 1, 0, 1, 1];
        data.extend(pressure);
        data
    }

    fn pressure_stroke(lower: i32, upper: i32, pressure: [i64; 3]) -> Result<InkStroke> {
        build(pressure_data(pressure), pressure_properties(lower, upper))
    }

    fn pressures(path: &[InkPoint]) -> Vec<Option<f32>> {
        path.iter().map(InkPoint::pressure).collect()
    }

    #[test]
    fn parses_three_dimensions() {
        let stroke = pressure_stroke(100, 1100, [600, 100, -200]).expect("parses");

        assert_eq!(stroke.dimensions().len(), 3);
        assert_eq!(stroke.dimension_values(0), None);
        assert_eq!(stroke.dimension_values(1), None);
        assert_eq!(stroke.dimension_values(2), Some(&[600, 700, 500][..]));
        assert_eq!(stroke.dimension_values(3), None);
        assert_eq!(pressures(stroke.path()), [Some(0.5), Some(0.6), Some(0.4)]);
        assert_eq!(
            pressures(&stroke.absolute_path()),
            [Some(0.5), Some(0.6), Some(0.4)]
        );
    }

    #[test]
    fn ignore_pressure_keeps_values() {
        let mut props = pressure_properties(100, 1100);
        props.ignore_pressure = true;
        let stroke = build(pressure_data([600, 100, -200]), props).expect("parses");

        assert!(stroke.ignore_pressure());
        assert_eq!(pressures(stroke.path()), [Some(0.5), Some(0.6), Some(0.4)]);
    }

    #[test]
    fn stroke_flags_are_exposed() {
        let plain = stroke();
        assert!(!plain.fit_to_curve());
        assert!(!plain.antialiased());
        assert_eq!(plain.raster_operation(), None);

        let mut props = stroke_properties();
        props.fit_to_curve = true;
        props.antialiased = true;
        props.raster_operation = Some(9);
        let flagged = build(vec![0, 0], props).expect("parses");
        assert!(flagged.fit_to_curve());
        assert!(flagged.antialiased());
        assert_eq!(flagged.raster_operation(), Some(9));
    }

    #[test]
    fn unknown_extra_dimension_is_exposed() {
        let altitude = guid!("82dec5c7-f6ba-4906-894f-66d68dfc456c");
        let mut props = pressure_properties(0, 1000);
        props.dimensions.push(dimension(altitude, 0, 1000));
        let data = vec![0, 1, 1, 0, 1, 1, 500, 0, 0, 10, 20, -5];
        let stroke = build(data, props).expect("parses");

        assert_eq!(stroke.dimensions().len(), 4);
        assert_eq!(stroke.dimensions()[3].id(), altitude.0);
        assert_eq!(stroke.dimension_values(3), Some(&[10, 30, 25][..]));
        assert_eq!(pressures(stroke.path()), [Some(0.5), Some(0.5), Some(0.5)]);

        // Without the pressure GUID, a dimension with a 0-based range is not pressure.
        let mut props = stroke_properties();
        props.dimensions.push(dimension(altitude, 0, 1000));
        let stroke = build(vec![0, 1, 1, 0, 1, 1, 10, 20, -5], props).expect("parses");
        assert_eq!(stroke.dimension_values(2), Some(&[10, 30, 25][..]));
        assert_eq!(pressures(stroke.path()), [None, None, None]);
    }

    #[test]
    fn degenerate_pressure_limits() {
        let equal = pressure_stroke(500, 500, [600, 100, -200]).expect("parses");
        let inverted = pressure_stroke(1000, 0, [600, 100, -200]).expect("parses");

        assert_eq!(pressures(equal.path()), [None, None, None]);
        assert_eq!(pressures(inverted.path()), [None, None, None]);
        assert_eq!(inverted.dimension_values(2), Some(&[600, 700, 500][..]));
    }

    #[test]
    fn pressure_overflow_is_an_error() {
        let error = pressure_stroke(0, 1000, [i64::MAX, 1, 0])
            .expect_err("overflow is rejected")
            .to_string();

        assert!(error.contains("Malformed OneNote data"), "{error}");
    }

    #[test]
    fn x_overflow_is_an_error() {
        let error = build(vec![i64::MAX, 1, 0, 0], stroke_properties())
            .expect_err("overflow is rejected")
            .to_string();

        assert!(error.contains("Malformed OneNote data"), "{error}");
    }

    #[test]
    fn scaled_container_scales_points_not_pressure() {
        let stroke = build_ink_stroke(
            pressure_data([600, 100, -200]),
            pressure_properties(100, 1100),
            Some(2.0),
            Some(0.5),
            None,
        )
        .expect("parses");

        assert_eq!(
            stroke.absolute_path(),
            [
                InkPoint {
                    x: 0.0,
                    y: 0.0,
                    pressure: Some(0.5)
                },
                InkPoint {
                    x: 2.0,
                    y: 0.5,
                    pressure: Some(0.6)
                },
                InkPoint {
                    x: 4.0,
                    y: 1.0,
                    pressure: Some(0.4)
                },
            ]
        );
        assert_eq!(stroke.dimension_values(2), Some(&[600, 700, 500][..]));
    }

    #[test]
    fn dimension_record_units_and_resolution() {
        let id = uuid::uuid!("598a6a8f-52c0-4ba0-93af-af357411a561");
        let mut record = id.to_bytes_le().to_vec();
        record.extend((-5_i32).to_le_bytes());
        record.extend(1_000_000_i32.to_le_bytes());
        record.extend(2_u32.to_le_bytes());
        record.extend(1000.0_f32.to_le_bytes());
        assert_eq!(record.len(), 32);

        let dimension = InkDimension::parse_entry(&record).expect("parses");

        assert_eq!(dimension.id(), id);
        assert_eq!(dimension.limit_lower(), -5);
        assert_eq!(dimension.limit_upper(), 1_000_000);
        assert_eq!(dimension.units(), 2);
        assert_eq!(dimension.resolution(), 1000.0);
    }
}
