//! Viewer boundary for the shared parser. Input has already been loaded.
use crate::OpenError;
use craft_pdf::syntax::{DecryptionError, LoadPdfError, Pdf};
use std::sync::Arc;
fn open_options() -> craft_pdf::OpenOptions {
    // The render API can also receive buffers directly, beyond the editor's
    // file admission limit. Preserve the viewer's existing 1 GiB use case.
    craft_pdf::OpenOptions { max_input_bytes: 1 << 30, ..Default::default() }
}
pub(crate) fn open(bytes: Arc<Vec<u8>>, password: Option<&str>) -> Result<Pdf, OpenError> {
    use LoadPdfError::{Decryption, Invalid};
    use craft_pdf::OpenError::{BackendPanic, Load};
    let err = match craft_pdf::open_with_options(bytes, password, &open_options()) {
        Ok(pdf) => return Ok(pdf),
        Err(Load(Decryption(DecryptionError::PasswordProtected))) if password.is_none() => OpenError::NeedsPassword,
        Err(Load(Decryption(DecryptionError::PasswordProtected))) => OpenError::WrongPassword,
        Err(Load(Decryption(mode))) => OpenError::Unsupported(format!("encryption not supported: {mode:?}")),
        Err(Load(Invalid)) => OpenError::Invalid("no readable page tree or cross-reference data was found".into()),
        Err(BackendPanic) => OpenError::Invalid("the parser crashed".into()),
        Err(error) => OpenError::Invalid(error.to_string()),
    };
    Err(err)
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewer_policy_allows_one_gib_and_rejects_larger_inputs() {
        let size = 1usize << 30;
        assert!(craft_pdf::check_input_size(size).is_err());
        assert!(craft_pdf::check_input_size_with(size, &open_options()).is_ok());
        assert!(craft_pdf::check_input_size_with(size + 1, &open_options()).is_err());
    }
}
