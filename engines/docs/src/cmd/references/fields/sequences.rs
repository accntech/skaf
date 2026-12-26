//! Resolve dependent fields in reading order. Only changed output values
//! force a document copy. Interactive updates also clear the dirty flag.
use super::super::toc::heading_style_level;
use super::{FieldCode, Update, apply, flag, properties, target};
use skaf_docs_layout::{
    fields::{field_name, field_number, format_switch},
    styleref::{At, StyleIndex},
};
use skaf_docs_model::{Document, InlineObject, Path, Pos, StoryRef};
use std::collections::{HashMap, HashSet};

enum Event {
    Heading(u8),
    Anchor(u32),
    Number(Path, usize),
}

fn events(doc: &Document, story: StoryRef, stack: &mut Vec<(StoryRef, Event)>) {
    let base = stack.len();
    doc.visit_paragraphs(story, |route, line| {
        if story == StoryRef::Body
            && let Some(level) = heading_style_level(line)
        {
            stack.push((story, Event::Heading(level)));
        }
        if line.objects.is_empty() {
            return;
        }
        let mut removed = line.deleted_ranges().into_iter().peekable();
        for (slot, (byte, item)) in line.objects_with_offsets().enumerate() {
            stack.extend(item.text_boxes().into_iter().map(|id| (story, Event::Anchor(id))));
            let InlineObject::Field { instr, .. } = item else { continue };
            while removed.next_if(|span| span.end <= byte).is_some() {}
            if removed.peek().is_some_and(|span| span.contains(&byte)) {
                continue;
            }
            if field_name(instr) == "SEQ" {
                stack.push((story, Event::Number(Path(route.to_vec()), slot)));
            }
        }
    });
    stack[base..].reverse();
}

#[derive(Default)]
struct Counter {
    value: u32,
    epoch: u32,
}

impl Counter {
    fn advance(&mut self, code: &FieldCode, headings: &[u32; 10]) {
        if let Some(level @ 1..=9) = code.arg('s').and_then(|v| v.parse::<usize>().ok()) {
            let epoch = headings[level];
            if epoch != self.epoch {
                self.epoch = epoch;
                self.value = 0;
            }
        }
        if let Some(base) = code.arg('r').and_then(|s| s.parse().ok()) {
            self.value = base;
        } else if !code.has('c') {
            self.value = self.value.saturating_add(1);
        }
    }
}

pub(super) fn numbers(doc: &Document) -> Vec<Update> {
    let mut seen = HashSet::new();
    let mut stack = Vec::new();
    let mut levels = [0u32; 10];
    let mut counts = HashMap::<String, Counter>::new();
    let mut edits = Vec::new();
    events(doc, StoryRef::Body, &mut stack);
    while let Some((story, action)) = stack.pop() {
        match action {
            Event::Heading(level) => {
                if let Some(epoch) = levels.get_mut(usize::from(level)) {
                    *epoch = epoch.saturating_add(1);
                }
            }
            Event::Anchor(id) => {
                if seen.insert(id) {
                    events(doc, StoryRef::part(id), &mut stack);
                }
            }
            Event::Number(path, slot) => {
                let Some(InlineObject::Field { instr, locked, .. }) = doc.para(story, &path).and_then(|p| p.objects.get(slot)) else { continue };
                let code = FieldCode::parse(instr);
                let Some(key) = code.args.first() else { continue };
                let counter = counts.entry(key.clone()).or_default();
                counter.advance(&code, &levels);
                if *locked {
                    continue;
                }
                let value = if code.has('h') { String::new() } else { field_number(instr, format_switch(instr).unwrap_or_default(), counter.value) };
                edits.push(Update { story, path, slot, value });
            }
        }
    }
    edits
}

fn collect(doc: &Document, kind: &str, mut eval: impl FnMut(&[u32], &str) -> Option<String>) -> Vec<Update> {
    let mut list = Vec::new();
    doc.visit_paragraphs(StoryRef::Body, |route, line| {
        for (slot, obj) in line.objects.iter().enumerate() {
            if let InlineObject::Field { instr, locked: false, .. } = obj
                && field_name(instr) == kind
                && let Some(value) = eval(route, instr)
            {
                list.push(Update { story: StoryRef::Body, path: Path(route.to_vec()), slot, value });
            }
        }
    });
    list
}

pub(super) fn styles(doc: &Document) -> Vec<Update> {
    let mut index = None;
    collect(doc, "STYLEREF", |route, instr| {
        let lookup = index.get_or_insert_with(|| StyleIndex::build(doc));
        let paragraph = lookup.index_of(&Path(route.to_vec()))?;
        Some(properties::text_result(instr, lookup.eval(instr, At::Through(paragraph))))
    })
}

fn bookmark_map(doc: &Document) -> HashMap<String, Pos> {
    let mut starts = HashMap::new();
    for story in std::iter::once(StoryRef::Body).chain(doc.parts.keys().copied().map(StoryRef::part)) {
        doc.visit_paragraphs(story, |route, line| {
            if line.objects.is_empty() {
                return;
            }
            for (off, obj) in line.objects_with_offsets() {
                if let InlineObject::BookmarkStart { name } = obj {
                    starts.entry(name.clone()).or_insert_with(|| Pos::new(story, Path(route.to_vec()), off));
                }
            }
        });
    }
    starts
}

fn references(view: &Document, original: &Document, missing: &str) -> Vec<Update> {
    let mut bookmarks = None;
    let mut values = HashMap::<String, Option<String>>::new();
    collect(view, "REF", |_, instr| {
        if ['r', 'n', 'w', 'p'].iter().any(|&c| flag(instr, c)) {
            return None;
        }
        let code = FieldCode::parse(instr);
        let index = bookmarks.get_or_insert_with(|| bookmark_map(view));
        let Some((key, pos)) = index.get_key_value(target(&code)) else { return Some(missing.to_owned()) };
        let text = values.entry(key.clone()).or_insert_with(|| {
            let source = if pos.story == StoryRef::Body { view } else { original };
            if !properties::bookmark_ends_in_its_paragraph(source, key, pos) {
                return None;
            }
            properties::bookmark_text_at(source, key, pos)
        });
        text.as_ref().map(|s| properties::text_result(instr, s.clone()))
    })
}

pub(crate) fn output_fields_with(original: &Document, message: &str) -> Option<Document> {
    let mut copy = None;
    for phase in 0..3 {
        let view = copy.as_ref().unwrap_or(original);
        let mut changes = match phase {
            0 => numbers(view),
            1 => styles(view),
            _ => references(view, original, message),
        };
        changes.retain(|change| change.differs(view));
        if !changes.is_empty() {
            apply(copy.get_or_insert_with(|| original.clone()), changes, true).ok()?;
        }
    }
    copy
}

#[cfg(test)]
mod tests {
    use super::*;
    use skaf_docs_model::{CharProps, PartKind, para::ShapeKind};

    fn anchor(id: u32) -> InlineObject {
        InlineObject::Shape {
            kind: ShapeKind::TextBox,
            story: Some(id),
            w: 48.,
            h: 18.,
            fill: None,
            stroke: None,
            stroke_width: 0.,
            freeform: None,
            float: Default::default(),
            effects: Default::default(),
            extra: Default::default(),
        }
    }

    fn append(doc: &mut Document, story: StoryRef, obj: InlineObject) {
        let line = doc.para_mut(story, &Path::top(0)).unwrap();
        line.insert_object(line.len(), obj, &CharProps::default()).unwrap();
    }

    #[test]
    fn long_loop_of_reused_text_boxes_numbers_the_innermost_caption_once() {
        let mut doc = Document::new();
        let ids: Vec<_> = (0..4096).map(|_| doc.try_add_part(PartKind::TextBox, Vec::new()).unwrap()).collect();
        let mut parent = StoryRef::Body;
        for id in &ids {
            append(&mut doc, parent, anchor(*id));
            parent = StoryRef::part(*id);
        }
        append(&mut doc, parent, anchor(ids[0]));
        let field = || InlineObject::Field {
            instr: "SEQ Diagram".into(),
            result: "stale".into(),
            dirty: true,
            locked: false,
            code: false,
            form: String::new(),
        };
        append(&mut doc, parent, field());
        append(&mut doc, StoryRef::Body, anchor(ids[12]));
        append(&mut doc, StoryRef::Body, field());
        let pending = numbers(&doc);
        assert_eq!(pending.len(), 2);
        assert_eq!((pending[0].story, pending[0].value.as_str()), (parent, "1"));
        assert_eq!((pending[1].story, pending[1].value.as_str()), (StoryRef::Body, "2"));
        apply(&mut doc, pending, true).unwrap();
        assert!(output_fields_with(&doc, "missing").is_none());
    }
}
