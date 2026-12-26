use super::{lay, rect_shape};
use crate::{Placed, StoryRef};
use skaf_docs_model::{
    Document, Paragraph,
    para::{Anchor, Float, Wrap},
    para_block,
};

/// Locate both paragraphs so a lost trailing line cannot masquerade as a saved page.
fn pagination(gap: f32) -> (usize, [usize; 2]) {
    let mut document = Document::from_text("\nFollowing text");
    let section = &document.last_section;
    let object = rect_shape(
        section.text_width(),
        section.text_height(),
        Float { h_rel: Anchor::Column, v_rel: Anchor::Paragraph, wrap: Wrap::Square, ..Float::default() },
    );
    let mut anchor = Paragraph::new();
    anchor.props.space_before = Some(gap);
    anchor.insert_object(0, object, &Default::default()).expect("valid anchor");
    document.body[0] = para_block(anchor);
    let layout = lay(&document);
    let pages = [0, 1].map(|block| {
        layout
            .pages
            .iter()
            .position(|page| page.items.iter().any(|item| matches!(item,Placed::Lines{story:StoryRef::Body,path,..} if path.0.as_slice()==[block])))
            .expect("both paragraphs must be placed")
    });
    (layout.pages.len(), pages)
}

#[test]
fn page_height_float_retains_its_anchor_and_following_text() {
    let baseline = pagination(0.);
    assert_eq!(baseline.1[0], 0);
    for space in [1., 12., 36.] {
        assert_eq!(pagination(space), baseline, "paragraph spacing {space} pt");
    }
}
