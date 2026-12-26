use super::*;
use crate::para::PARA_MARK_WIDTH;
use skaf_docs_model::Document;
use std::collections::HashMap;

/// A rectangular selection with logical endpoints and physical page edges.
#[derive(Copy, Clone)]
pub struct ColumnSelection<'a> {
    pub endpoints: [&'a Pos; 2],
    pub edges: [f32; 2],
    pub page_hint: usize,
    pub max_lines: usize,
}

impl<'a> ColumnSelection<'a> {
    pub fn new(endpoints: [&'a Pos; 2], edges: [f32; 2], page_hint: usize, max_lines: usize) -> Self {
        Self { endpoints, edges, page_hint, max_lines }
    }
}

struct SelectionBand<'a> {
    start: &'a Pos,
    end: &'a Pos,
    x: [f32; 2],
}

impl<'a> ColumnSelection<'a> {
    fn band(&self) -> Option<SelectionBand<'a>> {
        if self.max_lines == 0 || self.endpoints[0].story != self.endpoints[1].story {
            return None;
        }
        let (start, end) = ordered(self.endpoints[0], self.endpoints[1]);
        self.edges.iter().all(|x| x.is_finite()).then(|| {
            let (left, right) = ordered(self.edges[0], self.edges[1]);
            SelectionBand { start, end, x: [left, right] }
        })
    }
}

type Positioned<'a> = (usize, Fragment<'a>);

pub(super) fn body_fragments<'a>(doc: &'a DocLayout, path: &Path) -> impl Iterator<Item = Positioned<'a>> + use<'a> {
    doc.index.get(&(StoryRef::Body, path.clone())).into_iter().flatten().filter_map(move |&(page, item)| {
        crate::work::steps(1);
        Some((page, Fragment::read(doc.pages.get(page)?.items.get(item)?)?))
    })
}

fn on_page<'a>(doc: &'a DocLayout, story: StoryRef, page: usize, path: &Path) -> Vec<Positioned<'a>> {
    let Some(sheet) = doc.pages.get(page) else { return vec![] };
    fragments(sheet, story).filter(|f| f.path == path).map(|f| (page, f)).collect()
}

fn extent(frags: &[Positioned<'_>]) -> Option<(usize, usize, usize)> {
    let mut left = usize::MAX;
    let mut right = 0;
    let mut lines = 0;
    for (_, f) in frags {
        left = left.min(f.start);
        right = right.max(f.end);
        lines = f.text.lines.len();
    }
    (left != usize::MAX).then_some((left, right, lines))
}

fn continuation<'a>(
    count: usize,
    page: usize,
    mut result: Vec<Positioned<'a>>,
    mut lookup: impl FnMut(usize) -> Vec<Positioned<'a>>,
) -> Vec<Positioned<'a>> {
    let Some((mut begin, mut end, all)) = extent(&result) else { return result };
    // A repeated header is complete; a split footnote may need adjacent pages.
    for prior in (0..page).rev() {
        if begin == 0 {
            break;
        }
        let previous = lookup(prior);
        let Some((left, _, _)) = extent(&previous) else { break };
        begin = begin.min(left);
        result.extend(previous);
    }
    for later in page + 1..count {
        if end >= all {
            break;
        }
        let next = lookup(later);
        let Some((_, right, _)) = extent(&next) else { break };
        end = end.max(right);
        result.extend(next);
    }
    result
}

pub(super) fn pieces<'a>(doc: &'a DocLayout, story: StoryRef, path: &Path, page_hint: usize) -> Vec<Positioned<'a>> {
    if story == StoryRef::Body {
        return body_fragments(doc, path).collect();
    }
    let lookup = |page| on_page(doc, story, page, path);
    let hint = lookup(page_hint);
    if !hint.is_empty() {
        return continuation(doc.pages.len(), page_hint, hint, lookup);
    }
    for page in 0..doc.pages.len() {
        if page == page_hint {
            continue;
        }
        let initial = lookup(page);
        if !initial.is_empty() {
            return continuation(doc.pages.len(), page, initial, lookup);
        }
    }
    Vec::new()
}

type ByPath<'a> = HashMap<&'a Path, Vec<Fragment<'a>>>;

struct SelectionLookup<'a> {
    layout: &'a DocLayout,
    story: StoryRef,
    by_page: HashMap<usize, ByPath<'a>>,
    initial_page: Option<HashMap<&'a Path, usize>>,
}

impl<'a> SelectionLookup<'a> {
    fn new(layout: &'a DocLayout, story: StoryRef) -> Self {
        Self { layout, story, by_page: HashMap::new(), initial_page: None }
    }

    fn find(&mut self, path: &Path, hint: usize) -> Vec<Positioned<'a>> {
        if self.story == StoryRef::Body {
            return body_fragments(self.layout, path).collect();
        }
        let found = self.from(hint, path);
        let (index, initial) = if found.is_empty() {
            let index = self.initial_page.get_or_insert_with(|| {
                let mut by_path = HashMap::new();
                for (index, page) in self.layout.pages.iter().enumerate() {
                    crate::work::steps(1);
                    for piece in fragments(page, self.story) {
                        by_path.entry(piece.path).or_insert(index);
                    }
                }
                by_path
            });
            let Some(&page) = index.get(path) else { return Vec::new() };
            (page, self.from(page, path))
        } else {
            (hint, found)
        };
        continuation(self.layout.pages.len(), index, initial, |page| self.from(page, path))
    }

    fn from(&mut self, page: usize, path: &Path) -> Vec<Positioned<'a>> {
        let Some(sheet) = self.layout.pages.get(page) else { return Vec::new() };
        crate::work::steps(1);
        let fragments_by_path = self.by_page.entry(page).or_insert_with(|| {
            let mut paths = ByPath::new();
            for f in fragments(sheet, self.story) {
                paths.entry(f.path).or_default().push(f);
            }
            paths
        });
        fragments_by_path.get(path).into_iter().flatten().map(|piece| (page, *piece)).collect()
    }
}

fn ordered<T: PartialOrd>(left: T, right: T) -> (T, T) {
    if left <= right { (left, right) } else { (right, left) }
}

impl DocLayout {
    pub fn column_segments(&self, doc: &Document, request: ColumnSelection<'_>) -> Vec<(Pos, Pos)> {
        let Some(SelectionBand { start, end: finish, x }) = request.band() else { return Vec::new() };
        let mut output = Vec::new();
        let mut lookup = SelectionLookup::new(self, start.story);
        for path in doc.paths_between(start, finish) {
            for (_, f) in lookup.find(&path, request.page_hint) {
                let [left, right] = x.map(|edge| edge - f.x);
                let first = if path == start.path { f.text.line_of(start.off) } else { 0 };
                let last = if path == finish.path { f.text.line_of(finish.off) } else { usize::MAX };
                for index in f.start.max(first)..f.end.min(last.saturating_add(1)) {
                    let (a, b) = ordered(f.text.off_at_x(index, left), f.text.off_at_x(index, right));
                    output.push((f.pos(a), f.pos(b)));
                    if output.len() == request.max_lines {
                        return output;
                    }
                }
            }
        }
        output
    }

    pub fn selection_rects(&self, doc: &Document, a: &Pos, b: &Pos, hint: usize) -> Vec<(usize, Rect)> {
        let (start, end) = ordered(a, b);
        let mut output = Vec::new();
        let mut lookup = SelectionLookup::new(self, start.story);
        for path in doc.paths_between(start, end) {
            let minimum = if path == start.path { start.off } else { 0 };
            let maximum = if path == end.path { end.off } else { usize::MAX };
            for (page, fragment) in lookup.find(&path, hint) {
                for (index, line) in fragment.lines() {
                    let selected = minimum.max(line.start)..maximum.min(line.stop);
                    if selected.start > selected.end {
                        continue;
                    }
                    let mark = index + 1 == fragment.text.lines.len() && path != end.path;
                    selection_bands(fragment, index, line, selected, mark, |rect| output.push((page, fragment.rect(rect))));
                }
            }
        }
        output
    }
}

fn selection_bands(part: Fragment<'_>, index: usize, line: &Line, selected: Range<usize>, mark: bool, mut emit: impl FnMut(Rect)) {
    let y = part.line_top(line);
    if line.vis.is_empty() {
        let max = part.text.caret_limit(index).unwrap_or(f32::INFINITY);
        let first = part.text.x_of(index, selected.start).unwrap_or(line.left).min(max);
        let last = part.text.x_of(index, selected.end).unwrap_or(first).min(max);
        let total = last - first + if mark { PARA_MARK_WIDTH } else { 0. };
        if total > 0. || mark {
            emit(Rect::new(first, y, total.max(0.), line.height));
        }
    } else {
        for (x0, x1) in part.text.x_spans(index, selected.start, selected.end) {
            emit(Rect::new(x0, y, (x1 - x0).max(0.), line.height));
        }
        if mark {
            let x = line.end_x() - if line.rtl { PARA_MARK_WIDTH } else { 0. };
            emit(Rect::new(x, y, PARA_MARK_WIDTH, line.height));
        }
    }
}

#[cfg(test)]
mod lookup_tests {
    use super::*;

    #[test]
    fn page_lookup_visits_only_the_needed_fragments() {
        crate::test_fonts();
        let source = "Open the next chapter. ".repeat(2000);
        let doc = Document::from_text(&source);
        let mut view = crate::layout(&doc, &mut crate::LayoutCache::new(), &crate::LayoutOptions::default());
        let address = (StoryRef::Body, Path::top(0));
        assert!(view.index[&address].len() > 4);
        for offset in (0..source.len()).step_by(167).chain([source.len()]) {
            let at = Pos::body(0, offset);
            let expected = view.caret(&at).unwrap();
            assert_eq!(view.page_of(&at), Some(expected.page));
        }
        let first = Pos::body(0, 0);
        let count = || crate::work::count(|| assert_eq!(view.page_of(&first), Some(0)));
        let cost = count();
        let pieces = view.index.get_mut(&address).unwrap();
        pieces.extend(std::iter::repeat_n((usize::MAX, usize::MAX), 8192));
        assert_eq!(crate::work::count(|| assert_eq!(view.page_of(&first), Some(0))), cost);
        view.index.get_mut(&address).unwrap().insert(0, (usize::MAX, 0));
        assert_eq!(crate::work::count(|| assert_eq!(view.page_of(&first), Some(0))), cost + 1);
        assert_eq!(view.page_of(&Pos::body(42, 0)), None);
    }
}
