//! The fixed data-space map and transform records defined by MS-OFFCRYPTO 2.3.4.
use crate::{Error, INFO, PACKAGE};
use skaf_docs_compound::{self as compound, Version};
use std::sync::OnceLock;

impl From<compound::Error> for Error {
    fn from(value: compound::Error) -> Self {
        match value {
            compound::Error::LimitExceeded(s) => Self::TooLarge(s),
            cause => Self::Malformed(cause.to_string()),
        }
    }
}

#[derive(Default)]
struct Record(Vec<u8>);
impl Record {
    fn words(&mut self, values: &[u32]) {
        self.0.extend(values.iter().flat_map(|v| v.to_le_bytes()));
    }
    fn name(&mut self, text: &str) {
        let units = text.encode_utf16();
        self.words(&[(units.clone().count() * 2) as u32]);
        self.0.extend(units.flat_map(u16::to_le_bytes));
        self.0.resize(self.0.len().next_multiple_of(4), 0);
    }
    fn length(&mut self, start: usize) {
        let n = (self.0.len() - start) as u32;
        self.0[start..start + 4].copy_from_slice(&n.to_le_bytes());
    }
}

fn data_spaces() -> [Record; 4] {
    let mut records = Default::default();
    let [version, map, definition, primary]: &mut [Record; 4] = &mut records;
    version.name("Microsoft.Container.DataSpaces");
    version.words(&[1; 3]);
    map.words(&[8, 1, 0, 1, 0]);
    map.name(PACKAGE);
    map.name("StrongEncryptionDataSpace");
    map.length(8);
    definition.words(&[8, 1]);
    definition.name("StrongEncryptionTransform");
    primary.words(&[0, 1]);
    primary.name("{FF9A3F03-56EF-4613-BDD5-5A41C1D07246}");
    primary.length(0);
    primary.name("Microsoft.Container.EncryptionTransform");
    primary.words(&[1, 1, 1, 0, 16, 0, 4]);
    records
}

pub fn save(info: &[u8], package: &[u8], agile: bool) -> Result<Vec<u8>, Error> {
    let mut entries = Vec::with_capacity(6);
    if agile {
        static MAP: OnceLock<[Record; 4]> = OnceLock::new();
        let labels = [
            "\x06DataSpaces/Version",
            "\x06DataSpaces/DataSpaceMap",
            "\x06DataSpaces/DataSpaceInfo/StrongEncryptionDataSpace",
            "\x06DataSpaces/TransformInfo/StrongEncryptionTransform/\x06Primary",
        ];
        entries.extend(labels.into_iter().zip(MAP.get_or_init(data_spaces).iter().map(|item| item.0.as_slice())));
    }
    entries.extend([(INFO, info), (PACKAGE, package)]);
    Ok(compound::write_streams(Version::V3, &entries)?)
}
