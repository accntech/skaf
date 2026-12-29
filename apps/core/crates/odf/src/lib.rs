//! OpenDocument container, protection and text codecs.
#![forbid(unsafe_code)]
mod package;
mod protection;
pub use package::{Package, PackageWriter};
pub use protection::{CryptError, decrypt, encrypt, encrypt_modern, is_encrypted, is_modern_encrypted};
pub const TEXT_MIME: &str = "application/vnd.oasis.opendocument.text";
pub const TEMPLATE_MIME: &str = "application/vnd.oasis.opendocument.text-template";
pub mod mime {
    pub const SPREADSHEET: &str = "application/vnd.oasis.opendocument.spreadsheet";
}
pub mod text;
