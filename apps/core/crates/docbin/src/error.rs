//! Diagnostics shared by the Word stream reader and the application.
#[derive(Debug, thiserror::Error)]
pub enum DocbinError {
    #[error("this document is protected with a password")]
    PasswordRequired,
    #[error("the password is incorrect")]
    WrongPassword,
    #[error("encrypted document: {0}")]
    Encryption(String),
    #[error("limit exceeded: {0}")]
    Limit(String),
    #[error("not a Word document (compound file): {0}")]
    Container(String),
    #[error("not a Word 97-2003 document: {0}")]
    NotWord(String),
    #[error("malformed document: {0}")]
    Malformed(String),
    #[error("Unsupported or incomplete Word binary document")]
    Unsupported,
}
