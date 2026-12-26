//! Keep the original typed conflict visible through a cleanup or access error.
use super::*;
use std::error::Error as StdError;

#[derive(Debug, thiserror::Error)]
#[error("{cause}. {detail}")]
struct Diagnostic {
    #[source]
    cause: Error,
    detail: String,
    explained: bool,
}

fn chain<'a>(err: &'a Error) -> impl Iterator<Item = &'a (dyn StdError + 'static)> {
    let initial: &(dyn StdError + 'static) = err;
    std::iter::successors(Some(initial), |&cause| {
        if let Some(wrapper) = cause.downcast_ref::<Error>() { wrapper.get_ref().map(|e| e as &dyn StdError) } else { cause.source() }
    })
    .take(64)
}
pub(in crate::io) fn has_error<T: StdError + 'static>(err: &Error) -> bool {
    chain(err).skip(1).any(|cause| cause.is::<T>())
}
fn wrap(cause: Error, detail: String, explained: bool) -> Error {
    Error::new(cause.kind(), Diagnostic { cause, detail, explained })
}
pub(super) fn guided(reason: Error, issue: &str) -> Error {
    let hint = if cfg!(target_os = "macos") {
        "check access under System Settings › Privacy & Security › Files and Folders"
    } else {
        "check your folder permissions"
    };
    wrap(reason, format!("{issue} Choose Save As to use a different folder or {hint}."), true)
}
pub(super) fn explain(failure: Error) -> Error {
    if cfg!(target_os = "macos")
        && failure.kind() == ErrorKind::PermissionDenied
        && !chain(&failure).any(|e| e.downcast_ref::<Diagnostic>().is_some_and(|d| d.explained))
    {
        guided(failure, "macOS may have restricted access to this folder.")
    } else {
        failure
    }
}
pub(super) fn attach_cleanup_error(cause: Error, detail: &str) -> Error {
    wrap(cause, detail.into(), false)
}
pub(super) fn attach_leftover_dir(cause: Error, dir: Option<&Path>) -> Error {
    if let Some(path) = dir { wrap(cause, format!("Temporary folder remains at {}", path.display()), false) } else { cause }
}
pub(super) fn both_copies_left_error(cause: Error, rollback: Error, prior: &Path, new: &Path) -> Error {
    wrap(
        cause,
        format!("Failed while restoring the previous file from {} ({rollback}). The updated copy remains at {}", prior.display(), new.display()),
        false,
    )
}
