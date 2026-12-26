//! Deterministic operation counts for the layout scaling tests.

#[cfg(test)]
use std::cell::Cell;

#[cfg(test)]
thread_local! {
    static ACTIVE_COUNT: Cell<Option<u64>> = const { Cell::new(None) };
}

#[cfg(not(test))]
#[inline(always)]
pub(crate) fn steps(_: usize) {}

#[cfg(test)]
pub(crate) fn steps(n: usize) {
    ACTIVE_COUNT.with(|count| {
        if let Some(total) = count.get() {
            count.set(Some(total.saturating_add(n as u64)));
        }
    });
}

#[cfg(test)]
pub(crate) fn count(f: impl FnOnce()) -> u64 {
    struct Scope(Option<u64>);

    impl Drop for Scope {
        fn drop(&mut self) {
            let previous = self.0;
            ACTIVE_COUNT.with(|count| {
                let elapsed = count.get().unwrap_or(0);
                count.set(previous.map(|total| total.saturating_add(elapsed)));
            });
        }
    }

    let _scope = Scope(ACTIVE_COUNT.replace(Some(0)));
    f();
    ACTIVE_COUNT.get().unwrap_or(0)
}
