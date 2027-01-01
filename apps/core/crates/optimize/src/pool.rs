//! Run independent image transforms with a fixed upper bound on worker count.
//! The caller owns progress reporting and the only copy of the output slots.
use crate::OptimizeError;
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc::{RecvTimeoutError, sync_channel},
    },
    thread,
    time::Duration,
};
const MAX_WORKERS: usize = 8;

enum WorkerStartup {
    NoWorker,
    Running,
}

enum WorkOutcome<R> {
    Completed(R),
    Panicked,
}

impl<R> WorkOutcome<R> {
    fn value(self) -> Option<R> {
        match self {
            Self::Completed(result) => Some(result),
            Self::Panicked => None,
        }
    }
}

enum WorkSlot<R> {
    Waiting,
    Finished(WorkOutcome<R>),
}

pub fn give_way_to_other_programs() {
    #[cfg(not(target_arch = "wasm32"))]
    drop(thread_priority::set_current_thread_priority(thread_priority::ThreadPriority::Min));
}
pub(crate) fn workers(request: Option<usize>) -> usize {
    if cfg!(target_arch = "wasm32") {
        return 1;
    }
    request.unwrap_or_else(|| thread::available_parallelism().map_or(1, |cores| usize::from(cores) / 2)).clamp(1, MAX_WORKERS)
}

pub(crate) fn map<T: Sync, R: Send>(
    items: &[T],
    requested: usize,
    work: impl Fn(&T) -> R + Sync,
    tick: &mut dyn FnMut(usize) -> bool,
) -> Result<Vec<Option<R>>, OptimizeError> {
    let count = workers(Some(requested)).min(items.len());
    let run = |item: &T| match catch_unwind(AssertUnwindSafe(|| work(item))) {
        Ok(value) => WorkOutcome::Completed(value),
        Err(_) => WorkOutcome::Panicked,
    };
    let sequential = |tick: &mut dyn FnMut(usize) -> bool| {
        items.iter().enumerate().map(|(i, item)| if tick(i) { Ok(run(item).value()) } else { Err(OptimizeError::Cancelled) }).collect()
    };
    if count < 2 {
        return sequential(tick);
    }
    // A bounded mailbox prevents an unresponsive consumer from accumulating
    // an additional queue of decoded images. Dropping the receiver cancels work.
    let cursor = AtomicUsize::new(0);
    thread::scope(|scope| {
        let (send, receive) = sync_channel(count);
        let mut startup = WorkerStartup::NoWorker;
        for slot in 0..count {
            let (publish, index, process) = (send.clone(), &cursor, &run);
            let task = move || {
                give_way_to_other_programs();
                loop {
                    let i = index.fetch_add(1, Ordering::Relaxed);
                    let Some(input) = items.get(i) else {
                        break;
                    };
                    if publish.send((i, process(input))).is_err() {
                        break;
                    }
                }
            };
            if thread::Builder::new().name(format!("skaf-image-{slot}")).spawn_scoped(scope, task).is_ok() {
                startup = WorkerStartup::Running;
            }
        }
        drop(send);
        if matches!(startup, WorkerStartup::NoWorker) {
            return sequential(tick);
        }
        let mut results: Vec<_> = std::iter::repeat_with(|| WorkSlot::Waiting).take(items.len()).collect();
        let mut ready = 0;
        while ready < items.len() {
            if !tick(ready) {
                return Err(OptimizeError::Cancelled);
            }
            match receive.recv_timeout(Duration::from_millis(75)) {
                Ok((pos, output)) => {
                    results[pos] = WorkSlot::Finished(output);
                    ready += 1;
                }
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        Ok(results
            .into_iter()
            .map(|slot| match slot {
                WorkSlot::Waiting => None,
                WorkSlot::Finished(output) => output.value(),
            })
            .collect())
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    #[test]
    fn results_keep_their_order_whatever_finishes_first() {
        let items: Vec<u64> = (0..200).collect();
        let out = map(
            &items,
            4,
            |i| {
                // The early ones finish last.
                std::thread::sleep(Duration::from_micros(200u64.saturating_sub(*i)));
                i * 2
            },
            &mut |_| true,
        )
        .unwrap();
        assert_eq!(out, items.iter().map(|i| Some(i * 2)).collect::<Vec<_>>());
    }

    #[test]
    fn one_worker_does_them_in_order_on_this_thread() {
        let here = std::thread::current().id();
        let order = Mutex::new(Vec::new());
        let mut ticks = Vec::new();
        map(
            &[1, 2, 3],
            1,
            |i| {
                assert_eq!(std::thread::current().id(), here);
                order.lock().unwrap().push(*i);
            },
            &mut |done| {
                ticks.push(done);
                true
            },
        )
        .unwrap();
        assert_eq!(*order.lock().unwrap(), [1, 2, 3]);
        assert_eq!(ticks, [0, 1, 2]);
    }

    #[test]
    fn several_workers_share_the_work() {
        let threads = Mutex::new(std::collections::HashSet::new());
        map(
            &[0; 64],
            4,
            |_| {
                threads.lock().unwrap().insert(std::thread::current().id());
                std::thread::sleep(Duration::from_millis(5));
            },
            &mut |_| true,
        )
        .unwrap();
        assert!(threads.lock().unwrap().len() > 1, "it really ran on more than one");
    }

    #[test]
    fn stopping_stops_and_says_so() {
        let ran = AtomicUsize::new(0);
        let r = map(
            &[0; 500],
            4,
            |_| {
                ran.fetch_add(1, Ordering::Relaxed);
                std::thread::sleep(Duration::from_millis(1));
            },
            &mut |done| done < 8,
        );
        assert!(matches!(r, Err(OptimizeError::Cancelled)));
        assert!(ran.load(Ordering::Relaxed) < 500, "the rest never started");
    }

    /// Cancel is heard while every thread is busy with something long, not only between items.
    #[test]
    fn a_stop_gets_through_while_every_thread_is_busy() {
        let mut asked_while_busy = 0;
        map(&[0; 2], 2, |_| std::thread::sleep(Duration::from_millis(600)), &mut |done| {
            if done == 0 {
                asked_while_busy += 1;
            }
            true
        })
        .unwrap();
        assert!(asked_while_busy >= 3, "asked {asked_while_busy} times before anything finished");

        let started = std::time::Instant::now();
        let mut asked = 0;
        let r = map(&[0; 4], 2, |_| std::thread::sleep(Duration::from_millis(400)), &mut |_| {
            asked += 1;
            asked < 3
        });
        assert!(matches!(r, Err(OptimizeError::Cancelled)));
        assert!(started.elapsed() < Duration::from_millis(1500), "the items not started never ran");
    }

    #[test]
    fn an_item_that_panics_is_left_alone_and_the_rest_are_done() {
        let items: Vec<u32> = (0..32).collect();
        let out = map(
            &items,
            4,
            |i| {
                assert_ne!(*i, 7, "this one panics");
                *i
            },
            &mut |_| true,
        )
        .unwrap();
        for (i, got) in out.iter().enumerate() {
            assert_eq!(*got, (i != 7).then_some(i as u32), "item {i}");
        }
    }

    /// The workers give way, and the thread that asked keeps its own priority.
    #[cfg(windows)]
    #[test]
    fn workers_give_way_to_other_programs() {
        use thread_priority::get_current_thread_priority;
        let here = get_current_thread_priority().unwrap();
        let theirs = Mutex::new(Vec::new());
        map(
            &[0; 8],
            2,
            |_| {
                theirs.lock().unwrap().push(get_current_thread_priority().unwrap());
                std::thread::sleep(Duration::from_millis(2));
            },
            &mut |_| true,
        )
        .unwrap();
        assert_eq!(get_current_thread_priority().unwrap(), here);
        let theirs = theirs.into_inner().unwrap();
        assert_eq!(theirs.len(), 8);
        assert!(theirs.iter().all(|p| *p != here), "{theirs:?} against {here:?}");
    }

    #[test]
    fn explicit_thread_requests_obey_the_worker_budget() {
        assert_eq!(workers(Some(usize::MAX)), if cfg!(target_arch = "wasm32") { 1 } else { MAX_WORKERS });
        let output = map(
            &[0u8, 1, 2],
            1,
            |&n| {
                assert_ne!(n, 1);
                n
            },
            &mut |_| true,
        )
        .unwrap();
        assert_eq!(output, [Some(0), None, Some(2)]);
    }

    #[test]
    fn nothing_to_do_is_fine() {
        let none: [u8; 0] = [];
        assert!(map(&none, 4, |_| 1, &mut |_| true).unwrap().is_empty());
        assert_eq!(map(&[5], 4, |i| *i, &mut |_| true).unwrap(), [Some(5)]);
    }

    #[test]
    fn the_web_and_small_machines_get_a_sensible_count() {
        assert_eq!(workers(Some(3)), if cfg!(target_arch = "wasm32") { 1 } else { 3 });
        assert_eq!(workers(Some(0)), 1, "never none");
        let picked = workers(None);
        assert!((1..=MAX_WORKERS).contains(&picked), "{picked}");
    }
}
