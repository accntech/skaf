//! Session defaults. Commands stage formatting while the session checks the edit.
//! A successful batch updates the Normal store once, in command order.
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::Arc,
};

use serde::Deserialize;
use serde_json::{Value, json};
use skaf_docs_model::{
    Document,
    props::{CharProps, DEFAULT_FONT_SIZE, LineSpacing, ParaProps},
};

use crate::{CmdError, CmdResult, CommandSpec, Session, normal_template as normal, p};
use normal::Part;

pub fn specs() -> Vec<CommandSpec> {
    const SCOPE: &str = r#"{"scope"?: "document" | "new"}"#;
    let page = CommandSpec::new("layout.setDefault", "Save Page Setup Defaults", "Layout › Page Setup", page_default);
    let style = CommandSpec::new("styles.setDefault", "Set default styling", "Home › Styles › Modify Style", style_default);
    let clear = CommandSpec::new("defaults.reset", "Restore editor defaults", "File › Options › Advanced", reset);
    vec![
        CommandSpec::new("format.setDefault", "Set As Default (Font)", "Home › Font › Font", font_default)
            .params(r#"{"props": CharProps, "scope"?: "document" | "new"} Set the font for this document and, by default, future documents."#),
        CommandSpec::new("para.setDefault", "Save Paragraph Defaults", "Home › Paragraph › Paragraph", para_default)
            .params(r#"{"props": ParaProps, "scope"?: "document" | "new"} Apply paragraph defaults to Normal and the document."#),
        page.params(SCOPE).pure(),
        style.params(r#"{"style": string, "scope"?: "document" | "new"} Save a style by name or ID with related styles and lists."#).pure(),
        clear.params("{} Clear the saved Normal template permanently. Open documents keep their formatting.").pure(),
    ]
}

pub(crate) enum TemplateEdit {
    Font(Box<CharProps>),
    Paragraph(Box<ParaProps>),
    Paper(Box<Document>),
    Styles { source: Box<Document>, id: Option<String> },
    Reset,
}

impl TemplateEdit {
    fn apply(&self, doc: &mut Document) -> Part {
        match self {
            Self::Font(patch) => {
                let sheet = Arc::make_mut(&mut doc.styles);
                sheet.default_chr.overlay(patch);
                if let Some(style) = sheet.get_mut("Normal") {
                    style.chr.overlay(patch)
                }
            }
            Self::Paragraph(patch) => {
                let sheet = Arc::make_mut(&mut doc.styles);
                sheet.default_para.overlay(patch);
                if let Some(style) = sheet.get_mut("Normal") {
                    style.para.overlay(patch)
                }
            }
            Self::Paper(section) => {
                normal::copy_page(doc, section);
                return Part::Page;
            }
            Self::Styles { source, id: Some(key) } => {
                super::templates::copy_styles(doc, source, std::slice::from_ref(key));
            }
            Self::Styles { source, id: None } => {
                super::templates::apply_template_styles(doc, source);
                normal::copy_theme(&mut doc.settings, &source.settings);
                normal::mark(doc, Part::Theme);
            }
            Self::Reset => *doc = normal::empty(),
        }
        Part::Styles
    }
}

fn missing_store() -> CmdError {
    CmdError::Failed(r#"This session has no Normal template. Choose "scope": "document" for changes to the open document."#.into())
}

pub(crate) fn commit_template(session: &mut Session, changes: Vec<TemplateEdit>) -> Result<(), CmdError> {
    let store = session.normal_store.as_deref().ok_or_else(missing_store)?;
    if matches!(changes.last(), Some(TemplateEdit::Reset)) {
        return store.reset().map_err(|err| CmdError::Failed(format!("The Normal template couldn't be deleted: {err}")));
    }
    // A read error could be temporary. Do not overwrite a file we could not read.
    let bytes = store.load_shared().map_err(|err| CmdError::Failed(format!("The Normal template couldn't be read and was left unchanged: {err}")))?;
    let mut template = bytes
        .as_deref()
        .and_then(|data| normal::parse(data).map_err(|err| log::warn!("Replacing damaged Normal template: {err}")).ok())
        .unwrap_or_else(normal::empty);
    for change in changes {
        let part = change.apply(&mut template);
        if !matches!(change, TemplateEdit::Reset) {
            normal::mark(&mut template, part)
        }
    }
    normal::drop_unused_lists(&mut template);
    let data = normal::to_bytes(&template).map_err(CmdError::Failed)?;
    store.save(&data).map_err(|err| CmdError::Failed(format!("The Normal template couldn't be saved: {err}")))
}

impl Session {
    pub fn normal_document(&mut self) -> Document {
        let mut blank = self.blank_document();
        self.initialize_formatting(&mut blank, normal::apply_to_blank);
        blank
    }
    pub(crate) fn apply_normal_to_import(&mut self, doc: &mut Document) {
        self.initialize_formatting(doc, normal::apply_to_import);
    }

    fn initialize_formatting(&mut self, doc: &mut Document, apply: impl FnOnce(&mut Document, &Document)) {
        if let Some(store) = self.normal_store.as_deref() {
            let template = catch_unwind(AssertUnwindSafe(|| store.load_shared()?.as_deref().map(|data| normal::parse(data)).transpose()))
                .unwrap_or_else(|_| Err("template reader panicked".into()));
            match template {
                Ok(Some(template)) => {
                    // Only publish the candidate if applying the template completed.
                    match catch_unwind(AssertUnwindSafe(|| {
                        let mut candidate = doc.clone();
                        apply(&mut candidate, &template);
                        candidate
                    })) {
                        Ok(candidate) => *doc = candidate,
                        Err(_) => self.status = "The Normal template couldn't be applied. Skaf Docs kept the original formatting.".into(),
                    }
                }
                Ok(None) => {}
                Err(reason) => {
                    log::warn!("Unable to load Normal: {reason}");
                    self.status = "The Normal template couldn't be read. Skaf Docs kept the original formatting.".into();
                }
            }
        }
        if let Some(language) = self.prefs.default_language.as_ref().or(self.editing_lang.as_ref()) {
            Arc::make_mut(&mut doc.styles).default_chr.lang = Some(language.to_owned());
        }
    }
}

fn persistent(args: &Value) -> Result<bool, CmdError> {
    let target = &args["scope"];
    if target.is_null() || target == "new" {
        return Ok(true);
    }
    if target == "document" {
        return Ok(false);
    }
    Err(CmdError::Params("Choose “new” or “document” for scope.".into()))
}

fn finish(s: &mut Session, save: bool, message: &str, make: impl FnOnce(&Session) -> TemplateEdit) -> CmdResult {
    if save && s.normal_store.is_none() {
        return Err(missing_store());
    }
    let update = make(s);
    if matches!(update, TemplateEdit::Font(_) | TemplateEdit::Paragraph(_)) {
        update.apply(&mut s.doc);
        super::para::touch_all(s);
    }
    if save {
        s.pending_template.push(update);
        s.status = message.to_owned();
    }
    result(s, save)
}

fn result(s: &Session, persist: bool) -> CmdResult {
    let mut out = super::sel_result(s)?;
    out["scope"] = Value::from(if persist { "new" } else { "document" });
    Ok(out)
}

fn font_default(s: &mut Session, args: &Value) -> CmdResult {
    let save = persistent(args)?;
    let raw = CharProps::deserialize(&args["props"]).map_err(|e| CmdError::Params(e.to_string()))?;
    let clean = |n: f32| if n.is_finite() { n.clamp(1., 1638.) } else { DEFAULT_FONT_SIZE };
    let font = CharProps {
        style: None,
        link: None,
        ins: None,
        del: None,
        fmt_change: None,
        lang: None,
        lang_ea: None,
        lang_bidi: None,
        size: raw.size.map(clean),
        size_cs: raw.size_cs.or(raw.size).map(clean),
        bold_cs: raw.bold_cs.or(raw.bold),
        italic_cs: raw.italic_cs.or(raw.italic),
        ..raw
    };
    finish(s, save, "Saved this font as the default for new documents.", move |_| TemplateEdit::Font(Box::new(font)))
}

fn limit(n: f32, low: f32, high: f32) -> Option<f32> {
    n.is_finite().then(|| n.clamp(low, high))
}

fn para_default(s: &mut Session, args: &Value) -> CmdResult {
    let save = persistent(args)?;
    let raw = ParaProps::deserialize(&args["props"]).map_err(|e| CmdError::Params(e.to_string()))?;
    const EDGE: f32 = 1584.;
    let indent = |n| limit(n, -EDGE, EDGE);
    let points = |n| limit(n, 0., EDGE);
    let lines = |n| limit(n, 0., 1000.);
    let patch = ParaProps {
        style: None,
        numbering: None,
        frame: None,
        fmt_change: None,
        num_change: None,
        drop_cap: None,
        indent_left: raw.indent_left.and_then(indent),
        indent_right: raw.indent_right.and_then(indent),
        indent_first: raw.indent_first.and_then(indent),
        indent_right_chars: raw.indent_right_chars.and_then(indent),
        indent_first_chars: raw.indent_first_chars.and_then(indent),
        indent_left_chars: raw.indent_left_chars.and_then(indent),
        space_before: raw.space_before.and_then(points),
        space_after: raw.space_after.and_then(points),
        space_before_lines: raw.space_before_lines.and_then(lines),
        space_after_lines: raw.space_after_lines.and_then(lines),
        tabs: raw.tabs.map(|stops| {
            stops
                .into_iter()
                .filter_map(|mut tab| {
                    tab.pos = indent(tab.pos)?;
                    Some(tab)
                })
                .take(64)
                .collect()
        }),
        line_spacing: raw.line_spacing.and_then(|rule| {
            use LineSpacing::*;
            match rule {
                Physical { length: n, exact: true } => limit(n, 0.7, EDGE).map(skaf_docs_model::props::LineSpacing::fixed),
                Multiple(n) => limit(n, 0.06, 132.).map(Multiple),
                Physical { length: n, exact: false } => points(n).map(skaf_docs_model::props::LineSpacing::minimum),
            }
        }),
        ..raw
    };
    finish(s, save, "Saved the paragraph formatting as the default for new documents.", move |_| TemplateEdit::Paragraph(Box::new(patch)))
}

fn page_default(s: &mut Session, args: &Value) -> CmdResult {
    if !persistent(args)? {
        return result(s, false);
    }
    finish(s, true, "Saved this page setup as the default for new documents.", |session| {
        let mut page = Box::new(Document::new());
        normal::page_setup_onto(&mut page.last_section, &super::page::sect(session));
        let settings = &session.doc.settings;
        page.settings.mirror_margins = settings.mirror_margins;
        page.settings.even_odd_headers = settings.even_odd_headers;
        TemplateEdit::Paper(page)
    })
}

// The template organizer reads styles, lists and theme only. Keeping the entire
// source would pin document bodies and embedded media until a macro finishes.
fn snapshot(doc: &Document, id: Option<String>) -> TemplateEdit {
    let mut source = Box::new(Document::new());
    source.styles = Arc::clone(&doc.styles);
    source.numbering = Arc::clone(&doc.numbering);
    if id.is_none() {
        normal::copy_theme(&mut source.settings, &doc.settings)
    }
    TemplateEdit::Styles { source, id }
}

pub(crate) fn design_default(s: &mut Session, args: &Value) -> CmdResult {
    if !persistent(args)? {
        return result(s, false);
    }
    finish(s, true, "Saved the current settings as defaults for new documents.", |session| snapshot(&session.doc, None))
}

fn style_default(s: &mut Session, args: &Value) -> CmdResult {
    let requested = p::req_str(args, "style")?;
    let sheet = &s.doc.styles;
    let found = sheet
        .get(requested)
        .or_else(|| sheet.styles.iter().find(|item| item.name.eq_ignore_ascii_case(requested)))
        .ok_or_else(|| CmdError::Params(format!("no style `{requested}`")))?;
    if !persistent(args)? {
        return result(s, false);
    }
    let key = found.id.clone();
    finish(s, true, "Saved this style for use in new documents.", |session| snapshot(&session.doc, Some(key)))
}

fn reset(s: &mut Session, _: &Value) -> CmdResult {
    s.normal_store.as_ref().ok_or_else(missing_store)?;
    s.pending_template.push(TemplateEdit::Reset);
    s.status = "New documents will use Skaf Docs’ built-in formatting.".to_owned();
    Ok(json!({"reset":true}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_application_is_atomic() {
        for fail in [true, false] {
            let mut session = Session::new(Document::new());
            let store = normal::MemoryStore::default();
            normal::NormalStore::save(&store, &normal::to_bytes(&normal::empty()).unwrap()).unwrap();
            session.normal_store = Some(Arc::new(store));
            let mut input = session.blank_document();
            let margin = input.last_section.margin_left;
            let size = input.styles.default_chr.size;
            session.initialize_formatting(&mut input, |candidate, _| {
                candidate.last_section.margin_left = margin + 12.;
                Arc::make_mut(&mut candidate.styles).default_chr.size = Some(33.);
                assert!(!fail, "interrupt template application");
            });
            assert_eq!(input.last_section.margin_left, if fail { margin } else { margin + 12. });
            assert_eq!(input.styles.default_chr.size, if fail { size } else { Some(33.) });
            assert_eq!(session.status.contains("couldn't be applied"), fail);
        }
    }

    #[test]
    fn template_snapshot_does_not_hold_body_blocks() -> Result<(), &'static str> {
        let source = Document::new();
        let block = source.body.first().unwrap();
        let before = Arc::strong_count(block);
        let TemplateEdit::Styles { source: copy, .. } = snapshot(&source, None) else { return Err("missing style snapshot") };
        assert_eq!(Arc::strong_count(block), before);
        assert!(Arc::ptr_eq(&copy.styles, &source.styles));
        assert!(Arc::ptr_eq(&copy.numbering, &source.numbering));
        Ok(())
    }
}
