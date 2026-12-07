use crate::encryption::Password;
use crate::errors::Result;
use crate::onestore::desktop::encryption::encryption_data::{
    AgileEncryptionInfo, HashAlgorithm, KeyData,
};
use crate::onestore::shared::object_prop_set::ObjectPropSet;
use crate::reader::Reader;
use bytes::Bytes;
use cbc::cipher::block_padding::NoPadding;
use cbc::cipher::{BlockCipherDecrypt, BlockModeDecrypt, KeyInit, KeyIvInit};
use sha2::Digest;
use std::fmt;
use zeroize::Zeroizing;

/// Block keys of the agile password key encryptor, see [\[MS-OFFCRYPTO\] 2.3.4.13].
///
/// [\[MS-OFFCRYPTO\] 2.3.4.13]: https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-offcrypto/a57cb947-554f-4e5e-b150-3f2978225e92
const BLOCK_KEY_VERIFIER_HASH_INPUT: [u8; 8] = [0xfe, 0xa7, 0xd2, 0x76, 0x3b, 0x4b, 0x9e, 0x79];
const BLOCK_KEY_VERIFIER_HASH_VALUE: [u8; 8] = [0xd7, 0xaa, 0x0f, 0x6d, 0x30, 0x61, 0x34, 0x4e];
const BLOCK_KEY_ENCRYPTED_KEY_VALUE: [u8; 8] = [0x14, 0x6e, 0x0b, 0xe7, 0xab, 0xac, 0xd0, 0xd6];

const AES_BLOCK_SIZE: usize = 16;

/// The data key that decrypts the objects and files of a password-protected
/// section.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct ObjectKey {
    key: Zeroizing<Vec<u8>>,
    /// The IV of file data, see [`ObjectKey::decrypt_file_data`].
    file_data_iv: Vec<u8>,
}

impl fmt::Debug for ObjectKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ObjectKey(..)")
    }
}

impl ObjectKey {
    /// Unlocks the data key of `info` with `password`.
    ///
    /// Returns `None` if the password is incorrect. Follows the agile password
    /// key encryptor, see [\[MS-OFFCRYPTO\] 2.3.4.11] and [\[MS-OFFCRYPTO\] 2.3.4.13].
    ///
    /// [\[MS-OFFCRYPTO\] 2.3.4.11]: https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-offcrypto/b7d8bd9f-3a4e-4f8f-8bd0-ba7ff3ae0ffe
    /// [\[MS-OFFCRYPTO\] 2.3.4.13]: https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-offcrypto/a57cb947-554f-4e5e-b150-3f2978225e92
    pub(crate) fn derive(info: &AgileEncryptionInfo, password: &Password) -> Result<Option<Self>> {
        let encryptor = &info.password_key;
        let hash = encryptor.hash_algorithm;

        let password = Zeroizing::new(
            password
                .as_str()
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<u8>>(),
        );
        let mut base = Zeroizing::new(hash.digest(&[&encryptor.salt, &password]));
        for iterator in 0..encryptor.spin_count {
            base = Zeroizing::new(hash.digest(&[&iterator.to_le_bytes(), &base]));
        }

        let iv = fit(&encryptor.salt, AES_BLOCK_SIZE);
        let decrypt = |block_key: &[u8], ciphertext: &[u8]| {
            let key = Zeroizing::new(fit(
                &hash.digest(&[&base, block_key]),
                encryptor.key_bits / 8,
            ));
            aes_cbc_decrypt(&key, &iv, ciphertext).map(Zeroizing::new)
        };

        let verifier_hash_input = decrypt(
            &BLOCK_KEY_VERIFIER_HASH_INPUT,
            &encryptor.encrypted_verifier_hash_input,
        )?;
        let verifier_hash_value = decrypt(
            &BLOCK_KEY_VERIFIER_HASH_VALUE,
            &encryptor.encrypted_verifier_hash_value,
        )?;
        let verifier_hash_input = verifier_hash_input
            .get(..encryptor.salt.len())
            .ok_or_else(|| onestore_parse_error!("Encrypted verifier hash input is too short"))?;
        let expected_hash = hash.digest(&[verifier_hash_input]);
        if verifier_hash_value.get(..expected_hash.len()) != Some(&expected_hash[..]) {
            return Ok(None);
        }

        let key = decrypt(
            &BLOCK_KEY_ENCRYPTED_KEY_VALUE,
            &encryptor.encrypted_key_value,
        )?;
        let key = key
            .get(..info.key_data.key_bits / 8)
            .ok_or_else(|| onestore_parse_error!("Encrypted key value is too short"))?;

        Ok(Some(Self {
            key: Zeroizing::new(key.to_vec()),
            file_data_iv: file_data_iv(&info.key_data),
        }))
    }

    /// Decrypts an encrypted object property set.
    ///
    /// The object ID streams of an encrypted object are stored in plaintext,
    /// followed by `u32 cbCipher` and the encrypted property set. The
    /// ciphertext decrypts to a 16-byte random confounder, `u16 cbPad`, the
    /// property set and `cbPad` filler bytes. The object may be followed by
    /// padding to an 8-byte boundary.
    ///
    /// Returns the object with the property set in plaintext, in the layout of
    /// an unencrypted object (see [`ObjectPropSet::parse`]).
    pub(crate) fn decrypt_object(&self, object: Bytes) -> Result<Bytes> {
        let reader = &mut Reader::from_bytes(object.clone());
        ObjectPropSet::parse_streams(reader)?;
        // The reader never has more data left than the object it reads.
        let streams_len = object.len().saturating_sub(reader.remaining());

        let cb_cipher = reader.get_u32()? as usize;
        let ciphertext = reader.read(cb_cipher)?;

        // The IV only affects the first block, which holds the random confounder.
        let plaintext = aes_cbc_decrypt(&self.key, &[0; AES_BLOCK_SIZE], &ciphertext)?;
        let cb_pad = plaintext
            .get(16..18)
            .and_then(|pad| pad.try_into().ok())
            .map(|pad| u16::from_le_bytes(pad) as usize)
            .ok_or_else(|| onestore_parse_error!("Encrypted object is too short"))?;
        let property_set = plaintext
            .len()
            .checked_sub(cb_pad)
            .and_then(|end| plaintext.get(18..end))
            .ok_or_else(|| onestore_parse_error!("Encrypted object padding is too long"))?;

        let streams = object
            .get(..streams_len)
            .ok_or_else(|| onestore_parse_error!("Encrypted object is too short"))?;
        let mut decrypted = Vec::with_capacity(streams_len.saturating_add(property_set.len()));
        decrypted.extend_from_slice(streams);
        decrypted.extend_from_slice(property_set);
        Ok(Bytes::from(decrypted))
    }

    /// Decrypts a file from the file data store, such as an image or an
    /// attachment.
    ///
    /// The file data is encrypted as one AES-CBC chain. The IV is derived from
    /// the `keyData` salt like the IV of the first segment of an agile
    /// `EncryptedPackage` (see \[MS-OFFCRYPTO\] 2.3.4.15), but unlike there,
    /// the data is not split into segments. The plaintext is the `u64` size of
    /// the file, the file and padding.
    pub(crate) fn decrypt_file_data(&self, data: &[u8]) -> Result<Bytes> {
        let mut plaintext = aes_cbc_decrypt(&self.key, &self.file_data_iv, data)?;
        let size = plaintext
            .get(..8)
            .and_then(|size| size.try_into().ok())
            .map(u64::from_le_bytes)
            .ok_or_else(|| onestore_parse_error!("Encrypted file data is too short"))?;
        let end = usize::try_from(size)
            .ok()
            .and_then(|size| size.checked_add(8))
            .filter(|&end| end <= plaintext.len())
            .ok_or_else(|| {
                onestore_parse_error!(
                    "Encrypted file data of {} bytes declares a size of {} bytes",
                    data.len(),
                    size
                )
            })?;

        plaintext.truncate(end);
        Ok(Bytes::from(plaintext).slice(8..))
    }
}

#[cfg(test)]
impl ObjectKey {
    pub(crate) fn new(key: &[u8], key_data: &KeyData) -> Self {
        Self {
            key: Zeroizing::new(key.to_vec()),
            file_data_iv: file_data_iv(key_data),
        }
    }
}

/// The IV of the first segment of an agile `EncryptedPackage`: the hash of the
/// `keyData` salt and the segment number `0`, fitted to the block size.
fn file_data_iv(key_data: &KeyData) -> Vec<u8> {
    let hash = key_data
        .hash_algorithm
        .digest(&[&key_data.salt, &0u32.to_le_bytes()]);
    fit(&hash, AES_BLOCK_SIZE)
}

impl HashAlgorithm {
    fn digest(self, parts: &[&[u8]]) -> Vec<u8> {
        match self {
            HashAlgorithm::Sha256 => digest::<sha2::Sha256>(parts),
            HashAlgorithm::Sha384 => digest::<sha2::Sha384>(parts),
            HashAlgorithm::Sha512 => digest::<sha2::Sha512>(parts),
        }
    }
}

fn digest<D: Digest>(parts: &[&[u8]]) -> Vec<u8> {
    let mut hasher = D::new();
    for part in parts {
        hasher.update(part);
    }
    hasher.finalize().to_vec()
}

/// Truncates `data` to `len` bytes, or pads it with `0x36` bytes.
fn fit(data: &[u8], len: usize) -> Vec<u8> {
    let mut result: Vec<u8> = data.iter().take(len).copied().collect();
    result.resize(len, 0x36);
    result
}

fn aes_cbc_decrypt(key: &[u8], iv: &[u8], ciphertext: &[u8]) -> Result<Vec<u8>> {
    let mut buffer = ciphertext.to_vec();
    let decrypted = match key.len() {
        16 => cbc_decrypt::<aes::Aes128>(key, iv, &mut buffer),
        24 => cbc_decrypt::<aes::Aes192>(key, iv, &mut buffer),
        32 => cbc_decrypt::<aes::Aes256>(key, iv, &mut buffer),
        other => {
            return Err(onestore_parse_error!("Invalid AES key length: {}", other).into());
        }
    };

    if decrypted {
        Ok(buffer)
    } else {
        Err(onestore_parse_error!(
            "Encrypted data of {} bytes is not a multiple of the AES block size",
            ciphertext.len()
        )
        .into())
    }
}

fn cbc_decrypt<C: BlockCipherDecrypt + KeyInit>(key: &[u8], iv: &[u8], buffer: &mut [u8]) -> bool {
    cbc::Decryptor::<C>::new_from_slices(key, iv)
        .is_ok_and(|decryptor| decryptor.decrypt_padded::<NoPadding>(buffer).is_ok())
}

#[cfg(test)]
mod tests {
    use super::ObjectKey;
    use crate::encryption::Password;
    use crate::onestore::desktop::encryption::encryption_data::AgileEncryptionInfo;
    use crate::onestore::desktop::encryption::test_data;
    use crate::onestore::shared::object_prop_set::ObjectPropSet;
    use crate::reader::Reader;
    use bytes::Bytes;

    fn encryption_info() -> AgileEncryptionInfo {
        AgileEncryptionInfo::parse(&test_data::encryption_info(), "Section.one").unwrap()
    }

    #[test]
    fn derives_data_key_from_password() {
        let key = ObjectKey::derive(&encryption_info(), &Password::new(test_data::PASSWORD))
            .unwrap()
            .expect("password should be accepted");

        assert_eq!(key.key.as_slice(), test_data::DATA_KEY);
        assert_eq!(key.file_data_iv, test_data::FILE_DATA_IV);
    }

    #[test]
    fn rejects_incorrect_password() {
        let key = ObjectKey::derive(&encryption_info(), &Password::new("password1")).unwrap();

        assert!(key.is_none());
    }

    #[test]
    fn decrypts_object_property_set() {
        let key = test_data::object_key();
        let object = test_data::encrypted_object(
            &[
                0x01, 0x00, 0x00, 0x80, // OID stream header: 1 ID, no OSID stream
                0x05, 0x00, 0x00, 0x00, // OID
            ],
            &test_data::PROPERTY_SET,
        );

        let decrypted = key.decrypt_object(Bytes::from(object)).unwrap();

        assert_eq!(
            decrypted.as_ref(),
            [
                0x01, 0x00, 0x00, 0x80, // OID stream header
                0x05, 0x00, 0x00, 0x00, // OID
                0x01, 0x00, // property count
                0x01, 0x00, 0x00, 0x04, // property ID: type NoData
            ]
        );
        let props = ObjectPropSet::parse(&mut Reader::from_bytes(decrypted)).unwrap();
        assert_eq!(props.object_ids().len(), 1);
    }

    #[test]
    fn ignores_padding_after_encrypted_object() {
        let key = test_data::object_key();
        let mut object = test_data::encrypted_object(
            &[0x00, 0x00, 0x00, 0x80], // OID stream header: no IDs, no OSID stream
            &test_data::PROPERTY_SET,
        );
        object.extend_from_slice(&[0, 0, 0, 0]);

        let decrypted = key.decrypt_object(Bytes::from(object)).unwrap();

        assert_eq!(&decrypted[4..], test_data::PROPERTY_SET);
    }

    #[test]
    fn rejects_ciphertext_that_is_not_block_aligned() {
        let key = test_data::object_key();
        let object = [
            0x00, 0x00, 0x00, 0x80, // OID stream header: no IDs, no OSID stream
            0x03, 0x00, 0x00, 0x00, // cbCipher
            0x01, 0x02, 0x03, // ciphertext
        ];

        let err = key
            .decrypt_object(Bytes::copy_from_slice(&object))
            .unwrap_err();

        assert!(
            err.to_string()
                .contains("not a multiple of the AES block size")
        );
    }

    #[test]
    fn rejects_padding_longer_than_the_object() {
        let key = test_data::object_key();
        let mut plaintext = vec![0x5a; 16]; // confounder
        plaintext.extend_from_slice(&[0xff, 0xff]); // cbPad
        plaintext.resize(32, 0);
        let object = test_data::encrypt_object(
            &[0x00, 0x00, 0x00, 0x80], // OID stream header: no IDs, no OSID stream
            &plaintext,
        );

        let err = key.decrypt_object(Bytes::from(object)).unwrap_err();

        assert!(err.to_string().contains("padding is too long"));
    }

    #[test]
    fn decrypts_file_data() {
        let key = test_data::object_key();
        let data = [
            0xb7, 0xac, 0xfe, 0x51, 0xf9, 0x4b, 0x37, 0x18, // ciphertext
            0x47, 0x6e, 0xc3, 0xd6, 0x2d, 0x4e, 0x83, 0xcc, //
            0xa4, 0xd7, 0x28, 0xd6, 0x20, 0x46, 0xb9, 0x2d, //
            0x4f, 0x0b, 0x4b, 0x7f, 0x6e, 0x15, 0x4e, 0x6b, //
        ];

        let file = key.decrypt_file_data(&data).unwrap();

        assert_eq!(file.as_ref(), b"Sample attachment");
    }

    #[test]
    fn decrypts_empty_file_data() {
        let key = test_data::object_key();
        let data = test_data::encrypt_file_data(&[
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, // size
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, // padding
        ]);

        let file = key.decrypt_file_data(&data).unwrap();

        assert!(file.is_empty());
    }

    #[test]
    fn rejects_file_data_size_larger_than_the_data() {
        let key = test_data::object_key();
        let data = test_data::encrypt_file_data(&[
            0x09, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, // size
            0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, // data
        ]);

        let err = key.decrypt_file_data(&data).unwrap_err();

        assert!(err.to_string().contains("declares a size of 9 bytes"));
    }
}
