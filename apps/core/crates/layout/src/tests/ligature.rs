//! A shaped ligature can have multiple caret stops. A grapheme has only its boundary stops.

use super::lay as render;
use crate::para::ClKind;
use crate::*;
use document::Pos;
use document::para::{InlineObject, OBJ};
use document::props::{Align, CharProps};

const SERIF: &str = "Source Serif 4";
const SANS: &str = "Source Sans 3";
const EMOJI: &str = "x👩‍💻y";

fn first(layout: &DocLayout) -> &ParaLayout {
    layout
        .pages
        .iter()
        .flat_map(|page| &page.items)
        .find_map(|item| match item {
            Placed::Lines { story: StoryRef::Body, para, .. } => Some(para.as_ref()),
            _ => None,
        })
        .unwrap()
}

fn text_props(doc: &mut Document, bytes: std::ops::Range<usize>, edit: impl Fn(&mut CharProps)) {
    doc.format_range(&Pos::body(0, bytes.start), &Pos::body(0, bytes.end), &edit).unwrap();
}

fn in_serif(text: &str) -> Document {
    let mut doc = Document::from_text(text);
    text_props(&mut doc, 0..text.len(), |props| props.font = Some(SERIF.into()));
    doc
}

fn positions(layout: &DocLayout, offsets: &[usize]) -> Vec<f32> {
    offsets.iter().map(|&off| layout.caret(&Pos::body(0, off)).unwrap().x).collect()
}

fn close(value: f32, expected: f32) {
    assert!((value - expected).abs() < 0.05, "expected {expected} but got {value}");
}

fn is_ligature(para: &ParaLayout) -> bool {
    para.clusters.len() >= 2 && para.clusters[0].g1 > para.clusters[0].g0 && para.glyphs.len() < para.clusters.len()
}

#[test]
fn latin_ligature_has_a_stop_for_each_letter_with_character_spacing() {
    let plain = render(&in_serif("fi"));
    assert!(is_ligature(first(&plain)));
    let before = positions(&plain, &[0, 1, 2]);
    close(before[1] - before[0], before[2] - before[1]);
    let plain_width = before[2] - before[0];

    for (text, spacing) in [("fi", None), ("fi", Some(3.0)), ("fi", Some(-0.5)), ("ffi", None)] {
        let mut doc = in_serif(text);
        text_props(&mut doc, 0..text.len(), |props| props.spacing = spacing);
        let laid = render(&doc);
        assert!(is_ligature(first(&laid)), "{text} {spacing:?}");
        let offsets: Vec<_> = (0..=text.len()).collect();
        let stops = positions(&laid, &offsets);
        assert!(stops.windows(2).all(|window| window[0] < window[1]), "{text} {stops:?}");
        if let Some(extra) = spacing {
            close(stops[text.len()] - stops[0], plain_width + 2.0 * extra);
        }
    }
}

#[test]
fn click_and_selection_use_the_same_interior_stop() {
    let doc = in_serif("fi");
    let laid = render(&doc);
    let stops = positions(&laid, &[0, 1, 2]);
    let caret = laid.caret(&Pos::body(0, 1)).unwrap();
    for (index, delta, expected) in [(0, 0.2, 0), (1, -0.2, 1), (1, 0.2, 1), (2, -0.2, 2)] {
        let hit = laid.hit(caret.page, stops[index] + delta, caret.top + caret.height / 2.0, StoryRef::Body).unwrap();
        assert_eq!(hit.off, expected);
    }
    let selection = laid.selection_rects(&doc, &Pos::body(0, 0), &Pos::body(0, 1), 0);
    let (_, rectangle) = selection[0];
    close(rectangle.x, stops[0]);
    close(rectangle.x + rectangle.w, stops[1]);
    assert!(rectangle.x + rectangle.w < stops[2] - 0.05);
}

#[test]
fn right_to_left_ligature_keeps_even_stops_and_a_left_aligned_origin() {
    let mut doc = Document::from_text("لا");
    for family in ["Noto Sans Arabic", "Noto Kufi Arabic", "Amiri", "Scheherazade New", "DejaVu Sans", "Arial", "Geeza Pro", "Tahoma"] {
        text_props(&mut doc, 0..4, |props| {
            props.font = Some(family.into());
            props.font_cs = Some(family.into());
        });
        let laid = render(&doc);
        let para = first(&laid);
        if !para.styles.iter().any(|style| style.face.family == family) || !para.clusters.iter().map(|c| c.g1.saturating_sub(c.g0)).eq([1, 0]) {
            continue;
        }

        let stops = positions(&laid, &[0, 2, 4]);
        assert!(stops.windows(2).all(|window| window[0] > window[1]), "{family} {stops:?}");
        close(stops[0] - stops[1], stops[1] - stops[2]);
        let line = &para.lines[0];
        let leftmost = (line.c0..line.c1).filter_map(|index| line.cl_left(index)).min_by(f32::total_cmp).unwrap();
        let glyph = &para.glyphs[para.clusters[0].g0 as usize];
        close(line.cl_left(0).unwrap() + glyph.offset[0], leftmost);
        return;
    }
    eprintln!("No available font shapes lam-alef as one glyph.");
}

#[test]
fn grapheme_interiors_do_not_offer_a_caret_stop() {
    for (text, interior) in [("fi\u{301}", &[2][..]), ("a👩‍💻b", &[5, 8][..]), ("क्ष", &[3, 6][..])] {
        let rendered = render(&in_serif(text));
        let offsets = first(&rendered).line_offsets(0);
        assert!(interior.iter().all(|i| !offsets.contains(i)), "{text} {offsets:?}");
    }
    let laid = render(&Document::from_text("a👩‍💻b"));
    assert!(positions(&laid, &[0, 1, 12, 13]).windows(2).all(|window| window[0] < window[1]));
}

#[test]
fn emergency_wrap_and_discretionary_hyphens_preserve_ligatures() {
    for suffix in ["ffi", "f\u{ad}f\u{ad}i"] {
        let mut saw_ligature = false;
        for prefix_length in 0..24 {
            let mut doc = in_serif(&format!("{}{suffix}", "x".repeat(prefix_length)));
            doc.last_section.margin_left = 250.0;
            doc.last_section.margin_right = 250.0;
            let laid = render(&doc);
            let para = first(&laid);
            saw_ligature |= para.glyphs.len() < para.clusters.len();
            for line in para.lines.iter().filter(|line| line.c1 > line.c0) {
                if let Some(next) = para.clusters.get(line.c1) {
                    assert!(next.kind != ClKind::Text || next.g1 > next.g0, "{suffix} {prefix_length}: line ends at {}", line.c1);
                }
            }
        }
        if suffix == "ffi" {
            assert!(saw_ligature);
        }
    }
}

struct Grapheme {
    text: &'static str,
    inner: usize,
    end: usize,
    second_face: &'static str,
}

const GRAPHEMES: &[Grapheme] =
    &[Grapheme { text: EMOJI, inner: 8, end: 12, second_face: SANS }, Grapheme { text: "xa\u{301}b", inner: 2, end: 4, second_face: SERIF }];

impl Grapheme {
    fn document(&self, rtl: bool) -> Document {
        let mut doc = Document::from_text(self.text);
        text_props(&mut doc, 0..self.text.len(), |props| {
            props.font = Some(SANS.into());
            props.size = Some(24.0);
        });
        text_props(&mut doc, self.inner..self.end, |props| {
            props.font = Some(self.second_face.into());
            props.size = Some(48.0);
        });
        doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().props.bidi = Some(rtl);
        doc
    }

    fn assert_drawn(&self, para: &ParaLayout, rtl: bool) {
        if rtl {
            assert!(para.lines.iter().any(|line| !line.vis.is_empty()));
        }
        if self.second_face == SANS {
            let sizes: Vec<_> =
                para.clusters.iter().filter(|c| c.start >= 1 && c.end <= self.end).map(|c| para.styles[c.style as usize].size).collect();
            for size in [24.0, 48.0] {
                assert!(sizes.contains(&size), "{sizes:?}");
            }
        } else {
            for (start, expected) in [(1, SANS), (self.inner, self.second_face)] {
                let cluster = para.clusters.iter().find(|c| c.start == start).unwrap();
                assert_eq!(para.styles[cluster.style as usize].face.family, expected);
                assert!(cluster.g1 > cluster.g0);
            }
        }
    }
}

fn each_line_sample(para: &ParaLayout, subdivisions: usize) -> impl Iterator<Item = (usize, usize)> {
    para.lines.iter().enumerate().flat_map(move |(index, line)| {
        let visual_min = (line.c0..line.c1).filter_map(|cluster| line.cl_left(cluster)).fold(line.left, f32::min);
        let visual_max = (line.c0..line.c1).filter_map(|cluster| line.cl_right(cluster)).fold(line.right, f32::max);
        (0..=subdivisions).map(move |position| {
            let ratio = position as f32 / subdivisions as f32;
            let offset = para.off_at_x(index, visual_min + ratio * (visual_max - visual_min));
            (index, offset)
        })
    })
}

#[test]
fn styled_graphemes_keep_drawing_pieces_and_atomic_editing_edges() {
    for sample in GRAPHEMES {
        for rtl in [false, true] {
            let mut doc = sample.document(rtl);
            let nominal_width = doc.last_section.text_width();
            for width in [nominal_width, 18.0, 32.0, 48.0, 96.0] {
                doc.last_section.page_w = doc.last_section.margin_left + width + doc.last_section.margin_right;
                let laid = render(&doc);
                let para = first(&laid);
                if width == nominal_width {
                    sample.assert_drawn(para, rtl);
                }
                if width <= 18.01 {
                    assert!(para.lines.len() > 1);
                }
                assert!(para.clusters.iter().any(|cluster| cluster.start == sample.inner));
                let line = para.line_of(1);
                assert_eq!(para.x_of(line, sample.inner), para.x_of(line, 1));

                let edges = [0, 1, sample.end, sample.text.len()];
                let all_stops: std::collections::BTreeSet<_> = (0..para.lines.len()).flat_map(|index| para.line_offsets(index)).collect();
                assert!(all_stops.into_iter().eq(edges), "width {width} rtl {rtl}");
                for line in &para.lines {
                    assert!(edges.contains(&line.start) && edges.contains(&line.stop), "{line:?}");
                }
                for (line, offset) in each_line_sample(para, 128) {
                    assert!(edges.contains(&offset), "width {width} rtl {rtl} line {line} offset {offset}");
                }

                let marked = laid.selection_rects(&doc, &Pos::body(0, 1), &Pos::body(0, sample.end), 0);
                let width: f32 = marked.iter().map(|(_, rect)| rect.w).sum();
                assert!(width > 0.0);
                close(width, (para.x_of(line, sample.end).unwrap() - para.x_of(line, 1).unwrap()).abs());
            }
        }
    }
}

fn counts_without_markers(para: &ParaLayout) -> Vec<usize> {
    para.lines.iter().map(|line| para.clusters[line.c0..line.c1].iter().filter(|c| c.kind != ClKind::Marker).count()).collect()
}

#[test]
fn inline_markers_do_not_move_or_split_a_styled_grapheme() {
    for rtl in [false, true] {
        for width in [18.0, 32.0, 48.0, 180.0] {
            let mut document = GRAPHEMES[0].document(rtl);
            document.last_section.page_w = 144.0 + width;
            document.para_mut(StoryRef::Body, &Path::top(0)).unwrap().props.align = Some(Align::Justify);
            let plain = counts_without_markers(first(&render(&document)));
            if width == 18.0 {
                assert!(plain.len() > 1);
            }

            for (at, marker) in [
                (13, InlineObject::BookmarkStart { name: "emoji bookmark".into() }),
                (12, InlineObject::CommentStart { id: 7 }),
                (1, InlineObject::ControlStart { control: Box::default() }),
                (0, InlineObject::FieldStart { form: String::new(), instr: "PAGE".into(), locked: false, dirty: false }),
            ] {
                document.insert_object(&Pos::body(0, at), marker, &CharProps::default()).unwrap();
            }
            let laid = render(&document);
            let para = first(&laid);
            let p = document.para(StoryRef::Body, &Path::top(0)).unwrap();
            let (mut clean, mut clean_to_rendered, mut markers) = (String::new(), Vec::new(), Vec::new());
            let allowed_edges = [0, 1, 12, 13];
            for (byte, character) in p.text.char_indices() {
                if character == OBJ {
                    assert!(allowed_edges.contains(&clean.len()), "marker between grapheme edges");
                    markers.push(byte);
                } else {
                    clean_to_rendered.push((clean.len(), byte));
                    clean.push(character);
                }
            }
            clean_to_rendered.push((clean.len(), p.text.len()));
            assert_eq!(clean, EMOJI);
            assert_eq!(markers.len(), 4);
            assert_eq!(para.clusters.iter().filter(|cluster| cluster.kind == ClKind::Marker).count(), 4);

            let mut allowed = markers;
            let mut interior = Vec::new();
            for &(offset, byte) in &clean_to_rendered {
                if allowed_edges.contains(&offset) {
                    allowed.push(byte);
                } else {
                    interior.push(byte);
                }
            }
            let rendered_byte = |clean_offset| clean_to_rendered.iter().find(|&&(offset, _)| offset == clean_offset).unwrap().1;
            let start = rendered_byte(1);
            let inner = rendered_byte(8);
            assert!(interior.contains(&inner));
            assert!(para.clusters.iter().any(|cluster| cluster.start == inner));

            let marked_line_counts = counts_without_markers(para);
            assert_eq!(marked_line_counts, plain, "width {width} rtl {rtl}");
            assert!(marked_line_counts.iter().all(|&count| count > 0));
            for (number, line) in para.lines.iter().enumerate() {
                let boundaries = [line.start, line.stop].into_iter().chain(para.line_offsets(number));
                for offset in boundaries {
                    assert!(!interior.contains(&offset) && allowed.contains(&offset), "width {width} rtl {rtl} line {number} offset {offset}");
                }
            }
            for (line, offset) in each_line_sample(para, 64) {
                assert!(!interior.contains(&offset), "width {width} rtl {rtl} line {line} offset {offset}");
            }
            assert_eq!(para.x_of(para.line_of(start), inner).unwrap(), para.x_of(para.line_of(start), start).unwrap());
        }
    }
}
