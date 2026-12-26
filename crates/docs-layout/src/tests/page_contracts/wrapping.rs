use super::*;
use skaf_docs_model::props::{LineSpacing, TabAlign, TabLeader, TabStop};

fn slices<'a>(layout: &DocLayout, text: &'a str) -> Vec<&'a str> {
    layout.pages[0]
        .items
        .iter()
        .flat_map(|item| match item {
            Placed::Lines { path, para, l0, l1, .. } if *path == Path::top(0) => &para.lines[*l0..*l1],
            _ => &[],
        })
        .map(|line| &text[line.start..line.stop])
        .collect()
}

fn widths(input: &str) -> impl Iterator<Item = Vec<&str>> {
    let mut doc = Document::from_text(input);
    (75..=540).map(move |margin| {
        doc.last_section.margin_right = margin as f32;
        slices(&lay(&doc), input)
    })
}

fn first_break(text: &str) -> Vec<&str> {
    widths(text).find(|lines| lines.len() > 1).unwrap_or_else(|| panic!("sample never wrapped {text:?}"))
}

#[test]
fn narrow_width_keeps_protected_tokens_but_can_split_at_ascii_hyphens() {
    for (input, expected) in [
        ("Plate 2037-2064", ["Plate 2037-", "2064"]),
        ("Plate 2037\u{2011}2064", ["Plate ", "2037\u{2011}2064"]),
        ("Plate 2037−2064", ["Plate ", "2037−2064"]),
        ("Chart route-/3072", ["Chart ", "route-/3072"]),
        ("Chart Cartography-/Accessibility", ["Chart Cartography-", "/Accessibility"]),
        ("Field «South Ridge»-«Annex»", ["Field «South Ridge»-", "«Annex»"]),
        ("Field South Ridge-«Annex»", ["Field South Ridge-", "«Annex»"]),
        ("Field «South Ridge»\u{2011}«Annex»", ["Field «South ", "Ridge»\u{2011}«Annex»"]),
        ("Index 2046.(Station", ["Index ", "2046.(Station"]),
    ] {
        assert_eq!(first_break(input), expected, "{input}");
    }
}

#[test]
fn closing_quotes_stay_with_the_hyphen_before_them() {
    for sample in ["Am Westufer »Lager-« und", "Am Westufer »Lager-«, dann"] {
        let mut wrapped = false;
        for lines in widths(sample).take_while(|lines| lines.len() < 4) {
            assert!(lines.iter().all(|part| !part.starts_with('«')), "{lines:?}");
            wrapped |= lines.len() > 1;
        }
        assert!(wrapped, "expected at least one wrapped layout");
    }
}

#[test]
fn a_run_of_ascii_hyphens_can_wrap_between_any_two_marks() {
    let ascii = format!("Index {}", "-".repeat(19));
    let split = first_break(&ascii);
    assert!(split[0].starts_with("Index -"));
    assert!(split[1].starts_with('-'));
    assert_eq!(split.concat(), ascii);
    let protected = "\u{2011}".repeat(19);
    assert_eq!(first_break(&format!("Index {protected}")), ["Index ", &protected]);
}

#[test]
fn the_two_file_name_field_forms_follow_non_document_layout_options() {
    for (instruction, previous, next) in [
        ("FILENAME", ("ledger.docx", "/drafts/ledger.docx"), ("estate.docx", "/drafts/estate.docx")),
        (r"FILENAME \p", ("estate.docx", "/drafts/estate.docx"), ("estate.docx", "/approved/estate.docx")),
    ] {
        let mut doc = Document::new();
        let field =
            InlineObject::Field { instr: instruction.into(), result: String::new(), locked: false, dirty: false, code: false, form: String::new() };
        doc.insert_object(&Pos::body(0, 0), field, &Default::default()).unwrap();
        let mut cache = LayoutCache::new();
        for (name, path) in [previous, next] {
            let opts = LayoutOptions { filename: Some(Arc::from(name)), filepath: Some(Arc::from(path)), ..Default::default() };
            let page = layout(&doc, &mut cache, &opts);
            let values = page.pages[0]
                .items
                .iter()
                .find_map(|item| match item {
                    Placed::Lines { para, .. } => Some(&para.shown),
                    _ => None,
                })
                .unwrap();
            assert_eq!(values[0].1, if instruction.ends_with("\\p") { path } else { name });
        }
    }
}

#[test]
fn a_kept_pair_fits_with_the_pagination_rounding_tolerance() {
    let mut doc = Document::from_text("Prelude\nCaption\nItem");
    let extent = doc.last_section.page_h - doc.last_section.margin_top - doc.last_section.margin_bottom;
    for (block, height) in [extent - 32. + 0.005, 15., 17.].into_iter().enumerate() {
        let props = &mut doc.para_mut(StoryRef::Body, &Path::top(block)).unwrap().props;
        props.space_before = Some(0.);
        props.space_after = Some(0.);
        props.line_spacing = Some(LineSpacing::fixed(height));
        props.keep_next = Some(block == 1);
    }
    let layout = lay(&doc);
    for block in [1, 2] {
        assert_eq!(layout.caret(&Pos::body(block, 0)).unwrap().page, 0);
    }
}

#[test]
fn decimal_tab_at_the_right_margin_does_not_force_an_overflow() {
    let input = format!("{}\t86.314159263", "q".repeat(85));
    let mut doc = Document::from_text(&input);
    let p = &mut doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().props;
    p.indent_right = Some(6.);
    p.tabs = Some(vec![TabStop::new(468., TabAlign::Decimal, TabLeader::None)]);
    let page = lay(&doc);
    assert!(page.caret(&Pos::body(0, input.len())).unwrap().top > page.caret(&Pos::body(0, 0)).unwrap().top);
}
