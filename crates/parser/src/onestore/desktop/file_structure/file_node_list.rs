use crate::errors::{ErrorKind, Result};

use crate::onestore::desktop::common::{FileChunkReference, FileChunkReference64x32};
use crate::onestore::desktop::file_node::{FileNode, FileNodeData};
use crate::onestore::desktop::file_structure::{FileNodeListFragment, ParseContext};

#[derive(Debug, Clone, Default)]
pub(crate) struct FileNodeList {
    pub(crate) file_node_sequence: Vec<FileNode>,
}

impl FileNodeList {
    /// Parse the file node list whose first fragment `list_ref` points to.
    pub(crate) fn parse(
        reader: &crate::reader::Reader,
        context: &mut ParseContext,
        list_ref: &impl FileChunkReference,
    ) -> Result<Self> {
        context.enter_file_node_list()?;
        let list = Self::parse_fragments(reader, context, list_ref);
        context.exit_file_node_list();

        list
    }

    fn parse_fragments(
        reader: &crate::reader::Reader,
        context: &mut ParseContext,
        list_ref: &impl FileChunkReference,
    ) -> Result<Self> {
        let mut builder = FileNodeListBuilder {
            next_fragment_id: 0,
            file_node_sequence: Vec::new(),
        };

        let mut next_fragment_ref =
            builder.add_fragment(FileNodeListFragment::parse_at(reader, context, list_ref)?)?;

        while !next_fragment_ref.is_fcr_nil() && !next_fragment_ref.is_fcr_zero() {
            let fragment = FileNodeListFragment::parse_at(reader, context, &next_fragment_ref)?;
            next_fragment_ref = builder.add_fragment(fragment)?;
        }
        Ok(Self {
            file_node_sequence: builder.file_node_sequence,
        })
    }

    /// Iterate over the .fnd fields for all toplevel nodes
    pub(crate) fn iter_data(&self) -> FileNodeDataIterator<'_> {
        FileNodeDataIterator::new(self)
    }
}

struct FileNodeListBuilder {
    pub(crate) file_node_sequence: Vec<FileNode>,

    // Used for validation during construction
    next_fragment_id: u32,
}

impl FileNodeListBuilder {
    fn add_fragment(&mut self, fragment: FileNodeListFragment) -> Result<FileChunkReference64x32> {
        let fragment_sequence = fragment.header.n_fragment_sequence;
        if fragment_sequence != self.next_fragment_id {
            return Err(ErrorKind::MalformedOneStoreData(
                format!(
                    "Invalid n_fragment_sequence. Was {}, expected {}",
                    fragment_sequence, self.next_fragment_id
                )
                .into(),
            )
            .into());
        }
        self.next_fragment_id = fragment_sequence
            .checked_add(1)
            .ok_or_else(|| onestore_parse_error!("Too many file node list fragments"))?;

        for item in fragment
            .file_nodes
            .iter()
            .filter(|f| !matches!(f.fnd, FileNodeData::ChunkTerminatorFND))
        {
            self.file_node_sequence.push(item.clone());
        }
        let next_fragment_ref = fragment.next_fragment.clone();
        Ok(next_fragment_ref)
    }
}

pub(crate) struct FileNodeDataIterator<'a> {
    data: &'a FileNodeList,
    index: usize,
}

impl<'a> FileNodeDataIterator<'a> {
    fn new(node_list: &'a FileNodeList) -> Self {
        FileNodeDataIterator {
            data: node_list,
            index: 0,
        }
    }

    pub(crate) fn peek(&self) -> Option<&'a FileNodeData> {
        self.data
            .file_node_sequence
            .get(self.index)
            .map(|node| &node.fnd)
    }

    pub(crate) fn get_index(&self) -> usize {
        self.index
    }
}

impl<'a> Iterator for FileNodeDataIterator<'a> {
    type Item = &'a FileNodeData;

    fn next(&mut self) -> Option<Self::Item> {
        let target_index = self.index;
        self.index = self.index.saturating_add(1);
        self.data
            .file_node_sequence
            .get(target_index)
            .map(|node| &node.fnd)
    }
}
