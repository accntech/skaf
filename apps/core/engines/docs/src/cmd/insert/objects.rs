//! Placement of tables and graphic objects from Insert commands.
use super::{
    Block, CharProps, CmdError, CmdResult, Float, InlineObject, Paragraph, PartKind, Path, Pos, Rgb, Selection, Session, ShapeKind, StoryRef, Table,
    Value, Wrap, delete_selection, json, p, para_block, sel_result,
};
use crate::cmd::canvas;
use base64::{Engine, engine::general_purpose::STANDARD};
use document::fill::Fill;
use page_render::icon_lib;

pub const MAX_TABLE_ROWS: usize = 1000;
const IMAGE_BYTES: usize = 200 * 1024 * 1024;

fn column_width(session: &mut Session) -> f32 {
    let section = crate::cmd::page::sect(session);
    if session.sel.drag.end.story != StoryRef::Body {
        return section.text_width();
    }
    let columns = section.column_boxes();
    if columns.len() < 2 {
        return section.text_width();
    }
    let fallback = columns[0].1;
    if columns[1..].iter().all(|&(_, width)| (width - fallback).abs() < 0.01) {
        return fallback;
    }
    // Use the left edge of the containing line even for a right-aligned caret.
    let pos = session.sel.drag.end.clone();
    let layout = if session.view.read_mode || session.view.mode != layout::ViewMode::Print {
        session.output_layout_of(&session.doc, false, false)
    } else {
        session.layout()
    };
    let Some(caret) = layout.caret(&pos) else {
        return fallback;
    };
    let Some(page) = layout.pages.get(caret.page) else {
        return fallback;
    };
    let mut origin = caret.x;
    for element in &page.items {
        if let layout::Placed::Lines { story: StoryRef::Body, path, x, l0, l1, para, .. } = element
            && path == &pos.path
            && (*l0..*l1).contains(&para.line_of(pos.off))
        {
            origin = *x;
            break;
        }
    }
    let edge = origin - page.body.x + 0.5;
    columns.into_iter().filter(|&(left, _)| left <= edge).max_by(|a, b| a.0.total_cmp(&b.0)).map_or(fallback, |(_, width)| width)
}

fn table_location(session: &mut Session, at: &Pos) -> Result<Path, CmdError> {
    if at.off == 0 {
        return Ok(at.path.clone());
    }
    let middle = session.doc.para_at(at).is_some_and(|paragraph| at.off < paragraph.len());
    let after = session.doc.split_paragraph(at)?;
    Ok(if middle { after.paragraph.path } else { at.path.with_last(at.path.last() + 1) })
}

pub(super) fn table(session: &mut Session, args: &Value) -> CmdResult {
    let style = p::str(args, "style")
        .map(|name| session.doc.styles.find(name).map(|style| style.id.clone()).ok_or_else(|| CmdError::Params(format!("no table style `{name}`"))))
        .transpose()?;
    let count = |key, limit| p::u64(args, key).unwrap_or(2).clamp(1, limit) as usize;
    let rtl = session.doc.para_at(&session.sel.drag.end).is_some_and(|para| session.doc.styles.resolve_para(&para.props).bidi);
    let source = session.typing_props();
    // Only font, language and proofing defaults follow the insertion point.
    let mark = CharProps {
        font: source.font,
        font_ea: source.font_ea,
        font_cs: source.font_cs,
        font_ea_theme: source.font_ea_theme,
        size: source.size,
        size_cs: source.size_cs,
        lang: source.lang,
        lang_ea: source.lang_ea,
        lang_bidi: source.lang_bidi,
        no_proof: source.no_proof,
        ..Default::default()
    };
    let pos = delete_selection(session)?;
    session.touch();
    let mut grid = Table::new(count("rows", MAX_TABLE_ROWS as u64), count("cols", 63), column_width(session));
    grid.props.style = style.or(grid.props.style);
    grid.props.bidi_visual = rtl;
    if mark != CharProps::default() {
        for row in &mut grid.rows {
            for cell in &mut row.cells {
                if let Some(first) = cell.blocks.first_mut()
                    && let Block::Text(para) = std::sync::Arc::make_mut(first)
                {
                    para.mark.clone_from(&mark);
                }
            }
        }
    }
    let path = table_location(session, &pos)?;
    let next = path.with_last(path.last() + 1);
    session.doc.insert_block(pos.story, &path, Block::Grid(grid))?;
    if session.doc.block(pos.story, &next).is_none() {
        session.doc.insert_block(pos.story, &next, Block::Text(Paragraph::new()))?;
    }
    let mut cell = path.clone();
    cell.0.extend_from_slice(&[0; 3]);
    session.sel = Selection::caret(Pos::new(pos.story, cell, 0));
    Ok(json!({"table":path.0}))
}

pub fn base64_encode(data: &[u8]) -> String {
    STANDARD.encode(data)
}

pub fn base64_decode(input: &str) -> Option<Vec<u8>> {
    decode_bytes(input, usize::MAX).ok()
}

fn too_large() -> CmdError {
    CmdError::Failed("Use an image no larger than 200 MB.".into())
}
fn decode_bytes(input: &str, limit: usize) -> Result<Vec<u8>, CmdError> {
    use base64::{
        alphabet,
        engine::{GeneralPurpose, general_purpose::NO_PAD},
    };
    const CODEC: GeneralPurpose = GeneralPurpose::new(&alphabet::STANDARD, NO_PAD.with_decode_allow_trailing_bits(true));
    let invalid = || CmdError::Params("The data could not be decoded as base64.".into());
    // Count meaningful symbols without allocating an input-sized normalized string.
    // Historically callers can mix standard and URL-safe alphabets and omit padding.
    let mut count = 0usize;
    let mut standard = true;
    for byte in input.bytes() {
        standard &= !matches!(byte, b'-' | b'_');
        match byte {
            b'=' | b' ' | b'\r' | b'\n' | b'\t' => continue,
            b'+' | b'-' | b'/' | b'_' | b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z' => count += 1,
            _ => return Err(invalid()),
        }
    }
    let len = count / 4 * 3 + (count % 4).saturating_sub(1);
    if len > limit {
        return Err(too_large());
    }
    let mut output = Vec::new();
    output.try_reserve_exact(len).map_err(|_| CmdError::Failed("Cannot allocate decoded data".into()))?;
    if len == 0 {
        return Ok(output);
    }
    // Standard contiguous input can be decoded straight into its final storage.
    let payload = input.trim_end_matches('=');
    if standard && count == payload.len() {
        let complete = count - usize::from(count % 4 == 1);
        output.resize(len, 0);
        let written = CODEC.decode_slice(&payload.as_bytes()[..complete], &mut output).map_err(|_| invalid())?;
        output.truncate(written);
        return Ok(output);
    }
    let mut chunk = [0u8; 4096];
    let mut used = 0;
    for symbol in input.bytes() {
        chunk[used] = match symbol {
            b'-' => b'+',
            b'_' => b'/',
            b'=' | b' ' | b'\t' | b'\n' | b'\r' => continue,
            data => data,
        };
        used += 1;
        if used == chunk.len() {
            CODEC.decode_vec(chunk, &mut output).map_err(|_| invalid())?;
            used = 0;
        }
    }
    // Ignore a trailing six-bit fragment that cannot contribute another byte.
    if used % 4 == 1 {
        used -= 1;
    }
    if used != 0 {
        let mut tail = [0u8; 3072];
        let written = CODEC.decode_slice(&chunk[..used], &mut tail).map_err(|_| invalid())?;
        output.extend_from_slice(&tail[..written]);
    }
    Ok(output)
}

pub(crate) fn image_ext(data: &[u8]) -> &'static str {
    if data.len() < 4 {
        return "png";
    }
    match data {
        [0xff, 0xd8, ..] => "jpeg",
        [b'B', b'M', ..] => "bmp",
        [b'G', b'I', b'F', ..] => "gif",
        [b'I', b'I', 42, 0, ..] | [b'M', b'M', 0, 42, ..] => "tiff",
        [b'R', b'I', b'F', b'F', ..] => "webp",
        _ => "png",
    }
}

pub(crate) fn picture(session: &mut Session, args: &Value) -> CmdResult {
    let data = match (p::str(args, "data"), p::str(args, "path")) {
        (Some(payload), _) => decode_bytes(payload, IMAGE_BYTES)?,
        (_, Some(file)) => crate::io::read_file_capped(file, IMAGE_BYTES as u64, "image").map_err(CmdError::Failed)?,
        _ => {
            session.push_ui_request(json!({"open":"insertPicture"}));
            return sel_result(session);
        }
    };
    embed(session, data, p::f32(args, "width"), p::str(args, "alt").unwrap_or_default(), Float::default())
}

fn dimensions(bytes: &[u8]) -> Result<(f32, f32, &'static str), CmdError> {
    use units::picture::{Refusal, probe};
    if bytes.len() > IMAGE_BYTES {
        return Err(too_large());
    }
    match probe(bytes) {
        Ok(info) => Ok((0.75 * info.width as f32, 0.75 * info.height as f32, image_ext(bytes))),
        Err(Refusal::Unsupported(message)) => Err(CmdError::Failed(message.into())),
        Err(_) => page_render::metafile_size(bytes)
            .ok_or_else(|| CmdError::Failed("Use a supported format (PNG, JPEG, GIF, WebP, BMP, TIFF, WMF, EMF).".into())),
    }
}

pub(super) fn embed(session: &mut Session, data: Vec<u8>, requested: Option<f32>, description: &str, float: Float) -> CmdResult {
    let (width, height, extension) = dimensions(&data)?;
    let room = session.room_at(&session.sel.ordered().0);
    let scale = requested.map_or(1., |points| points.clamp(4., 1584.) / width.max(1.));
    let (mut w, mut h) = (width * scale, height * scale);
    if w > room {
        h *= room / w;
        w = room;
    }
    let media = if float.qr_text.is_some() { session.doc.add_generated_media(data, extension) } else { session.doc.add_media(data, extension) };
    let image = InlineObject::Image {
        alt: description.to_owned(),
        crop: [0.; 4],
        fx: Default::default(),
        ole: None,
        float,
        media: media.clone(),
        w,
        h,
    };
    if canvas::selected_canvas(session).is_some() {
        let member = canvas::add_member(session, image)?;
        return Ok(json!({"media":media,"canvasMember":member}));
    }
    let props = session.typing_props();
    let insertion = delete_selection(session)?;
    session.sel = Selection::caret(session.doc.insert_object(&insertion, image, &props)?);
    Ok(json!({"media":media,"width":w,"height":h}))
}

pub(super) fn icon(session: &mut Session, args: &Value) -> CmdResult {
    let Some(key) = p::str(args, "id") else {
        let category = p::str(args, "category").and_then(icon_lib::Category::parse);
        let matches = icon_lib::search(p::str(args, "query").unwrap_or_default(), category);
        let list: Vec<_> =
            matches.iter().map(|entry| json!({"name":entry.name,"id":entry.id,"keywords":entry.keywords,"category":entry.category.name()})).collect();
        session.push_ui_request(json!({"open":"icons"}));
        return Ok(json!({"icons":list}));
    };
    let entry = icon_lib::find(key).ok_or_else(|| CmdError::Params(format!("no icon {key:?} (insert.icon without an id lists them)")))?;
    let color = p::str(args, "color")
        .map(|s| Rgb::parse(s).ok_or_else(|| CmdError::Params(format!("bad color {s:?}: use RRGGBB"))))
        .transpose()?
        .unwrap_or(Rgb::BLACK);
    let points = p::f32(args, "size").unwrap_or(72.).clamp(4., 1584.);
    let pixels = (points * 300. / 72.).round().clamp(64., 1024.) as u32;
    let data = icon_lib::render(entry, pixels, color).into_png();
    if data.is_empty() {
        return Err(CmdError::Failed("The icon could not be rendered.".into()));
    }
    let mut response = embed(session, data, Some(points), entry.name, Float::default())?;
    response["icon"] = Value::from(entry.id);
    Ok(response)
}

fn drawing(session: &mut Session, args: &Value, story: Option<u32>) -> CmdResult {
    let is_box = story.is_some();
    let kind: ShapeKind = match (story, args.get("kind")) {
        (Some(_), _) => ShapeKind::TextBox,
        (_, Some(value)) => serde::Deserialize::deserialize(value).map_err(|e: serde_json::Error| CmdError::Params(e.to_string()))?,
        _ => ShapeKind::Rectangle,
    };
    let connector = kind.is_connector();
    let (w, h, fill, stroke, stroke_width, wrap, extra) = if is_box {
        let side = |field, default| p::f32(args, field).unwrap_or(default).clamp(18., 2000.);
        (side("width", 144.), side("height", 72.), Some(Rgb::WHITE), Rgb::BLACK, 0.75, Wrap::Inline, Default::default())
    } else {
        let arrow = p::str(args, "arrow").unwrap_or("none");
        if !matches!(arrow, "both" | "start" | "none" | "end") {
            return Err(CmdError::Params(format!("`arrow`: none, start, end or both, not `{arrow}`")));
        }
        let arrows = document::connector::ShapeExtra {
            arrow_end: matches!(arrow, "both" | "end"),
            arrow_start: matches!(arrow, "both" | "start"),
            ..Default::default()
        };
        let width = p::f32(args, "width").unwrap_or(108.).clamp(4., 2000.);
        let default_height = if kind == ShapeKind::Line { 1. } else { 72. };
        let height = p::f32(args, "height").unwrap_or(default_height).clamp(if connector { 0. } else { 1. }, 2000.);
        let paint = p::str(args, "fill").map_or_else(|| (!kind.is_open()).then_some(Rgb(21, 96, 130)), Rgb::parse);
        let border = p::str(args, "stroke").and_then(Rgb::parse).unwrap_or(Rgb(14, 64, 90));
        let placement = if connector { Wrap::InFrontOfText } else { Wrap::Inline };
        (width, height, paint, border, 1., placement, arrows)
    };
    let shape = InlineObject::Shape {
        story,
        extra,
        w,
        h,
        stroke: Some(stroke),
        stroke_width,
        fill: fill.map(Fill::solid),
        kind,
        float: Float { wrap, ..Default::default() },
        effects: Default::default(),
        freeform: None,
    };
    if canvas::selected_canvas(session).is_some() {
        canvas::add_member(session, shape)?;
    } else {
        let props = session.typing_props();
        let anchor = if is_box { delete_selection(session)? } else { session.sel.ordered().1 };
        let focus = session.doc.insert_object(&anchor, shape, &props)?;
        if !is_box {
            session.sel = Selection::new(anchor, focus);
        }
    }
    if let Some(id) = story {
        session.sel = Selection::caret(session.doc.end_of(StoryRef::part(id)));
        Ok(json!({"story":id}))
    } else {
        sel_result(session)
    }
}

pub(super) fn shape(session: &mut Session, args: &Value) -> CmdResult {
    drawing(session, args, None)
}
pub(super) fn text_box(session: &mut Session, args: &Value) -> CmdResult {
    let content = p::str(args, "text").unwrap_or_default();
    let body = para_block(Paragraph::with_text(content, CharProps::default()));
    let story = session.doc.try_add_part(PartKind::TextBox, vec![body])?;
    drawing(session, args, Some(story))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn payload_limit_counts_decoded_bytes() {
        assert_eq!(decode_bytes("YQ==\r\n  ", 1).unwrap(), b"a");
        assert!(decode_bytes("YWI", 1).is_err());
        assert_eq!(decode_bytes(" _-8= ", 2).unwrap(), [255, 239]);
        assert!(base64_decode("w!").is_none());
        for n in [0, 1, 2, 3, 3071, 3072, 3073, 6145] {
            let data = vec![0x7f; n];
            let text = base64_encode(&data);
            assert_eq!(decode_bytes(&text, n).unwrap(), data);
            if n > 0 {
                assert!(decode_bytes(&text, n - 1).is_err());
            }
        }
    }
}
