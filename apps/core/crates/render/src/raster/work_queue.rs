//! Schedule visible pages by current rank. Both pending jobs and completed
//! frames are re-keyed on a viewport change. Priorities remain unique.
use std::collections::{BTreeMap, HashMap, HashSet};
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
#[derive(Default)]
struct State {
    priority: HashMap<Key, usize>,
    active: HashSet<Key>,
    ready: BTreeMap<usize, Key>,
    results: BTreeMap<usize, Frame>,
    bytes: usize,
    closed: bool,
}
impl State {
    fn retry(&mut self, key: Key) {
        self.active.remove(&key);
        if let Some(&rank) = self.priority.get(&key)
            && !self.results.contains_key(&rank)
        {
            self.ready.insert(rank, key);
        }
    }
    fn hold(&mut self, rank: usize, frame: Frame) {
        self.bytes = self.bytes.saturating_add(frame.cost);
        self.ready.remove(&rank);
        if let Some(replaced) = self.results.insert(rank, frame) {
            self.bytes = self.bytes.saturating_sub(replaced.cost);
        }
    }
    fn next(&mut self) -> Option<RenderedPage> {
        while let Some((_, frame)) = self.results.pop_first() {
            self.bytes = self.bytes.saturating_sub(frame.cost);
            if frame.current() {
                return Some(frame.image);
            }
            self.retry(frame.image.request.into());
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
        Self { state: Mutex::new(State::default()), changed: Condvar::default(), max_bytes: RESULT_BYTES, max_count: RESULT_COUNT }
    }
}
impl WorkQueue {
    pub(super) fn replace(&self, requests: Vec<RenderRequest>) -> Vec<RenderRequest> {
        let mut order = HashMap::with_capacity(requests.len());
        let mut pending = BTreeMap::new();
        for (rank, request) in requests.into_iter().enumerate() {
            let key = Key::from(request);
            if let std::collections::hash_map::Entry::Vacant(e) = order.entry(key) {
                e.insert(rank);
                pending.insert(rank, key);
            }
        }
        let mut s = lock(&self.state);
        if s.closed {
            return vec![];
        }
        let mut stale = vec![];
        for &key in &s.active {
            if let Some(rank) = order.get(&key) {
                pending.remove(rank);
            } else {
                stale.push(key.render());
            }
        }
        s.ready = pending;
        s.priority = order;
        s.bytes = 0;
        for frame in std::mem::take(&mut s.results).into_values() {
            if let Some(&i) = s.priority.get(&frame.image.request.into())
                && frame.current()
            {
                s.hold(i, frame);
            }
        }
        drop(s);
        self.changed.notify_all();
        stale
    }
    pub(super) fn pop(&self) -> Option<RenderRequest> {
        let mut s = lock(&self.state);
        if s.results.len() >= self.max_count || s.bytes >= self.max_bytes {
            return None;
        }
        let (_, key) = s.ready.pop_first()?;
        s.active.insert(key);
        Some(key.render())
    }
    pub(super) fn finish_inline(&self, req: RenderRequest) {
        lock(&self.state).active.remove(&req.into());
    }
}
#[cfg(any(test, not(target_arch = "wasm32")))]
impl WorkQueue {
    pub(super) fn cancel_obsolete(&self, req: RenderRequest) -> bool {
        let mut s = lock(&self.state);
        let key = req.into();
        if s.priority.contains_key(&key) {
            return false;
        }
        s.active.remove(&key);
        true
    }
    pub(super) fn retry(&self, req: RenderRequest) {
        lock(&self.state).retry(req.into());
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
        let mut s = lock(&self.state);
        while let Some(&rank) = s.priority.get(&key) {
            if !frame.current() {
                s.retry(key);
                break;
            }
            if s.results.is_empty() || (s.results.len() < self.max_count && frame.cost <= self.max_bytes.saturating_sub(s.bytes)) {
                s.hold(rank, frame);
                break;
            }
            if evict {
                if let Some((_, old)) = s.results.pop_last() {
                    s.bytes = s.bytes.saturating_sub(old.cost);
                    s.retry(old.image.request.into());
                }
            } else {
                // Generation invalidation can arrive without a queue event.
                let pair = self.changed.wait_timeout(s, Duration::from_millis(25)).unwrap_or_else(std::sync::PoisonError::into_inner);
                s = pair.0;
            }
        }
        s.active.remove(&key);
        let closed = s.closed;
        drop(s);
        self.changed.notify_all();
        if closed { Err(()) } else { Ok(()) }
    }
}

pub(super) struct ResultReceiver(pub(super) Arc<WorkQueue>);
impl ResultReceiver {
    pub(super) fn try_recv(&self) -> Result<RenderedPage, std::sync::mpsc::TryRecvError> {
        use std::sync::mpsc::TryRecvError::*;
        let mut state = lock(&self.0.state);
        let received = state.next().ok_or(if state.closed { Disconnected } else { Empty });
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
            if let Some(image) = s.next() {
                drop(s);
                self.0.changed.notify_all();
                return Ok(image);
            }
            if s.closed {
                return Err(Disconnected);
            }
            let remaining = timeout.checked_sub(start.elapsed()).ok_or(Timeout)?;
            s = self.0.changed.wait_timeout(s, remaining).unwrap_or_else(std::sync::PoisonError::into_inner).0;
        }
    }
}
impl Drop for ResultReceiver {
    fn drop(&mut self) {
        let mut s = lock(&self.0.state);
        let old = std::mem::replace(&mut *s, State { closed: true, ..Default::default() });
        drop(s);
        self.0.changed.notify_all();
        drop(old);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::Pixels;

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
        assert_eq!(lock(&q.state).bytes, 0);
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
        assert!(lock(&q.state).bytes <= 1024);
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
        assert_eq!(lock(&q.state).results.len(), 1);
        q.replace(Vec::new());
        assert!(rx.recv_timeout(Duration::from_secs(2)).unwrap().is_ok());
        worker.join().unwrap();
        assert!(recv.try_recv().is_err());
        assert_eq!(lock(&q.state).bytes, 0);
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
