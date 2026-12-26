use super::*;
use skaf_docs_model::props::{CharProps, PropChange, Rgb, Underline};
use skaf_docs_model::section::{SectionProps, SectionStart};
use skaf_docs_model::{Revision, RevisionKind};

fn draws(doc: &Document, view: &DocLayout, marks: bool, markup: bool) -> Vec<display::Draw> {
    display::page_display(doc, &view.pages[0], &display::DisplayOptions { marks, markup, ..Default::default() })
}

#[test]
fn display_includes_tab_and_paragraph_marks_alongside_underlined_text() {
    crate::test_fonts();
    let mut doc = Document::from_text("First\tSecond");
    doc.format_range(&Pos::body(0, 0), &Pos::body(0, 5), &|style| style.underline = Some(Underline::Single)).unwrap();
    let items = draws(&doc, &lay(&doc), true, false);
    assert!(items.iter().any(|draw| matches!(draw, display::Draw::Glyphs { .. })));
    assert!(items.iter().any(|draw| matches!(draw, display::Draw::Line { .. })));
    for mark in ['¶', '→'] {
        assert!(items.iter().any(|draw| matches!(draw, display::Draw::Mark { ch, .. } if *ch == mark)));
    }
}

#[test]
fn pilcrows_use_their_texts_resolved_face_weight_and_slant() {
    crate::test_fonts();
    let mut doc = Document::from_text("One\nTwo");
    for (block, family) in ["Source Serif 4", "Source Sans 3"].into_iter().enumerate() {
        let format = |style: &mut CharProps| {
            style.font = Some(family.into());
            style.bold = Some(true);
            style.italic = Some(true);
        };
        doc.format_range(&Pos::body(block, 0), &Pos::body(block, 3), &format).unwrap();
        format(&mut doc.para_mut(StoryRef::Body, &Path::top(block)).unwrap().mark);
    }
    let items = draws(&doc, &lay(&doc), true, false);
    let (mut text_faces, mut mark_faces) = (Vec::new(), Vec::new());
    for draw in items {
        match draw {
            display::Draw::Glyphs { face, synth_bold, synth_italic, .. } => text_faces.push(Some((face.id(), synth_bold, synth_italic))),
            display::Draw::Mark { ch: '¶', font, .. } => {
                mark_faces.push(font.map(|resolved| (resolved.face.id(), resolved.simulated_bold(), resolved.simulated_italic())))
            }
            _ => {}
        }
    }
    assert_eq!(text_faces.len(), 2);
    assert_ne!(text_faces[0].unwrap().0, text_faces[1].unwrap().0);
    assert_eq!(mark_faces, text_faces);
}

#[test]
fn a_cached_empty_paragraph_updates_its_pilcrows_font_after_reformatting() {
    crate::test_fonts();
    let mut doc = Document::from_text("X\n\nY");
    let face_ids = |doc: &Document, view: &DocLayout| {
        draws(doc, view, true, false)
            .into_iter()
            .filter_map(|draw| match draw {
                display::Draw::Mark { ch: '¶', font, .. } => Some(font.map(|font| font.face.id())),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let mut cache = LayoutCache::new();
    let options = LayoutOptions::default();
    let initial = layout(&doc, &mut cache, &options);
    let old_faces = face_ids(&doc, &initial);
    doc.format_range(&Pos::body(0, 0), &Pos::body(2, 1), &|style| style.font = Some("Source Serif 4".into())).unwrap();
    let cached = face_ids(&doc, &layout(&doc, &mut cache, &options));
    let fresh = face_ids(&doc, &lay(&doc));
    assert_ne!(old_faces[1], fresh[1]);
    assert_eq!(cached, fresh);
}

#[test]
fn direct_paragraph_mark_and_style_revisions_have_distinct_visual_indicators() {
    crate::test_fonts();
    let mut doc = Document::from_text("Opening\nContinuation");
    doc.revisions.push(Revision { kind: RevisionKind::Insert, author: "Writer".into(), move_name: None, timing: From::from((String::new(), None)) });
    doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().mark.ins = Some(0);
    let view = lay(&doc);
    for markup in [false, true] {
        let colors: Vec<Option<Rgb>> = draws(&doc, &view, true, markup)
            .into_iter()
            .filter_map(|draw| match draw {
                display::Draw::Mark { ch: '¶', color, .. } => Some(color),
                _ => None,
            })
            .collect();
        assert_eq!(colors, [markup.then(|| display::revision_color(0)), None]);
    }
    let para = doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap();
    para.mark.ins = None;
    para.props.style = Some("Heading1".into());
    doc.revisions[0].kind = RevisionKind::Format;
    Arc::make_mut(&mut doc.styles).get_mut("Heading1").unwrap().chr.fmt_change =
        PropChange::boxed(0, CharProps { bold: Some(false), ..Default::default() });
    assert!(!draws(&doc, &lay(&doc), false, true).iter().any(|draw| matches!(
        draw, display::Draw::Line { color, width, .. } if *color == display::CHANGE_BAR && (*width - 0.75).abs() < 1e-4
    )));
}

#[test]
fn section_labels_replace_the_closing_pilcrow_in_show_marks_mode() {
    crate::test_fonts();
    let mut doc = Document::from_text("Opening\nContinuation");
    let observe = |doc: &Document, marks| {
        let mut labels = Vec::new();
        let mut count = 0;
        for draw in draws(doc, &lay(doc), marks, false) {
            match draw {
                display::Draw::MarkText { text, .. } => labels.push(text),
                display::Draw::Mark { ch: '¶', .. } => count += 1,
                _ => {}
            }
        }
        (labels, count)
    };
    assert_eq!(observe(&doc, true), (vec![], 2));
    doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().section = Some(Box::new(SectionProps::default()));
    for (start, name) in [
        (SectionStart::Continuous, "Continuous"),
        (SectionStart::NextPage, "Next Page"),
        (SectionStart::EvenPage, "Even Page"),
        (SectionStart::OddPage, "Odd Page"),
    ] {
        doc.last_section.start = start;
        let (labels, marks) = observe(&doc, true);
        assert_eq!(labels, [format!("Section Break ({name})")]);
        if start == SectionStart::Continuous {
            assert_eq!(marks, 1);
            assert_eq!(observe(&doc, false), (vec![], 0));
        }
    }
}
