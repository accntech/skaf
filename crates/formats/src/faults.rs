//! Scoped test hooks for import, clipboard and export error handling.
use std::cell::Cell;

#[derive(Clone, Copy)]
enum Failure {
    Always(&'static str),
    Once { remaining: usize, message: &'static str },
}

thread_local! {
    static ACTIVE: Cell<Option<Failure>> = const { Cell::new(None) };
}

pub(super) fn take_shared_error() -> Option<String> {
    match ACTIVE.get()? {
        Failure::Always(message) => Some(message.into()),
        Failure::Once { remaining: 0, message } => {
            ACTIVE.set(None);
            Some(message.into())
        }
        Failure::Once { remaining, message } => {
            ACTIVE.set(Some(Failure::Once { remaining: remaining - 1, message }));
            None
        }
    }
}

struct Restore(Option<Failure>);

impl Drop for Restore {
    fn drop(&mut self) {
        ACTIVE.set(self.0);
    }
}

#[doc(hidden)]
pub fn with_shared_conversion_error<T>(message: &'static str, action: impl FnOnce() -> T) -> T {
    let _scope = Restore(ACTIVE.replace(Some(Failure::Always(message))));
    action()
}

#[doc(hidden)]
pub fn with_shared_conversion_error_after<T>(skip: usize, message: &'static str, action: impl FnOnce() -> T) -> T {
    let _scope = Restore(ACTIVE.replace(Some(Failure::Once { remaining: skip, message })));
    action()
}

#[test]
fn nested_failures_resume_the_outer_countdown() {
    with_shared_conversion_error_after(1, "outer", || {
        assert_eq!(take_shared_error(), None);
        with_shared_conversion_error("inner", || {
            assert_eq!(take_shared_error().as_deref(), Some("inner"));
            assert_eq!(take_shared_error().as_deref(), Some("inner"));
        });
        assert_eq!(take_shared_error().as_deref(), Some("outer"));
        assert_eq!(take_shared_error(), None);
    });
}
