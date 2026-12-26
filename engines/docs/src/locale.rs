use std::sync::{Arc, Mutex, OnceLock, PoisonError};

static SYSTEM_LOCALE: OnceLock<Box<str>> = OnceLock::new();

/// Set the system numeral locale once. Desktop hosts call this when initializing the engine.
pub fn set_system_locale(tag: &str) {
    SYSTEM_LOCALE.get_or_init(|| tag.into());
}

/// The locale reported by the host, if available.
pub fn system_locale() -> Option<&'static str> {
    Some(SYSTEM_LOCALE.get()?)
}

#[derive(Default)]
struct FieldErrors {
    page_reference: Option<Arc<str>>,
    reference: Option<Arc<str>>,
}

static FIELD_ERRORS: Mutex<FieldErrors> = Mutex::new(FieldErrors { page_reference: None, reference: None });

type FieldError = fn(&mut FieldErrors) -> &mut Option<Arc<str>>;

fn update(field: FieldError, value: &str) {
    let mut errors = FIELD_ERRORS.lock().unwrap_or_else(PoisonError::into_inner);
    let slot = field(&mut errors);
    if slot.as_deref() != Some(value) {
        slot.replace(value.into());
    }
}

fn get(field: FieldError) -> Option<Arc<str>> {
    field(&mut FIELD_ERRORS.lock().unwrap_or_else(PoisonError::into_inner)).clone()
}

/// Set the localized output for a page reference whose bookmark is missing.
pub fn set_bookmark_error(text: &str) {
    update(|errors| &mut errors.page_reference, text);
}

pub(crate) fn bookmark_error() -> Option<Arc<str>> {
    get(|errors| &mut errors.page_reference)
}

/// Set the localized output for a REF field whose bookmark is missing.
pub fn set_reference_error(text: &str) {
    update(|errors| &mut errors.reference, text);
}

pub(crate) fn reference_error() -> Option<Arc<str>> {
    get(|errors| &mut errors.reference)
}
