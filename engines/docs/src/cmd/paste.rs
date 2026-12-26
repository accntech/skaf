//! Paste Special inspects borrowed data. Only the selected format is decoded.
//! Session fragments are reusable only if every supplied representation agrees.
use crate::{CmdError, CmdResult, CommandSpec, Selection, Session, cmd, p};
use serde_json::{Value, json};
use skaf_docs_model::{Block, CharProps, Document, InlineObject, Paragraph, Pos, edit::Fragment, styles::StyleSheet};
use std::{borrow::Cow, sync::Arc};

mod formatting;
mod spacing;
pub use formatting::merge_formatting;
pub(super) use spacing::{block_starts_with_word, first_char, wants_space};

pub const MAX_PICTURE_BYTES: usize = 96 * 1024 * 1024;
pub const MAX_PASTE_BYTES: usize = 16 * 1024 * 1024;

const PRIVATE: (&str, &str) = ("formatted", "Formatted Text");
const RICH: (&str, &str) = ("rtf", "Rich Text Format (RTF)");
const WEB: (&str, &str) = ("html", "HTML Format");
const IMAGE: (&str, &str) = ("picture", "Picture");
const PLAIN: (&str, &str) = ("text", "Unformatted Text");
pub const FORMATS: [(&str, &str); 5] = [PRIVATE, RICH, WEB, IMAGE, PLAIN];

pub fn specs() -> Vec<CommandSpec> {
    let help = r#"{"as"?: "formatted" | "html" | "rtf" | "text" | "picture", "privateClipboard"?: bool, "picture"?: base64, "html"?: string, "rtf"?: string, "text"?: string}"#;
    let special = CommandSpec::new("edit.pasteSpecial", "Choose paste format", "Home › Clipboard › Paste", special);
    vec![special.params(help).key("Mod+Alt+V")]
}

fn normalized(text: &str) -> Cow<'_, str> {
    if text.contains("\r\n") { Cow::Owned(text.replace("\r\n", "\n")) } else { Cow::Borrowed(text) }
}
pub(crate) fn matches_session_clipboard(s: &Session, v: &Value) -> bool {
    if p::bool(v, "privateClipboard") == Some(false) {
        return false;
    }
    let Some(clip) = s.clipboard.as_ref() else {
        return false;
    };
    let html = p::str(v, "html");
    let rich = p::str(v, "rtf");
    if rich.is_some_and(|r| r != s.clipboard_rtf) {
        return false;
    }
    if let Some(markup) = html
        && markup != s.clipboard_html
    {
        let own = &s.clipboard_html;
        if own.is_empty() || !formatting::body(markup).is_some_and(|inner| inner.trim() == own.trim()) {
            return false;
        }
    }
    let styled = [rich, html].into_iter().flatten().any(|data| !data.is_empty());
    match p::str(v, "text") {
        None => styled || (rich.is_none() && html.is_none()),
        Some("") if styled => true,
        Some(raw) => normalized(raw) == clip.clipboard_text(),
    }
}

fn rtf(raw: &str) -> bool {
    raw.trim_start().starts_with("{\\rtf")
}
fn html(raw: &str) -> bool {
    raw.trim_start().starts_with('<') && (raw.contains("/>") || raw.contains("</"))
}

struct Contents<'a> {
    values: &'a Value,
    internal: bool,
    plain: Option<Cow<'a, str>>,
}
impl<'a> Contents<'a> {
    fn inspect(s: &Session, v: &'a Value) -> Self {
        let plain = match p::str(v, "text") {
            Some(text) => Some(normalized(text)),
            None => s.clipboard.as_ref().map(|item| Cow::Owned(item.plain_text())),
        };
        Self { values: v, internal: matches_session_clipboard(s, v), plain }
    }
    fn get(&self, id: &str) -> Option<&str> {
        let fallback = self.plain.as_deref();
        match id {
            "formatted" => return self.internal.then_some(""),
            "html" => p::str(self.values, id).or_else(|| fallback.filter(|text| html(text))),
            "rtf" => p::str(self.values, id).or_else(|| fallback.filter(|text| rtf(text))),
            "picture" => p::str(self.values, id),
            "text" => fallback,
            _ => None,
        }
        .filter(|raw| !raw.is_empty())
    }
    fn ids(&self) -> Vec<&'static str> {
        FORMATS.into_iter().filter_map(|(id, _)| self.get(id).map(|_| id)).collect()
    }
}
pub fn available(s: &Session, v: &Value) -> Vec<&'static str> {
    Contents::inspect(s, v).ids()
}

fn choose(s: &mut Session, v: &Value, ids: Vec<&str>) -> CmdResult {
    let labels: Vec<_> = FORMATS.into_iter().filter(|(key, _)| ids.contains(key)).map(|(id, label)| json!({"label":label,"id":id})).collect();
    s.ui_requests.retain(|item| item["open"] != "pasteSpecial");
    let mut request = json!({"formats":ids,"open":"pasteSpecial"});
    for name in ["picture", "rtf", "html", "text"] {
        if let Some(raw) = p::str(v, name) {
            request[name] = Value::String(raw.into());
        }
    }
    if let Some(owned) = p::bool(v, "privateClipboard") {
        request["privateClipboard"] = Value::Bool(owned);
    }
    s.push_ui_request(request);
    Ok(json!({"formats":labels}))
}

fn selected(name: &str) -> Result<&'static str, CmdError> {
    let id = match name.to_ascii_lowercase().as_str() {
        "plain" | "unformatted" | "text" => PLAIN,
        "image" | "png" | "picture" => IMAGE,
        "html" => WEB,
        "rtf" => RICH,
        "formatted" | "skaf-docs" | "keep" | skaf_docs_model::interop::LEGACY_PASTE_FORMAT => PRIVATE,
        other => return Err(CmdError::Params(format!("Choose formatted, rtf, html, picture or text in place of the format `{other}`."))),
    };
    Ok(id.0)
}

fn special(s: &mut Session, v: &Value) -> CmdResult {
    for key in ["text", "html", "rtf", "picture"] {
        let cap = if key == IMAGE.0 { MAX_PICTURE_BYTES } else { MAX_PASTE_BYTES };
        if p::str(v, key).is_some_and(|data| data.len() > cap) {
            return Err(CmdError::Params(format!("`{key}` is larger than {} MB", cap >> 20)));
        }
    }
    let inputs = Contents::inspect(s, v);
    let Some(name) = p::str(v, "as") else { return choose(s, v, inputs.ids()) };
    let id = selected(name)?;
    let bytes = inputs.get(id).ok_or_else(|| {
        let alternatives = inputs.ids().join(", ");
        CmdError::Failed(if alternatives.is_empty() {
            "The clipboard has no content to paste.".into()
        } else {
            format!("the clipboard has no {id} content (available: {alternatives})")
        })
    })?;
    let mut answer = match id {
        "picture" => cmd::insert::picture(s, &json!({"data":bytes}))?,
        "text" => {
            cmd::paste_text_spaced(s, &line_breaks(bytes))?;
            cmd::sel_result(s)?
        }
        _ => {
            let snippet = match id {
                "formatted" => local_copy(s)?,
                "rtf" => formatting::adopt(
                    s,
                    skaf_docs_formats::rtf::import(bytes.as_bytes()).map_err(|e| CmdError::Failed(format!("Could not read the RTF ({e}).")))?,
                ),
                _ => {
                    let plain = p::str(v, "html").and_then(|_| p::str(v, "text"));
                    let parsed = formatting::read_html(bytes, plain).map_err(|e| CmdError::Failed(format!("Could not read the HTML ({e}).")))?;
                    formatting::adopt(s, parsed)
                }
            };
            insert_spaced(s, snippet)?;
            cmd::sel_result(s)?
        }
    };
    answer["pastedAs"] = Value::String(id.into());
    Ok(answer)
}

pub fn html_fragment(input: &str) -> &str {
    if !input.starts_with("Version:") {
        return input;
    }
    let markup = input.find('<').unwrap_or(input.len());
    let header = &input[..markup];
    let offset = |key: &str| header.lines().find_map(|row| row.strip_prefix(key))?.trim().parse::<usize>().ok();
    offset("StartFragment:").zip(offset("EndFragment:")).and_then(|(a, b)| input.get(a..b)).unwrap_or(&input[markup..])
}
fn rich(v: &Value) -> Option<Document> {
    let part = |name| p::str(v, name).filter(|raw| raw.len() <= MAX_PASTE_BYTES);
    let useful = |d: &Document| {
        d.body.iter().any(|b| match b.as_ref() {
            Block::Grid(_) => true,
            Block::Text(p) => !p.text.trim().is_empty() || (!d.media.is_empty() && !p.objects.is_empty()),
        })
    };
    part("html")
        .filter(|h| !h.trim().is_empty())
        .and_then(|h| formatting::read_html(h, part("text")).ok())
        .filter(useful)
        .or_else(|| skaf_docs_formats::rtf::import(part("rtf").filter(|src| rtf(src))?.as_bytes()).ok().filter(useful))
}
pub fn rich_fragment(s: &mut Session, v: &Value) -> Option<Fragment> {
    Some(formatting::adopt(s, rich(v)?))
}

fn local_copy(s: &Session) -> Result<Fragment, CmdError> {
    let mut copy = s.clipboard.clone().ok_or(CmdError::ClipboardEmpty)?;
    s.remap_pasted_radio_forms(&mut copy)?;
    Ok(copy)
}

pub enum Pasted {
    Text(String),
    Fragment(Fragment),
}
impl Pasted {
    fn blocks(self) -> Fragment {
        match self {
            Self::Text(text) => Fragment::from_text(&text),
            Self::Fragment(contents) => contents,
        }
    }
}
fn extract(s: &mut Session, v: &Value) -> Result<(Pasted, Arc<StyleSheet>), CmdError> {
    let value = if matches_session_clipboard(s, v) {
        (Pasted::Fragment(local_copy(s)?), s.clipboard_styles.clone().unwrap_or_else(|| s.doc.styles.clone()))
    } else if let Some(imported) = rich(v) {
        let styles = imported.styles.clone();
        (Pasted::Fragment(formatting::adopt(s, imported)), styles)
    } else {
        let raw = p::str(v, "text").filter(|t| !t.is_empty()).ok_or(CmdError::ClipboardEmpty)?;
        (Pasted::Text(normalized(raw).into_owned()), s.doc.styles.clone())
    };
    s.forget_carried();
    Ok(value)
}
pub fn paste_content(s: &mut Session, v: &Value) -> Result<Pasted, CmdError> {
    extract(s, v).map(|pair| pair.0)
}
pub fn paste_fragment(s: &mut Session, v: &Value) -> Result<Fragment, CmdError> {
    paste_content(s, v).map(Pasted::blocks)
}
pub(super) fn merge_fragment(s: &mut Session, v: &Value) -> Result<Fragment, CmdError> {
    extract(s, v).map(|(source, styles)| {
        let mut blocks = source.blocks();
        formatting::merge(s, &mut blocks, &styles);
        blocks
    })
}
fn line_breaks(raw: &str) -> Cow<'_, str> {
    if !raw.contains('\n') {
        return Cow::Borrowed(raw);
    }
    let mut result = String::with_capacity(raw.len());
    let mut after_cr = false;
    for c in raw.chars() {
        if c != '\n' {
            result.push(c);
        } else if !after_cr {
            result.push('\r');
        }
        after_cr = c == '\r';
    }
    Cow::Owned(result)
}
pub fn insert_text(s: &mut Session, text: &str) -> Result<(), CmdError> {
    s.pending_move = None;
    cmd::paste_text_spaced(s, &line_breaks(text))
}

pub(crate) fn each_para(b: &mut Block, depth: usize, visit: &mut dyn FnMut(&mut Paragraph)) {
    if depth > 64 {
        return;
    }
    match b {
        Block::Text(p) => visit(p),
        Block::Grid(t) => {
            for child in t.rows.iter_mut().flat_map(|r| &mut r.cells).flat_map(|c| &mut c.blocks) {
                each_para(Arc::make_mut(child), depth + 1, visit);
            }
        }
    }
}
pub(crate) fn unlink_sections(blocks: &mut [Block]) {
    for block in blocks {
        each_para(block, 0, &mut formatting::detach);
    }
}

pub fn insert(s: &mut Session, frag: Fragment) -> Result<(), CmdError> {
    place(s, frag, true, false)
}
pub fn insert_as_is(s: &mut Session, frag: Fragment) -> Result<(), CmdError> {
    place(s, frag, false, false)
}
pub fn insert_spaced(s: &mut Session, frag: Fragment) -> Result<(), CmdError> {
    place(s, frag, true, true)
}
pub fn insert_as_is_spaced(s: &mut Session, frag: Fragment) -> Result<(), CmdError> {
    place(s, frag, false, true)
}

fn place(s: &mut Session, mut frag: Fragment, allow_cells: bool, adjust: bool) -> Result<(), CmdError> {
    if allow_cells && cmd::paste_cells::paste_cells(s, &frag)? {
        return Ok(());
    }
    let anchors = cmd::anchored_text_boxes_before_delete(s);
    s.forget_carried();
    cmd::controls::prepare_edit(s)?;
    let separate = adjust && wants_space(s, first_char(&frag));
    let mut start = cmd::delete_selection_effect(s)?.into_position();
    let revision = s.doc.settings.track_changes.then(|| {
        let change = cmd::moves::take_paste(s, &frag).unwrap_or_else(|| cmd::new_revision(s, skaf_docs_model::RevisionKind::Insert));
        for block in &mut frag.blocks {
            each_para(block, 0, &mut |p| {
                p.mark.del = None;
                p.mark.ins = None;
                for run in &mut p.runs {
                    run.props.fmt_change = None;
                    run.props.ins = Some(change);
                }
            });
        }
        change
    });
    if separate {
        cmd::paste_text_in(s, " ", revision)?;
        start.clone_from(&s.sel.drag.end);
    }
    let old = revision.and_then(|_| s.doc.para_at(&start)).map(|p| p.props.clone());
    let end = match frag.source {
        Some(origin) if origin == s.document_id() => s.doc.insert_fragment_linked(&start, &frag)?,
        _ => s.doc.insert_fragment(&start, &frag)?,
    };
    if let [Block::Text(first), _, ..] = frag.blocks.as_slice() {
        let p = s.doc.para_mut(start.story, &start.path)?;
        p.props.clone_from(&first.props);
        if let Some(prior) = old.as_ref() {
            p.props.num_change.clone_from(&prior.num_change);
            p.props.fmt_change.clone_from(&prior.fmt_change);
        }
        p.touch();
    }
    if let Some(prior) = old {
        cmd::fmt_revisions::record_para_props(s, start.story, &start.path, &prior)?;
    }
    if let Some(change) = revision
        && start.story == end.story
        && start.path.parent() == end.path.parent()
    {
        for index in start.path.last()..end.path.last() {
            let path = start.path.with_last(index);
            if let Ok(p) = s.doc.para_mut(start.story, &path) {
                p.mark.del = None;
                p.mark.ins = Some(change);
                p.touch();
            }
        }
    }
    s.sel = Selection::caret(end);
    if let Some(state) = anchors {
        cmd::repair_deleted_text_boxes(s, &state);
    }
    Ok(())
}
