//! ODF 1.3 package encryption. Compress each part before protecting it.
//! Keep the manifest and mimetype readable by file type detectors.
use crate::{
    Package,
    package::{MANIFEST, NS, PART, TOTAL},
};
use aes::{
    Aes256,
    cipher::{BlockModeDecrypt, BlockModeEncrypt, KeyIvInit, block_padding::NoPadding},
};
use archive::{Compression, Writer};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use flate2::{read::DeflateDecoder, write::DeflateEncoder};
use sha1::Sha1;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    io::{Read, Write},
};
use subtle::ConstantTimeEq;
use xml_tree::{El, Local, Node};
use zeroize::{Zeroize, Zeroizing};

mod modern;
pub use modern::encrypt_modern;

type Result<T> = std::result::Result<T, CryptError>;
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CryptError {
    #[error("The password is incorrect")]
    WrongPassword,
    #[error("{0}")]
    Unsupported(String),
}
fn unsupported(err: impl ToString) -> CryptError {
    CryptError::Unsupported(err.to_string())
}
const AES: &str = "http://www.w3.org/2001/04/xmlenc#aes256-cbc";
const HASH: &str = "http://www.w3.org/2000/09/xmldsig#sha256";
const CHECK: &str = "urn:oasis:names:tc:opendocument:xmlns:manifest:1.0#sha256-1k";
const ROUNDS: u32 = 100_000;
const COST: u64 = 100_000_000;
fn manifest(pkg: &Package<'_>) -> Result<El> {
    let xml = pkg.read(MANIFEST).map_err(unsupported)?;
    xml_tree::parse(&xml).map_err(unsupported)
}
pub fn is_encrypted(bytes: &[u8]) -> bool {
    Package::open(bytes).is_ok_and(|pkg| pkg.contains(modern::PAYLOAD) || manifest(&pkg).is_ok_and(|m| m.find(Local("encryption-data")).is_some()))
}
pub fn is_modern_encrypted(bytes: &[u8]) -> bool {
    Package::open(bytes).is_ok_and(|package| package.contains(modern::PAYLOAD))
}
fn prefix(data: &[u8]) -> &[u8] {
    &data[..data.len().min(1024)]
}
fn random() -> Result<[u8; 16]> {
    let mut data = [0; 16];
    getrandom::fill(&mut data).map_err(unsupported)?;
    Ok(data)
}
fn derive(seed: &[u8], salt: &[u8], rounds: u32, remaining: &mut u64) -> Result<Zeroizing<[u8; 32]>> {
    if !(1..=10_000_000).contains(&rounds) || salt.is_empty() || salt.len() > 1024 {
        return Err(unsupported("Invalid OpenDocument key parameters"));
    }
    *remaining = remaining.checked_sub(u64::from(rounds)).ok_or_else(|| unsupported("OpenDocument password work limit exceeded"))?;
    let mut key = Zeroizing::new([0; 32]);
    pbkdf2::pbkdf2_hmac::<Sha1>(seed, salt, rounds, &mut key[..]);
    Ok(key)
}
fn seal(input: &[u8], seed: &[u8], budget: &mut u64) -> Result<(Vec<u8>, El)> {
    let mut encoder = DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(input).map_err(unsupported)?;
    let mut data = encoder.finish().map_err(unsupported)?;
    let checksum = Sha256::digest(prefix(&data));
    let salt = random()?;
    let iv = random()?;
    let key = derive(seed, &salt, ROUNDS, budget)?;
    // XML encryption padding uses random bytes followed by the padding length.
    let pad = 16 - data.len() % 16;
    data.extend_from_slice(&random()?[..pad - 1]);
    data.push(pad as u8);
    let len = data.len();
    cbc::Encryptor::<Aes256>::new_from_slices(&key[..], &iv)
        .map_err(unsupported)?
        .encrypt_padded::<NoPadding>(&mut data, len)
        .map_err(unsupported)?;
    let attrs = El::new("manifest:encryption-data")
        .with_attr("manifest:checksum-type", CHECK)
        .with_attr("manifest:checksum", STANDARD.encode(checksum))
        .with_child(
            El::new("manifest:algorithm").with_attr("manifest:algorithm-name", AES).with_attr("manifest:initialisation-vector", STANDARD.encode(iv)),
        )
        .with_child(El::new("manifest:start-key-generation").with_attr("manifest:start-key-generation-name", HASH).with_attr("manifest:key-size", 32))
        .with_child(
            El::new("manifest:key-derivation")
                .with_attr("manifest:key-derivation-name", "PBKDF2")
                .with_attr("manifest:iteration-count", ROUNDS)
                .with_attr("manifest:key-size", 32)
                .with_attr("manifest:salt", STANDARD.encode(salt)),
        );
    Ok((data, attrs))
}
fn attr<'a>(n: &'a El, key: &str) -> Result<&'a str> {
    n.attr_local(key).ok_or_else(|| unsupported(format!("Missing OpenDocument {key}")))
}
fn bytes(n: &El, key: &str) -> Result<Vec<u8>> {
    let value = attr(n, key)?;
    if value.len() > 2048 {
        return Err(unsupported("Oversized OpenDocument encryption parameter"));
    }
    STANDARD.decode(value).map_err(unsupported)
}
fn unseal(mut data: Vec<u8>, node: &El, password: &str, remaining: &mut u64, limit: u64) -> Result<Vec<u8>> {
    let cipher = node.child(Local("algorithm")).ok_or_else(|| unsupported("Missing cipher"))?;
    let kdf = node.child(Local("key-derivation")).ok_or_else(|| unsupported("Missing key derivation"))?;
    let method = attr(kdf, "key-derivation-name")?;
    if attr(cipher, "algorithm-name")? != AES
        || !(method == "PBKDF2" || method.ends_with("#pbkdf2"))
        || kdf.attr_local("key-size").is_some_and(|n| n != "32")
    {
        return Err(unsupported("Unsupported OpenDocument encryption scheme"));
    }
    let start = node.child(Local("start-key-generation"));
    let kind = start.and_then(|n| n.attr_local("start-key-generation-name")).unwrap_or("SHA1");
    let mut seed = Zeroizing::new(match kind {
        HASH | "SHA256" => Sha256::digest(password.as_bytes()).to_vec(),
        "SHA1" | "http://www.w3.org/2000/09/xmldsig#sha1" => Sha1::digest(password.as_bytes()).to_vec(),
        _ => return Err(unsupported("Unsupported OpenDocument start key")),
    });
    let len = start.and_then(|n| n.attr_local("key-size")).and_then(|v| v.parse().ok()).unwrap_or(seed.len());
    if len > 0 && len < seed.len() {
        seed[len..].zeroize();
        seed.truncate(len);
    }
    let iv = bytes(cipher, "initialisation-vector")?;
    let salt = bytes(kdf, "salt")?;
    let rounds = attr(kdf, "iteration-count")?.parse().map_err(unsupported)?;
    if iv.len() != 16 || data.is_empty() || !data.len().is_multiple_of(16) {
        return Err(unsupported("Invalid OpenDocument encrypted part"));
    }
    let key = derive(&seed, &salt, rounds, remaining)?;
    let decrypted = cbc::Decryptor::<Aes256>::new_from_slices(&key[..], &iv)
        .map_err(unsupported)?
        .decrypt_padded::<NoPadding>(&mut data)
        .map_err(|_| CryptError::WrongPassword)?;
    let pad = usize::from(decrypted.last().copied().unwrap_or(0));
    if !(1..=16).contains(&pad) {
        return Err(CryptError::WrongPassword);
    }
    let deflated = &decrypted[..decrypted.len() - pad];
    let check = match attr(node, "checksum-type")? {
        CHECK => Sha256::digest(prefix(deflated)).to_vec(),
        "SHA1/1K" | "urn:oasis:names:tc:opendocument:xmlns:manifest:1.0#sha1-1k" => Sha1::digest(prefix(deflated)).to_vec(),
        _ => return Err(unsupported("Unsupported OpenDocument checksum")),
    };
    if !bool::from(check.as_slice().ct_eq(&bytes(node, "checksum")?)) {
        return Err(CryptError::WrongPassword);
    }
    let mut result = Vec::new();
    DeflateDecoder::new(deflated).take(limit + 1).read_to_end(&mut result).map_err(unsupported)?;
    if result.len() as u64 > limit {
        return Err(unsupported("OpenDocument expansion limit exceeded"));
    }
    Ok(result)
}

pub fn encrypt(bytes: &[u8], password: &str) -> Result<Vec<u8>> {
    process(bytes, password, true)
}
pub fn decrypt(bytes: &[u8], password: &str) -> Result<Vec<u8>> {
    process(bytes, password, false)
}
fn process(bytes: &[u8], password: &str, protect: bool) -> Result<Vec<u8>> {
    let pkg = Package::open(bytes).map_err(unsupported)?;
    if pkg.contains(modern::PAYLOAD) {
        if protect {
            return Err(unsupported("OpenDocument is already encrypted"));
        }
        return modern::decrypt(&pkg, password);
    }
    let mut root = manifest(&pkg)?;
    if protect && root.find(Local("encryption-data")).is_some() {
        return Err(unsupported("OpenDocument is already encrypted"));
    }
    root.set_attr("xmlns:manifest", NS);
    if protect {
        let mut listed: std::collections::HashSet<_> = root.elements().filter_map(|e| e.attr_local("full-path").map(str::to_owned)).collect();
        for name in pkg.names().filter(|n| !matches!(*n, "mimetype" | MANIFEST) && !n.ends_with('/')) {
            if listed.insert(name.to_owned()) {
                root.push(El::new("manifest:file-entry").with_attr("manifest:full-path", name).with_attr("manifest:media-type", ""));
            }
        }
    }
    let mut entries = HashMap::new();
    for entry in root.elements_mut().filter(|e| e.local() == "file-entry") {
        if let Some(path) = entry.attr_local("full-path").map(str::to_owned)
            && entries.insert(path, entry).is_some()
        {
            return Err(unsupported("Duplicate OpenDocument manifest entry"));
        }
    }
    let seed = Zeroizing::new(Sha256::digest(password.as_bytes()).to_vec());
    let mut zip = Writer::new();
    let mut work = COST;
    let mut room = TOTAL;
    let mime = pkg.read("mimetype").map_err(unsupported)?;
    zip.add("mimetype", &mime, Compression::Stored).map_err(unsupported)?;
    for name in pkg.names().filter(|n| !matches!(*n, "mimetype" | MANIFEST) && !n.ends_with('/')) {
        let data = pkg.read(name).map_err(unsupported)?;
        let mut mode = Compression::Deflated;
        let out = if protect {
            let (encrypted, info) = seal(&data, &seed, &mut work)?;
            let entry = entries.remove(name).ok_or_else(|| unsupported("Missing OpenDocument file entry"))?;
            entry.set_attr("manifest:size", data.len().to_string());
            entry.push(info);
            mode = Compression::Stored;
            encrypted
        } else if let Some(entry) = entries.remove(name)
            && let Some(info) = entry.child(Local("encryption-data"))
        {
            let size = entry.attr_local("size").and_then(|v| v.parse::<u64>().ok());
            let limit = PART.min(room).min(size.unwrap_or(PART));
            let result = unseal(data, info, password, &mut work, limit)?;
            if size.is_some_and(|n| n != result.len() as u64) {
                return Err(unsupported("Unexpected OpenDocument part length"));
            }
            entry.children.retain(|n| !matches!(n,Node::El(e) if e.local()=="encryption-data"));
            entry.attrs.retain(|(key, _)| key.rsplit(':').next() != Some("size"));
            result
        } else {
            data
        };
        room = room.checked_sub(out.len() as u64).ok_or_else(|| unsupported("OpenDocument size limit exceeded"))?;
        zip.add(name, &out, mode).map_err(unsupported)?;
    }
    if entries.values().any(|e| e.child(Local("encryption-data")).is_some()) {
        return Err(unsupported("Missing encrypted file"));
    }
    let xml = root.to_xml();
    zip.add(MANIFEST, xml.as_bytes(), Compression::Deflated).map_err(unsupported)?;
    zip.finish().map_err(unsupported)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PackageWriter, TEXT_MIME};
    #[test]
    fn protected_text_and_unlisted_parts() {
        let mut pkg = PackageWriter::new(TEXT_MIME);
        pkg.add("content.xml", "text/xml", "<body>Café</body>".as_bytes()).unwrap();
        assert!(pkg.add("../payload", "", b"").is_err());
        let data = pkg.finish().unwrap();
        let locked = encrypt(&data, "orchard").unwrap();
        assert!(is_encrypted(&locked));
        assert_eq!(decrypt(&locked, "wrong"), Err(CryptError::WrongPassword));
        let clear = decrypt(&locked, "orchard").unwrap();
        assert!(!is_encrypted(&clear));
        assert_eq!(Package::open(&clear).unwrap().read("content.xml").unwrap(), "<body>Café</body>".as_bytes());
    }
    #[test]
    fn work_is_bounded_before_derivation() {
        let mut budget = 20;
        assert!(derive(&[], &[1], 21, &mut budget).is_err());
        assert!(derive(&[], &[1], 0, &mut budget).is_err());
        assert!(derive(&[], &[1], u32::MAX, &mut budget).is_err());
    }
}
