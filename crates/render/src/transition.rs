//! The geometry of a page transition (ISO 32000-2 §12.4.4, table 164) part-way through its run:
//! which parts of the outgoing and the incoming page a presentation paints, where, and how
//! opaque. Pure functions in page fractions (0 to 1 across and down the page box on screen), so
//! the painter only scales them; nothing here touches pixels or time.
//!
//! `Effect` is the transition as a presentation plays it (the `/Trans` entries that matter for
//! each style, with the spec's defaults), `frame` the picture at progress `t`. Every frame starts
//! with the outgoing page alone (`t = 0`) and ends with the incoming page alone (`t = 1`); the
//! pieces of a frame never leave the page box.

/// A page transition as it is played: the style with the entries that style reads. Directions
/// are degrees as `/Di` gives them: 0 left to right, 90 bottom to top, 180 right to left, 270 top
/// to bottom, 315 top-left to bottom-right (Glitter; Wipe treats it the same way).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Effect {
    /// Two halves split along a horizontal (`horizontal`) or vertical line, revealing the new page
    /// from the edges inward (`inward`) or from the centre outward.
    Split { horizontal: bool, inward: bool },
    /// Strips across (`horizontal`) or down the page open together, like Venetian blinds.
    Blinds { horizontal: bool },
    /// A rectangle grows from the centre (`inward` false) or the edges close in on the centre.
    Box { inward: bool },
    /// A line sweeps across the page in `direction`, revealing the new page behind it.
    Wipe { direction: u16 },
    /// Random squares of the new page appear until it is whole.
    Dissolve,
    /// Like Dissolve, but the squares appear in a band that sweeps in `direction`.
    Glitter { direction: u16 },
    /// No effect: the new page replaces the old one.
    Replace,
    /// The new page flies in from off-screen in `direction` (or from the centre, `None`), growing
    /// from `scale`; `outward` flies the old page off instead. With `opaque` the moving page hides
    /// what is under it (it always does here: the pieces overlap in paint order).
    Fly { direction: Option<u16>, inward: bool, scale: f32 },
    /// The new page pushes the old one off the page in `direction`.
    Push { direction: u16 },
    /// The new page slides in over the old one in `direction`.
    Cover { direction: u16 },
    /// The old page slides off in `direction`, uncovering the new one beneath.
    Uncover { direction: u16 },
    /// The new page fades in over the old one.
    Fade,
}

/// A part of a page to paint: `src` is the part of that page, `dst` where it goes, both as
/// fractions `[x0, y0, x1, y1]` of the page box (y down), `alpha` its opacity.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Piece {
    pub src: [f32; 4],
    pub dst: [f32; 4],
    pub alpha: f32,
}

/// One moment of a transition: the pieces of the outgoing page, then of the incoming page, in
/// paint order (later pieces over earlier ones).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Frame {
    pub outgoing: Vec<Piece>,
    pub incoming: Vec<Piece>,
}

/// Strips in Blinds, and cells per side in Dissolve and Glitter.
const BLINDS: usize = 8;
const GRID: usize = 8;
/// Strips that approximate a diagonal sweep.
const DIAGONAL_STRIPS: usize = 16;
const FULL: [f32; 4] = [0.0, 0.0, 1.0, 1.0];

impl Effect {
    pub fn from_parts(style: &str, horizontal: bool, inward: bool, direction: Option<u16>, scale: f32) -> Self {
        let axis = direction.filter(|&angle| angle < 360 && angle % 90 == 0);
        let direction = direction.filter(|&angle| angle == 315).or(axis).unwrap_or_default();
        use Effect::*;
        match style {
            "Fade" => Fade,
            "Dissolve" => Dissolve,
            "Cover" => Cover { direction },
            "Push" => Push { direction },
            "Uncover" => Uncover { direction },
            "Wipe" => Wipe { direction },
            "Glitter" => Glitter { direction },
            "Box" => Box { inward },
            "Blinds" => Blinds { horizontal },
            "Split" => Split { horizontal, inward },
            "Fly" => Fly { direction: axis, inward, scale: if scale > 0. && scale < 1. { scale } else { 1. } },
            _ => Replace,
        }
    }
}
fn at(src: [f32; 4]) -> Piece {
    Piece { dst: src, src, alpha: 1. }
}
fn whole(alpha: f32) -> Piece {
    Piece { alpha, ..at(FULL) }
}
fn strip(horizontal: bool, lo: f32, hi: f32) -> Piece {
    let mut rect = FULL;
    let coord = usize::from(horizontal);
    rect[coord] = lo;
    rect[coord + 2] = hi;
    at(rect)
}
fn moving(direction: Option<u16>, distance: f32, size: f32) -> Vec<Piece> {
    if !size.is_finite() || size <= 0. {
        return vec![];
    }
    let mut low = [(1. - size) * 0.5; 2];
    if let Some(angle) = direction {
        let axis = usize::from(matches!(angle, 90 | 270));
        low[axis] += if matches!(angle, 90 | 180) { -distance } else { distance };
    }
    let mut piece = whole(1.);
    for (k, origin) in low.into_iter().enumerate() {
        let l = origin.max(0.);
        let h = (origin + size).min(1.);
        if h <= l {
            return vec![];
        }
        piece.dst[k] = l;
        piece.dst[k + 2] = h;
        piece.src[k] = ((l - origin) / size).clamp(0., 1.);
        piece.src[k + 2] = ((h - origin) / size).clamp(0., 1.);
    }
    vec![piece]
}
fn wipe(angle: u16, t: f32) -> Vec<Piece> {
    if angle == 315 {
        let step = (DIAGONAL_STRIPS as f32).recip();
        return (0..DIAGONAL_STRIPS)
            .map(|k| k as f32 * step)
            .map_while(|x| {
                let y = (t * 2. - x - step * 0.5).min(1.);
                (y > 0.).then(|| at([x, 0., x + step, y]))
            })
            .collect();
    }
    let (a, b) = if matches!(angle, 90 | 180) { (1. - t, 1.) } else { (0., t) };
    vec![strip(matches!(angle, 90 | 270), a, b)]
}
const CELLS: usize = GRID * GRID;
/// Precompute every ordering once. A frame uses just a prefix of one array.
fn mosaic(direction: Option<u16>, t: f32) -> Vec<Piece> {
    use std::sync::LazyLock;
    static PATTERNS: LazyLock<[[Piece; CELLS]; 6]> = LazyLock::new(|| {
        std::array::from_fn(|style| {
            let mut cells: [(u32, Piece); CELLS] = std::array::from_fn(|i| {
                let (x, y) = (i % GRID, i / GRID);
                let rank = match style {
                    1 => x * 2,
                    2 => (GRID - 1 - y) * 2,
                    3 => (GRID - 1 - x) * 2,
                    4 => y * 2,
                    5 => x + y,
                    _ => 0,
                };
                let mut mix = (i as u32).wrapping_add(97).wrapping_mul(0x85eb_ca6b);
                mix = (mix ^ (mix >> 16)).wrapping_mul(0xc2b2_ae35);
                let tile = [x, y, x + 1, y + 1].map(|a| a as f32 / GRID as f32);
                (rank as u32 * 1024 + (mix >> 20), at(tile))
            });
            cells.sort_unstable_by_key(|(rank, _)| *rank);
            cells.map(|(_, p)| p)
        })
    });
    let index = match direction {
        None => 0,
        Some(90) => 2,
        Some(180) => 3,
        Some(270) => 4,
        Some(315) => 5,
        _ => 1,
    };
    PATTERNS[index][..(t * CELLS as f32).round() as usize].to_vec()
}
pub fn frame(effect: &Effect, t: f32) -> Frame {
    use Effect::*;
    let mut result = Frame { outgoing: vec![whole(1.)], incoming: Vec::new() };
    if t.is_finite() && t <= 0. {
        return result;
    }
    if t >= 1. || !t.is_finite() || *effect == Replace {
        return Frame { outgoing: vec![], incoming: result.outgoing };
    }
    let half = t * 0.5;
    result.incoming = match *effect {
        Fade => vec![whole(t)],
        Wipe { direction } => wipe(direction, t),
        Split { horizontal, inward: true } => vec![strip(horizontal, 0., half), strip(horizontal, 1. - half, 1.)],
        Split { horizontal, inward: false } => vec![strip(horizontal, 0.5 - half, 0.5 + half)],
        Blinds { horizontal } => (0..BLINDS)
            .map(|i| {
                let step = 1. / BLINDS as f32;
                let at = i as f32 * step;
                strip(horizontal, at, at + t * step)
            })
            .collect(),
        Box { inward: false } => vec![at([0.5 - half, 0.5 - half, 0.5 + half, 0.5 + half])],
        Box { inward: true } => {
            vec![strip(true, 0., half), strip(true, 1. - half, 1.), at([0., half, half, 1. - half]), at([1. - half, half, 1., 1. - half])]
        }
        Dissolve => mosaic(None, t),
        Glitter { direction } => mosaic(Some(direction), t),
        Push { direction } | Cover { direction } | Uncover { direction } => {
            if !matches!(effect, Cover { .. }) {
                result.outgoing = moving(Some(direction), t, 1.);
            }
            if matches!(effect, Uncover { .. }) { vec![whole(1.)] } else { moving(Some(direction), t - 1., 1.) }
        }
        Fly { direction, inward, scale } => {
            let distance = if inward { t - 1. } else { t };
            let pieces = moving(direction, distance, 1. - distance.abs() * (1. - scale));
            if inward { pieces } else { std::mem::replace(&mut result.outgoing, pieces) }
        }
        Replace => vec![whole(1.)],
    };
    result
}
#[cfg(test)]
mod tests {
    use super::*;

    fn area(p: &Piece) -> f32 {
        (p.dst[2] - p.dst[0]).max(0.0) * (p.dst[3] - p.dst[1]).max(0.0)
    }

    fn inside(p: &Piece) -> bool {
        p.dst.iter().chain(p.src.iter()).all(|v| (-1e-4..=1.0 + 1e-4).contains(v)) && p.dst[0] <= p.dst[2] && p.dst[1] <= p.dst[3]
    }

    fn all_effects() -> Vec<Effect> {
        let mut v = vec![
            Effect::Replace,
            Effect::Fade,
            Effect::Dissolve,
            Effect::Split { horizontal: true, inward: true },
            Effect::Split { horizontal: false, inward: false },
            Effect::Blinds { horizontal: true },
            Effect::Blinds { horizontal: false },
            Effect::Box { inward: true },
            Effect::Box { inward: false },
        ];
        for d in [0, 90, 180, 270, 315] {
            v.push(Effect::Wipe { direction: d });
            v.push(Effect::Glitter { direction: d });
        }
        for d in [0, 90, 180, 270] {
            v.push(Effect::Push { direction: d });
            v.push(Effect::Cover { direction: d });
            v.push(Effect::Uncover { direction: d });
            v.push(Effect::Fly { direction: Some(d), inward: true, scale: 0.5 });
            v.push(Effect::Fly { direction: Some(d), inward: false, scale: 1.0 });
        }
        v.push(Effect::Fly { direction: None, inward: true, scale: 0.25 });
        v
    }

    #[test]
    fn every_effect_starts_with_the_old_page_ends_with_the_new_and_stays_on_the_page() {
        for e in all_effects() {
            let start = frame(&e, 0.0);
            assert_eq!((start.outgoing.len(), start.incoming.len()), (1, 0), "{e:?} at 0");
            assert_eq!(start.outgoing[0], whole(1.0));
            let end = frame(&e, 1.0);
            assert_eq!((end.outgoing.len(), end.incoming.len()), (0, 1), "{e:?} at 1");
            assert_eq!(end.incoming[0], whole(1.0));
            assert_eq!(frame(&e, f32::NAN), end, "{e:?}: a non-number is the end");
            assert_eq!(frame(&e, -3.0), start);
            for k in 1..20 {
                let f = frame(&e, k as f32 / 20.0);
                for p in f.outgoing.iter().chain(f.incoming.iter()) {
                    assert!(inside(p), "{e:?} at {k}/20: {p:?} leaves the page");
                    assert!((0.0..=1.0).contains(&p.alpha));
                }
            }
        }
    }

    #[test]
    fn reveals_grow_with_time() {
        // For every effect that reveals the new page in place, the revealed area never shrinks.
        for e in all_effects().into_iter().filter(|e| {
            !matches!(e, Effect::Replace | Effect::Fade | Effect::Push { .. } | Effect::Cover { .. } | Effect::Uncover { .. } | Effect::Fly { .. })
        }) {
            let mut last = 0.0;
            for k in 0..=20 {
                let f = frame(&e, k as f32 / 20.0);
                let a: f32 = f.incoming.iter().map(area).sum();
                assert!(a + 1e-4 >= last, "{e:?}: revealed area fell from {last} to {a} at {k}/20");
                last = a;
            }
            assert!((last - 1.0).abs() < 1e-4, "{e:?} ends whole: {last}");
        }
    }

    #[test]
    fn wipes_sweep_in_their_direction() {
        let f = frame(&Effect::Wipe { direction: 0 }, 0.25);
        assert_eq!(f.incoming, vec![at([0.0, 0.0, 0.25, 1.0])], "left to right");
        assert_eq!(frame(&Effect::Wipe { direction: 90 }, 0.25).incoming, vec![at([0.0, 0.75, 1.0, 1.0])], "bottom to top");
        assert_eq!(frame(&Effect::Wipe { direction: 180 }, 0.25).incoming, vec![at([0.75, 0.0, 1.0, 1.0])], "right to left");
        assert_eq!(frame(&Effect::Wipe { direction: 270 }, 0.25).incoming, vec![at([0.0, 0.0, 1.0, 0.25])], "top to bottom");
        // Diagonal: the top-left corner first, the bottom-right last.
        let d = frame(&Effect::Wipe { direction: 315 }, 0.25);
        assert!(!d.incoming.is_empty() && d.incoming[0].dst[0] == 0.0 && d.incoming[0].dst[3] > 0.0, "{:?}", d.incoming);
        assert!(d.incoming.iter().all(|p| p.dst[0] < 0.5), "nothing past the middle yet: {:?}", d.incoming);
    }

    #[test]
    fn split_box_and_blinds_open_where_they_say() {
        let h = frame(&Effect::Split { horizontal: true, inward: true }, 0.5).incoming;
        assert_eq!(h, vec![at([0.0, 0.0, 1.0, 0.25]), at([0.0, 0.75, 1.0, 1.0])], "from the top and bottom edges");
        let v = frame(&Effect::Split { horizontal: false, inward: false }, 0.5).incoming;
        assert_eq!(v, vec![at([0.25, 0.0, 0.75, 1.0])], "a vertical band from the centre");
        let b = frame(&Effect::Box { inward: false }, 0.5).incoming;
        assert_eq!(b, vec![at([0.25, 0.25, 0.75, 0.75])]);
        let bi = frame(&Effect::Box { inward: true }, 0.5).incoming;
        assert_eq!(bi.len(), 4);
        assert!((bi.iter().map(area).sum::<f32>() - 0.75).abs() < 1e-5, "a 0.5 hole is left in the middle");
        let blinds = frame(&Effect::Blinds { horizontal: true }, 0.5).incoming;
        assert_eq!(blinds.len(), BLINDS);
        assert_eq!(blinds[1], at([0.0, 0.125, 1.0, 0.1875]), "each strip opens from its top");
    }

    #[test]
    fn dissolve_and_glitter_show_a_share_of_cells_in_a_fixed_order() {
        let half = frame(&Effect::Dissolve, 0.5).incoming;
        assert_eq!(half.len(), GRID * GRID / 2);
        assert_eq!(frame(&Effect::Dissolve, 0.5).incoming, half, "the same every time");
        let quarter = frame(&Effect::Dissolve, 0.25).incoming;
        assert_eq!(&half[..quarter.len()], &quarter[..], "cells only ever join");
        assert!(half.windows(2).any(|w| w[0].dst[1] != w[1].dst[1] || w[0].dst[0] + 0.125 != w[1].dst[0]), "not in reading order");
        // Glitter sweeps: at a third, every cell shown is in the left half for direction 0.
        let g = frame(&Effect::Glitter { direction: 0 }, 0.3).incoming;
        assert!(!g.is_empty() && g.iter().all(|p| p.dst[0] < 0.5), "{g:?}");
        let g = frame(&Effect::Glitter { direction: 270 }, 0.3).incoming;
        assert!(g.iter().all(|p| p.dst[1] < 0.5), "top first: {g:?}");
    }

    #[test]
    fn push_cover_uncover_and_fly_move_whole_pages() {
        let f = frame(&Effect::Push { direction: 0 }, 0.25);
        assert_eq!(f.outgoing, vec![Piece { src: [0.0, 0.0, 0.75, 1.0], dst: [0.25, 0.0, 1.0, 1.0], alpha: 1.0 }], "the old page moves right");
        assert_eq!(
            f.incoming,
            vec![Piece { src: [0.75, 0.0, 1.0, 1.0], dst: [0.0, 0.0, 0.25, 1.0], alpha: 1.0 }],
            "the new page comes in from the left"
        );
        let f = frame(&Effect::Push { direction: 270 }, 0.5);
        assert_eq!(f.incoming[0].dst, [0.0, 0.0, 1.0, 0.5], "top to bottom");
        let c = frame(&Effect::Cover { direction: 180 }, 0.25);
        assert_eq!(
            (c.outgoing, c.incoming[0].dst),
            (vec![whole(1.0)], [0.75, 0.0, 1.0, 1.0]),
            "the old page stays, the new slides in from the right"
        );
        let u = frame(&Effect::Uncover { direction: 90 }, 0.25);
        assert_eq!((u.incoming, u.outgoing[0].dst), (vec![whole(1.0)], [0.0, 0.0, 1.0, 0.75]), "the old page slides up off the new one");
        // Fly in from the centre: a quarter-size page in the middle at the start, growing.
        let f = frame(&Effect::Fly { direction: None, inward: true, scale: 0.25 }, 0.5);
        let p = f.incoming[0];
        assert_eq!(p.src, FULL, "the whole page, small");
        assert!((p.dst[2] - p.dst[0] - 0.625).abs() < 1e-5 && (p.dst[0] - 0.1875).abs() < 1e-5, "{p:?}");
        // Fly in from the left: off-page at the start, so nothing to paint yet.
        assert!(frame(&Effect::Fly { direction: Some(0), inward: true, scale: 1.0 }, 1e-3).incoming.first().is_some_and(|p| p.dst[2] < 0.01));
        // Fly out: the old page leaves to the right over the new page.
        let f = frame(&Effect::Fly { direction: Some(0), inward: false, scale: 1.0 }, 0.5);
        assert_eq!((f.incoming, f.outgoing[0].dst), (vec![whole(1.0)], [0.5, 0.0, 1.0, 1.0]));
    }

    #[test]
    fn effects_come_from_trans_parts_with_the_defaults() {
        assert_eq!(Effect::from_parts("Wipe", true, true, Some(270), 1.0), Effect::Wipe { direction: 270 });
        assert_eq!(
            Effect::from_parts("Wipe", true, true, Some(45), 1.0),
            Effect::Wipe { direction: 0 },
            "a direction outside the five is the default"
        );
        assert_eq!(Effect::from_parts("Split", false, false, Some(90), 1.0), Effect::Split { horizontal: false, inward: false });
        assert_eq!(Effect::from_parts("Fly", true, true, None, 0.5), Effect::Fly { direction: None, inward: true, scale: 0.5 });
        assert_eq!(
            Effect::from_parts("Fly", true, false, Some(315), f32::NAN),
            Effect::Fly { direction: None, inward: false, scale: 1.0 },
            "Fly has no diagonal; a bad scale is 1"
        );
        assert_eq!(Effect::from_parts("Swirl", true, true, Some(0), 1.0), Effect::Replace);
        assert_eq!(Effect::from_parts("R", true, true, Some(0), 1.0), Effect::Replace);
    }
}
