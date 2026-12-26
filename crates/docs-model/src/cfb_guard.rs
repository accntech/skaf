//! Compound-file allocation checks shared with the Word and spreadsheet readers.
pub use skaf_docs_compound::check;

/// Version-four compound header that references the same FAT sector twice.
#[cfg(any(test, feature = "test-support"))]
pub fn repeating_difat_sample() -> Vec<u8> {
    use skaf_docs_compound::{ENDOFCHAIN, SIGNATURE};

    const SECTOR_BYTES: usize = 4096;
    let mut file = vec![0; 2 * SECTOR_BYTES];
    let header = &mut file[..512];
    header[..SIGNATURE.len()].copy_from_slice(&SIGNATURE);
    for (offset, value) in [(24, 0x003e_u16), (26, 4), (28, 0xfffe), (30, 12), (32, 6)] {
        header[offset..][..2].copy_from_slice(&value.to_le_bytes());
    }
    for (offset, value) in [(44, 2_u32), (48, ENDOFCHAIN), (56, 4096), (60, ENDOFCHAIN), (68, ENDOFCHAIN)] {
        header[offset..][..4].copy_from_slice(&value.to_le_bytes());
    }
    // The sole physical sector is declared as two index entries. All
    // remaining slots are marked unused.
    header[84..].fill(0xff);
    file
}
