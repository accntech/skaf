//! Maintain source records and resolve in-text citations in bibliography order.

use serde::Deserialize as _;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use super::generated::update_generated;
use super::render::{cite_with_style, corporate, first_surname};
use super::styles::{CiteStyle, Order, style};
use super::{CmdError, CmdResult, Document, InlineObject, Selection, Session, Source, StoryRef, Value, delete_selection, json, p, sort_key};

fn tag_root(source: &Source) -> String {
    let surname = corporate(source).or_else(|| first_surname(&source.author)).unwrap_or_default();
    let mut root: String = surname.chars().filter(|ch| ch.is_alphanumeric()).take(3).collect();
    if root.is_empty() {
        root.push_str("Src");
    }
    let mut year_end = source.year.bytes().rev().filter(u8::is_ascii_digit);
    if let Some(last) = year_end.next() {
        if let Some(previous) = year_end.next() {
            root.push(char::from(previous));
        }
        root.push(char::from(last));
    }
    root
}

fn available_tag(doc: &Document, source: &Source) -> String {
    let mut root = tag_root(source);
    if doc.sources.iter().any(|entry| entry.tag == root) {
        let occupied: HashSet<usize> = doc
            .sources
            .iter()
            .filter_map(|entry| {
                let tail = entry.tag.strip_prefix(&root)?;
                // Only the exact decimal spelling collides with an assigned tag.
                if tail.starts_with('0') || !tail.bytes().all(|byte| byte.is_ascii_digit()) {
                    return None;
                }
                tail.parse().ok()
            })
            .collect();
        // With N occupied suffixes there is a vacancy in 1..=N+1.
        let first_free = (1..=occupied.len()).find(|suffix| !occupied.contains(suffix)).unwrap_or(occupied.len() + 1);
        let _ = write!(root, "{first_free}");
    }
    root
}

pub(super) fn sources(session: &mut Session, request: &Value) -> CmdResult {
    // A request can combine operations. An import may reintroduce a tag
    // removed in the same call, regardless of JSON key ordering.
    request.get("add").map(|item| save_record(session, item)).transpose()?;
    if let Some(tag) = p::str(request, "remove") {
        let entries = &mut session.doc.sources;
        let count = entries.len();
        entries.retain(|entry| entry.tag != tag);
        if entries.len() != count {
            session.touch();
        }
    }
    p::str(request, "import").map(|file| import_sources(session, file)).transpose()?;
    Ok(serde_json::to_value(session.doc.sources.as_slice()).unwrap_or(Value::Null))
}

fn save_record(session: &mut Session, record: &Value) -> Result<String, CmdError> {
    let mut edited = Source::deserialize(record).map_err(|error| CmdError::Params(error.to_string()))?;
    if edited.tag.is_empty() {
        edited.tag = available_tag(&session.doc, &edited);
    }
    let key = edited.tag.clone();
    if let Some(source) = session.doc.sources.iter_mut().find(|source| source.tag == key) {
        *source = edited;
        update_citations(session)?;
    } else {
        session.doc.sources.push(edited);
    }
    session.touch();
    Ok(key)
}

#[cfg(target_arch = "wasm32")]
fn import_sources(_: &mut Session, _: &str) -> Result<(), CmdError> {
    Err(CmdError::Failed("Upload a file in the browser to read its contents.".into()))
}

#[cfg(not(target_arch = "wasm32"))]
fn untagged_author(source: &Source) -> &str {
    corporate(source).or_else(|| (!source.author.is_empty()).then_some(source.author.as_str())).unwrap_or(&source.editor)
}

#[cfg(not(target_arch = "wasm32"))]
fn import_sources(session: &mut Session, path: &str) -> Result<(), CmdError> {
    let data = crate::io::read_file_capped(path, 32 << 20, "sources file").map_err(CmdError::Failed)?;
    let incoming = skaf_docs_docx::read_sources(&data).map_err(|error| CmdError::Failed(error.to_string()))?;
    let records = &mut session.doc.sources;
    let start = records.len();
    let room = skaf_docs_docx::MAX_SOURCES.saturating_sub(start);
    if room == 0 {
        return Ok(());
    }
    let mut used: HashSet<String> = records.iter().map(|source| source.tag.clone()).collect();
    let mut by_title: HashMap<String, HashSet<String>> = HashMap::new();
    for source in records.iter() {
        by_title.entry(source.title.clone()).or_default().insert(untagged_author(source).to_owned());
    }
    let mut counters: HashMap<String, usize> = HashMap::new();
    for mut source in incoming.sources {
        if records.len() - start >= room {
            break;
        }
        if source.tag.is_empty() {
            if by_title.get(&source.title).is_some_and(|authors| authors.contains(untagged_author(&source))) {
                continue;
            }
            let stem = tag_root(&source);
            let counter = counters.entry(stem.clone()).or_default();
            let mut candidate = stem.clone();
            loop {
                if *counter != 0 {
                    candidate.truncate(stem.len());
                    let _ = write!(candidate, "{counter}");
                }
                *counter += 1;
                if !used.contains(&candidate) {
                    source.tag = candidate;
                    break;
                }
            }
        }
        if used.insert(source.tag.clone()) {
            by_title.entry(source.title.clone()).or_default().insert(untagged_author(&source).to_owned());
            records.push(source);
        }
    }
    if records.len() != start {
        session.touch();
    }
    Ok(())
}

pub(super) fn citation(session: &mut Session, request: &Value) -> CmdResult {
    let saved = request.get("source").map(|value| save_record(session, value)).transpose()?;
    let tag = p::str(request, "tag").or(saved.as_deref()).ok_or_else(|| CmdError::Params("Provide either `tag` or `source`.".into()))?;
    let doc = &session.doc;
    let source =
        doc.sources.iter().find(|item| item.tag == tag).ok_or_else(|| CmdError::Params(format!("The citation source `{tag}` was not found.")))?;
    let format = style(&session.bib_style);
    let number = if format.numbered() {
        let order = bib_order(doc, format, crate::cmd::default_lang(session));
        order.iter().position(|&index| doc.sources[index].tag == tag).unwrap_or(order.len()) + 1
    } else {
        0
    };
    let pages = p::str(request, "pages").unwrap_or_default();
    let mut instr = format!("CITATION {tag}");
    if !pages.is_empty() {
        instr.push_str(r" \p ");
        instr.push_str(pages);
    }
    let field = InlineObject::Field {
        instr,
        result: cite_with_style(source, format, number, pages),
        code: false,
        dirty: false,
        locked: false,
        form: String::new(),
    };
    let props = session.typing_props();
    let position = delete_selection(session)?;
    session.sel = Selection::caret(session.doc.insert_object(&position, field, &props)?);
    if format.numbered() {
        refresh_citations(session)?;
    }
    Ok(json!({"tag": tag}))
}

fn citation_instruction(instruction: &str) -> Option<(&str, &str)> {
    let mut words = instruction.split_whitespace();
    if words.next()? != "CITATION" {
        return None;
    }
    let tag = words.next()?;
    let pages = instruction.split(r"\p").nth(1).map_or("", str::trim);
    Some((tag, pages))
}

fn citation_tags(doc: &Document) -> (HashSet<&str>, Vec<&str>) {
    let mut unique = HashSet::new();
    let mut ordered = Vec::new();
    for path in doc.para_paths(StoryRef::Body) {
        let Some(para) = doc.para(StoryRef::Body, &path) else { continue };
        for object in &para.objects {
            let InlineObject::Field { instr, .. } = object else { continue };
            if let Some((tag, _)) = citation_instruction(instr)
                && unique.insert(tag)
            {
                ordered.push(tag);
            }
        }
    }
    (unique, ordered)
}

fn sort_author(source: &Source) -> String {
    if let Some(company) = corporate(source) {
        company.to_lowercase()
    } else if let Some(surname) = first_surname(&source.author) {
        surname.to_lowercase()
    } else {
        source.title.to_lowercase()
    }
}

pub(super) fn bib_order(doc: &Document, format: &CiteStyle, locale: Option<String>) -> Vec<usize> {
    let (used, encounter_order) = citation_tags(doc);
    if format.order == Order::Cited && !used.is_empty() {
        let mut first_record = HashMap::new();
        for (index, source) in doc.sources.iter().enumerate() {
            first_record.entry(source.tag.as_str()).or_insert(index);
        }
        return encounter_order.into_iter().filter_map(|key| first_record.get(key).copied()).collect();
    }
    let mut visible: Vec<usize> = doc
        .sources
        .iter()
        .enumerate()
        .filter_map(|(index, source)| (used.is_empty() || used.contains(source.tag.as_str())).then_some(index))
        .collect();
    let language = locale.as_deref();
    match format.order {
        Order::Author => visible.sort_by_cached_key(|&index| sort_key(&sort_author(&doc.sources[index]), language)),
        Order::Title => visible.sort_by_cached_key(|&index| sort_key(&doc.sources[index].title, language)),
        Order::Cited => (),
    }
    visible
}

pub fn update_citations(session: &mut Session) -> Result<(), CmdError> {
    refresh_citations(session).and_then(|()| update_generated(session))
}

fn refresh_citations(session: &mut Session) -> Result<(), CmdError> {
    let format = style(&session.bib_style);
    let mut bibliography = HashMap::new();
    for (index, source) in session.doc.sources.iter().enumerate() {
        bibliography.entry(source.tag.clone()).or_insert((index, None));
    }
    let mut default_number = 0;
    if format.numbered() {
        let order = bib_order(&session.doc, format, crate::cmd::default_lang(session));
        default_number = order.len() + 1;
        for (number, index) in order.into_iter().enumerate() {
            let source = &session.doc.sources[index];
            if let Some((_, rank)) = bibliography.get_mut(&source.tag) {
                rank.get_or_insert(number + 1);
            }
        }
    }
    let mut updates = Vec::new();
    for path in session.doc.para_paths(StoryRef::Body) {
        let Some(para) = session.doc.para(StoryRef::Body, &path) else { continue };
        updates.extend(para.objects.iter().enumerate().filter_map(|(slot, object)| {
            let InlineObject::Field { instr, .. } = object else { return None };
            let (tag, pages) = citation_instruction(instr)?;
            let &(index, rank) = bibliography.get(tag)?;
            Some((slot, cite_with_style(&session.doc.sources[index], format, rank.unwrap_or(default_number), pages)))
        }));
        if !updates.is_empty() {
            let para = session.doc.para_mut(StoryRef::Body, &path)?;
            for (slot, formatted) in updates.drain(..) {
                if let InlineObject::Field { result, .. } = &mut para.objects[slot] {
                    *result = formatted;
                }
            }
            para.touch();
        }
    }
    Ok(())
}
