//! Document-wide watermarks. Picture watermarks live behind text in each effective header.
use crate::{
    Session,
    doc::{
        CharProps, Document, Paragraph, PartKind, Pos, StoryRef, Watermark,
        para::{AltText, Anchor, Float, FloatAlign, InlineObject, OBJ, Wrap},
        para_block,
        picfx::PicFx,
        props::{LineSpacing, Rgb},
    },
    render::{image_size, metafile_size},
};
use serde::Deserialize;
use serde_json::{Value, json};
use skaf_docs_engine::{CmdError, CmdResult, CommandSpec};
use std::{collections::BTreeSet, path::Path};

mod alpha;
pub(crate) use alpha::prepare;
mod export;
#[cfg(test)]
mod export_tests;
mod import;
pub(crate) use export::for_word;
pub(crate) use import::identify_imported;

pub const TEXT: &str = "watermark.text";
pub const PICTURE: &str = "watermark.picture";
pub const REMOVE: &str = "watermark.remove";
const TITLE: &str = "Picture watermark";
const WASHOUT: PicFx = PicFx {
    soft_edge_emu: None,
    bright: 70_000,
    contrast: -70_000,
    transparency: 0,
};
const FILE_LIMIT: u64 = 200 << 20;

pub(crate) fn install(commands: &mut Vec<CommandSpec>) {
    commands.retain(|command| command.id != "design.watermark");
    commands.extend([
        CommandSpec::new(TEXT, "Text Watermark", "Layout › Page Background", text_watermark)
            .params(r#"{"text": string, "font"?: string, "color"?: "RRGGBB", "diagonal"?: bool, "semitransparent"?: bool, "size"?: number|null}"#),
        CommandSpec::new(PICTURE, "Picture Watermark", "Layout › Page Background", picture_watermark)
            .params(r#"{"path"?: string, "scale"?: number|null, "washout"?: bool, "transparency"?: number}"#),
        CommandSpec::new(REMOVE, "Remove Watermark", "Layout › Page Background", |s, _| remove(s)),
        CommandSpec::new("design.watermark", "Watermark", "Layout › Page Background", legacy_watermark)
            .params(r#"{"text"?: string, "remove"?: bool, "diagonal"?: bool, "color"?: "RRGGBB"}"#),
    ]);
}

fn remove(s: &mut Session) -> CmdResult {
    clear_pictures(s)?;
    s.doc.settings.watermark = None;
    Ok(json!({}))
}

fn legacy_watermark(s: &mut Session, params: &Value) -> CmdResult {
    if params.get("remove").and_then(Value::as_bool) == Some(true) {
        return remove(s);
    }
    let mut watermark = s.doc.settings.watermark.clone().unwrap_or_default();
    if let Some(text) = params.get("text").and_then(Value::as_str) {
        watermark.typography.text = clean(text, 200);
    }
    if let Some(diagonal) = params.get("diagonal").and_then(Value::as_bool) {
        watermark.placement.diagonal = diagonal;
    }
    if let Some(color) = params
        .get("color")
        .and_then(Value::as_str)
        .and_then(Rgb::parse)
    {
        watermark.ink.color = color;
    }
    clear_pictures(s)?;
    s.doc.settings.watermark = (!watermark.typography.text.is_empty()).then_some(watermark);
    Ok(json!({}))
}

#[derive(Deserialize)]
#[serde(default)]
struct TextParams {
    text: String,
    font: String,
    color: String,
    diagonal: bool,
    semitransparent: bool,
    size: Option<f32>,
}

impl Default for TextParams {
    fn default() -> Self {
        let wm = Watermark::default();
        Self {
            text: wm.typography.text,
            font: wm.typography.font,
            color: wm.ink.color.hex(),
            diagonal: wm.placement.diagonal,
            semitransparent: wm.ink.semitransparent,
            size: None,
        }
    }
}

fn text_watermark(s: &mut Session, params: &Value) -> CmdResult {
    let input: TextParams =
        serde_json::from_value(params.clone()).map_err(|e| CmdError::Params(e.to_string()))?;
    let text = clean(&input.text, 200);
    let font = clean(&input.font, 100);
    let color = Rgb::parse(&input.color)
        .ok_or_else(|| CmdError::Params("Enter a six-digit hex color.".into()))?;
    if text.is_empty() || font.is_empty() {
        return Err(CmdError::Params("Enter watermark text and a font.".into()));
    }
    let size = input
        .size
        .map(|size| {
            if !(8.0..=200.0).contains(&size) {
                return Err(CmdError::Params("Enter a size from 8 to 200 pt.".into()));
            }
            Ok([
                (size * 0.55 * text.chars().count() as f32).clamp(12.0, 2000.0),
                size,
            ])
        })
        .transpose()?;
    clear_pictures(s)?;
    s.doc.settings.watermark = Some(Watermark {
        typography: From::from((text, font)),
        ink: From::from((color, input.semitransparent)),
        placement: From::from((input.diagonal, size)),
    });
    Ok(json!({}))
}

fn clean(text: &str, max: usize) -> String {
    text.trim()
        .chars()
        .take(max)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

#[derive(Deserialize)]
#[serde(default)]
struct PictureParams {
    path: Option<String>,
    scale: Option<f32>,
    washout: bool,
    transparency: Option<f32>,
}

impl Default for PictureParams {
    fn default() -> Self {
        Self {
            path: None,
            scale: None,
            washout: true,
            transparency: None,
        }
    }
}

fn picture_watermark(s: &mut Session, params: &Value) -> CmdResult {
    let input: PictureParams =
        serde_json::from_value(params.clone()).map_err(|e| CmdError::Params(e.to_string()))?;
    if input
        .scale
        .is_some_and(|scale| !(1.0..=500.0).contains(&scale))
    {
        return Err(CmdError::Params(
            "Enter a scale from 1 to 500 percent.".into(),
        ));
    }
    let transparency = match input.transparency {
        Some(percent) if (0.0..=100.0).contains(&percent) => (percent * 1000.).round() as i32,
        Some(_) => {
            return Err(CmdError::Params(
                "Enter a transparency from 0 to 100 percent.".into(),
            ));
        }
        None if input.path.is_none() => match existing_picture(&s.doc) {
            Some(InlineObject::Image { fx, .. }) => fx.transparency,
            _ => 0,
        },
        None => 0,
    };
    let (media, natural) = if let Some(path) = &input.path {
        let bytes = skaf_docs_engine::io::read_regular_file_within(Path::new(path), FILE_LIMIT)
            .ok_or_else(|| {
                CmdError::Params("Choose a readable picture file up to 200 MB.".into())
            })?;
        let (natural, ext) = image_info(&bytes)
            .ok_or_else(|| CmdError::Params("Choose a supported picture file.".into()))?;
        (s.doc.add_media(bytes, ext), natural)
    } else {
        let Some(InlineObject::Image { media, .. }) = existing_picture(&s.doc) else {
            return Err(CmdError::Params("Choose a picture first.".into()));
        };
        let (natural, _) = s
            .doc
            .media
            .get(media)
            .and_then(|bytes| image_info(bytes))
            .ok_or_else(|| CmdError::Params("Choose a supported picture file.".into()))?;
        (media.clone(), natural)
    };
    let scale = input
        .scale
        .map_or_else(
            || {
                s.doc
                    .sections()
                    .iter()
                    .fold(1.0_f32, |scale, (_, section)| {
                        scale
                            .min(section.page_w.max(36.0) * 0.74 / natural[0])
                            .min(section.page_h.max(36.0) * 0.74 / natural[1])
                    })
            },
            |scale| scale / 100.0,
        )
        .min(1584.0 / natural[0].max(natural[1]));
    let [w, h] = natural.map(|points| (points * scale).max(0.25));
    let mut picture = InlineObject::Image {
        media,
        w,
        h,
        alt: String::new(),
        float: Float {
            wrap: Wrap::BehindText,
            h_rel: Anchor::Page,
            v_rel: Anchor::Page,
            h_align: Some(FloatAlign::Center),
            v_align: Some(FloatAlign::Center),
            outside_cell: true,
            alt: AltText {
                title: TITLE.to_owned(),
                decorative: true,
                ..Default::default()
            },
            ..Default::default()
        },
        crop: [0.0; 4],
        fx: PicFx {
            transparency,
            ..if input.washout {
                WASHOUT
            } else {
                PicFx::default()
            }
        },
        ole: None,
    };
    clear_pictures(s)?;
    s.doc.settings.watermark = None;
    for (id, created) in ensure_headers(&mut s.doc) {
        let at = s.doc.start_of(StoryRef::part(id));
        if let InlineObject::Image { float, .. } = &mut picture {
            float.alt.title = if created { SYNTHETIC_TITLE } else { TITLE }.to_owned();
        }
        s.doc
            .insert_object(&at, picture.clone(), &CharProps::default())?;
        for pos in [&mut s.sel.drag.start, &mut s.sel.drag.end] {
            if pos.story == at.story && pos.path == at.path {
                pos.off += OBJ.len_utf8();
            }
        }
    }
    Ok(json!({"width": w, "height": h}))
}

fn image_info(bytes: &[u8]) -> Option<([f32; 2], &'static str)> {
    if let Some((w, h, ext)) = metafile_size(bytes) {
        return Some(([w, h], ext));
    }
    let (w, h) = image_size(bytes)?;
    if w == 0 || h == 0 {
        return None;
    }
    let ext = image::guess_format(bytes)
        .ok()?
        .extensions_str()
        .first()
        .copied()?;
    Some(([w as f32 * 0.75, h as f32 * 0.75], ext))
}

fn is_picture_watermark(object: &InlineObject) -> bool {
    matches!(object, InlineObject::Image { float, ole: None, .. }
        if float.alt.decorative && (float.alt.title == TITLE || float.alt.title == SYNTHETIC_TITLE))
}

const SYNTHETIC_TITLE: &str = "Picture watermark (page anchor)";

fn referenced_headers(doc: &Document) -> BTreeSet<u32> {
    doc.sections()
        .iter()
        .flat_map(|(_, s)| [s.headers.default, s.headers.first, s.headers.even])
        .flatten()
        .collect()
}

fn is_header(doc: &Document, id: u32) -> bool {
    doc.parts
        .get(&id)
        .is_some_and(|part| part.kind == PartKind::Header)
}

fn existing_picture(doc: &Document) -> Option<&InlineObject> {
    referenced_headers(doc)
        .into_iter()
        .filter(|id| is_header(doc, *id))
        .find_map(|id| {
            let story = StoryRef::part(id);
            doc.para_paths(story)
                .iter()
                .filter_map(|path| doc.para(story, path))
                .find_map(|para| {
                    para.objects_with_offsets()
                        .map(|(_, object)| object)
                        .find(|object| is_picture_watermark(object))
                })
        })
}

pub struct PictureOptions {
    pub scale: Option<f32>,
    pub washout: bool,
    pub transparency: f32,
}

pub(crate) fn has_picture(doc: &Document) -> bool {
    existing_picture(doc).is_some()
}

pub fn picture_options(doc: &Document) -> Option<PictureOptions> {
    let InlineObject::Image { media, w, fx, .. } = existing_picture(doc)? else {
        return None;
    };
    let scale = doc
        .media
        .get(media)
        .and_then(|bytes| image_info(bytes))
        .map(|(natural, _)| 100.0 * *w / natural[0])
        .filter(|scale| (1.0..=500.0).contains(scale));
    Some(PictureOptions {
        scale,
        transparency: fx.transparency as f32 / 1000.,
        washout: fx.bright > 0 && fx.contrast < 0,
    })
}

fn clear_pictures(s: &mut Session) -> Result<(), CmdError> {
    let mut detach = BTreeSet::new();
    for id in referenced_headers(&s.doc) {
        if !is_header(&s.doc, id) {
            continue;
        }
        let story = StoryRef::part(id);
        let controls = s.doc.control_ranges(story);
        let mut synthetic = false;
        for path in s.doc.para_paths(story) {
            let offsets: Vec<_> = s.doc.para(story, &path).into_iter()
                .flat_map(Paragraph::objects_with_offsets)
                .filter_map(|(offset, object)| {
                    if !is_picture_watermark(object) {
                        return None;
                    }
                    if matches!(object, InlineObject::Image { float, .. } if float.alt.title == SYNTHETIC_TITLE) {
                        synthetic = true;
                    }
                    Some(offset)
                })
                .collect();
            if offsets.is_empty() {
                continue;
            }
            if offsets.iter().any(|&off| {
                let pos = Pos::new(story, path.clone(), off);
                controls
                    .iter()
                    .any(|range| !range.control.lock.can_edit() && range.contains(&pos))
            }) {
                return Err(CmdError::Disabled(
                    "The picture watermark is in a locked content control.".into(),
                ));
            }
            let para = s.doc.para_mut(story, &path)?;
            for off in offsets.into_iter().rev() {
                para.delete(off, off + OBJ.len_utf8())?;
                for pos in [&mut s.sel.drag.start, &mut s.sel.drag.end] {
                    if pos.story == story && pos.path == path && pos.off > off {
                        pos.off = pos.off.saturating_sub(OBJ.len_utf8()).max(off);
                    }
                }
            }
        }
        if synthetic
            && s.sel.drag.start.story != story
            && s.sel.drag.end.story != story
            && s.doc.parts.get(&id).is_some_and(|part| {
                matches!(part.blocks.as_slice(), [block] if block.as_para().is_some_and(|para| para.text.is_empty()))
            })
        {
            detach.insert(id);
        }
    }
    if !detach.is_empty() {
        let ends: Vec<_> = s.doc.sections().iter().map(|(end, _)| *end).collect();
        let last = ends.len() - 1;
        for (index, end) in ends.into_iter().enumerate() {
            let section = if index == last {
                &mut s.doc.last_section
            } else {
                s.doc.section_mut(end)
            };
            for slot in [
                &mut section.headers.default,
                &mut section.headers.first,
                &mut section.headers.even,
            ] {
                if slot.is_some_and(|id| detach.contains(&id)) {
                    *slot = None;
                }
            }
        }
        for id in detach {
            s.doc.parts.remove(&id);
        }
    }
    Ok(())
}

/// Reuse inherited headers and create only the slots that would otherwise display no header.
fn ensure_headers(doc: &mut Document) -> std::collections::BTreeMap<u32, bool> {
    let even = doc.settings.even_odd_headers;
    let sections: Vec<_> = doc
        .sections()
        .iter()
        .map(|(end, s)| (*end, s.headers, s.title_page))
        .collect();
    let last = sections.len() - 1;
    let mut inherited = [None; 3];
    let mut used = std::collections::BTreeMap::new();
    for (index, (end, mut slots, first)) in sections.into_iter().enumerate() {
        for ((slot, inherited), active) in [&mut slots.default, &mut slots.first, &mut slots.even]
            .into_iter()
            .zip(&mut inherited)
            .zip([true, first, even])
        {
            if let Some(existing) = slot.filter(|id| is_header(doc, *id)) {
                *inherited = Some(existing);
                used.entry(existing).or_insert(false);
            } else if let Some(existing) = *inherited {
                used.entry(existing).or_insert(false);
            } else if active {
                let mut anchor = Paragraph::new().styled("Header");
                anchor.props.line_spacing = Some(LineSpacing::fixed(1.0));
                anchor.props.space_before = Some(0.0);
                anchor.props.space_after = Some(0.0);
                let id = doc.add_part(PartKind::Header, vec![para_block(anchor)]);
                *slot = Some(id);
                *inherited = Some(id);
                used.insert(id, true);
            }
        }
        let section = if index == last {
            &mut doc.last_section
        } else {
            doc.section_mut(end)
        };
        section.headers = slots;
    }
    used
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Storage, editor_session};
    use std::path::Path;

    fn reopen(doc: &Document, path: &Path) -> anyhow::Result<Document> {
        Storage::default().save(path, doc, true)?;
        let (_, doc) = Storage::open(path, std::fs::read(path)?)?;
        Ok(doc)
    }

    #[test]
    fn custom_text_watermark_preserves_header_through_save_remove_and_undo() -> anyhow::Result<()> {
        let mut doc = Document::from_text("Body text");
        let header = doc.add_part(
            PartKind::Header,
            vec![para_block(
                Paragraph::with_text("An existing header", CharProps::default()).styled("Header"),
            )],
        );
        doc.last_section.headers.default = Some(header);
        let mut session = editor_session(doc);
        let selection = session.sel.clone();
        session.run(TEXT, &json!({
            "text":"WORKING COPY","font":"Arial","color":"8C4967","diagonal":false,"semitransparent":false,"size":34
        }))?;
        let path = tempfile::tempdir()?;
        let recovered = reopen(&session.doc, &path.path().join("text.docx"))?;
        let watermark = recovered.settings.watermark.unwrap();
        assert_eq!(watermark.typography.text, "WORKING COPY");
        assert_eq!(watermark.typography.font, "Arial");
        assert_eq!(watermark.ink.color, Rgb(0x8c, 0x49, 0x67));
        assert!(!watermark.placement.diagonal);
        assert!(!watermark.ink.semitransparent);
        assert_eq!(watermark.placement.size.unwrap()[1], 34.0);

        session.run(REMOVE, &json!({}))?;
        assert!(session.doc.settings.watermark.is_none());
        assert_eq!(
            session.doc.plain_text(StoryRef::part(header)),
            "An existing header"
        );
        session.run("edit.undo", &json!({}))?;
        assert_eq!(session.sel, selection);
        assert_eq!(
            session.doc.settings.watermark.unwrap().typography.text,
            "WORKING COPY"
        );
        Ok(())
    }

    #[test]
    fn picture_watermark_applies_in_each_header_reopens_editably_and_removes_cleanly()
    -> anyhow::Result<()> {
        let mut doc = Document::from_text("Body text");
        let existing = doc.add_part(
            PartKind::Header,
            vec![para_block(
                Paragraph::with_text("An existing header", CharProps::default()).styled("Header"),
            )],
        );
        doc.last_section.headers.default = Some(existing);
        doc.last_section.title_page = true;
        doc.settings.even_odd_headers = true;
        let mut session = editor_session(doc);
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("watermark.png");
        image::RgbaImage::from_pixel(120, 80, image::Rgba([20, 40, 60, 255])).save(&path)?;
        session.run(PICTURE, &json!({"path":path,"scale":80,"washout":true}))?;
        assert_eq!(referenced_headers(&session.doc).len(), 3);
        assert_eq!(session.doc.plain_text(StoryRef::Body), "Body text");
        for id in referenced_headers(&session.doc) {
            let at = session.doc.start_of(StoryRef::part(id));
            let object = session
                .doc
                .para_at(&at)
                .and_then(|p| p.object_at(0))
                .unwrap();
            assert!(is_picture_watermark(object));
        }
        assert!(
            session
                .doc
                .plain_text(StoryRef::part(existing))
                .contains("An existing header")
        );

        let recovered = reopen(&session.doc, &folder.path().join("picture.docx"))?;
        let options = picture_options(&recovered).expect("picture watermark survives DOCX");
        assert_eq!(options.scale, Some(80.));
        assert!(options.washout);
        let default_header = recovered.last_section.headers.default.unwrap();
        let at = recovered.start_of(StoryRef::part(default_header));
        let InlineObject::Image { float, .. } =
            recovered.para_at(&at).unwrap().object_at(0).unwrap()
        else {
            panic!("missing picture")
        };
        assert_eq!(float.wrap, Wrap::BehindText);
        assert!(float.alt.decorative);
        assert_eq!(float.alt.title, TITLE);
        let mut reopened = editor_session(recovered);
        reopened.run(PICTURE, &json!({"scale":50,"washout":false}))?;
        assert_eq!(picture_options(&reopened.doc).unwrap().scale, Some(50.));
        assert!(!picture_options(&reopened.doc).unwrap().washout);
        reopened.run(REMOVE, &json!({}))?;
        assert!(picture_options(&reopened.doc).is_none());
        assert_eq!(
            reopened.doc.plain_text(StoryRef::part(default_header)),
            "An existing header"
        );
        reopened.run("edit.undo", &json!({}))?;
        assert!(picture_options(&reopened.doc).is_some());
        Ok(())
    }
    #[test]
    fn removing_a_picture_watermark_detaches_only_its_synthetic_headers() -> anyhow::Result<()> {
        let mut doc = Document::from_text("Body");
        let existing = doc.add_part(
            PartKind::Header,
            vec![para_block(Paragraph::new().styled("Header"))],
        );
        doc.last_section.headers.default = Some(existing);
        doc.settings.even_odd_headers = true;
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("picture.png");
        image::RgbaImage::from_pixel(4, 4, image::Rgba([10, 20, 30, 255])).save(&path)?;
        let mut session = editor_session(doc);
        session.run(PICTURE, &json!({"path":path}))?;
        let even = session.doc.last_section.headers.even.unwrap();
        session.run(REMOVE, &json!({}))?;
        assert!(!session.doc.parts.contains_key(&even));
        assert_eq!(session.doc.last_section.headers.even, None);
        assert_eq!(session.doc.last_section.headers.default, Some(existing));
        assert!(session.doc.parts.contains_key(&existing));
        Ok(())
    }

    #[test]
    fn word_vml_picture_id_recognizes_unwashed_watermark_and_leaves_regular_header_pictures()
    -> anyhow::Result<()> {
        use std::io::{Cursor, Read, Write};
        use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

        let folder = tempfile::tempdir()?;
        let png = folder.path().join("image.png");
        image::RgbaImage::from_pixel(30, 18, image::Rgba([10, 20, 30, 255])).save(&png)?;
        let mut session = editor_session(Document::from_text("Body"));
        session.run(PICTURE, &json!({"path":png, "washout":false}))?;
        let story = StoryRef::part(session.doc.last_section.headers.default.unwrap());
        let at = session.doc.start_of(story);
        let mut picture = session
            .doc
            .para_at(&at)
            .unwrap()
            .object_at(0)
            .unwrap()
            .clone();
        image::RgbaImage::from_pixel(40, 18, image::Rgba([80, 90, 30, 255])).save(&png)?;
        let media_key = session.doc.add_media(std::fs::read(png)?, "png");
        if let InlineObject::Image {
            float, media, fx, ..
        } = &mut picture
        {
            float.alt = AltText::default();
            *media = media_key;
            // This used to be mistaken for a watermark, since it is centered and washed out.
            *fx = WASHOUT;
        }
        session.doc.insert_object(
            &Pos {
                off: OBJ.len_utf8(),
                ..at
            },
            picture,
            &CharProps::default(),
        )?;
        let path = folder.path().join("drawingml.docx");

        let bytes = skaf_docs_engine::io::save_bytes("drawingml.docx", &session.doc)
            .map_err(anyhow::Error::msg)?;
        let mut original = ZipArchive::new(Cursor::new(bytes))?;
        let mut edited = ZipWriter::new(Cursor::new(Vec::new()));
        let mut found = false;
        for i in 0..original.len() {
            let mut part = original.by_index(i)?;
            let name = part.name()?.to_string();
            if name.starts_with("word/header") && name.ends_with(".xml") {
                let mut header = String::new();
                part.read_to_string(&mut header)?;
                let start = header.find("<w:drawing").unwrap();
                let end =
                    header[start..].find("</w:drawing>").unwrap() + start + "</w:drawing>".len();
                let dra = &header[start..end];
                let prefix = r#"r:embed=""#;
                let at = dra.find(prefix).unwrap() + prefix.len();
                let rid = &dra[at..at + dra[at..].find('"').unwrap()];
                let vml = format!(
                    r#"<w:pict><v:shape xmlns:v="urn:schemas-microsoft-com:vml" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" id="WordPictureWatermark123" style="position:absolute;width:22.5pt;height:13.5pt;z-index:-1;mso-position-horizontal:center;mso-position-horizontal-relative:margin;mso-position-vertical:center;mso-position-vertical-relative:margin"><v:imagedata r:id="{rid}"/></v:shape></w:pict>"#
                );
                header.replace_range(start..end, &vml);
                edited.start_file(name, SimpleFileOptions::default())?;
                edited.write_all(header.as_bytes())?;
                found = true;
            } else {
                edited.raw_copy_file(part)?;
            }
        }
        assert!(found, "missing test header");
        let bytes = edited.finish()?.into_inner();
        let (_, mut imported) = Storage::open(&path, bytes.clone())?;
        identify_imported(&mut imported, &bytes);
        assert!(picture_options(&imported).is_some_and(|options| !options.washout));
        let mut imported = editor_session(imported);
        imported.run(REMOVE, &json!({}))?;
        assert!(picture_options(&imported.doc).is_none());
        let story = StoryRef::part(imported.doc.last_section.headers.default.unwrap());
        let at = imported.doc.start_of(story);
        let objects = &imported.doc.para_at(&at).unwrap().objects;
        assert!(matches!(objects.as_slice(), [InlineObject::Image { fx, .. }] if *fx == WASHOUT));
        Ok(())
    }
}
