use std::collections::HashMap;

use crate::errors::{ErrorKind, Result};
use crate::fsshttpb::data::exguid::ExGuid;
use crate::onestore::Object;
use crate::onestore::desktop::file_node::FileNodeData;
use crate::onestore::desktop::file_node::object_space_manifest::ObjectSpaceManifestListReferenceFND;
use crate::onestore::desktop::file_structure::FileNodeDataIterator;
use crate::onestore::desktop::objects::parse_context::ParseContext;
use crate::onestore::desktop::objects::revision::RootRole;
use crate::onestore::desktop::objects::revision_manifest_list::RevisionManifestList;

/// A collection of objects, referenced from the root file node list.
///
/// See [\[MS-ONESTORE\] 2.1.4](https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-onestore/1329433f-02a5-4e83-ab41-80d57ade38d9)
#[derive(Debug)]
pub(crate) struct ObjectSpace {
    pub(crate) id: ExGuid,
    roots: HashMap<RootRole, ExGuid>,
    objects: HashMap<ExGuid, Object>,
}

impl ObjectSpace {
    pub(crate) fn try_parse<'a>(
        iterator: &mut FileNodeDataIterator<'a>,
        context: &ParseContext<'a>,
    ) -> Result<Option<Self>> {
        let next = iterator.peek();

        match next {
            Some(FileNodeData::ObjectSpaceManifestListReferenceFND(list_reference)) => {
                iterator.next();
                Ok(Some(Self::parse(iterator, list_reference, context)?))
            }
            _ => Ok(None),
        }
    }

    fn parse<'a>(
        _iterator: &mut FileNodeDataIterator<'a>,
        list_reference: &ObjectSpaceManifestListReferenceFND,
        context: &ParseContext<'a>,
    ) -> Result<Self> {
        let id = list_reference.gosid.into();
        let context = &context.with_context_id(id);
        // MS-ONESTORE 2.1.6: only the last revision manifest list counts, so an
        // earlier one is no stand-in. Name the real cause when the last one is empty.
        if list_reference
            .last_revision
            .list
            .file_node_sequence
            .is_empty()
        {
            return Err(ErrorKind::MalformedOneStoreData(
                format!(
                    "The last RevisionManifestListReferenceFND of object space {:?} references no data (fcrZero or fcrNil)",
                    id
                )
                .into(),
            )
            .into());
        }

        let mut list_iterator = list_reference.last_revision.list.iter_data();
        let mut roots = HashMap::new();
        let mut objects = HashMap::new();

        let parsed = RevisionManifestList::try_parse_into(
            &mut list_iterator,
            context,
            &mut roots,
            &mut objects,
        )?;

        if parsed.is_none() {
            return Err(ErrorKind::MalformedOneStoreData(
                "ObjectSpace should point to a RevisionManifestList".into(),
            )
            .into());
        }

        Ok(Self { id, roots, objects })
    }
}

impl crate::onestore::ObjectSpace for ObjectSpace {
    fn get_object(&self, id: ExGuid) -> Option<&Object> {
        self.objects.get(&id)
    }

    fn content_root(&self) -> Option<ExGuid> {
        self.roots.get(&RootRole::DefaultContent).copied()
    }

    fn metadata_root(&self) -> Option<ExGuid> {
        self.roots.get(&RootRole::MetadataRoot).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::onestore::desktop::file_node::shared::PointerToListFND;
    use crate::onestore::desktop::file_structure::FileNodeList;
    use crate::shared::guid::Guid;

    #[test]
    fn an_empty_last_revision_names_its_cause() {
        let list_reference = ObjectSpaceManifestListReferenceFND {
            gosid: crate::onestore::desktop::ExGuid {
                guid: Guid::nil(),
                value: 1,
            },
            last_revision: PointerToListFND {
                list: FileNodeList::default(),
            },
        };
        let outer = FileNodeList::default();
        let mut iterator = outer.iter_data();
        let context = ParseContext::new();
        let error = ObjectSpace::parse(&mut iterator, &list_reference, &context)
            .expect_err("an empty last revision is not an object space");
        assert!(
            error.to_string().contains("references no data"),
            "unexpected error: {error}"
        );
    }
}
