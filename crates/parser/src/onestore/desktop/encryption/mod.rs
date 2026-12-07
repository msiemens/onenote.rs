//! Support for password-protected sections.
//!
//! A revision whose manifest declares `odcsDefault = 0x0002` stores its object
//! property sets encrypted. The key is described by an
//! `ObjectDataEncryptionKeyV2FNDX` node in the revision manifest, which points
//! to an ECMA-376 agile `EncryptionInfo`. A revision that depends on another
//! revision of the same object space may omit that node and use the key that
//! was declared before it.
//!
//! See [\[MS-ONESTORE\] 2.5.19] and [\[MS-OFFCRYPTO\] 2.3.4.10].
//!
//! [\[MS-ONESTORE\] 2.5.19]: https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-onestore/542f09eb-9db8-4b6a-86e5-2d9a930b41c0
//! [\[MS-OFFCRYPTO\] 2.3.4.10]: https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-offcrypto/87020a34-e73f-4139-99bc-bbdf6cf6fa55

pub(crate) mod encryption_data;
pub(crate) mod object_key;

use crate::encryption::{Password, PasswordProvider, PasswordRequest};
use crate::errors::{ErrorKind, Result};
use crate::onestore::desktop::file_node::FileNodeData;
use bytes::Bytes;
use encryption_data::{AgileEncryptionInfo, EncryptionData};
use object_key::ObjectKey;
use std::sync::Arc;

/// Encryption state while the file node lists of a section are parsed.
///
/// Updated from the nodes in file order (see [`EncryptionState::update`]),
/// so that object nodes can be decrypted when they are parsed.
#[derive(Default)]
pub(crate) struct EncryptionState {
    provider: Option<Arc<dyn PasswordProvider>>,
    file: String,

    /// The last password that unlocked a key.
    password: Option<Password>,
    /// Keys that were already unlocked, by `EncryptionInfo`. A section stores
    /// one copy of the same `EncryptionInfo` per revision, and deriving a key
    /// is deliberately slow.
    keys: Vec<(Bytes, ObjectKey)>,

    /// The key declared in the current revision manifest list.
    space_key: Option<ObjectKey>,
    /// Whether the current revision stores its objects encrypted.
    revision_encrypted: bool,
    /// Whether any revision of the file is encrypted.
    encrypted: bool,
}

impl EncryptionState {
    /// `file` is passed to the password provider and used in errors.
    pub(crate) fn new(provider: Option<Arc<dyn PasswordProvider>>, file: String) -> Self {
        Self {
            provider,
            file,
            ..Default::default()
        }
    }

    /// Whether any revision of the file stores its objects encrypted.
    pub(crate) fn is_encrypted(&self) -> bool {
        self.encrypted
    }

    /// The key for the property sets of the current revision, or `None` if
    /// they are not encrypted.
    pub(crate) fn revision_key(&self) -> Result<Option<&ObjectKey>> {
        if self.revision_encrypted {
            self.object_key().map(Some)
        } else {
            Ok(None)
        }
    }

    /// The key for objects that are marked as encrypted individually.
    pub(crate) fn object_key(&self) -> Result<&ObjectKey> {
        self.space_key.as_ref().ok_or_else(|| {
            onestore_parse_error!("Encrypted object without an encryption key").into()
        })
    }

    /// The key for the files in the file data store, or `None` if the section
    /// is not password-protected.
    ///
    /// The files are not tied to an object space, so the section must use one
    /// data key for all of them. OneNote stores the same `EncryptionInfo` in
    /// every object space.
    pub(crate) fn file_data_key(&self) -> Result<Option<ObjectKey>> {
        if !self.encrypted {
            return Ok(None);
        }

        let mut keys = self.keys.iter().map(|(_, key)| key);
        let key = keys
            .next()
            .ok_or_else(|| onestore_parse_error!("Encrypted section without an encryption key"))?;
        if keys.any(|other| other != key) {
            return Err(ErrorKind::UnsupportedEncryption {
                file: self.file.clone(),
                reason: "the section uses more than one data key".into(),
            }
            .into());
        }

        Ok(Some(key.clone()))
    }

    /// Updates the state after a file node was parsed.
    pub(crate) fn update(&mut self, node: &FileNodeData) -> Result<()> {
        match node {
            FileNodeData::RevisionManifestListStartFND(_) => {
                self.space_key = None;
            }
            FileNodeData::RevisionManifestStart4FND(_) => {
                // This node's odcsDefault "MUST be ignored".
                self.start_revision(0x0000)?;
            }
            FileNodeData::RevisionManifestStart6FND(start) => {
                self.start_revision(start.odcs_default)?;
            }
            FileNodeData::RevisionManifestStart7FND(start) => {
                self.start_revision(start.base.odcs_default)?;
            }
            FileNodeData::RevisionManifestEndFND => {
                self.revision_encrypted = false;
            }
            FileNodeData::ObjectDataEncryptionKeyV2FNDX(key) => {
                self.space_key = Some(self.unlock(&key.data)?);
            }
            _ => {}
        }

        Ok(())
    }

    fn start_revision(&mut self, odcs_default: u16) -> Result<()> {
        self.revision_encrypted = match odcs_default {
            0x0000 => false,
            0x0002 => true,
            other => {
                return Err(onestore_parse_error!("Invalid odcsDefault: {:#x}", other).into());
            }
        };
        self.encrypted |= self.revision_encrypted;

        Ok(())
    }

    fn unlock(&mut self, data: &EncryptionData) -> Result<ObjectKey> {
        if let Some((_, key)) = self
            .keys
            .iter()
            .find(|(info, _)| *info == data.encryption_info)
        {
            return Ok(key.clone());
        }

        let info = AgileEncryptionInfo::parse(&data.encryption_info, &self.file)?;
        let key = self.derive_key(&info)?;
        self.keys.push((data.encryption_info.clone(), key.clone()));

        Ok(key)
    }

    fn derive_key(&mut self, info: &AgileEncryptionInfo) -> Result<ObjectKey> {
        if let Some(password) = &self.password {
            if let Some(key) = ObjectKey::derive(info, password)? {
                return Ok(key);
            }
        }

        let mut attempt = 0;
        loop {
            let request = PasswordRequest {
                file: &self.file,
                attempt,
            };
            let Some(password) = self.provider.as_ref().and_then(|p| p.password(&request)) else {
                let file = self.file.clone();
                return Err(if attempt == 0 {
                    ErrorKind::PasswordRequired { file }
                } else {
                    ErrorKind::IncorrectPassword { file }
                }
                .into());
            };

            if let Some(key) = ObjectKey::derive(info, &password)? {
                self.password = Some(password);
                return Ok(key);
            }
            attempt = attempt.saturating_add(1);
        }
    }
}

/// A synthetic password-protected key and helpers to encrypt objects with it.
///
/// `ENCRYPTION_INFO_XML` was generated with an independent implementation of
/// the agile password key encryptor (Python `cryptography`), with the salt
/// `0x10..0x20`, the data key `0x20..0x40`, the verifier `0x40..0x50` and the
/// `keyData` salt `0x00..0x10`.
/// It uses a low spin count to keep the tests fast; OneNote uses 100000.
#[cfg(test)]
pub(crate) mod test_data {
    use super::EncryptionState;
    use super::encryption_data::{AgileEncryptionInfo, EncryptionData};
    use super::object_key::ObjectKey;
    use crate::encryption::{FixedPassword, Password};
    use crate::onestore::desktop::file_node::FileNodeData;
    use crate::onestore::desktop::file_node::revision_manifest::RevisionManifestStart6FND;
    use crate::onestore::desktop::file_node::shared::ObjectDataEncryptionKeyV2FNDX;
    use crate::onestore::desktop::parse::Parse;
    use crate::reader::Reader;
    use bytes::Bytes;
    use cbc::cipher::block_padding::NoPadding;
    use cbc::cipher::{BlockModeEncrypt, KeyIvInit};
    use std::sync::Arc;

    pub(crate) const PASSWORD: &str = "Password1";
    pub(crate) const SPIN_COUNT: u32 = 1000;
    pub(crate) const DATA_KEY: [u8; 32] = [
        0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x28, 0x29, 0x2a, 0x2b, 0x2c, 0x2d, 0x2e,
        0x2f, 0x30, 0x31, 0x32, 0x33, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x3b, 0x3c, 0x3d,
        0x3e, 0x3f,
    ];
    /// The IV of file data: SHA-512 of the `keyData` salt and `u32 0`,
    /// truncated to 16 bytes.
    pub(crate) const FILE_DATA_IV: [u8; 16] = [
        0x49, 0x07, 0x03, 0x8c, 0x06, 0x36, 0x34, 0x97, 0xbc, 0xd6, 0x3d, 0xc3, 0x97, 0x14, 0x43,
        0x76,
    ];

    pub(crate) const ENCRYPTION_INFO_XML: &str = concat!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
        "\r\n",
        r#"<encryption xmlns="http://schemas.microsoft.com/office/2006/encryption" xmlns:p="http://schemas.microsoft.com/office/2006/keyEncryptor/password" xmlns:c="http://schemas.microsoft.com/office/2006/keyEncryptor/certificate">"#,
        r#"<keyData saltSize="16" blockSize="16" keyBits="256" hashSize="64" cipherAlgorithm="AES" cipherChaining="ChainingModeCBC" hashAlgorithm="SHA512" saltValue="AAECAwQFBgcICQoLDA0ODw=="/>"#,
        r#"<keyEncryptors><keyEncryptor uri="http://schemas.microsoft.com/office/2006/keyEncryptor/password">"#,
        r#"<p:encryptedKey spinCount="1000" saltSize="16" blockSize="16" keyBits="256" hashSize="64" cipherAlgorithm="AES" cipherChaining="ChainingModeCBC" hashAlgorithm="SHA512" saltValue="EBESExQVFhcYGRobHB0eHw==" "#,
        r#"encryptedVerifierHashInput="dnX36BC+M2A6SP5NGtGryQ==" "#,
        r#"encryptedVerifierHashValue="dCNlmuvTQ8ePyJ19uiwph09pxfVX7DlZDOkBKa2krQuj80yiZd+NJIxAYa+Tle1AKQGltHu3+TY+E3zsPP0bNw==" "#,
        r#"encryptedKeyValue="D1rrgy+a3ygrsZeUD7s/6+8HVW3W+Z6zoswOGEOrPq4="/>"#,
        r#"</keyEncryptor></keyEncryptors></encryption>"#,
    );

    /// A property set with one property that has no data.
    pub(crate) const PROPERTY_SET: [u8; 6] = [
        0x01, 0x00, // property count
        0x01, 0x00, 0x00, 0x04, // property ID: type NoData
    ];

    /// An agile `EncryptionInfo` structure with the given XML.
    pub(crate) fn encryption_info_with_xml(xml: &str) -> Vec<u8> {
        let mut data = vec![
            0x04, 0x00, // major version
            0x04, 0x00, // minor version
            0x40, 0x00, 0x00, 0x00, // flags
        ];
        data.extend_from_slice(xml.as_bytes());
        data
    }

    pub(crate) fn encryption_info() -> Vec<u8> {
        encryption_info_with_xml(ENCRYPTION_INFO_XML)
    }

    pub(crate) fn encryption_data() -> EncryptionData {
        EncryptionData {
            encryption_info: Bytes::from(encryption_info()),
        }
    }

    pub(crate) fn object_key() -> ObjectKey {
        let info = AgileEncryptionInfo::parse(&encryption_info(), "Section.one").unwrap();
        ObjectKey::new(&DATA_KEY, &info.key_data)
    }

    pub(crate) fn revision_start(odcs_default: u16) -> FileNodeData {
        let mut data = [0; 46];
        data[40] = 1; // RevisionRole: default content
        data[44..46].copy_from_slice(&odcs_default.to_le_bytes());
        FileNodeData::RevisionManifestStart6FND(
            RevisionManifestStart6FND::parse(&mut Reader::new(&data)).unwrap(),
        )
    }

    pub(crate) fn encryption_key() -> FileNodeData {
        FileNodeData::ObjectDataEncryptionKeyV2FNDX(ObjectDataEncryptionKeyV2FNDX {
            data: encryption_data(),
        })
    }

    /// The state inside an encrypted revision that declares the test key.
    pub(crate) fn encrypted_revision() -> EncryptionState {
        let mut state = EncryptionState::new(
            Some(Arc::new(FixedPassword(Password::new(PASSWORD)))),
            "Section.one".to_owned(),
        );
        state.update(&revision_start(0x0002)).unwrap();
        state.update(&encryption_key()).unwrap();
        state
    }

    /// An encrypted object: the plaintext `streams`, `u32 cbCipher` and
    /// `plaintext` encrypted with [`DATA_KEY`].
    pub(crate) fn encrypt_object(streams: &[u8], plaintext: &[u8]) -> Vec<u8> {
        let ciphertext = encrypt(&[0; 16], plaintext);

        let mut object = streams.to_vec();
        object.extend_from_slice(&(ciphertext.len() as u32).to_le_bytes());
        object.extend_from_slice(&ciphertext);
        object
    }

    /// File data: `plaintext` encrypted with [`DATA_KEY`] and [`FILE_DATA_IV`].
    pub(crate) fn encrypt_file_data(plaintext: &[u8]) -> Vec<u8> {
        encrypt(&FILE_DATA_IV, plaintext)
    }

    fn encrypt(iv: &[u8], plaintext: &[u8]) -> Vec<u8> {
        let mut ciphertext = plaintext.to_vec();
        cbc::Encryptor::<aes::Aes256>::new_from_slices(&DATA_KEY, iv)
            .unwrap()
            .encrypt_padded::<NoPadding>(&mut ciphertext, plaintext.len())
            .unwrap();
        ciphertext
    }

    /// An encrypted object with the given plaintext `streams` and property set,
    /// laid out the way OneNote encrypts objects.
    pub(crate) fn encrypted_object(streams: &[u8], property_set: &[u8]) -> Vec<u8> {
        let cb_pad = (16 - (18 + property_set.len()) % 16) % 16;

        let mut plaintext = vec![0x5a; 16]; // confounder
        plaintext.extend_from_slice(&(cb_pad as u16).to_le_bytes());
        plaintext.extend_from_slice(property_set);
        plaintext.resize(plaintext.len() + cb_pad, 0xcc);

        encrypt_object(streams, &plaintext)
    }
}

#[cfg(test)]
mod tests {
    use super::EncryptionState;
    use super::encryption_data::AgileEncryptionInfo;
    use super::object_key::ObjectKey;
    use super::test_data::{self, encryption_key, revision_start};
    use crate::encryption::{FixedPassword, Password, PasswordRequest};
    use crate::errors::ErrorKind;
    use crate::onestore::desktop::file_node::FileNodeData;
    use crate::onestore::desktop::file_node::revision_manifest::RevisionManifestListStartFND;
    use crate::onestore::desktop::parse::Parse;
    use crate::reader::Reader;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::{Arc, Mutex};

    fn revision_manifest_list_start() -> FileNodeData {
        FileNodeData::RevisionManifestListStartFND(
            RevisionManifestListStartFND::parse(&mut Reader::new(&[0; 24])).unwrap(),
        )
    }

    fn state_with_password(password: &str) -> EncryptionState {
        EncryptionState::new(
            Some(Arc::new(FixedPassword(Password::new(password)))),
            "Section.one".to_owned(),
        )
    }

    #[test]
    fn unencrypted_revision_has_no_key() {
        let mut state = EncryptionState::default();

        state.update(&revision_start(0x0000)).unwrap();

        assert!(state.revision_key().unwrap().is_none());
        assert!(!state.is_encrypted());
    }

    #[test]
    fn encrypted_revision_uses_declared_key() {
        let state = test_data::encrypted_revision();

        assert!(state.revision_key().unwrap().is_some());
        assert!(state.is_encrypted());
    }

    #[test]
    fn unencrypted_section_has_no_file_data_key() {
        let mut state = EncryptionState::default();

        state.update(&revision_start(0x0000)).unwrap();

        assert!(state.file_data_key().unwrap().is_none());
    }

    #[test]
    fn encrypted_section_uses_its_key_for_file_data() {
        let state = test_data::encrypted_revision();

        let key = state.file_data_key().unwrap();

        assert_eq!(key, Some(test_data::object_key()));
    }

    #[test]
    fn rejects_file_data_in_section_with_several_keys() {
        let mut state = test_data::encrypted_revision();
        let info =
            AgileEncryptionInfo::parse(&test_data::encryption_info(), "Section.one").unwrap();
        state.keys.push((
            bytes::Bytes::from_static(b"other encryption info"),
            ObjectKey::new(&[0; 32], &info.key_data),
        ));

        let err = state.file_data_key().unwrap_err();

        assert!(matches!(
            err.kind(),
            ErrorKind::UnsupportedEncryption { .. }
        ));
    }

    #[test]
    fn dependent_revision_uses_key_of_its_object_space() {
        let mut state = state_with_password(test_data::PASSWORD);
        state.update(&revision_manifest_list_start()).unwrap();
        state.update(&revision_start(0x0002)).unwrap();
        state.update(&encryption_key()).unwrap();
        state.update(&FileNodeData::RevisionManifestEndFND).unwrap();

        state.update(&revision_start(0x0002)).unwrap();

        assert!(state.revision_key().unwrap().is_some());
    }

    #[test]
    fn key_does_not_carry_over_to_another_object_space() {
        let mut state = state_with_password(test_data::PASSWORD);
        state.update(&revision_start(0x0002)).unwrap();
        state.update(&encryption_key()).unwrap();
        state.update(&FileNodeData::RevisionManifestEndFND).unwrap();

        state.update(&revision_manifest_list_start()).unwrap();
        state.update(&revision_start(0x0002)).unwrap();

        let err = state.revision_key().unwrap_err();
        assert!(err.to_string().contains("without an encryption key"));
    }

    #[test]
    fn rejects_invalid_odcs_default() {
        let mut state = EncryptionState::default();

        let err = state.update(&revision_start(0x0001)).unwrap_err();

        assert!(err.to_string().contains("Invalid odcsDefault"));
    }

    #[test]
    fn requires_password_without_provider() {
        let mut state = EncryptionState::new(None, "Section.one".to_owned());
        state.update(&revision_start(0x0002)).unwrap();

        let err = state.update(&encryption_key()).unwrap_err();

        assert!(matches!(
            err.kind(),
            ErrorKind::PasswordRequired { file } if file == "Section.one"
        ));
    }

    #[test]
    fn reports_incorrect_password_when_provider_gives_up() {
        let mut state = state_with_password("wrong");
        state.update(&revision_start(0x0002)).unwrap();

        let err = state.update(&encryption_key()).unwrap_err();

        assert!(matches!(
            err.kind(),
            ErrorKind::IncorrectPassword { file } if file == "Section.one"
        ));
    }

    #[test]
    fn asks_again_after_incorrect_password() {
        let requests = Arc::new(Mutex::new(Vec::new()));
        let provider = {
            let requests = requests.clone();
            move |request: &PasswordRequest<'_>| {
                requests
                    .lock()
                    .unwrap()
                    .push((request.file.to_owned(), request.attempt));
                Some(Password::new(match request.attempt {
                    0 => "wrong",
                    _ => test_data::PASSWORD,
                }))
            }
        };
        let mut state = EncryptionState::new(Some(Arc::new(provider)), "Section.one".to_owned());
        state.update(&revision_start(0x0002)).unwrap();

        state.update(&encryption_key()).unwrap();

        assert_eq!(
            *requests.lock().unwrap(),
            [("Section.one".to_owned(), 0), ("Section.one".to_owned(), 1)]
        );
    }

    #[test]
    fn asks_for_password_once_per_section() {
        let calls = Arc::new(AtomicU32::new(0));
        let provider = {
            let calls = calls.clone();
            move |_: &PasswordRequest<'_>| {
                calls.fetch_add(1, Ordering::SeqCst);
                Some(Password::new(test_data::PASSWORD))
            }
        };
        let mut state = EncryptionState::new(Some(Arc::new(provider)), "Section.one".to_owned());

        for _ in 0..3 {
            state.update(&revision_manifest_list_start()).unwrap();
            state.update(&revision_start(0x0002)).unwrap();
            state.update(&encryption_key()).unwrap();
            state.update(&FileNodeData::RevisionManifestEndFND).unwrap();
        }

        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }
}
