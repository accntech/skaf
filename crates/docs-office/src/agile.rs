//! Agile EncryptionInfo metadata, MS-OFFCRYPTO section 2.3.4.10.
use crate::{Error, Hash, MAX_SPIN_COUNT};
use base64::{Engine as _, engine::general_purpose::STANDARD};

mod read;
pub(crate) use read::parse;

const ENCRYPTION: &str = "http://schemas.microsoft.com/office/2006/encryption";
const PASSWORD: &str = "http://schemas.microsoft.com/office/2006/keyEncryptor/password";
const CERTIFICATE: &str = "http://schemas.microsoft.com/office/2006/keyEncryptor/certificate";
const HEADER: [u8; 8] = [4, 0, 4, 0, 64, 0, 0, 0];
const SALT_LIMIT: usize = 65_536;

pub(crate) struct Params {
    pub hash: Hash,
    pub salt: Vec<u8>,
    pub key_bytes: usize,
}
pub(crate) struct PasswordKey {
    pub params: Params,
    pub spin_count: u32,
    pub verifier_input: Vec<u8>,
    pub verifier_hash: Vec<u8>,
    pub key_value: Vec<u8>,
}
pub(crate) struct Descriptor {
    pub data: Params,
    pub password: PasswordKey,
    pub hmac_key: Vec<u8>,
    pub hmac_value: Vec<u8>,
}

fn damaged(field: &str) -> Error {
    Error::Malformed(format!("invalid agile encryption descriptor: {field}"))
}

impl Params {
    fn validate(&self) -> Result<(), Error> {
        if !matches!(self.key_bytes, 16 | 24 | 32) {
            return Err(damaged("keyBits"));
        }
        if !(1..=SALT_LIMIT).contains(&self.salt.len()) {
            return Err(damaged("saltSize"));
        }
        Ok(())
    }

    fn attributes(&self) -> String {
        let algorithm = match self.hash {
            Hash::Sha1 => "SHA1",
            Hash::Sha256 => "SHA256",
            Hash::Sha384 => "SHA384",
            Hash::Sha512 => "SHA512",
        };
        format!(
            r#"saltSize="{}" blockSize="16" keyBits="{}" hashSize="{}" cipherAlgorithm="AES" cipherChaining="ChainingModeCBC" hashAlgorithm="{}" saltValue="{}""#,
            self.salt.len(),
            self.key_bytes * 8,
            self.hash.size(),
            algorithm,
            STANDARD.encode(&self.salt)
        )
    }
}

impl Descriptor {
    fn validate(&self) -> Result<(), Error> {
        self.data.validate()?;
        let key = &self.password;
        key.params.validate()?;
        if key.spin_count > MAX_SPIN_COUNT {
            return Err(damaged("spinCount"));
        }
        for (name, actual, size) in [
            ("encryptedVerifierHashInput", key.verifier_input.len(), key.params.salt.len()),
            ("encryptedVerifierHashValue", key.verifier_hash.len(), key.params.hash.size()),
            ("encryptedKeyValue", key.key_value.len(), self.data.key_bytes),
            ("encryptedHmacValue", self.hmac_value.len(), self.data.hash.size()),
        ] {
            if actual != size.next_multiple_of(16) {
                return Err(damaged(name));
            }
        }
        if self.hmac_key.is_empty() || !self.hmac_key.len().is_multiple_of(16) || self.hmac_key.len() > SALT_LIMIT {
            return Err(damaged("encryptedHmacKey"));
        }
        Ok(())
    }
}

pub(crate) fn encode(info: &Descriptor) -> Result<Vec<u8>, Error> {
    info.validate()?;
    let key = &info.password;
    // Every substituted value is a constant URI, integer, or base64 string.
    let xml = format!(
        concat!(
            r#"<?xml version="1.0" encoding="UTF-8"?>"#,
            r#"<encryption xmlns="{ns}" xmlns:p="{p}">"#,
            r#"<keyData {data}/><dataIntegrity encryptedHmacKey="{hk}" encryptedHmacValue="{hv}"/>"#,
            r#"<keyEncryptors><keyEncryptor uri="{p}"><p:encryptedKey {pass} spinCount="{spin}" "#,
            r#"encryptedVerifierHashInput="{vi}" encryptedVerifierHashValue="{vh}" encryptedKeyValue="{kv}"/>"#,
            "</keyEncryptor></keyEncryptors></encryption>"
        ),
        ns = ENCRYPTION,
        p = PASSWORD,
        data = info.data.attributes(),
        pass = key.params.attributes(),
        spin = key.spin_count,
        hk = STANDARD.encode(&info.hmac_key),
        hv = STANDARD.encode(&info.hmac_value),
        vi = STANDARD.encode(&key.verifier_input),
        vh = STANDARD.encode(&key.verifier_hash),
        kv = STANDARD.encode(&key.key_value)
    );
    let mut out = Vec::with_capacity(HEADER.len() + xml.len());
    out.extend_from_slice(&HEADER);
    out.extend_from_slice(xml.as_bytes());
    Ok(out)
}

#[cfg(test)]
mod tests;
