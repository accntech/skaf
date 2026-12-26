//! Map line break offsets through hidden text and zero-width inline markers.
use super::*;
use std::borrow::Cow;

#[derive(Clone, Copy)]
struct Segment {
    emitted_end: usize,
    source_start: usize,
    emitted_start: usize,
}

pub(super) struct VisibleText<'a> {
    text: Cow<'a, str>,
    map: Vec<Segment>,
}

impl<'a> VisibleText<'a> {
    pub(super) fn new(source: &'a str, hidden: &[Range<usize>], silent: &[Range<usize>]) -> Self {
        if hidden.is_empty() && silent.is_empty() {
            return Self { text: Cow::Borrowed(source), map: vec![] };
        }
        let mut omitted = [hidden.iter().peekable(), silent.iter().peekable()];
        let mut current = 0;
        let mut out = String::new();
        let mut map = Vec::new();
        let append = |out: &mut String, map: &mut Vec<Segment>, from, to| {
            if to > from {
                let before = out.len();
                out.push_str(&source[from..to]);
                map.push(Segment { emitted_start: before, emitted_end: out.len(), source_start: from });
            }
        };
        loop {
            let pick = match (omitted[0].peek().map(|r| r.start), omitted[1].peek().map(|r| r.start)) {
                (Some(a), Some(b)) => usize::from(a > b),
                (Some(_), None) => 0,
                (None, Some(_)) => 1,
                (None, None) => break,
            };
            let Some(r) = omitted[pick].next() else { break };
            let from = source.ceil_char_boundary(r.start.min(source.len()));
            let to = source.ceil_char_boundary(r.end.min(source.len()));
            append(&mut out, &mut map, current, from);
            current = current.max(from).max(to);
        }
        append(&mut out, &mut map, current, source.len());
        Self { text: Cow::Owned(out), map }
    }

    pub(super) fn text(&self) -> &str {
        &self.text
    }

    pub(super) fn source_offset(&self, offset: usize) -> Option<usize> {
        if matches!(self.text, Cow::Borrowed(_)) {
            return Some(offset);
        }
        if offset == 0 || !self.text.is_char_boundary(offset) {
            return None;
        }
        let found = self.map.partition_point(|part| part.emitted_end < offset);
        self.map.get(found).map(|part| part.source_start + offset - part.emitted_start)
    }

    pub(super) fn mark(&self, b: &mut Builder, style: &ResolvedPara, original: &str) {
        let slash = |at: usize| {
            let Some(source) = self.source_offset(at + 1).and_then(|n| n.checked_sub(1)) else { return false };
            let entries = &b.clusters;
            let i = entries.partition_point(|cluster| cluster.start < source);
            entries
                .get(i)
                .filter(|c| c.start == source && original.get(c.start..c.end) == Some("/"))
                .and_then(|c| b.formats.records.get(c.style as usize))
                .is_some_and(|st| st.rc.cs || st.rc.rtl)
        };
        let mut candidates = opportunities(&self.text, style, slash).into_iter().filter_map(|at| self.source_offset(at)).peekable();
        for c in &mut b.clusters {
            while candidates.peek().is_some_and(|&start| start < c.end) {
                candidates.next();
            }
            c.break_after = candidates.peek() == Some(&c.end) || matches!(c.kind, ClKind::Object(_) | ClKind::Tab);
        }
        glue_objects(&mut b.clusters);
    }
}

fn word(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

fn thai(ch: Option<char>) -> bool {
    ch.is_some_and(|c| ('\u{e00}'..='\u{e7f}').contains(&c))
}

fn opportunities(text: &str, style: &ResolvedPara, cs_slash: impl Fn(usize) -> bool) -> Vec<usize> {
    let mut offsets = Vec::new();
    let before = |byte| text.get(..byte).and_then(|t| t.chars().next_back());
    let after = |byte| text.get(byte..).and_then(|t| t.chars().next());
    let after_slash = |i: usize| after(i + 1).is_some_and(char::is_alphanumeric) && (thai(after(i + 1)) || cs_slash(i) && thai(before(i)));
    for (end, rule) in unicode_linebreak::linebreaks(text) {
        if end == text.len() && rule != unicode_linebreak::BreakOpportunity::Allowed {
            continue;
        }
        let suppress = match before(end) {
            Some('/') => after(end).is_some_and(word) && !after_slash(end - 1),
            Some('?') => after(end).is_some_and(|next| next.is_ascii_alphanumeric() || next == '_'),
            _ => false,
        };
        if !suppress {
            offsets.push(end);
        }
    }
    let mut contains_myanmar = false;
    for (at, ch) in text.char_indices() {
        let next = after(at + ch.len_utf8());
        match ch {
            '/' => {
                if after_slash(at) {
                    offsets.push(at + 1)
                }
                let preceding = before(at);
                let spaced =
                    preceding.is_some_and(|c| c.is_whitespace() && !matches!(c, '\u{a0}' | '\u{2007}' | '\u{202f}')) && next.is_some_and(word);
                let latin_to_thai = thai(next) && preceding.is_some_and(|c| c.is_alphanumeric() && !thai(Some(c))) && cs_slash(at);
                if spaced || latin_to_thai {
                    offsets.push(at)
                }
            }
            ' ' if next.is_some_and(|n| !n.is_whitespace() && !matches!(n, '\u{2060}' | '\u{FEFF}' | '\u{200B}')) => offsets.push(at + 1),
            '-' => {
                let possible = match next {
                    Some('/') => after(at + 2).is_some_and(char::is_alphabetic),
                    Some('«') => after(at + 3).is_some_and(char::is_alphanumeric),
                    Some('-') => true,
                    Some(other) => other.is_ascii_digit(),
                    None => false,
                };
                if possible {
                    offsets.push(at + 1)
                }
            }
            '\u{1000}'..='\u{109F}' | '\u{A9E0}'..='\u{A9FF}' | '\u{AA60}'..='\u{AA7F}' => contains_myanmar = true,
            _ => {}
        }
    }
    if contains_myanmar {
        offsets.extend(skaf_docs_model::cluster::myanmar_breaks(text));
    }
    offsets.sort_unstable();
    offsets.dedup();
    offsets.retain(|&end| before(end) != Some('.') || after(end) != Some('('));
    crate::kinsoku::apply(text, &mut offsets, style.kinsoku, style.word_wrap);
    offsets
}

pub(crate) fn glue_objects(clusters: &mut [Cluster]) {
    let mut first_object = None;
    for index in 0..clusters.len() {
        let cluster = &clusters[index];
        match cluster.kind {
            ClKind::Object(_) if cluster.adv > 0. || cluster.obj_h > 0. => {
                first_object.get_or_insert(index);
            }
            ClKind::Marker => {}
            ClKind::Text => {
                if let Some(begin) = first_object.take() {
                    clusters[begin..index].iter_mut().for_each(|cluster| cluster.break_after = false);
                }
            }
            _ => first_object = None,
        }
    }
}

pub(super) fn interior_boundaries(text: &str, clusters: &[Cluster]) -> Vec<usize> {
    if text.is_ascii() {
        return vec![];
    }
    let graphemes = skaf_docs_model::cluster::cluster_starts(text);
    let mut possible = graphemes.into_iter().peekable();
    let mut inside = Vec::new();
    for &Cluster { start, .. } in clusters {
        if start >= text.len() {
            continue;
        }
        while possible.peek().is_some_and(|&offset| offset < start) {
            possible.next();
        }
        if possible.peek() != Some(&start) && inside.last() != Some(&start) {
            inside.push(start);
        }
    }
    inside
}

pub(super) fn protect_clusters(view: &mut ParaLayout) {
    let interior = &view.joined_cluster_starts;
    let legal = |offset| interior.binary_search(&offset).is_err();
    for cluster in &mut view.clusters {
        if cluster.break_after {
            cluster.break_after = legal(cluster.end);
        }
    }
    let clusters = &mut view.clusters;
    view.hyph_after.retain(|&at| {
        clusters.get_mut(at as usize).is_some_and(|cluster| {
            if legal(cluster.end) {
                cluster.break_after = true;
                true
            } else {
                false
            }
        })
    });
}

/// Width of the rest of each unbroken word, excluding spaces and keeping backward advances.
pub(crate) fn word_widths(clusters: &[Cluster], hyph_after: &[u32]) -> Vec<f32> {
    let mut widths = vec![0.; clusters.len() + 1];
    let mut suffix = 0.;
    let mut hyphens = hyph_after.iter().rev().peekable();
    for (id, (cluster, result)) in clusters.iter().zip(widths.iter_mut()).enumerate().rev() {
        while hyphens.peek().is_some_and(|&&index| index as usize > id) {
            hyphens.next();
        }
        let hyphen = hyphens.peek().is_some_and(|&&index| index as usize == id);
        let advance = if cluster.kind == ClKind::Space { 0. } else { cluster.adv };
        suffix = if cluster.break_after && !hyphen { advance } else { advance + suffix };
        *result = suffix;
    }
    widths
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn source_offsets_at_compacted_joins_belong_to_the_previous_character() {
        let text = "αab😁end";
        let ranges = [2..3];
        let markers = [3..4];
        let model = VisibleText::new(text, &ranges, &markers);
        assert_eq!(model.text(), "α😁end");
        assert_eq!((model.source_offset(0), model.source_offset(2), model.source_offset(6)), (None, Some(2), Some(8)));
        assert_eq!(model.source_offset(3), None);
    }
}
