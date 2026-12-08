use crate::errors::{ErrorKind, Result};
use crate::one::property::PropertyType;
use crate::onestore::Object;
use crate::reader::Reader;
use crate::shared::guid::Guid;

/// A dimension (channel) of an ink stroke's path, such as X, Y or pressure.
///
/// Each record identifies the dimension by its ISF packet property GUID, for
/// example `598a6a8f-52c0-4ba0-93af-af357411a561` (X),
/// `b53f9f75-04e0-4498-a7ee-c30dbb5a9011` (Y) or
/// `7307502d-f9f4-4e18-b3f2-2ce1b1a3610c` (normal pressure).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct InkDimension {
    pub(crate) id: Guid,
    pub(crate) limit_lower: i32,
    pub(crate) limit_upper: i32,
    pub(crate) units: u32,
    pub(crate) resolution: f32,
}

impl InkDimension {
    /// The ISF packet property GUID that identifies the dimension.
    pub fn id(&self) -> uuid::Uuid {
        self.id.0
    }

    /// The lower limit of the dimension's values.
    pub fn limit_lower(&self) -> i32 {
        self.limit_lower
    }

    /// The upper limit of the dimension's values.
    pub fn limit_upper(&self) -> i32 {
        self.limit_upper
    }

    /// The unit of the dimension's values.
    ///
    /// The exact meaning is not specified. The values seem to follow the ISF
    /// property metrics (e.g. `2` for centimeters, `4` for radians, `0` for
    /// no unit).
    pub fn units(&self) -> u32 {
        self.units
    }

    /// The resolution of the dimension's values per unit.
    ///
    /// The exact meaning is not specified. `0.0` seems to mean "unknown".
    pub fn resolution(&self) -> f32 {
        self.resolution
    }

    pub(crate) fn parse(prop_type: PropertyType, object: &Object) -> Result<Vec<InkDimension>> {
        let data = match object.props.get(prop_type) {
            Some(value) => value.to_vec().ok_or_else(|| {
                ErrorKind::MalformedOneNoteFileData("ink dimensions is not a vec".into())
            })?,
            None => return Ok(Vec::new()),
        };

        data.chunks_exact(32)
            .map(InkDimension::parse_entry)
            .collect::<Result<Vec<_>>>()
    }

    pub(crate) fn parse_entry(data: &[u8]) -> Result<InkDimension> {
        let mut reader = Reader::new(data);
        let id = Guid::parse(&mut reader)?;
        let limit_lower = reader.get_u32()? as i32;
        let limit_upper = reader.get_u32()? as i32;
        let units = reader.get_u32()?;
        let resolution = reader.get_f32()?;

        Ok(InkDimension {
            id,
            limit_lower,
            limit_upper,
            units,
            resolution,
        })
    }
}
