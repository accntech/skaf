//! Baya PDF tagged document checks. A bounded stack carries page and content
//! information down and up the tree. Findings are keyed by reading order.
use baya_pdf_model::Page;
use craft_pdf::cos::{Dict, Document, ObjRef, Object};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use crate::{Finding, MAX_FINDINGS, Rule};

/// Why a table's rows are irregular; `{min}` and `{max}` are the narrowest and widest row.
const IRREGULAR: &str = "rows have between {min} and {max} columns";

/// Standard structure types (PDF 1.7 and 2.0); anything else goes through the role map.
const STANDARD: &[&[u8]] = &[
    b"Document",
    b"DocumentFragment",
    b"Part",
    b"Art",
    b"Sect",
    b"Div",
    b"BlockQuote",
    b"Caption",
    b"TOC",
    b"TOCI",
    b"Index",
    b"NonStruct",
    b"Private",
    b"Aside",
    b"Title",
    b"FENote",
    b"P",
    b"H",
    b"H1",
    b"H2",
    b"H3",
    b"H4",
    b"H5",
    b"H6",
    b"L",
    b"LI",
    b"Lbl",
    b"LBody",
    b"Table",
    b"TR",
    b"TH",
    b"TD",
    b"THead",
    b"TBody",
    b"TFoot",
    b"Span",
    b"Quote",
    b"Note",
    b"Reference",
    b"BibEntry",
    b"Code",
    b"Link",
    b"Annot",
    b"Ruby",
    b"RB",
    b"RT",
    b"RP",
    b"Warichu",
    b"WT",
    b"WP",
    b"Figure",
    b"Formula",
    b"Form",
    b"Sub",
    b"Em",
    b"Strong",
    b"Artifact",
];

/// Structure nested deeper than this is not read (a guard against absurd trees).
const MAX_DEPTH: usize = 256;

/// A span (ColSpan or RowSpan) counts as at most this many columns or rows.
const MAX_SPAN: usize = 10_000;

/// The rules this module evaluates.
const RULES: [Rule; 13] = [
    Rule::FiguresAltText,
    Rule::NestedAltText,
    Rule::AltTextAssociated,
    Rule::AltTextHidesAnnotation,
    Rule::OtherElementsAltText,
    Rule::TableRows,
    Rule::TableCells,
    Rule::TableHeaders,
    Rule::TableRegularity,
    Rule::TableSummary,
    Rule::ListItems,
    Rule::LblLBody,
    Rule::HeadingNesting,
];

pub(crate) fn is_standard(t: &[u8]) -> bool {
    static TYPES: std::sync::LazyLock<HashSet<&'static [u8]>> = std::sync::LazyLock::new(|| STANDARD.iter().copied().collect());
    TYPES.contains(t)
}
pub(crate) fn has_struct_tree(doc: &Document) -> bool {
    doc.root().is_some_and(|id| doc.get(id).as_dict().and_then(|d| d.get(b"StructTreeRoot")).is_some_and(|v| doc.resolve(v).as_dict().is_some()))
}

/// Store row spans as covered column intervals with absolute expiration rows.
/// A wide span costs the same as a narrow one. During a row, only intervals
/// inherited from previous rows can move the insertion point.
#[derive(Default)]
struct Table {
    depth: usize,
    row: usize,
    cursor: usize,
    occupied: BTreeMap<usize, usize>,
    spans: Vec<(usize, usize, usize)>,
    headers: bool,
    range: Option<(usize, usize)>,
}
impl Table {
    fn new(depth: usize) -> Self {
        Self { depth, ..Self::default() }
    }
    fn start_row(&mut self) {
        self.cursor = 0;
    }
    fn skip(&self) -> usize {
        self.occupied.range(..=self.cursor).next_back().map_or(self.cursor, |(_, end)| self.cursor.max(*end))
    }
    fn place(&mut self, width: usize, height: usize) {
        let start = self.skip();
        self.cursor = start.saturating_add(width);
        if height > 1 {
            self.spans.push((start, self.cursor, self.row + height));
        }
    }
    fn end_row(&mut self) {
        let n = self.skip();
        let (lo, hi) = self.range.get_or_insert((n, n));
        *lo = (*lo).min(n);
        *hi = (*hi).max(n);
        self.row += 1;
        self.occupied.clear();
        self.spans.retain(|&(_, _, until)| until > self.row);
        if self.spans.is_empty() {
            return;
        }
        self.spans.sort_unstable();
        let mut merged = None;
        for &(start, end, _) in &self.spans {
            if let Some((a, b)) = merged {
                if start <= b {
                    merged = Some((a, end.max(b)));
                    continue;
                }
                self.occupied.insert(a, b);
            }
            merged = Some((start, end));
        }
        if let Some((a, b)) = merged {
            self.occupied.insert(a, b);
        }
    }
}
struct Node {
    id: Option<ObjRef>,
    role: Vec<u8>,
    order: usize,
    page: Option<usize>,
    alt: bool,
    masked: bool,
    content: bool,
    annotation: bool,
}
impl Node {
    fn finding(&self, what: &'static str, mut values: Vec<(&'static str, String)>) -> Finding {
        let phrase = if let Some(p) = self.page {
            values.push(("{p}", (p + 1).to_string()));
            "{ty} element on page {p}: {what}"
        } else {
            "{ty} element: {what}"
        };
        values.push(("{ty}", String::from_utf8_lossy(&self.role).into_owned()));
        let mut result = Finding::nested(self.page, phrase, what, values);
        result.object = self.id;
        result
    }
}
#[derive(Default)]
struct Results {
    first: BTreeMap<usize, Finding>,
    total: usize,
}
#[derive(Default)]
struct Audit {
    by_rule: BTreeMap<Rule, Results>,
    path: Vec<Node>,
    tables: Vec<Table>,
    last_level: u8,
}
fn attributes(doc: &Document, d: &Dict) -> (bool, usize, usize) {
    let mut summary = false;
    let mut spans = [None; 2];
    if let Some(raw) = d.get(b"A") {
        let obj = doc.resolve(raw);
        let all = obj.as_array().map_or(std::slice::from_ref(obj.as_ref()), Vec::as_slice);
        for value in all {
            let entry = doc.resolve(value);
            let Some(entry) = entry.as_dict() else { continue };
            summary |= entry.contains(b"Summary");
            for (slot, key) in spans.iter_mut().zip([b"ColSpan", b"RowSpan"]) {
                if slot.is_none()
                    && let Some(n) = entry.get(key)
                {
                    *slot = Some(n.as_int().and_then(|v| usize::try_from(v).ok()).unwrap_or(1).clamp(1, MAX_SPAN));
                }
            }
        }
    }
    (summary, spans[0].unwrap_or(1), spans[1].unwrap_or(1))
}
impl Audit {
    fn add(&mut self, node: &Node, rule: Rule, text: &'static str, keys: Vec<(&'static str, String)>) {
        let Some(buffer) = self.by_rule.get_mut(&rule) else { return };
        buffer.total += 1;
        if buffer.first.len() >= MAX_FINDINGS {
            if buffer.first.last_key_value().is_none_or(|(&n, _)| n <= node.order) {
                return;
            }
            buffer.first.pop_last();
        }
        buffer.first.insert(node.order, node.finding(text, keys));
    }
    fn issue(&mut self, node: &Node, rule: Rule, text: &'static str) {
        self.add(node, rule, text, vec![]);
    }
    fn grid(&mut self, cell: bool) -> Option<&mut Table> {
        let n = self.path.len().checked_sub(usize::from(cell))?;
        let ancestors = self.path.get(..n)?;
        let (parent, rest) = ancestors.split_last()?;
        let depth = match parent.role.as_slice() {
            b"Table" => rest.len(),
            b"THead" | b"TBody" | b"TFoot" if rest.last()?.role == b"Table" => rest.len() - 1,
            _ => return None,
        };
        self.tables.last_mut().filter(|t| t.depth == depth)
    }
    fn open(&mut self, doc: &Document, d: &Dict, node: Node) {
        use Rule::*;
        let e = &node;
        if e.alt && e.masked {
            self.issue(e, NestedAltText, "its alternate text is inside another element's and will never be read");
        }
        let parent = self.path.last().map_or(&[][..], |a| a.role.as_slice());
        match e.role.as_slice() {
            b"Figure" | b"Formula" if !(e.masked || e.alt) => {
                let rule = if e.role == b"Figure" { FiguresAltText } else { OtherElementsAltText };
                self.issue(e, rule, "no alternate text");
            }
            b"Table" => {
                if !attributes(doc, d).0 {
                    self.issue(e, TableSummary, "no summary");
                }
                self.tables.push(Table::new(self.path.len()));
            }
            b"TR" => {
                if !matches!(parent, b"Table" | b"THead" | b"TBody" | b"TFoot") {
                    self.issue(e, TableRows, "not in a Table, THead, TBody or TFoot");
                }
                if let Some(table) = self.grid(false) {
                    table.start_row();
                }
            }
            b"TD" | b"TH" => {
                if parent != b"TR" {
                    self.issue(e, TableCells, "not in a TR");
                } else if let Some(table) = self.grid(true) {
                    let (_, w, h) = attributes(doc, d);
                    table.place(w, h);
                    table.headers |= e.role == b"TH";
                }
            }
            b"LI" if parent != b"L" => self.issue(e, ListItems, "not in an L (list)"),
            b"Lbl" | b"LBody" if !matches!(parent, b"LI" | b"TOCI" | b"BibEntry" | b"Note" | b"FENote") => {
                self.issue(e, LblLBody, "not in an LI (list item)")
            }
            [b'H', digit @ b'1'..=b'6'] => {
                let level = *digit - b'0';
                let old = std::mem::replace(&mut self.last_level, level);
                if level > old + 1 {
                    let n = ("{n}", level.to_string());
                    if old == 0 {
                        self.add(e, HeadingNesting, "the first heading is an H{n}; headings should not skip levels", vec![n]);
                    } else {
                        self.add(e, HeadingNesting, "H{n} follows an H{d}; headings should not skip levels", vec![n, ("{d}", old.to_string())]);
                    }
                }
            }
            _ => (),
        }
        self.path.push(node);
    }
    fn finish(&mut self) {
        use Rule::*;
        let Some(e) = self.path.pop() else { return };
        if let Some(p) = self.path.last_mut() {
            p.content |= e.content;
            p.annotation |= e.annotation;
        }
        if e.alt && !e.content {
            self.issue(&e, AltTextAssociated, "alternate text on an element with no page content");
        }
        if e.alt && e.annotation {
            self.issue(&e, AltTextHidesAnnotation, "alternate text hides an annotation inside it");
        }
        if e.role == b"TR"
            && let Some(t) = self.grid(false)
        {
            t.end_row();
        }
        if e.role == b"Table"
            && let Some(t) = self.tables.pop()
        {
            if !t.headers {
                self.issue(&e, TableHeaders, "no header cells (TH)");
            }
            if let Some((lo, hi)) = t.range
                && lo < hi
            {
                self.add(&e, TableRegularity, IRREGULAR, vec![("{min}", lo.to_string()), ("{max}", hi.to_string())]);
            }
        }
    }
}

enum Job {
    Value(Object),
    Children(std::vec::IntoIter<Object>),
    Leave,
}
impl Audit {
    fn visit(&mut self, doc: &Document, pages: &[Page]) {
        let Some(mut root) = crate::alt::tree_root(doc) else { return };
        let Some(kids) = root.remove(b"K") else { return };
        let roles = root.get(b"RoleMap").and_then(|o| doc.resolve(o).as_dict().cloned()).unwrap_or_default();
        let positions: HashMap<_, _> = pages.iter().map(|p| p.obj).zip(0..).collect();
        let mut seen = HashSet::new();
        let mut order = 0;
        let mut queue = vec![(0usize, Job::Value(kids))];
        while let Some((level, action)) = queue.pop() {
            let item = match action {
                Job::Leave => {
                    self.finish();
                    continue;
                }
                Job::Children(mut items) => {
                    if let Some(item) = items.next() {
                        queue.push((level, Job::Children(items)));
                        queue.push((level, Job::Value(item)));
                    }
                    continue;
                }
                Job::Value(v) => v,
            };
            if level > MAX_DEPTH {
                continue;
            }
            let id = item.as_ref();
            let value = match id {
                Some(id) if seen.insert(id) => (*doc.get(id)).clone(),
                Some(_) => continue,
                None => item,
            };
            let mut d = match value {
                Object::Array(a) => {
                    queue.push((level + 1, Job::Children(a.into_iter())));
                    continue;
                }
                Object::Int(_) => {
                    if let Some(n) = self.path.last_mut() {
                        n.content = true;
                    }
                    continue;
                }
                Object::Dict(d) => d,
                _ => continue,
            };
            if let Some(ty @ (b"MCR" | b"OBJR")) = d.name(b"Type") {
                if let Some(n) = self.path.last_mut() {
                    n.content = true;
                    n.annotation |= ty == b"OBJR"
                        && d.reference(b"Obj")
                            .is_some_and(|r| doc.get(r).as_dict().is_some_and(|dict| dict.contains(b"Rect") && dict.contains(b"Subtype")));
                }
                continue;
            }
            let Some(s) = d.name(b"S") else { continue };
            let role = crate::alt::standard(doc, &roles, s);
            let parent = self.path.last();
            let page = d.reference(b"Pg").and_then(|p| positions.get(&p).copied()).or_else(|| parent.and_then(|n| n.page));
            let masked = parent.is_some_and(|n| n.alt || n.masked);
            let alt = [b"Alt".as_slice(), b"ActualText"]
                .iter()
                .any(|k| d.get(k).is_some_and(|v| doc.resolve(v).as_string().is_some_and(|s| !s.to_text().trim().is_empty())));
            self.open(doc, &d, Node { id, role, order, page, masked, alt, content: false, annotation: false });
            order += 1;
            queue.push((level, Job::Leave));
            if let Some(item) = d.remove(b"K") {
                queue.push((level + 1, Job::Value(item)));
            }
        }
    }
}
pub(crate) fn run(doc: &Document, pages: &[Page], selected: &BTreeSet<Rule>) -> BTreeMap<Rule, (Vec<Finding>, usize)> {
    let mut audit = Audit::default();
    for &rule in selected {
        if RULES.contains(&rule) {
            audit.by_rule.entry(rule).or_default();
        }
    }
    if !audit.by_rule.is_empty() {
        audit.visit(doc, pages);
    }
    audit.by_rule.into_iter().map(|(r, b)| (r, (b.first.into_values().collect(), b.total))).collect()
}
#[cfg(test)]
mod tests {
    use super::*;

    /// The column-by-column computation that the check used before it streamed: each row's width,
    /// as the (narrowest, widest) range over the rows. Rows are lists of (ColSpan, RowSpan).
    fn dense_range(rows: &[Vec<(usize, usize)>]) -> Option<(usize, usize)> {
        let mut carry: Vec<usize> = Vec::new();
        let mut widths = Vec::new();
        for row in rows {
            let mut col = 0;
            let mut next: Vec<usize> = carry.iter().map(|n| n.saturating_sub(1)).collect();
            for &(cs, rs) in row {
                while col < carry.len() && carry[col] > 0 {
                    col += 1;
                }
                if next.len() < col + cs {
                    next.resize(col + cs, 0);
                }
                for n in next.iter_mut().skip(col).take(cs) {
                    *n = (*n).max(rs - 1);
                }
                col += cs;
            }
            while col < carry.len() && carry[col] > 0 {
                col += 1;
            }
            widths.push(col);
            carry = next;
        }
        Some((*widths.iter().min()?, *widths.iter().max()?))
    }

    /// A small deterministic generator, so the random tables are the same on every run.
    struct Lcg(u64);

    impl Lcg {
        fn below(&mut self, n: usize) -> usize {
            self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            ((self.0 >> 33) as usize) % n
        }
    }

    #[test]
    fn spans_carry_into_later_rows_like_the_dense_computation() {
        let mut rng = Lcg(7);
        for _ in 0..4_000 {
            let mut rows = Vec::new();
            for _ in 0..1 + rng.below(6) {
                let mut row = Vec::new();
                for _ in 0..rng.below(6) {
                    row.push((1 + rng.below(12), 1 + rng.below(5)));
                }
                rows.push(row);
            }
            let mut table = Table::new(0);
            for row in &rows {
                table.start_row();
                for &(cs, rs) in row {
                    table.place(cs, rs);
                }
                table.end_row();
            }
            assert_eq!(table.range, dense_range(&rows), "{rows:?}");
        }
    }
}
