//! File commands. Decoding, publishing and document inspection are separate
//! operations so a failed read never replaces the current editing session.
use crate::{CmdError, CmdResult, CommandSpec, Session, cmd, io, p};
use cmd::md_source::{self, FileText};
use document::{Document, StoryRef};
use serde_json::{Value, json};
use std::path::Path;

mod output;
mod report;
pub use output::{check_keeps_password, export_options, radio_export_warning};

pub const MAX_AUTHOR_CHARS: usize = 255;
pub const MAX_CUSTOM_NAME: usize = 255;
pub const MAX_CUSTOM_VALUE: usize = 1 << 20;
pub const FORMAT_FLAT_OPC: &str = "flatopc";
pub const FORMAT_WORD_2003: &str = "wordml2003";

pub fn normalize_author(name: &str) -> Result<String, CmdError> {
    let mut value = String::new();
    for c in name.trim().chars().filter(|c| !c.is_control()).take(MAX_AUTHOR_CHARS) {
        value.push(c);
    }
    match value.trim() {
        "" => Err(CmdError::Params("Give a nonblank `name`.".into())),
        clean => Ok(clean.into()),
    }
}

pub(crate) fn set_author(s: &mut Session, v: &Value) -> CmdResult {
    cmd::protect::check_user_name(s)?;
    let name = normalize_author(p::req_str(v, "name")?)?;
    s.author.clone_from(&name);
    let mut answer = cmd::sel_result(s)?;
    answer["name"] = Value::String(name);
    Ok(answer)
}
fn rename(s: &mut Session, v: &Value) -> CmdResult {
    let proposed = p::req_str(v, "name")?.trim();
    if proposed.is_empty()
        || proposed.ends_with('.')
        || proposed.chars().enumerate().any(|(i, c)| i >= 200 || c.is_control() || r#"/\:*?"<>|"#.contains(c))
    {
        return Err(CmdError::Params("Use a document name of 1 to 200 characters without a slash or backslash.".into()));
    }
    if let Some(original) = &s.path {
        let mut next = original.with_file_name(proposed);
        if let Some(ext) = original.extension()
            && !next.extension().is_some_and(|given| given.eq_ignore_ascii_case(ext))
        {
            next.as_mut_os_string().push(".");
            next.as_mut_os_string().push(ext);
        }
        if next != *original {
            #[cfg(not(target_arch = "wasm32"))]
            io::rename_file(original, &next).map_err(CmdError::Failed)?;
            s.path = Some(next);
            s.relayout();
        }
    } else {
        s.file_name = Some(proposed.into());
        s.relayout();
    }
    Ok(json!({"path":s.path,"name":proposed}))
}

fn create(s: &mut Session, v: &Value) -> CmdResult {
    let initial = match p::str(v, "template") {
        Some("letter") => crate::sample::letter(),
        Some("report") => crate::sample::report(),
        Some("resume") => crate::sample::resume(),
        Some("sample") => crate::sample::sample_document(),
        _ => s.normal_document(),
    };
    s.add_document(initial);
    cmd::sel_result(s)
}

struct Imported {
    doc: Document,
    markdown: FileText,
    locked: bool,
    modern_odf_encryption: bool,
}
fn load(s: &mut Session, name: &str, v: &Value) -> Result<Imported, CmdError> {
    let path = Path::new(name);
    let markdown = md_source::is_markdown_file(path);
    let odf = matches!(io::ext_of(name).as_str(), "odt" | "ott");
    let mut source = FileText::default();
    let mut modern_odf_encryption = false;
    let password = p::str(v, "password");
    let bytes = match p::str(v, "data") {
        Some(input) => Some(cmd::insert::base64_decode(input).ok_or_else(|| CmdError::Params("The base64 value could not be decoded.".into()))?),
        None if markdown || odf => Some(io::read_file(name).map_err(CmdError::Failed)?),
        None => None,
    };
    let (mut doc, locked) = match bytes {
        Some(buffer) if buffer.is_empty() => (s.normal_document(), false),
        Some(buffer) => {
            let parsed = io::open_bytes_in(name, &buffer, password, &s.region()).map_err(CmdError::Failed)?;
            if odf && parsed.1 {
                modern_odf_encryption = formats::odt::is_modern_encrypted(&buffer);
            }
            if markdown {
                source = FileText::from_bytes(&buffer);
            }
            parsed
        }
        None if io::is_empty_file(path) => (s.normal_document(), false),
        None => io::open_path_in(path, password, &s.region()).map_err(CmdError::Failed)?,
    };
    if markdown || matches!(io::ext_of(name).as_str(), "txt" | "text") {
        s.apply_normal_to_import(&mut doc);
    }
    Ok(Imported { doc, markdown: source, locked, modern_odf_encryption })
}
fn open(s: &mut Session, v: &Value) -> CmdResult {
    let Some(name) = p::str(v, "path") else { return request(s, json!({"open":"openFile"})) };
    let path = Path::new(name);
    let local = p::str(v, "data").is_none();
    let already_open = local.then(|| s.find_open(path)).flatten();
    if let Some(id) = already_open {
        s.activate(id)?;
    } else {
        let stamp = if local { io::file_stamp(path) } else { None };
        let file = load(s, name, v)?;
        if s.used_because().is_some() {
            s.add_opened_document(file.doc);
        } else {
            s.set_document(file.doc);
        }
        let zoom = s.doc.settings.zoom.or_else(|| s.view.fit.is_empty().then_some(document::Zoom::Fixed(100)));
        if let Some(settings) = zoom {
            cmd::view::restore_zoom(s, settings);
        }
        s.path = Some(path.to_owned());
        s.md_file = file.markdown;
        s.disk_stamp = stamp;
        s.modern_odf_encryption = file.modern_odf_encryption;
        if file.locked {
            s.password = p::str(v, "password").map(io::Password::new);
        }
    }
    Ok(json!({"id":s.document_id(),"path":s.path,"alreadyOpen":already_open.is_some(),
        "words":s.doc.word_count(),"paragraphs":s.doc.paragraph_count(),"encrypted":s.password.is_some()}))
}

pub(crate) fn new_from_template(s: &mut Session, v: &Value) -> CmdResult {
    let source = p::req_str(v, "path")?;
    let copy = detached_template(load(s, source, v)?.doc, source);
    if p::bool(v, "replaceBlank").unwrap_or(false) && s.used_because().is_none() {
        s.set_document(copy);
    } else {
        s.add_document(copy);
    }
    s.dirty = true;
    cmd::sel_result(s)
}

fn detached_template(mut doc: Document, path: &str) -> Document {
    doc.settings.attached_template = Some(path.into());
    doc.core.created = String::new();
    doc
}
fn close(s: &mut Session, v: &Value) -> CmdResult {
    let id = match &v["id"] {
        Value::Null => s.document_id(),
        key => key.as_u64().ok_or_else(|| CmdError::Params("Supply the `id` of an open document.".into()))?,
    };
    let doc = s.document_tabs().find(|d| d.id == id).ok_or_else(|| CmdError::Params(format!("Document {id} is not open.")))?;
    if doc.dirty && p::bool(v, "force") != Some(true) {
        return Err(CmdError::Failed("The document has unsaved edits. Save it first or set `force` to true to discard them.".into()));
    }
    s.close_document(id)?;
    Ok(json!({"active":s.document_id(),"documents":s.documents(),"closed":id}))
}
fn request(s: &mut Session, action: Value) -> CmdResult {
    s.push_ui_request(action);
    cmd::sel_result(s)
}
fn privacy(s: &mut Session, _: &Value) -> CmdResult {
    let policy = &s.doc.settings;
    Ok(json!({"removeDateTime":policy.remove_date_time,"removePersonalInfo":policy.remove_personal_info}))
}
fn privacy_change(s: &mut Session, v: &Value) -> CmdResult {
    let info = p::bool(v, "removePersonalInfo");
    let dates = p::bool(v, "removeDateTime");
    if (info, dates) == (None, None) {
        return Err(CmdError::Params("Set removePersonalInfo or removeDateTime. Use file.privacy to read these settings.".into()));
    }
    let policy = &mut s.doc.settings;
    policy.remove_date_time = dates.unwrap_or(policy.remove_date_time);
    policy.remove_personal_info = info.unwrap_or(policy.remove_personal_info);
    privacy(s, v)
}
fn replace(s: &mut Session, v: &Value) -> CmdResult {
    let raw = p::req_str(v, "text")?;
    s.doc.body = Document::from_text(raw).body;
    s.math = None;
    s.note_body_replaced();
    let start = s.doc.start_of(StoryRef::Body);
    s.sel = crate::Selection::caret(start);
    cmd::sel_result(s)
}

pub fn specs() -> Vec<CommandSpec> {
    const AGENT: &str = "Agents";
    const EXPORT: &str = "File › Export";
    const PRINT: &str = "File › Print";
    const SETTINGS: &str = "File › Options › Save";
    const SAVE: &str = r#"{"path"?: string, "password"?: string, "copy"?: bool, "ifUnchanged"?: bool, "strict"?: bool, "markup"?: bool, "format"?: "wordml2003" | "flatopc", "flattenRadioControls"?: bool, "metricFontNotices"?: bool, "modernOdfEncryption"?: bool}"#;
    let action = |key, label, place, run| CommandSpec::new(key, label, place, run).pure();
    vec![
        action("file.rename", "Rename Document", "File › Info", rename).params(r#"{"name": string} The extension is preserved."#),
        action("file.new", "Create document", "File", create)
            .params(r#"{"template"?: "blank" | "sample" | "letter" | "resume" | "report"}"#)
            .key("Mod+N"),
        action("file.open", "Open document", "File", open)
            .key("Mod+O / Mod+F12 / Mod+Alt+F2")
            .params(r#"{"path"?: string, "data"?: base64, "password"?: string}"#),
        action("file.save", "Save document", "File", output::save).params(SAVE).key("Mod+S / Shift+F12 / Alt+Shift+F2"),
        action("file.saveAs", "Save a copy", "File", output::save_as).params(SAVE).key(cmd::mac_or("F12 / Mod+Shift+S", "F12 / Alt+F2")),
        action("file.encrypt", "Set opening password", "File › Info › Protect Document", output::password)
            .params(r#"{"password": string | null} Clear with null or an empty string."#),
        action("file.exportPdf", "Save a PDF copy", EXPORT, output::pdf).params(r#"{"path"?: string, "strict"?: bool, "markup"?: bool}"#),
        action("file.exportPng", "Export Page as PNG", EXPORT, output::png)
            .params(r#"{"page"?: integer, "path"?: string, "scale"?: number, "strict"?: bool, "markup"?: bool}"#),
        action("file.strictReport", "Strict Export Report", EXPORT, output::check)
            .params(r#"{"page"?: integer, "markup"?: bool} Omit page to check a PDF."#),
        action("file.printMarkup", "Include markup when printing", PRINT, |s, v| {
            let flag = &mut s.prefs.print_markup;
            *flag = p::bool(v, "value").unwrap_or(!*flag);
            Ok(json!({"value":*flag}))
        })
        .params(r#"{"value"?: bool}"#),
        action("file.printPdf", "Print to PDF", PRINT, crate::print::print_pdf_to_file)
            .params(r#"{"path": string, "pages"?: string, "markup"?: bool, "strict"?: bool}"#),
        action("file.print", "Print document", "File", |s, _| request(s, json!({"open":"print"}))).key("Mod+P / Mod+Shift+F12 / Mod+F2 / Mod+Alt+I"),
        action("file.close", "Close document", "File", |s, _| request(s, json!({"close":true}))).key("Mod+W / Mod+F4"),
        action("file.closeDocument", "Close Document", AGENT, close).params(r#"{"force"?: bool, "id"?: integer}"#),
        CommandSpec::new("file.properties", "Edit document properties", "File › Info", report::properties).params(
            r#"{"title"?, "subject"?, "author"?, "keywords"?, "comments"?, "category"?, "custom"?: {key: text | {value, linkTarget?} | null}}"#,
        ),
        action("file.info", "Document details", "File", report::info),
        action("file.setAuthor", "User Name", "File › Options › General", set_author).params(r#"{"name": string}"#),
        CommandSpec::new("file.privacyOptions", "Privacy Options", SETTINGS, privacy_change)
            .params(r#"{"removeDateTime"?: bool, "removePersonalInfo"?: bool}"#),
        action("file.privacy", "Privacy Settings", SETTINGS, privacy),
        action("document.inspect", "Inspect Document", AGENT, report::inspect).params(r#"{"text"?: bool}"#),
        action("document.text", "Document Text", AGENT, |s, v| Ok(json!({"text":s.doc.final_text(cmd::story_param(s,v))})))
            .params(r#"{"story"?: StoryRef}"#),
        action("document.paragraph", "Paragraph Details", AGENT, report::paragraph)
            .params(r#"{"story"?: StoryRef, "path"?: array of block indexes}"#),
        action("document.selection", "Selection", AGENT, |s, _| {
            let mut selection = cmd::sel_result(s)?;
            selection["format"] = cmd::format::state(s);
            selection["text"] = json!(s.selected_text());
            Ok(selection)
        }),
        action("document.layout", "Layout Summary", AGENT, report::layout),
        CommandSpec::new("document.setText", "Replace Document Text", AGENT, replace).params(r#"{"text": string}"#),
    ]
}
