use crate::Reader;
use crate::errors::{ErrorKind, Result};
use crate::onestore::desktop::parse::Parse;
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use bytes::Bytes;
use roxmltree::{Document, Node};
use std::borrow::Cow;
use std::fmt;
use std::str::FromStr;

const ENCRYPTION_DATA_HEADER: u64 = 0xFB6B_A385_DAD1_A067;
const ENCRYPTION_DATA_FOOTER: u64 = 0x2649_294F_8E19_8B3C;

const NS_ENCRYPTION: &str = "http://schemas.microsoft.com/office/2006/encryption";
const NS_PASSWORD: &str = "http://schemas.microsoft.com/office/2006/keyEncryptor/password";

/// The encryption data an `ObjectDataEncryptionKeyV2FNDX` node points to.
///
/// [\[MS-ONESTORE\] 2.5.19] treats this structure as opaque. Files written by
/// OneNote use this layout:
///
/// | Field             | Size     | Value                                       |
/// |-------------------|----------|---------------------------------------------|
/// | header            | 8        | `0xFB6BA385DAD1A067`                        |
/// | unknown           | 4        | `3`                                         |
/// | cb                | 4        | size of the fields that follow, incl. footer |
/// | unknown           | 4        | `16`                                        |
/// | cbInfo            | 4        | size of `encryption_info`                   |
/// | encryption_info   | cbInfo   | ECMA-376 `EncryptionInfo`                   |
/// | footer            | 8        | `0x2649294F8E198B3C`                        |
///
/// [\[MS-ONESTORE\] 2.5.19]: https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-onestore/542f09eb-9db8-4b6a-86e5-2d9a930b41c0
#[derive(Clone)]
pub(crate) struct EncryptionData {
    /// The `EncryptionInfo` structure, see [\[MS-OFFCRYPTO\] 2.3.4.10].
    ///
    /// [\[MS-OFFCRYPTO\] 2.3.4.10]: https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-offcrypto/87020a34-e73f-4139-99bc-bbdf6cf6fa55
    pub(crate) encryption_info: Bytes,
}

impl fmt::Debug for EncryptionData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "EncryptionData {{ encryption_info: {} bytes }}",
            self.encryption_info.len()
        )
    }
}

impl Parse for EncryptionData {
    fn parse(reader: Reader) -> Result<Self> {
        let header = reader.get_u64()?;
        if header != ENCRYPTION_DATA_HEADER {
            return Err(
                onestore_parse_error!("Invalid encryption data header: {:#x}", header).into(),
            );
        }

        // The meaning of the next three fields is not known. They are not
        // needed to read the encryption info.
        reader.advance(12)?;

        let cb_info = reader.get_u32()? as usize;
        let encryption_info = reader.read(cb_info)?;

        let footer = reader.get_u64()?;
        if footer != ENCRYPTION_DATA_FOOTER {
            return Err(
                onestore_parse_error!("Invalid encryption data footer: {:#x}", footer).into(),
            );
        }

        Ok(Self { encryption_info })
    }
}

/// A hash algorithm used to derive keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HashAlgorithm {
    Sha256,
    Sha384,
    Sha512,
}

/// The parameters of an agile `EncryptionInfo` needed to unlock it with a
/// password.
///
/// See [\[MS-OFFCRYPTO\] 2.3.4.10].
///
/// [\[MS-OFFCRYPTO\] 2.3.4.10]: https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-offcrypto/87020a34-e73f-4139-99bc-bbdf6cf6fa55
#[derive(Debug, Clone)]
pub(crate) struct AgileEncryptionInfo {
    /// The parameters of the data key (`keyData`).
    pub(crate) key_data: KeyData,
    /// The password key encryptor (`p:encryptedKey`).
    pub(crate) password_key: PasswordKeyEncryptor,
}

/// The parameters of the data key of an agile `EncryptionInfo`.
///
/// See [\[MS-OFFCRYPTO\] 2.3.4.10].
///
/// [\[MS-OFFCRYPTO\] 2.3.4.10]: https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-offcrypto/87020a34-e73f-4139-99bc-bbdf6cf6fa55
#[derive(Debug, Clone)]
pub(crate) struct KeyData {
    /// The size of the data key, in bits.
    pub(crate) key_bits: usize,
    pub(crate) hash_algorithm: HashAlgorithm,
    pub(crate) salt: Vec<u8>,
}

/// The password key encryptor of an agile `EncryptionInfo`.
///
/// See [\[MS-OFFCRYPTO\] 2.3.4.10].
///
/// [\[MS-OFFCRYPTO\] 2.3.4.10]: https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-offcrypto/87020a34-e73f-4139-99bc-bbdf6cf6fa55
#[derive(Debug, Clone)]
pub(crate) struct PasswordKeyEncryptor {
    pub(crate) spin_count: u32,
    pub(crate) key_bits: usize,
    pub(crate) hash_algorithm: HashAlgorithm,
    pub(crate) salt: Vec<u8>,
    pub(crate) encrypted_verifier_hash_input: Vec<u8>,
    pub(crate) encrypted_verifier_hash_value: Vec<u8>,
    pub(crate) encrypted_key_value: Vec<u8>,
}

impl AgileEncryptionInfo {
    /// Parses an `EncryptionInfo` structure.
    ///
    /// `file` is used for [`ErrorKind::UnsupportedEncryption`] errors, returned
    /// for anything but AES-CBC agile encryption with a password.
    pub(crate) fn parse(data: &[u8], file: &str) -> Result<Self> {
        let unsupported = |reason: Cow<'static, str>| ErrorKind::UnsupportedEncryption {
            file: file.to_owned(),
            reason,
        };

        let reader = &mut crate::reader::Reader::new(data);
        let major = reader.get_u16()?;
        let minor = reader.get_u16()?;
        let _flags = reader.get_u32()?;
        if (major, minor) != (4, 4) {
            return Err(unsupported(
                format!("EncryptionInfo version {major}.{minor} is not agile encryption").into(),
            )
            .into());
        }

        let xml = reader.read(reader.remaining())?;
        let xml = std::str::from_utf8(&xml)
            .map_err(|_| onestore_parse_error!("EncryptionInfo XML is not valid UTF-8"))?;
        let document = Document::parse(xml)
            .map_err(|err| onestore_parse_error!("Invalid EncryptionInfo XML: {}", err))?;

        let key_data = document
            .descendants()
            .find(|node| node.has_tag_name((NS_ENCRYPTION, "keyData")))
            .ok_or_else(|| onestore_parse_error!("EncryptionInfo has no keyData element"))?;
        let encrypted_key = document
            .descendants()
            .find(|node| node.has_tag_name((NS_PASSWORD, "encryptedKey")))
            .ok_or_else(|| unsupported("the section has no password key encryptor".into()))?;

        for node in [key_data, encrypted_key] {
            let cipher = attribute(node, "cipherAlgorithm")?;
            let chaining = attribute(node, "cipherChaining")?;
            if (cipher, chaining) != ("AES", "ChainingModeCBC") {
                return Err(unsupported(format!("cipher {cipher} with {chaining}").into()).into());
            }

            let key_bits: usize = number(node, "keyBits")?;
            if ![128, 192, 256].contains(&key_bits) {
                return Err(unsupported(format!("AES key size of {key_bits} bits").into()).into());
            }
        }

        let hash_algorithm = |node: Node| -> Result<HashAlgorithm> {
            match attribute(node, "hashAlgorithm")? {
                "SHA256" => Ok(HashAlgorithm::Sha256),
                "SHA384" => Ok(HashAlgorithm::Sha384),
                "SHA512" => Ok(HashAlgorithm::Sha512),
                other => Err(unsupported(format!("hash algorithm {other}").into()).into()),
            }
        };

        Ok(Self {
            key_data: KeyData {
                key_bits: number(key_data, "keyBits")?,
                hash_algorithm: hash_algorithm(key_data)?,
                salt: base64(key_data, "saltValue")?,
            },
            password_key: PasswordKeyEncryptor {
                spin_count: number(encrypted_key, "spinCount")?,
                key_bits: number(encrypted_key, "keyBits")?,
                hash_algorithm: hash_algorithm(encrypted_key)?,
                salt: base64(encrypted_key, "saltValue")?,
                encrypted_verifier_hash_input: base64(encrypted_key, "encryptedVerifierHashInput")?,
                encrypted_verifier_hash_value: base64(encrypted_key, "encryptedVerifierHashValue")?,
                encrypted_key_value: base64(encrypted_key, "encryptedKeyValue")?,
            },
        })
    }
}

fn attribute<'a>(node: Node<'a, '_>, name: &str) -> Result<&'a str> {
    node.attribute(name).ok_or_else(|| {
        onestore_parse_error!(
            "EncryptionInfo element {} has no {} attribute",
            node.tag_name().name(),
            name
        )
        .into()
    })
}

fn number<T: FromStr>(node: Node, name: &str) -> Result<T> {
    attribute(node, name)?.parse().map_err(|_| {
        onestore_parse_error!("EncryptionInfo attribute {} is not a number", name).into()
    })
}

fn base64(node: Node, name: &str) -> Result<Vec<u8>> {
    BASE64.decode(attribute(node, name)?).map_err(|_| {
        onestore_parse_error!("EncryptionInfo attribute {} is not valid base64", name).into()
    })
}

#[cfg(test)]
mod tests {
    use super::{AgileEncryptionInfo, EncryptionData, HashAlgorithm};
    use crate::errors::ErrorKind;
    use crate::onestore::desktop::encryption::test_data;
    use crate::onestore::desktop::parse::Parse;
    use crate::reader::Reader;

    #[test]
    fn parses_encryption_data() {
        let data = [
            0x67, 0xa0, 0xd1, 0xda, 0x85, 0xa3, 0x6b, 0xfb, // header
            0x03, 0x00, 0x00, 0x00, // unknown
            0x13, 0x00, 0x00, 0x00, // cb
            0x10, 0x00, 0x00, 0x00, // unknown
            0x03, 0x00, 0x00, 0x00, // cbInfo
            0xaa, 0xbb, 0xcc, // encryption info
            0x3c, 0x8b, 0x19, 0x8e, 0x4f, 0x29, 0x49, 0x26, // footer
        ];

        let encryption_data = EncryptionData::parse(&mut Reader::new(&data)).unwrap();

        assert_eq!(encryption_data.encryption_info.as_ref(), [0xaa, 0xbb, 0xcc]);
    }

    #[test]
    fn rejects_encryption_data_with_invalid_footer() {
        let data = [
            0x67, 0xa0, 0xd1, 0xda, 0x85, 0xa3, 0x6b, 0xfb, // header
            0x03, 0x00, 0x00, 0x00, // unknown
            0x08, 0x00, 0x00, 0x00, // cb
            0x10, 0x00, 0x00, 0x00, // unknown
            0x00, 0x00, 0x00, 0x00, // cbInfo
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, // footer
        ];

        let err = EncryptionData::parse(&mut Reader::new(&data)).unwrap_err();

        assert!(err.to_string().contains("Invalid encryption data footer"));
    }

    #[test]
    fn parses_agile_encryption_info() {
        let info =
            AgileEncryptionInfo::parse(&test_data::encryption_info(), "Section.one").unwrap();

        let key_data = info.key_data;
        assert_eq!(key_data.key_bits, 256);
        assert_eq!(key_data.hash_algorithm, HashAlgorithm::Sha512);
        assert_eq!(key_data.salt, (0x00..0x10).collect::<Vec<u8>>());
        let key = info.password_key;
        assert_eq!(key.spin_count, test_data::SPIN_COUNT);
        assert_eq!(key.key_bits, 256);
        assert_eq!(key.hash_algorithm, HashAlgorithm::Sha512);
        assert_eq!(key.salt, (0x10..0x20).collect::<Vec<u8>>());
        assert_eq!(key.encrypted_verifier_hash_input.len(), 16);
        assert_eq!(key.encrypted_verifier_hash_value.len(), 64);
        assert_eq!(key.encrypted_key_value.len(), 32);
    }

    #[test]
    fn rejects_standard_encryption_info() {
        let data = [
            0x03, 0x00, // major version
            0x02, 0x00, // minor version
            0x24, 0x00, 0x00, 0x00, // flags
        ];

        let err = AgileEncryptionInfo::parse(&data, "Section.one").unwrap_err();

        assert!(matches!(
            err.kind(),
            ErrorKind::UnsupportedEncryption { file, .. } if file == "Section.one"
        ));
        assert!(err.to_string().contains("version 3.2"));
    }

    #[test]
    fn rejects_unsupported_hash_algorithm() {
        let xml = test_data::ENCRYPTION_INFO_XML.replace(
            r#"hashAlgorithm="SHA512" saltValue="EBES"#,
            r#"hashAlgorithm="SHA1" saltValue="EBES"#,
        );

        let err =
            AgileEncryptionInfo::parse(&test_data::encryption_info_with_xml(&xml), "Section.one")
                .unwrap_err();

        assert!(matches!(
            err.kind(),
            ErrorKind::UnsupportedEncryption { .. }
        ));
        assert!(err.to_string().contains("hash algorithm SHA1"));
    }

    #[test]
    fn rejects_encryption_info_without_password_key_encryptor() {
        let xml = test_data::ENCRYPTION_INFO_XML.replace("p:encryptedKey", "c:encryptedKey");

        let err =
            AgileEncryptionInfo::parse(&test_data::encryption_info_with_xml(&xml), "Section.one")
                .unwrap_err();

        assert!(matches!(
            err.kind(),
            ErrorKind::UnsupportedEncryption { .. }
        ));
        assert!(err.to_string().contains("no password key encryptor"));
    }
}
