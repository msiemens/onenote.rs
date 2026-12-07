use std::collections::{HashMap, HashSet};

use crate::errors::{ErrorKind, Result};
use crate::onestore::desktop::encryption::EncryptionState;
use crate::onestore::desktop::file_structure::{
    TransactionLogFragment, file_node_list_fragment::FileNodeListHeader,
};

/// Maximum nesting depth of file node lists referenced from file nodes.
///
/// Real files nest file node lists only a few levels deep. The limit keeps a
/// crafted chain of distinct lists from exhausting the stack.
pub(crate) const MAX_FILE_NODE_LIST_NESTING_DEPTH: u32 = 32;

#[derive(Default)]
pub(crate) struct ParseContext {
    file_node_count_mapping: HashMap<u32, usize>,

    /// File offsets of all file node list fragments parsed so far.
    ///
    /// Each fragment belongs to exactly one list, so a fragment that is
    /// reached twice is referenced in a cycle or from several places. Both
    /// would make the parser loop forever or expand the same lists
    /// exponentially.
    visited_fragments: HashSet<usize>,

    /// Nesting depth of the file node list being parsed.
    list_depth: u32,

    pub(crate) encryption: EncryptionState,
}

impl ParseContext {
    #[cfg(test)]
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn with_encryption(encryption: EncryptionState) -> Self {
        Self {
            encryption,
            ..Self::default()
        }
    }

    /// Record that the file node list fragment at `location` is being parsed.
    pub(crate) fn visit_fragment(&mut self, location: usize) -> Result<()> {
        if !self.visited_fragments.insert(location) {
            return Err(ErrorKind::MalformedOneStoreData(
                format!("file node list fragment at {location:#x} is referenced more than once")
                    .into(),
            )
            .into());
        }

        Ok(())
    }

    /// Enter a (possibly nested) file node list.
    pub(crate) fn enter_file_node_list(&mut self) -> Result<()> {
        if self.list_depth >= MAX_FILE_NODE_LIST_NESTING_DEPTH {
            return Err(ErrorKind::MalformedOneStoreData(
                "maximum file node list nesting depth exceeded".into(),
            )
            .into());
        }

        // Below MAX_FILE_NODE_LIST_NESTING_DEPTH, checked above.
        self.list_depth = self.list_depth.saturating_add(1);
        Ok(())
    }

    /// Leave a file node list entered with [`Self::enter_file_node_list`].
    pub(crate) fn exit_file_node_list(&mut self) {
        // Paired with a successful `enter_file_node_list`, so never saturates.
        self.list_depth = self.list_depth.saturating_sub(1);
    }

    /// Returns the maximum number of nodes in the provided node list
    pub(crate) fn get_file_node_count(&self, header: &FileNodeListHeader) -> Option<usize> {
        self.file_node_count_mapping
            .get(&header.file_node_list_id)
            .cloned()
    }

    pub(crate) fn update_remaining_nodes_in_fragment(
        &mut self,
        header: &FileNodeListHeader,
        remaining: usize,
    ) {
        self.file_node_count_mapping
            .insert(header.file_node_list_id, remaining);
    }

    pub(crate) fn update_from_transaction_log(&mut self, log: &Vec<TransactionLogFragment>) {
        for fragment in log {
            // See [MS-ONESTORE 2.3.3.2](https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-onestore/c00897d9-d90a-4707-b9fb-58c93e490322)
            // The transaction entries specify the number of nodes in the FileNodeListFragments.
            for entry in &fragment.size_table {
                if entry.is_sentinel() {
                    continue;
                }

                let new_count = entry.transaction_entry_switch as usize;
                if let Some(current_count) = self.file_node_count_mapping.get(&entry.src_id) {
                    if *current_count < new_count {
                        self.file_node_count_mapping.insert(entry.src_id, new_count);
                    }
                } else {
                    self.file_node_count_mapping.insert(entry.src_id, new_count);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_FILE_NODE_LIST_NESTING_DEPTH, ParseContext};

    #[test]
    fn test_fragment_visited_twice_is_rejected() {
        let mut context = ParseContext::new();
        context.visit_fragment(0x400).unwrap();
        context.visit_fragment(0x800).unwrap();

        let error = context.visit_fragment(0x400).unwrap_err().to_string();
        assert!(
            error.contains("is referenced more than once"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn test_file_node_list_nesting_is_limited() {
        let mut context = ParseContext::new();
        for _ in 0..MAX_FILE_NODE_LIST_NESTING_DEPTH {
            context.enter_file_node_list().unwrap();
        }

        let error = context.enter_file_node_list().unwrap_err().to_string();
        assert!(
            error.contains("maximum file node list nesting depth exceeded"),
            "unexpected error: {error}"
        );

        // Leaving a list makes room for another one.
        context.exit_file_node_list();
        context.enter_file_node_list().unwrap();
    }
}
