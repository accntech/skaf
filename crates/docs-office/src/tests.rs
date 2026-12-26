use super::*;
use skaf_docs_compound::{Version, write_streams};

#[test]
fn saving_the_same_plaintext_twice_uses_distinct_secrets() -> Result<(), Error> {
    let original = (0..=u8::MAX).cycle().take(8193).collect::<Vec<_>>();
    let password = "ℝéférence 東京";
    let make = || encrypt_with_spin_count(&original, password, 12);
    let first = make()?;
    let second = make()?;
    let file = CompoundFile::open(&first)?;
    let alternate = CompoundFile::open(&second)?;
    for name in [PACKAGE, INFO] {
        assert_ne!(file.read_path(name)?, alternate.read_path(name)?);
    }
    for name in ["Version", "DataSpaceMap", "DataSpaceInfo/StrongEncryptionDataSpace", "TransformInfo/StrongEncryptionTransform/\x06Primary"] {
        assert!(file.has_stream(&format!("\x06DataSpaces/{name}")));
    }
    check(&first)?;
    assert_eq!(decrypt(&first, None), Err(Error::PasswordRequired));
    assert_eq!(decrypt(&second, Some("other")), Err(Error::WrongPassword));
    assert_eq!(decrypt(&second, Some(password))?, original);
    Ok(())
}

#[test]
fn descriptor_and_password_are_checked_before_payload_access() -> Result<(), Error> {
    let bytes = encrypt_with_spin_count(&[], "alpha", 2)?;
    let cf = CompoundFile::open(&bytes)?;
    let info = metadata(&cf)?;
    for (password, expected) in [(None, Error::PasswordRequired), (Some("beta"), Error::WrongPassword)] {
        let method = Method::parse(&info)?;
        let result = method.open(password, || Err(invalid("unexpected payload access")));
        assert_eq!(result, Err(expected));
    }
    assert_eq!(decrypt(&bytes, Some("alpha"))?, Vec::<u8>::new());
    Ok(())
}

#[test]
fn payload_length_and_each_segment_are_authenticated() -> Result<(), Error> {
    let bytes = encrypt_with_spin_count(&vec![0x9d; 4100], "note", 5)?;
    let cf = CompoundFile::open(&bytes)?;
    let info = metadata(&cf)?;
    let mut payload = cf.read_path(PACKAGE)?;
    for at in [0, 7, 8, 4103, 4104, payload.len() - 1] {
        payload[at] ^= 0x80;
        assert!(matches!(decrypt_streams(&info,&payload,Some("note")),Err(Error::Malformed(m)) if m.contains("integrity")));
        payload[at] ^= 0x80;
    }
    assert!(decrypt_streams(&info, &payload[..payload.len() - 1], Some("note")).is_err());
    Ok(())
}

#[test]
fn standard_key_widths_and_short_headers() -> Result<(), Error> {
    let input = b"one complete page and part of another";
    for width in [128, 192, 256] {
        let bytes = encrypt_standard(input, "mañana", width)?;
        let file = CompoundFile::open(&bytes)?;
        let desc = metadata(&file)?;
        for n in 0..desc.len() {
            assert!(Method::parse(&desc[..n]).is_err());
        }
        let data = file.read_path(PACKAGE)?;
        assert_eq!(decrypt_streams(&desc, &data, Some("mañana"))?, input);
        assert_eq!(decrypt(&bytes, Some("manana")), Err(Error::WrongPassword));
        assert!(decrypt_streams(&desc, &data[..data.len() - 1], Some("mañana")).is_err());
    }
    Ok(())
}

#[test]
fn limits_and_non_password_containers_are_distinct() -> Result<(), Error> {
    let rights = write_streams(Version::V3, &[(PACKAGE, &[0; 8])])?;
    assert!(is_encrypted(&rights));
    assert_eq!(check(&rights), Err(Error::Unsupported("rights-management".into())));
    let ordinary = write_streams(Version::V3, &[("WordDocument", &[0; 8])])?;
    assert!(!is_encrypted(&ordinary));
    assert!(matches!(check(&ordinary), Err(Error::Malformed(_))));
    assert!(matches!(decrypt_streams(&vec![0; MAX_METADATA + 1], &[], None), Err(Error::TooLarge(_))));
    assert!(encrypt_with_spin_count(b"", "valid", MAX_SPIN_COUNT + 1).is_err());
    assert!(check_password("").is_err());
    assert!(check_password(&"🌴".repeat(255)).is_ok());
    assert!(check_password(&"界".repeat(256)).is_err());
    Ok(())
}
