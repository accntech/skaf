//! A Markdown editing visit has a single undo entry. The model is updated on
//! demand for saving, printing or changing views. Preserve authored whitespace
//! and comments whenever the current model still represents that source.
use crate::{CmdError, CmdResult, CommandSpec, Session, doc_state::Selection, p};
use serde_json::{Value, json};
use document::{Document, Pos, StoryRef};
use std::{cell::RefCell, sync::Arc};

const TEXT: &str = "view.markdownSourceText";
const LABEL: &str = "Markdown Source";
pub const MAX_SOURCE_BYTES: usize = 2 << 20;
const TOGGLE: &str = "view.markdownSource";
const SIZE_ERROR: &str = "Limit Markdown Source input to 2 MB of text.";
const CLOSED: &str = "only in Markdown Source";

#[derive(Clone)]
struct Version {
    source: Arc<str>,
    lines: Arc<[usize]>,
}

#[derive(Clone)]
struct Initial {
    document: Document,
    version: Version,
}

#[derive(Clone)]
enum SourceSync {
    Initial(Version),
    Applied { version: Version, checkpoint: u64 },
}

impl SourceSync {
    fn version(&self) -> &Version {
        match self {
            Self::Initial(version) | Self::Applied { version, .. } => version,
        }
    }

    fn checkpoint(&self) -> Option<u64> {
        match self {
            Self::Initial(_) => None,
            Self::Applied { checkpoint, .. } => Some(*checkpoint),
        }
    }
}

#[derive(Clone)]
pub struct MdSource {
    pub text: String,
    pub caret: usize,
    pub reset_undo: bool,
    pub applied_at_ms: f64,
    pub loses_content: bool,
    pub place_caret: bool,
    original: Arc<Initial>,
    synchronized: SourceSync,
}

#[derive(Default, Clone)]
pub struct FileText {
    disk: Option<Arc<str>>,
    draft: Option<Arc<str>>,
    // Both successful and unsuccessful matches are scoped to a revision.
    verified: RefCell<Option<(u64, Option<Version>)>>,
}

impl FileText {
    pub fn is_empty(&self) -> bool {
        self.candidates().next().is_none()
    }

    fn candidates(&self) -> impl Iterator<Item = &Arc<str>> {
        self.draft.iter().chain(&self.disk)
    }
    pub fn from_bytes(input: &[u8]) -> Self {
        if !(1..=MAX_SOURCE_BYTES).contains(&input.len()) {
            return Self::default();
        }
        Self { disk: std::str::from_utf8(input).ok().map(Arc::from), ..Default::default() }
    }
    pub fn saved(input: Option<String>) -> Self {
        Self::snapshot(input.map(Arc::from))
    }
    pub(super) fn snapshot(disk: Option<Arc<str>>) -> Self {
        Self { disk, ..Default::default() }
    }

    fn matching(&self, session: &Session) -> Result<Option<Version>, CmdError> {
        let rev = session.rev();
        if let Some((key, candidate)) = &*self.verified.borrow()
            && *key == rev
        {
            return Ok(candidate.clone());
        }
        let mut matched = None;
        for raw in self.candidates() {
            let (candidate, lines) = read(&session.doc, raw)?;
            if candidate.same_content(&session.doc) {
                matched = Some(Version { source: Arc::clone(raw), lines });
                break;
            }
        }
        self.verified.replace(Some((rev, matched.clone())));
        Ok(matched)
    }
}

pub fn is_markdown_file(path: &std::path::Path) -> bool {
    path.extension().and_then(|suffix| suffix.to_str()).is_some_and(|s| ["md", "markdown"].iter().any(|ext| ext.eq_ignore_ascii_case(s)))
}

pub(crate) fn text_to_save(s: &Session, path: &std::path::Path, markup: bool) -> Result<Option<Arc<str>>, CmdError> {
    if !is_markdown_file(path) || markup {
        return Ok(None);
    }
    Ok(s.md_file.matching(s)?.map(|version| version.source))
}

fn read(current: &Document, raw: &str) -> Result<(Document, Arc<[usize]>), CmdError> {
    let (mut parsed, positions) = formats::markdown::import_on_with_lines(raw, &current.last_section)
        .map_err(|err| CmdError::Failed(format!("the Markdown cannot be read: {err}")))?;
    parsed.settings.clone_from(&current.settings);
    parsed.core.clone_from(&current.core);
    let language = &current.styles.default_chr.lang;
    if &parsed.styles.default_chr.lang != language {
        Arc::make_mut(&mut parsed.styles).default_chr.lang.clone_from(language);
    }
    parsed.ensure_nonempty();
    Ok((parsed, positions.into()))
}

impl MdSource {
    pub fn is_pending(&self) -> bool {
        self.synchronized.version().source.as_ref() != self.text
    }

    fn begin(s: &Session) -> Result<Self, CmdError> {
        let (snapshot, loss) = if let Some(known) = s.md_file.matching(s)? {
            (known, false)
        } else {
            let raw = formats::markdown::export(&s.doc)
                .map_err(|err| CmdError::Failed(format!("the document cannot be written as Markdown: {err}")))?;
            if raw.len() > MAX_SOURCE_BYTES {
                return Err(CmdError::Failed(SIZE_ERROR.into()));
            }
            let (back, lines) = read(&s.doc, &raw)?;
            (Version { source: raw.into(), lines }, !back.same_content(&s.doc))
        };
        let focus = &s.sel.drag.end;
        let index = match focus.story {
            StoryRef::Body => focus.path.0.first().copied().unwrap_or_default() as usize,
            _ => 0,
        };
        let text = snapshot.source.to_string();
        let line = snapshot.lines.get(index).copied().unwrap_or_default();
        let caret = line.checked_sub(1).map_or(0, |n| text.match_indices('\n').nth(n).map_or(text.len(), |(i, _)| i + 1));
        let original = Arc::new(Initial { document: s.doc.clone(), version: snapshot.clone() });
        Ok(Self {
            original,
            synchronized: SourceSync::Initial(snapshot),
            text,
            caret,
            loses_content: loss,
            reset_undo: true,
            place_caret: true,
            applied_at_ms: 0.,
        })
    }

    fn selection(&self, model: &Document) -> Selection {
        let at = self.text.floor_char_boundary(self.caret);
        let line = self.text[..at].matches('\n').count();
        let index = self.synchronized.version().lines.partition_point(|&n| n <= line).saturating_sub(1).min(model.body.len().saturating_sub(1));
        let story = StoryRef::Body;
        let pos = model.first_paragraph_from(story, index as u32).map_or_else(|| model.start_of(story), |p| Pos::new(story, p, 0));
        Selection::caret(pos)
    }

    fn stage(&self, model: &Document) -> Result<(Document, Version), CmdError> {
        if self.text.len() > MAX_SOURCE_BYTES {
            return Err(CmdError::Failed(SIZE_ERROR.into()));
        }
        // Returning to the exact entry buffer also restores non-Markdown objects.
        if self.text == *self.original.version.source {
            return Ok((self.original.document.clone(), self.original.version.clone()));
        }
        let (replacement, lines) = read(model, &self.text)?;
        Ok((replacement, Version { source: Arc::from(self.text.as_str()), lines }))
    }
}

#[derive(PartialEq, Eq)]
enum SyncIntent {
    KeepOpen,
    Close,
}

// Parse while the view is still live. An unsuccessful parse cannot consume
// the draft, create an undo step, or authorize saving an older revision.
fn sync(s: &mut Session, intent: SyncIntent) -> Result<(), CmdError> {
    let Some(editor) = &s.md_source else { return Ok(()) };
    let prior = editor.synchronized.checkpoint();
    let change = editor.is_pending().then(|| editor.stage(&s.doc)).transpose()?;
    if intent == SyncIntent::Close && prior.is_some_and(|mark| mark < s.undo_mark()) {
        s.drop_last_undo_step();
    }
    if let Some((document, version)) = change {
        let checkpoint = prior.unwrap_or_else(|| {
            if intent == SyncIntent::KeepOpen {
                s.checkpoint(LABEL);
            }
            s.undo_mark()
        });
        s.doc = document;
        s.math = None;
        s.note_body_replaced();
        s.touch();
        s.clamp_selection();
        s.md_file.draft = Some(version.source.clone());
        s.md_file.verified.replace(Some((s.rev(), Some(version.clone()))));
        if let Some(editor) = s.md_source.as_mut() {
            editor.synchronized = SourceSync::Applied { version, checkpoint };
        }
    }
    if intent == SyncIntent::Close
        && let Some(view) = s.md_source.take()
        && matches!(view.synchronized, SourceSync::Applied { .. })
    {
        s.sel = view.selection(&s.doc);
    }
    Ok(())
}

pub fn apply(s: &mut Session) {
    if let Err(err) = sync(s, SyncIntent::KeepOpen) {
        s.status = err.to_string();
    }
}

fn available(s: &Session) -> Option<&'static str> {
    match () {
        _ if s.md_source.is_some() => None,
        _ if !s.path.as_deref().is_some_and(is_markdown_file) => Some("Use this command with Markdown (.md) documents."),
        _ if s.view.read_mode => Some("not in Read Mode"),
        _ if s.doc.settings.track_changes || !s.doc.revisions.is_empty() => Some("Unavailable while the document contains tracked changes."),
        _ if s.doc.settings.protection.is_some() => Some("Close document protection before using Markdown Source."),
        _ => None,
    }
}

fn toggle(s: &mut Session, params: &Value) -> CmdResult {
    let active = s.md_source.is_some();
    let next = p::bool(params, "value").unwrap_or(!active);
    if active != next {
        if active {
            sync(s, SyncIntent::Close)?;
        } else {
            s.md_source = Some(MdSource::begin(s)?);
        }
    }
    Ok(json!({"value":next}))
}

fn edit(s: &mut Session, params: &Value) -> CmdResult {
    let input = p::str(params, "text");
    if input.is_some_and(|src| src.len() > MAX_SOURCE_BYTES) {
        return Err(CmdError::Params(SIZE_ERROR.into()));
    }
    let offset = match &params["caret"] {
        Value::Null => None,
        v => Some(v.as_u64().ok_or_else(|| CmdError::Params("Give a non-negative integer for `caret`.".into()))?),
    };
    let editor = s.md_source.as_mut().ok_or_else(|| CmdError::Disabled(CLOSED.into()))?;
    if let Some(raw) = input
        && editor.text != raw
    {
        editor.text.clear();
        editor.text.push_str(raw);
        s.dirty = true;
        editor.place_caret = true;
    }
    if let Some(offset) = offset {
        editor.caret = usize::try_from(offset).unwrap_or(usize::MAX);
        editor.place_caret = true;
    }
    editor.caret = editor.text.floor_char_boundary(editor.caret);
    let mut result = json!({"losesContent":editor.loses_content,"caret":editor.caret});
    if input.is_none() {
        result["text"] = Value::String(editor.text.clone());
    }
    Ok(result)
}

pub fn specs() -> Vec<CommandSpec> {
    let group = "View › Views";
    let source = CommandSpec::new(TOGGLE, LABEL, group, toggle).when(available).params(r#"{"value"?: bool}"#);
    let buffer = CommandSpec::new(TEXT, "Markdown Source Text", group, edit)
        .when(|s| s.md_source.is_none().then_some(CLOSED))
        .params(r#"{"text"?: string (maximum 2 MiB), "caret"?: integer (UTF-8 byte offset)}"#);
    vec![source, buffer]
}

enum Action {
    Allow,
    Flush,
    Disable,
    Exit,
}
fn action(s: &Session, id: &str, changes: bool) -> Action {
    if s.md_source.is_none() {
        return Action::Allow;
    }
    match id {
        TOGGLE | TEXT => Action::Allow,
        "view.webLayout" | "view.printLayout" | "view.readMode" | "view.draft" | "view.outline" => Action::Exit,
        "edit.undoTo" | "edit.undo" | "edit.repeat" | "edit.redo" => Action::Disable,
        _ if changes => Action::Disable,
        _ if matches!(id.split_once('.'), Some(("view" | "caret" | "select", _))) => Action::Allow,
        _ => Action::Flush,
    }
}
const BLOCKED: &str = "Close Markdown Source before continuing.";
pub(crate) fn refusal(s: &Session, id: &str, mutates: bool) -> Option<&'static str> {
    matches!(action(s, id, mutates), Action::Disable).then_some(BLOCKED)
}
pub(crate) fn before_command(s: &mut Session, id: &str, mutates: bool) -> Result<(), CmdError> {
    match action(s, id, mutates) {
        Action::Allow => Ok(()),
        Action::Disable => Err(CmdError::Disabled(format!("{id}: {BLOCKED}"))),
        Action::Flush => sync(s, SyncIntent::KeepOpen),
        Action::Exit => s.run(TOGGLE, &json!({"value":false})).map(drop),
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::PathBuf};
    const EXAMPLE: &str = "Sky\n===\n\n<!-- editor note -->\n\nA **storm**.\n\n* a\n* b\n";

    struct Notebook {
        _folder: tempfile::TempDir,
        file: PathBuf,
        editor: Session,
    }

    impl Notebook {
        fn load(source: &str, transfer: bool) -> Self {
            let root = tempfile::tempdir().unwrap();
            let file = root.path().join("observations.MaRkDown");
            let mut request = json!({"path":file});
            if transfer {
                fs::write(&file, b"unrelated bytes").unwrap();
                request["data"] = json!(crate::cmd::insert::base64_encode(source.as_bytes()));
            } else {
                fs::write(&file, source).unwrap();
            }
            let mut editor = Session::new(Document::new());
            editor.run("file.open", &request).unwrap();
            Self { _folder: root, file, editor }
        }
        fn toggle(&mut self) {
            self.editor.run(TOGGLE, &Value::Null).unwrap();
        }
        fn amend(&mut self, text: &str) {
            self.editor.run(TEXT, &json!({"text":text})).unwrap();
        }
        fn save(&mut self) -> bool {
            let reply = self.editor.run("file.save", &json!({})).expect("save the Markdown source");
            reply.get("rewritten").and_then(Value::as_bool).unwrap_or(false)
        }
        fn contents(&self) -> String {
            fs::read_to_string(&self.file).unwrap()
        }
    }
    #[test]
    fn exact_round_trip_across_open_paths() {
        for original in [EXAMPLE.to_owned(), format!("\u{feff}{EXAMPLE}"), EXAMPLE.replace('\n', "\r\n")] {
            for handed_over in [false, true] {
                let mut book = Notebook::load(&original, handed_over);
                let depth = book.editor.undo_depth();
                let was_dirty = book.editor.dirty;
                book.toggle();
                let info = book.editor.run(TEXT, &json!({})).unwrap();
                assert_eq!(info["text"], original);
                assert_eq!(info["losesContent"], false);
                book.toggle();
                assert_eq!(book.editor.undo_depth(), depth);
                assert_eq!(book.editor.dirty, was_dirty);
                assert!(!book.save());
                assert_eq!(book.contents(), original);
            }
        }
    }

    #[test]
    fn snapshots_share_storage_and_coalesce_all_writes() {
        for join in [true, false] {
            let mut book = Notebook::load(EXAMPLE, false);
            let before = book.editor.doc.clone();
            book.toggle();
            for draft in ["### First\n", "Another\n---\n\n<!-- keep -->\n"] {
                book.amend(draft);
                assert!(!book.save());
                assert_eq!(book.contents(), draft);
                assert_eq!(book.editor.undo_depth(), 1);
                let state = book.editor.md_source.as_ref().unwrap();
                assert!(Arc::ptr_eq(&state.synchronized.version().source, book.editor.md_file.disk.as_ref().unwrap()));
            }
            book.amend("# Three\n");
            if join {
                book.editor.join_next_undo();
            }
            book.toggle();
            assert_eq!(book.editor.undo_depth(), 1);
            assert!(book.editor.doc.plain_text(StoryRef::Body).contains("Three"));
            book.editor.run("edit.undo", &json!({})).unwrap();
            assert!(before.same_content(&book.editor.doc));
        }
    }

    #[test]
    fn returning_to_entry_recovers_the_original_model() {
        let mut b = Notebook::load(EXAMPLE, false);
        let old = b.editor.doc.clone();
        b.toggle();
        b.amend("Plain\n");
        apply(&mut b.editor);
        b.amend(EXAMPLE);
        b.toggle();
        assert!(old.same_content(&b.editor.doc));
    }

    #[test]
    fn failed_conversion_does_not_discard_or_publish_the_buffer() {
        let mut b = Notebook::load(EXAMPLE, false);
        b.editor.md_file = FileText::default();
        for skip in 0..3 {
            let err = formats::with_shared_conversion_error_after(skip, "offline", || b.editor.run(TOGGLE, &json!({}))).unwrap_err();
            assert!(err.to_string().contains("offline"));
            assert!(b.editor.md_source.is_none());
        }
        b.toggle();
        let body = b.editor.doc.clone();
        b.amend("New observations\n");
        formats::with_shared_conversion_error("offline", || apply(&mut b.editor));
        assert!(b.editor.status.contains("offline"));
        for key in ["file.save", TOGGLE] {
            assert!(formats::with_shared_conversion_error("offline", || b.editor.run(key, &json!({}))).is_err());
            assert!(b.editor.md_source.as_ref().unwrap().is_pending());
            assert!(body.same_content(&b.editor.doc));
            assert_eq!(b.contents(), EXAMPLE);
        }
        b.toggle();
        assert!(!b.editor.doc.same_content(&body));
    }

    #[test]
    fn formatted_edits_invalidate_the_exact_match_until_undo() {
        let mut book = Notebook::load(EXAMPLE, false);
        let mut command = |key: &str| book.editor.run(key, &json!({"text":"note "})).unwrap();
        command("text.insert");
        command("edit.undo");
        assert!(!book.save());
        assert_eq!(book.contents(), EXAMPLE);
        for expected in [true, false] {
            book.editor.run("text.insert", &json!({"text":"note "})).unwrap();
            assert_eq!(book.save(), expected);
            assert!(!book.contents().contains("<!--"));
        }
    }

    #[test]
    fn byte_positions_and_input_limits_are_atomic() {
        let mut book = Notebook::load(EXAMPLE, false);
        book.toggle();
        let s = &mut book.editor;
        assert!(s.registry.get(TEXT).unwrap().mutates);
        for (requested, expected) in [(u64::MAX, 5), (1, 0), (3, 0), (4, 4)] {
            s.md_source.as_mut().unwrap().place_caret = false;
            let answer = s.run(TEXT, &json!({"text":"🌧!","caret":requested})).unwrap();
            assert_eq!(answer["caret"], expected);
            assert!(s.md_source.as_ref().unwrap().place_caret);
        }
        for request in [json!({"caret":-1,"text":"no"}), json!({"caret":"?"}), json!({"caret":3.5}), json!({"text":"z".repeat(MAX_SOURCE_BYTES+1)})] {
            assert!(matches!(s.run(TEXT, &request), Err(CmdError::Params(_))));
            assert_eq!(s.md_source.as_ref().unwrap().text, "🌧!");
        }
        for bad in [&[][..], &[0xff], &vec![b'z'; MAX_SOURCE_BYTES + 1]] {
            assert!(FileText::from_bytes(bad).is_empty());
        }
        assert!(!FileText::from_bytes(&vec![b'z'; MAX_SOURCE_BYTES]).is_empty());
        let mut s = Session::new(Document::from_text(&"z".repeat(MAX_SOURCE_BYTES + 1)));
        s.path = Some(book.file.clone());
        assert!(matches!(s.run(TOGGLE, &json!({})), Err(CmdError::Failed(_))));
    }

    #[test]
    fn protection_tracking_and_mode_gate_source_changes() {
        let mut s = Session::new(Document::new());
        for path in [None, Some("a.rtf".into())] {
            s.path = path;
            assert!(s.run(TOGGLE, &json!({})).is_err());
        }
        s.path = Some("a.MD".into());
        s.view.read_mode = true;
        assert!(available(&s).is_some());
        s.view.read_mode = false;
        s.doc.settings.protection = Some("readOnly".into());
        assert!(available(&s).is_some());
        s.doc.settings.protection = None;
        s.doc.settings.track_changes = true;
        assert!(available(&s).is_some());
        s.doc.settings.track_changes = false;
        s.run(TOGGLE, &json!({})).unwrap();
        for id in ["edit.undo", "edit.redo", "edit.repeat", "edit.undoTo", "text.insert"] {
            assert!(refusal(&s, id, id.starts_with("text.")).is_some());
        }
        assert!(s.run("text.insert", &json!({"text":"bad"})).is_err());
        s.run(TEXT, &json!({"text":"Weather"})).unwrap();
        s.run("view.webLayout", &json!({})).unwrap();
        assert!(s.md_source.is_none());
        assert_eq!(s.view.mode, layout::ViewMode::Web);
        assert!(s.doc.plain_text(StoryRef::Body).contains("Weather"));
    }

    #[test]
    fn the_cursor_follows_authored_lines_and_table_boundaries() {
        let mut book = Notebook::load(EXAMPLE, false);
        let s = &mut book.editor;
        let body = StoryRef::Body;
        let dest = s.doc.first_paragraph_from(body, 1).unwrap();
        s.sel = Selection::caret(Pos::new(body, dest, 0));
        book.toggle();
        let cursor = book.editor.md_source.as_ref().unwrap().caret;
        assert_eq!(cursor, EXAMPLE.find("A **").unwrap());
        let table = "| A | B |\n|---|---|\n| 1 | 2 |\n";
        book.editor.run(TEXT, &json!({"text":table,"caret":table.len()})).unwrap();
        book.toggle();
        assert_eq!(book.editor.sel.drag.end.path.0.first(), Some(&1));
        let doc = &book.editor.doc;
        assert_eq!(doc.first_paragraph_from(body, 0), doc.para_paths(body).first().cloned());
        assert!(doc.first_paragraph_from(body, 99).is_none());
    }

    #[test]
    fn tabs_isolate_unsaved_sources() {
        let mut b = Notebook::load(EXAMPLE, true);
        b.toggle();
        b.amend("Local edits");
        let s = &mut b.editor;
        let tab = s.document_id();
        s.add_opened_document(Document::new());
        assert!(s.md_source.is_none());
        assert!(s.recovery_docs().any(|d| d.id == tab && d.doc.plain_text(StoryRef::Body).contains("Local edits")));
        s.activate(tab).unwrap();
        assert_eq!(s.md_source.as_ref().unwrap().text, "Local edits");
        let reply = s.run("file.open", &json!({"path":b.file})).unwrap();
        assert_eq!(reply["alreadyOpen"], true);
        assert_eq!(s.md_source.as_ref().unwrap().text, "Local edits");
        s.set_document(Document::new());
        assert!(s.md_source.is_none());
    }
}
