//! Schedule visible pages by current rank. Both pending jobs and completed
//! frames are re-keyed on a viewport change. Priorities remain unique.
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
#[cfg(any(test, not(target_arch = "wasm32")))]
use std::time::Duration;

use super::{RenderRequest, RenderedPage, RequestKind, Tile, lock};

const RESULT_BYTES: usize = 32 * 1024 * 1024;
const RESULT_COUNT: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Key {
    page: usize,
    kind: RequestKind,
    tile: Option<Tile>,
    scale: u32,
    tag: u64,
    preview: bool,
}

impl From<RenderRequest> for Key {
    fn from(RenderRequest { scale, page, tile, tag, kind, preview }: RenderRequest) -> Self {
        Key { scale: scale.to_bits(), tile, page, tag, preview, kind }
    }
}
impl Key {
    fn render(self) -> RenderRequest {
        let Key { page, tile, tag, kind, scale, preview } = self;
        RenderRequest { scale: f32::from_bits(scale), tile, page, tag, kind, preview }
    }
}
type Token = Arc<AtomicBool>;
struct Frame {
    image: RenderedPage,
    cost: usize,
    tokens: Vec<Token>,
}
impl Frame {
    fn current(&self) -> bool {
        !self.tokens.iter().any(|t| !t.load(Ordering::Acquire))
    }
    #[cfg(any(test, not(target_arch = "wasm32")))]
    fn wrap(image: RenderedPage, tokens: Vec<Token>) -> Self {
        let mut cost = std::mem::size_of::<Self>() + tokens.capacity() * std::mem::size_of::<Token>();
        cost = cost
            .saturating_add(image.rgba.byte_capacity())
            .saturating_add(image.bgra.capacity())
            .saturating_add(image.error.as_ref().map_or(0, String::capacity));
        if let Some(t) = &image.text {
            cost = cost
                .saturating_add(std::mem::size_of_val(t.as_ref()))
                .saturating_add(t.line_of.capacity() * std::mem::size_of::<u32>())
                .saturating_add(t.space_before.capacity())
                .saturating_add(t.glyphs.capacity() * std::mem::size_of::<crate::TextGlyph>());
            cost = t.glyphs.iter().fold(cost, |n, g| n.saturating_add(g.text.capacity()));
        }
        Frame { image, cost, tokens }
    }
}
/// A running request keeps its identity even when it leaves the viewport. If
/// demand returns before cancellation, the same worker still owns the request.
#[derive(Clone, Copy)]
enum RequestState {
    Queued(usize),
    Running { rank: Option<usize> },
    Buffered(usize),
    Delivered(usize),
}

impl RequestState {
    fn rank(self) -> Option<usize> {
        match self {
            Self::Queued(rank) | Self::Buffered(rank) | Self::Delivered(rank) => Some(rank),
            Self::Running { rank } => rank,
        }
    }
}

enum State {
    Open(OpenQueue),
    Closed,
}

#[derive(Default)]
struct OpenQueue {
    requests: HashMap<Key, RequestState>,
    ready: BTreeMap<usize, Key>,
    results: BTreeMap<usize, Frame>,
    bytes: usize,
}

impl OpenQueue {
    fn rank(&self, key: Key) -> Option<usize> {
        self.requests.get(&key).and_then(|state| state.rank())
    }

    fn reorder(&mut self, mut next: Self) -> Vec<RenderRequest> {
        let mut stale = Vec::new();
        for (&key, state) in &self.requests {
            if !matches!(state, RequestState::Running { .. }) {
                continue;
            }
            let rank = next.rank(key);
            if let Some(rank) = rank {
                next.ready.remove(&rank);
            } else {
                stale.push(key.render());
            }
            next.requests.insert(key, RequestState::Running { rank });
        }
        for frame in std::mem::take(&mut self.results).into_values() {
            if let Some(rank) = next.rank(frame.image.request.into())
                && frame.current()
            {
                next.hold(rank, frame);
            }
        }
        *self = next;
        stale
    }

    fn activate(&mut self) -> Option<RenderRequest> {
        let (rank, key) = self.ready.pop_first()?;
        self.requests.insert(key, RequestState::Running { rank: Some(rank) });
        Some(key.render())
    }

    fn finish(&mut self, key: Key) {
        match self.requests.get(&key) {
            Some(RequestState::Running { rank: Some(rank) }) => {
                self.requests.insert(key, RequestState::Delivered(*rank));
            }
            Some(RequestState::Running { rank: None }) => {
                self.requests.remove(&key);
            }
            _ => {}
        }
    }

    fn retry(&mut self, key: Key) {
        match self.rank(key) {
            Some(rank) if !self.results.contains_key(&rank) => {
                self.requests.insert(key, RequestState::Queued(rank));
                self.ready.insert(rank, key);
            }
            None => {
                self.requests.remove(&key);
            }
            Some(_) => {}
        }
    }

    fn hold(&mut self, rank: usize, frame: Frame) {
        self.requests.insert(frame.image.request.into(), RequestState::Buffered(rank));
        self.bytes = self.bytes.saturating_add(frame.cost);
        self.ready.remove(&rank);
        if let Some(replaced) = self.results.insert(rank, frame) {
            self.bytes = self.bytes.saturating_sub(replaced.cost);
        }
    }

    fn next(&mut self) -> Option<RenderedPage> {
        while let Some((rank, frame)) = self.results.pop_first() {
            self.bytes = self.bytes.saturating_sub(frame.cost);
            let key = frame.image.request.into();
            if frame.current() {
                self.requests.insert(key, RequestState::Delivered(rank));
                return Some(frame.image);
            }
            self.retry(key);
        }
        None
    }
}
pub(super) struct WorkQueue {
    state: Mutex<State>,
    changed: Condvar,
    max_bytes: usize,
    max_count: usize,
}
impl Default for WorkQueue {
    fn default() -> Self {
        Self { state: Mutex::new(State::Open(OpenQueue::default())), changed: Condvar::default(), max_bytes: RESULT_BYTES, max_count: RESULT_COUNT }
    }
}
impl WorkQueue {
    pub(super) fn replace(&self, requests: Vec<RenderRequest>) -> Vec<RenderRequest> {
        let mut next = OpenQueue { requests: HashMap::with_capacity(requests.len()), ..Default::default() };
        for (rank, request) in requests.into_iter().enumerate() {
            let key = Key::from(request);
            if let std::collections::hash_map::Entry::Vacant(entry) = next.requests.entry(key) {
                entry.insert(RequestState::Queued(rank));
                next.ready.insert(rank, key);
            }
        }
        let mut state = lock(&self.state);
        let State::Open(queue) = &mut *state else { return vec![] };
        let stale = queue.reorder(next);
        drop(state);
        self.changed.notify_all();
        stale
    }
    pub(super) fn pop(&self) -> Option<RenderRequest> {
        let mut state = lock(&self.state);
        let State::Open(queue) = &mut *state else { return None };
        if queue.results.len() >= self.max_count || queue.bytes >= self.max_bytes {
            return None;
        }
        queue.activate()
    }
    pub(super) fn finish_inline(&self, req: RenderRequest) {
        if let State::Open(queue) = &mut *lock(&self.state) {
            queue.finish(req.into());
        }
    }
}
#[cfg(any(test, not(target_arch = "wasm32")))]
impl WorkQueue {
    pub(super) fn cancel_obsolete(&self, req: RenderRequest) -> bool {
        let mut state = lock(&self.state);
        let State::Open(queue) = &mut *state else { return true };
        let key = req.into();
        if queue.rank(key).is_some() {
            return false;
        }
        queue.finish(key);
        true
    }
    pub(super) fn retry(&self, req: RenderRequest) {
        if let State::Open(queue) = &mut *lock(&self.state) {
            queue.retry(req.into());
        }
        self.changed.notify_all();
    }
    #[cfg(test)]
    pub(super) fn send(&self, page: RenderedPage) -> Result<(), ()> {
        self.send_valid_with_tokens(page, vec![])
    }
    pub(super) fn send_valid(&self, page: RenderedPage, token: Option<Token>) -> Result<(), ()> {
        self.send_valid_with_tokens(page, Vec::from_iter(token))
    }
    pub(super) fn send_valid_with_tokens(&self, page: RenderedPage, tokens: Vec<Token>) -> Result<(), ()> {
        self.publish(Frame::wrap(page, tokens), false)
    }
    pub(super) fn abandon(&self, page: RenderedPage) {
        let _ = self.publish(Frame::wrap(page, vec![]), true);
    }
    fn publish(&self, frame: Frame, evict: bool) -> Result<(), ()> {
        let key = frame.image.request.into();
        let mut state = lock(&self.state);
        let result = loop {
            let State::Open(queue) = &mut *state else { break Err(()) };
            let Some(rank) = queue.rank(key) else {
                queue.finish(key);
                break Ok(());
            };
            if !frame.current() {
                queue.retry(key);
                break Ok(());
            }
            if queue.results.is_empty() || (queue.results.len() < self.max_count && frame.cost <= self.max_bytes.saturating_sub(queue.bytes)) {
                queue.hold(rank, frame);
                break Ok(());
            }
            if evict {
                if let Some((_, old)) = queue.results.pop_last() {
                    queue.bytes = queue.bytes.saturating_sub(old.cost);
                    queue.retry(old.image.request.into());
                }
            } else {
                // Generation invalidation can arrive without a queue event.
                state = self.changed.wait_timeout(state, Duration::from_millis(25)).unwrap_or_else(std::sync::PoisonError::into_inner).0;
            }
        };
        drop(state);
        self.changed.notify_all();
        result
    }
}

pub(super) struct ResultReceiver(pub(super) Arc<WorkQueue>);
impl ResultReceiver {
    pub(super) fn try_recv(&self) -> Result<RenderedPage, std::sync::mpsc::TryRecvError> {
        use std::sync::mpsc::TryRecvError::*;
        let mut state = lock(&self.0.state);
        let received = match &mut *state {
            State::Open(queue) => queue.next().ok_or(Empty),
            State::Closed => Err(Disconnected),
        };
        drop(state);
        self.0.changed.notify_all();
        received
    }
    #[cfg(test)]
    pub(super) fn recv_timeout(&self, timeout: Duration) -> Result<RenderedPage, std::sync::mpsc::RecvTimeoutError> {
        use std::sync::mpsc::RecvTimeoutError::*;
        let start = std::time::Instant::now();
        let mut s = lock(&self.0.state);
        loop {
            let State::Open(queue) = &mut *s else { return Err(Disconnected) };
            if let Some(image) = queue.next() {
                drop(s);
                self.0.changed.notify_all();
                return Ok(image);
            }
            let remaining = timeout.checked_sub(start.elapsed()).ok_or(Timeout)?;
            s = self.0.changed.wait_timeout(s, remaining).unwrap_or_else(std::sync::PoisonError::into_inner).0;
        }
    }
}
impl Drop for ResultReceiver {
    fn drop(&mut self) {
        let mut s = lock(&self.0.state);
        let old = std::mem::replace(&mut *s, State::Closed);
        drop(s);
        self.0.changed.notify_all();
        drop(old);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::Pixels;

    fn buffered(q: &WorkQueue) -> (usize, usize) {
        match &*lock(&q.state) {
            State::Open(queue) => (queue.results.len(), queue.bytes),
            State::Closed => (0, 0),
        }
    }

    fn req(page: usize) -> RenderRequest {
        RenderRequest { page, scale: 1.0, ..Default::default() }
    }

    fn page(req: RenderRequest, bytes: usize) -> RenderedPage {
        RenderedPage {
            request: req,
            width: 1,
            height: 1,
            rgba: Pixels::from(vec![0u32; bytes / 4]),
            bgra: Vec::new(),
            error: None,
            text: None,
            warnings: Vec::new(),
            millis: 0,
        }
    }

    #[test]
    fn replacing_demands_deduplicates_active_and_completed_then_allows_eviction_retry() {
        let q = Arc::new(WorkQueue::default());
        let recv = ResultReceiver(q.clone());
        q.replace(vec![req(0), req(0), req(1)]);
        assert_eq!(q.pop(), Some(req(0)));
        q.replace(vec![req(0), req(1)]);
        assert_eq!(q.pop(), Some(req(1)));
        q.send(page(req(0), 4)).unwrap();
        q.replace(vec![req(0), req(1)]);
        assert!(q.pop().is_none());
        assert_eq!(recv.try_recv().unwrap().request, req(0));
        q.replace(vec![req(1)]);
        q.send(page(req(1), 4)).unwrap();
        q.replace(vec![req(0)]);
        assert!(recv.try_recv().is_err(), "obsolete completion released before delivery");
        assert_eq!(q.pop(), Some(req(0)), "evicted UI textures can request the same key again");
    }

    #[test]
    fn request_identity_preserves_distinct_work_and_deduplicates_nan_scales() {
        // Keep #400's bitwise scale identity: NaN must match itself while rendering and
        // awaiting delivery, without conflating different pages, kinds, tiles or tags.
        let q = Arc::new(WorkQueue::default());
        let recv = ResultReceiver(q.clone());
        let base = RenderRequest { scale: f32::from_bits(0x7fc0_0001), ..req(0) };
        let requests = [
            base,
            RenderRequest { page: 1, ..base },
            RenderRequest { kind: RequestKind::Text, ..base },
            RenderRequest { tile: Some(Tile { x: 0, y: 0, w: 1, h: 1 }), ..base },
            RenderRequest { scale: f32::from_bits(0x7fc0_0002), ..base },
            RenderRequest { tag: 1, ..base },
        ];
        let repeated = || requests.into_iter().flat_map(|r| [r, r]).collect();
        q.replace(repeated());
        for request in requests {
            assert_eq!(q.pop().map(Key::from), Some(Key::from(request)));
        }
        q.replace(repeated());
        assert!(q.pop().is_none(), "active requests are not rendered twice");
        for request in requests {
            q.send(page(request, 4)).unwrap();
        }
        q.replace(repeated());
        assert!(q.pop().is_none(), "completed requests remain deduplicated until delivery");
        for request in requests {
            assert_eq!(Key::from(recv.try_recv().unwrap().request), Key::from(request));
        }
        assert!(recv.try_recv().is_err());
        q.replace(vec![base]);
        assert_eq!(q.pop().map(Key::from), Some(Key::from(base)), "delivery releases even a NaN request for a later retry");
    }

    #[test]
    fn returning_to_active_work_reuses_it_but_cancellation_allows_a_fresh_request() {
        let q = Arc::new(WorkQueue::default());
        let recv = ResultReceiver(q.clone());
        q.replace(vec![req(0)]);
        assert_eq!(q.pop(), Some(req(0)));
        q.replace(Vec::new());
        q.replace(vec![req(0)]);
        assert!(q.pop().is_none(), "returning to a page reuses its in-flight render");
        q.send(page(req(0), 4)).unwrap();
        assert_eq!(recv.try_recv().unwrap().request, req(0));
        assert!(recv.try_recv().is_err());

        q.replace(vec![req(0)]);
        assert_eq!(q.pop(), Some(req(0)));
        q.replace(Vec::new());
        assert!(q.cancel_obsolete(req(0)), "a worker can cancel before rasterization");
        q.replace(vec![req(0)]);
        assert_eq!(q.pop(), Some(req(0)), "a cancelled render must not suppress later demand");
    }

    #[test]
    fn delivery_uses_current_priority_for_buffered_and_later_completions() {
        let q = Arc::new(WorkQueue::default());
        let recv = ResultReceiver(q.clone());
        let text = RenderRequest { kind: RequestKind::Text, ..req(0) };
        let thumbnail = RenderRequest { tag: 1 << 63, ..req(1) };
        let visible = req(2);
        q.replace(vec![text, thumbnail, visible]);
        for _ in 0..3 {
            assert!(q.pop().is_some());
        }
        q.send(page(text, 4)).unwrap();
        q.send(page(thumbnail, 4)).unwrap();
        // A newly visible main page takes priority even though the other work is still
        // desired, already completed, and was requested first in an earlier frame.
        q.replace(vec![visible, thumbnail, text]);
        q.send(page(visible, 4)).unwrap();
        assert_eq!(recv.try_recv().unwrap().request, visible);
        assert_eq!(recv.try_recv().unwrap().request, thumbnail);
        assert_eq!(recv.try_recv().unwrap().request, text);
        assert!(recv.try_recv().is_err());
        assert_eq!(buffered(&q).1, 0);
        assert!(q.pop().is_none(), "priority changes must not duplicate completed work");
    }

    #[test]
    fn invalid_background_completion_retries_after_pending_visible_work() {
        let q = Arc::new(WorkQueue::default());
        let recv = ResultReceiver(q.clone());
        let token = Arc::new(AtomicBool::new(true));
        let text = RenderRequest { kind: RequestKind::Text, ..req(0) };
        let visible = req(1);
        q.replace(vec![text]);
        assert_eq!(q.pop(), Some(text));
        q.send_valid(page(text, 4), Some(token.clone())).unwrap();
        q.replace(vec![visible, text]);
        token.store(false, Ordering::Release);
        assert!(recv.try_recv().is_err());
        assert_eq!(q.pop(), Some(visible));
        assert_eq!(q.pop(), Some(text));
        assert!(q.pop().is_none());
    }

    #[test]
    fn watchdog_eviction_retries_background_work_after_visible_work() {
        let q = Arc::new(WorkQueue { max_count: 1, ..Default::default() });
        let recv = ResultReceiver(q.clone());
        let text = RenderRequest { kind: RequestKind::Text, ..req(0) };
        let stuck = req(1);
        let visible = req(2);
        q.replace(vec![text, stuck]);
        assert_eq!(q.pop(), Some(text));
        assert_eq!(q.pop(), Some(stuck));
        q.send(page(text, 4)).unwrap();
        q.replace(vec![visible, text, stuck]);
        let mut error = page(stuck, 0);
        error.error = Some("watchdog".into());
        q.abandon(error);
        assert_eq!(recv.try_recv().unwrap().request, stuck);
        assert_eq!(q.pop(), Some(visible));
        assert_eq!(q.pop(), Some(text));
        assert!(q.pop().is_none());
    }

    #[test]
    fn stalled_consumer_bounds_storage_and_drop_unblocks_publishers() {
        let q = Arc::new(WorkQueue { max_bytes: 1024, max_count: 2, ..Default::default() });
        let recv = ResultReceiver(q.clone());
        q.replace(vec![req(0), req(1), req(2)]);
        assert!(q.pop().is_some());
        assert!(q.pop().is_some());
        q.send(page(req(0), 700)).unwrap();
        let blocked = q.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            tx.send(blocked.send(page(req(1), 700))).unwrap();
        });
        assert!(rx.recv_timeout(Duration::from_millis(30)).is_err());
        assert!(buffered(&q).1 <= 1024);
        drop(recv);
        assert!(rx.recv_timeout(Duration::from_secs(2)).unwrap().is_err());
        worker.join().unwrap();
    }

    #[test]
    fn oversized_completion_is_admitted_alone_and_cancellation_releases_waiters() {
        let q = Arc::new(WorkQueue { max_bytes: 512, max_count: 2, ..Default::default() });
        let recv = ResultReceiver(q.clone());
        q.replace(vec![req(0), req(1)]);
        q.pop();
        q.pop();
        q.send(page(req(0), 1024)).unwrap();
        let producer = q.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            tx.send(producer.send(page(req(1), 1024))).unwrap();
        });
        assert!(rx.recv_timeout(Duration::from_millis(30)).is_err());
        assert_eq!(buffered(&q).0, 1);
        q.replace(Vec::new());
        assert!(rx.recv_timeout(Duration::from_secs(2)).unwrap().is_ok());
        worker.join().unwrap();
        assert!(recv.try_recv().is_err());
        assert_eq!(buffered(&q).1, 0);
    }

    #[test]
    fn invalid_parser_generations_are_retried_before_or_after_publication() {
        let q = Arc::new(WorkQueue::default());
        let recv = ResultReceiver(q.clone());
        let token = Arc::new(AtomicBool::new(true));
        q.replace(vec![req(0)]);
        q.pop();
        q.send_valid(page(req(0), 4), Some(token.clone())).unwrap();
        token.store(false, Ordering::Release);
        assert!(recv.try_recv().is_err());
        assert_eq!(q.pop(), Some(req(0)));
        q.send_valid(page(req(0), 4), Some(token)).unwrap();
        assert_eq!(q.pop(), Some(req(0)), "invalid pre-publication result retries too");
        q.send(page(req(0), 4)).unwrap();
        assert!(recv.try_recv().unwrap().error.is_none());
    }
}
