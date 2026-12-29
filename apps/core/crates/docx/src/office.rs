//! File passwords and editing restrictions share the workspace Office codec.
use crate::DocxError;
use office::{self as office, protection};
pub use office::{DEFAULT_SPIN_COUNT, MAX_PASSWORD_CHARS};

pub const PASSWORD_REQUIRED: &str = "this document is protected with a password";
pub const WRONG_PASSWORD: &str = "the password is incorrect";

fn error(reason: office::Error) -> DocxError {
    match reason {
        office::Error::TooLarge(msg) => DocxError::Limit(msg),
        office::Error::WrongPassword => DocxError::WrongPassword,
        office::Error::PasswordRequired => DocxError::PasswordRequired,
        _ => DocxError::Encryption(reason.to_string()),
    }
}

pub fn decrypt(input: &[u8], password: Option<&str>) -> Result<Vec<u8>, DocxError> {
    office::decrypt(input, password).map_err(error)
}
pub(crate) fn decrypt_if_encrypted(input: &[u8], password: Option<&str>) -> Result<Option<Vec<u8>>, DocxError> {
    office::decrypt_if_encrypted(input, password).map_err(error)
}
pub fn check_password(password: &str) -> Result<(), DocxError> {
    office::check_password(password).map_err(error)
}
pub fn encrypt(input: &[u8], password: &str) -> Result<Vec<u8>, DocxError> {
    office::encrypt(input, password).map_err(error)
}
pub fn encrypt_with_spin_count(input: &[u8], password: &str, iterations: u32) -> Result<Vec<u8>, DocxError> {
    office::encrypt_with_spin_count(input, password, iterations).map_err(error)
}
pub fn encrypt_standard_for_tests(input: &[u8], password: &str, bits: u32) -> Result<Vec<u8>, DocxError> {
    office::encrypt_standard(input, password, bits).map_err(error)
}
pub fn protection_hash(password: &str, iterations: u32) -> Result<Vec<(String, String)>, DocxError> {
    let hash = protection::hash_password(password, iterations).map_err(error)?;
    Ok(["algorithmName", "hashValue", "saltValue", "spinCount"].into_iter().zip(hash.into_attributes()).map(|(k, v)| (format!("w:{k}"), v)).collect())
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasswordCheck {
    Correct,
    Incorrect,
    Unsupported,
    NoPassword,
}
pub fn check_protection_password(attrs: &[(String, String)], password: &str) -> PasswordCheck {
    let field = |key: &str| attrs.iter().find_map(|(name, v)| (name.strip_prefix("w:") == Some(key)).then(|| v.trim()));
    let checked = match (field("hashValue"), field("hash")) {
        (None, None) => return PasswordCheck::NoPassword,
        (Some(value), _) => {
            let Some(alg) = field("algorithmName") else { return PasswordCheck::Unsupported };
            protection::check_password_hash(alg, value, field("saltValue"), field("spinCount"), password)
        }
        (None, Some(value)) => {
            let Some(id) = field("cryptAlgorithmSid").and_then(|v| v.parse().ok()) else {
                return PasswordCheck::Unsupported;
            };
            if field("cryptAlgorithmType").unwrap_or("typeAny") != "typeAny"
                || field("cryptAlgorithmClass").unwrap_or("hash") != "hash"
                || field("algIdExt").is_some()
            {
                return PasswordCheck::Unsupported;
            }
            protection::check_legacy_password_hash(id, value, field("salt"), field("cryptSpinCount"), password)
        }
    };
    match checked {
        protection::PasswordCheck::Correct => PasswordCheck::Correct,
        protection::PasswordCheck::Incorrect => PasswordCheck::Incorrect,
        protection::PasswordCheck::Unsupported => PasswordCheck::Unsupported,
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restriction_attributes_round_trip() {
        let attrs = protection_hash("猫", 100).unwrap();
        assert_eq!(check_protection_password(&attrs, "猫"), PasswordCheck::Correct);
        assert_eq!(check_protection_password(&attrs, "test"), PasswordCheck::Incorrect);
        assert_eq!(check_protection_password(&attrs[1..], "猫"), PasswordCheck::Unsupported);
        assert_eq!(check_protection_password(&[], ""), PasswordCheck::NoPassword);
    }
}
