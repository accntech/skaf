use super::*;
use skaf_docs_model::props::LineSpacing;
use std::fmt::Write;

const ROW_PITCH: f32 = 14.0;
const ROW_SPACING: f32 = 8.0;
const FONT_SIZE: f32 = 12.0;

pub(super) fn pagination_fixture_document(source: &str) -> Document {
    let mut doc = Document::from_text(source);
    in_wrap_test_font(&mut doc);
    Arc::make_mut(&mut doc.styles).default_chr.size = Some(FONT_SIZE);
    for index in 0..doc.body.len() {
        let props = para_props(&mut doc, index);
        props.line_spacing = Some(LineSpacing::fixed(ROW_PITCH));
        props.space_before = Some(0.0);
        props.space_after = Some(ROW_SPACING);
    }
    doc
}

pub(super) fn assert_pagination_fixture_font(view: &DocLayout) {
    let mut checked = false;
    let bundled = include_bytes!("../../../../assets/fonts/SourceSans3-Regular.ttf").as_slice();
    for piece in view.pages.iter().flat_map(|page| &page.items) {
        if let Placed::Lines { para, .. } = piece {
            checked = true;
            for style in &para.styles {
                assert_eq!(style.rc.font, WRAP_TEST_FONT);
                assert_eq!((style.face.family.as_str(), style.face.style.as_str(), style.size), (WRAP_TEST_FONT, "Regular", FONT_SIZE));
                assert_eq!(style.face.data().len(), bundled.len());
                assert!(style.face.data() == bundled, "fixture did not use the bundled font bytes");
            }
        }
    }
    assert!(checked, "no fixture paragraph was laid out");
}

pub(super) fn pagination_filler_leaving(room: f32) -> Document {
    const FILLER: usize = 22;
    let text = (1..=FILLER).map(|i| format!("Filler {i}")).collect::<Vec<_>>().join("\n");
    let mut doc = pagination_fixture_document(&text);
    let used = FILLER as f32 * ROW_PITCH + (FILLER - 1) as f32 * ROW_SPACING;
    let gap = doc.last_section.text_height() - room - used;
    assert!(gap >= ROW_SPACING);
    para_props(&mut doc, FILLER - 1).space_after = Some(gap);
    let view = lay(&doc);
    assert_pagination_fixture_font(&view);
    assert_eq!(view.pages.len(), 1);
    let page = &view.pages[0];
    let mut count = 0;
    let mut measured = None;
    for piece in &page.items {
        if let Placed::Lines { story: StoryRef::Body, path, para, y, l0, l1, .. } = piece
            && path.0.len() == 1
        {
            count += 1;
            assert_eq!(l1 - l0, 1, "filler paragraph wraps");
            measured = Some(page.body.bottom() - y - para.height - para.rp.space_after);
        }
    }
    assert_eq!(count, FILLER);
    let space = measured.unwrap();
    assert!((space - room).abs() < 0.02, "requested {room}pt, got {space}");
    assert!(space > 0.0 && (space < 63.6) == (room < 63.6));
    doc
}

fn describe_piece(out: &mut String, doc: Option<&Document>, index: usize, piece: &Placed) {
    match piece {
        Placed::Lines { story, path, para, l0, l1, x, y, turn } => {
            let sample = doc.and_then(|doc| doc.para(*story, path)).map(|text| text.text.chars().take(96).collect::<String>());
            writeln!(out,"  item={index} Lines story={story:?} path={path:?} text={sample:?} xy=({x:.3},{y:.3}) turn={turn:?} lines={l0}..{l1}/{} para_height={:.3} before={:.3} after={:.3} spacing={:?}",
                para.lines.len(),para.height,para.rp.space_before,para.rp.space_after,para.rp.line_spacing).unwrap();
            for at in [Some(*l0), l1.checked_sub(1).filter(|last| last != l0)].into_iter().flatten() {
                if at < *l1
                    && let Some(line) = para.lines.get(at)
                {
                    writeln!(
                        out,
                        "    line={at} bytes={}..{} top={:.3} height={:.3} baseline={:.3} text_asc={:.3} text_desc={:.3} end={:?}",
                        line.start, line.stop, line.top, line.height, line.baseline, line.text_asc, line.text_desc, line.end
                    )
                    .unwrap();
                }
            }
            let mut indices = [0, usize::MAX, usize::MAX, usize::MAX];
            for cluster in &para.clusters {
                let index = cluster.style as usize;
                if index < indices[3] && !indices.contains(&index) {
                    indices[3] = index;
                    indices.sort_unstable();
                }
            }
            for (index, style) in indices.into_iter().filter_map(|i| para.styles.get(i).map(|style| (i, style))) {
                let (ascent, descent) = skaf_docs_fonts::word::line_metrics(&style.face);
                let raw = (ascent + descent) * f64::from(style.size) / style.face.upem;
                writeln!(out,"    style={index} requested={:?} actual={:?}/{:?} face_id={} upem={} size={} word_asc={ascent} word_desc={descent} raw_height_pt={raw:.3} resolved_asc={:.3} resolved_desc={:.3}",
                    style.rc.font,style.face.family,style.face.style,style.face.id(),style.face.upem,style.size,style.ascent,style.descent).unwrap();
            }
        }
        Placed::Cell { rect, table, row, cell, story, clip, .. } => {
            writeln!(out, "  item={index} Cell table={table:?} story={story:?} row={row} cell={cell} rect={rect:?} clip={clip}").unwrap();
        }
        Placed::Object { rect, story, path, off, text_box, .. } => {
            writeln!(out, "  item={index} Object story={story:?} path={path:?} off={off} textbox={text_box:?} rect={rect:?}").unwrap();
        }
        _ => {}
    }
}

pub(super) fn pagination_fixture_diagnostics(label: &str, doc: Option<&Document>, view: &DocLayout) -> String {
    let total = view.pages.len();
    let mut output = format!("\npagination fixture {label}: {total} pages\n");
    for (index, page) in view.pages.iter().take(8).enumerate() {
        let len = page.items.len();
        writeln!(output, "page={index} body={:?} first_block={} floats={:?} items={len}", page.body, page.first_block, page.float_tables).unwrap();
        let mut bottom = None::<(f32, f32)>;
        for piece in &page.items {
            if let Placed::Lines { story: StoryRef::Body, path, para, y, l0, l1, .. } = piece
                && path.0.len() == 1
                && let Some(edge) = item_bottom(*y, para, *l0, *l1)
                && bottom.is_none_or(|(prior, _)| edge > prior)
            {
                bottom = Some((edge, para.rp.space_after));
            }
        }
        if let Some((edge, gap)) = bottom {
            let remaining = page.body.bottom() - edge;
            writeln!(output,"  top-level body text bottom={edge:.3} trailing_space_after={gap:.3} remaining_to_body_bottom={remaining:.3} remaining_after_unadjusted_space={:.3}",remaining-gap).unwrap();
        }
        let prefix = 0..len.min(32);
        let suffix = len.saturating_sub(16).max(prefix.end)..len;
        for item in prefix.chain(suffix) {
            describe_piece(&mut output, doc, item, &page.items[item]);
        }
        if len > 48 {
            writeln!(output, "  omitted {} middle items (first32/last16 retained)", len - 48).unwrap();
        }
    }
    if total > 8 {
        writeln!(output, "omitted {} later pages", total - 8).unwrap();
    }
    output
}
