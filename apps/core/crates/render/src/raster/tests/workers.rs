use super::*;
#[cfg(not(target_arch = "wasm32"))]
use crate::raster::pool::ParserAcquisition;

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn shared_parser_is_lazy_and_initializes_once_under_contention() {
    use std::sync::{Barrier, atomic::AtomicUsize};
    let parser = Arc::new(PoolParser::default());
    let loads = Arc::new(AtomicUsize::new(0));
    let barrier = Arc::new(Barrier::new(16));
    assert_eq!(loads.load(Ordering::Relaxed), 0);
    let jobs: Vec<_> = (0..16)
        .map(|_| {
            let (parser, loads, barrier) = (parser.clone(), loads.clone(), barrier.clone());
            std::thread::spawn(move || {
                barrier.wait();
                let result = parser.acquire(
                    || {
                        loads.fetch_add(1, Ordering::Relaxed);
                        Pdf::new(ONE_PAGE.to_vec()).ok()
                    },
                    || false,
                );
                let ParserAcquisition::Shared(pdf) = result else { panic!("expected the shared parser") };
                pdf
            })
        })
        .collect();
    let pdfs: Vec<_> = jobs.into_iter().map(|job| job.join().unwrap()).collect();
    assert_eq!(loads.load(Ordering::Relaxed), 1);
    assert!(pdfs.iter().all(|pdf| Arc::ptr_eq(pdf, &pdfs[0])));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn initializer_panic_publishes_one_failure_and_wakes_waiters() {
    use std::sync::{Barrier, atomic::AtomicUsize};
    let parser = Arc::new(PoolParser::default());
    let loads = Arc::new(AtomicUsize::new(0));
    let barrier = Arc::new(Barrier::new(8));
    let jobs: Vec<_> = (0..8)
        .map(|_| {
            let (parser, loads, barrier) = (parser.clone(), loads.clone(), barrier.clone());
            std::thread::spawn(move || {
                barrier.wait();
                assert!(matches!(
                    parser.acquire(
                        || {
                            loads.fetch_add(1, Ordering::Relaxed);
                            panic!("injected parser panic");
                        },
                        || false
                    ),
                    ParserAcquisition::Failed
                ));
            })
        })
        .collect();
    for job in jobs {
        job.join().unwrap();
    }
    assert_eq!(loads.load(Ordering::Relaxed), 1);
    assert!(matches!(parser.acquire(|| panic!("must not retry"), || false), ParserAcquisition::Failed));
}

/// The waits here only guard against a hang; they don't time anything. The initializer is
/// held until the end of the test, so a waiter that can't cancel waits forever and fails the
/// guard however long it is, and a correct one returns as soon as its thread runs. Two
/// seconds was too short for a busy FreeBSD VM in CI to start the threads (#1970).
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn waiting_worker_can_cancel_before_initializer_returns() {
    use std::{
        sync::{atomic::AtomicUsize, mpsc},
        time::Duration,
    };
    const HANG_GUARD: Duration = Duration::from_secs(600);
    let parser = Arc::new(PoolParser::default());
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let initializer = {
        let parser = parser.clone();
        std::thread::spawn(move || {
            parser.acquire(
                || {
                    started_tx.send(()).unwrap();
                    // A failed test drops the sender: that ends the hold, it is not a
                    // second failure.
                    let _ = release_rx.recv();
                    Pdf::new(ONE_PAGE.to_vec()).ok()
                },
                || false,
            )
        })
    };
    started_rx.recv_timeout(HANG_GUARD).expect("the initializer starts");
    let cancelled = Arc::new(AtomicBool::new(false));
    let checks = Arc::new(AtomicUsize::new(0));
    let (done_tx, done_rx) = mpsc::channel();
    let waiter = {
        let (parser, cancelled, checks) = (parser.clone(), cancelled.clone(), checks.clone());
        std::thread::spawn(move || {
            let result = parser.acquire(
                || panic!("must not initialize twice"),
                || {
                    checks.fetch_add(1, Ordering::Relaxed);
                    cancelled.load(Ordering::Acquire)
                },
            );
            done_tx.send(matches!(result, ParserAcquisition::Cancelled)).unwrap();
        })
    };
    let deadline = std::time::Instant::now() + HANG_GUARD;
    while checks.load(Ordering::Relaxed) == 0 {
        assert!(std::time::Instant::now() < deadline, "the waiter never checked for cancellation");
        std::thread::sleep(Duration::from_millis(1));
    }
    cancelled.store(true, Ordering::Release);
    assert!(done_rx.recv_timeout(HANG_GUARD).expect("the waiter cancels while the initializer is held"));
    waiter.join().unwrap();
    release_tx.send(()).unwrap();
    assert!(matches!(initializer.join().unwrap(), ParserAcquisition::Shared(_)));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_retired_pool_counts_its_threads_until_they_exit() {
    // Idle: its thread leaves as soon as the pool is gone.
    let mut idle = RenderPool::new(Arc::new(ONE_PAGE_TWICE.to_vec()), 1, RenderConfig::default()).retire();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while idle.running() > 0 && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(idle.running(), 0);
    // Busy in a step that can't be interrupted: still counted after the pool is dropped.
    let pool = RenderPool::new(Arc::new(ONE_PAGE_TWICE.to_vec()), 1, RenderConfig::default());
    *lock(&pool.shared.slow_page) = Some((0, std::time::Duration::from_secs(2)));
    pool.set_queue(vec![RenderRequest { page: 0, scale: 1.0, ..Default::default() }]);
    while pool.shared.render_started.load(Ordering::Relaxed) == 0 && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let mut busy = pool.retire();
    assert_eq!(busy.running(), 1, "the render is still under way");
    while busy.running() > 0 && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(busy.running(), 0, "and the thread exits when it returns");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_pool_without_replacements_never_runs_a_second_thread() {
    // The watchdog gives up on a render stuck in one long step; with no replacement, the
    // request is answered with an error and the stuck thread is the only one.
    let mut pool = RenderPool::new(Arc::new(ONE_PAGE_TWICE.to_vec()), 1, RenderConfig::default()).without_replacements();
    pool.set_stuck_after(std::time::Duration::from_millis(50));
    *lock(&pool.shared.slow_page) = Some((0, std::time::Duration::from_secs(2)));
    pool.set_queue(vec![RenderRequest { page: 0, scale: 1.0, ..Default::default() }]);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let answer = loop {
        assert!(pool.threads() <= 1, "{} render threads", pool.threads());
        if let Some(page) = pool.try_recv() {
            break page;
        }
        assert!(std::time::Instant::now() < deadline, "the stuck render is answered");
        std::thread::sleep(std::time::Duration::from_millis(5));
    };
    assert!(answer.error.is_some(), "answered with an error, not a second attempt");
    assert!(pool.threads() <= 1);
    let mut retired = pool.retire();
    while retired.running() > 0 {
        assert!(std::time::Instant::now() < deadline, "the stuck thread exits when its step ends");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn page_panic_retires_shared_generation_and_healthy_pages_use_private_parsers() {
    let pool = RenderPool::new(Arc::new(ONE_PAGE_TWICE.to_vec()), 3, RenderConfig::default());
    *lock(&pool.shared.panic_page) = Some(0);
    // Hold page 1 at the shared render boundary until page 0 has crashed, so it can't finish
    // in the shared generation first (then only one parse would happen).
    let gate = render_gate(1, true);
    *lock(&pool.shared.render_gates) = vec![gate.clone()];
    pool.set_queue(vec![RenderRequest { page: 0, scale: 1.0, ..Default::default() }, RenderRequest { page: 1, scale: 1.0, ..Default::default() }]);
    let crashed = receive_before_deadline(&pool);
    if gate.claimed.load(Ordering::Acquire) {
        gate.entered.wait();
        gate.release.wait();
    }
    let mut pages = [crashed, receive_before_deadline(&pool)];
    pages.sort_by_key(|page| page.request.page);
    assert!(pages[0].error.as_deref().is_some_and(|message| message.contains("crashed")));
    assert!(pages[1].error.is_none(), "{:?}", pages[1].error);
    assert_eq!((pages[1].width, pages[1].height), (100, 50));
    assert!(!pool.shared.parser.valid.load(Ordering::Acquire));
    assert!(matches!(*lock(&pool.shared.parser.state), ParserState::Private));
    assert!((2..=4).contains(&pool.shared.parses.load(Ordering::Relaxed)));
    let before = pool.shared.parses.load(Ordering::Relaxed);
    // A new generation (tag) and scale of the failed page is still refused without parsing again.
    pool.set_queue(vec![RenderRequest { page: 0, tag: 1, scale: 2.0, ..Default::default() }]);
    assert!(receive_before_deadline(&pool).error.as_deref().is_some_and(|message| message.contains("skipped earlier")));
    assert_eq!(pool.shared.parses.load(Ordering::Relaxed), before, "a failed page does not trigger repeated parsing");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn results_queued_before_invalidation_are_retried_privately() {
    let pool = RenderPool::new(Arc::new(ONE_PAGE.to_vec()), 1, RenderConfig::default());
    pool.set_queue(vec![RenderRequest { tag: 77, scale: 1.0, ..Default::default() }]);
    let mut old = pool.results.recv_timeout(std::time::Duration::from_secs(8)).unwrap();
    old.width = 999; // a stale surface must never reach the caller
    pool.shared.parser.abandon();
    pool.results_tx.send_valid(old, Some(pool.shared.parser.valid.clone())).unwrap();
    let page = receive_before_deadline(&pool);
    assert_eq!((page.width, page.height, page.request.tag), (100, 50, 77));
    assert!(page.error.is_none());
    assert_eq!(pool.shared.parses.load(Ordering::Relaxed), 2);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_slow_parse_is_not_a_timeout_and_its_pages_render() {
    use std::time::Duration;
    // Shared, then the private parsers used after a shared failure.
    for private in [false, true] {
        let mut pool = RenderPool::new(Arc::new(ONE_PAGE_TWICE.to_vec()), 2, RenderConfig::default());
        if private {
            *lock(&pool.shared.parser.state) = ParserState::Private;
            pool.shared.parser.valid.store(false, Ordering::Release);
        }
        let gate = parse_gate();
        *lock(&pool.shared.parse_gate) = Some(gate.clone());
        pool.set_stuck_after(Duration::ZERO);
        let requests = if private {
            vec![RenderRequest { page: 0, scale: 1.0, tag: 60, ..Default::default() }]
        } else {
            vec![
                RenderRequest { page: 0, scale: 1.0, tag: 60, ..Default::default() },
                RenderRequest { page: 1, scale: 1.0, tag: 61, ..Default::default() },
            ]
        };
        pool.set_queue(requests.clone());
        gate.entered.wait();
        assert!(pool.try_recv().is_none(), "the watchdog must leave parsing alone");
        assert!(lock(&pool.shared.stuck).is_empty());
        assert_eq!(*lock(&pool.retired_workers), 0);
        assert!(!matches!(*lock(&pool.shared.parser.state), ParserState::Failed));
        // Rendering gets its own deadline after initialization completes.
        pool.set_stuck_after(Duration::from_secs(60));
        gate.release.wait();
        let mut pages: Vec<_> = (0..requests.len()).map(|_| receive_before_deadline(&pool)).collect();
        pages.sort_by_key(|page| page.request.page);
        for (page, request) in pages.iter().zip(&requests) {
            assert!(page.error.is_none(), "{:?}", page.error);
            assert_eq!((page.width, page.height, page.request.tag), (100, 50, request.tag));
        }
        if !private {
            assert_eq!(pool.shared.parses.load(Ordering::Relaxed), 1, "one shared parse");
            assert!(matches!(*lock(&pool.shared.parser.state), ParserState::Ready(_)));
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn shared_timeouts_retry_healthy_pages_privately_before_blacklisting() {
    use std::time::Duration;
    let mut pool = RenderPool::new(Arc::new(ONE_PAGE_TWICE.to_vec()), 2, RenderConfig::default());
    pool.set_stuck_after(Duration::ZERO);
    let shared_bad = render_gate(0, true);
    let shared_healthy = render_gate(1, true);
    let private_bad = render_gate(0, false);
    *lock(&pool.shared.render_gates) = vec![shared_bad.clone(), shared_healthy.clone(), private_bad.clone()];
    pool.set_queue(vec![
        RenderRequest { page: 0, scale: 1.0, tag: 40, ..Default::default() },
        RenderRequest { page: 1, scale: 1.0, tag: 41, ..Default::default() },
    ]);
    shared_bad.entered.wait();
    shared_healthy.entered.wait();
    // This watchdog pass retries both pages privately. Page 1's retry has no gate, so on a
    // loaded machine it can finish before this same call reads the results: that early
    // answer is the healthy page, never a timeout error.
    let early = pool.try_recv();
    assert!(
        early.as_ref().is_none_or(|page| page.request.page == 1 && page.error.is_none()),
        "shared timeouts retry instead of answering with an error: {:?}",
        early.as_ref().map(|page| (page.request.page, &page.error))
    );
    shared_bad.release.wait();
    shared_healthy.release.wait();
    shared_bad.finished.wait();
    shared_healthy.finished.wait();
    private_bad.entered.wait();
    let healthy = match early {
        Some(page) => page,
        None => pool.results.recv_timeout(Duration::from_secs(30)).expect("healthy private retry"),
    };
    assert!(healthy.error.is_none(), "{:?}", healthy.error);
    assert_eq!((healthy.request.page, healthy.width, healthy.height, healthy.request.tag), (1, 100, 50, 41));
    pool.watchdog();
    let bad = pool.results.recv_timeout(Duration::from_secs(30)).expect("the held private retry times out");
    assert!(bad.error.as_deref().is_some_and(|message| message.contains("took longer")));
    assert_eq!(bad.request.page, 0);
    private_bad.release.wait();
    private_bad.finished.wait();
    assert!(lock(&pool.shared.stuck).contains(&RequestFailureKey::from(RenderRequest { page: 0, scale: 1.0, tag: 40, ..Default::default() })));
    assert!(!lock(&pool.shared.stuck).contains(&RequestFailureKey::from(RenderRequest { page: 1, scale: 1.0, tag: 41, ..Default::default() })));
    assert!((2..=3).contains(&pool.shared.parses.load(Ordering::Relaxed)), "one shared parser and one or two reusable private parsers");
    assert!(lock(&pool._workers).len() <= 4, "the existing replacement cap is unchanged");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn exhausted_private_retry_budget_reports_pending_and_future_requests() {
    use std::time::Duration;
    let mut pool = RenderPool::new(Arc::new(ONE_PAGE_TWICE.to_vec()), 1, RenderConfig::default());
    pool.set_stuck_after(Duration::ZERO);
    let shared = render_gate(0, true);
    let private = render_gate(0, false);
    *lock(&pool.shared.render_gates) = vec![shared.clone(), private.clone()];
    let bad = RenderRequest { page: 0, scale: 1.0, tag: 50, ..Default::default() };
    let healthy = RenderRequest { page: 1, scale: 1.0, tag: 51, ..Default::default() };
    pool.set_queue(vec![bad]);
    shared.entered.wait();
    assert!(pool.try_recv().is_none(), "shared timeout schedules the private retry");
    shared.release.wait();
    shared.finished.wait();
    private.entered.wait();
    pool.set_queue(vec![bad, healthy]);
    let bad_result = receive_before_deadline(&pool);
    assert_eq!(bad_result.request, bad);
    assert!(bad_result.error.as_deref().is_some_and(|message| message.contains("took longer")));
    let exhausted = receive_before_deadline(&pool);
    assert_eq!(exhausted.request, healthy);
    assert!(exhausted.error.as_deref().is_some_and(|message| message.contains("all render workers") && message.contains("reopen")));
    assert_eq!(pool.shared.parses.load(Ordering::Relaxed), 2);
    assert_eq!(lock(&pool._workers).len(), 2, "no threads beyond the original replacement cap");
    assert!(!lock(&pool.shared.stuck).contains(&RequestFailureKey::from(healthy)), "the healthy page itself is not blacklisted");
    let later = RenderRequest { tag: 52, ..healthy };
    pool.set_queue(vec![later]);
    let result = receive_before_deadline(&pool);
    assert_eq!(result.request, later);
    assert!(result.error.as_deref().is_some_and(|message| message.contains("all render workers")));
    assert_eq!(pool.shared.parses.load(Ordering::Relaxed), 2, "exhaustion performs no parser work on the consumer");
    let workers = std::mem::take(&mut *lock(&pool._workers));
    private.release.wait();
    private.finished.wait();
    for worker in workers {
        worker.join().unwrap();
    }
    assert!(pool.try_recv().is_none());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_failed_page_stays_refused_at_every_scale_and_generation_but_other_pages_render() {
    let pool = RenderPool::new(Arc::new(ONE_PAGE_TWICE.to_vec()), 1, RenderConfig::default());
    let bad = RenderRequest { page: 0, scale: 1.0, tag: 70, ..Default::default() };
    lock(&pool.shared.stuck).insert(bad.into());
    for req in [bad, RenderRequest { scale: 0.5, tag: 71, ..bad }, RenderRequest { tile: Some(Tile { x: 0, y: 0, w: 8, h: 8 }), tag: 72, ..bad }] {
        pool.set_queue(vec![req]);
        let failed = receive_before_deadline(&pool);
        assert_eq!(failed.request, req);
        assert!(failed.error.as_deref().is_some_and(|message| message.contains("skipped earlier")), "{req:?}: {:?}", failed.error);
    }
    let other = RenderRequest { page: 1, scale: 0.5, tag: 73, ..Default::default() };
    pool.set_queue(vec![other]);
    let rendered = receive_before_deadline(&pool);
    assert_eq!(rendered.request, other);
    assert!(rendered.error.is_none(), "another page still renders: {:?}", rendered.error);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn replacing_a_request_during_initialization_skips_its_obsolete_render() {
    use std::time::Duration;
    let mut pool = RenderPool::new(Arc::new(ONE_PAGE_TWICE.to_vec()), 1, RenderConfig::default());
    let gate = parse_gate();
    *lock(&pool.shared.parse_gate) = Some(gate.clone());
    pool.set_stuck_after(Duration::ZERO);
    pool.set_queue(vec![RenderRequest { page: 0, scale: 1.0, tag: 10, ..Default::default() }]);
    gate.entered.wait();
    pool.set_queue(vec![RenderRequest { page: 1, scale: 1.0, tag: 11, ..Default::default() }]);
    assert!(pool.try_recv().is_none(), "parsing is still held");
    pool.set_stuck_after(Duration::from_secs(60));
    gate.release.wait();
    let page = receive_before_deadline(&pool);
    assert_eq!((page.request.page, page.request.tag), (1, 11));
    assert!(page.error.is_none(), "{:?}", page.error);
    assert_eq!((page.width, page.height), (100, 50));
    assert_eq!(pool.shared.parses.load(Ordering::Relaxed), 1, "the useful parser is retained");
    assert_eq!(pool.shared.render_started.load(Ordering::Relaxed), 1, "obsolete page was skipped before rendering");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn idle_and_skipped_workers_release_source_without_parsing() {
    for skipped in [false, true] {
        let shared = Arc::new(Shared::default());
        if skipped {
            let req = RenderRequest { page: 0, ..Default::default() };
            shared.queue.replace(vec![req]);
            lock(&shared.stuck).insert(req.into());
        }
        let bytes = Arc::new(ONE_PAGE.to_vec());
        let source = Arc::downgrade(&bytes);
        let (wake_tx, wake_rx) = sync_channel(1);
        let out = shared.queue.clone();
        let results = ResultReceiver(shared.queue.clone());
        // A dropped pool disconnects this channel. Running synchronously makes this check
        // deterministic even when a worker starts after the pool has already been replaced.
        drop(wake_tx);
        worker(0, bytes, RenderConfig::default(), shared.clone(), wake_rx, out, Arc::new(std::sync::atomic::AtomicBool::new(false)));
        assert_eq!(shared.parses.load(std::sync::atomic::Ordering::Relaxed), 0);
        assert!(source.upgrade().is_none(), "retired workers release their source bytes");
        if skipped {
            assert!(results.try_recv().unwrap().error.as_deref().is_some_and(|e| e.contains("skipped earlier")));
        }
        assert!(results.try_recv().is_err());
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn worker_reuses_parser_and_releases_source_after_rendering() {
    let bytes = Arc::new(ONE_PAGE.to_vec());
    let source = Arc::downgrade(&bytes);
    let pool = RenderPool::new(bytes, 1, RenderConfig::default());
    assert!(!pool.is_inline(), "the lifecycle check needs a native worker");
    for (tag, kind) in [RequestKind::Pixels, RequestKind::Text, RequestKind::Pixels].into_iter().enumerate() {
        pool.set_queue(vec![RenderRequest { page: 0, kind, scale: 1.0, tag: tag as u64, ..Default::default() }]);
        let page = pool.results.recv_timeout(std::time::Duration::from_secs(8)).expect("worker result");
        assert!(page.error.is_none(), "{:?}", page.error);
        assert_eq!(page.request.tag, tag as u64);
        match kind {
            RequestKind::Pixels | RequestKind::Bgra => assert_eq!((page.width, page.height), (100, 50)),
            RequestKind::Text => assert!(page.text.is_some()),
        }
        assert_eq!(pool.shared.parses.load(std::sync::atomic::Ordering::Relaxed), 1, "requests reuse one parser");
    }
    assert_eq!(
        pool.stats(),
        RenderStats { parser_builds: 1, page_interpretations: 2, render_requests: 3, tile_requests: 0, text_interpretations: 1, rasterizations: 2 }
    );
    drop(pool);
    let until = std::time::Instant::now() + std::time::Duration::from_secs(8);
    while source.upgrade().is_some() {
        assert!(std::time::Instant::now() < until, "dropped pools retire their workers and release the source");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// A request cancelled while its worker waited for the shared parse must not leave that
/// worker unable to render: the abort is not a parse result.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_request_cancelled_while_waiting_for_the_parse_leaves_its_worker_usable() {
    use std::time::{Duration, Instant};

    let pool = RenderPool::new(Arc::new(ONE_PAGE_TWICE.to_vec()), 2, RenderConfig::default());
    *lock(&pool.shared.slow_parse) = Some(Duration::from_millis(500));
    let a = RenderRequest { page: 0, scale: 0.5, tag: 301, ..Default::default() };
    let c = RenderRequest { page: 1, scale: 0.5, tag: 302, ..Default::default() };
    pool.set_queue(vec![a, c]);
    let started = Instant::now();
    while lock(&pool.shared.workers).iter().filter_map(|slot| slot.active()).count() < 2 {
        assert!(started.elapsed() < Duration::from_secs(2), "both requests never started");
        std::thread::sleep(Duration::from_millis(1));
    }
    *lock(&pool.shared.slow_parse) = None;
    for round in 0..4u64 {
        let x = RenderRequest { page: 0, scale: 0.5, tag: 400 + 2 * round, ..Default::default() };
        let y = RenderRequest { page: 1, scale: 0.5, tag: 401 + 2 * round, ..Default::default() };
        pool.set_queue(vec![x, y]);
        for _ in 0..2 {
            let page = receive_before_deadline(&pool);
            assert!(page.request == x || page.request == y, "round {round}: obsolete {:?}", page.request);
            assert!(page.error.is_none(), "round {round}: {:?}", page.error);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn cancelled_parse_request_can_be_requested_again() {
    check_cancelled_parse_request_requeue(false);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn cancelled_parse_request_renewed_before_abort_is_requeued() {
    check_cancelled_parse_request_requeue(true);
}

#[test]
fn re_sent_queues_render_each_page_once() {
    let pages = 12;
    let mut pdf = format!(
        "%PDF-1.4\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [{}] /Count {pages} /MediaBox [0 0 200 200] >> endobj\n",
        (0..pages).map(|i| format!("{} 0 R", 4 + i)).collect::<Vec<_>>().join(" ")
    );
    let body: String = (0..3000).map(|k| format!("{} {} 5 5 re f\n", k * 7 % 195, k * 13 % 195)).collect();
    pdf += &format!("3 0 obj << /Length {} >> stream\n{body}endstream endobj\n", body.len());
    for i in 0..pages {
        pdf += &format!("{} 0 obj << /Type /Page /Parent 2 0 R /Contents 3 0 R >> endobj\n", 4 + i);
    }
    pdf += "trailer << /Root 1 0 R >>\n%%EOF";
    let pool = RenderPool::new(Arc::new(pdf.into_bytes()), 3, RenderConfig::default());
    let wanted: Vec<RenderRequest> =
        (0..pages).map(|page| RenderRequest { page, kind: RequestKind::Pixels, tile: None, scale: 2.0, tag: 2000, ..Default::default() }).collect();
    // The canvas's loop: take what arrived, then queue every page still missing whenever
    // that list changes (requests already rendering included).
    let mut got = vec![0; pages];
    let mut last = Vec::new();
    let t = std::time::Instant::now();
    while got.contains(&0) || lock(&pool.shared.workers).iter().any(|slot| slot.active().is_some()) {
        assert!(t.elapsed() < std::time::Duration::from_secs(30), "rendered so far: {got:?}");
        while let Some(p) = pool.try_recv() {
            assert!(p.error.is_none(), "{:?}", p.error);
            got[p.request.page] += 1;
        }
        let queue: Vec<RenderRequest> = wanted.iter().copied().filter(|r| got[r.page] == 0).collect();
        if queue != last {
            pool.set_queue(queue.clone());
            last = queue;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    while let Some(p) = pool.try_recv() {
        got[p.request.page] += 1;
    }
    assert_eq!(got, vec![1; pages]);
    assert_eq!(pool.shared.render_started.load(Ordering::Relaxed), pages, "no duplicated work was hidden by delivery filtering");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn page_pixels_are_invariant_to_render_worker_count() {
    let blue = "0 0 1 rg 10 10 30 20 re f";
    let red = "1 0 0 rg 20 5 40 35 re f";
    let pdf = format!(
        "%PDF-1.4\n\
             1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
             2 0 obj << /Type /Pages /Kids [3 0 R 5 0 R] /Count 2 /MediaBox [0 0 100 50] >> endobj\n\
             3 0 obj << /Type /Page /Parent 2 0 R /Contents 4 0 R >> endobj\n\
             4 0 obj << /Length {} >> stream\n{blue}\nendstream endobj\n\
             5 0 obj << /Type /Page /Parent 2 0 R /Contents 6 0 R >> endobj\n\
             6 0 obj << /Length {} >> stream\n{red}\nendstream endobj\n\
             trailer << /Root 1 0 R >>\n%%EOF",
        blue.len(),
        red.len()
    )
    .into_bytes();
    let bytes = Arc::new(pdf);
    let mut reference = PageRenderer::new(bytes.clone(), RenderConfig::default());
    let expected: Vec<_> = (0..2).map(|page| reference.render(RenderRequest { page, scale: 1.0, ..Default::default() })).collect();
    assert!(expected.iter().all(|page| page.error.is_none()));

    for workers in [1, 2, 4] {
        let pool = RenderPool::new(bytes.clone(), workers, RenderConfig::default());
        pool.set_queue((0..2).map(|page| RenderRequest { page, scale: 1.0, ..Default::default() }).collect());
        let mut actual = [receive_before_deadline(&pool), receive_before_deadline(&pool)];
        actual.sort_by_key(|page| page.request.page);
        for (page, (actual, expected)) in actual.iter().zip(&expected).enumerate() {
            assert!(actual.error.is_none(), "{workers} workers, page {page}: {:?}", actual.error);
            assert_eq!(
                (actual.width, actual.height, &actual.rgba),
                (expected.width, expected.height, &expected.rgba),
                "{workers} workers, page {page}"
            );
        }
    }
}

#[test]
fn inline_pool_renders_in_priority_order() {
    let pool = RenderPool::new_inline(Arc::new(ONE_PAGE.to_vec()), RenderConfig::default());
    assert!(pool.is_inline());
    assert!(pool.try_recv().is_none());
    pool.set_queue(vec![
        RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 1, ..Default::default() },
        RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 0.5, tag: 2, ..Default::default() },
    ]);
    assert_eq!(pool.try_recv().map(|p| p.request.tag), Some(1));
    assert_eq!(pool.try_recv().map(|p| (p.request.tag, p.width)), Some((2, 50)));
    assert!(pool.try_recv().is_none());
}

#[test]
fn dropping_the_pool_cancels_its_renders() {
    const TEXT: &[u8] = b"%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >> endobj
4 0 obj << /Length 35 >> stream
BT /F1 12 Tf 20 70 Td (Hello) Tj ET
endstream endobj
5 0 obj << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> endobj
trailer << /Root 1 0 R >>
%%EOF";
    let pool = RenderPool::new(Arc::new(ONE_PAGE.to_vec()), 1, RenderConfig::default());
    let flag = lock(&pool.shared.workers).first().map(|slot| slot.stop.clone()).expect("one worker");
    let settings = worker_settings(&pool.config, &flag);
    assert!(settings.cancelled.as_ref().is_some_and(|c| Arc::ptr_eq(c, &flag)));
    let shapes = Pdf::new(Arc::new(ONE_PAGE.to_vec())).expect("parses");
    let text = Pdf::new(Arc::new(TEXT.to_vec())).expect("parses");
    let pages = shapes.pages();
    let page = pages.first().expect("a page");
    let rs = RenderSettings { bg_color: WHITE, ..Default::default() };
    let blue = |s: &InterpreterSettings| {
        let p = hayro::render(page, &RenderCache::new(), s, &rs).sample(20, 30);
        [p.r, p.g, p.b, p.a] == [0, 0, 255, 255]
    };
    let glyphs = |s: &InterpreterSettings| crate::text::extract_page(&text, 0, s).map_or(0, |t| t.glyphs.len());
    assert!(blue(&settings) && glyphs(&settings) == 5, "a live pool renders and reads everything");
    drop(pool);
    assert!(flag.load(std::sync::atomic::Ordering::Relaxed));
    assert!(!blue(&settings) && glyphs(&settings) == 0, "once the pool is gone, interpretation stops before drawing");
}

/// Print preview must match output even after the same worker cached an installed face.
/// Switching back to the viewer must not retain the print resolver's missing-font result.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn print_preview_excludes_installed_fonts_without_poisoning_viewer_cache() {
    use hayro::hayro_interpret::font::FallbackFontQuery;
    use hayro::hayro_interpret::hayro_cmap::CharacterCollection;
    let query = FontQuery::Fallback(FallbackFontQuery {
        post_script_name: Some("SimSun".into()),
        character_collection: Some(CharacterCollection { family: CidFamily::AdobeGB1, supplement: 2 }),
        ..Default::default()
    });
    if super::super::system_fallback(&query).is_none() {
        eprintln!("no installed GB1 face (or SKAF_SYSTEM_FONTS=0): skipped");
        return;
    }
    let content = "BT /F1 40 Tf 5 15 Td <D6D0CEC4> Tj ET";
    let bytes = Arc::new(format!(
        "%PDF-1.7\n\
         1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
         2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
         3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 120 60] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >> endobj\n\
         4 0 obj << /Length {} >> stream\n{content}\nendstream endobj\n\
         5 0 obj << /Type /Font /Subtype /Type0 /BaseFont /SimSun /Encoding /GBK-EUC-H /DescendantFonts [6 0 R] >> endobj\n\
         6 0 obj << /Type /Font /Subtype /CIDFontType2 /BaseFont /SimSun /CIDSystemInfo << /Registry (Adobe) /Ordering (GB1) /Supplement 2 >> /FontDescriptor 7 0 R /DW 1000 >> endobj\n\
         7 0 obj << /Type /FontDescriptor /FontName /SimSun /Flags 6 /FontBBox [0 -141 1000 859] /ItalicAngle 0 /Ascent 859 /Descent -141 /CapHeight 700 /StemV 80 >> endobj\n\
         trailer << /Root 1 0 R >>\n%%EOF", content.len()
    ).into_bytes());
    let config = RenderConfig::default().on_screen();
    let mut inline = PageRenderer::new(bytes.clone(), config.clone());
    let mut output = PageRenderer::new(bytes.clone(), RenderConfig::default());
    let pool = RenderPool::new(bytes, 1, config);
    for tile in [None, Some(Tile { x: 0, y: 0, w: 120, h: 60 })] {
        // Cover both directions with a warm worker cache, including other caller tag bits.
        for tag in [PRINT_TAG | 1, 2, PRINT_TAG | 3, 4] {
            let req = RenderRequest { page: 0, scale: 1.0, tile, tag, ..Default::default() };
            let truth = output.render(req);
            assert!(truth.error.is_none(), "{:?}", truth.error);
            pool.set_queue(vec![req]);
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            let worker = loop {
                if let Some(page) = pool.try_recv() {
                    break page;
                }
                assert!(std::time::Instant::now() < deadline, "print-preview worker timed out");
                std::thread::sleep(std::time::Duration::from_millis(5));
            };
            for page in [inline.render(req), worker] {
                assert!(page.error.is_none(), "{:?}", page.error);
                if tag & PRINT_TAG != 0 {
                    assert_eq!(page.rgba, truth.rgba, "print preview must match output, tile={tile:?}");
                } else {
                    let ink = page.rgba.as_chunks::<4>().0.iter().filter(|c| c[0] < 128).count();
                    assert!(ink > 300, "viewer still draws installed Chinese glyphs: {ink}");
                }
            }
        }
    }
}
