//! Inline object boundaries and line breaks beside the next word.
use super::*;
use crate::para::{ClKind, Cluster, ParaLayout, glue_objects};

fn photograph(width: f32, height: f32) -> InlineObject {
    picture(width, height, Default::default())
}

pub(super) fn lines(text: &str, images: &[(usize, f32, f32)], column: Option<f32>) -> Vec<String> {
    let images = images.iter().map(|&(offset, w, h)| (offset, photograph(w, h)));
    cluster_kinds(&paragraph(text, images, column))
}

fn paragraph<I>(text: &str, fixtures: I, width: Option<f32>) -> Arc<ParaLayout>
where
    I: IntoIterator<Item = (usize, InlineObject)>,
    I::IntoIter: DoubleEndedIterator,
{
    let mut document = Document::from_text(text);
    if let Some(width) = width {
        let page = &mut document.last_section;
        page.page_w = page.margin_left + width + page.margin_right;
    }
    for (offset, object) in fixtures.into_iter().rev() {
        document.insert_object(&Pos::body(0, offset), object, &Default::default()).unwrap();
    }
    let layout = lay(&document);
    layout.pages[0]
        .items
        .iter()
        .find_map(|item| match item {
            Placed::Lines { para, .. } => Some(Arc::clone(para)),
            _ => None,
        })
        .expect("the body has a paragraph")
}

fn cluster_kinds(para: &ParaLayout) -> Vec<String> {
    let mut output = Vec::new();
    for line in &para.lines {
        let mut encoded = String::new();
        for cluster in &para.clusters[line.c0..line.c1] {
            if let Some(c) = match cluster.kind {
                ClKind::Object(_) => Some('O'),
                ClKind::Text => Some('T'),
                ClKind::Space => Some('_'),
                ClKind::Marker => Some('m'),
                _ => None,
            } {
                encoded.push(c);
            }
        }
        output.push(encoded);
    }
    output
}

#[test]
fn text_continues_on_the_same_line_as_a_picture_when_a_word_exceeds_the_column() {
    let sample = "qwertyuiop".repeat(60);
    let rows = lines(&sample, &[(0, 200., 50.)], Some(400.));
    assert_eq!(rows[0].strip_prefix('O'), Some("T".repeat(31).as_str()));
    assert!(rows[1..].iter().all(|line| line.bytes().all(|kind| kind == b'T')));
    assert_eq!(rows.iter().map(String::len).collect::<Vec<_>>(), [32, 61, 62, 62, 62, 62, 61, 61, 62, 62, 14]);
}

#[test]
fn pictures_wrap_with_words_only_where_no_space_separates_them() {
    for (text, first, second_w, second_h, expected) in [
        (" Glued", 150., 40., 20., ["O_", "OTTTTT"]),
        ("  Glued", 150., 40., 20., ["O_O_", "TTTTT"]),
        (" Glued", 150., 40., 0., ["O_", "OTTTTT"]),
        (" Glued", 175., 0., 20., ["O_", "OTTTTT"]),
    ] {
        assert_eq!(lines(text, &[(0, first, 20.), (1, second_w, second_h)], Some(200.)), expected);
    }
}

#[test]
fn a_zero_width_bookmark_neither_unlinks_the_word_nor_inserts_a_break() {
    let bookmark = || InlineObject::BookmarkStart { name: "heading".into() };
    let items = [(0, photograph(150., 20.)), (1, photograph(40., 20.)), (1, bookmark())];
    assert_eq!(cluster_kinds(&paragraph(" Glued", items, Some(200.))), ["O_", "OmTTTTT"]);
    let line = paragraph("Word", [(0, photograph(40., 20.)), (0, bookmark())], None);
    let [object, marker, word, ..] = line.clusters.as_slice() else { panic!("missing line clusters") };
    assert!(matches!(object.kind, ClKind::Object(_)) && matches!(marker.kind, ClKind::Marker) && matches!(word.kind, ClKind::Text));
    assert!([object, marker, word].into_iter().all(|cluster| !cluster.break_after));
}

#[test]
fn an_invisible_picture_does_not_drag_the_following_word_to_the_next_line() {
    let hidden = skaf_docs_model::para::Float { hidden: true, ..Default::default() };
    let fixtures = [(0, photograph(175., 20.)), (1, picture(40., 20., hidden))];
    assert_eq!(cluster_kinds(&paragraph(" Glued", fixtures, Some(200.))), ["O_O", "TTTTT"]);
}

fn synthetic(index: usize, shape: u8) -> Cluster {
    let (kind, adv, height) = match shape {
        b'm' => (ClKind::Marker, 0., 0.),
        b'T' => (ClKind::Text, 6., 0.),
        b'_' => (ClKind::Space, 3., 0.),
        object => (ClKind::Object(index), if matches!(object, b'O' | b'w') { 20. } else { 0. }, if matches!(object, b'O' | b'h') { 20. } else { 0. }),
    };
    Cluster {
        kind,
        adv,
        obj_h: height,
        start: index,
        end: index + 1,
        break_after: true,
        style: 0,
        g0: 0,
        g1: 0,
        obj_d: 0.,
        run_h: 0.,
        dot: false,
        kern: 0.,
        font_notice: 0,
    }
}

#[test]
fn box_and_marker_runs_keep_only_the_expected_breakpoints() {
    for (input, expected) in [
        ("OmT", "--|"),
        ("OOT", "--|"),
        ("OmOmT", "----|"),
        ("wT", "-|"),
        ("hT", "-|"),
        ("whT", "--|"),
        ("zT", "||"),
        ("OzOT", "||-|"),
        ("O_OT", "||-|"),
        ("mOT", "|-|"),
        ("OO_", "|||"),
        ("TOT", "|-|"),
    ] {
        let mut fragments: Vec<_> = input.bytes().enumerate().map(|(i, ch)| synthetic(i, ch)).collect();
        glue_objects(&mut fragments);
        let actual: String = fragments.into_iter().map(|cluster| if cluster.break_after { '|' } else { '-' }).collect();
        assert_eq!(actual, expected, "{input}");
    }
}
