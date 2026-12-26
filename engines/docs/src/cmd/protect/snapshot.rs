//! A transaction compares a view of the frozen text and structures. Entries
//! borrow their data from the two documents held by the transaction.
use super::{Mode, regions};
use skaf_docs_model::{
    Block, Blocks, Document, InlineObject, PARA_WALK_DEPTH, Paragraph, SectionProps, StoryRef, Table,
    control::{ContentControl, ControlKind, ControlWrap, control_events, pair_events},
    para::OBJ,
    props::{CellProps, CharProps, ParaProps, RowProps},
};
use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

pub(crate) fn outside_unchanged(before: &Document, after: &Document, author: &str) -> bool {
    if !document_state_matches(before, after) {
        return false;
    }
    let forms = Mode::from_document(before) == Some(Mode::Forms);
    let old = if forms { BTreeMap::new() } else { permissions(before, author) };
    let current = if forms { BTreeMap::new() } else { permissions(after, author) };
    let compare_story = |story: StoryRef, blocks: &Blocks, updated: &Blocks| {
        blocks.len() == updated.len() && blocks.iter().zip(updated).all(|(a, b)| Arc::ptr_eq(a, b))
            || inspect(blocks, forms, old.get(&story)) == inspect(updated, forms, current.get(&story))
    };
    if !compare_story(StoryRef::Body, &before.body, &after.body) {
        return false;
    }
    let mut left = before.parts.iter();
    let mut right = after.parts.iter();
    loop {
        match (left.next(), right.next()) {
            (None, None) => return true,
            (Some((id, a)), Some((key, b)))
                if id == key && a.kind == b.kind && a.body == b.body && compare_story(StoryRef::part(*id), &a.blocks, &b.blocks) => {}
            _ => return false,
        }
    }
}

fn document_state_matches(before: &Document, after: &Document) -> bool {
    let style_a = &before.styles;
    let style_b = &after.styles;
    let same_styles = Arc::ptr_eq(style_a, style_b)
        || (style_a.default_chr == style_b.default_chr
            && style_a.default_para == style_b.default_para
            && style_a.styles.iter().all(|style| style_b.get(&style.id) == Some(style)));
    let same_numbering = Arc::ptr_eq(&before.numbering, &after.numbering)
        || (before.numbering.abstracts.iter().all(|list| after.numbering.abstracts.contains(list))
            && before.numbering.nums.iter().all(|list| after.numbering.nums.contains(list)));
    same_styles
        && same_numbering
        && (&before.settings, &before.core, &before.custom_props, &before.last_section)
            == (&after.settings, &after.core, &after.custom_props, &after.last_section)
        && (&before.glossary, &before.footnote_separators, &before.endnote_separators)
            == (&after.glossary, &after.footnote_separators, &after.endnote_separators)
        && before.sources.iter().all(|source| after.sources.contains(source))
        && before.comments.iter().all(|(key, comment)| after.comments.get(key).is_some_and(|other| comment.resolved == other.resolved))
}

type Boundaries = HashMap<Vec<u32>, HashMap<usize, Step>>;

#[derive(Clone, Copy, Debug)]
enum Step {
    PermissionStarts,
    PermissionEnds,
    ControlStarts { editable: bool },
    ControlEnds,
}

fn permissions(doc: &Document, author: &str) -> BTreeMap<StoryRef, Boundaries> {
    let mut permitted: BTreeMap<StoryRef, Boundaries> = BTreeMap::new();
    for range in doc.perm_ranges().into_iter().filter(|range| regions::editable_by(range, author)) {
        let story = permitted.entry(range.start.story).or_default();
        let start = range.start.off.saturating_sub(OBJ.len_utf8());
        story.entry(range.markers.start.paragraph.path.0).or_default().insert(start, Step::PermissionStarts);
        // The model permits an unclosed range to end when its story ends.
        // The implicit endpoint has no closing object, so the walk ignores it.
        story.entry(range.markers.end.paragraph.path.0).or_default().insert(range.markers.end.off, Step::PermissionEnds);
    }
    permitted
}

fn controls(blocks: &Blocks) -> HashMap<usize, HashMap<usize, Step>> {
    let markers = control_events(blocks);
    let (pairs, _) = pair_events(&markers);
    let mut result = HashMap::<usize, HashMap<usize, Step>>::new();
    for (first, last, _) in pairs {
        let (opening, closing) = (markers[first], markers[last]);
        if let (Some(control), Some((block, start)), Some((end, close))) = (opening.control(), opening.text_address(), closing.text_address()) {
            result.entry(block).or_default().insert(start, Step::ControlStarts { editable: control.lock.can_edit() });
            result.entry(end).or_default().insert(close, Step::ControlEnds);
        }
    }
    result
}

#[derive(Debug, PartialEq)]
enum Token<'a> {
    Text(&'a str, &'a CharProps),
    Object(Option<&'a InlineObject>, &'a CharProps),
    Permission(&'a InlineObject),
    // The value of a fillable control may change without changing its design.
    FormControl(ControlDesign<'a>),
    ControlEnd,
    Mark(&'a ParaProps, &'a CharProps),
    Section(&'a SectionProps),
    Table(&'a skaf_docs_model::props::TableProps, &'a [f32], &'a ControlWrap),
    Row(&'a RowProps, &'a ControlWrap),
    Cell(&'a CellProps, &'a ControlWrap),
    EndContainer,
    Deep(&'a Blocks),
    Omit,
}

#[derive(Debug)]
struct ControlDesign<'a>(&'a ContentControl);

impl PartialEq for ControlDesign<'_> {
    fn eq(&self, other: &Self) -> bool {
        let (a, b) = (self.0, other.0);
        if !a.lock.can_edit() || !b.lock.can_edit() {
            return a == b;
        }
        let equal_kind = match (&a.kind, &b.kind) {
            (
                ControlKind::CheckBox { checked_char: ac, checked_font: af, unchecked_char: auc, unchecked_font: auf, .. },
                ControlKind::CheckBox { checked_char: bc, checked_font: bf, unchecked_char: buc, unchecked_font: buf, .. },
            ) => (ac, af, auc, auf) == (bc, bf, buc, buf),
            (ControlKind::ComboBox { items: a, .. }, ControlKind::ComboBox { items: b, .. })
            | (ControlKind::DropDown { items: a, .. }, ControlKind::DropDown { items: b, .. }) => a == b,
            (
                ControlKind::Date { format: af, lid: al, calendar: ac, store_as: as_, .. },
                ControlKind::Date { format: bf, lid: bl, calendar: bc, store_as: bs, .. },
            ) => (af, al, ac, as_) == (bf, bl, bc, bs),
            _ => a.kind == b.kind,
        };
        equal_kind
            && (a.id, &a.tag, &a.title, a.lock, &a.placeholder, a.temporary, &a.radio, &a.placeholder_text, a.block)
                == (b.id, &b.tag, &b.title, b.lock, &b.placeholder, b.temporary, &b.radio, &b.placeholder_text, b.block)
            && (&a.rpr_xml, &a.run_props, &a.extra, &a.end_pr_xml, a.form_size, a.form_raise, &a.form_xml, a.formatting_allowed)
                == (&b.rpr_xml, &b.run_props, &b.extra, &b.end_pr_xml, b.form_size, b.form_raise, &b.form_xml, b.formatting_allowed)
    }
}

#[derive(Clone, Copy, Default)]
struct Coverage {
    paragraphs: bool,
    frozen: bool,
}

impl Coverage {
    fn join(&mut self, child: Self) {
        self.paragraphs |= child.paragraphs;
        self.frozen |= child.frozen;
    }

    fn protects(self, control: &ControlWrap) -> bool {
        self.frozen || !self.paragraphs || !control.is_empty()
    }
}

struct Survey<'a> {
    result: Vec<Token<'a>>,
    route: Vec<u32>,
    ranges: Option<&'a Boundaries>,
    forms: bool,
    permitted: usize,
    open_controls: Vec<bool>,
}

impl<'a> Survey<'a> {
    fn editable(&self) -> bool {
        if self.forms { self.open_controls.last().copied().unwrap_or_default() } else { self.permitted > 0 }
    }

    fn blocks(&mut self, blocks: &'a Blocks, depth: usize) -> Coverage {
        if depth > PARA_WALK_DEPTH {
            if !blocks.is_empty() {
                self.result.push(Token::Deep(blocks));
            }
            return Coverage::default();
        }
        let forms = if self.forms { controls(blocks) } else { HashMap::new() };
        let mut coverage = Coverage::default();
        for (index, child) in blocks.iter().enumerate() {
            self.route.push(index as u32);
            let visit = match child.as_ref() {
                Block::Text(para) => {
                    let markers = if self.forms { forms.get(&index) } else { self.ranges.and_then(|ranges| ranges.get(self.route.as_slice())) };
                    Coverage { paragraphs: true, frozen: self.paragraph(para, markers) }
                }
                Block::Grid(table) => self.table(table, depth + 1),
            };
            coverage.join(visit);
            self.route.pop();
        }
        coverage
    }

    fn table(&mut self, table: &'a Table, depth: usize) -> Coverage {
        let table_slot = self.reserve(Token::Table(&table.props, &table.grid, table.boundary.markers()));
        let mut table_coverage = Coverage::default();
        for (r, row) in table.rows.iter().enumerate() {
            let row_slot = self.reserve(Token::Row(&row.props, row.boundary.markers()));
            let mut row_coverage = Coverage::default();
            self.route.push(r as u32);
            for (c, cell) in row.cells.iter().enumerate() {
                let cell_slot = self.reserve(Token::Cell(&cell.props, cell.boundary.markers()));
                self.route.push(c as u32);
                let coverage = self.blocks(&cell.blocks, depth);
                self.route.pop();
                self.close(cell_slot, coverage.protects(cell.boundary.markers()));
                row_coverage.join(coverage);
            }
            self.route.pop();
            self.close(row_slot, row_coverage.protects(row.boundary.markers()));
            table_coverage.join(row_coverage);
        }
        self.close(table_slot, table_coverage.protects(table.boundary.markers()));
        table_coverage
    }

    fn reserve(&mut self, token: Token<'a>) -> usize {
        let index = self.result.len();
        self.result.push(token);
        index
    }

    fn close(&mut self, index: usize, preserve: bool) {
        if preserve {
            self.result.push(Token::EndContainer);
        } else if index + 1 == self.result.len() {
            self.result.pop();
        } else {
            self.result[index] = Token::Omit;
        }
    }

    fn paragraph(&mut self, para: &'a Paragraph, markers: Option<&HashMap<usize, Step>>) -> bool {
        let mark = self.result.len();
        let mut objects = para.objects.iter();
        let text = &para.text;
        let mut drawn = 0;
        // Gaps or invalid run endpoints use the paragraph mark's formatting.
        // The text still enters the protected view.
        for (range, props) in para.run_ranges() {
            let end = text.floor_char_boundary(range.end);
            if let Some(run) = text.get(drawn..end) {
                self.run(run, drawn, props, &mut objects, markers);
                drawn = end;
            }
        }
        if let Some(tail) = text.get(drawn..) {
            self.run(tail, drawn, &para.mark, &mut objects, markers);
        }
        if !self.editable() {
            self.result.push(Token::Mark(&para.props, &para.mark));
        }
        if let Some(section) = para.section.as_deref() {
            self.result.push(Token::Section(section));
        }
        // A boundary alone does not make table formatting protected.
        self.result[mark..].iter().any(|token| !matches!(token, Token::FormControl(_) | Token::ControlEnd | Token::Permission(_)))
    }

    fn run(
        &mut self,
        text: &'a str,
        base: usize,
        props: &'a CharProps,
        objects: &mut std::slice::Iter<'a, InlineObject>,
        markers: Option<&HashMap<usize, Step>>,
    ) {
        let mut prev = 0;
        for (offset, _) in text.match_indices(OBJ) {
            if !self.editable() && prev < offset {
                self.result.push(Token::Text(&text[prev..offset], props));
            }
            let payload = objects.next();
            let transition = markers.and_then(|local| local.get(&(base + offset))).copied();
            match (transition, payload) {
                (Some(Step::PermissionStarts), Some(object @ InlineObject::PermStart { .. })) => {
                    self.result.push(Token::Permission(object));
                    self.permitted += 1;
                }
                (Some(Step::PermissionEnds), Some(object @ InlineObject::PermEnd { .. })) => {
                    self.result.push(Token::Permission(object));
                    self.permitted = self.permitted.saturating_sub(1);
                }
                (Some(Step::ControlStarts { editable }), Some(InlineObject::ControlStart { control })) => {
                    self.result.push(Token::FormControl(ControlDesign(control)));
                    self.open_controls.push(editable);
                }
                (Some(Step::ControlEnds), Some(InlineObject::ControlEnd)) => {
                    self.result.push(Token::ControlEnd);
                    self.open_controls.pop();
                }
                (_, Some(marker @ (InlineObject::PermStart { .. } | InlineObject::PermEnd { .. }))) => {
                    self.result.push(Token::Object(Some(marker), props))
                }
                _ if !self.editable() => self.result.push(Token::Object(payload, props)),
                _ => {}
            }
            prev = offset + OBJ.len_utf8();
        }
        if !self.editable() && prev < text.len() {
            self.result.push(Token::Text(&text[prev..], props));
        }
    }
}

fn inspect<'a>(blocks: &'a Blocks, forms: bool, ranges: Option<&'a Boundaries>) -> Vec<Token<'a>> {
    let mut visitor = Survey { result: Vec::new(), route: Vec::new(), ranges, forms, permitted: 0, open_controls: Vec::new() };
    visitor.blocks(blocks, 0);
    visitor.result.retain(|token| !matches!(token, Token::Omit));
    visitor.result
}
