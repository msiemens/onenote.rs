use super::super::common::{FileChunkReference64, FileChunkReference64x32};
use crate::onestore::desktop::parse::Parse;
use crate::{Reader, errors::Result};

/// See [\[MS-ONESTORE\] 2.3.2.1](https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-onestore/904a92ff-5c38-48d5-b01e-768846e38083)
#[derive(Debug)]
#[allow(dead_code)]
pub(crate) struct FreeChunkListFragment {
    size: u64,
    crc: u32,
    pub(crate) fcr_next_chunk: FileChunkReference64x32,
    fcr_free_chunk: Vec<FileChunkReference64>,
}

impl FreeChunkListFragment {
    pub(crate) fn parse(reader: Reader, size: u64) -> Result<Self> {
        let crc = reader.get_u32()?;
        let fcr_next_chunk = FileChunkReference64x32::parse(reader)?;

        // Length of the free_chunk (see \[MS-ONESTORE\] 2.3.2.1). The crc and
        // fcr_next_chunk take up the first 16 bytes.
        let count = size.checked_sub(16).ok_or_else(|| {
            onestore_parse_error!(
                "FreeChunkListFragment is too small: {size} bytes, need at least 16"
            )
        })? / 16;

        let mut fcr_free_chunk = Vec::new();
        for _i in 0..count {
            fcr_free_chunk.push(FileChunkReference64::parse(reader)?);
        }

        Ok(Self {
            size,
            crc,
            fcr_next_chunk,
            fcr_free_chunk,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::FreeChunkListFragment;
    use crate::reader::Reader;

    #[test]
    fn test_fragment_smaller_than_its_header_is_rejected() {
        let mut reader = Reader::new(&[0; 32]);
        let error = FreeChunkListFragment::parse(&mut reader, 15)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("FreeChunkListFragment is too small"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn test_fragment_with_one_free_chunk_parses() {
        let mut reader = Reader::new(&[0; 32]);
        let fragment = FreeChunkListFragment::parse(&mut reader, 32).unwrap();
        assert_eq!(fragment.fcr_free_chunk.len(), 1);
    }
}
