//! Document fields can occupy one inline object or wrap ordinary content.
//! Selection uses the opening marker. Unlinking a range keeps its contents.
use crate::{CmdError, CmdResult, CommandSpec, Selection, Session, p};
use document::{
    Pos, StoryRef,
    para::{InlineObject, OBJ},
};
use layout::fields::{FieldCtx, field_text};
use serde_json::{Value, json};

const PARTS: &str = "Insert › Text › Quick Parts";
const WIDTH: usize = OBJ.len_utf8();

pub fn specs() -> Vec<CommandSpec> {
    let view = CommandSpec::new("view.fieldCodes", "Field Codes", "View › Show", |s, v| {
        let display = p::bool(v, "value").unwrap_or(!s.view.field_codes);
        s.view.field_codes = display;
        s.relayout();
        Ok(json!({"value":display}))
    });
    let inspect = CommandSpec::new("fields.selected", "Selected Fields", PARTS, |s, _| {
        Ok(Value::Array(selected(s).into_iter().map(|entry| entry.describe()).collect()))
    });
    vec![
        view.key("Alt+F9").params(r#"{"value"?: bool}"#).pure(),
        CommandSpec::new("fields.toggleCode", "Switch field code view", PARTS, toggle)
            .key("Shift+F9")
            .params(r#"{"at"?: Pos} Toggle one inline field or the selected fields."#),
        CommandSpec::new("fields.setCode", "Edit field instruction", PARTS, edit).params(r#"{"code": string}"#),
        CommandSpec::new("fields.unlink", "Convert field to text", PARTS, unlink).key("Mod+Shift+F9"),
        CommandSpec::new("fields.lock", "Lock selected fields", PARTS, |s, _| modify(s, Change::Lock(true))).key("Mod+F11"),
        CommandSpec::new("fields.unlock", "Unlock selected fields", PARTS, |s, _| modify(s, Change::Lock(false))).key("Mod+Shift+F11"),
        CommandSpec::new("fields.next", "Move to next field", PARTS, |s, _| navigate(s, true)).key("Alt+F1").pure(),
        CommandSpec::new("fields.previous", "Move to previous field", PARTS, |s, _| navigate(s, false)).key("Shift+F11 / Alt+Shift+F1").pure(),
        inspect.pure(),
    ]
}

#[derive(Debug, Clone, PartialEq)]
pub struct FieldAt<Code = String> {
    pub at: Pos,
    pub end: Option<Pos>,
    pub instr: Code,
    status: FieldStatus,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum FieldStatus {
    Result,
    Code,
    LockedResult,
    LockedCode,
}

impl FieldStatus {
    fn new(locked: bool, code: bool) -> Self {
        match (locked, code) {
            (false, false) => Self::Result,
            (false, true) => Self::Code,
            (true, false) => Self::LockedResult,
            (true, true) => Self::LockedCode,
        }
    }

    fn locked(self) -> bool {
        matches!(self, Self::LockedResult | Self::LockedCode)
    }

    fn code_visible(self) -> bool {
        matches!(self, Self::Code | Self::LockedCode)
    }
}

impl<Code> FieldAt<Code> {
    pub fn locked(&self) -> bool {
        self.status.locked()
    }

    pub fn code_visible(&self) -> bool {
        self.status.code_visible()
    }
}

impl<'a> FieldAt<&'a str> {
    fn inline(position: Pos, object: &'a InlineObject) -> Option<Self> {
        let InlineObject::Field { instr, locked, code, .. } = object else { return None };
        Some(Self { at: position, status: FieldStatus::new(*locked, *code), instr, end: None })
    }

    fn owned(self) -> FieldAt {
        FieldAt { at: self.at, status: self.status, instr: self.instr.into(), end: self.end }
    }
}

impl FieldAt {
    fn after(&self) -> Pos {
        let mut tail = self.end.as_ref().unwrap_or(&self.at).clone();
        tail.off = tail.off.saturating_add(WIDTH);
        tail
    }

    fn describe(self) -> Value {
        json!({"range":self.end.is_some(),"instr":self.instr,"locked":self.locked(),"code":self.code_visible(),"pos":super::pos_json(&self.at)})
    }
}

pub fn story_fields(s: &Session, story: StoryRef) -> Vec<FieldAt> {
    collect_fields(s, story, None)
}

fn collect_fields(s: &Session, story: StoryRef, selection: Option<(&Pos, &Pos)>) -> Vec<FieldAt> {
    let mut entries = Vec::new();
    let paths = selection.map_or_else(|| s.doc.para_paths(story), |(start, stop)| s.doc.paths_between(start, stop));
    for path in paths {
        let Some(paragraph) = s.doc.para(story, &path) else { continue };
        let (begin, end) = selection.map_or((0, usize::MAX), |(left, right)| {
            let begin = if path == left.path { left.off } else { 0 };
            let end = if path == right.path { right.off } else { usize::MAX };
            (begin, end)
        });
        for (offset, object) in paragraph.objects_with_offsets().take_while(|(offset, _)| *offset < end) {
            if offset >= begin && matches!(object, InlineObject::Field { .. }) {
                entries.extend(FieldAt::inline(Pos::new(story, path.clone(), offset), object).map(FieldAt::owned));
            }
        }
    }
    // A selected field may end outside the selection. Collect its matched
    // range before deciding whether the start position falls inside.
    entries.extend(
        s.doc
            .borrowed_field_ranges(story)
            .into_iter()
            .filter(|span| selection.is_none_or(|(start, stop)| *start <= span.start && span.start < *stop))
            .map(|span| FieldAt {
                instr: span.instr.into(),
                status: FieldStatus::new(span.locked, false),
                end: Some(span.markers.end),
                at: span.markers.start,
            }),
    );
    entries.sort_by(|left, right| left.at.cmp(&right.at));
    entries
}

pub fn selected(s: &Session) -> Vec<FieldAt> {
    let (start, stop) = s.sel.ordered();
    if start != stop && start.story == stop.story {
        let hits = collect_fields(s, start.story, Some((&start, &stop)));
        if !hits.is_empty() {
            return hits;
        }
    } else if start != stop {
        // The public Session type can be supplied a selection across stories.
        // Preserve the original start-story lookup for such callers.
        let mut hits = story_fields(s, start.story);
        hits.retain(|entry| start <= entry.at && entry.at < stop);
        if !hits.is_empty() {
            return hits;
        }
    }
    // Prefer the field immediately to the right. Avoid enumerating every
    // paragraph and copying every instruction on a simple caret query.
    if let Some(para) = s.doc.para_at(&start) {
        for offset in [Some(start.off), start.off.checked_sub(WIDTH)].into_iter().flatten() {
            if let Some(object) = para.object_at(offset)
                && let Some(hit) = FieldAt::inline(Pos { off: offset, ..start.clone() }, object)
            {
                return vec![hit.owned()];
            }
        }
    }
    s.doc
        .field_ranges(start.story)
        .into_iter()
        .filter(|r| r.start < start && start <= r.end)
        .max_by(|left, right| left.start.cmp(&right.start))
        .map(|span| FieldAt { at: span.markers.start, end: Some(span.markers.end), instr: span.instr, status: FieldStatus::new(span.locked, false) })
        .into_iter()
        .collect()
}

const MISSING_FIELD: &str = "Select text that contains a field.";

fn navigate(s: &mut Session, forward: bool) -> CmdResult {
    use std::cmp::Ordering;

    let cursor = (&s.sel.drag.start).min(&s.sel.drag.end);
    let include_cursor = forward && s.sel.is_collapsed();
    let cursor_key = (&cursor.path.0[..], cursor.off);
    let mut choices: [Option<Selection>; 2] = [None, None];
    let mut consider = |route: &[u32], offset: usize, close: Option<&Pos>| {
        let key = (route, offset);
        let eligible = match key.cmp(&cursor_key) {
            Ordering::Equal => include_cursor,
            Ordering::Greater => forward,
            Ordering::Less => !forward,
        };
        let slot = &mut choices[usize::from(!eligible)];
        let candidate_is_better = slot.as_ref().is_none_or(|previous| {
            let previous_key = (&previous.drag.start.path.0[..], previous.drag.start.off);
            if forward { key < previous_key } else { key > previous_key }
        });
        if !candidate_is_better {
            return;
        }
        let chosen = slot.get_or_insert_default();
        chosen.drag.start.story = cursor.story;
        chosen.drag.start.path.0.clear();
        chosen.drag.start.path.0.extend_from_slice(route);
        chosen.drag.start.off = offset;
        let end = close.unwrap_or(&chosen.drag.start);
        chosen.drag.end.story = end.story;
        chosen.drag.end.path.0.clear();
        chosen.drag.end.path.0.extend_from_slice(&end.path.0);
        chosen.drag.end.off = end.off.saturating_add(WIDTH);
    };

    // Keep two candidate selections and reuse their path buffers. Navigation
    // does not need the instruction strings or a sorted list of inline fields.
    s.doc.visit_paragraphs(cursor.story, |route, paragraph| {
        for (offset, object) in paragraph.objects_with_offsets() {
            if matches!(object, InlineObject::Field { .. }) {
                consider(route, offset, None);
            }
        }
    });
    for range in s.doc.field_ranges(cursor.story) {
        consider(&range.start.path.0, range.start.off, Some(&range.end));
    }
    let [adjacent, wrap] = choices;
    s.sel = adjacent.or(wrap).ok_or_else(|| CmdError::Failed("Insert a field first. This document has none.".into()))?;
    super::sel_result(s)
}

enum Change<'a> {
    Instruction(&'a str),
    Lock(bool),
    Toggle,
    Result,
}

fn modify(s: &mut Session, change: Change<'_>) -> CmdResult {
    let fields = selected(s);
    apply_change(s, change, fields)
}

fn apply_change(s: &mut Session, change: Change<'_>, fields: Vec<FieldAt>) -> CmdResult {
    let mut applied = 0;
    for item in fields {
        if matches!(change, Change::Result) && !item.code_visible() {
            continue;
        }
        if matches!(change, Change::Toggle) && item.end.is_some() {
            continue;
        }
        let paragraph = s.doc.para_mut(item.at.story, &item.at.path)?;
        let object = paragraph.object_at_mut(item.at.off).ok_or_else(|| CmdError::Failed(MISSING_FIELD.into()))?;
        match (&change, object) {
            (Change::Instruction(text), InlineObject::Field { instr, .. } | InlineObject::FieldStart { instr, .. }) => (*text).clone_into(instr),
            (Change::Lock(state), InlineObject::Field { locked, .. } | InlineObject::FieldStart { locked, .. }) => *locked = *state,
            (Change::Toggle, InlineObject::Field { code, .. }) => *code = !*code,
            (Change::Result, InlineObject::Field { code, .. }) => *code = false,
            _ => continue,
        }
        paragraph.touch();
        applied += 1;
        if matches!(change, Change::Instruction(_)) {
            break;
        }
    }
    if matches!(change, Change::Result) {
        return Ok(Value::Null);
    }
    if applied == 0 {
        return Err(CmdError::Failed(MISSING_FIELD.into()));
    }
    match change {
        Change::Instruction(code) => {
            super::references::update_fields(s)?;
            Ok(json!({"instr":code}))
        }
        Change::Lock(state) => Ok(json!({"locked":state,"fields":applied})),
        _ => Ok(json!({"fields":applied})),
    }
}

fn toggle(s: &mut Session, args: &Value) -> CmdResult {
    let Some(raw) = args.get("at") else { return modify(s, Change::Toggle) };
    let at = super::parse_pos(raw).ok_or_else(|| CmdError::Params("Specify the field position in `at`.".into()))?;
    let item = inline_at(s, &at).ok_or_else(|| CmdError::Failed(MISSING_FIELD.into()))?;
    super::controls::check_edit(s, &item.at, &item.after())?;
    apply_change(s, Change::Toggle, vec![item])
}

pub(super) fn inline_at(s: &Session, at: &Pos) -> Option<FieldAt> {
    FieldAt::inline(at.clone(), s.doc.para_at(at)?.object_at(at.off)?).map(FieldAt::owned)
}

pub(super) fn show_result_at(s: &mut Session, at: &Pos) -> Result<(), CmdError> {
    let fields = inline_at(s, at).into_iter().collect();
    apply_change(s, Change::Result, fields).map(drop)
}

pub fn show_results(s: &mut Session) -> Result<(), CmdError> {
    modify(s, Change::Result).map(drop)
}

fn edit(s: &mut Session, args: &Value) -> CmdResult {
    let text = p::req_str(args, "code")?.trim();
    if !(1..=4096).contains(&text.len()) || text.contains(OBJ) {
        return Err(CmdError::Params("Enter 1 to 4096 UTF-8 bytes in `code` without embedded object markers (U+FFFC).".into()));
    }
    modify(s, Change::Instruction(text))
}

fn unlink(s: &mut Session, _: &Value) -> CmdResult {
    let fields = selected(s);
    let count = fields.len();
    if count == 0 {
        return Err(CmdError::Failed(MISSING_FIELD.into()));
    }
    for field in &fields {
        super::controls::check_edit(s, &field.at, &field.after())?;
    }
    // Only inline fields need page-dependent evaluation. Snapshot pagination
    // once, before removing any markers or changing line lengths.
    let layout = fields.iter().any(|field| field.end.is_none()).then(|| s.layout());
    let mut totals = std::collections::HashMap::new();
    let mut context = FieldCtx::default();
    if let Some(pages) = &layout {
        for page in &pages.pages {
            *totals.entry(page.section).or_insert(0u32) += 1
        }
        let (name, path) = s.resolved_filenames();
        context.pages = u32::try_from(pages.pages.len()).unwrap_or(u32::MAX);
        context.filename = name.into();
        context.filepath = path.into();
        context.title = s.doc.core.title.as_str().into();
        context.author = s.doc.core.creator.as_str().into();
    }
    let sections = layout.as_ref().map(|_| s.doc.sections()).unwrap_or_default();
    let mut changes = std::collections::BTreeMap::new();
    for field in fields {
        let pos = field.at;
        let replacement = if let Some(close) = field.end {
            changes.entry(close).or_insert_with(String::new);
            String::new()
        } else if let Some(pages) = &layout
            && let Some(InlineObject::Field { result, .. }) = s.doc.para_at(&pos).and_then(|para| para.object_at(pos.off))
        {
            let page = pages.caret(&pos).and_then(|caret| pages.pages.get(caret.page));
            context.page = page.map_or(1, |p| p.number);
            context.section = page.map_or(1, |p| p.section as u32 + 1);
            context.section_pages = page.and_then(|p| totals.get(&p.section)).copied().unwrap_or(context.pages);
            context.page_format = page.and_then(|p| sections.get(p.section)).map(|(_, props)| props.page_num_format).unwrap_or_default();
            field_text(&field.instr, result, &context).0
        } else {
            String::new()
        };
        changes.entry(pos).or_insert(replacement);
    }
    for (position, value) in changes.into_iter().rev() {
        let paragraph = s.doc.para_mut(position.story, &position.path)?;
        let offset = position.off;
        if paragraph.object_at(offset).is_some() {
            let style = paragraph.props_of_char(offset).clone();
            paragraph.delete(offset, offset + WIDTH)?;
            paragraph.insert_text(offset, &value, &style)?;
        }
    }
    s.clamp_selection();
    Ok(json!({"fields":count}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keymap::{Chord, registry_keymap};
    use document::{Document, Path};

    fn run(app: &mut Session, cmd: &str) -> Value {
        app.run(cmd, &json!({})).unwrap()
    }

    fn prepare(items: &[(&str, &str)]) -> Session {
        let mut app = Session::new(Document::new());
        for (instr, result) in items {
            if instr.is_empty() {
                app.run("text.insert", &json!({"text":result})).unwrap();
            } else {
                app.run("insert.field", &json!({"instr":instr,"result":result})).unwrap();
            }
        }
        app.doc.core.creator = "Kira".into();
        run(&mut app, "caret.docStart");
        app
    }
    fn pair() -> Session {
        prepare(&[("", "by "), ("AUTHOR", "?"), ("", " in "), ("TITLE", "unknown")])
    }
    fn stored(s: &Session) -> Vec<&str> {
        s.doc
            .para(StoryRef::Body, &Path::top(0))
            .unwrap()
            .objects
            .iter()
            .filter_map(|item| if let InlineObject::Field { result, .. } = item { Some(result.as_str()) } else { None })
            .collect()
    }
    fn rendered(app: &mut Session) -> String {
        let mut text = String::new();
        for item in app.layout().pages.iter().flat_map(|page| &page.items) {
            if let layout::Placed::Lines { para, .. } = item {
                text.extend(para.shown.iter().map(|(_, chunk, _)| chunk.as_str()));
            }
        }
        text
    }

    #[test]
    fn property_sources() {
        let mut app =
            prepare(&[(r#"DOCPROPERTY "Area" \* MERGEFORMAT"#, "x"), ("", " / "), ("DOCPROPERTY Title", ""), ("DOCPROPERTY LastSavedBy", "y")]);
        app.run("file.properties", &json!({"custom":{"Area":"West"}})).unwrap();
        app.doc.core.title = "Forecast".into();
        app.doc.core.last_modified_by = "Kai".into();
        run(&mut app, "references.updateFields");
        assert_eq!(stored(&app), ["West", "Forecast", "Kai"]);
    }

    #[test]
    fn hidden_assignments_keep_their_values() {
        let mut app = prepare(&[(r#"ASK Region "Region?" \d "North""#, "East"), (r#"SET Branch "Harbor""#, "Harbor"), ("", "Summary")]);
        let page = rendered(&mut app);
        assert!(!page.contains("East") && !page.contains("Harbor"));
        assert_eq!(stored(&app), ["East", "Harbor"]);
        run(&mut app, "view.fieldCodes");
        assert!(rendered(&mut app).contains(r#"{ SET Branch "Harbor" }"#));
    }

    #[test]
    fn visibility_is_session_wide_or_local() {
        let mut app = pair();
        run(&mut app, "fields.next");
        for (action, author, title) in [
            ("", false, false),
            ("view.fieldCodes", true, true),
            ("view.fieldCodes", false, false),
            ("fields.toggleCode", true, false),
            ("references.updateFields", false, false),
        ] {
            if !action.is_empty() {
                run(&mut app, action);
            }
            let page = rendered(&mut app);
            assert_eq!((page.contains("{ AUTHOR }"), page.contains("{ TITLE }")), (author, title));
        }
        assert!(rendered(&mut app).contains("Kira"));
        run(&mut app, "fields.toggleCode");
        assert!(serde_json::to_string(&app.doc).unwrap().contains(r#""code":true"#));
        assert!(app.undo());
        assert!(!rendered(&mut app).contains("{ AUTHOR }"));
    }

    #[test]
    fn key_bindings_keep_full_screen_available() {
        let app = pair();
        let bindings = registry_keymap(&app.registry, app.keymap());
        let screen = "view.fullScreen";
        let lookup = |raw: &str| bindings.holder(&Chord::parse(raw).unwrap());
        for (chord, action) in [
            ("Alt+F1", "fields.next"),
            ("Shift+F11", "fields.previous"),
            ("Alt+Shift+F1", "fields.previous"),
            ("Mod+F11", "fields.lock"),
            ("F11", screen),
        ] {
            assert_eq!(lookup(chord), Some(action));
        }
        let shortcut = if cfg!(target_os = "macos") {
            assert_eq!(lookup("Mod+Ctrl+F"), Some(screen));
            "Mod+Ctrl+F / F11"
        } else {
            "F11"
        };
        assert_eq!(app.registry.get(screen).unwrap().shortcut, shortcut);
    }

    #[test]
    fn navigation_lock_and_undo() {
        let mut app = pair();
        assert!(app.run("fields.lock", &Value::Null).is_err());
        for (action, code) in [("next", "AUTHOR"), ("next", "TITLE"), ("next", "AUTHOR"), ("previous", "TITLE"), ("previous", "AUTHOR")] {
            run(&mut app, &format!("fields.{action}"));
            assert_eq!(run(&mut app, "fields.selected")[0]["instr"], code);
        }
        app.doc.core.title = "June".into();
        app.run("fields.setCode", &json!({"code":" TITLE "})).unwrap();
        assert_eq!(selected(&app)[0].instr, "TITLE");
        assert_eq!(stored(&app)[0], "June");
        for invalid in [String::new(), OBJ.to_string(), "é".repeat(2049)] {
            let error = app.run("fields.setCode", &json!({"code":invalid})).unwrap_err();
            assert!(
                matches!(error,CmdError::Params(reason) if reason=="Enter 1 to 4096 UTF-8 bytes in `code` without embedded object markers (U+FFFC).")
            );
        }
        run(&mut app, "fields.lock");
        app.doc.core.title = "July".into();
        for (action, locked, expected) in
            [("references.updateFields", true, "June"), ("fields.unlock", false, "June"), ("references.updateFields", false, "July")]
        {
            run(&mut app, action);
            assert_eq!(selected(&app)[0].locked(), locked);
            assert_eq!(stored(&app)[0], expected);
        }
        run(&mut app, "fields.unlink");
        assert_eq!(stored(&app).len(), 1);
        assert!(app.doc.plain_text(StoryRef::Body).starts_with("by July in "));
        assert!(app.undo());
        assert_eq!(stored(&app).len(), 2);
    }

    #[test]
    fn freeze_uses_each_fields_own_section() {
        let mut app = Session::new(Document::new());
        app.run("layout.break", &json!({"kind":"nextPage"})).unwrap();
        for instr in ["SECTION", "SECTIONPAGES"] {
            app.run("insert.field", &json!({"instr":instr})).unwrap();
            app.run("text.insert", &json!({"text":"/"})).unwrap();
        }
        run(&mut app, "select.all");
        assert_eq!(run(&mut app, "fields.unlink")["fields"], 2);
        assert!(app.doc.plain_text(StoryRef::Body).contains("2/1/"));
    }

    #[test]
    fn field_selection_includes_the_open_marker_and_excludes_the_stop_marker() {
        let mut doc = Document::from_text("first\ninside\nlast");
        for (index, instr) in [(0, "AUTHOR"), (1, "REF label"), (2, "TITLE")] {
            let para = doc.para_mut(StoryRef::Body, &Path::top(index)).unwrap();
            if index == 1 {
                para.insert_object(
                    0,
                    InlineObject::FieldStart { form: String::new(), instr: instr.into(), locked: true, dirty: false },
                    &Default::default(),
                )
                .unwrap();
                para.push_object(InlineObject::FieldEnd, &Default::default());
            } else {
                para.insert_object(
                    0,
                    InlineObject::Field { instr: instr.into(), result: String::new(), form: String::new(), locked: false, dirty: false, code: false },
                    &Default::default(),
                )
                .unwrap();
            }
        }
        let mut app = Session::new(doc);
        app.sel = Selection::new(Pos::body(1, 0), Pos::body(1, WIDTH));
        let hits = selected(&app);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].instr, "REF label");
        assert!(hits[0].end.as_ref().is_some_and(|end| end.off > app.sel.drag.end.off));
        app.sel.drag.end = Pos::body(2, 0);
        assert_eq!(selected(&app).len(), 1);
    }

    #[test]
    fn range_result_survives_unlink_and_undo() {
        let mut doc = Document::from_text("retained text");
        let paragraph = doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap();
        paragraph.push_object(InlineObject::FieldEnd, &Default::default());
        paragraph
            .insert_object(
                0,
                InlineObject::FieldStart { form: String::new(), instr: "REF place".into(), locked: true, dirty: false },
                &Default::default(),
            )
            .unwrap();
        let mut app = Session::new(doc);
        run(&mut app, "fields.next");
        assert_eq!(run(&mut app, "fields.selected")[0]["range"], true);
        run(&mut app, "fields.unlink");
        assert!(app.doc.plain_text(StoryRef::Body).contains("retained text"));
        assert!(story_fields(&app, StoryRef::Body).is_empty());
        assert!(app.undo());
        assert_eq!(story_fields(&app, StoryRef::Body).len(), 1);
    }
}
