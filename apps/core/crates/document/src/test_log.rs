//! Test-only warning capture. Discard messages immediately outside a capture scope.
use std::cell::RefCell;
use std::sync::Once;

thread_local! {
    static SCOPES: RefCell<Vec<Vec<String>>> = const { RefCell::new(Vec::new()) };
}

struct Recorder;

impl log::Log for Recorder {
    fn enabled(&self, meta: &log::Metadata<'_>) -> bool {
        meta.level() <= log::Level::Warn && SCOPES.with_borrow(|stack| !stack.is_empty())
    }

    fn log(&self, event: &log::Record<'_>) {
        if self.enabled(event.metadata()) {
            let line = event.args().to_string();
            SCOPES.with_borrow_mut(|stack| {
                for target in stack {
                    target.push(line.clone());
                }
            });
        }
    }

    fn flush(&self) {}
}

struct Scope;

impl Drop for Scope {
    fn drop(&mut self) {
        SCOPES.with_borrow_mut(Vec::pop);
    }
}

pub fn warnings<T>(action: impl FnOnce() -> T) -> (T, Vec<String>) {
    static START: Once = Once::new();
    START.call_once(|| {
        if log::set_logger(&Recorder).is_ok() {
            log::set_max_level(log::LevelFilter::Warn);
        }
    });
    SCOPES.with_borrow_mut(|stack| stack.push(Vec::new()));
    let _scope = Scope;
    let value = action();
    let lines = SCOPES.with_borrow_mut(|stack| stack.last_mut().map(std::mem::take).unwrap_or_default());
    (value, lines)
}

#[test]
fn nested_capture_is_isolated() {
    let (((), child), parent) = warnings(|| {
        log::warn!("outer");
        warnings(|| log::warn!("inner"))
    });
    assert_eq!(child, ["inner"]);
    assert_eq!(parent, ["outer", "inner"]);
}
