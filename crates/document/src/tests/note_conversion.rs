//! Conversion must only change references for existing notes, including in cells and parts.
use super::*;
use crate::para::{InlineObject, NoteKind, OBJ};

const FOOT: &str = "FootnoteReference";
const END: &str = "EndnoteReference";

fn marker(id: u32, end: bool) -> InlineObject {
    InlineObject::NoteRef { kind: if end { NoteKind::Endnote } else { NoteKind::Footnote }, id, custom: "*".into() }
}
fn run(bytes: usize, style: &str) -> Run {
    let mut run = Run::new(bytes, CharProps::default());
    run.props.italic = Some(true);
    run.props.style = Some(style.to_owned());
    run
}
fn add(doc: &mut Document, kind: PartKind, style: &str) -> u32 {
    let mut body = Paragraph::with_text("Notes — 注", Default::default()).styled(style);
    body.mark.style = Some(style.into());
    doc.add_part(kind, vec![para_block(body)])
}

#[test]
fn notes_across_multiple_stories_follow_each_conversion_direction() {
    for (f, e) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut doc = Document::new();
        let foot = add(&mut doc, PartKind::Footnote, "FootnoteText");
        let end = add(&mut doc, PartKind::Endnote, "EndnoteText");
        let mut para = Paragraph::new();
        para.text = format!("è{OBJ}{OBJ}字{OBJ}{OBJ}");
        para.objects = vec![
            marker(foot, false),
            InlineObject::BookmarkStart { name: "mark".into() },
            marker(end, true),
            marker(999, false),
            marker(foot, false),
        ];
        para.runs = [FOOT, FOOT, FOOT, END, END, FOOT].into_iter().enumerate().map(|(i, s)| run(if i == 0 { 2 } else { 3 }, s)).collect();
        let shared = para_block(para.clone());
        let mut table = Table::new(1, 1, 240.);
        table.rows[0].cells[0].blocks = vec![shared.clone()];
        doc.body = vec![shared.clone(), Arc::new(Block::Grid(table))];
        let mut locations = vec![(StoryRef::Body, Path::top(0)), (StoryRef::Body, Path(vec![1, 0, 0, 0]))];
        for kind in [PartKind::Header, PartKind::TextBox] {
            locations.push((StoryRef::part(doc.add_part(kind, vec![shared.clone()])), Path::top(0)));
        }
        assert_eq!(doc.convert_notes(f, e), usize::from(f) + usize::from(e));
        for (story, path) in locations {
            let current = doc.para(story, &path).unwrap();
            assert_eq!(current.text, para.text);
            let mut expected = para.objects.clone();
            expected[0] = marker(foot, f);
            expected[2] = marker(end, !e);
            expected[4] = marker(foot, f);
            assert_eq!(current.objects, expected);
            let mut runs = para.runs.clone();
            if f {
                runs[1] = run(3, END);
            }
            if e {
                runs[4] = run(3, FOOT);
            }
            assert_eq!(current.runs, runs);
        }
        for (id, endnote) in [(foot, f), (end, !e)] {
            let body = doc.para(StoryRef::part(id), &Path::top(0)).unwrap();
            assert_eq!(body.text, "Notes — 注");
            assert_eq!(body.props.style.as_deref(), Some(if endnote { "EndnoteText" } else { "FootnoteText" }));
            assert_eq!(body.props.style, body.mark.style);
        }
    }
}

#[test]
fn unmatched_objects_and_overflowing_run_lengths() {
    let mut doc = Document::new();
    let id = add(&mut doc, PartKind::Footnote, "FootnoteText");
    let mut p = Paragraph::new();
    p.text = format!("{OBJ}{OBJ}");
    p.objects.push(marker(id, false));
    p.runs = [0, 3, 3, usize::MAX].map(|n| run(n, FOOT)).to_vec();
    doc.body = vec![para_block(p)];
    doc.convert_notes(true, true);
    let p = doc.para(StoryRef::Body, &Path::top(0)).unwrap();
    assert_eq!(p.runs, [run(0, FOOT), run(3, END), run(3, FOOT), run(usize::MAX, FOOT)]);
}

fn reference_work(size: usize) -> u64 {
    let mut doc = Document::new();
    let id = add(&mut doc, PartKind::Footnote, "FootnoteText");
    let mut p = Paragraph::new();
    for _ in 0..size {
        p.text.push(OBJ);
        p.objects.push(marker(id, false));
        p.runs.push(run(OBJ.len_utf8(), FOOT));
    }
    p.text.extend(std::iter::repeat_n('x', size));
    p.runs.extend(std::iter::repeat_with(|| run(1, FOOT)).take(size));
    doc.body = vec![para_block(p)];
    let steps = crate::work::count(|| assert_eq!(doc.convert_notes(true, false), 1));
    let p = doc.para(StoryRef::Body, &Path::top(0)).unwrap();
    for (index, run) in p.runs.iter().enumerate() {
        assert_eq!(run.props.style.as_deref(), Some(if index < size { END } else { FOOT }));
    }
    steps
}

#[test]
fn reference_work_grows_linearly() {
    let small = reference_work(2000);
    let large = reference_work(16000);
    assert!(small > 0 && large <= 12 * small, "{small} -> {large}");
}
