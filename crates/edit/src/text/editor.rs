use super::{
    BlockStyle, DecodeBudget, Dict, Document, EditError, MAX_TYPE3_GLYPHS, Object, TextLine, TextSession, page_dict, rewrite_block_from, text_lines,
};
use baya_pdf_fonts::{embedding, pdf};
use std::collections::{HashMap, HashSet};
/// An embedded source font or an approved bundled document-font choice.
/// Source bytes stay in memory and are never installed or copied into another document.
#[derive(Clone, Debug)]
pub struct TextEditorFont {
    pub resource: String,
    pub face: String,
    pub bytes: Vec<u8>,
    /// A selectable replacement, rather than a source/matching preview face. Merely listing
    /// this choice must not reload an open editor's font atlas.
    pub choice_only: bool,
}

/// Reserved document-font choice for explicitly replacing text with the bundled Thai face.
/// This is a selector, never a font resource written into a PDF.
const BUILTIN_THAI_FONT: &str = "builtin:thai";

pub(super) fn builtin_thai_choice(fonts: &Dict) -> String {
    let mut suffix = 0;
    for (name, _) in fonts.iter() {
        if let Some(tail) = name.strip_prefix(BUILTIN_THAI_FONT.as_bytes())
            && tail.iter().all(|b| *b == b'_')
        {
            suffix = suffix.max(tail.len() + 1)
        }
    }
    format!("{BUILTIN_THAI_FONT}{}", "_".repeat(suffix))
}
fn children(doc: &Document, d: &Dict, key: &[u8]) -> Dict {
    d.get(key).and_then(|o| doc.dict(o)).unwrap_or_default()
}
pub fn text_editor_fonts(doc: &Document, page: usize) -> Result<Vec<TextEditorFont>, EditError> {
    let page = page_dict(doc, page)?;
    let fonts = children(doc, &children(doc, &page.dict, b"Resources"), b"Font");
    let mut left = 32 * 1024 * 1024usize;
    let mut decoded = DecodeBudget::new(left * 2, 0);
    let mut output = vec![];
    let mut names = HashSet::new();
    for (key, obj) in fonts.iter().take(128) {
        if left == 0 {
            break;
        }
        let Some(font) = doc.dict(obj) else { continue };
        let Some(bytes) = pdf::embedded_sfnt_within(doc, &font, &mut decoded).filter(|data| data.len() <= left) else { continue };
        left -= bytes.len();
        let resource = String::from_utf8_lossy(key).into_owned();
        let base = pdf::base_font_name(doc, &font);
        let face = base.rsplit_once('+').map_or(base.as_str(), |(_, s)| s).to_string();
        names.insert(resource.clone());
        output.push(TextEditorFont { face, bytes, resource, choice_only: false })
    }
    let mut seen = HashSet::new();
    let mut extras = vec![];
    for entry in &output {
        if !seen.insert(&entry.face) {
            continue;
        }
        for face in embedding::matching_faces(&entry.face) {
            if face.bytes.len() > left {
                continue;
            }
            let resource = format!("PCApproved{}", face.name());
            if names.insert(resource.clone()) {
                left -= face.bytes.len();
                extras.push(TextEditorFont { resource, face: entry.face.clone(), bytes: face.bytes.to_vec(), choice_only: false })
            }
        }
    }
    output.extend(extras);
    if let Some(face) = baya_pdf_fonts::document_thai_font().filter(|f| f.bytes.len() <= left) {
        output.push(TextEditorFont { choice_only: true, face: face.family.into(), resource: builtin_thai_choice(&fonts), bytes: face.bytes.to_vec() })
    }
    Ok(output)
}
/// Publish the new resource and its font objects together.
pub fn register_text_font(doc: &mut Document, page: usize, bytes: &[u8]) -> Result<String, EditError> {
    embedding::validate_document_input(bytes).map_err(EditError::Invalid)?;
    let postscript = embedding::names(bytes).map_err(EditError::Invalid)?.1;
    let target = page_dict(doc, page)?;
    let mut resources = children(doc, &target.dict, b"Resources");
    let mut fonts = children(doc, &resources, b"Font");
    let mut stage = doc.clone();
    let resource = embedding::embed(&mut stage, &mut fonts, bytes, &postscript).map_err(EditError::Invalid)?;
    resources.set(Vec::from(b"Font"), Object::Dict(fonts));
    stage.update_dict(target.obj, |page| page.set(Vec::from(b"Resources"), Object::Dict(resources)))?;
    *doc = stage;
    Ok(resource)
}
/// Read-only draft bounds, measured with the same PDF rewrite used by Apply/Save.
#[derive(Clone, Debug, PartialEq)]
pub struct TextEditLayout {
    pub source_rect: [f64; 4],
    pub draft_rect: Option<[f64; 4]>,
    pub overflow: bool,
}

pub fn text_edit_layout(doc: &Document, page: usize, block: usize, text: &str, style: &BlockStyle) -> Result<TextEditLayout, EditError> {
    let snapshot = TextSession::open(doc, page, block)?;
    layout_draft(&snapshot, text, style)
}
#[derive(Hash, PartialEq, Eq)]
struct Signature<'a>(&'a str, &'a str, [u64; 4], u64, [u64; 3]);
fn signature(row: &TextLine) -> Signature<'_> {
    Signature(&row.text, &row.font, row.rect.map(f64::to_bits), row.size.to_bits(), row.color.map(f64::to_bits))
}
fn painted(line: &TextLine) -> [f64; 4] {
    let mut bounds = line.rect;
    if line.upright() && !line.ink.is_empty() {
        let rtl = crate::bidi::rtl_base(&line.text);
        let i = if rtl { 0 } else { 2 };
        if let Some(edge) = line.ink.iter().map(|r| r[i]).reduce(if rtl { f64::min } else { f64::max }) {
            bounds[i] = if rtl { edge.max(bounds[i]) } else { edge.min(bounds[i]) }
        }
    }
    bounds
}
pub(super) fn layout_draft(session: &TextSession, text: &str, style: &BlockStyle) -> Result<TextEditLayout, EditError> {
    let source = session.source();
    let source_rect = source.rect;
    if source.editor_text == text && *style == BlockStyle::default() {
        return Ok(TextEditLayout { draft_rect: Some(source_rect), source_rect, overflow: false });
    }
    let mut draft = session.original.clone();
    rewrite_block_from(&mut draft, session, Some(text), style, MAX_TYPE3_GLYPHS)?;
    let measured = text_lines(&draft, session.page())?;
    Ok(measure_rows(session, &measured))
}

pub(super) fn measure_rows(session: &TextSession, measured: &[TextLine]) -> TextEditLayout {
    let source = session.source();
    let source_rect = source.rect;
    let selected: HashSet<_> = source.lines.iter().copied().collect();
    let mut counts = HashMap::new();
    for (i, line) in session.rows.iter().enumerate() {
        if !selected.contains(&i) {
            *counts.entry(signature(line)).or_insert(0usize) += 1
        }
    }
    let draft_rect = measured
        .iter()
        .filter(|line| {
            if let Some(n) = counts.get_mut(&signature(line))
                && *n > 0
            {
                *n -= 1;
                return false;
            }
            true
        })
        .map(painted)
        .reduce(super::union);
    let overflow = draft_rect.is_some_and(|r| (0..2).any(|axis| source_rect[axis] - r[axis] > 0.5 || r[axis + 2] - source_rect[axis + 2] > 0.5));
    TextEditLayout { draft_rect, overflow, source_rect }
}
