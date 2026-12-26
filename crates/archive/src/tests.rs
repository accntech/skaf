use super::*;
use std::io::{Cursor, Write};

fn limits(entries: u64, bytes: u64) -> Limits {
    Limits::new(entries, bytes)
}
#[test]
fn file_budget_callbacks_and_alignment() -> Result<(), Box<dyn std::error::Error>> {
    let mut sink = Writer::new();
    sink.add("mimetype", b"application/example", Compression::Stored)?;
    sink.add_directory("media")?;
    sink.add_stored_aligned("media/icon", b"abc", 64)?;
    sink.add_with("page", Compression::Deflated, |dst| dst.write_all(b"hello"))?;
    assert!(sink.add("page", b"duplicate", Compression::Deflated).is_err());
    assert!(sink.add("../out", b"", Compression::Stored).is_err());
    assert!(
        sink.add_with("failed", Compression::Deflated, |dst| {
            dst.write_all(b"partial")?;
            Err(std::io::Error::other("cancelled"))
        })
        .is_err()
    );
    let bytes = sink.finish()?;
    assert_eq!(stored_mimetype(&bytes), Some(b"application/example".as_slice()));
    let mut external = zip::ZipArchive::new(Cursor::new(&bytes))?;
    assert_eq!(external.by_name("media/icon")?.data_start().map(|v| v % 64), Some(0));
    drop(external);
    let mut package = Archive::open_owned(bytes, limits(4, 6))?;
    assert_eq!(package.entry_is_dir(1)?, Some(true));
    assert!(!package.contains("failed"));
    assert!(!package.has_duplicate_names());
    assert!(!package.has_overlapping_files()?);
    let mut other = package.clone();
    assert_eq!(other.read_head("page", 2)?, Some(b"he".to_vec()));
    assert!(matches!(other.read("page", 5), Err(Error::BudgetSpent { .. })));
    assert_eq!(other.budget().used(), 2);
    assert!(matches!(package.read("page", 4), Err(Error::EntryTooLarge { .. })));
    assert_eq!(package.read_index(3, 5)?, Some(b"hello".to_vec()));
    Ok(())
}

#[test]
fn stored_nested_archives_use_only_the_outer_directory() -> Result<(), Error> {
    let mut outer = Writer::new();
    let empty_zip = Writer::new().finish()?;
    for i in 0..24 {
        outer.add(&format!("attachment{i}"), &empty_zip, Compression::Stored)?;
    }
    let bytes = outer.finish()?;
    assert_eq!(Archive::open(&bytes, limits(24, 0))?.len(), 24);
    assert!(matches!(Archive::open(&bytes, limits(23, 0)), Err(Error::TooManyEntries { declared: 24, .. })));
    for prefix in [b"".as_slice(), b"stub"] {
        let synthetic = [prefix, &zip64_entry_count_sample(42)].concat();
        assert_eq!(check_entry_count(&synthetic, 41), Err(Error::TooManyEntries { declared: 42, limit: 41 }));
    }
    Ok(())
}

#[test]
fn virtual_parts_use_central_directory_names() -> Result<(), Box<dyn std::error::Error>> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for key in ["/settings.xml", "nested/../outside"] {
        writer.start_file(key, zip::write::SimpleFileOptions::default())?;
        writer.write_all(b"ok")?;
    }
    let mut data = writer.finish()?.into_inner();
    let mut parts = Archive::open(&data, limits(2, 9))?;
    assert!(parts.has_traversal_component());
    assert_eq!(parts.entry_name(0)?, None);
    assert_eq!(parts.virtual_entry_size(0)?, Some(2));
    assert_eq!(parts.read_virtual_index(0, 2)?, Some(b"ok".to_vec()));
    assert_eq!(parts.virtual_entry_name(1)?, None);
    data[0] = 0;
    let mut parts = Archive::open(&data, limits(2, 9))?;
    assert_eq!(parts.virtual_entry_name(0)?.as_deref(), Some("settings.xml"));
    assert!(parts.read_virtual_index(0, 4).is_err());
    Ok(())
}

#[test]
fn central_directory_duplicates_and_bad_checksums() -> Result<(), Box<dyn std::error::Error>> {
    let mut output = Writer::new();
    output.add("a", b"first", Compression::Stored)?;
    output.add("b", b"second", Compression::Stored)?;
    let original = output.finish()?;
    let index = zip::ZipArchive::new(Cursor::new(&original))?.metadata();
    let second = usize::try_from(index.entry(1)?.central_header_start())?;
    let mut duplicate = original.clone();
    duplicate[second + 46] = b'a';
    assert!(Archive::open(&duplicate, limits(3, 30))?.has_duplicate_names());

    let mut undercount = original.clone();
    let end = undercount.len() - 22;
    undercount[end + 8..end + 12].copy_from_slice(&[1, 0, 1, 0]);
    assert!(Archive::open(&undercount, limits(3, 30))?.has_duplicate_names());

    let mut corrupt = original;
    corrupt[31] ^= 1;
    let mut archive = Archive::open(&corrupt, limits(3, 30))?;
    assert!(matches!(archive.read("a", 5), Err(Error::Entry { .. })));
    assert_eq!(archive.budget().used(), 0);
    Ok(())
}

#[test]
fn legacy_writer_flags_and_versions() -> Result<(), Box<dyn std::error::Error>> {
    let mut legacy = Writer::legacy_utf8();
    legacy.add("cover", b"payload", Compression::Stored)?;
    let bytes = legacy.finish()?;
    let directory = zip::ZipArchive::new(Cursor::new(&bytes))?.metadata();
    let offset = usize::try_from(directory.entry(0)?.central_header_start())?;
    assert_eq!(&bytes[4..8], &[20, 0, 0, 8]);
    assert_eq!(&bytes[offset + 4..offset + 10], &[20, 0, 20, 0, 0, 8]);
    assert_eq!(&bytes[offset + 38..offset + 42], &[0; 4]);
    Ok(())
}

#[test]
fn byte_charges_keep_the_original_request_on_failure() {
    let mut room = Budget::new("output", 5);
    assert_eq!(room.charge_len(3), Ok(()));
    let attempted = room.charge_len(usize::MAX);
    assert_eq!(attempted, Err(Exceeded { what: "output", limit: 5, requested: usize::MAX, remaining: 2 }));
    assert_eq!(room.remaining(), 2);
    assert_eq!(room.charge(2), Ok(()));
}
