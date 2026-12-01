use super::super::common::FileChunkReference64x32;
use crate::Reader;
use crate::errors::{ErrorKind, Result};
use crate::onestore::desktop::parse::{Parse, ParseWithCount};
use onenote_parser_macros::Parse;

/// See [\[MS-ONESTORE\] 2.3.3.1](https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-onestore/158030a2-dbf0-4b92-bf6e-1a91a403aebd)
#[derive(Debug)]
#[allow(dead_code)]
pub(crate) struct TransactionLogFragment {
    pub(crate) size_table: Vec<TransactionEntry>,
    pub(crate) next_fragment: FileChunkReference64x32,
}

impl ParseWithCount for TransactionLogFragment {
    fn parse(reader: Reader, size: usize) -> Result<Self> {
        // The next fragment reference takes up the last 12 bytes.
        let size_table_count = size.checked_sub(12).ok_or_else(|| {
            onestore_parse_error!(
                "TransactionLogFragment is too small: {size} bytes, need at least 12"
            )
        })? / 8;
        let mut size_table = Vec::new();
        let mut last_was_sentinel = false;
        for _i in 0..size_table_count {
            let entry = TransactionEntry::parse(reader)?;

            if entry.is_sentinel() {
                last_was_sentinel = true;
            } else {
                size_table.push(entry);
            }
        }

        // According to \[MS-ONESTORE\] 2.3.3.1, the size_table should terminate with a
        // sentinel entry.
        if size_table_count > 0 && !last_was_sentinel {
            return Err(
                ErrorKind::MalformedOneStoreData(
                    format!(
                        "The size_table must end in a sentinel entry. Total entries: {}. Last entry: {:?}",
                        size_table_count,
                        size_table.last()
                    ).into()
                ).into()
            );
        }

        Ok(Self {
            size_table,
            next_fragment: FileChunkReference64x32::parse(reader)?,
        })
    }
}

/// See [\[MS-ONESTORE\] 2.3.3.2](https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-onestore/c00897d9-d90a-4707-b9fb-58c93e490322)
#[derive(Debug, Parse)]
#[allow(dead_code)]
pub(crate) struct TransactionEntry {
    pub(crate) src_id: u32,
    pub(crate) transaction_entry_switch: u32,
}

impl TransactionEntry {
    pub(crate) fn is_sentinel(&self) -> bool {
        self.src_id == 0x00000001
    }
}

#[cfg(test)]
mod tests {
    use super::TransactionLogFragment;
    use crate::onestore::desktop::parse::ParseWithCount;
    use crate::reader::Reader;

    #[test]
    fn test_fragment_smaller_than_next_fragment_reference_is_rejected() {
        let mut reader = Reader::new(&[0; 16]);
        let error = TransactionLogFragment::parse(&mut reader, 11)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("TransactionLogFragment is too small"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn test_fragment_with_sentinel_parses() {
        let mut data = Vec::new();
        // A sentinel entry, then a nil next fragment reference.
        data.extend_from_slice(&1u32.to_le_bytes());
        data.extend_from_slice(&0u32.to_le_bytes());
        data.extend_from_slice(&u64::MAX.to_le_bytes());
        data.extend_from_slice(&0u32.to_le_bytes());

        let fragment = TransactionLogFragment::parse(&mut Reader::new(&data), data.len()).unwrap();
        assert!(fragment.size_table.is_empty());
    }
}
