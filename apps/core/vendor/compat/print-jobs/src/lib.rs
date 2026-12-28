//! Job dispatch used by the print spooler.
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, MutexGuard},
};

type Job = Box<dyn FnOnce() + Send>;

pub trait Jobs: Send + Sync {
    fn spawn(&self, name: &str, job: Job);
}

#[derive(Default)]
pub struct InlineJobs;

impl Jobs for InlineJobs {
    fn spawn(&self, _: &str, job: Job) {
        job();
    }
}

#[derive(Default)]
pub struct ThreadJobs;

impl Jobs for ThreadJobs {
    fn spawn(&self, name: &str, job: Job) {
        let pending = Arc::new(Mutex::new(Some(job)));
        let worker = Arc::clone(&pending);
        let result = std::thread::Builder::new()
            .name(name.replace('\0', "_"))
            .spawn(move || {
                let job = lock(&worker).take();
                if let Some(job) = job {
                    job();
                }
            });
        if result.is_err() {
            // Give the job a chance to signal completion when the OS could
            // not start a worker.
            let job = lock(&pending).take();
            if let Some(job) = job {
                job();
            }
        }
    }
}

#[derive(Default)]
pub struct ManualJobs {
    queue: Mutex<VecDeque<Job>>,
}

impl ManualJobs {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn run_next(&self) -> bool {
        let job = lock(&self.queue).pop_front();
        if let Some(job) = job {
            job();
            true
        } else {
            false
        }
    }

    pub fn run_all(&self) -> usize {
        std::iter::from_fn(|| self.run_next().then_some(())).count()
    }

    pub fn waiting(&self) -> usize {
        lock(&self.queue).len()
    }
}

impl Jobs for ManualJobs {
    fn spawn(&self, _: &str, job: Job) {
        lock(&self.queue).push_back(job);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn queued_job_can_submit_another_without_holding_the_queue() {
        let queue = Arc::new(ManualJobs::new());
        let (events, drain) = mpsc::channel();
        let owner = queue.clone();
        queue.spawn(
            "first",
            Box::new(move || {
                assert!(events.send(1).is_ok());
                owner.spawn("last", Box::new(move || assert!(events.send(3).is_ok())));
            }),
        );
        let (second, delivered) = mpsc::channel();
        queue.spawn("next", Box::new(move || assert!(second.send(()).is_ok())));
        assert_eq!(queue.waiting(), 2);
        assert!(queue.run_next());
        assert!(queue.run_next());
        assert_eq!(delivered.try_recv(), Ok(()));
        assert_eq!(queue.run_all(), 1);
        assert_eq!(drain.try_iter().collect::<Vec<_>>(), [1, 3]);
    }
}
