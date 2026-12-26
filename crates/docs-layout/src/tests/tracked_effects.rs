use super::*;
use skaf_docs_model::props::Rgb;
use skaf_docs_model::wordart::{TextEffects, TextFill};
use skaf_docs_model::{Revision, RevisionKind};

#[test]
fn revision_markup_preserves_outline_and_uses_revision_ink() {
    let label = "Revision samples";
    let mut doc = Document::from_text(label);
    doc.revisions.push(Revision { kind: RevisionKind::Insert, author: "Mina".into(), move_name: None, timing: From::from((String::new(), None)) });
    let fill = TextFill::Flat(skaf_docs_model::wordart::ColorOpacity { color: Rgb(30, 160, 240), transparency: 25.0 });
    let start = Pos::body(0, 0);
    let end = Pos::body(0, label.len());
    doc.format_range(&start, &end, &|run| {
        run.ins = Some(0);
        run.outline = Some(true);
        run.text_effects = Some(Box::new(TextEffects { fill: Some(fill.clone()), ..Default::default() }));
    })
    .expect("mark insertion");
    let pages = lay(&doc);
    for (markup, expected_fill) in [(true, TextFill::None), (false, fill)] {
        let opts = display::DisplayOptions { markup, ..Default::default() };
        let effects = flat(display::page_display(&doc, &pages.pages[0], &opts)).into_iter().find_map(|draw| match draw {
            display::Draw::Art { fx, .. } => Some(fx),
            _ => None,
        });
        let art = effects.expect("text retains drawing effects");
        if markup {
            assert!(art.outline.is_some());
        }
        assert_eq!(art.fill, Some(expected_fill));
    }
}
