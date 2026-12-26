use super::*;
use skaf_docs_layout::ViewMode;

fn insert(s: &mut Session, rows: u32, cols: u32, expected: f32) {
    invoke(s, "insert.table", json!({"rows":rows,"cols":cols}));
    let width = s.doc.body.iter().find_map(|b| b.as_table()).unwrap().grid.iter().sum::<f32>();
    assert!((width - expected).abs() < 0.5, "{width} should be {expected}");
}

fn section_break(s: &mut Session) {
    invoke(s, "layout.break", json!({"kind":"nextPage"}));
}

fn column_break(s: &mut Session) {
    type_text(s, "Lead column");
    invoke(s, "layout.break", json!({"kind":"column"}));
}

fn rtl(s: &mut Session, value: bool) {
    invoke(s, "layout.sectionRtl", json!({"value":value}));
}

#[test]
fn table_width_matches_section_geometry_after_orientation_or_margins_change() {
    for orientation in [true, false] {
        let mut s = state("");
        if !orientation {
            invoke(&mut s, "layout.margins", json!({"preset":"narrow"}));
        }
        type_text(&mut s, "Initial section");
        section_break(&mut s);
        if orientation {
            invoke(&mut s, "layout.orientation", json!({"value":"landscape"}));
        } else {
            invoke(&mut s, "layout.margins", json!({"preset":"wide"}));
        }
        let first = s.doc.sections()[0].1.text_width();
        let here = crate::cmd::page::sect(&s).text_width();
        if orientation {
            assert_eq!((first, here), (468., 648.));
        } else {
            assert!(here < first - 100.);
        }
        insert(&mut s, 2, 3, here);
    }
    let mut s = state("");
    insert(&mut s, 1, 4, 468.);
    let mut s = state("");
    invoke(&mut s, "layout.columns", json!({"count":2,"space":36.}));
    insert(&mut s, 1, 2, 216.);
}

#[test]
fn unequal_columns_drive_insertion_in_every_view_and_writing_direction() {
    for mode in [ViewMode::Print, ViewMode::Draft, ViewMode::Web, ViewMode::Outline] {
        for right_to_left in [true, false] {
            for spacing in [48., 0.] {
                for second in [false, true] {
                    let mut s = state("");
                    let wide = 468. - 150. - spacing;
                    invoke(&mut s, "layout.columns", json!({"widths":[[150.,spacing],[wide,0.]]}));
                    rtl(&mut s, right_to_left);
                    if second {
                        column_break(&mut s);
                    }
                    s.view.mode = mode;
                    insert(&mut s, 1, 2, if second { wide } else { 150. });
                }
            }
        }
    }
}

#[test]
fn replacing_a_cross_section_selection_uses_the_section_after_deletion() {
    for (rtl_section, reversed) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut s = state("");
        if rtl_section {
            invoke(&mut s, "layout.columns", json!({"widths":[[150.,48.],[270.,0.]]}));
            rtl(&mut s, true);
        }
        type_text(&mut s, "Opening");
        section_break(&mut s);
        if rtl_section {
            rtl(&mut s, false);
        } else {
            invoke(&mut s, "layout.orientation", json!({"value":"landscape"}));
        }
        type_text(&mut s, "Closing");
        assert_eq!(s.doc.sections().len(), 2);
        let start = Pos::body(0, 3);
        let end = Pos::body(s.doc.body.len() - 1, 3);
        s.sel = if reversed { Selection::new(end, start) } else { Selection::new(start, end) };
        let before = s.doc.plain_text(StoryRef::Body);
        let _ = s.layout();
        invoke(&mut s, "insert.table", json!({"rows":1,"cols":2}));
        let index = s.doc.body.iter().position(|block| block.as_table().is_some()).unwrap();
        let actual = s.doc.body[index].as_table().unwrap().grid.iter().sum::<f32>();
        let section = s.doc.section_index_of(index);
        let geometry = &s.doc.sections()[section].1;
        assert!(!geometry.rtl);
        let width = if rtl_section { 150. } else { geometry.text_width() };
        assert!((actual - width).abs() < 0.5, "{actual} versus {width}");
        call(&mut s, "edit.undo");
        assert_eq!(s.doc.plain_text(StoryRef::Body), before);
    }
}
