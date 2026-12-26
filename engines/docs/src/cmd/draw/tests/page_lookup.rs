use super::super::ink_on;
use crate::Session;
use skaf_docs_geom::Rect;
use skaf_docs_layout::{DocLayout, Page, Placed};
use skaf_docs_model::{
    Block, Document, InlineObject, Paragraph, PartKind, Path, Pos, Rgb, StoryRef, Table,
    freeform::{Freeform, InkTool},
    para::{Float, OBJ, ShapeKind, Wrap},
    para_block,
};
use std::sync::Arc;

const PEN: Rgb = Rgb(12, 34, 56);

fn mark(id: u32) -> InlineObject {
    let mut points = Freeform::ink(InkTool::Pen, 20., 10., vec![[0., 0.], [20., 10.]]);
    points.order = Some(id);
    InlineObject::Shape {
        kind: ShapeKind::Freeform,
        freeform: Some(Arc::new(points)),
        w: 20.,
        h: 10.,
        stroke_width: 2.,
        stroke: Some(PEN),
        float: Float { wrap: Wrap::InFrontOfText, ..Float::default() },
        fill: None,
        story: None,
        extra: Default::default(),
        effects: Default::default(),
    }
}
fn page(entries: impl IntoIterator<Item = Pos>) -> DocLayout {
    let items = entries
        .into_iter()
        .enumerate()
        .map(|(n, pos)| Placed::Object {
            off: pos.off,
            story: pos.story,
            path: pos.paragraph.path,
            rect: Rect::new(50. + 10. * n as f32, 30., 20., 10.),
            wrap: Wrap::InFrontOfText,
            spin: Default::default(),
            text_box: None,
            group_boxes: vec![],
            origin: Default::default(),
        })
        .collect();
    DocLayout { pages: vec![Page { items, ..Page::default() }], ..DocLayout::default() }
}
fn paragraph(text: String, objects: Vec<InlineObject>) -> Paragraph {
    let mut para = Paragraph::new();
    para.runs = vec![skaf_docs_model::Run::new(text.len(), Default::default())];
    para.text = text;
    para.objects = objects;
    para
}
#[test]
fn page_order_is_independent_of_marker_order_and_story() {
    let mut model = Document::new();
    let mut row = paragraph(format!("é{OBJ}{OBJ}{OBJ}漢{OBJ}"), vec![InlineObject::BookmarkStart { name: "start".into() }, mark(11), mark(22)]);
    let header = model.add_part(PartKind::Header, vec![para_block(row.clone())]);
    model.body = vec![para_block(row.clone())];
    row.objects.extend([mark(33), mark(99)]);
    let mut table = Table::new(1, 1, 100.);
    table.rows[0].cells[0].blocks = vec![para_block(row)];
    model.body.push(Arc::new(Block::Grid(table)));
    let body = |off| Pos::body(0, off);
    let cell = Pos::new(StoryRef::Body, Path(vec![1, 0, 0, 0]), 14);
    let head = Pos::new(StoryRef::part(header), Path::top(0), 5);
    let wanted = [body(8), head, cell, body(5), body(8)];
    let invalid = [0, 1, 2, 3, 4, 11, 14, usize::MAX].map(body);
    let layout = page(wanted.iter().cloned().chain(invalid).chain([Pos::new(StoryRef::part(999), Path::top(0), 0)]));
    let mut session = Session::new(model);
    let before = session.doc.clone();
    for hidden in [false, true] {
        session.view.hide_ink = hidden;
        let result = ink_on(&session, &layout, 0);
        assert_eq!(result.len(), wanted.len());
        for (i, id) in [22, 11, 33, 11, 22].into_iter().enumerate() {
            let hit = &result[i];
            assert_eq!(hit.pos, wanted[i]);
            assert_eq!(hit.freeform.order, Some(id));
            assert_eq!((hit.width, hit.color, hit.rect.x), (2., Some(PEN), 50. + 10. * i as f32));
        }
        assert!(ink_on(&session, &layout, 1).is_empty());
    }
    assert_eq!(session.doc, before);
}
#[test]
fn lookup_cost_depends_on_the_scanned_prefix() {
    for n in [250, 2000] {
        let mut doc = Document::new();
        let prefix = OBJ.to_string().repeat(n);
        let line = paragraph(prefix.clone() + &"z".repeat(1 << 20), (0..n).map(|i| mark(i as u32)).collect());
        doc.body = vec![para_block(line)];
        let session = Session::new(doc);
        for reversed in [true, false] {
            let layout = page((0..n).map(|i| {
                let index = if reversed { n - i - 1 } else { i };
                Pos::body(0, index * OBJ.len_utf8())
            }));
            let steps = skaf_docs_model::work::count(|| assert_eq!(ink_on(&session, &layout, 0).len(), n));
            assert!(steps > 0 && steps <= 2 * prefix.len() as u64, "{steps} steps for {n} markers");
        }
    }
}
