//! Per-thread instrumentation for complexity tests. Production builds omit the counters.

#[cfg(any(test, feature = "test-support"))]
mod instrumentation {
    use std::cell::Cell;

    #[derive(Default, Clone, Copy)]
    struct Metrics {
        steps: u64,
        anchors: usize,
    }

    thread_local! {
        static TOTALS: Cell<Metrics> = Cell::default();
    }

    pub fn steps(n: usize) {
        TOTALS.update(|mut totals| {
            totals.steps = totals.steps.saturating_add(n as u64);
            totals
        });
    }

    pub(crate) fn text_box_anchor_visit() {
        TOTALS.update(|mut totals| {
            totals.anchors = totals.anchors.saturating_add(1);
            totals
        });
    }

    fn measure(action: impl FnOnce()) -> Metrics {
        let start = TOTALS.get();
        action();
        let end = TOTALS.get();
        Metrics { steps: end.steps.saturating_sub(start.steps), anchors: end.anchors.saturating_sub(start.anchors) }
    }

    pub fn count(action: impl FnOnce()) -> u64 {
        measure(action).steps
    }

    pub fn count_text_box_anchor_visits(action: impl FnOnce()) -> usize {
        measure(action).anchors
    }
}

#[cfg(any(test, feature = "test-support"))]
pub use instrumentation::*;
#[cfg(not(any(test, feature = "test-support")))]
#[inline]
pub fn steps(_: usize) {}
