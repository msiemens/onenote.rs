//! Helpers for building object spaces from synthetic objects in unit tests.

use crate::fsshttpb::data::cell_id::CellId;
use crate::fsshttpb::data::exguid::ExGuid;
use crate::one::property::PropertyType;
use crate::one::property_set::PropertySetId;
use crate::onenote::ParserContext;
use crate::onestore::shared::compact_id::CompactId;
use crate::onestore::shared::object_prop_set::ObjectPropSet;
use crate::onestore::shared::prop_set::PropertySet;
use crate::onestore::{MappingTable, Object, ObjectSpace};
use crate::reader::Reader;
use crate::shared::guid::Guid;
use crate::warn::Report;
use std::collections::HashMap;
use std::rc::Rc;

/// An object space holding synthetic objects.
#[derive(Debug, Default)]
pub(crate) struct TestSpace {
    objects: HashMap<ExGuid, Object>,
    content_root: Option<ExGuid>,
}

impl TestSpace {
    /// Add `object` with the ID `item_id(id)`.
    pub(crate) fn add(&mut self, id: u32, object: Object) -> ExGuid {
        let id = item_id(id);
        self.objects.insert(id, object);
        id
    }

    pub(crate) fn set_content_root(&mut self, id: ExGuid) {
        self.content_root = Some(id);
    }
}

impl ObjectSpace for TestSpace {
    fn get_object(&self, id: ExGuid) -> Option<&Object> {
        self.objects.get(&id)
    }

    fn content_root(&self) -> Option<ExGuid> {
        self.content_root
    }

    fn metadata_root(&self) -> Option<ExGuid> {
        None
    }
}

/// Resolves the n-th object reference of an object to the n-th `ExGuid`.
struct TestMapping(Vec<ExGuid>);

impl MappingTable for TestMapping {
    fn resolve_id(&self, index: usize, _id: &CompactId) -> Option<ExGuid> {
        self.0.get(index).copied()
    }

    fn get_object_space(&self, _index: usize, _id: &CompactId) -> Option<CellId> {
        None
    }
}

/// A property value of a synthetic object.
pub(crate) enum Value {
    /// The encoded value of a scalar or byte-vector property.
    Bytes(Vec<u8>),
    /// A single object reference.
    Ref(ExGuid),
    /// An array of object references.
    Refs(Vec<ExGuid>),
}

pub(crate) fn item_id(value: u32) -> ExGuid {
    ExGuid::from_guid(Guid::nil(), value)
}

pub(crate) fn u32_value(value: u32) -> Value {
    Value::Bytes(value.to_le_bytes().to_vec())
}

/// Build an object by encoding `properties` as a property set.
pub(crate) fn object(id: PropertySetId, properties: Vec<(PropertyType, Value)>) -> Object {
    let mut bytes = (properties.len() as u16).to_le_bytes().to_vec();
    for (property, _) in &properties {
        bytes.extend_from_slice(&(*property as u32).to_le_bytes());
    }

    let mut references = Vec::new();
    for (_, value) in properties {
        match value {
            Value::Bytes(value) => bytes.extend_from_slice(&value),
            Value::Ref(id) => references.push(id),
            Value::Refs(ids) => {
                bytes.extend_from_slice(&(ids.len() as u32).to_le_bytes());
                references.extend(ids);
            }
        }
    }

    let properties =
        PropertySet::parse(&mut Reader::new(&bytes)).expect("test property set should parse");

    Object {
        context_id: Default::default(),
        jc_id: id.as_jcid(),
        props: ObjectPropSet {
            object_ids: references
                .iter()
                .map(|_| CompactId {
                    n: 0,
                    guid_index: 0,
                })
                .collect(),
            properties,
            ..Default::default()
        },
        file_data: None,
        mapping: Rc::new(TestMapping(references)),
    }
}

pub(crate) fn parser_context() -> ParserContext {
    ParserContext {
        page: None,
        report: Report::new(),
        recognized_words: Default::default(),
        outline: Default::default(),
    }
}
