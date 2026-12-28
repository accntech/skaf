//! Printed controls whose meaning depends on their neighbours.
use super::{
    Candidate, DetectionNames, DetectionPlan, Kind, MAX_DETECTION_BOXES, Word, checkbox_label, label_for, label_text, mid, rectangles_overlap,
    sort_reading_order,
};
use std::collections::HashSet;

type Rect = [f64; 4];

fn button_size([x, y, right, top]: Rect) -> bool {
    let (w, h) = (right - x, top - y);
    (5.0..=22.0).contains(&w) && (5.0..=22.0).contains(&h) && (0.82..=1.22).contains(&(w / h))
}

/// Require a closed round outline with samples all the way round, not just a curved corner.
pub(super) fn circle(points: &[[f64; 2]]) -> Option<Rect> {
    let &[x, y] = points.first()?;
    let &[end_x, end_y] = points.last()?;
    if points.len() < 9 || (x - end_x).hypot(y - end_y) > 0.5 {
        return None;
    }
    let bounds = points.iter().fold([x, y, x, y], |[l, b, r, t], &[a, d]| [l.min(a), b.min(d), r.max(a), t.max(d)]);
    if !button_size(bounds) {
        return None;
    }
    let [l, b, r, t] = bounds;
    let mut quadrants = 0;
    for &[a, d] in points {
        let dx = 2.0 * (a - l) / (r - l) - 1.0;
        let dy = 2.0 * (d - b) / (t - b) - 1.0;
        if !(0.88..=1.12).contains(&dx.hypot(dy)) {
            return None;
        }
        if dx.abs() > 0.2 && dy.abs() > 0.2 {
            quadrants |= 1 << (usize::from(dx > 0.0) + 2 * usize::from(dy > 0.0));
        }
    }
    (quadrants == 15).then_some(bounds)
}

fn signing_label(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let words: Vec<_> = lower.split(|c: char| !c.is_alphanumeric()).filter(|s| !s.is_empty()).collect();
    if words.iter().any(|w| matches!(*w, "date" | "time" | "required" | "instructions")) {
        return false;
    }
    words.iter().any(|w| matches!(*w, "signature" | "signatures" | "signatory"))
        || matches!(words.as_slice(), ["sign"] | ["signed"])
        || words.windows(2).any(|pair| matches!(pair, ["sign", "here"] | ["signed", "by"]))
}

pub(super) fn recognize_signature(candidate: &mut Candidate, labels: &[&Word]) {
    let [left, bottom, right, top] = candidate.rect;
    // A signing line is often captioned below, directly alongside a separately captioned date.
    let below = labels.iter().copied().filter(|word| {
        let [x, _, end, y] = word.rect;
        (bottom - 20.0..=bottom + 1.0).contains(&y) && (left - 2.0..=right + 2.0).contains(&((x + end) * 0.5))
    });
    if let Some(nearest) = below.clone().map(|word| mid(word.rect)).max_by(f64::total_cmp) {
        let caption = label_text(below.filter(|w| (mid(w.rect) - nearest).abs() < 3.0).map(|w| w.text.as_str()));
        if signing_label(&caption) {
            candidate.kind = Kind::Signature;
            candidate.name = caption;
            return;
        }
    }
    // Limit the reach of a side label so one signature prompt cannot claim a second line.
    if signing_label(&candidate.name)
        && labels.iter().any(|word| {
            let [x, y, end, _] = word.rect;
            (end <= left + 1.0 && end >= left - 40.0 && (mid(word.rect) - mid(candidate.rect)).abs() < (top - bottom) * 0.7)
                || (y >= top - 1.0 && y < top + 24.0 && x < right && end > left - 4.0)
        })
    {
        candidate.kind = Kind::Signature;
    }
}

fn together(a: Rect, b: Rect, horizontal: bool, words: &[&Word]) -> bool {
    if ((a[2] - a[0]) - (b[2] - b[0])).abs() > 2.5 {
        return false;
    }
    let aligned = if horizontal {
        (mid(a) - mid(b)).abs() <= 3.0 && (0.0..=150.0).contains(&(b[0] - a[2]))
    } else {
        (a[0] - b[0]).abs() <= 3.0 && (0.0..=26.0).contains(&(a[1] - b[3]))
    };
    aligned
        && !words.iter().any(|w| {
            let between = if horizontal {
                w.rect[0] >= a[2] && w.rect[2] <= b[0] && (mid(w.rect) - mid(a)).abs() < 7.0
            } else {
                w.rect[0] < a[2] + 120.0 && w.rect[2] > a[0] - 10.0 && mid(w.rect) < a[1] && mid(w.rect) > b[3]
            };
            between && w.text.trim_end().ends_with([':', '?'])
        })
}

// Prefer rows (a matrix of Yes/No questions), then look for vertical lists among the singletons.
fn groups(mut circles: Vec<Rect>, words: &[&Word]) -> Vec<Vec<Rect>> {
    let mut groups = Vec::new();
    for horizontal in [true, false] {
        if !horizontal {
            circles.sort_by(|a, b| a[0].total_cmp(&b[0]));
            let mut start = 0;
            while start < circles.len() {
                let end = start + circles[start..].partition_point(|r| r[0] <= circles[start][0] + 3.0);
                circles[start..end].sort_by(|a, b| mid(*b).total_cmp(&mid(*a)));
                start = end;
            }
        }
        let mut singletons = Vec::new();
        for group in circles.chunk_by(|a, b| together(*a, *b, horizontal, words)) {
            if group.len() >= 2 {
                groups.push(group.to_vec());
            } else {
                singletons.push(group[0]);
            }
        }
        circles = singletons;
    }
    groups
}

pub(super) fn add_radios(plan: &mut DetectionPlan, words: &[&Word], outlines: &[Rect], names: &mut DetectionNames) {
    let marker = |s: &str| matches!(s, "○" | "◯" | "⚪" | "◦" | "()");
    let glyphs = words.iter().filter(|w| marker(&w.text)).map(|w| w.rect);
    let mut circles = Vec::new();
    for rect in outlines.iter().copied().chain(glyphs).take(MAX_DETECTION_BOXES) {
        if !button_size(rect) || circles.iter().any(|&other| rectangles_overlap(rect, other)) {
            continue;
        }
        // Scanned letters and zeroes can have round contours. An outline inside a
        // recognized word is not a button. OCR may also read a single ring as O or 0.
        let x = (rect[0] + rect[2]) * 0.5;
        let y = mid(rect);
        if !words.iter().any(|w| {
            let [left, bottom, right, top] = w.rect;
            (left..right).contains(&x) && (bottom..top).contains(&y) && !marker(&w.text) && !matches!(w.text.as_str(), "O" | "0" | "o")
        }) {
            circles.push(rect);
        }
    }
    if circles.len() < 2 {
        return;
    }
    let circles = sort_reading_order(circles, |r| *r);
    let mut claimed = HashSet::new();
    let regular = plan.accepted.len();
    for group in groups(circles.clone(), words) {
        let start = plan.accepted.len();
        let first = group[0];
        let count = group.len();
        let mut exports = HashSet::from(["Off".to_owned()]);
        let mut fallback = 1;
        for rect in group {
            let mut export = checkbox_label(words, rect, &circles, &mut claimed);
            while export.is_empty() || !exports.insert(export.clone()) {
                export = format!("Option {fallback}");
                fallback += 1;
            }
            plan.propose(Kind::Radio { export }, rect, |_| String::new());
        }
        // Never offer a partial group when one of its buttons is already interactive.
        if plan.accepted.len() - start != count {
            plan.accepted.truncate(start);
            continue;
        }
        let prompts: Vec<_> = words.iter().enumerate().filter_map(|(i, &word)| (!claimed.contains(&i)).then_some(word)).collect();
        let Some((head, rest)) = plan.accepted[start..].split_first_mut() else { continue };
        head.name = label_for(&prompts, first);
        names.assign(head);
        for candidate in rest {
            candidate.name.clone_from(&head.name);
        }
    }
    if regular < plan.accepted.len() {
        plan.accepted = sort_reading_order(std::mem::take(&mut plan.accepted), |c| c.rect);
    }
}
