//! Refresh fields with a rendered list in the main document story.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use super::cross_refs::{caption_label, is_caption};
use super::render::entry;
use super::sources::bib_order;
use super::styles::style;
use super::{
    Block, CharProps, CmdError, CmdResult, Document, FieldCode, InlineObject, Paragraph, Path, Pos, Session, StoryRef, TabAlign, TabLeader, TabStop,
    Value, delete_selection, heading_letter, p, sel_result, sort_key,
};
use crate::cmd::references::{field_words_with_offsets, page_at, page_formats, page_text};
use skaf_docs_model::{para::OBJ, para_block};

pub(super) const ENTRY_STYLE: &str = "ListEntry";
const MAX_WRAPPED: usize = 10_000;

fn sequence_name(label: &str) -> String {
    let mut identifier = String::with_capacity(label.len());
    for token in label.split_whitespace() {
        if !identifier.is_empty() {
            identifier.push('_');
        }
        identifier.push_str(token);
    }
    identifier
}

pub fn figures_instr(request: &Value) -> String {
    let mut sequence = String::new();
    let mut space = false;
    let raw = p::str(request, "label").unwrap_or_default();
    for ch in raw.chars().filter(|c| !c.is_control() && !matches!(c, '"' | '\\')).take(40) {
        if ch.is_whitespace() {
            space = !sequence.is_empty();
            continue;
        }
        if space {
            sequence.push('_');
            space = false;
        }
        sequence.push(ch);
    }
    if sequence.is_empty() {
        sequence.push_str("Figure");
    }
    let enabled = |key| p::bool(request, key) != Some(false);
    let code = match enabled("includeLabel") {
        true => 'c',
        false => 'a',
    };
    let pages = match (enabled("pageNumbers"), enabled("rightAlign")) {
        (false, _) => r" \n",
        (true, false) => r#" \p " ""#,
        _ => "",
    };
    format!(r#"TOC \{code} "{sequence}"{pages}"#)
}

pub(super) fn table_of_figures(session: &mut Session, request: &Value) -> CmdResult {
    let tab = p::str(request, "tabLeader").map(crate::cmd::references::leader);
    generated_list(session, &figures_instr(request), "", tab)?;
    sel_result(session)
}

fn field(instr: String) -> InlineObject {
    InlineObject::Field { instr, result: String::new(), locked: false, dirty: false, code: false, form: String::new() }
}

pub(crate) fn generated_list(session: &mut Session, instruction: &str, heading: &str, leader: Option<TabLeader>) -> Result<(), CmdError> {
    let position = delete_selection(session)?;
    if position.story != StoryRef::Body || position.path.depth() != 0 {
        return Err(CmdError::Failed("Insert the list in the main text.".into()));
    }
    let mut paragraph = if heading.is_empty() { Paragraph::new() } else { Paragraph::with_text(heading, CharProps::default()).styled("Heading1") };
    paragraph.insert_object(paragraph.len(), field(instruction.to_owned()), &CharProps::default())?;
    let doc = &mut session.doc;
    let at = if doc.para_at(&position).is_some_and(Paragraph::is_empty) { position.path.last() } else { doc.split_paragraph(&position)?.path.last() };
    doc.insert_block(StoryRef::Body, &Path::top(at), Block::Text(paragraph))?;
    if let Some(leader) = leader {
        let mut seed = Paragraph::new().styled(ENTRY_STYLE);
        seed.props.tabs = Some(vec![TabStop::new(0.0, TabAlign::Right, leader)]);
        doc.insert_block(StoryRef::Body, &Path::top(at + 1), Block::Text(seed))?;
    }
    session.touch();
    update_generated(session)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Bibliography,
    Index,
    Authorities,
    Figures,
}

fn named_field(instruction: &str, expected: &str) -> bool {
    let input = instruction.trim_start();
    if input.starts_with('"') {
        return field_words_with_offsets(input).next().is_some_and(|word| word.text.trim_start_matches('=').eq_ignore_ascii_case(expected));
    }
    let bare = input.trim_start_matches('=');
    bare.get(..expected.len()).is_some_and(|name| name.eq_ignore_ascii_case(expected))
        && bare[expected.len()..].chars().next().is_none_or(|ch| ch.is_whitespace() || ch == '"')
}

fn identify(instruction: &str) -> Option<Kind> {
    let name = instruction.trim_start();
    if name.starts_with("BIBLIOGRAPHY") {
        Some(Kind::Bibliography)
    } else if name.starts_with("INDEX") {
        Some(Kind::Index)
    } else if name.starts_with("TOA") {
        Some(Kind::Authorities)
    } else if named_field(name, "TOC") && FieldCode::parse(name).is_table_of_figures() {
        Some(Kind::Figures)
    } else {
        None
    }
}

fn list_instruction(object: &InlineObject) -> Option<&str> {
    let InlineObject::Field { instr, .. } = object else { return None };
    identify(instr)?;
    Some(instr.trim_start())
}

fn primary_list_field(para: &Paragraph) -> Option<&str> {
    for item in &para.objects {
        if let Some(instruction) = list_instruction(item) {
            return Some(instruction);
        }
    }
    None
}

pub(crate) fn starts_generated_list(para: &Paragraph) -> bool {
    primary_list_field(para).is_some()
}

pub(in crate::cmd) fn is_list_entry(para: &Paragraph) -> bool {
    para.props.style.as_deref() == Some(ENTRY_STYLE) && !para.objects.iter().any(|object| list_instruction(object).is_some())
}

pub(in crate::cmd) fn wrapped_list(session: &Session, first: usize) -> Option<(String, usize, usize, usize)> {
    let first_para = session.doc.body.get(first)?.as_para()?;
    let (slot, start, instruction) = first_para.objects_with_offsets().enumerate().find_map(|(slot, (offset, object))| {
        let InlineObject::FieldStart { instr, .. } = object else { return None };
        identify(instr)?;
        Some((slot, offset, instr.trim_start()))
    })?;
    if !first_para.text.get(..start)?.chars().all(|ch| ch.is_whitespace() || ch == OBJ) {
        return None;
    }
    let mut fields = 0usize;
    for (relative, block) in session.doc.body[first..].iter().take(MAX_WRAPPED).enumerate() {
        let Some(para) = block.as_para() else { continue };
        let skip = if relative == 0 { slot } else { 0 };
        for (offset, object) in para.objects_with_offsets().skip(skip) {
            match object {
                InlineObject::FieldStart { .. } => fields += 1,
                InlineObject::FieldEnd if fields == 1 => return Some((instruction.to_owned(), start, first + relative, offset + OBJ.len_utf8())),
                InlineObject::FieldEnd => fields = fields.saturating_sub(1),
                _ => (),
            }
        }
    }
    None
}

fn erase_blocks(doc: &mut Document, from: usize, to: usize) {
    if from < to {
        doc.body.drain(from..to);
        if doc.body.last().is_none_or(|tail| tail.as_table().is_some()) {
            doc.body.push(para_block(Paragraph::new()));
        }
    }
}

fn unwrap_list(session: &mut Session, first: usize, instruction: String, start: usize, last: usize, end: usize) -> Result<Option<u64>, CmdError> {
    let doc = &mut session.doc;
    let header = Path::top(first);
    let following = Path::top(first + 1);
    let header_end = if first == last {
        end
    } else {
        erase_blocks(doc, first + 1, last);
        let tail = doc.para_mut(StoryRef::Body, &following)?;
        tail.delete(0, end)?;
        if tail.is_empty() && tail.section.is_none() {
            erase_blocks(doc, first + 1, first + 2);
        }
        doc.para(StoryRef::Body, &header).map_or(end, Paragraph::len)
    };

    let para = doc.para_mut(StoryRef::Body, &header)?;
    para.delete(start, header_end)?;
    para.insert_object(start, field(instruction), &CharProps::default())?;
    let field_end = start + OBJ.len_utf8();
    if para.len() > field_end {
        let remainder = para.split_off(field_end)?;
        doc.insert_block(StoryRef::Body, &following, Block::Text(remainder))?;
    }

    let para = doc.para_mut(StoryRef::Body, &header)?;
    let separated = if para.objects_with_offsets().take_while(|(offset, _)| *offset < start).any(|(_, object)| list_instruction(object).is_some()) {
        let next = para.split_off(start)?;
        let revision = next.rev;
        doc.insert_block(StoryRef::Body, &following, Block::Text(next))?;
        Some(revision)
    } else {
        None
    };
    session.touch();
    Ok(separated)
}

fn ensure_entry_style(doc: &mut Document) {
    if doc.styles.get(ENTRY_STYLE).is_none() {
        Arc::make_mut(&mut doc.styles).upsert(skaf_docs_model::Style {
            id: ENTRY_STYLE.to_owned(),
            name: "List Entry".to_owned(),
            kind: skaf_docs_model::StyleKind::Paragraph,
            based_on: Some("Normal".into()),
            para: skaf_docs_model::ParaProps { space_after: Some(4.0), ..Default::default() },
            hidden: true,
            ..Default::default()
        });
    }
}

fn tab_leader(para: &Paragraph) -> Option<TabLeader> {
    Some(para.props.tabs.as_ref()?.last()?.appearance.leader)
}

fn clear_saved_figures(doc: &mut Document, block: usize) -> Option<TabLeader> {
    let paragraph = doc.para_mut(StoryRef::Body, &Path::top(block)).ok()?;
    let mut removed = false;
    for object in &mut paragraph.objects {
        if let InlineObject::Field { instr, result, .. } = object
            && !result.is_empty()
            && identify(instr) == Some(Kind::Figures)
        {
            result.clear();
            removed = true;
        }
    }
    if removed {
        paragraph.touch();
        tab_leader(paragraph)
    } else {
        None
    }
}

pub fn update_generated(session: &mut Session) -> Result<(), CmdError> {
    let mut relocated_leader: Option<(u64, TabLeader)> = None;
    let mut block = 0usize;
    while block < session.doc.body.len() {
        let mut index_leader = None;
        let mut normalized = None;
        if let Some((instr, start, last, end)) = wrapped_list(session, block) {
            if identify(&instr) == Some(Kind::Index) {
                index_leader = crate::cmd::index::wrapped_entry_leader(session, block, start, last, end);
            }
            if let Some(revision) = unwrap_list(session, block, instr.clone(), start, last, end)? {
                if let Some(leader) = index_leader.take() {
                    relocated_leader = Some((revision, leader));
                }
            } else {
                normalized = Some(instr);
            }
        }
        let active = normalized.or_else(|| session.doc.body[block].as_para().and_then(primary_list_field).map(str::to_owned));
        let Some(instruction) = active else {
            block += 1;
            continue;
        };
        let Some(kind) = identify(&instruction) else {
            block += 1;
            continue;
        };
        ensure_entry_style(&mut session.doc);
        if kind == Kind::Index {
            let revision = session.doc.body[block].as_para().map(|para| para.rev);
            let pending = || relocated_leader.take_if(|(owner, _)| Some(*owner) == revision).map(|(_, leader)| leader);
            crate::cmd::index::rebuild_from(session, block, index_leader.or_else(pending), instruction)?;
            block += 1;
            continue;
        }
        let saved_leader = if kind == Kind::Figures { clear_saved_figures(&mut session.doc, block) } else { None };
        let start = block + 1;
        let mut previous = session.doc.body[start..].iter().map_while(|entry| entry.as_para().filter(|para| is_list_entry(para)));
        let (count, leader) = match previous.next() {
            Some(first) => (previous.count() + 1, tab_leader(first).or(saved_leader)),
            None => (0, saved_leader),
        };
        erase_blocks(&mut session.doc, start, start + count);
        session.touch();

        let entries = render_entries(session, kind, &instruction);
        let width = crate::cmd::page::sect(session).text_width();
        let blocks = entries.into_iter().map(|(text, hanging)| {
            let mut paragraph = Paragraph::with_text(&text, CharProps::default()).styled(ENTRY_STYLE);
            if hanging {
                paragraph.props.indent_left = Some(36.0);
                paragraph.props.indent_first = Some(-36.0);
            }
            if text.contains('\t') {
                paragraph.props.tabs = Some(vec![TabStop::new(width - 0.5, TabAlign::Right, leader.unwrap_or(TabLeader::Dot))]);
            }
            para_block(paragraph)
        });
        session.doc.body.splice(start..start, blocks);
        session.touch();
        block += 1;
    }
    session.touch();
    Ok(())
}

fn caption_system(para: &Paragraph) -> Option<(&str, usize)> {
    para.objects_with_offsets().find_map(|(offset, object)| {
        let InlineObject::Field { instr, .. } = object else { return None };
        named_field(instr, "SEQ").then_some((instr.as_str(), offset))
    })
}

fn caption_part(para: &Paragraph, label: &str, omit_number: bool) -> Option<String> {
    let (seq_at, ordinary) = if let Some((instr, offset)) = caption_system(para) {
        let parsed = FieldCode::parse(instr);
        if !parsed.args.first().is_some_and(|value| value.eq_ignore_ascii_case(label)) {
            return None;
        }
        (Some(offset), None)
    } else {
        let displayed = para.plain_text();
        if !caption_label(para, &displayed).is_some_and(|name| sequence_name(&name).eq_ignore_ascii_case(label)) {
            return None;
        }
        (None, Some(displayed))
    };
    if !omit_number {
        return Some(ordinary.unwrap_or_else(|| para.plain_text()));
    }
    let remainder = if let Some(seq_at) = seq_at {
        // Each object has exactly one marker in the paragraph's text.
        let from = seq_at + OBJ.len_utf8();
        let mut text = String::new();
        let mut end = from;
        for (offset, object) in para.objects_with_offsets().filter(|(offset, _)| *offset >= from) {
            text.push_str(&para.text[end..offset]);
            text.push_str(object.plain_text());
            end = offset + OBJ.len_utf8();
        }
        text.push_str(&para.text[end..]);
        text
    } else {
        let name = label.replace('_', " ");
        let text = ordinary?;
        let left = text.trim_start();
        let content = left.get(..name.len()).filter(|front| front.eq_ignore_ascii_case(&name)).map_or(text.as_str(), |_| &left[name.len()..]);
        let content = content.trim_start();
        if content.starts_with(|ch: char| ch.is_ascii_digit()) {
            content.find(char::is_whitespace).map_or("", |byte| &content[byte..]).to_owned()
        } else {
            content.to_owned()
        }
    };
    Some(remainder.trim_start_matches(|ch: char| ch.is_whitespace() || matches!(ch, ':' | '.' | '-' | '–' | '—')).trim_end().to_owned())
}

fn render_entries(session: &mut Session, kind: Kind, instruction: &str) -> Vec<(String, bool)> {
    if kind == Kind::Bibliography {
        let format = style(&session.bib_style);
        return bib_order(&session.doc, format, crate::cmd::default_lang(session))
            .into_iter()
            .enumerate()
            .map(|(ordinal, index)| (entry(&session.doc.sources[index], format.name, ordinal + 1), !format.numbered()))
            .collect();
    }
    let field = FieldCode::parse(instruction);
    let label = (kind == Kind::Figures).then(|| field.arg('c').or_else(|| field.arg('a')).map_or_else(|| "Figure".into(), sequence_name));
    let doc = &session.doc;
    let mut marks = Vec::new();
    for path in doc.para_paths(StoryRef::Body) {
        let Some(para) = doc.para(StoryRef::Body, &path) else { continue };
        if let Some(label) = &label {
            if is_caption(doc, para)
                && let Some(text) = caption_part(para, label, field.has('a'))
            {
                marks.push((text, Pos::new(StoryRef::Body, path, 0)));
            }
        } else {
            let command = if kind == Kind::Index { "XE" } else { "TA" };
            for (off, object) in para.objects_with_offsets() {
                if let InlineObject::Field { instr, .. } = object
                    && instr.trim_start().starts_with(command)
                {
                    let text = instr.split('"').nth(1).unwrap_or_default().to_owned();
                    marks.push((text, Pos::new(StoryRef::Body, path.clone(), off)));
                }
            }
        }
    }
    if marks.is_empty() {
        return Vec::new();
    }
    if kind == Kind::Figures && field.has('n') {
        return marks.into_iter().map(|(text, _)| (text, false)).collect();
    }
    let formats = page_formats(session);
    let layout = session.page_layout();
    let pages = marks.into_iter().map(|(text, position)| {
        let page =
            page_at(&layout, &formats, &position).map_or_else(|| (0, "1".into()), |(index, number, format)| (index, page_text(number, format)));
        (text, page)
    });
    if kind == Kind::Figures {
        let separator = field.arg('p').unwrap_or("\t");
        pages.map(|(text, (_, label))| (format!("{text}{separator}{label}"), false)).collect()
    } else {
        render_grouped_entries(session, kind, pages)
    }
}

fn render_grouped_entries(session: &Session, kind: Kind, marks: impl Iterator<Item = (String, (usize, String))>) -> Vec<(String, bool)> {
    let locale = crate::cmd::default_lang(session);
    let mut entries: HashMap<String, (HashSet<usize>, Vec<String>)> = HashMap::new();
    for (term, (page, label)) in marks {
        let (seen, labels) = entries.entry(term).or_default();
        if seen.insert(page) {
            labels.push(label);
        }
    }
    let mut ordered: Vec<_> = entries.into_iter().collect();
    ordered.sort_by_cached_key(|(text, _)| (sort_key(text, locale.as_deref()), text.clone()));
    let mut result = Vec::with_capacity(ordered.len());
    let mut prior = None;
    for (term, (_, labels)) in ordered {
        let formatted = labels.join(", ");
        if kind == Kind::Index {
            let letter = heading_letter(&term, locale.as_deref());
            if prior != letter {
                if let Some(ref heading) = letter {
                    result.push((heading.clone(), false));
                }
                prior = letter;
            }
            result.push((format!("{term}, {formatted}"), true));
        } else {
            result.push((format!("{term}\t{formatted}"), false));
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const BIB: &str = "BIBLIOGRAPHY";
    const CREDIT: &str = "Observations from the Estuary";

    fn add_object(session: &mut Session, block: usize, at: usize, object: InlineObject) {
        session.doc.para_mut(StoryRef::Body, &Path::top(block)).unwrap().insert_object(at, object, &CharProps::default()).unwrap();
    }

    fn wrap_field(session: &mut Session, begin: (usize, usize), end: (usize, usize), instr: &str) {
        assert!(begin <= end);
        // Insert right to left so byte positions still refer to the imported text.
        add_object(session, end.0, end.1, InlineObject::FieldEnd);
        let open = InlineObject::FieldStart { instr: instr.to_owned(), locked: false, dirty: false };
        add_object(session, begin.0, begin.1, open);
    }

    fn import_field(lines: &[&str], instruction: &str, old_end: usize) -> Session {
        let mut session = Session::new(Document::from_text(&lines.join("\n")));
        // The final line is outside the field, so it also detects an over-wide replacement.
        wrap_field(&mut session, (0, 0), (lines.len() - 2, old_end), instruction);
        session
    }

    fn current_paragraphs(session: &Session) -> impl Iterator<Item = &Paragraph> {
        session.doc.body.iter().filter_map(|block| block.as_para())
    }

    fn current_text(session: &Session) -> Vec<String> {
        current_paragraphs(session).map(Paragraph::plain_text).collect()
    }

    fn supply_citation(session: &mut Session) {
        session.doc.sources.push(skaf_docs_model::Source {
            tag: "estuary2007".into(),
            kind: "book".into(),
            title: CREDIT.into(),
            year: "2007".into(),
            ..Default::default()
        });
    }

    #[test]
    fn a_wrapped_list_ends_at_its_own_field_end() {
        let mut session = import_field(&["Former entry A", "Former entry B", "Next subject"], BIB, 14);
        wrap_field(&mut session, (0, 0), (0, 0), "PAGE");
        assert_eq!(wrapped_list(&session, 0), Some((BIB.into(), 2 * OBJ.len_utf8(), 1, 14 + OBJ.len_utf8())));
    }

    #[test]
    fn what_follows_a_wrapped_lists_end_stays() {
        let removed = "Discarded issue";
        for (lines, tail, keep_section) in [
            (vec!["Discarded heading", "Discarded entry", "Discarded issue / Appendix", "Epilogue"], Some(" / Appendix"), true),
            (vec!["Discarded heading", removed, "Epilogue"], None, false),
            (vec!["Discarded issue / Annotations", "Epilogue"], Some(" / Annotations"), false),
        ] {
            let mut session = import_field(&lines, BIB, removed.len());
            if keep_section {
                session.doc.para_mut(StoryRef::Body, &Path::top(lines.len() - 2)).unwrap().section = Some(Box::default());
            }
            session.doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().props.indent_left = Some(23.0);
            update_generated(&mut session).unwrap();
            let expected: Vec<_> = std::iter::once("").chain(tail).chain(["Epilogue"]).collect();
            assert_eq!(current_text(&session), expected);
            let first = current_paragraphs(&session).next().unwrap();
            assert_eq!(first.props.indent_left, Some(23.0));
            assert_eq!(primary_list_field(first), Some(BIB));
            if keep_section {
                assert!(current_paragraphs(&session).nth(1).unwrap().section.is_some());
            }
        }
    }

    #[test]
    fn what_comes_before_a_wrapped_lists_field_stays() {
        let mut session = import_field(&["Discard A", "Discard B", "Appendix"], BIB, 9);
        wrap_field(&mut session, (0, 0), (0, 0), "PAGE");
        add_object(&mut session, 0, 0, InlineObject::BookmarkStart { name: "Credits".into() });
        update_generated(&mut session).unwrap();
        let header = current_paragraphs(&session).next().unwrap();
        let [bookmark, page, end, bibliography] = header.objects.as_slice() else { panic!("unexpected field structure") };
        assert!(matches!(bookmark, InlineObject::BookmarkStart { name } if name == "Credits"));
        assert!(matches!(page, InlineObject::FieldStart { instr, .. } if instr == "PAGE"));
        assert!(matches!(end, InlineObject::FieldEnd));
        assert_eq!(list_instruction(bibliography), Some(BIB));
        assert_eq!(current_text(&session), ["", "Appendix"]);
    }

    #[test]
    fn a_wrapped_list_is_rebuilt_as_itself_after_another_list_field() {
        let mut session = import_field(&["Imported A", "Imported B", "Summary"], BIB, 10);
        supply_citation(&mut session);
        add_object(&mut session, 0, 0, field("INDEX".into()));
        for _ in 0..2 {
            update_generated(&mut session).unwrap();
            assert_eq!(current_text(&session).iter().filter(|text| text.contains(CREDIT)).count(), 1);
            assert_eq!(current_paragraphs(&session).filter_map(primary_list_field).collect::<Vec<_>>(), ["INDEX", BIB]);
        }
    }

    #[test]
    fn a_wrapped_index_keeps_its_leader_when_split_from_a_bibliography() {
        const INDEX: &str = "INDEX \\e \"\t\"";
        let old_entry = "Ponds\t1";
        let document = Document::from_text(&format!("{old_entry}\n\nReeds cover the shore."));
        let mut session = Session::new(document);
        wrap_field(&mut session, (0, 0), (0, old_entry.len()), INDEX);
        session.run("select.text", &json!({"text": "Reeds"})).unwrap();
        session.run("references.markEntry", &json!({})).unwrap();
        supply_citation(&mut session);
        add_object(&mut session, 0, 0, field(BIB.into()));
        add_object(&mut session, 1, 0, field(INDEX.into()));
        let old = session.doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap();
        old.props.style = Some(ENTRY_STYLE.into());
        old.props.tabs = Some(vec![TabStop::new(100.0, TabAlign::Right, TabLeader::Hyphen)]);
        session.touch();
        let (_, begin, last, end) = wrapped_list(&session, 0).unwrap();
        assert_eq!(crate::cmd::index::wrapped_entry_leader(&mut session, 0, begin, last, end), Some(TabLeader::Hyphen));
        for _ in 0..2 {
            update_generated(&mut session).unwrap();
            let paras: Vec<_> = current_paragraphs(&session).collect();
            assert_eq!(primary_list_field(paras[0]), Some(BIB));
            assert!(paras[1].plain_text().contains(CREDIT));
            for (header, leader) in [(2, TabLeader::Hyphen), (4, TabLeader::Dot)] {
                assert_eq!(primary_list_field(paras[header]), Some(INDEX));
                assert_eq!(paras[header + 1].plain_text(), "Reeds\t1");
                assert_eq!(tab_leader(paras[header + 1]), Some(leader));
            }
        }
    }
}
