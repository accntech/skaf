use super::{
    Arc, AssertUnwindSafe, AtomicRenderStats, InterpreterSettings, JoinHandle, Mutex, Ordering, PageRenderer, Pdf, Pixels, RenderCache, RenderConfig,
    RenderRequest, RenderStats, RenderedPage, RequestFailureKey, RequestKind, ResultReceiver, Stopwatch, SyncSender, WorkQueue, catch_unwind, finish,
    panic_message, parse, render_page, take_warnings, warning_settings,
};
#[cfg(not(target_arch = "wasm32"))]
use super::{AtomicBool, Receiver, sync_channel};

/// How long one page may render before the pool gives up on it (the watchdog).
pub const STUCK_AFTER: std::time::Duration = std::time::Duration::from_secs(20);

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy, PartialEq, Eq)]
enum BusyStage {
    /// Parsing the document, shared or private. Not timed: a huge or damaged file is slow to
    /// open, not stuck, and giving up on it would fail every page of the pool. (Parsing has
    /// its own limits.) Rendering is timed from the moment parsing ends.
    Parsing,
    SharedRender,
    Private,
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone)]
pub(super) struct Busy {
    pub(super) request: RenderRequest,
    since: std::time::Instant,
    stage: BusyStage,
    pub(super) cancelled: Arc<AtomicBool>,
    valid: Arc<AtomicBool>,
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[derive(Clone)]
pub(super) struct BusyPublishGate {
    pub(super) request: RenderRequest,
    pub(super) entered: std::sync::mpsc::Sender<()>,
    pub(super) release: Arc<Mutex<Receiver<()>>>,
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[derive(Clone)]
pub(super) struct RenderGate {
    pub(super) page: usize,
    pub(super) shared_generation: bool,
    pub(super) claimed: Arc<std::sync::atomic::AtomicBool>,
    pub(super) entered: Arc<std::sync::Barrier>,
    pub(super) release: Arc<std::sync::Barrier>,
    pub(super) finished: Arc<std::sync::Barrier>,
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[derive(Clone)]
pub(super) struct ParseGate {
    pub(super) entered: Arc<std::sync::Barrier>,
    pub(super) release: Arc<std::sync::Barrier>,
}

/// State shared by the pool and its workers.
#[derive(Default)]
pub(super) struct Shared {
    /// Desired requests, active jobs and bounded completed results share one deduplication key.
    pub(super) queue: Arc<WorkQueue>,
    /// Per worker id: the request it is rendering and since when.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) busy: Mutex<Vec<Option<Busy>>>,
    /// Exact requests the watchdog gave up on: answered with an error at once, so a pathological
    /// request cannot trap every worker in turn while other scales, tiles, or generations remain usable.
    pub(super) stuck: Mutex<std::collections::HashSet<RequestFailureKey>>,
    stats: AtomicRenderStats,
    /// Per worker id: set to stop that worker's render at its next content operator once nobody
    /// can receive its answer (the pool was dropped, or the watchdog gave up on the render).
    /// Lock `busy` first when holding both.
    pub(super) stop: Mutex<Vec<Arc<std::sync::atomic::AtomicBool>>>,
    /// Test hook: hold one worker at the render boundary until the test releases it.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(super) render_gates: Mutex<Vec<RenderGate>>,
    /// Test hook: hold parser initialization until the test releases it.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(super) parse_gate: Mutex<Option<ParseGate>>,
    /// Test hook: make rendering this page take this long (cancellable).
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(super) slow_page: Mutex<Option<(usize, std::time::Duration)>>,
    /// Test hook: make parser initialization take this long.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(super) slow_parse: Mutex<Option<std::time::Duration>>,
    /// Test hook: count parser initializations, including failed parses.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(super) parses: std::sync::atomic::AtomicUsize,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) parser: PoolParser,
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(super) panic_page: Mutex<Option<usize>>,
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(super) render_started: std::sync::atomic::AtomicUsize,
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(super) busy_publish_gate: Mutex<Option<BusyPublishGate>>,
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(super) parser_stage_entries: Mutex<Vec<RenderRequest>>,
    #[cfg(all(test, not(target_arch = "wasm32")))]
    shared_render_delay: Mutex<Option<std::time::Duration>>,
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
pub(super) enum ParserState {
    #[default]
    Empty,
    Loading,
    Ready(Option<Arc<Pdf>>),
    /// A page failed after initialization: isolate subsequent work per worker.
    Private,
    /// Retired before it became ready (defensive: parsing is not timed, and only a shared
    /// render retires the parser). Retrying it on every worker cannot help.
    Failed,
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) struct PoolParser {
    pub(super) state: Mutex<ParserState>,
    ready: std::sync::Condvar,
    pub(super) valid: Arc<AtomicBool>,
}

/// Renders pages on worker threads, most urgent request first.
///
/// **Watchdog:** a render running longer than `stuck_after` (default [`STUCK_AFTER`]) is given
/// up on. A timed-out *shared* render retires that parser and retries still-desired work
/// privately: the page may only have been waiting behind another page's decode. A private
/// timeout is reported as an error for that page and the page is not attempted again. Threads
/// cannot be killed: the stuck worker is told to stop at its next content operator, exits when
/// its render returns, and its late result is dropped; a single long operator, such as decoding
/// a huge image, still runs to its end. At most `threads` replacements are started per pool, so
/// a document full of pathological pages cannot spawn threads without bound. If every worker is
/// retired after that budget is spent, pending and future requests fail explicitly instead of
/// waiting forever.
pub struct RenderPool {
    pub(super) shared: Arc<Shared>,
    wake: Mutex<Vec<SyncSender<()>>>,
    pub(super) results: ResultReceiver,
    pub(super) results_tx: Arc<WorkQueue>,
    bytes: Arc<Vec<u8>>,
    pub(super) config: RenderConfig,
    pub(super) _workers: Mutex<Vec<JoinHandle<()>>>,
    stuck_after: std::time::Duration,
    replacements_left: Mutex<usize>,
    pub(super) retired_workers: Mutex<usize>,
    /// Used when threads are unavailable (wasm32 without atomics, or spawn failure): requests are
    /// rendered on the calling thread inside `try_recv`, one per call.
    inline: Option<std::cell::RefCell<PageRenderer>>,
}

use std::time::Duration;
pub(super) fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    match m.lock() {
        Ok(g) => g,
        Err(e) => e.into_inner(),
    }
}
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn same_request(a: RenderRequest, b: RenderRequest) -> bool {
    let work = |r: RenderRequest| (r.tag, r.kind, r.page, r.tile, r.scale.to_bits());
    work(a) == work(b)
}
#[cfg(not(target_arch = "wasm32"))]
impl Busy {
    fn cancel(&self) {
        self.valid.store(false, Ordering::Release);
        self.cancelled.store(true, Ordering::Release);
    }
    fn new(request: RenderRequest, stage: BusyStage) -> Self {
        Self { request, stage, since: std::time::Instant::now(), cancelled: Arc::new(AtomicBool::default()), valid: Arc::new(AtomicBool::new(true)) }
    }
}
#[cfg(not(target_arch = "wasm32"))]
impl Shared {
    fn complete(&self, id: usize) -> bool {
        lock(&self.busy).get_mut(id).and_then(Option::take).is_some()
    }
    fn transition(&self, id: usize, stage: BusyStage) -> bool {
        let mut slots = lock(&self.busy);
        let Some(job) = slots.get_mut(id).and_then(Option::as_mut) else { return false };
        if job.stage != stage {
            job.since = std::time::Instant::now();
            job.stage = stage;
        }
        true
    }
    fn overdue(&self, timeout: Duration) -> Vec<Busy> {
        let mut slots = lock(&self.busy);
        let stops = lock(&self.stop);
        slots
            .iter_mut()
            .zip(stops.iter())
            .filter_map(|(entry, stop)| {
                let job = entry.take_if(|j| j.stage != BusyStage::Parsing && j.since.elapsed() > timeout)?;
                job.cancel();
                stop.store(true, Ordering::Release);
                Some(job)
            })
            .collect()
    }
}
#[cfg(not(target_arch = "wasm32"))]
impl Default for PoolParser {
    fn default() -> Self {
        Self { state: Mutex::new(ParserState::Empty), valid: Arc::new(true.into()), ready: Default::default() }
    }
}
#[cfg(not(target_arch = "wasm32"))]
impl PoolParser {
    pub(super) fn acquire(&self, load: impl FnOnce() -> Option<Pdf>, cancelled: impl Fn() -> bool) -> Option<Option<Arc<Pdf>>> {
        use ParserState::*;
        let mut guard = lock(&self.state);
        while matches!(*guard, Loading) && !cancelled() {
            let (next, _) = self.ready.wait_timeout(guard, Duration::from_millis(50)).unwrap_or_else(std::sync::PoisonError::into_inner);
            guard = next;
        }
        if cancelled() {
            return Some(None);
        }
        match &*guard {
            Ready(p) => return Some(p.clone()),
            Private => return None,
            Loading | Failed => return Some(None),
            Empty => *guard = Loading,
        }
        drop(guard);
        let value = catch_unwind(AssertUnwindSafe(load)).ok().flatten().map(Arc::new);
        let mut guard = lock(&self.state);
        if matches!(*guard, Loading) {
            *guard = Ready(value.clone());
        }
        let answer = match &*guard {
            Private => None,
            Ready(_) => Some(value),
            _ => Some(None),
        };
        drop(guard);
        self.ready.notify_all();
        answer
    }
    pub(super) fn abandon(&self) {
        let mut state = lock(&self.state);
        self.valid.store(false, Ordering::Release);
        let next = if matches!(*state, ParserState::Ready(_) | ParserState::Private) { ParserState::Private } else { ParserState::Failed };
        let old = std::mem::replace(&mut *state, next);
        drop(state);
        self.ready.notify_all();
        drop(old);
    }
}

fn failure(request: RenderRequest, error: String) -> RenderedPage {
    RenderedPage {
        request,
        error: Some(error),
        width: 0,
        height: 0,
        rgba: Pixels::default(),
        bgra: Vec::new(),
        millis: 0,
        warnings: Vec::new(),
        text: None,
    }
}
pub struct Retiring(pub(crate) Vec<JoinHandle<()>>);
impl Retiring {
    pub fn exited(&self) -> bool {
        !self.0.iter().any(|thread| !thread.is_finished())
    }
    pub fn running(&mut self) -> usize {
        self.0.retain(|thread| !thread.is_finished());
        self.0.len()
    }
}
impl RenderPool {
    pub fn new(bytes: Arc<Vec<u8>>, threads: usize, config: RenderConfig) -> Self {
        Self::build(bytes, config, if cfg!(target_arch = "wasm32") { 0 } else { threads.clamp(1, 64) })
    }
    pub fn new_inline(bytes: Arc<Vec<u8>>, config: RenderConfig) -> Self {
        Self::build(bytes, config, 0)
    }
    fn build(bytes: Arc<Vec<u8>>, config: RenderConfig, workers: usize) -> Self {
        let shared = Arc::new(Shared::default());
        let results_tx = shared.queue.clone();
        let mut this = Self {
            bytes,
            config,
            shared,
            results: ResultReceiver(results_tx.clone()),
            results_tx,
            _workers: Mutex::new(Vec::with_capacity(workers)),
            wake: Mutex::new(Vec::with_capacity(workers)),
            retired_workers: Mutex::default(),
            replacements_left: Mutex::new(workers),
            stuck_after: STUCK_AFTER,
            inline: None,
        };
        #[cfg(not(target_arch = "wasm32"))]
        for _ in 0..workers {
            if !this.start() {
                break;
            }
        }
        if lock(&this._workers).is_empty() {
            this.inline = Some(std::cell::RefCell::new(PageRenderer::new(this.bytes.clone(), this.config.clone())));
        }
        this
    }
    #[cfg(not(target_arch = "wasm32"))]
    fn start(&self) -> bool {
        let mut slots = lock(&self.shared.busy);
        let idx = slots.len();
        let stop = Arc::new(AtomicBool::default());
        let signal = stop.clone();
        let (tx, rx) = sync_channel(1);
        let data = self.bytes.clone();
        let options = self.config.clone();
        let shared = self.shared.clone();
        let queue = self.results_tx.clone();
        let builder = std::thread::Builder::new().name(format!("skaf-render-{idx}"));
        let handle = match builder.spawn(move || worker(idx, data, options, shared, rx, queue, signal)) {
            Ok(thread) => thread,
            Err(error) => {
                log::error!("could not spawn render worker {idx}: {error}");
                return false;
            }
        };
        slots.push(None);
        lock(&self.shared.stop).push(stop);
        lock(&self._workers).push(handle);
        lock(&self.wake).push(tx);
        true
    }
    pub fn is_inline(&self) -> bool {
        self.inline.is_some()
    }
    pub fn stats(&self) -> RenderStats {
        match self.inline.as_ref() {
            None => self.shared.stats.snapshot(),
            Some(r) => r.borrow().stats(),
        }
    }
    pub fn set_stuck_after(&mut self, limit: Duration) {
        self.stuck_after = limit;
    }
    pub fn without_replacements(self) -> Self {
        *lock(&self.replacements_left) = 0;
        self
    }
    pub fn threads(&self) -> usize {
        lock(&self._workers).iter().map(|h| usize::from(!h.is_finished())).sum()
    }
    pub fn retire(self) -> Retiring {
        let handles = std::mem::take(&mut *lock(&self._workers));
        Retiring(handles)
    }
    pub fn set_queue(&self, requests: Vec<RenderRequest>) {
        let _old = self.results_tx.replace(requests);
        #[cfg(not(target_arch = "wasm32"))]
        if !_old.is_empty() {
            for job in lock(&self.shared.busy).iter().flatten() {
                if _old.iter().any(|r| same_request(*r, job.request)) {
                    job.cancel();
                }
            }
        }
        self.wake_workers();
    }
    fn wake_workers(&self) {
        lock(&self.wake).retain(|tx| !matches!(tx.try_send(()), Err(std::sync::mpsc::TrySendError::Disconnected(_))));
    }
    pub fn try_recv(&self) -> Option<RenderedPage> {
        if let Some(renderer) = self.inline.as_ref() {
            let request = self.results_tx.pop()?;
            let image = renderer.borrow_mut().render(request);
            self.results_tx.finish_inline(request);
            return Some(image);
        }
        self.watchdog();
        let image = self.results.try_recv().ok();
        self.wake_workers();
        if image.is_some() {
            return image;
        }
        let count = lock(&self._workers).len();
        if count == 0 || *lock(&self.retired_workers) < count {
            return None;
        }
        let next = self.results_tx.pop()?;
        self.results_tx.finish_inline(next);
        Some(failure(next, "all render workers exceeded their time limits; close and reopen the document to try again".into()))
    }
    pub(super) fn watchdog(&self) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let timed_out = self.shared.overdue(self.stuck_after);
            if timed_out.is_empty() {
                return;
            }
            *lock(&self.retired_workers) += timed_out.len();
            self.shared.parser.abandon();
            for job in timed_out {
                let r = job.request;
                if job.stage == BusyStage::Private {
                    lock(&self.shared.stuck).insert(r.into());
                    let prefix = if r.kind == RequestKind::Text { "text extraction for page" } else { "page" };
                    let seconds = self.stuck_after.as_secs_f32().max(1.);
                    self.results_tx.abandon(failure(
                        r,
                        format!(
                            "{prefix} {} took longer than {seconds:.0} s and was skipped; the page may be damaged or extremely complex",
                            r.page.saturating_add(1)
                        ),
                    ));
                } else {
                    self.results_tx.retry(r);
                }
                let mut permits = lock(&self.replacements_left);
                if *permits != 0 && self.start() {
                    *permits -= 1;
                }
            }
        }
    }
}
impl Drop for RenderPool {
    fn drop(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        lock(&self.shared.busy).iter().flatten().for_each(Busy::cancel);
        for stop in lock(&self.shared.stop).iter() {
            stop.store(true, Ordering::Release);
        }
        lock(&self.wake).clear();
    }
}
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn worker_settings(config: &RenderConfig, stop: &Arc<AtomicBool>) -> InterpreterSettings {
    let mut opts = config.settings();
    opts.cancelled = Some(Arc::clone(stop));
    opts
}
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn worker(
    id: usize,
    bytes: Arc<Vec<u8>>,
    config: RenderConfig,
    shared: Arc<Shared>,
    wake: Receiver<()>,
    out: Arc<WorkQueue>,
    stop: Arc<std::sync::atomic::AtomicBool>,
) {
    let warnings = Arc::new(Mutex::new(Vec::new()));
    let load = || {
        #[cfg(test)]
        {
            shared.parses.fetch_add(1, Ordering::Relaxed);
            if let Some(gate) = lock(&shared.parse_gate).clone() {
                gate.entered.wait();
                gate.release.wait();
            }
            let delay = *lock(&shared.slow_parse);
            if let Some(delay) = delay {
                std::thread::sleep(delay);
            }
        }

        shared.stats.parser_builds.fetch_add(1, Ordering::Relaxed);
        parse(&bytes, config.password.as_deref())
    };
    'generation: while !stop.load(Ordering::Acquire) {
        let input = std::cell::OnceCell::<(Option<Arc<Pdf>>, bool)>::new();
        let cache = RenderCache::new();
        let mut stage = BusyStage::Parsing;
        loop {
            if stop.load(Ordering::Acquire) {
                return;
            }
            if stage == BusyStage::SharedRender && !shared.parser.valid.load(Ordering::Acquire) {
                continue 'generation;
            }
            let Some(req) = shared.queue.pop() else {
                if wake.recv().is_err() {
                    return;
                }
                continue;
            };
            if shared.queue.cancel_obsolete(req) {
                continue;
            }
            #[cfg(all(test, not(target_arch = "wasm32")))]
            if let Some(gate) = lock(&shared.busy_publish_gate).clone().filter(|gate| same_request(gate.request, req)) {
                let _ = gate.entered.send(());
                let _ = lock(&gate.release).recv();
            }

            if lock(&shared.stuck).contains(&req.into()) {
                let message = format!("page {} was skipped earlier because rendering failed or took too long", req.page.saturating_add(1));
                if out.send_valid(failure(req, message), None).is_err() {
                    return;
                }
                continue;
            }
            let start = Stopwatch::start();
            shared.stats.record_request(req);
            let ticket = Busy::new(req, stage);
            let request_cancelled = ticket.cancelled.clone();
            let permit = ticket.valid.clone();
            {
                let mut slots = lock(&shared.busy);
                let Some(slot) = slots.get_mut(id) else { return };
                *slot = Some(ticket);
            }
            if shared.queue.cancel_obsolete(req) {
                if !shared.complete(id) {
                    return;
                }
                continue;
            }
            #[cfg(test)]
            lock(&shared.parser_stage_entries).push(req);
            let abort = || request_cancelled.load(Ordering::Acquire) || stop.load(Ordering::Acquire);
            if input.get().is_none() {
                let parser = shared.parser.acquire(load, || abort() || matches!(wake.try_recv(), Err(std::sync::mpsc::TryRecvError::Disconnected)));
                let document = match parser {
                    Some(Some(pdf)) => (Some(pdf), true),
                    None if !abort() => (load().map(Arc::new), false),
                    _ => (None, false),
                };
                if abort() {
                    if !shared.complete(id) {
                        return;
                    }
                    shared.queue.retry(req);
                    continue;
                }
                let _ = input.set(document);
            }
            let Some((pdf, shared_generation)) = input.get() else { return };
            stage = if *shared_generation { BusyStage::SharedRender } else { BusyStage::Private };
            if !shared.transition(id, stage) {
                return;
            }
            if abort() || (*shared_generation && !shared.parser.valid.load(Ordering::Acquire)) {
                if !shared.complete(id) {
                    return;
                }
                shared.queue.retry(req);
                continue;
            }
            #[cfg(test)]
            {
                shared.render_started.fetch_add(1, Ordering::Relaxed);
                let shared_delay = *lock(&shared.shared_render_delay);
                if *shared_generation && let Some(delay) = shared_delay {
                    std::thread::sleep(delay);
                }
                // Copy out first: a guard held in the `if let` would block the other workers.
                let slow = *lock(&shared.slow_page);
                if let Some((page, delay)) = slow
                    && page == req.page
                {
                    let deadline = std::time::Instant::now() + delay;
                    while std::time::Instant::now() < deadline && !request_cancelled.load(Ordering::Acquire) {
                        std::thread::sleep(std::time::Duration::from_millis(1));
                    }
                }
            }
            #[cfg(all(test, not(target_arch = "wasm32")))]
            let render_gate = lock(&shared.render_gates)
                .iter()
                .find(|gate| {
                    gate.page == req.page
                        && gate.shared_generation == *shared_generation
                        && gate.claimed.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_ok()
                })
                .cloned();
            #[cfg(all(test, not(target_arch = "wasm32")))]
            if let Some(gate) = &render_gate {
                gate.entered.wait();
                gate.release.wait();
            }

            lock(&warnings).clear();
            let settings = warning_settings(&worker_settings(&config, &request_cancelled), warnings.clone());
            let run = || {
                #[cfg(test)]
                if *lock(&shared.panic_page) == Some(req.page) {
                    panic!("injected page panic");
                }

                let data = pdf.as_ref().ok_or_else(|| ("the document could not be parsed".into(), false))?;
                render_page(data, &cache, &settings, &config, req)
            };
            let result = match catch_unwind(AssertUnwindSafe(run)) {
                Ok(status) => status,
                Err(payload) => Err((format!("renderer crashed on page {}: {}", req.page.saturating_add(1), panic_message(&payload)), true)),
            };
            if !shared.complete(id) {
                #[cfg(test)]
                if let Some(gate) = render_gate {
                    gate.finished.wait();
                }
                return;
            }
            let crashed = matches!(result, Err((_, true)));
            let mut tokens = vec![permit];
            if crashed {
                shared.parser.abandon();
                lock(&shared.stuck).insert(req.into());
            } else if *shared_generation {
                tokens.push(shared.parser.valid.clone());
            }
            let image = finish(req, start, result, take_warnings(&warnings));
            if crashed || (*shared_generation && !shared.parser.valid.load(Ordering::Acquire)) {
                drop(cache);
                drop(input);
                if out.send_valid_with_tokens(image, tokens).is_err() {
                    return;
                }
                continue 'generation;
            }
            if out.send_valid_with_tokens(image, tokens).is_err() {
                return;
            }
        }
    }
}
