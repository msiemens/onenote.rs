use crate::errors::{Error, Result};
use crate::onestore::desktop::encryption::object_key::ObjectKey;
use crate::onestore::desktop::file_node::FileNodeData;
use crate::onestore::desktop::file_node::shared::FileData;
use crate::onestore::desktop::file_node::shared::FileDataStoreListReferenceFND;
use crate::onestore::desktop::file_structure::FileNodeDataIterator;
use crate::onestore::shared::file_blob::FileBlob;
use crate::shared::guid::Guid;
use std::io::Read;

/// See [MS-ONESTORE 2.5.21](https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-onestore/2701cc42-3601-49f9-a3ba-7c40cd8a2be9)
#[derive(Debug, Clone)]
pub(crate) struct FileDataStore {
    pub(crate) files: Vec<File>,

    /// The key of a password-protected section. Its files are decrypted when
    /// they are looked up.
    pub(crate) key: Option<ObjectKey>,
}

#[derive(Debug, Clone)]
pub(crate) struct File {
    id: Guid,
    pub(crate) file_data: FileData,
}

impl FileDataStore {
    pub(crate) fn try_parse(iterator: &mut FileNodeDataIterator) -> Result<Option<Self>> {
        if let Some(FileNodeData::FileDataStoreListReferenceFND(data)) = iterator.peek() {
            iterator.next();
            Ok(Some(Self::from_reference(data)?))
        } else {
            Ok(None)
        }
    }

    fn from_reference(reference: &FileDataStoreListReferenceFND) -> Result<Self> {
        let iterator = reference.list.iter_data();
        let mut files = Vec::new();
        for item in iterator {
            if let FileNodeData::FileDataStoreObjectReferenceFND(item) = item {
                files.push(File {
                    id: item.guid,
                    file_data: item.target.file_data.clone(),
                })
            } else {
                return Err(onestore_parse_error!(
                    "Unexpected item in file list: {:?}. Expected FileDataStoreObjectReferenceFND",
                    item
                )
                .into());
            }
        }

        Ok(Self { files, key: None })
    }

    pub(crate) fn find_file(&self, id: &str) -> Result<FileBlob> {
        let guid = Guid::from_str(id)?;
        let file = self
            .files
            .iter()
            .find(|file| file.id == guid)
            .ok_or_else(|| -> Error {
                parser_error!(ResolutionFailed, "File not found with ID {}", id).into()
            })?;

        let data = file.file_data.0.clone();
        let Some(key) = &self.key else {
            return Ok(data);
        };

        let mut ciphertext = Vec::with_capacity(data.size() as usize);
        data.read().read_to_end(&mut ciphertext)?;
        Ok(FileBlob::from_bytes(key.decrypt_file_data(&ciphertext)?))
    }
}

#[cfg(test)]
mod tests {
    use super::{File, FileDataStore};
    use crate::onestore::desktop::encryption::test_data;
    use crate::onestore::desktop::file_node::shared::FileData;
    use crate::onestore::shared::file_blob::FileBlob;
    use crate::shared::guid::Guid;
    use bytes::Bytes;
    use std::io::Read;

    const FILE_ID: &str = "{01234567-89ab-cdef-0123-456789abcdef}";

    fn store_with_file(data: &[u8]) -> FileDataStore {
        FileDataStore {
            files: vec![File {
                id: Guid::from_str(FILE_ID).unwrap(),
                file_data: FileData(FileBlob::from_bytes(Bytes::copy_from_slice(data))),
            }],
            key: None,
        }
    }

    fn read(blob: FileBlob) -> Vec<u8> {
        let mut data = Vec::new();
        blob.read().read_to_end(&mut data).unwrap();
        data
    }

    #[test]
    fn finds_file_by_id() {
        let store = store_with_file(&[0x01, 0x02, 0x03]);

        let file = store.find_file(FILE_ID).unwrap();

        assert_eq!(read(file), [0x01, 0x02, 0x03]);
    }

    #[test]
    fn decrypts_file_of_password_protected_section() {
        let mut store = store_with_file(&test_data::encrypt_file_data(&[
            0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, // size
            0x01, 0x02, 0x03, // data
            0x00, 0x00, 0x00, 0x00, 0x00, // padding
        ]));
        store.key = Some(test_data::object_key());

        let file = store.find_file(FILE_ID).unwrap();

        assert_eq!(file.size(), 3);
        assert_eq!(read(file), [0x01, 0x02, 0x03]);
    }
}
