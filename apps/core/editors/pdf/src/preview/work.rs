//! Track the last submitted queue and distinguish visible errors from deferred retry.
use super::RenderRequest;

#[derive(Default)]
pub(super) struct RenderWork {
    queue: Queue,
    failures: Vec<Failure>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_active_failure_waits_for_navigation_before_retrying() {
        let first = RenderRequest::default();
        let second = RenderRequest { page: 1, ..first };
        let mut work = RenderWork::default();
        work.fail(first, None);
        work.activate_page(first);
        assert!(!work.failed(first));

        work.fail(first, Some("render failed".into()));
        work.activate_page(first);
        assert!(work.failed(first));
        assert_eq!(work.error(), Some("render failed"));

        work.activate_page(second);
        assert!(work.failed(first));
        assert!(work.error().is_none());

        work.activate_page(first);
        assert!(!work.failed(first));
    }

    #[test]
    fn render_queue_sends_a_cancellation_only_after_submission() {
        let mut work = RenderWork::default();
        let request = RenderRequest::default();
        assert_eq!(work.update_queue(Vec::new()), None);
        assert_eq!(work.update_queue(vec![request]), Some(vec![request]));
        assert_eq!(work.update_queue(vec![request]), None);
        assert_eq!(work.update_queue(Vec::new()), Some(Vec::new()));
        assert_eq!(work.update_queue(Vec::new()), None);
    }
}

#[derive(Default)]
enum Queue {
    #[default]
    Idle,
    Submitted(Vec<RenderRequest>),
}

enum Failure {
    Background(RenderRequest),
    ActivePage {
        request: RenderRequest,
        message: String,
    },
}

impl Failure {
    fn request(&self) -> RenderRequest {
        match self {
            Self::Background(request) | Self::ActivePage { request, .. } => *request,
        }
    }
}

impl RenderWork {
    pub(super) fn activate_page(&mut self, main: RenderRequest) {
        self.failures.retain_mut(|failure| match failure {
            Failure::Background(request) => *request != main,
            Failure::ActivePage { request, .. } if *request != main => {
                *failure = Failure::Background(*request);
                true
            }
            Failure::ActivePage { .. } => true,
        });
    }

    pub(super) fn fail(&mut self, request: RenderRequest, active_error: Option<String>) {
        if let Some(message) = active_error {
            let failed = Failure::ActivePage { request, message };
            if let Some(previous) = self
                .failures
                .iter_mut()
                .find(|failure| failure.request() == request)
            {
                *previous = failed;
            } else {
                self.failures.push(failed);
            }
        } else if !self.failed(request) {
            self.failures.push(Failure::Background(request));
        }
    }

    pub(super) fn clear_active_error(&mut self) {
        for failure in &mut self.failures {
            if let Failure::ActivePage { request, .. } = failure {
                *failure = Failure::Background(*request);
            }
        }
    }

    pub(super) fn error(&self) -> Option<&str> {
        self.failures.iter().find_map(|failure| match failure {
            Failure::ActivePage { message, .. } => Some(message.as_str()),
            Failure::Background(_) => None,
        })
    }

    pub(super) fn failed(&self, request: RenderRequest) -> bool {
        self.failures
            .iter()
            .any(|failure| failure.request() == request)
    }

    pub(super) fn retain_failures(&mut self, keep: impl Fn(RenderRequest) -> bool) {
        self.failures.retain(|failure| keep(failure.request()));
    }

    pub(super) fn queued(&self) -> &[RenderRequest] {
        match &self.queue {
            Queue::Idle => &[],
            Queue::Submitted(requests) => requests,
        }
    }

    pub(super) fn update_queue(
        &mut self,
        desired: Vec<RenderRequest>,
    ) -> Option<Vec<RenderRequest>> {
        if desired.as_slice() == self.queued() {
            return None;
        }
        self.queue = if desired.is_empty() {
            Queue::Idle
        } else {
            Queue::Submitted(desired.clone())
        };
        Some(desired)
    }
}
