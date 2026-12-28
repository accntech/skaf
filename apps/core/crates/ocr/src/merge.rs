//! Word voting across OCR engines. Candidates are indexed by their left
//! edge. A winner can participate in only one match.
#[cfg(test)]
use crate::Word;
use crate::{Line, OcrError, OcrImage, RecognizeOptions, Recognizer};
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MergeStrategy {
    #[default]
    PrimaryOnly,
    ConfidenceWeighted,
    RoverVote,
}
pub const UNKNOWN_CONFIDENCE_BAR: f32 = 70.;
pub const ROVER_MAX_COMPARISONS: usize = 100_000_000;

pub fn mean_confidence(lines: &[Line]) -> Option<f32> {
    let mut sum = 0.;
    let mut n = 0;
    let mut empty = true;
    for word in lines.iter().flat_map(|l| &l.words) {
        empty = false;
        if let Some(value) = word.confidence.filter(|x| x.is_finite()) {
            sum += f64::from(value);
            n += 1;
        }
    }
    if n > 0 { Some((sum / n as f64) as f32) } else { empty.then_some(100.) }
}
pub fn iou(a: &[f32; 4], b: &[f32; 4]) -> f64 {
    if !a.iter().chain(b).all(|n| n.is_finite()) {
        return 0.;
    }
    let [l, t, r, d] = a.map(f64::from);
    let [x, y, u, v] = b.map(f64::from);
    let w = r.min(u) - l.max(x);
    let h = d.min(v) - t.max(y);
    if w <= 0. || h <= 0. {
        return 0.;
    }
    let intersection = w * h;
    intersection / ((r - l) * (d - t) + (u - x) * (v - y) - intersection)
}
fn count(lines: &[Line]) -> usize {
    lines.iter().map(|l| l.words.len()).sum()
}
fn too_large(a: &[Line], b: &[Line]) -> bool {
    count(a).saturating_mul(count(b)) > ROVER_MAX_COMPARISONS
}
pub fn rover_merge(mut primary: Vec<Line>, secondary: Vec<Line>, secondary_id: &str) -> Vec<Line> {
    if too_large(&primary, &secondary) {
        return primary;
    }
    let mut others: Vec<_> = secondary.into_iter().flat_map(|line| line.words).map(Some).collect();
    let mut index: Vec<_> = others
        .iter()
        .enumerate()
        .filter_map(|(i, w)| {
            let [x, _, r, _] = w.as_ref()?.rect;
            (x.is_finite() && r.is_finite() && x < r).then_some((x, i))
        })
        .collect();
    index.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    for word in primary.iter_mut().flat_map(|l| &mut l.words) {
        let [x, _, r, _] = word.rect;
        // At half IoU a second box can't start more than one primary
        // width before this one. Skip words entirely outside that range.
        let lo = index.partition_point(|v| v.0 < x - (r - x));
        let mut best = (0.5, usize::MAX);
        for &(left, i) in &index[lo..] {
            if left >= r {
                break;
            }
            if let Some(candidate) = &others[i] {
                let score = iou(&word.rect, &candidate.rect);
                if score > best.0 || score == best.0 && i < best.1 {
                    best = (score, i);
                }
            }
        }
        if let Some(candidate) = others.get_mut(best.1).and_then(Option::take) {
            if candidate.confidence.is_some_and(|v| word.confidence.map_or(v >= UNKNOWN_CONFIDENCE_BAR, |old| v > old)) {
                *word = candidate;
            }
            word.source.clear();
            word.source.push_str("ROVER");
        }
    }
    for mut w in others.into_iter().flatten() {
        if w.source.is_empty() {
            w.source = secondary_id.into();
        }
        primary.push(Line { words: vec![w] });
    }
    primary
}
#[derive(Clone, Debug, PartialEq, Default)]
pub struct StrategyOutcome {
    pub lines: Vec<Line>,
    pub secondary_ran: bool,
    pub notes: Vec<String>,
}
pub fn recognize_with_strategy(
    primary: &dyn Recognizer,
    secondary: Option<&dyn Recognizer>,
    strategy: MergeStrategy,
    image: &OcrImage,
    options: &RecognizeOptions,
) -> Result<StrategyOutcome, OcrError> {
    let mut result = StrategyOutcome { lines: primary.recognize(image, options)?, ..Default::default() };
    let Some(engine) = secondary else { return Ok(result) };
    if strategy == MergeStrategy::PrimaryOnly
        || strategy == MergeStrategy::ConfidenceWeighted && mean_confidence(&result.lines).is_some_and(|v| v >= UNKNOWN_CONFIDENCE_BAR)
    {
        return Ok(result);
    }
    match engine.recognize(image, options) {
        Err(e) => result.notes.push(format!("{} failed during OCR. Using the primary reading. {e}", engine.id())),
        Ok(extra) if too_large(&result.lines, &extra) => {
            result.notes.push(format!("{} merge exceeds the word comparison limit. Using the primary reading.", engine.id()))
        }
        Ok(extra) => {
            result.lines = rover_merge(result.lines, extra, engine.id());
            result.secondary_ran = true;
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A fake engine: returns canned lines, counts recognize calls, never available.
    struct Fake {
        id: &'static str,
        lines: Vec<Line>,
        calls: AtomicUsize,
        fail: bool,
    }

    impl Fake {
        fn new(id: &'static str, words: &[(&str, [f32; 4], f32)]) -> Fake {
            Fake {
                id,
                lines: vec![Line { words: words.iter().map(|(t, r, c)| Word::new(*t, *r, id).with_confidence(*c)).collect() }],
                calls: AtomicUsize::new(0),
                fail: false,
            }
        }

        fn empty(id: &'static str) -> Fake {
            Fake { id, lines: Vec::new(), calls: AtomicUsize::new(0), fail: false }
        }

        /// An engine like ocrs: words, but no confidence reported on any of them.
        fn unknown(id: &'static str, n: usize) -> Fake {
            Fake {
                id,
                lines: vec![Line {
                    words: (0..n).map(|i| Word::new(format!("w{i}"), [i as f32 * 10.0, 0.0, i as f32 * 10.0 + 8.0, 10.0], id)).collect(),
                }],
                calls: AtomicUsize::new(0),
                fail: false,
            }
        }
    }

    impl Recognizer for Fake {
        fn id(&self) -> &'static str {
            self.id
        }
        fn available(&self) -> bool {
            !self.fail
        }
        fn languages(&self) -> Vec<(String, String)> {
            vec![]
        }
        fn recognize(&self, _image: &OcrImage, _options: &RecognizeOptions) -> Result<Vec<Line>, OcrError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if self.fail {
                return Err(OcrError::Recognize("the fake engine failed".into()));
            }
            Ok(self.lines.clone())
        }
    }

    fn image() -> OcrImage {
        OcrImage::new(4, 4, vec![255; 64]).unwrap()
    }

    fn words(lines: &[Line]) -> Vec<&Word> {
        lines.iter().flat_map(|l| &l.words).collect()
    }

    #[test]
    fn iou_of_disjoint_touching_and_nan_boxes_is_zero() {
        let a = [0.0, 0.0, 10.0, 10.0];
        assert_eq!(iou(&a, &[20.0, 0.0, 30.0, 10.0]), 0.0, "disjoint");
        assert_eq!(iou(&a, &[10.0, 0.0, 20.0, 10.0]), 0.0, "touching edges are an empty intersection");
        assert_eq!(iou(&a, &[f32::NAN, 0.0, 10.0, 10.0]), 0.0, "NaN boxes score 0, not a panic");
        assert_eq!(iou(&a, &a), 1.0, "identical boxes");
        assert!((iou(&a, &[5.0, 0.0, 15.0, 10.0]) - 1.0 / 3.0).abs() < 1e-9, "half overlap is IoU 1/3");
    }

    /// With nothing on the primary side, every secondary word is appended under the secondary
    /// engine's own name.
    #[test]
    fn rover_appends_everything_when_the_primary_is_empty() {
        let primary = Vec::new();
        let secondary = vec![Line { words: vec![Word::new("sole", [0.0, 0.0, 9.0, 9.0], "tesseract").with_confidence(80.0)] }];
        let merged = rover_merge(primary, secondary, "tesseract");
        assert_eq!(words(&merged).len(), 1);
        assert_eq!(merged[0].words[0].text, "sole");
        assert_eq!(merged[0].words[0].source, "tesseract", "unclaimed words keep their own engine");
    }

    /// Non-overlapping secondary words never displace primary words; they are appended.
    #[test]
    fn rover_appends_non_overlapping_secondary_words() {
        let primary = vec![Line { words: vec![Word::new("kept", [0.0, 0.0, 10.0, 10.0], "ocrs").with_confidence(50.0)] }];
        let secondary = vec![Line { words: vec![Word::new("extra", [100.0, 100.0, 120.0, 110.0], "tesseract").with_confidence(99.0)] }];
        let merged = rover_merge(primary, secondary, "tesseract");
        let w = words(&merged);
        assert_eq!(w.len(), 2);
        assert_eq!((w[0].text.as_str(), w[0].source.as_str()), ("kept", "ocrs"), "the more confident but disjoint word does not win");
        assert_eq!((w[1].text.as_str(), w[1].source.as_str()), ("extra", "tesseract"));
    }

    /// The higher-confidence word of an overlapping pair wins text, box and confidence, and is
    /// named ROVER.
    #[test]
    fn rover_higher_confidence_wins_and_is_named_rover() {
        let primary = vec![Line { words: vec![Word::new("helo", [0.0, 0.0, 10.0, 10.0], "ocrs").with_confidence(60.0)] }];
        let secondary = vec![Line { words: vec![Word::new("hello", [1.0, 0.0, 11.0, 10.0], "tesseract").with_confidence(95.0)] }];
        let merged = rover_merge(primary, secondary, "tesseract");
        let w = words(&merged);
        assert_eq!(w.len(), 1, "the secondary word was claimed, not appended");
        assert_eq!(w[0].text, "hello");
        assert_eq!(w[0].rect, [1.0, 0.0, 11.0, 10.0]);
        assert_eq!(w[0].confidence, Some(95.0));
        assert_eq!(w[0].source, "ROVER");
    }

    /// A tie keeps the primary word (still named ROVER, as an agreed reading).
    #[test]
    fn rover_tie_keeps_the_primary() {
        let primary = vec![Line { words: vec![Word::new("primary", [0.0, 0.0, 10.0, 10.0], "ocrs").with_confidence(80.0)] }];
        let secondary = vec![Line { words: vec![Word::new("secondary", [0.0, 0.0, 10.0, 10.0], "tesseract").with_confidence(80.0)] }];
        let merged = rover_merge(primary, secondary, "tesseract");
        let w = words(&merged);
        assert_eq!(w.len(), 1);
        assert_eq!(w[0].text, "primary");
        assert_eq!(w[0].source, "ROVER");
    }

    /// Boxes under the 0.5 IoU bar never merge, even when the secondary is more confident.
    #[test]
    fn rover_below_half_iou_does_not_merge() {
        let primary = vec![Line { words: vec![Word::new("kept", [0.0, 0.0, 10.0, 10.0], "ocrs").with_confidence(50.0)] }];
        // IoU 10·10 / (100 + 169 - 25) = 100/244 ≈ 0.41 < 0.5.
        let secondary = vec![Line { words: vec![Word::new("other", [5.0, 0.0, 23.0, 20.0], "tesseract").with_confidence(99.0)] }];
        let merged = rover_merge(primary, secondary, "tesseract");
        let w = words(&merged);
        assert_eq!(w.len(), 2);
        assert_eq!(w[0].text, "kept");
        assert_eq!(w[0].source, "ocrs");
    }

    /// Merged words keep their line; the merge never panics on NaN boxes.
    #[test]
    fn rover_survives_nan_boxes() {
        let primary = vec![Line { words: vec![Word::new("nan", [f32::NAN, 0.0, 10.0, 10.0], "ocrs").with_confidence(50.0)] }];
        let secondary = vec![Line { words: vec![Word::new("real", [0.0, 0.0, 10.0, 10.0], "tesseract").with_confidence(90.0)] }];
        let merged = rover_merge(primary, secondary, "tesseract");
        let w = words(&merged);
        assert_eq!(w.len(), 2, "a NaN primary box merges with nothing");
        assert_eq!(w[0].text, "nan");
        assert_eq!(w[1].text, "real");
    }

    /// Only reported confidences count. An empty reading is Some(100) (nothing to
    /// double-check); words without a single confidence are UNKNOWN (`None`), never 100.
    #[test]
    fn mean_confidence_distinguishes_empty_from_unknown() {
        assert_eq!(mean_confidence(&[]), Some(100.0));
        assert_eq!(mean_confidence(&[Line { words: vec![Word::new("a", [0.0; 4], "ocrs")] }]), None, "words, no confidences: unknown");
        let lines = vec![Line {
            words: vec![
                Word::new("a", [0.0; 4], "e").with_confidence(40.0),
                Word::new("b", [0.0; 4], "e").with_confidence(80.0),
                Word::new("c", [0.0; 4], "e"),
            ],
        }];
        assert_eq!(mean_confidence(&lines), Some(60.0), "reported confidences are averaged");
    }

    /// ROVER's preference needs a meaningful comparison: a known confidence beats an unknown
    /// one (the ocrs primary yields to a confident tesseract reading), and None vs None keeps
    /// the primary.
    #[test]
    fn rover_known_confidence_beats_unknown_and_none_vs_none_keeps_the_primary() {
        let primary = vec![Line { words: vec![Word::new("helo", [0.0, 0.0, 10.0, 10.0], "ocrs")] }];
        let secondary = vec![Line { words: vec![Word::new("hello", [0.0, 0.0, 10.0, 10.0], "tesseract").with_confidence(95.0)] }];
        let merged = rover_merge(primary, secondary, "tesseract");
        assert_eq!(
            (merged[0].words[0].text.as_str(), merged[0].words[0].confidence, merged[0].words[0].source.as_str()),
            ("hello", Some(95.0), "ROVER")
        );
        let primary = vec![Line { words: vec![Word::new("primary", [0.0, 0.0, 10.0, 10.0], "ocrs")] }];
        let secondary = vec![Line { words: vec![Word::new("secondary", [0.0, 0.0, 10.0, 10.0], "tesseract")] }];
        let merged = rover_merge(primary, secondary, "tesseract");
        assert_eq!(
            (merged[0].words[0].text.as_str(), merged[0].words[0].source.as_str()),
            ("primary", "ROVER"),
            "unknown vs unknown is not a comparison: the primary stands"
        );
    }

    /// Over the comparison cap the merge is skipped and the primary reading stands alone (a
    /// documented known limit, bounding the merge's quadratic core).
    #[test]
    fn rover_over_the_comparison_cap_keeps_the_primary() {
        // 11 000 × 11 000 = 121 M comparisons > the 100 M cap.
        let words = |id: &str| (0..11_000).map(|i| Word::new(format!("w{i}"), [i as f32, 0.0, i as f32 + 5.0, 10.0], id)).collect::<Vec<_>>();
        let primary = vec![Line { words: words("ocrs") }];
        let secondary = vec![Line { words: words("tesseract") }];
        let merged = rover_merge(primary, secondary, "tesseract");
        assert_eq!(merged.len(), 1);
        assert!(merged[0].words.iter().all(|w| w.source == "ocrs"), "every primary word stands, unmerged");
        assert_eq!(merged[0].words.len(), 11_000);
        // Under the cap, merging still happens (a small overlap is replaced and named ROVER).
        let small_primary = vec![Line { words: vec![Word::new("kept", [0.0, 0.0, 10.0, 10.0], "ocrs").with_confidence(50.0)] }];
        let small_secondary = vec![Line { words: vec![Word::new("wins", [0.0, 0.0, 10.0, 10.0], "tesseract").with_confidence(95.0)] }];
        let merged = rover_merge(small_primary, small_secondary, "tesseract");
        assert_eq!((merged[0].words[0].text.as_str(), merged[0].words[0].source.as_str()), ("wins", "ROVER"));
    }

    /// Over the comparison cap the merge is skipped honestly at the strategy level: the page
    /// keeps the primary reading alone, the skip is named in a note, and `secondary_ran` does
    /// not claim the discarded reading is part of the result (though the secondary really did
    /// run — its work was spent, its reading unused).
    #[test]
    fn rover_cap_hit_reports_primary_only_with_a_note_and_an_honest_flag() {
        let mut primary = Fake::empty("ocrs");
        primary.lines =
            vec![Line { words: (0..11_000).map(|i| Word::new(format!("w{i}"), [i as f32, 0.0, i as f32 + 5.0, 10.0], "ocrs")).collect() }];
        let mut secondary = Fake::empty("tesseract");
        secondary.lines =
            vec![Line { words: (0..11_000).map(|i| Word::new(format!("w{i}"), [i as f32, 0.0, i as f32 + 5.0, 10.0], "tesseract")).collect() }];
        let outcome = recognize_with_strategy(&primary, Some(&secondary), MergeStrategy::RoverVote, &image(), &RecognizeOptions::default()).unwrap();
        assert_eq!(secondary.calls.load(Ordering::SeqCst), 1, "the secondary really ran");
        assert_eq!(outcome.lines.len(), 1);
        assert_eq!(outcome.lines[0].words.len(), 11_000, "primary only");
        assert!(outcome.lines[0].words.iter().all(|w| w.source == "ocrs"), "every primary word stands, unmerged");
        assert!(!outcome.secondary_ran, "the secondary's reading is not part of the result");
        assert_eq!(outcome.notes.len(), 1, "{:?}", outcome.notes);
        assert!(outcome.notes[0].contains("merge"), "{:?}", outcome.notes[0]);
        assert!(outcome.notes[0].contains("tesseract"), "{:?}", outcome.notes[0]);
        // Under the cap the same strategy merges and reports the secondary honestly.
        let primary = Fake::new("ocrs", &[("kept", [0.0, 0.0, 10.0, 10.0], 50.0)]);
        let secondary = Fake::new("tesseract", &[("wins", [0.0, 0.0, 10.0, 10.0], 95.0)]);
        let outcome = recognize_with_strategy(&primary, Some(&secondary), MergeStrategy::RoverVote, &image(), &RecognizeOptions::default()).unwrap();
        assert!(outcome.secondary_ran && outcome.notes.is_empty());
        assert_eq!((outcome.lines[0].words[0].text.as_str(), outcome.lines[0].words[0].source.as_str()), ("wins", "ROVER"));
    }

    #[test]
    fn primary_only_never_runs_the_secondary() {
        let primary = Fake::new("ocrs", &[("w", [0.0; 4], 90.0)]);
        let secondary = Fake::empty("tesseract");
        let outcome =
            recognize_with_strategy(&primary, Some(&secondary), MergeStrategy::PrimaryOnly, &image(), &RecognizeOptions::default()).unwrap();
        assert_eq!(primary.calls.load(Ordering::SeqCst), 1);
        assert_eq!(secondary.calls.load(Ordering::SeqCst), 0);
        assert!(!outcome.secondary_ran);
        assert!(outcome.notes.is_empty());
        assert_eq!(words(&outcome.lines).len(), 1);
    }

    #[test]
    fn confidence_weighted_runs_the_secondary_only_on_a_weak_primary() {
        let weak = Fake::new("ocrs", &[("w", [0.0; 4], 40.0)]);
        let strong = Fake::new("ocrs", &[("w", [0.0; 4], 95.0)]);
        let secondary = Fake::empty("tesseract");
        let outcome =
            recognize_with_strategy(&weak, Some(&secondary), MergeStrategy::ConfidenceWeighted, &image(), &RecognizeOptions::default()).unwrap();
        assert!(outcome.secondary_ran, "mean 40 < 70 → the secondary joins");
        let outcome =
            recognize_with_strategy(&strong, Some(&secondary), MergeStrategy::ConfidenceWeighted, &image(), &RecognizeOptions::default()).unwrap();
        assert!(!outcome.secondary_ran, "mean 95 >= 70 → primary alone");
        // An empty primary counts as 100: no signal, no secondary run.
        let empty = Fake::empty("ocrs");
        let outcome =
            recognize_with_strategy(&empty, Some(&secondary), MergeStrategy::ConfidenceWeighted, &image(), &RecognizeOptions::default()).unwrap();
        assert!(!outcome.secondary_ran);
        assert_eq!(secondary.calls.load(Ordering::SeqCst), 1, "only the weak page ran the secondary");
    }

    /// The ocrs engine reports no confidences: unknown is not 100, so the secondary runs —
    /// and its known reading wins the overlapping word (the ensemble's whole point).
    #[test]
    fn confidence_weighted_runs_the_secondary_on_an_unknown_primary() {
        let ocrs_like = Fake::unknown("ocrs", 1);
        let secondary = Fake::new("tesseract", &[("hello", [0.0, 0.0, 10.0, 10.0], 95.0)]);
        let outcome =
            recognize_with_strategy(&ocrs_like, Some(&secondary), MergeStrategy::ConfidenceWeighted, &image(), &RecognizeOptions::default()).unwrap();
        assert!(outcome.secondary_ran, "an unknown confidence asks the secondary");
        assert_eq!((outcome.lines[0].words[0].text.as_str(), outcome.lines[0].words[0].confidence), ("hello", Some(95.0)));
        assert_eq!(outcome.lines[0].words[0].source, "ROVER");
        assert_eq!(secondary.calls.load(Ordering::SeqCst), 1);
    }

    /// Against a primary word of unknown confidence, a secondary word wins only when it is
    /// confident (at or above the weak-reading bar): a 5% reading does not replace a word nobody
    /// scored, a 70% one does. The merged word is named ROVER either way.
    #[test]
    fn an_unknown_primary_word_yields_only_to_a_confident_secondary() {
        let merge = |conf: f32| {
            let secondary = vec![Line { words: vec![Word::new("other", [0.0, 0.0, 10.0, 10.0], "tesseract").with_confidence(conf)] }];
            let primary = Fake::unknown("ocrs", 1).lines;
            rover_merge(primary, secondary, "tesseract").remove(0).words.remove(0)
        };
        let weak = merge(5.0);
        assert_eq!((weak.text.as_str(), weak.confidence, weak.source.as_str()), ("w0", None, "ROVER"), "a 5% word keeps the primary");
        let below = merge(UNKNOWN_CONFIDENCE_BAR - 0.5);
        assert_eq!(below.text, "w0");
        let at_bar = merge(UNKNOWN_CONFIDENCE_BAR);
        assert_eq!((at_bar.text.as_str(), at_bar.confidence), ("other", Some(UNKNOWN_CONFIDENCE_BAR)), "a confident word wins");
        let nan = merge(f32::NAN);
        assert_eq!(nan.text, "w0", "NaN (unknown after clamping) never wins");
    }

    #[test]
    fn rover_vote_always_runs_both_and_degrades_without_a_secondary() {
        let primary = Fake::new("ocrs", &[("w", [0.0; 4], 95.0)]);
        let secondary = Fake::empty("tesseract");
        let outcome = recognize_with_strategy(&primary, Some(&secondary), MergeStrategy::RoverVote, &image(), &RecognizeOptions::default()).unwrap();
        assert!(outcome.secondary_ran);
        assert_eq!(secondary.calls.load(Ordering::SeqCst), 1);
        // No secondary: primary only.
        let outcome = recognize_with_strategy(&primary, None, MergeStrategy::RoverVote, &image(), &RecognizeOptions::default()).unwrap();
        assert!(!outcome.secondary_ran);
    }

    /// A configured secondary that fails degrades to the primary reading, with the failure
    /// recorded as a note — never a skipped page, never a silently partial reading without a
    /// trace. Both ensemble strategies degrade; a primary failure is still an error.
    #[test]
    fn a_failing_secondary_degrades_to_the_primary_with_a_note() {
        let mut secondary = Fake::empty("tesseract");
        secondary.fail = true;
        let primary = Fake::new("ocrs", &[("w", [0.0; 4], 95.0)]);
        let outcome = recognize_with_strategy(&primary, Some(&secondary), MergeStrategy::RoverVote, &image(), &RecognizeOptions::default()).unwrap();
        assert_eq!(words(&outcome.lines).len(), 1, "the primary reading stands");
        assert_eq!(outcome.lines[0].words[0].text, "w");
        assert!(!outcome.secondary_ran);
        assert_eq!(outcome.notes.len(), 1);
        assert!(outcome.notes[0].contains("tesseract"), "{:?}", outcome.notes[0]);
        // The confidence-weighted strategy degrades the same way on its weak path.
        let weak = Fake::new("ocrs", &[("w", [0.0; 4], 40.0)]);
        let outcome =
            recognize_with_strategy(&weak, Some(&secondary), MergeStrategy::ConfidenceWeighted, &image(), &RecognizeOptions::default()).unwrap();
        assert_eq!(words(&outcome.lines).len(), 1);
        assert_eq!(outcome.notes.len(), 1, "{:?}", outcome.notes);
        // A failing primary is still an error: there is nothing to degrade to.
        let mut failing_primary = Fake::new("ocrs", &[("w", [0.0; 4], 95.0)]);
        failing_primary.fail = true;
        let r = recognize_with_strategy(&failing_primary, Some(&secondary), MergeStrategy::RoverVote, &image(), &RecognizeOptions::default());
        assert!(r.is_err());
    }
}
