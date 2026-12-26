use super::*;
use skaf_docs_model::{fill::Fill, props::Rgb};

#[test]
fn shape_transparency_is_converted_to_paint_opacity() {
    for (transparency, expected) in [(0.0, 1.0), (27.0, 0.73), (69.0, 0.31), (100.0, 0.0)] {
        let mut doc = Document::from_text("Colored sample");
        let mut square = rect_shape(74.0, 39.0, Default::default());
        let InlineObject::Shape { fill, .. } = &mut square else { panic!("rectangle shape") };
        *fill = Some(Fill::Flat(skaf_docs_model::wordart::ColorOpacity { color: Rgb(22, 144, 127), transparency }));
        doc.insert_object(&Pos::body(0, 0), square, &Default::default()).expect("insert shape");
        let layout = lay(&doc);
        let items = flat(display::page_display(&doc, &layout.pages[0], &Default::default()));
        let alpha = items.into_iter().find_map(|item| match item {
            display::Draw::Shape { fill: Some(display::Paint::Solid(Rgb(22, 144, 127), alpha)), .. } => Some(alpha),
            _ => None,
        });
        assert!(alpha.is_some_and(|value| (value - expected).abs() < 0.001), "transparency {transparency}, paint {alpha:?}");
    }
}
