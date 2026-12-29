//! Full-package encryption as used by LibreOffice 24.8+ and specified for ODF 1.5.
//! https://issues.oasis-open.org/browse/OFFICE-4153
use super::{CryptError, MANIFEST, NS, Package, Result, TOTAL, unsupported};
use aes_gcm::{
    Aes256Gcm, Nonce, Tag,
    aead::{AeadInPlace, KeyInit},
};
use archive::{Compression, Writer};
use argon2::{Algorithm, Argon2, Block, Params, Version};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use flate2::{bufread::DeflateDecoder, write::DeflateEncoder};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use xml_tree::{Canonical, Doctype, El, Options};
use zeroize::Zeroizing;

pub(super) const PAYLOAD: &str = "encrypted-package";
const LO_NS: &str = "urn:org:documentfoundation:names:experimental:office:xmlns:loext:1.0";
const LO_KDF: &str = "urn:org:documentfoundation:names:experimental:office:manifest:argon2id";
const ODF_KDF: &str = "urn:oasis:names:tc:opendocument:xmlns:manifest:1.5#argon2id";
const CIPHER: &str = "http://www.w3.org/2009/xmlenc11#aes256-gcm";
const SHA256: &str = "http://www.w3.org/2001/04/xmlenc#sha256";
const KEY_SIZE: usize = 32;
const NONCE_SIZE: usize = 12;
const TAG_SIZE: usize = 16;
const WRAPPER_MANIFEST_LIMIT: u64 = 128 << 10;
const DEFAULT_COST: Cost = Cost { time: 3, memory: 65_536, lanes: 4 };

#[derive(Clone, Copy)]
struct Cost {
    time: u32,
    memory: u32,
    lanes: u32,
}

fn key(password: &str, salt: &[u8], cost: Cost) -> Result<Zeroizing<[u8; KEY_SIZE]>> {
    // Memory is measured in KiB. Bound both peak memory and overall work before allocating.
    if !(1..=10).contains(&cost.time)
        || !(1..=16).contains(&cost.lanes)
        || cost.memory > 131_072
        || u64::from(cost.memory) * u64::from(cost.time) > 524_288
        || !(8..=64).contains(&salt.len())
    {
        return Err(unsupported("OpenDocument Argon2id work limit exceeded"));
    }
    let params = Params::new(cost.memory, cost.time, cost.lanes, Some(KEY_SIZE)).map_err(unsupported)?;
    let mut blocks = Zeroizing::new(Vec::new());
    blocks.try_reserve_exact(params.block_count()).map_err(unsupported)?;
    blocks.resize(params.block_count(), Block::default());
    let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let seed = Zeroizing::new(<[u8; KEY_SIZE]>::from(Sha256::digest(password.as_bytes())));
    let mut output = Zeroizing::new([0; KEY_SIZE]);
    argon.hash_password_into_with_memory(&seed[..], salt, &mut output[..], &mut blocks[..]).map_err(unsupported)?;
    Ok(output)
}

fn read_mime(package: &Package<'_>) -> Result<String> {
    let bytes = package.read("mimetype").map_err(unsupported)?;
    let mime = String::from_utf8(bytes).map_err(unsupported)?;
    if !mime.starts_with("application/vnd.oasis.opendocument.")
        || !mime.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'/' | b'-'))
    {
        return Err(unsupported("Invalid OpenDocument media type"));
    }
    Ok(mime)
}

/// Wrap a clear ODF package using AES-256-GCM and Argon2id. The manifest uses
/// LibreOffice's ODF 1.4 extension identifiers for compatibility with existing readers.
pub fn encrypt_modern(bytes: &[u8], password: &str) -> Result<Vec<u8>> {
    if bytes.len() as u64 > TOTAL || password.is_empty() {
        return Err(unsupported("Invalid OpenDocument input size or missing password"));
    }
    let package = Package::open(bytes).map_err(unsupported)?;
    if package.contains(PAYLOAD) || super::manifest(&package)?.find(xml_tree::Local("encryption-data")).is_some() {
        return Err(unsupported("OpenDocument is already encrypted"));
    }
    let mime = read_mime(&package)?;
    let mut nonce = [0; NONCE_SIZE];
    let mut salt = [0; 16];
    getrandom::fill(&mut nonce).map_err(unsupported)?;
    getrandom::fill(&mut salt).map_err(unsupported)?;
    let mut payload = Zeroizing::new(nonce.to_vec());
    let mut encoder = DeflateEncoder::new(&mut *payload, flate2::Compression::fast());
    encoder.write_all(bytes).map_err(unsupported)?;
    encoder.finish().map_err(unsupported)?;
    let info = El::new("manifest:encryption-data")
        .with_child(
            El::new("manifest:algorithm")
                .with_attr("manifest:algorithm-name", CIPHER)
                .with_attr("manifest:initialisation-vector", STANDARD.encode(nonce)),
        )
        .with_child(
            El::new("manifest:start-key-generation").with_attr("manifest:start-key-generation-name", SHA256).with_attr("manifest:key-size", KEY_SIZE),
        )
        .with_child(
            El::new("manifest:key-derivation")
                .with_attr("manifest:key-derivation-name", LO_KDF)
                .with_attr("manifest:key-size", KEY_SIZE)
                .with_attr("manifest:salt", STANDARD.encode(salt))
                .with_attr("loext:argon2-iterations", DEFAULT_COST.time)
                .with_attr("loext:argon2-memory", DEFAULT_COST.memory)
                .with_attr("loext:argon2-lanes", DEFAULT_COST.lanes),
        );
    let manifest = El::new("manifest:manifest")
        .with_attr("xmlns:manifest", NS)
        .with_attr("xmlns:loext", LO_NS)
        .with_attr("manifest:version", "1.4")
        .with_child(
            El::new("manifest:file-entry")
                .with_attr("manifest:full-path", PAYLOAD)
                .with_attr("manifest:media-type", &mime)
                .with_attr("manifest:size", bytes.len())
                .with_child(info),
        )
        .to_xml();
    if (payload.len() + TAG_SIZE + mime.len() + manifest.len()) as u64 > TOTAL {
        return Err(unsupported("OpenDocument size limit exceeded"));
    }
    let key = key(password, &salt, DEFAULT_COST)?;
    let cipher = Aes256Gcm::new_from_slice(&key[..]).map_err(unsupported)?;
    let tag = cipher.encrypt_in_place_detached(&Nonce::from(nonce), &[], &mut payload[NONCE_SIZE..]).map_err(unsupported)?;
    payload.extend_from_slice(&tag);

    let mut zip = Writer::new();
    zip.add("mimetype", mime.as_bytes(), Compression::Stored).map_err(unsupported)?;
    zip.add(PAYLOAD, &payload, Compression::Stored).map_err(unsupported)?;
    zip.add(MANIFEST, manifest.as_bytes(), Compression::Deflated).map_err(unsupported)?;
    zip.finish().map_err(unsupported)
}

fn required<'a>(node: &'a El, name: &str) -> Result<&'a str> {
    node.attr(name).ok_or_else(|| unsupported(format!("Missing OpenDocument {name}")))
}

fn child<'a>(node: &'a El, name: &str) -> Result<&'a El> {
    let mut matches = node.elements().filter(|n| n.is(name));
    let element = matches.next().ok_or_else(|| unsupported(format!("Missing OpenDocument {name}")))?;
    if matches.next().is_some() {
        return Err(unsupported(format!("Duplicate OpenDocument {name}")));
    }
    Ok(element)
}

fn binary(node: &El, name: &str) -> Result<Vec<u8>> {
    let value = required(node, name)?;
    if value.len() > 128 {
        return Err(unsupported("Oversized OpenDocument encryption parameter"));
    }
    STANDARD.decode(value).map_err(unsupported)
}

pub(super) fn decrypt(package: &Package<'_>, password: &str) -> Result<Vec<u8>> {
    if package.names().any(|name| !matches!(name, "mimetype" | PAYLOAD) && !name.starts_with("META-INF/")) {
        return Err(unsupported("Unexpected file in encrypted OpenDocument wrapper"));
    }
    let canonical = Canonical::new(&[("manifest", NS), ("loext", LO_NS)]);
    let options = Options { doctype: Doctype::Reject, ..Options::canonical(&canonical).strict() };
    let manifest = package.read_bounded(MANIFEST, WRAPPER_MANIFEST_LIMIT).map_err(unsupported)?;
    let root = options.parse(&manifest).map_err(unsupported)?;
    if !root.is("manifest:manifest") {
        return Err(unsupported("Invalid OpenDocument encryption manifest"));
    }
    let mut entries = root.elements().filter(|row| row.is("manifest:file-entry"));
    let entry = entries
        .find(|row| row.attr("manifest:full-path") == Some(PAYLOAD))
        .ok_or_else(|| unsupported("Missing encrypted OpenDocument package entry"))?;
    if root.elements().filter(|row| row.is("manifest:file-entry") && row.child("manifest:encryption-data").is_some()).count() != 1
        || entries.any(|row| row.attr("manifest:full-path") == Some(PAYLOAD))
    {
        return Err(unsupported("Ambiguous encrypted OpenDocument package"));
    }
    let size = required(entry, "manifest:size")?.parse::<u64>().map_err(unsupported)?;
    let mime = read_mime(package)?;
    if size == 0 || size > TOTAL || required(entry, "manifest:media-type")? != mime {
        return Err(unsupported("Invalid encrypted OpenDocument package size or media type"));
    }
    let info = child(entry, "manifest:encryption-data")?;
    let cipher = child(info, "manifest:algorithm")?;
    let start = child(info, "manifest:start-key-generation")?;
    let kdf = child(info, "manifest:key-derivation")?;
    let names = match required(kdf, "manifest:key-derivation-name")? {
        LO_KDF => ["loext:argon2-iterations", "loext:argon2-memory", "loext:argon2-lanes"],
        ODF_KDF => ["manifest:argon2-iterations", "manifest:argon2-memory", "manifest:argon2-lanes"],
        _ => return Err(unsupported("Unsupported OpenDocument key derivation")),
    };
    if required(cipher, "manifest:algorithm-name")? != CIPHER
        || !matches!(required(start, "manifest:start-key-generation-name")?, SHA256 | super::HASH)
        || [start, kdf].into_iter().any(|node| node.attr("manifest:key-size").is_some_and(|size| size.parse::<usize>() != Ok(KEY_SIZE)))
    {
        return Err(unsupported("Unsupported OpenDocument encryption scheme"));
    }
    let [t, m, p] = names;
    let cost = Cost {
        time: required(kdf, t)?.parse().map_err(unsupported)?,
        memory: required(kdf, m)?.parse().map_err(unsupported)?,
        lanes: required(kdf, p)?.parse().map_err(unsupported)?,
    };
    let salt = binary(kdf, "manifest:salt")?;
    let mut payload = Zeroizing::new(package.read_bounded(PAYLOAD, TOTAL).map_err(unsupported)?);
    let tag_offset = payload
        .len()
        .checked_sub(TAG_SIZE)
        .filter(|offset| *offset > NONCE_SIZE)
        .ok_or_else(|| unsupported("Invalid encrypted OpenDocument payload"))?;
    let nonce = *payload.first_chunk::<NONCE_SIZE>().ok_or_else(|| unsupported("Missing OpenDocument AES-GCM nonce"))?;
    if cipher.attr("manifest:initialisation-vector").is_some() && binary(cipher, "manifest:initialisation-vector")? != nonce {
        return Err(unsupported("OpenDocument AES-GCM nonces disagree"));
    }
    let (prefix, tag) = payload.split_at_mut(tag_offset);
    let key = key(password, &salt, cost)?;
    Aes256Gcm::new_from_slice(&key[..])
        .map_err(unsupported)?
        .decrypt_in_place_detached(&Nonce::from(nonce), &[], &mut prefix[NONCE_SIZE..], Tag::from_slice(tag))
        .map_err(|_| CryptError::WrongPassword)?;

    let mut inflate = DeflateDecoder::new(&prefix[NONCE_SIZE..]);
    let mut clear = Zeroizing::new(Vec::new());
    inflate.by_ref().take(size + 1).read_to_end(&mut clear).map_err(unsupported)?;
    if clear.len() as u64 != size || !inflate.into_inner().is_empty() {
        return Err(unsupported("Unexpected OpenDocument package length"));
    }
    let inner = Package::open(&clear).map_err(unsupported)?;
    if read_mime(&inner)? != mime || inner.contains(PAYLOAD) || super::manifest(&inner)?.find(xml_tree::Local("encryption-data")).is_some() {
        return Err(unsupported("Invalid inner OpenDocument package"));
    }
    drop(inner);
    Ok(std::mem::take(&mut *clear))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PackageWriter, TEXT_MIME};

    #[test]
    fn full_package_encryption_preserves_every_inner_part() -> Result<()> {
        let mut writer = PackageWriter::new(TEXT_MIME);
        writer.add("content.xml", "text/xml", "<body>Café</body>".as_bytes()).map_err(unsupported)?;
        writer.add("Pictures/image.bin", "application/octet-stream", b"picture").map_err(unsupported)?;
        let clear = writer.finish().map_err(unsupported)?;
        let wrapped = encrypt_modern(&clear, "orchard")?;
        let outer = Package::open(&wrapped).map_err(unsupported)?;
        assert!(crate::is_encrypted(&wrapped));
        assert_eq!(outer.names().collect::<Vec<_>>(), ["mimetype", PAYLOAD, MANIFEST]);
        assert_eq!(crate::decrypt(&wrapped, "wrong"), Err(CryptError::WrongPassword));
        assert_eq!(crate::decrypt(&wrapped, "orchard")?, clear);
        assert!(crate::encrypt_modern(&wrapped, "orchard").is_err());
        Ok(())
    }

    #[test]
    fn argon2_parameters_are_bounded_before_allocation() {
        let salt = [0; 16];
        for cost in [
            Cost { memory: u32::MAX, ..DEFAULT_COST },
            Cost { time: u32::MAX, ..DEFAULT_COST },
            Cost { lanes: 0, ..DEFAULT_COST },
            Cost { memory: 131_072, time: 5, lanes: 4 },
        ] {
            assert!(key("test", &salt, cost).is_err());
        }
    }

    #[test]
    fn reads_independent_odf_15_profile_vector() -> Result<()> {
        // Python cryptography generated the payload from a synthetic ODF ZIP.
        // The nonce and salt are fixed for this test vector only.
        let payload = concat!(
            "AAECAwQFBgcICQoLXy+QhML2vpBANFB9p6o9kpS1D37PMVHwbcwf53RkBObuUXj6coEPNal80HDXtEIHwODVVeFLXUS2OI5DbR2CAkM9fmTsU2wa",
            "Tp38llssLGrZ6bw9BZevxpSjKOkkwk8NZ6sdezaYspVfLN2SDN6PX5uc1cdZcJZ1lS3fxSBJbgymxulvtWqi6AUSFWTn97TCHxtgf7c9NDiD2qREgwL",
            "foP1UtDjQmtmwo7uX32rLE3aogAKLNhutOaurz4Pzg6n4zJq+5VOH5N65vMxGMpHsUC0+T4C069SeQaID+GmePqhtv11yuozz/yY4EjtBxhYiYH8bRMyl",
            "VL2nkmos4ZQ/4x3y20N7c65fKbIxkBuksrc="
        );
        let xml = format!(
            r#"<m:manifest xmlns:m="{NS}" m:version="1.5">
            <m:file-entry m:full-path="{PAYLOAD}" m:media-type="{TEXT_MIME}" m:size="504">
                <m:encryption-data>
                    <m:algorithm m:algorithm-name="{CIPHER}"/>
                    <m:start-key-generation m:start-key-generation-name="{SHA256}"/>
                    <m:key-derivation m:key-derivation-name="{ODF_KDF}" m:argon2-iterations="1" m:argon2-memory="1024" m:argon2-lanes="1" m:salt="AAECAwQFBgcICQoLDA0ODw=="/>
                </m:encryption-data>
            </m:file-entry>
        </m:manifest>"#
        );
        let mut wrapper = Writer::new();
        wrapper.add("mimetype", TEXT_MIME.as_bytes(), Compression::Stored).map_err(unsupported)?;
        wrapper.add(PAYLOAD, &STANDARD.decode(payload).map_err(unsupported)?, Compression::Stored).map_err(unsupported)?;
        wrapper.add(MANIFEST, xml.as_bytes(), Compression::Deflated).map_err(unsupported)?;
        let clear = crate::decrypt(&wrapper.finish().map_err(unsupported)?, "fixture")?;
        let inner = Package::open(&clear).map_err(unsupported)?;
        assert_eq!(inner.read("content.xml").map_err(unsupported)?, b"<test>independent ODF encryption fixture</test>");
        Ok(())
    }
}
