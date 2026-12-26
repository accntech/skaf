//! Group transforms, template inheritance and embedded stories in legacy drawings.

use super::{MAIN, Package};
use skaf_docs_model::{
    Document, InlineObject, Rgb, StoryRef,
    fill::{Fill, Gradient, GradientFlip, GradientKind},
    para::{GroupChild, ShapeKind},
    wordart::GradStop,
};
use std::sync::Arc;

fn open(pictures: &[&str]) -> Document {
    let body: String = pictures
        .iter()
        .map(|drawing| {
            format!(
                r#"<w:p><w:r><w:pict xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office">{drawing}</w:pict></w:r></w:p>"#
            )
        })
        .collect();
    Package::new(&body).open()
}

fn reopen(document: &Document) -> Document {
    let result = Package::save(document);
    let root = result.xml(MAIN);
    assert!(root.descendants().any(|node| node.local() == "drawing"));
    result.open()
}

fn row(document: &Document, paragraph: usize) -> &[InlineObject] {
    &document.body[paragraph].as_para().expect("drawing paragraph").objects
}

fn members(object: &InlineObject) -> &[GroupChild] {
    let InlineObject::Group { children, canvas: None, .. } = object else { panic!("expected a group: {object:?}") };
    children
}

fn shape(object: &InlineObject) -> (ShapeKind, f32, f32) {
    let InlineObject::Shape { kind, w, h, .. } = object else { panic!("expected a shape: {object:?}") };
    (*kind, *w, *h)
}

fn legacy_group(contents: &str) -> String {
    format!(r#"<v:group coordsize="2800,1400" style="width:140pt;height:70pt">{contents}</v:group>"#)
}

const PAIR: &str =
    concat!(r#"<v:rect style="left:0;top:0;width:1050;height:1250"/>"#, r#"<v:oval style="left:1500;top:250;width:800;height:950"/>"#,);

#[test]
fn sibling_shapes_keep_definition_order() {
    use ShapeKind::{Ellipse, Rectangle, RoundedRectangle};
    let document = open(&[concat!(
        r#"<v:rect style="width:17pt;height:27pt"/>"#,
        r#"<v:shapetype id="base" o:spt="202"/>"#,
        r#"<v:oval style="width:36pt;height:46pt"/>"#,
        r#"<v:roundrect style="width:56pt;height:66pt"/>"#,
    )]);
    let actual: Vec<_> = row(&document, 0).iter().map(shape).collect();
    assert_eq!(actual, [(Rectangle, 17., 27.), (Ellipse, 36., 46.), (RoundedRectangle, 56., 66.)]);
}

#[test]
fn member_dimensions_stay_in_group_units() {
    let document = open(&[&legacy_group(PAIR)]);
    let [group] = row(&document, 0) else { panic!("one group") };
    let InlineObject::Group { w, h, ch_w, ch_h, .. } = group else { panic!("group metadata") };
    assert_eq!((*w, *h, *ch_w, *ch_h), (140., 70., 2800., 1400.));
    let actual: Vec<_> = members(group).iter().map(|entry| ((entry.x, entry.y), shape(&entry.obj))).collect();
    assert_eq!(actual, [((0., 0.), (ShapeKind::Rectangle, 1050., 1250.)), ((1500., 250.), (ShapeKind::Ellipse, 800., 950.))]);
}

#[test]
fn nonzero_coordinate_origin_is_subtracted_from_every_member() {
    let document = open(&[concat!(
        r#"<v:group coordorigin="-500,120" coordsize="2050,900" style="width:120pt;height:60pt">"#,
        r#"<v:rect style="left:-500;top:120;width:150;height:100"/>"#,
        r#"<v:rect style="left:900;top:610;width:300;height:150"/></v:group>"#,
    )]);
    let group = &row(&document, 0)[0];
    let InlineObject::Group { ch_w, ch_h, .. } = group else { panic!("group frame") };
    assert_eq!((*ch_w, *ch_h), (2050., 900.));
    let offsets: Vec<_> = members(group).iter().map(|entry| (entry.x, entry.y)).collect();
    assert_eq!(offsets, [(0., 0.), (1400., 490.)]);
}

#[test]
fn nested_member_has_composed_scale_and_translation() {
    let document = open(&[&legacy_group(concat!(
        r#"<v:rect style="left:50;top:150;width:40;height:60"/>"#,
        r#"<v:group style="left:320;top:410;width:500;height:225" coordsize="1000,900" coordorigin="20,40">"#,
        r#"<v:oval style="left:220;top:440;width:160;height:320"/></v:group>"#,
    ))]);
    let [first, second] = members(&row(&document, 0)[0]) else { panic!("flattened pair") };
    assert_eq!((first.x, first.y), (50., 150.));
    assert_eq!((second.x, second.y, shape(&second.obj)), (420., 510., (ShapeKind::Ellipse, 80., 80.)));
}

#[test]
fn definitions_and_invisible_members_do_not_form_a_group() {
    let document = open(&[&legacy_group(concat!(
        r#"<v:rect style="width:30;height:30" stroked="false" filled="f"/>"#,
        r#"<v:shapetype id="declaration" o:spt="202"/>"#,
    ))]);
    assert!(row(&document, 0).is_empty());
}

#[test]
fn fifty_or_more_nested_groups_stop_before_an_editable_member() {
    let group = r#"<v:group style="width:53;height:71" coordsize="53,71">"#;
    let source = format!("{}<v:oval style=\"width:2;height:3\"/>{}", group.repeat(65), "</v:group>".repeat(65));
    let document = open(&[&source]);
    assert!(row(&document, 0).is_empty());
}

#[test]
fn group_and_children_export_as_a_single_ordered_drawing() {
    let document = open(&[&legacy_group(PAIR)]);
    let before = row(&document, 0);
    assert_eq!(members(&before[0]).len(), 2);
    let package = Package::save(&document);
    assert!(package.xml(MAIN).descendants().any(|node| node.local() == "wgp"));
    assert_eq!(row(&package.open(), 0), before);
}

fn box_xml(label: &str) -> String {
    format!("<v:textbox><w:txbxContent><w:p><w:r><w:t>{label}</w:t></w:r></w:p></w:txbxContent></v:textbox>")
}

#[test]
fn separate_picture_runs_open_rectangle_box_and_group() {
    let group = legacy_group(r##"<v:rect style="width:70pt;height:18pt" fillcolor="#28A745"/>"##);
    let boxed = format!(r#"<v:shape style="width:89pt;height:44pt">{}</v:shape>"#, box_xml("Label"));
    let document = open(&[r##"<v:rect style="position:absolute;width:110pt;height:54pt" fillcolor="#EF301E"/>"##, &boxed, &group]);
    for current in [&document, &reopen(&document)] {
        let [rectangle] = row(current, 0) else { panic!("rectangle") };
        let [box_shape] = row(current, 1) else { panic!("text box") };
        let [group] = row(current, 2) else { panic!("group") };
        assert_eq!(shape(rectangle).0, ShapeKind::Rectangle);
        assert_eq!(shape(box_shape).0, ShapeKind::TextBox);
        let [member] = members(group) else { panic!("one group member") };
        assert!(matches!(&member.obj,InlineObject::Shape{kind:ShapeKind::Rectangle,fill,..}
            if *fill==Some(Fill::solid(Rgb(40,167,69)))));
    }
}

fn three_lines(label: &str, offset: u32, height: u32) -> String {
    let text: String = (1..=3).map(|i| format!("<w:p><w:r><w:t>{label} {i}</w:t></w:r></w:p>")).collect();
    format!(
        r##"<v:shape type="#parent" style="position:absolute;left:{offset};top:60;width:1250;height:{height}" filled="false"><v:textbox inset="0,0,0,0"><w:txbxContent>{text}</w:txbxContent></v:textbox></v:shape>"##
    )
}

#[test]
fn text_overflow_does_not_drop_the_second_group_story() {
    for height in [200, 1100] {
        let group = legacy_group(&format!("{}{}", three_lines("Left", 120, 1100), three_lines("Right", 1490, height)));
        let input = format!(r#"<v:shapetype id="parent" o:spt="202" coordsize="21600,21600" path="m,l,21600r21600,l21600,xe"/>{group}"#);
        let document = open(&[&input]);
        for current in [&document, &reopen(&document)] {
            let [first, second] = members(&row(current, 0)[0]) else { panic!("both boxes") };
            assert_eq!((first.x, second.x), (120., 1490.));
            let a = first.obj.text_box().expect("left story");
            let b = second.obj.text_box().expect("right story");
            assert_ne!(a, b);
            assert_eq!(
                current.plain_text(StoryRef::part(a)),
                "Left 1
Left 2
Left 3"
            );
            assert_eq!(
                current.plain_text(StoryRef::part(b)),
                "Right 1
Right 2
Right 3"
            );
        }
    }
}

const DIAMOND: &str = r##"<v:shapetype id="facet" o:spt="4" fillcolor="#2769A2"/>"##;
const MEMBER: &str = r##"<v:shape type="#facet" style="left:20;top:30;width:120;height:110"/>"##;

fn facet(object: &InlineObject) -> &Fill {
    let InlineObject::Shape { kind: ShapeKind::Diamond, fill: Some(fill), .. } = object else { panic!("styled diamond: {object:?}") };
    fill
}

#[test]
fn group_resolves_template_declared_in_outer_picture() {
    let body = format!("{DIAMOND}{}", legacy_group(MEMBER));
    let document = open(&[&body]);
    let [member] = members(&row(&document, 0)[0]) else { panic!("one inherited member") };
    assert_eq!(*facet(&member.obj), Fill::solid(Rgb(39, 105, 162)));
}

#[test]
fn ungrouped_template_sets_both_preset_and_fill() {
    let document = open(&[&format!("{DIAMOND}{MEMBER}")]);
    let [object] = row(&document, 0) else { panic!("one inherited preset") };
    assert_eq!(*facet(object), Fill::solid(Rgb(39, 105, 162)));
}

#[test]
fn inherit_fixed_point_gradient_opacity_on_import_and_export() {
    let document = open(&[&format!(
        r##"<v:shapetype id="facet" o:spt="4" fillcolor="#DE4C51"><v:fill type="gradient" color2="#204678" opacity="16384f"/></v:shapetype>{MEMBER}"##
    )]);
    let goal = Fill::Gradient(Arc::new(Gradient {
        stops: vec![GradStop::new(0., Rgb(222, 76, 81), 75.), GradStop::new(100., Rgb(32, 70, 120), 0.)],
        kind: GradientKind::Linear { angle: 90., scaled: false },
        tile: None,
        rot_with_shape: true,
        flip: GradientFlip::None,
    }));
    for current in [&document, &reopen(&document)] {
        let [object] = row(current, 0) else { panic!("a diamond") };
        assert_eq!(*facet(object), goal);
    }
}
