use crate::Reader;
use crate::errors::Result;
use crate::onestore::desktop::parse::Parse;
use crate::onestore::shared::compact_id::CompactId;
use crate::onestore::shared::jcid::JcId;

/// See [\[MS-ONESTORE\] 2.16.15](https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-onestore/b04f1a51-6e1b-496d-8921-da27d7fb8a3f)
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub(crate) struct ObjectDeclarationWithRefCountBody {
    pub(crate) oid: CompactId,
    /// The index of the JcId field. Documented as "MUST be 0x01"
    jci: u32,
    /// `0x2` if the object's property set is encrypted, otherwise `0x0`.
    odcs: u32,
}

impl ObjectDeclarationWithRefCountBody {
    pub(crate) fn is_encrypted(&self) -> bool {
        self.odcs == 0x2
    }

    pub(crate) fn id(&self, has_prop_set: bool) -> JcId {
        if has_prop_set {
            // Set "IsPropertySet" (bit 18) to 1. See [MS-ONESTORE 2.6.14].
            JcId(self.jci | 0x20000)
        } else {
            JcId(self.jci)
        }
    }
}

impl Parse for ObjectDeclarationWithRefCountBody {
    fn parse(reader: Reader) -> Result<Self> {
        let oid = CompactId::parse(reader)?;
        let data = reader.get_u32()?;
        let jci = data & 0x3FF; // First 10 bits

        // Per the documentation, "MUST be 0x01".
        if jci != 0x1 {
            return Err(onestore_parse_error!("Non-zero jci field. Was {}", jci).into());
        }

        let odcs = (data >> 10) & 0xF; // Next 4 bits
        if odcs != 0x0 && odcs != 0x2 {
            return Err(onestore_parse_error!("Invalid 'odcs' value: {:#0x}", odcs).into());
        }

        // The next two bytes are reserved
        reader.advance(2)?;

        Ok(Self { oid, jci, odcs })
    }
}

#[cfg(test)]
mod tests {
    use super::ObjectDeclarationWithRefCountBody;
    use crate::onestore::desktop::parse::Parse;
    use crate::reader::Reader;

    fn body(odcs: u32) -> [u8; 10] {
        let data: u32 = 0x1 | (odcs << 10); // jci: 0x1
        let mut bytes = [0; 10];
        bytes[0..4].copy_from_slice(&[0x01, 0x00, 0x00, 0x00]); // oid
        bytes[4..8].copy_from_slice(&data.to_le_bytes());
        bytes
    }

    #[test]
    fn accepts_encrypted_object() {
        let body = ObjectDeclarationWithRefCountBody::parse(&mut Reader::new(&body(0x2))).unwrap();

        assert!(body.is_encrypted());
    }

    #[test]
    fn rejects_invalid_odcs() {
        let err =
            ObjectDeclarationWithRefCountBody::parse(&mut Reader::new(&body(0x1))).unwrap_err();

        assert!(err.to_string().contains("Invalid 'odcs' value: 0x1"));
    }
}
