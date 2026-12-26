//! Construct a tracked document from a pair of snapshots. Both commands
//! use the same alignment, with different policies for existing deletions.
use crate::{CmdError, CmdResult, Selection, Session, p};
use serde_json::{Value, json};
use skaf_docs_model::{Block, CharProps, Document, InlineObject, Paragraph, RevisionKind, StoryRef, para::OBJ, para_block};
use std::{borrow::Cow, collections::BTreeMap, sync::Arc};

macro_rules! inputs {
    () => {r#"{"text"?: string (plain revised content), "path"?: string (revised file), "original"?: string (defaults to the open document), "showIn"?: "original|new|revised" (new and revised clear the save path), "author"?: string, "level"?: "word|character" (automatic character matching for predominantly CJK text, word fallback above 2000 characters), "formatting"?: bool, "caseChanges"?: bool, "whiteSpace"?: bool, "footnotes"?: bool (includes endnotes). These four options default to true. Tables are always compared. Optional "fields": bool tracks changes to inline field code and values when true. When false, matching inline fields retain their original code and values. "headersFooters": bool includes running stories when true and the sections have matching slots and links. "textBoxes": bool compares (true) or retains (false) text inside standalone body frames at matching paragraph and object positions. "moves": bool links unique unchanged whole body paragraphs relocated across a retained paragraph. "comments": bool tracks or ignores text edits within matching comment threads. Unmatched or linked frames, unsupported section changes, wrapped field ranges and changes to thread membership are reported in notHonoured.}"#};
}
pub(super) const COMPARE_PARAMS: &str = concat!(inputs!(), " Existing deletions are accepted on both sides before comparing.");
pub(super) const COMBINE_PARAMS: &str = concat!(inputs!(), " Existing deletion marks participate in the merge.");
const MAX_CHAR_DIFF: usize = 2_000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum FieldMode {
    Default,
    Compare,
    KeepOriginal,
}

struct CompareOptions {
    characters: bool,
    word_level_explicit: bool,
    formatting: bool,
    white_space: bool,
    case: bool,
    fields: FieldMode,
}
impl CompareOptions {
    fn parse(args: &Value) -> Self {
        let level = p::str(args, "level");
        Self {
            characters: matches!(level, Some("char" | "character")),
            word_level_explicit: level == Some("word"),
            formatting: p::bool(args, "formatting") != Some(false),
            white_space: p::bool(args, "whiteSpace") != Some(false),
            case: p::bool(args, "caseChanges") != Some(false),
            fields: match p::bool(args, "fields") {
                Some(true) => FieldMode::Compare,
                Some(false) => FieldMode::KeepOriginal,
                None => FieldMode::Default,
            },
        }
    }
    fn key(&self, text: &str) -> String {
        if self.white_space {
            return if self.case { text.to_owned() } else { text.to_lowercase() };
        }
        let mut key = String::with_capacity(text.len());
        for word in text.split_whitespace() {
            if !key.is_empty() {
                key.push(' ')
            }
            key.push_str(word);
        }
        if self.case {
            key
        } else if key.is_ascii() {
            key.make_ascii_lowercase();
            key
        } else {
            key.to_lowercase()
        }
    }
}

struct DiffCtx<'a> {
    opts: &'a CompareOptions,
    plain_revised: bool,
    changes: usize,
    char_fallbacks: &'a mut usize,
    table_fallbacks: &'a mut usize,
    field_fallback: bool,
    budget: &'a mut u64,
    author: &'a str,
    date: &'a str,
    preserve_del: Option<u32>,
    del: u32,
    ins: u32,
}

enum Action {
    Compare,
    Combine,
}
pub(super) fn combine(session: &mut Session, args: &Value) -> CmdResult {
    run(session, args, Action::Combine)
}
pub(super) fn compare(session: &mut Session, args: &Value) -> CmdResult {
    run(session, args, Action::Compare)
}

fn load(path: &str) -> Result<Document, CmdError> {
    crate::io::open_path(path.as_ref()).map_err(CmdError::Failed)
}

fn run(session: &mut Session, args: &Value, action: Action) -> CmdResult {
    let reset = match p::str(args, "showIn") {
        None | Some("original") => p::str(args, "original").is_some(),
        Some("new" | "revised") => true,
        _ => return Err(CmdError::Params("Expected original, revised or new for `showIn`".into())),
    };
    let plain = p::str(args, "text");
    let mut other = match (plain, p::str(args, "path")) {
        (Some(text), _) => Document::from_text(text),
        (_, Some(file)) => load(file)?,
        _ => return Err(CmdError::Params("Supply the revised document using `path` or `text`".into())),
    };
    let mut external = p::str(args, "original").map(load).transpose()?;
    let doc = external.as_mut().unwrap_or(&mut session.doc);
    // If a thread cannot be transferred, don't import its markers into
    // an unrelated thread with the same package-local ID.
    if args.get("comments").is_some() {
        let other_threads = std::mem::take(&mut other.comments);
        crate::cmd::review::remove_anchors(&mut other, |id| match (doc.comments.get(&id), other_threads.get(&id)) {
            (Some(local), Some(foreign)) => local.author != foreign.author || local.parent != foreign.parent,
            _ => true,
        })?;
        other.comments = other_threads;
    }
    let ins = u32::try_from(doc.revisions.len())
        .ok()
        .filter(|id| *id < u32::MAX)
        .ok_or_else(|| CmdError::Failed("No revision identifiers available".into()))?;
    let del = ins + 1;
    let author = p::str(args, "author").map(str::trim).filter(|name| !name.is_empty()).unwrap_or(&session.author).to_owned();
    let stamp = crate::cmd::now_iso();
    doc.ensure_nonempty();
    let preserve_del = match action {
        Action::Compare => {
            for input in [&mut *doc, &mut other] {
                accept_tracked_deletions(input);
            }
            None
        }
        Action::Combine => Some(del),
    };
    for kind in [RevisionKind::Insert, RevisionKind::Delete] {
        doc.revisions.push(crate::cmd::made_revision(kind, author.clone(), stamp.clone()));
    }
    let mut options = CompareOptions::parse(args);
    let track_notes = p::bool(args, "footnotes") != Some(false);
    let running = match p::bool(args, "headersFooters") {
        Some(true) => running::pair_running(doc, &mut other),
        Some(false) => Some(Vec::new()),
        None => args.get("headersFooters").is_none().then(Vec::new),
    };
    let include_running = running.as_ref().is_some_and(|pairs| !pairs.is_empty());
    let box_mode = p::bool(args, "textBoxes");
    let frames = box_mode.and_then(|_| textboxes::pairs(doc, &other));
    let paired_boxes = frames.is_some();
    let compare_boxes = paired_boxes && box_mode == Some(true);
    let comments = match p::bool(args, "comments") {
        Some(enabled) => annotations::matching(doc, &other).map(|pairs| if enabled { pairs } else { Vec::new() }),
        None => args.get("comments").is_none().then(Vec::new),
    };
    let compare_comments = comments.as_ref().is_some_and(|pairs| !pairs.is_empty());
    let fields_requested = args.get("fields").is_some();
    let unsupported_fields = fields_requested
        && (options.fields == FieldMode::Default
            || [doc as &Document, &other]
                .into_iter()
                .any(|input| has_wrapped_fields(input, track_notes, include_running, compare_boxes, compare_comments)));
    if unsupported_fields {
        options.fields = FieldMode::Default;
    }
    let mut media = std::mem::take(&mut other.media);
    let mut aliases = BTreeMap::new();
    let mut plan = prepare_notes(doc, &mut other, &mut media, &mut aliases, &options, track_notes, preserve_del);
    if let Some(pairs) = frames {
        textboxes::attach(&mut other, &pairs);
        if compare_boxes {
            plan.updates.extend(pairs);
        }
    }
    let comments_skipped = comments.is_none();
    if let Some(pairs) = comments {
        plan.updates.extend(pairs);
    }
    let running_skipped = running.is_none();
    if let Some(pairs) = running {
        plan.updates.extend(pairs);
    }
    let mut prepare = |block: &mut Block| {
        strip_block_revisions(block, preserve_del);
        remap_block_media(block, &mut |key| adopt_media_key(doc, &mut media, &mut aliases, key));
    };
    // A floating text box and its referenced story must move together.
    let mut incoming = if !paired_boxes && other.parts.values().any(|part| matches!(part.kind, skaf_docs_model::PartKind::TextBox)) {
        let mut packet = other.body_fragment();
        let attached = packet.parts.values_mut().flat_map(|part| part.blocks.iter_mut().map(Arc::make_mut));
        packet.blocks.iter_mut().chain(attached).for_each(prepare);
        doc.adopt_fragment(&packet).into_iter().map(Arc::new).collect()
    } else {
        let mut blocks = std::mem::take(&mut other.body);
        for item in &mut blocks {
            prepare(Arc::make_mut(item));
        }
        blocks
    };
    doc.adopt_lists(&other.numbering, &mut incoming);
    let mut budget = MAX_COMPARE_CELLS;
    let mut ctx = DiffCtx {
        plain_revised: plain.is_some(),
        opts: &options,
        author: &author,
        date: &stamp,
        ins,
        del,
        preserve_del,
        changes: 0,
        char_fallbacks: &mut 0,
        table_fallbacks: &mut 0,
        field_fallback: false,
        budget: &mut budget,
    };
    let snapshot = doc.body.clone();
    doc.body = diff_blocks(doc, &snapshot, &incoming, &mut ctx, 0);
    drop(snapshot);
    drop(incoming);
    let moves_skipped = match p::bool(args, "moves") {
        Some(true) => !movement::link(doc, &ctx),
        Some(false) => false,
        None => args.get("moves").is_some(),
    };
    if track_notes || include_running || compare_boxes || compare_comments {
        diff_stories(doc, &other, &mut media, &mut aliases, &plan, &mut ctx);
    }
    doc.ensure_nonempty();
    if let Some(new) = external {
        session.doc = new;
    }
    session.note_body_replaced();
    session.sel = Selection::caret(session.doc.start_of(StoryRef::Body));
    session.math = None;
    if reset {
        session.clear_versions();
        session.file_name = None;
        session.path = None;
    }
    let mut skipped = Vec::new();
    for key in ["moves", "comments", "headersFooters", "textBoxes"] {
        let deferred = match key {
            "moves" => moves_skipped,
            "headersFooters" => running_skipped,
            "textBoxes" => args.get(key).is_some() && !paired_boxes,
            _ => comments_skipped,
        };
        if deferred {
            skipped.push(key);
        }
    }
    if unsupported_fields || ctx.field_fallback {
        skipped.push("fields");
    }
    for (option, count) in [("level", *ctx.char_fallbacks), ("tables", *ctx.table_fallbacks)] {
        if count != 0 {
            log::warn!("Document comparison used fallback for {option} in {count} locations");
            skipped.push(option);
        }
    }
    Ok(json!({"author":author, "changes":ctx.changes, "characterFallback":*ctx.char_fallbacks, "notHonoured":skipped}))
}

mod deletions;
use deletions::*;

mod annotations;
mod movement;
mod running;
mod story;
mod textboxes;
use story::*;

mod notes;
#[cfg(test)]
pub(super) use notes::MAX_NOTE_ALIGN_RUN;
use notes::*;
mod grid;
use grid::*;

mod assets;
#[cfg(test)]
pub(super) use assets::remap_object_media;
use assets::*;
mod align;
use align::MAX_COMPARE_CELLS;
pub(super) use align::{Op, collapse_noise_matches, lcs_len, lcs_ops};
mod words;
#[cfg(test)]
pub(super) use words::token_borrowing_stats;
use words::*;
#[cfg(test)]
mod checks;
