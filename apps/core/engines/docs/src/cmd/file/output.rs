//! Validate all options before touching save metadata. A copy or a failed
//! write must leave the live editing session's save counters intact.
use super::{CmdError, CmdResult, Document, FORMAT_FLAT_OPC, FORMAT_WORD_2003, FileText, Path, Session, Value, cmd, io, json, md_source, p};
use io::{ExportOptions, FileStamp, Password};
use std::path::PathBuf;

const PASSWORD_FORMATS: &str = "only Word documents (.docx, .docm, .dotx, .dotm) and OpenDocument text files (.odt, .ott)";
fn secret(value: &str) -> Result<Password, CmdError> {
    docx::check_password(value).map_err(|e| CmdError::Params(e.to_string()))?;
    Ok(Password::new(value))
}
pub(super) fn password(s: &mut Session, v: &Value) -> CmdResult {
    let next = match v.get("password") {
        Some(Value::String(pw)) if !pw.is_empty() => Some(secret(pw)?),
        Some(Value::String(_) | Value::Null) => None,
        _ => return Err(CmdError::Params("Supply a string for `password`, or null to clear it.".into())),
    };
    if s.password != next {
        if next.is_some() {
            s.clear_recovery_before_password()?;
        }
        s.password = next;
        s.note_password_change();
    }
    Ok(json!({"encrypted":s.password.is_some()}))
}
pub fn check_keeps_password(s: &Session, name: &str) -> Result<(), String> {
    if s.password.is_none() || io::can_encrypt(name) {
        return Ok(());
    }
    Err(format!(
        "{name} can't keep the document's password: {PASSWORD_FORMATS} can be saved with one. Remove the password (Encrypt with Password) or export a copy"
    ))
}
pub fn export_options(s: &Session, params: &Value) -> ExportOptions {
    let markup = p::bool(params, "markup").unwrap_or(s.prefs.print_markup);
    let revisions = s.prefs.markup.clone();
    ExportOptions {
        strict: p::bool(params, "strict") == Some(true),
        comments: revisions.comments && markup,
        revisions,
        markup,
        numeral: s.view.numeral.resolve(crate::session::system_locale()),
        flatten_radio_controls: p::bool(params, "flattenRadioControls").unwrap_or_default(),
        word2003: p::str(params, "format") == Some(FORMAT_WORD_2003),
        word_line_metrics: false,
        modern_odf_encryption: p::bool(params, "modernOdfEncryption").unwrap_or(s.modern_odf_encryption),
    }
}
pub fn radio_export_warning(doc: &Document, name: &str, v: &Value) -> Result<Option<&'static str>, String> {
    let ext = io::ext_of(name);
    let package = io::is_word_package(&ext);
    if !(package || matches!(&*ext, "xml" | "rtf")) || !doc.has_radio_controls() {
        return Ok(None);
    }
    if package && p::bool(v, "flattenRadioControls") == Some(true) && p::bool(v, "copy") == Some(true) {
        return Ok(Some("The Word copy uses locked labels for radio choices. Use ODT when you need to edit the groups."));
    }
    let kind = if ext == "rtf" { "RTF" } else { "Word" };
    let suffix = if package { String::new() } else { format!(" An .{ext} file cannot hold them.") };
    Err(format!(
        "{kind} files cannot keep editable radio groups. Save as ODT or use File › Export to make a .docx copy with locked radio choices. Set `copy` and `flattenRadioControls` for automation.{suffix}"
    ))
}

struct Destination {
    path: PathBuf,
    copy: bool,
    current: bool,
    adopts: bool,
    prior: Option<FileStamp>,
    options: ExportOptions,
    notice: Option<&'static str>,
    replacement: Option<Password>,
    encrypted: bool,
    pdf: bool,
    metrics: bool,
}
fn conditional(path: &Path, known: Option<FileStamp>) -> Result<FileStamp, CmdError> {
    let leaf = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
    match known {
        None => Err(CmdError::Failed(format!("{leaf} could not be checked against the file as it was opened or saved here"))),
        Some(stamp) if io::file_stamp(path) == Some(stamp) => Ok(stamp),
        _ => Err(CmdError::Failed(format!("{leaf} was changed or removed by another program after it was opened or saved here"))),
    }
}
fn same_file(s: &Session, path: &Path) -> Result<bool, CmdError> {
    let Some(origin) = s.path.as_ref() else { return Ok(false) };
    #[cfg(target_arch = "wasm32")]
    return Ok(origin == path);
    #[cfg(not(target_arch = "wasm32"))]
    io::overlaps(path, std::slice::from_ref(origin)).map_err(CmdError::Params)
}
impl Destination {
    fn prepare(s: &Session, v: &Value, path: PathBuf, copy: bool) -> Result<Self, CmdError> {
        let mut options = export_options(s, v);
        let name = path.to_string_lossy();
        if options.strict && !crate::strict::is_strict_output(&name) {
            return Err(CmdError::Params("Use `strict` only when exporting a .pdf or .png file.".into()));
        }
        let current = s.path.as_ref() == Some(&path);
        let guarded = p::bool(v, "ifUnchanged") == Some(true);
        let notice = radio_export_warning(&s.doc, &name, v).map_err(CmdError::Params)?;
        if notice.is_some() {
            crate::file_access::check_write(&name).map_err(CmdError::Params)?;
            if guarded || same_file(s, &path)? {
                return Err(CmdError::Params("Save the radio choices in their own file.".into()));
            }
        }
        let prior = (guarded && current).then(|| conditional(&path, s.disk_stamp)).transpose()?;
        let can_lock = io::can_encrypt(&name);
        let replacement = match &v["password"] {
            Value::Null => None,
            _ if copy => {
                return Err(CmdError::Params("To change the document password, use file.encrypt before making a copy.".into()));
            }
            Value::String(text) if !text.is_empty() => {
                if !can_lock {
                    return Err(CmdError::Params(format!("{PASSWORD_FORMATS} can be saved with a password")));
                }
                Some(secret(text)?)
            }
            _ => return Err(CmdError::Params("Supply a nonempty string for `password`. To remove it, use file.encrypt.".into())),
        };
        if !copy {
            let leaf = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
            check_keeps_password(s, &leaf).map_err(CmdError::Params)?;
        }
        let ext = path.extension().and_then(|os| os.to_str()).unwrap_or_default().to_ascii_lowercase();
        match &v["format"] {
            Value::Null =>
            {
                #[cfg(not(target_arch = "wasm32"))]
                if ext == "xml" {
                    options.word2003 = io::read_file_head(&name, 65536).is_ok_and(|bytes| docx::sniff_xml(&bytes) == docx::XmlKind::WordMl2003);
                }
            }
            Value::String(format) if ext == "xml" && matches!(format.as_str(), FORMAT_FLAT_OPC | FORMAT_WORD_2003) => {
                options.word2003 = format == FORMAT_WORD_2003;
            }
            _ => return Err(CmdError::Params(format!("For .xml output, choose {FORMAT_WORD_2003} or {FORMAT_FLAT_OPC} as the `format`."))),
        }
        let adopts = current
            || matches!(&*ext, "docm" | "docx" | "dotm" | "dotx" | "ott" | "odt" | "rtf" | "fodt" | "xml" | "json")
            || (md_source::is_markdown_file(&path) && s.path.as_deref().is_some_and(md_source::is_markdown_file));
        let encrypted = can_lock && (replacement.is_some() || s.password.is_some());
        let pdf = io::ext_of(&name) == "pdf";
        let metrics = p::bool(v, "metricFontNotices") == Some(true);
        Ok(Self { path, copy, current, adopts, prior, options, notice, replacement, encrypted, pdf, metrics })
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn in_place(&self, recovery: bool) -> bool {
        recovery && self.adopts && !(self.pdf || self.copy || self.encrypted)
    }

    fn publish(&self, s: &mut Session, source: Option<&str>, result: &mut Value) -> Result<FileStamp, CmdError> {
        let doc_copy = cmd::insert::saved_copy(s);
        let doc = doc_copy.as_ref().unwrap_or(&s.doc);
        let password = self.replacement.as_ref().or(s.password.as_ref()).map(Password::as_str);
        #[cfg(target_arch = "wasm32")]
        let target = false;
        #[cfg(not(target_arch = "wasm32"))]
        let (target, events) = { (s.document_save_target(self.in_place(true)), io::recovery_record_events()) };
        let name = &self.path;
        let write = match source {
            Some(text) => io::save_text_path_checked_for_document(name, text, self.prior, target),
            None if self.pdf && self.metrics => io::save_pdf_with_font_notices(name, doc, &self.options, self.prior).map(|(stamp, notices)| {
                result["metricFontNotices"] = json!(notices);
                stamp
            }),
            None => io::save_path_checked_for_document(name, doc, password, &self.options, self.prior, target),
        };
        #[cfg(not(target_arch = "wasm32"))]
        if target.recovery_root.is_some() && (write.is_err() || events != io::recovery_record_events()) {
            s.request_recovery_refresh();
        }
        write.map_err(CmdError::Failed)
    }

    fn commit(self, s: &mut Session) -> CmdResult {
        let raw = md_source::text_to_save(s, &self.path, self.options.markup)?;
        let rewritten = raw.is_none() && md_source::is_markdown_file(&self.path) && !s.md_file.is_empty();
        if self.replacement.is_some() {
            s.clear_recovery_before_password()?;
        }
        let mut result = json!({"path":self.path.to_string_lossy(),"encrypted":self.encrypted,"saved":true});
        let zoom = s.doc.settings.zoom;
        let c = &s.doc.core;
        let saved = (c.revision, c.modified.clone(), c.created.clone(), c.last_modified_by.clone());
        s.stamp_save();
        let write = self.publish(s, raw.as_deref(), &mut result);
        if self.copy || write.is_err() {
            s.doc.settings.zoom = zoom;
            let metadata = &mut s.doc.core;
            (metadata.revision, metadata.modified, metadata.created, metadata.last_modified_by) = saved;
        }
        let stamp = write?;
        if (self.adopts && !self.copy) || self.current {
            s.modern_odf_encryption =
                self.encrypted && self.options.modern_odf_encryption && matches!(io::ext_of(&self.path.to_string_lossy()).as_str(), "odt" | "ott");
        }
        if let Some(message) = self.notice {
            result["warning"] = json!(message);
        }
        if self.copy {
            if self.current {
                s.disk_stamp = Some(stamp);
            }
            result["copy"] = Value::Bool(true);
        } else {
            if self.replacement.is_some() {
                s.password = self.replacement;
            }
            if self.adopts {
                s.md_file = FileText::snapshot(raw);
                s.disk_stamp = Some(stamp);
                s.path = Some(self.path);
                s.dirty = false;
                s.relayout();
            }
            result["rewritten"] = Value::Bool(rewritten);
        }
        Ok(result)
    }
}

fn prompt(s: &mut Session) -> CmdResult {
    s.push_ui_request(json!({"open":"saveAs"}));
    Ok(json!({"saved":false}))
}
pub(super) fn save_as(s: &mut Session, v: &Value) -> CmdResult {
    if p::str(v, "path").is_some() { save(s, v) } else { prompt(s) }
}
pub(super) fn save(s: &mut Session, v: &Value) -> CmdResult {
    let copy = p::bool(v, "copy").unwrap_or_default();
    let path = match (p::str(v, "path"), copy) {
        (Some(path), _) => path.into(),
        (None, true) => return Err(CmdError::Params("Supply the destination `path` when setting `copy`.".into())),
        (None, false) => match &s.path {
            Some(path) => path.clone(),
            None => return prompt(s),
        },
    };
    Destination::prepare(s, v, path, copy)?.commit(s)
}

fn ask(s: &mut Session, name: &str) -> CmdResult {
    s.push_ui_request(json!({"open":name}));
    Ok(json!({"exported":false}))
}
pub(super) fn pdf(s: &mut Session, v: &Value) -> CmdResult {
    let Some(raw) = p::str(v, "path") else { return ask(s, "exportPdf") };
    let mut file = raw.to_owned();
    if !raw.get(raw.len().saturating_sub(4)..).is_some_and(|ext| ext.eq_ignore_ascii_case(".pdf")) {
        file.push_str(".pdf");
    }
    let options = export_options(s, v);
    io::save_path_with(Path::new(&file), &s.doc, None, &options).map_err(CmdError::Failed)?;
    Ok(json!({"markup":options.markup,"path":file}))
}
fn missing(index: usize) -> CmdError {
    CmdError::Params(format!("Page {} does not exist.", index.saturating_add(1)))
}
pub(super) fn check(s: &mut Session, v: &Value) -> CmdResult {
    let options = export_options(s, v);
    let Some(index) = p::u64(v, "page").map(p::page_index) else {
        let doc = cmd::references::output_fields(&s.doc);
        return Ok(crate::strict::pdf_report(doc.as_ref().unwrap_or(&s.doc), &options).to_json());
    };
    let layout = s.export_layout_with(options.markup);
    if index >= layout.pages.len() {
        return Err(missing(index));
    }
    let page = crate::io_ext::page_image_options(&options);
    Ok(crate::strict::strict_report(&s.doc, &layout, &page.display, Some(index..=index), layout::StrictOutput::Png).to_json())
}
pub(super) fn png(s: &mut Session, v: &Value) -> CmdResult {
    let Some(file) = p::str(v, "path") else { return ask(s, "exportPng") };
    let index = p::page_index(p::u64(v, "page").unwrap_or(1));
    let options = export_options(s, v);
    let layout = s.export_layout_with(options.markup);
    let page = layout.pages.get(index).ok_or_else(|| missing(index))?;
    if io::ext_of(file) != "png" {
        return Err(CmdError::Params("Use a .png filename for the path.".into()));
    }
    let render = crate::io_ext::page_image_options(&options);
    if options.strict {
        let checks = crate::strict::strict_report(&s.doc, &layout, &render.display, Some(index..=index), layout::StrictOutput::Png);
        if !checks.passed() {
            return Err(CmdError::Failed(checks.refusal()));
        }
    }
    let scale = p::f32(v, "scale").unwrap_or(2.).clamp(0.1, 8.);
    let bitmap = page_render::render_page(&s.doc, page, scale, &render);
    let (width, height) = (bitmap.width(), bitmap.height());
    let data = bitmap.into_png();
    io::write_file(file, &data).map_err(CmdError::Failed)?;
    Ok(json!({"width":width,"height":height,"path":file,"bytes":data.len()}))
}

#[cfg(not(target_arch = "wasm32"))]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejected_format_and_write_error_keep_the_open_document_unchanged() {
        let root = tempfile::tempdir().unwrap();
        let mut s = Session::new(Document::from_text("Before"));
        s.dirty = true;
        let original = s.doc.clone();
        for path in [root.path().join("draft.docx"), root.path().join("missing/draft.docx")] {
            let mut args = json!({"path":path,"password":"example value"});
            if path.parent() == Some(root.path()) {
                args["format"] = json!(FORMAT_WORD_2003);
            }
            assert!(save(&mut s, &args).is_err());
            assert!(s.password.is_none() && s.dirty);
            assert!(s.disk_stamp.is_none() && s.path.is_none());
            assert_eq!(s.doc, original);
            assert!(!path.exists());
        }
    }

    #[test]
    fn backup_policy_requires_recovery_and_a_plain_document() {
        let s = Session::new(Document::new());
        assert!(s.document_save_target(true).recovery_root.is_none());
        let mut dest = Destination::prepare(&s, &json!({}), "book.docx".into(), false).unwrap();
        for mask in 0..32 {
            dest.pdf = mask & 1 != 0;
            dest.copy = mask & 2 != 0;
            dest.encrypted = mask & 4 != 0;
            dest.adopts = mask & 8 != 0;
            assert_eq!(dest.in_place(mask & 16 != 0), mask == 24);
        }
    }
    #[test]
    fn target_identity_accounts_for_more_than_file_names() {
        let root = tempfile::tempdir().unwrap();
        let original = root.path().join("draft.odt");
        let output = root.path().join("converted.docx");
        std::fs::write(&original, b"unchanged").unwrap();
        let mut s = Session::new(Document::new());
        s.path = Some(original.clone());
        assert!(!same_file(&s, &output).unwrap());
        std::fs::hard_link(&original, &output).unwrap();
        assert!(same_file(&s, &output).unwrap());
    }
}
