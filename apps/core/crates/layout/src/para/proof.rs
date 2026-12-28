use std::borrow::Cow;
use std::ops::Range;

use document::{para::OBJ, styles::StyleSheet};
use proof::{Issue, IssueKind, Options, ProofLang};

use super::{CharProps, Document, ParaEnv, Paragraph, ResolvedChar};

/// The byte range and proofing settings of one resolved character run.
#[derive(Clone, Debug, PartialEq)]
pub struct ProofRun {
    pub range: Range<usize>,
    pub lang: ProofLang,
    pub skip: bool,
}

impl ProofRun {
    pub(super) fn of(range: Range<usize>, rc: &ResolvedChar) -> Self {
        let language = rc.lang.as_deref();
        let skip = rc.link.is_some() || rc.hidden || rc.no_proof;
        let lang = ProofLang::from_tag(language);
        Self { range, lang, skip }
    }
}

/// Get the paragraph's runs after applying the same character styles as layout.
/// For a table cell, pass its table style's character properties.
pub fn proof_runs(doc: &Document, p: &Paragraph, table: Option<&CharProps>) -> Vec<ProofRun> {
    proof_runs_in(&doc.styles, p, table)
}

/// Resolve proofing runs with shared styles from a document snapshot.
pub fn proof_runs_in(styles: &StyleSheet, p: &Paragraph, table: Option<&CharProps>) -> Vec<ProofRun> {
    p.run_ranges()
        .map(|(range, direct)| {
            let props = styles.resolve_char_in(p.props.style.as_deref(), table, direct);
            ProofRun::of(range, &props)
        })
        .collect()
}

pub(super) fn lang_at(runs: &[ProofRun], off: usize) -> ProofLang {
    let first = runs.partition_point(|run| off >= run.range.end);
    match runs.get(first) {
        Some(run) if run.range.contains(&off) => run.lang,
        _ => ProofLang::default(),
    }
}

/// Check the requested proofing rules, using the language at the start of each word or
/// grammar finding. Findings touching unchecked text are discarded. List fragments
/// are exempt from the capitalization rule for the first word.
pub fn paragraph_issues(p: &Paragraph, runs: &[ProofRun], spelling: &Options, grammar: bool, list_item: bool) -> Vec<Issue> {
    if p.text.len() > 100_000 || p.text.trim().is_empty() {
        return Vec::new();
    }
    let text = masked_text(p);
    let spans = language_spans(runs);
    let mut issues = proof::check_text_with(&text, &spans, spelling, grammar, list_item);
    if !issues.is_empty() {
        let unchecked = Unchecked::new(runs);
        if !unchecked.by_start.is_empty() {
            issues.retain(|issue| !unchecked.intersects(issue.start..issue.end));
        }
    }
    issues
}

/// For regular paragraph runs, emit a single entry for each continuous language span.
fn language_spans(runs: &[ProofRun]) -> Vec<(Range<usize>, ProofLang)> {
    let orderly = runs.windows(2).all(|pair| pair[0].range.end <= pair[1].range.start);
    let mut spans: Vec<(Range<usize>, ProofLang)> = Vec::new();
    for run in runs.iter().filter(|run| !run.range.is_empty()) {
        if let Some((range, lang)) = spans.last_mut()
            && orderly
            && *lang == run.lang
            && range.end == run.range.start
        {
            range.end = run.range.end;
        } else {
            spans.push((run.range.clone(), run.lang));
        }
    }
    spans
}

/// Each sorted start records the greatest endpoint of all unchecked runs seen so far.
struct Unchecked {
    by_start: Vec<(usize, usize)>,
}

impl Unchecked {
    fn new(runs: &[ProofRun]) -> Self {
        let mut by_start: Vec<_> = runs.iter().filter(|r| r.skip).map(|r| (r.range.start, r.range.end)).collect();
        if !by_start.is_sorted_by_key(|&(start, _)| start) {
            by_start.sort_unstable_by_key(|&(start, _)| start);
        }
        let mut greatest_end = 0;
        for (_, end) in &mut by_start {
            crate::work::steps(1);
            greatest_end = greatest_end.max(*end);
            *end = greatest_end;
        }
        Self { by_start }
    }

    fn intersects(&self, issue: Range<usize>) -> bool {
        crate::work::steps(1);
        let count = self.by_start.partition_point(|&(start, _)| start < issue.end);
        count > 0 && self.by_start[count - 1].1 > issue.start
    }
}

/// Detect list membership using direct numbering first and paragraph styles as fallback.
pub fn is_list_item(doc: &Document, p: &Paragraph) -> bool {
    is_list_item_in(&doc.styles, p)
}

/// Detect list membership with shared styles from a document snapshot.
pub fn is_list_item_in(styles: &StyleSheet, p: &Paragraph) -> bool {
    let numbering = match p.props.numbering {
        Some(direct) => Some(direct),
        None => styles.resolve_para(&p.props).numbering,
    };
    numbering.is_some_and(|numbering| numbering.num() != 0)
}

pub(super) fn layout_issues(paragraph: &Paragraph, runs: &[ProofRun], env: &ParaEnv<'_>) -> Vec<(usize, usize, bool)> {
    let Some(settings) = &env.proofing else { return Vec::new() };
    let list_item = is_list_item(env.doc, paragraph);
    let mut issues = paragraph_issues(paragraph, runs, &settings.spelling, settings.grammar, list_item);

    // Keep grammar markings when the caret is inside the finding. Delay only
    // spelling feedback for intersecting half-open byte ranges.
    if let Some((typing_start, typing_end)) = env.typing_word {
        issues.retain(|i| i.kind == IssueKind::Grammar || typing_start >= i.end || i.start >= typing_end);
    }
    issues.into_iter().map(|i| (i.start, i.end, i.kind == IssueKind::Grammar)).collect()
}

/// Replace inline objects and tracked deletions with a U+0001 for each affected byte,
/// so that the proofing service's offsets still address the original paragraph.
pub fn proof_text(p: &Paragraph) -> String {
    masked_text(p).into_owned()
}

fn masked_text(p: &Paragraph) -> Cow<'_, str> {
    let text = p.text.as_str();
    let mut modified = None;
    let mut copied = 0;
    let mut mask = |range: Range<usize>| {
        let output = modified.get_or_insert_with(|| String::with_capacity(text.len()));
        output.push_str(&text[copied..range.start]);
        output.extend(std::iter::repeat_n('\u{1}', range.len()));
        copied = range.end;
    };

    let mut offset = 0;
    let mark = (text.len()..text.len(), &p.mark);
    for (run, props) in p.run_ranges().chain(std::iter::once(mark)) {
        if offset == text.len() {
            break;
        }
        crate::work::steps(1);
        // The run at a scalar's first byte owns that scalar, even if the run
        // boundaries in a malformed paragraph fall inside its encoding.
        let end = text.ceil_char_boundary(run.end);
        if end == offset {
            continue;
        }
        if props.del.is_some() {
            mask(offset..end);
        } else {
            for (relative, _) in text[offset..end].match_indices(OBJ) {
                let start = offset + relative;
                mask(start..start + OBJ.len_utf8());
            }
        }
        offset = end;
    }

    match modified {
        Some(mut output) => {
            output.push_str(&text[copied..]);
            Cow::Owned(output)
        }
        None => Cow::Borrowed(text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use document::para::Run;

    #[test]
    fn unchecked_index_handles_nested_ranges_and_strict_boundaries() {
        let runs = [(17..24, true), (18..21, true), (0..3, false), (9..9, true), (4..7, true), (7..9, false), (22..31, true)]
            .map(|(range, skip)| ProofRun { range, lang: ProofLang::En, skip });
        let index = Unchecked::new(&runs);
        let probes = [
            (0..4, false),
            (1..5, true),
            (4..7, true),
            (7..9, false),
            (8..10, true),
            (9..10, false),
            (9..17, false),
            (20..20, true),
            (23..25, true),
            (30..31, true),
            (31..32, false),
        ];
        for (range, expected) in probes {
            assert_eq!(index.intersects(range.clone()), expected, "{range:?}");
        }
        assert!(Unchecked::new(&runs[2..3]).by_start.is_empty());
    }

    #[test]
    fn masking_preserves_offsets_and_assigns_split_scalars_to_their_first_byte() {
        let plain = Paragraph::with_text("Été français", CharProps::default());
        assert!(matches!(masked_text(&plain), Cow::Borrowed(_)));

        let mut p = Paragraph::new();
        p.text = format!("aé🦀{OBJ}bc");
        let deletion = CharProps { del: Some(1), ..Default::default() };
        p.mark = deletion.clone();
        p.runs = vec![Run::new(1, CharProps::default()), Run::new(1, deletion), Run::new(9, CharProps::default())];
        let prepared = proof_text(&p);
        assert_eq!(prepared, "a\u{1}\u{1}🦀\u{1}\u{1}\u{1}b\u{1}");
        assert_eq!(prepared.len(), p.text.len());
    }

    #[test]
    fn masking_agrees_with_scalar_formatting_across_run_boundaries() {
        let text = "aé\u{fffc}漢😀";
        let deletion = CharProps { del: Some(2), ..Default::default() };
        for first in 0..=text.len() + 1 {
            for second in 0..=text.len() + 1 {
                for deleted in 0..8 {
                    let props = |bit| if deleted & bit != 0 { deletion.clone() } else { CharProps::default() };
                    let mut p = Paragraph::new();
                    p.text = text.into();
                    p.runs = vec![Run::new(first, props(1)), Run::new(second, props(2))];
                    p.mark = props(4);
                    let expected = text.char_indices().fold(String::new(), |mut out, (at, scalar)| {
                        if scalar == OBJ || p.props_of_char(at).del.is_some() {
                            out.push_str(&"\u{1}".repeat(scalar.len_utf8()));
                        } else {
                            out.push(scalar);
                        }
                        out
                    });
                    assert_eq!(proof_text(&p), expected, "first run {first}, second run {second}, deletion mask {deleted}");
                }
            }
        }
    }

    #[test]
    fn spans_coalesce_contiguous_runs_without_changing_overlap_priority() {
        let make = |range, lang| ProofRun { range, lang, skip: false };
        let regular = [make(0..5, ProofLang::En), make(5..7, ProofLang::En), make(8..9, ProofLang::En)];
        assert_eq!(language_spans(&regular), [(0..7, ProofLang::En), (8..9, ProofLang::En)]);
        let irregular = [regular[0].clone(), regular[1].clone(), make(4..6, ProofLang::De)];
        assert_eq!(language_spans(&irregular), [(0..5, ProofLang::En), (5..7, ProofLang::En), (4..6, ProofLang::De)]);
    }
}
