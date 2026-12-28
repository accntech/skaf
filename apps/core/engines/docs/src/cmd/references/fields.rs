//! Interactive refresh works paragraph by paragraph so later fields can read
//! earlier results. Export has a smaller dependency graph and leaves the
//! document and history untouched.
use super::{CmdError, CmdResult, FieldCode, NumFormat, Session, Value, numbers, p, properties, sel_result, toc};
use crate::cmd::{
    insert,
    table_formula::{FormulaBookmarks, evaluate_field_with_bookmarks},
};
use layout::{
    DocLayout,
    fields::{field_name, field_number, format_switch},
};
use document::{CoreProps, Document, InlineObject, Paragraph, Path, Pos, StoryRef};
use std::collections::HashMap;

mod captions;
mod relative;
mod sequences;
pub use captions::{CHAPTER_SEPARATORS, caption_preview, seq_format};
pub(crate) use sequences::output_fields_with;

pub const REFERENCE_NOT_FOUND: &str = "Error! Reference source not found.";

pub(super) fn caption(editor: &mut Session, args: &Value) -> CmdResult {
    captions::insert(editor, args)
}

struct Update {
    story: StoryRef,
    path: Path,
    slot: usize,
    value: String,
}
impl Update {
    fn differs(&self, doc: &Document) -> bool {
        let field = doc.para(self.story, &self.path).and_then(|p| p.objects.get(self.slot));
        !matches!(field,Some(InlineObject::Field{result,..}) if result==&self.value)
    }
}

fn apply(doc: &mut Document, items: Vec<Update>, clean: bool) -> Result<(), CmdError> {
    let mut iter = items.into_iter().peekable();
    while let Some(mut edit) = iter.next() {
        let row = doc.para_mut(edit.story, &edit.path)?;
        loop {
            if let Some(InlineObject::Field { result, dirty, .. }) = row.objects.get_mut(edit.slot) {
                *result = edit.value;
                if clean {
                    *dirty = false;
                }
            }
            let Some(next) = iter.next_if(|item| item.story == edit.story && item.path == edit.path) else { break };
            edit = next;
        }
        row.touch();
    }
    Ok(())
}

fn renumber(doc: &mut Document) -> Result<(), CmdError> {
    let edits = sequences::numbers(doc);
    apply(doc, edits, true)?;
    let edits = sequences::styles(doc);
    apply(doc, edits, true)
}
pub fn update_seq(editor: &mut Session) -> Result<(), CmdError> {
    renumber(&mut editor.doc)
}
pub fn output_fields(source: &Document) -> Option<Document> {
    match crate::locale::reference_error() {
        Some(text) => output_fields_with(source, &text),
        None => output_fields_with(source, REFERENCE_NOT_FOUND),
    }
}

fn flag(code: &str, letter: char) -> bool {
    code.match_indices('\\').any(|(i, _)| {
        let mut suffix = code[i + 1..].chars();
        matches!(suffix.next(),Some(ch) if ch.eq_ignore_ascii_case(&letter)) && !suffix.next().is_some_and(char::is_alphanumeric)
    })
}

fn target(parsed: &FieldCode) -> &str {
    let arg = parsed.args.first().map_or("", String::as_str);
    arg.split_once('\\').map_or(arg, |(name, _)| name).trim_matches('"')
}

pub(crate) fn page_formats(editor: &Session) -> Vec<NumFormat> {
    let doc = &editor.doc;
    let mut formats = Vec::new();
    for block in &doc.body {
        if let Some(section) = block.as_para().and_then(|paragraph| paragraph.section.as_deref()) {
            formats.push(section.page_num_format);
        }
    }
    formats.push(doc.last_section.page_num_format);
    formats
}

pub(crate) fn page_at(layout: &DocLayout, styles: &[NumFormat], point: &Pos) -> Option<(usize, u32, NumFormat)> {
    let index = layout.caret(point)?.page;
    let sheet = layout.pages.get(index)?;
    let style = styles.get(sheet.section).copied().unwrap_or_default();
    Some((index, sheet.number, style))
}
pub(crate) fn page_text(value: u32, style: NumFormat) -> String {
    field_number("", style, value)
}
pub(crate) fn page_label(editor: &mut Session, point: &Pos) -> String {
    let layout = editor.page_layout();
    match page_at(&layout, &page_formats(editor), point) {
        Some((_, n, style)) => page_text(n, style),
        None => "1".to_owned(),
    }
}

fn creation_time(input: &str) -> Option<(u64, i64)> {
    if let Ok(day) = chrono::NaiveDate::parse_from_str(input, "%Y-%m-%d") {
        let secs = day.and_hms_opt(0, 0, 0)?.and_utc().timestamp();
        return Some((secs.try_into().ok()?, 0));
    }
    let parsed = chrono::DateTime::parse_from_rfc3339(input)
        .or_else(|_| {
            let expanded = input.strip_suffix(['Z', 'z']).map(|base| format!("{base}+00:00"));
            chrono::DateTime::parse_from_str(expanded.as_deref().unwrap_or(input), "%Y-%m-%dT%H:%M%:z")
        })
        .ok()?;
    let seconds = parsed.timestamp().try_into().ok()?;
    Some((seconds, crate::cmd::local_offset_secs(seconds)))
}

fn calendar(doc: &Document, line: &Paragraph, byte: usize, kind: &str, code: &str, keep: bool) -> Option<String> {
    let language = doc.styles.resolve_char(line.props.style.as_deref(), line.props_of_char(byte)).lang;
    let lang = language.as_deref();
    let pattern = properties::date_picture(code).unwrap_or_else(|| match kind {
        "TIME" => insert::default_time_picture(lang).to_owned(),
        _ => insert::default_date_picture(lang).to_owned(),
    });
    let value = match kind {
        "CREATEDATE" => match creation_time(doc.core.created.trim()) {
            Some((time, offset)) => insert::format_date_at_in(&pattern, lang, time, offset),
            None if keep => return None,
            None => insert::format_date_in(&pattern, lang),
        },
        _ => insert::format_date_in(&pattern, lang),
    };
    Some(properties::text_result(code, value))
}

pub fn refresh_date_fields(doc: &mut Document) {
    let mut changes = Vec::new();
    for story in std::iter::once(StoryRef::Body).chain(doc.parts.keys().copied().map(StoryRef::part)) {
        doc.visit_paragraphs(story, |route, row| {
            if row.objects.is_empty() {
                return;
            }
            for (slot, (byte, object)) in row.objects_with_offsets().enumerate() {
                let InlineObject::Field { instr, locked: false, .. } = object else { continue };
                let kind = field_name(instr);
                if matches!(kind.as_str(), "DATE" | "TIME")
                    && let Some(value) = calendar(doc, row, byte, &kind, instr, false)
                {
                    changes.push(Update { story, path: Path(route.to_vec()), slot, value });
                }
            }
        });
    }
    // All targets were gathered from this same document without structural edits.
    let _ = apply(doc, changes, false);
}

const SET_LIMIT: usize = 10_000;
type Variables = HashMap<String, String>;
fn assign(vars: &mut Variables, instr: &str) {
    if vars.len() >= SET_LIMIT {
        return;
    }
    let parsed = FieldCode::parse(instr);
    let Some((key, words)) = parsed.args.split_first() else { return };
    let name = key.trim();
    if name.is_empty() || name.chars().nth(40).is_some() {
        return;
    }
    let mut chars = words.iter().enumerate().flat_map(|(i, word)| (i > 0).then_some(' ').into_iter().chain(word.chars()));
    vars.insert(name.to_lowercase(), chars.by_ref().take(SET_LIMIT).collect());
}

#[derive(Default)]
struct Context {
    current: Variables,
    forward: Variables,
    bookmarks: HashMap<String, Pos>,
    pages: HashMap<String, (Option<usize>, u32, NumFormat)>,
    relative_layout: Option<std::sync::Arc<DocLayout>>,
    wording: Option<relative::Wording>,
    numbering: Option<HashMap<Path, numbers::ParaNumber>>,
    formulas: FormulaBookmarks,
    ends: Option<HashMap<String, Option<Pos>>>,
}

impl Context {
    fn prepare(&mut self, editor: &mut Session, stories: impl Iterator<Item = StoryRef>, only: Option<&Pos>) -> Vec<(StoryRef, Path)> {
        let mut work = Vec::new();
        self.wording = relative::Wording::for_locale(crate::locale::system_locale());
        let mut relative = false;
        let mut page_names = std::collections::HashSet::new();
        let mut need_marks = false;
        for story in stories {
            editor.doc.visit_paragraphs(story, |route, para| {
                let mut needed = false;
                let mut inspect = |item: &InlineObject, off: usize| {
                    let InlineObject::Field { instr, locked, .. } = item else { return };
                    let field = field_name(instr);
                    if let Some(at) = only {
                        if field == "SET" && !locked && (route, off) < (&at.path.0[..], at.off) {
                            assign(&mut self.current, instr);
                        }
                        if field != "SET" && (route, off) != (&at.path.0[..], at.off) {
                            return;
                        }
                    }
                    needed |= !*locked;
                    match field.as_str() {
                        "SET" => assign(&mut self.forward, instr),
                        "REF" if !locked => need_marks = true,
                        "PAGEREF" if !locked => {
                            relative |= flag(instr, 'p');
                            page_names.insert(target(&FieldCode::parse(instr)).to_owned());
                        }
                        _ => {}
                    }
                };
                if only.is_some() {
                    for (off, item) in para.objects_with_offsets() {
                        inspect(item, off);
                    }
                } else {
                    for item in &para.objects {
                        inspect(item, 0);
                    }
                }
                if only.is_none() && needed {
                    work.push((story, Path(route.to_vec())));
                }
            });
        }
        if need_marks || !page_names.is_empty() {
            for (name, pos) in editor.doc.bookmarks() {
                self.bookmarks.entry(name).or_insert(pos);
            }
        }
        if !page_names.is_empty() && !self.bookmarks.is_empty() {
            let styles = page_formats(editor);
            let layout = editor.page_layout();
            if relative {
                self.relative_layout = Some(layout.clone());
            }
            for name in page_names {
                let Some(mut point) = self.bookmarks.get(&name).cloned() else { continue };
                if point.off == 0 && name.starts_with("_Ref") {
                    point.off = crate::cmd::citations::leading_breaks(&editor.doc, &point);
                }
                let page = page_at(&layout, &styles, &point).map_or((None, 1, NumFormat::Decimal), |(idx, n, style)| (Some(idx), n, style));
                self.pages.insert(name, page);
            }
        }
        work
    }

    // Compare document addresses only within the body. A missing or ambiguous
    // end, an overlapping field, or an unknown locale keeps the stored label.
    fn direction(&mut self, doc: &Document, key: &str, story: StoryRef, path: &Path, byte: usize) -> Option<&'static str> {
        let words = self.wording?;
        if story != StoryRef::Body {
            return None;
        }
        let start = self.bookmarks.get(key)?;
        let ends = self.ends.get_or_insert_with(|| {
            let mut ends = HashMap::new();
            doc.visit_paragraphs(StoryRef::Body, |route, p| {
                for (off, object) in p.objects_with_offsets() {
                    if let InlineObject::BookmarkEnd { name } = object {
                        ends.entry(name.clone())
                            .and_modify(|slot| *slot = None)
                            .or_insert_with(|| Some(Pos::new(StoryRef::Body, Path(route.to_vec()), off)));
                    }
                }
            });
            ends
        });
        let end = ends.get(key)?.as_ref()?;
        if end <= start {
            return None;
        }
        let field = (path, byte);
        if field < (&start.path, start.off) {
            Some(words.below)
        } else if field > (&end.path, end.off) {
            Some(words.above)
        } else {
            None
        }
    }

    fn reference(&mut self, doc: &Document, story: StoryRef, path: &Path, byte: usize, code: &str, page: bool) -> Option<String> {
        let parsed = FieldCode::parse(code);
        let key = target(&parsed);
        if page {
            if flag(code, 'p') {
                return self.location(doc, key, story, path, byte, code);
            }
            let &(_, number, style) = self.pages.get(key)?;
            return Some(field_number(code, format_switch(code).unwrap_or(style), number));
        }
        let direction = if flag(code, 'p') { Some(self.direction(doc, key, story, path, byte)?) } else { None };
        let text = if let Some(mode) = ['w', 'r', 'n'].into_iter().find(|&letter| flag(code, letter)) {
            if flag(code, 'd') {
                return None;
            }
            let dest = &self.bookmarks.get(key)?.path;
            let counts = self.numbering.get_or_insert_with(|| numbers::para_numbers(doc));
            let mut label = numbers::ref_number(counts, dest, (story == StoryRef::Body).then_some(path), mode)?;
            if flag(code, 't') {
                // Alphabetic and Roman list levels can themselves be numbers.
                // Keep those cached until the format can be disambiguated.
                if !label.chars().any(char::is_numeric) {
                    return None;
                }
                let digits = if label.starts_with(char::is_alphabetic) {
                    let (prefix, value) = label.split_once(char::is_whitespace)?;
                    if !prefix.chars().all(char::is_alphabetic) {
                        return None;
                    }
                    value.trim_start()
                } else {
                    &label
                };
                if digits.chars().any(char::is_alphabetic) {
                    return None;
                }
                label = digits.to_owned();
            }
            if let Some(side) = direction {
                label.push(' ');
                label.push_str(side);
            }
            label
        } else if let Some(side) = direction {
            side.to_owned()
        } else {
            self.bookmarks.get(key).and_then(|at| properties::bookmark_text_at(doc, key, at)).or_else(|| {
                let id = key.to_lowercase();
                self.current.get(&id).or_else(|| self.forward.get(&id)).cloned()
            })?
        };
        Some(properties::text_result(code, text))
    }

    fn paragraph(&mut self, editor: &Session, story: StoryRef, path: &Path, core: &mut CoreProps, only: Option<usize>) -> Vec<Update> {
        let doc = &editor.doc;
        let mut changes = Vec::new();
        let Some(row) = doc.para(story, path) else { return changes };
        let mut words = None;
        let mut chars = None;
        for (slot, (byte, obj)) in row.objects_with_offsets().enumerate() {
            if only.is_some_and(|at| at != byte) {
                continue;
            }
            let InlineObject::Field { instr, result, locked: false, .. } = obj else { continue };
            let kind = field_name(instr);
            let text = |s| properties::text_result(instr, s);
            let value = match kind.as_str() {
                _ if instr.trim_start().starts_with('=') => {
                    let Some((parent, r, c)) = path.cell() else { continue };
                    let Some(table) = doc.table(story, &parent) else { continue };
                    let language = crate::cmd::default_lang(editor);
                    evaluate_field_with_bookmarks(table, Some(doc), language.as_deref(), r, c, instr, &self.formulas)
                        .unwrap_or_else(|err| format!("!{err}"))
                }
                "DATE" | "TIME" | "CREATEDATE" | "PRINTDATE" | "SAVEDATE" => {
                    let keep = !result.is_empty() && (!doc.core.created.trim().is_empty() || editor.path.is_some());
                    let Some(date) = calendar(doc, row, byte, &kind, instr, keep) else { continue };
                    date
                }
                "PAGEREF" | "REF" => {
                    let Some(value) = self.reference(doc, story, path, byte, instr, kind == "PAGEREF") else { continue };
                    value
                }
                "SET" => {
                    assign(&mut self.current, instr);
                    continue;
                }
                "AUTHOR" | "COMMENTS" | "TITLE" | "SUBJECT" | "KEYWORDS" => {
                    if let Some(new) = properties::new_property_value(instr) {
                        properties::set_summary_property(core, &kind, new);
                    }
                    text(properties::summary_property(core, &kind).to_owned())
                }
                "LASTSAVEDBY" => text(core.last_modified_by.clone()),
                "USERINITIALS" | "USERNAME" => text(
                    properties::new_property_value(instr)
                        .unwrap_or_else(|| if kind == "USERNAME" { editor.author.clone() } else { editor.user_initials() }),
                ),
                "NUMCHARS" => properties::count_text(
                    instr,
                    *chars.get_or_insert_with(|| doc.plain_text(StoryRef::Body).chars().filter(|ch| !ch.is_whitespace()).count()),
                ),
                "NUMWORDS" => properties::count_text(instr, *words.get_or_insert_with(|| doc.word_count())),
                "REVNUM" => properties::count_text(instr, core.revision as usize),
                "DOCPROPERTY" => {
                    let Some(value) = properties::doc_property_arg(instr).and_then(|name| properties::doc_property(doc, core, &name)) else {
                        continue;
                    };
                    text(value)
                }
                "FILENAME" => {
                    let (base, absolute) = editor.resolved_filenames();
                    text(if flag(instr, 'p') { absolute } else { base })
                }
                _ => continue,
            };
            changes.push(Update { story, path: path.clone(), slot, value });
        }
        changes
    }
}

pub fn update_fields(editor: &mut Session) -> Result<(), CmdError> {
    update_fields_in(editor, false)
}

pub(super) fn update_field_at(editor: &mut Session, at: &Pos) -> Result<(), CmdError> {
    let item = crate::cmd::fields::inline_at(editor, at).ok_or_else(|| CmdError::Failed("The field no longer exists.".into()))?;
    if item.locked() {
        return Err(CmdError::Failed("Unlock this field before updating it.".into()));
    }
    let mut end = at.clone();
    end.off = end.off.saturating_add(document::para::OBJ.len_utf8());
    crate::cmd::controls::check_edit(editor, at, &end)?;
    let mut props = editor.doc.core.clone();
    let changes = match field_name(&item.instr).as_str() {
        kind @ ("SEQ" | "STYLEREF") => {
            let slot = editor.doc.para_at(at).and_then(|para| para.objects_with_offsets().position(|(off, _)| off == at.off));
            let mut changes = if kind == "SEQ" { sequences::numbers(&editor.doc) } else { sequences::styles(&editor.doc) };
            changes.retain(|update| update.story == at.story && update.path == at.path && Some(update.slot) == slot);
            changes
        }
        _ => {
            let mut context = Context::default();
            context.prepare(editor, std::iter::once(at.story), Some(at));
            context.paragraph(editor, at.story, &at.path, &mut props, Some(at.off))
        }
    };
    if props != editor.doc.core {
        editor.doc.core = props;
    }
    apply(&mut editor.doc, changes, true)?;
    crate::cmd::fields::show_result_at(editor, at)
}

pub fn update_fields_in(editor: &mut Session, all: bool) -> Result<(), CmdError> {
    let active = editor.sel.drag.end.story;
    let body = all || active == StoryRef::Body;
    if body {
        update_seq(editor)?;
    }
    editor.touch();
    let mut context = Context::default();
    let parts = editor.doc.parts.keys().copied().map(StoryRef::part).filter(|_| all).collect::<Vec<_>>();
    let jobs = context.prepare(editor, std::iter::once(if all { StoryRef::Body } else { active }).chain(parts), None);
    let mut props = editor.doc.core.clone();
    for (story, path) in jobs {
        let changes = context.paragraph(editor, story, &path, &mut props, None);
        if props != editor.doc.core {
            editor.doc.core.clone_from(&props);
        }
        apply(&mut editor.doc, changes, true)?;
    }
    if body {
        crate::cmd::citations::update_citations(editor)?;
        toc::update_toc(editor)?;
    }
    Ok(())
}
