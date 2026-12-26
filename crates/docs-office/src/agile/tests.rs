use super::*;

fn descriptor(hash: Hash) -> Descriptor {
    let padded = hash.size().next_multiple_of(16);
    Descriptor {
        data: Params { hash: Hash::Sha384, key_bytes: 24, salt: vec![0x73; 16] },
        password: PasswordKey {
            params: Params { hash, key_bytes: 32, salt: (1..=16).collect() },
            spin_count: 258,
            verifier_input: vec![3; 16],
            verifier_hash: vec![6; padded],
            key_value: vec![7; 32],
        },
        hmac_key: vec![8; 48],
        hmac_value: vec![9; 48],
    }
}

fn change(original: &[u8], before: &str, after: &str) -> Vec<u8> {
    let mut out = HEADER.to_vec();
    let xml = std::str::from_utf8(&original[8..]).expect("fixture is UTF-8");
    assert!(xml.contains(before));
    out.extend_from_slice(xml.replace(before, after).as_bytes());
    out
}

#[test]
fn each_supported_hash_round_trips_with_independent_data_parameters() {
    for hash in [Hash::Sha1, Hash::Sha256, Hash::Sha384, Hash::Sha512] {
        let bytes = encode(&descriptor(hash)).expect("encode");
        let decoded = parse(&bytes).expect("decode");
        assert_eq!(decoded.data.hash, Hash::Sha384);
        assert_eq!(decoded.password.params.hash, hash);
        assert_eq!(decoded.password.spin_count, 258);
        assert_eq!(encode(&decoded).expect("re-encode"), bytes);
        let renamed = change(&change(&bytes, "xmlns:p=", "xmlns:pass="), "p:encryptedKey", "pass:encryptedKey");
        assert_eq!(parse(&renamed).expect("arbitrary password namespace prefix").password.params.hash, hash);
    }
}

#[test]
fn required_integrity_and_binary_parameters_are_checked() {
    let src = encode(&descriptor(Hash::Sha256)).expect("encode");
    for (before, after) in [
        ("<dataIntegrity", "<other"),
        ("blockSize=\"16\"", "blockSize=\"64\""),
        ("keyBits=\"192\"", "keyBits=\"144\""),
        ("hashSize=\"48\"", "hashSize=\"1\""),
        ("saltSize=\"16\"", "saltSize=\"8\""),
        ("spinCount=\"258\"", "spinCount=\"10000001\""),
        ("encryptedHmacValue=\"", "encryptedHmacValue=\"!"),
        ("encryptedKeyValue=\"", "encryptedKeyValue=\"AAAA"),
        ("xmlns:p=\"", "xmlns:p=\"wrong/"),
    ] {
        assert!(parse(&change(&src, before, after)).is_err(), "{before}");
    }
    for count in (0..src.len()).step_by(13) {
        assert!(parse(&src[..count]).is_err());
    }
}

#[test]
fn incompatible_algorithms_have_actionable_error_names() {
    let src = encode(&descriptor(Hash::Sha256)).expect("encode");
    for (before, after, name) in [
        ("AES", "RC2", "RC2"),
        ("SHA256", "SHA224", "SHA224 hash"),
        ("ChainingModeCBC", "ChainingModeCFB", "ChainingModeCFB chaining"),
        (PASSWORD, CERTIFICATE, "certificate"),
    ] {
        assert!(matches!(parse(&change(&src,before,after)),Err(Error::Unsupported(ref s)) if s==name));
    }
}
