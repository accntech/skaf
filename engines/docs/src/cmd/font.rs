//! Runtime font registration and substitution reporting.
use crate::{CmdError, CmdResult, CommandSpec, Session, file_access, p};
use serde_json::{Value, json};
use skaf_docs_fonts::{self as fonts, FontDb, MAX_FONT_FILE_BYTES, UserFont, UserFontError};
use skaf_docs_layout::{self as layout, DocLayout};
use skaf_docs_model::Document;
use std::{collections::BTreeMap, path::Path};

pub fn specs() -> Vec<CommandSpec> {
    const MENU: &str = "Home › Font";
    let picker =
        CommandSpec::new("font.loadSystem", "Load Fonts Installed on This Device…", MENU, |editor, _| Ok(dialog(editor, "loadSystemFonts")));
    [
        CommandSpec::new("font.add","Add Font…",MENU,install)
            .params(r#"{"path"?:string,"name"?:string,"data"?:base64} TTF, OTF, TTC, WOFF or WOFF2. Omit the file to browse."#),
        CommandSpec::new("font.list","Added Fonts",MENU,inventory).params(r#"{"all"?:bool} Include all available families."#),
        CommandSpec::new("font.remove","Remove Added Font",MENU,uninstall).params(r#"{"family":string}"#),
        picker,
        CommandSpec::new("font.missing","Missing Fonts","Status Bar",report)
            .params(r#"{} → {"missing":[{"font":string,"shownAs":[string],"metricCompatible":bool,"download"?:{"name":string,"publisher":string,"url":string,"restricted":bool}}]}"#),
    ].map(CommandSpec::pure).into()
}

fn dialog(editor: &mut Session, action: &str) -> Value {
    editor.push_ui_request(json!({"open":action}));
    json!({"pending":true})
}

fn describe(entry: &UserFont) -> Value {
    let faces = entry.faces.iter().map(|(name, variant)| json!({"style":variant,"family":name})).collect::<Vec<_>>();
    json!({"families":entry.families(),"file":entry.file,"path":entry.path.as_ref().map(|p|p.to_string_lossy()),"faces":faces})
}

fn inventory(_: &mut Session, args: &Value) -> CmdResult {
    let db = FontDb::global();
    let folder = db.user_font_dir();
    let files = db.user_fonts().iter().map(describe).collect::<Vec<_>>();
    let mut answer = json!({"folder":folder.as_ref().map(|p|p.to_string_lossy()),"fonts":files});
    if p::bool(args, "all").unwrap_or_default() {
        answer["families"] = json!(db.families());
    }
    Ok(answer)
}

// Confined automation may change a session-only store. A persistent store
// must be authorized before any file is opened or decoded.
fn authorize(directory: Option<&Path>) -> Result<(), CmdError> {
    if let Some(folder) = directory {
        let name = folder.to_str().ok_or_else(|| CmdError::Failed("The font folder path is not valid UTF-8".into()))?;
        file_access::check_write(name).map_err(CmdError::Failed)?;
    }
    Ok(())
}

fn writable_store() -> Result<&'static FontDb, CmdError> {
    let db = FontDb::global();
    authorize(db.user_font_dir().as_deref())?;
    Ok(db)
}

fn decode(payload: &str, limit: usize) -> Result<Vec<u8>, CmdError> {
    let oversized = || CmdError::Failed(format!("The font exceeds the {limit} byte limit"));
    if payload.len() > limit.div_ceil(3).saturating_mul(4).saturating_add(3) {
        return Err(oversized());
    }
    let bytes = super::insert::base64_decode(payload).ok_or_else(|| CmdError::Params("Invalid base64 font data".into()))?;
    if bytes.len() > limit {
        return Err(oversized());
    }
    Ok(bytes)
}

fn local_font(path: &str) -> Result<Vec<u8>, CmdError> {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = path;
        Err(CmdError::Failed("Choose a local font file in the browser".into()))
    }
    #[cfg(not(target_arch = "wasm32"))]
    crate::io::read_file_capped(path, MAX_FONT_FILE_BYTES as u64, "font file").map_err(CmdError::Failed)
}

fn finish(editor: &mut Session, mut message: String, mut answer: Value, warning: Option<String>) -> CmdResult {
    if let Some(detail) = warning {
        message.push_str(" (");
        message.push_str(&detail);
        message.push(')');
        answer["warning"] = Value::String(detail);
    }
    editor.relayout();
    editor.status = message;
    Ok(answer)
}

fn install(editor: &mut Session, args: &Value) -> CmdResult {
    if p::str(args, "url").is_some() {
        return Err(CmdError::Failed("Download the font and select its local file".into()));
    }
    let (payload, path) = (p::str(args, "data"), p::str(args, "path"));
    if payload.is_none() && path.is_none() {
        return Ok(dialog(editor, "addFont"));
    }
    let db = writable_store()?;
    let (file, bytes) = match (payload, path) {
        (Some(encoded), _) => (p::str(args, "name").unwrap_or("font"), decode(encoded, MAX_FONT_FILE_BYTES)?),
        (_, Some(file)) => (file, local_font(file)?),
        _ => return Err(CmdError::Params("Select a font file".into())),
    };
    let receipt = db.install_font(file, &bytes).map_err(|err| CmdError::Failed(err.to_string()))?;
    drop(bytes);
    let status = format!("Added {}", receipt.font.families().join(", "));
    finish(editor, status, describe(&receipt.font), receipt.warning().map(str::to_owned))
}

fn uninstall(editor: &mut Session, args: &Value) -> CmdResult {
    let family = p::str(args, "family").map(str::trim).unwrap_or_default();
    if family.is_empty() {
        return Err(CmdError::Params("Select a font family".into()));
    }
    let (files, note) = match writable_store()?.remove_user_font(family) {
        Ok(entries) => (entries, None),
        Err(UserFontError::RemoveFailed { warning, removed }) if !removed.is_empty() => (removed, Some(warning)),
        Err(reason) => return Err(CmdError::Failed(reason.to_string())),
    };
    let summary = if note.is_some() { format!("Removed some fonts for {family}") } else { format!("Removed {family}") };
    let entries = files.iter().map(describe).collect::<Vec<_>>();
    finish(editor, summary, json!({"removed":entries}), note)
}

#[derive(Debug, Clone, PartialEq)]
pub struct MissingFont {
    pub font: String,
    pub shown_as: Vec<String>,
    pub metric_compatible: bool,
    pub download: Option<&'static fonts::download::FontDownload>,
}

impl MissingFont {
    fn resolve(document: &Document, requested: &str) -> Self {
        let name = display_name(requested);
        let compatible = shown_as(document, requested).is_some_and(|actual| !warns(name, &actual));
        Self { metric_compatible: compatible, download: fonts::download::download_for(name), font: name.into(), shown_as: vec![] }
    }

    fn as_json(&self) -> Value {
        let mut item = json!({"metricCompatible":self.metric_compatible,"shownAs":self.shown_as,"font":self.font});
        if let Some(source) = self.download {
            item["download"] = json!({"publisher":source.publisher(),"url":source.url(),"restricted":source.restricted(),"name":source.name()});
        }
        item
    }
}

fn display_name(raw: &str) -> &str {
    layout::para::reported_font_name(raw).trim()
}
pub fn font_key(raw: &str) -> String {
    display_name(raw).to_lowercase()
}

pub fn shown_as(document: &Document, name: &str) -> Option<String> {
    layout::para::substitute_face(document, name).map(substitute_family)
}
pub fn east_asian_shown_as(document: &Document, east_asian: &str, latin: &str) -> Option<String> {
    layout::para::east_asian_substitute_face(document, east_asian, latin).map(substitute_family)
}

fn substitute_family(replacement: skaf_docs_fonts::FaceRef) -> String {
    replacement.get().family.to_owned()
}
pub fn warns(requested: &str, actual: &str) -> bool {
    if skaf_docs_model::symbol_fonts::is_symbol_font(requested) {
        return false;
    }
    !fonts::word::metric_compatible(requested, actual)
}

pub fn missing_fonts(document: &Document, view: &DocLayout) -> Vec<MissingFont> {
    let mut groups = BTreeMap::new();
    view.visit_substitutions(|name, face| {
        let entry = groups.entry(font_key(name)).or_insert_with(|| MissingFont::resolve(document, name));
        let drawn = &face.get().family;
        if !entry.shown_as.contains(drawn) {
            entry.shown_as.push(drawn.clone());
        }
    });
    groups.into_values().collect()
}

pub fn first_page_metric_font_notices(editor: &Session, markup: bool) -> Vec<(&'static str, String)> {
    let pages = editor.export_layout_with(markup);
    output_metric_font_notices(&pages.pages[..pages.pages.len().min(1)])
}
pub fn output_metric_font_notices(pages: &[layout::Page]) -> Vec<(&'static str, String)> {
    let mut result = Vec::new();
    for (original, substituted) in DocLayout::metric_font_notices_on(pages) {
        result.push((original, substituted.family.to_owned()));
    }
    result
}

fn summary(fonts: &[MissingFont]) -> String {
    if fonts.is_empty() {
        return "All fonts used in this document are available.".into();
    }
    let mut changes = fonts.iter().filter(|entry| !entry.metric_compatible);
    let mut names = String::new();
    for item in changes.by_ref().take(5) {
        if !names.is_empty() {
            names.push_str(", ");
        }
        names.extend(item.font.chars().take(40));
        if item.font.chars().nth(40).is_some() {
            names.push('…');
        }
    }
    match changes.count() {
        _ if names.is_empty() => "All substitute fonts have matching metrics".into(),
        0 => format!("Missing fonts include {names}"),
        additional => format!("Missing fonts include {names} and {additional} more"),
    }
}

fn report(editor: &mut Session, _: &Value) -> CmdResult {
    let layout = editor.layout();
    let resolved = missing_fonts(&editor.doc, &layout);
    editor.status = summary(&resolved);
    Ok(json!({"missing":resolved.iter().map(MissingFont::as_json).collect::<Vec<_>>()}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn padding_cannot_bypass_decoded_font_size() {
        assert_eq!(decode("YQ==", 1).unwrap(), b"a");
        assert!(decode("YWI=", 1).is_err());
        assert!(decode("YQ==", 0).is_err());
        assert!(decode("!!!!", 16).is_err());
    }
    #[test]
    fn an_automation_write_root_does_not_authorize_other_font_stores() {
        use file_access::{AutomationRoots, confine};
        let temp = tempfile::tempdir().unwrap();
        let parent = temp.path();
        let store = parent.join("installed");
        std::fs::create_dir(&store).unwrap();
        let inside = store.join("family");
        for enabled in [false, true] {
            let policy = AutomationRoots::new(Some(parent), enabled.then_some(store.as_path())).unwrap();
            confine(policy.as_ref(), || {
                assert_eq!(authorize(Some(&inside)).is_ok(), enabled);
                assert!(authorize(Some(parent)).is_err());
                assert!(authorize(None).is_ok());
            });
        }
        assert!(authorize(Some(parent)).is_ok());
    }
}
