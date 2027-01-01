//! Worker and scratch-buffer reuse shared by the page and icon rasterizers.

use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use vello_cpu::{RenderContext, RenderSettings};

const MAX_SPARES: usize = 2;
const OVERSIZED_PIXELS: u64 = 4_000_000;
const OVERSIZED_SHRINK_STREAK: u32 = 4;

struct Buffer {
    context: Box<RenderContext>,
    high_water: u64,
    small_after_large: u32,
}

impl Buffer {
    fn prepare(reuse: Option<Self>, w: u16, h: u16, threads: u16, pixels: u64) -> Self {
        if let Some(mut buffer) = reuse {
            buffer.context.reset_and_resize(w, h);
            buffer.high_water = buffer.high_water.max(pixels);
            buffer
        } else {
            let settings = RenderSettings { num_threads: threads, ..RenderSettings::default() };
            Self { context: Box::new(RenderContext::new_with(w, h, settings)), high_water: pixels, small_after_large: 0 }
        }
    }

    fn retain_primary(&mut self, pixels: u64) -> bool {
        if self.high_water > OVERSIZED_PIXELS && pixels <= OVERSIZED_PIXELS {
            self.small_after_large += 1;
        } else {
            self.small_after_large = 0;
        }
        self.small_after_large < OVERSIZED_SHRINK_STREAK
    }
}

struct Idle {
    worker: Option<Buffer>,
    serial: [Option<Buffer>; MAX_SPARES],
    #[cfg(test)]
    built: usize,
}

/// The worker context does not wait on the pool during a render or put work under the mutex.
pub(crate) struct ContextPool {
    busy: AtomicBool,
    idle: Mutex<Idle>,
}

pub(crate) static CONTEXTS: ContextPool = ContextPool::new();

/// Releases the worker slot even if taking the context, drawing, or resetting unwinds.
enum Lease<'a> {
    Threaded { owner: &'a ContextPool, threads: u16 },
    Serial(&'a ContextPool),
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        if let Self::Threaded { owner, .. } = self {
            owner.busy.store(false, Ordering::Release);
        }
    }
}

/// A finished render is explicitly returned. Dropping a partial render discards its state.
pub(crate) struct PooledContext<'a> {
    buffer: Buffer,
    lease: Lease<'a>,
    pixels: u64,
}

impl Deref for PooledContext<'_> {
    type Target = RenderContext;

    fn deref(&self) -> &Self::Target {
        &self.buffer.context
    }
}

impl DerefMut for PooledContext<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.buffer.context
    }
}

impl ContextPool {
    pub(crate) const fn new() -> Self {
        Self {
            busy: AtomicBool::new(false),
            idle: Mutex::new(Idle {
                worker: None,
                serial: [const { None }; MAX_SPARES],
                #[cfg(test)]
                built: 0,
            }),
        }
    }

    fn idle(&self) -> MutexGuard<'_, Idle> {
        self.idle.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn take(&self, w: u16, h: u16) -> PooledContext<'_> {
        let pixels = u64::from(w) * u64::from(h);
        let threads = crate::default_threads();
        let lease = if threads != 0 && self.busy.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_ok() {
            Lease::Threaded { owner: self, threads }
        } else {
            Lease::Serial(self)
        };
        let (reuse, threads) = {
            let mut idle = self.idle();
            let (picked, threads) = match &lease {
                Lease::Threaded { threads, .. } => (idle.worker.take(), *threads),
                Lease::Serial(_) => {
                    let slot = idle
                        .serial
                        .iter_mut()
                        .filter(|slot| slot.is_some())
                        .min_by_key(|slot| slot.as_ref().map_or(u64::MAX, |buffer| buffer.high_water.abs_diff(pixels)));
                    (slot.and_then(Option::take), 0)
                }
            };
            #[cfg(test)]
            if picked.is_none() {
                idle.built += 1;
            }
            (picked, threads)
        };
        let buffer = Buffer::prepare(reuse, w, h, threads, pixels);
        PooledContext { buffer, lease, pixels }
    }

    pub(crate) fn give_back(&self, ctx: PooledContext<'_>) {
        let PooledContext { mut buffer, lease, pixels } = ctx;
        match &lease {
            Lease::Threaded { owner, .. } => {
                if buffer.retain_primary(pixels) {
                    let old = owner.idle().worker.replace(buffer);
                    drop(old);
                }
            }
            Lease::Serial(owner) if buffer.high_water <= OVERSIZED_PIXELS => {
                // The lease stays outside the lock, and discarded buffers are dropped after unlocking.
                let mut idle = owner.idle();
                if let Some(free) = idle.serial.iter_mut().find(|slot| slot.is_none()) {
                    *free = Some(buffer);
                }
            }
            Lease::Serial(_) => {}
        }
    }

    #[cfg(test)]
    fn built(&self) -> usize {
        self.idle().built
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MAX_SIDE, RenderOptions, Rendered, render_page, render_region};
    use document::props::{Highlight, Rgb};
    use document::{Document, Pos};
    use layout::{LayoutCache, LayoutOptions, layout};
    use vello_cpu::kurbo::{Affine, BezPath, Rect, Shape, Stroke};
    use vello_cpu::{PixmapMut, Resources, peniko};

    fn path(rects: [Rect; 2]) -> BezPath {
        BezPath::from_vec(rects.into_iter().flat_map(|rect| rect.to_path(0.1)).collect())
    }

    fn geometry(ctx: &mut RenderContext, w: u16, h: u16) -> Rendered {
        let (x, y) = (f64::from(w), f64::from(h));
        let canvas = Rect::new(0.0, 0.0, x, y);
        let purple = peniko::Color::from_rgba8(61, 24, 135, 255);
        ctx.set_paint(peniko::Color::WHITE);
        ctx.fill_rect(&canvas);
        ctx.set_paint(purple);
        ctx.fill_path(&path([Rect::new(0.0, 0.0, x * 0.5, y * 0.5), Rect::new(x * 0.1, y * 0.1, x * 0.4, y * 0.4)]));
        let stops = [(0.0, purple), (1.0, peniko::Color::WHITE)];
        ctx.set_paint(peniko::Gradient::new_linear((0.0, 0.0), (x, y * 0.9)).with_stops(stops.as_slice()));
        ctx.fill_rect(&Rect::new(0.0, y * 0.6, x, y));
        ctx.set_transform(Affine::translate((x * 0.7, y * 0.4)) * Affine::rotate(0.22));
        ctx.set_paint(peniko::Color::from_rgba8(8, 153, 138, 255));
        ctx.set_stroke(Stroke::new((x.min(y) * 0.15).max(0.8)));
        ctx.stroke_rect(&Rect::new(-x * 0.18, -y * 0.23, x * 0.14, y * 0.12));
        ctx.set_transform(Affine::IDENTITY);
        ctx.set_fill_rule(peniko::Fill::EvenOdd);
        ctx.push_clip_layer(&Rect::new(x * 0.1, 0.0, x * 0.9, y).to_path(0.1));
        ctx.push_opacity_layer(0.62);
        ctx.fill_path(&path([Rect::new(0.0, 0.0, x, y), Rect::new(x * 0.2, y * 0.3, x * 0.8, y * 0.7)]));
        ctx.pop_layer();
        ctx.pop_layer();
        ctx.flush();
        let mut pixels = vec![0; usize::from(w) * usize::from(h) * 4];
        ctx.render(PixmapMut::new(w, h, &mut pixels).expect("image"), &mut Resources::new());
        Rendered::with_pixels([w.into(), h.into()], pixels)
    }

    fn pooled(pool: &ContextPool, w: u16, h: u16) -> Rendered {
        let mut context = pool.take(w, h);
        let image = geometry(&mut context, w, h);
        pool.give_back(context);
        assert_eq!(image.pixels.len(), usize::from(w) * usize::from(h) * 4);
        image
    }

    fn fresh(w: u16, h: u16) -> Rendered {
        let mut context = RenderContext::new(w, h);
        geometry(&mut context, w, h)
    }

    fn matches(left: &Rendered, right: &Rendered) {
        assert_eq!((left.width(), left.height()), (right.width(), right.height()));
        assert!(left.pixels == right.pixels, "rasters differ at {}×{}", left.width(), left.height());
    }

    #[test]
    fn retained_context_matches_fresh_raster_across_size_changes() {
        let pool = ContextPool::new();
        let edge = MAX_SIDE as u16;
        for (w, h) in [(513, 392), (1, 1), (2, 1888), (2031, 3), (edge, 1), (1, edge), (513, 392), (101, 73)] {
            matches(&pooled(&pool, w, h), &fresh(w, h));
        }
        for i in 0..50 {
            pooled(&pool, 40 + i, 35 + i);
        }
        assert_eq!(pool.built(), 1);
        assert_eq!(pool.take(16, 16).is_multi_threaded(), crate::default_threads() != 0);
    }

    #[test]
    fn reuse_discards_unflushed_paths_and_resets_all_brush_state() {
        let (w, h) = (230, 153);
        let expected = fresh(w, h);
        let pool = ContextPool::new();
        let mut borrowed = pool.take(w, h);
        borrowed.set_transform(Affine::translate((80.0, 35.0)) * Affine::rotate(0.85));
        borrowed.set_paint(peniko::Color::from_rgba8(255, 44, 52, 255));
        borrowed.set_paint_transform(Affine::translate((26.0, 19.0)));
        borrowed.set_stroke(Stroke::new(15.7));
        borrowed.set_fill_rule(peniko::Fill::EvenOdd);
        borrowed.push_opacity_layer(0.7);
        borrowed.stroke_rect(&Rect::new(-20.0, -20.0, 240.0, 165.0));
        borrowed.fill_rect(&Rect::new(-40.0, 0.0, 30.0, 160.0));
        pool.give_back(borrowed);
        matches(&pooled(&pool, w, h), &expected);
        matches(&pooled(&pool, 90, 65), &fresh(90, 65));

        let mut bad_rule = RenderContext::new(w, h);
        bad_rule.set_fill_rule(peniko::Fill::EvenOdd);
        let mut bad_paint = RenderContext::new(w, h);
        bad_paint.set_paint_transform(Affine::translate((26.0, 19.0)));
        assert!(geometry(&mut bad_rule, w, h).pixels != expected.pixels);
        assert!(geometry(&mut bad_paint, w, h).pixels != expected.pixels);
        assert_eq!(pool.built(), 1);
    }

    #[test]
    fn panicking_draw_drops_the_buffer_and_reopens_its_slot() {
        let pool = ContextPool::new();
        let outcome = std::panic::catch_unwind(|| {
            let mut borrowed = pool.take(91, 63);
            borrowed.push_opacity_layer(0.18);
            borrowed.fill_rect(&Rect::new(7.0, 4.0, 70.0, 51.0));
            panic!("abandoned render");
        });
        assert!(outcome.is_err());
        assert_eq!(pool.built(), 1);
        matches(&pooled(&pool, 91, 63), &fresh(91, 63));
        assert_eq!(pool.built(), 2);
        let outer = pool.take(40, 38);
        let inner = pool.take(38, 40);
        assert_eq!(pool.built(), 3);
        pool.give_back(inner);
        pool.give_back(outer);
        pooled(&pool, 40, 38);
        assert_eq!(pool.built(), 3);
    }

    #[test]
    fn parallel_draws_borrow_independent_contexts() {
        let pool = ContextPool::new();
        let ready = std::sync::Barrier::new(2);
        let render = |w, h| {
            let mut lease = pool.take(w, h);
            ready.wait();
            let image = geometry(&mut lease, w, h);
            pool.give_back(lease);
            image
        };
        let (wide, tall) = std::thread::scope(|scope| {
            let wide = scope.spawn(|| render(173, 91));
            let tall = scope.spawn(|| render(86, 165));
            (wide.join().expect("wide render"), tall.join().expect("tall render"))
        });
        matches(&wide, &fresh(173, 91));
        matches(&tall, &fresh(86, 165));
        assert_eq!(pool.built(), 2);
        pooled(&pool, 86, 165);
        assert_eq!(pool.built(), 2);
    }

    #[test]
    fn region_and_icon_renders_remain_stable_across_hostile_sizes() {
        let mut doc = Document::from_text("Pages and icons borrow the same scratch space.");
        doc.settings.page_color = Some(Rgb(237, 232, 244));
        doc.format_range(&Pos::body(0, 10), &Pos::body(0, 15), &|style| style.highlight = Some(Highlight::Yellow)).expect("highlight");
        let document = layout(&doc, &mut LayoutCache::new(), &LayoutOptions::default());
        let page = &document.pages[0];
        let opts = RenderOptions::default();
        let region = |w, h| render_region(&doc, page, w, h, Affine::scale(1.25), &opts);
        let snapshot = region(356, 271);
        let icon = || crate::icon_lib::render(&crate::icon_lib::ICONS[0], 47, Rgb(52, 77, 164));
        let icon_snapshot = icon();
        for (w, h) in [(0, 0), (0, 37), (11, 0), (u32::MAX, 1), (1, u32::MAX), (900, 1150)] {
            let out = region(w, h);
            assert_eq!((out.width(), out.height()), (w.clamp(1, MAX_SIDE), h.clamp(1, MAX_SIDE)));
            assert_eq!(out.pixels.len() as u32, out.width() * out.height() * 4);
        }
        matches(&snapshot, &region(356, 271));
        matches(&icon_snapshot, &icon());
        matches(&render_page(&doc, page, f32::NAN, &opts), &render_page(&doc, page, 1.0, &opts));
        assert!(CONTEXTS.built() > 0);
    }

    #[test]
    fn repeated_overlapping_leases_settle_at_their_peak() {
        let registry = ContextPool::new();
        for _ in 0..6 {
            let page = registry.take(317, 208);
            let thumbnail = registry.take(81, 39);
            registry.give_back(thumbnail);
            registry.give_back(page);
            assert_eq!(registry.built(), 2);
        }
    }

    #[test]
    fn oversized_serial_buffers_are_discarded_and_workers_shrink() {
        let registry = ContextPool::new();
        let primary = registry.take(2400, 2400);
        let worker_enabled = primary.is_multi_threaded();
        let secondary = registry.take(2360, 2270);
        assert!(!secondary.is_multi_threaded());
        registry.give_back(secondary);
        registry.give_back(primary);
        assert!(registry.idle().serial.iter().all(Option::is_none));

        if worker_enabled {
            for step in 1..=OVERSIZED_SHRINK_STREAK {
                let resized = registry.take(161, 193);
                assert_eq!(registry.built(), 2);
                registry.give_back(resized);
                assert_eq!(registry.idle().worker.is_some(), step < OVERSIZED_SHRINK_STREAK);
            }
        }
        let reduced = registry.take(161, 193);
        assert_eq!(registry.built(), 3);
        assert!(reduced.buffer.high_water < OVERSIZED_PIXELS);
    }

    #[test]
    fn additional_serial_leases_do_not_grow_idle_storage() {
        let registry = ContextPool::new();
        let bound = MAX_SPARES + usize::from(crate::default_threads() != 0);
        let leases = (0..bound + 2).map(|_| registry.take(91, 78)).collect::<Vec<_>>();
        for lease in leases {
            registry.give_back(lease);
        }
        let baseline = registry.built();
        let reused = (0..bound).map(|_| registry.take(91, 78)).collect::<Vec<_>>();
        assert_eq!(registry.built(), baseline);
        let uncached = registry.take(91, 78);
        assert_eq!(registry.built(), baseline + 1);
        registry.give_back(uncached);
        for lease in reused {
            registry.give_back(lease);
        }
        assert_eq!(registry.idle().serial.iter().flatten().count(), MAX_SPARES);
    }
}
