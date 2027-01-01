use gpui::px;

use super::{
    BorderEdge, BorderStyle, CellBorders, GridAxis, VisibleSlot, WorkbookBorders, resolve_border,
};

fn slots() -> [VisibleSlot; 2] {
    [
        VisibleSlot {
            index: 0,
            pos: px(0.),
            size: px(20.),
        },
        VisibleSlot {
            index: 2,
            pos: px(20.),
            size: px(30.),
        },
    ]
}

#[test]
fn matching_borders_draw_once_per_shared_edge() {
    let thin = Some(BorderEdge {
        style: BorderStyle::Thin,
        color: None,
    });
    let mut borders = WorkbookBorders::default();
    borders.add_cell(
        0,
        0,
        CellBorders {
            bottom: thin,
            right: thin,
            ..CellBorders::default()
        },
    );
    borders.add_cell(
        0,
        1,
        CellBorders {
            left: thin,
            ..CellBorders::default()
        },
    );
    borders.add_cell(
        1,
        0,
        CellBorders {
            top: thin,
            ..CellBorders::default()
        },
    );

    let strokes = borders.strokes(&slots(), &slots());
    let edges: Vec<_> = strokes
        .iter()
        .map(|stroke| (stroke.axis, stroke.boundary, Some(stroke.edge)))
        .collect();
    assert_eq!(
        edges,
        [
            (GridAxis::Row, px(20.), thin),
            (GridAxis::Column, px(20.), thin)
        ]
    );
}

#[test]
fn one_sided_segments_align_when_the_cell_storing_them_changes() {
    let thin = Some(BorderEdge {
        style: BorderStyle::Thin,
        color: None,
    });
    let mut borders = WorkbookBorders::default();
    borders.add_cell(
        0,
        0,
        CellBorders {
            bottom: thin,
            right: thin,
            ..CellBorders::default()
        },
    );
    borders.add_cell(
        1,
        1,
        CellBorders {
            top: thin,
            left: thin,
            ..CellBorders::default()
        },
    );

    let strokes = borders.strokes(&slots(), &slots());
    assert_eq!(strokes.len(), 4);
    for (pair, axis) in strokes
        .chunks_exact(2)
        .zip([GridAxis::Row, GridAxis::Column])
    {
        for stroke in pair {
            assert_eq!(stroke.axis, axis);
            assert_eq!(stroke.boundary, px(20.));
            assert_eq!(Some(stroke.edge), thin);
            stroke.for_each_segment(|segment| {
                let (start, end) = match axis {
                    GridAxis::Row => (segment.top(), segment.bottom()),
                    GridAxis::Column => (segment.left(), segment.right()),
                };
                assert_eq!((start, end), (px(19.), px(20.)));
            });
        }
    }
}

#[test]
fn double_borders_leave_a_gap_and_fit_inside_the_sheet_start() {
    let double = Some(BorderEdge {
        style: BorderStyle::Double,
        color: None,
    });
    let mut borders = WorkbookBorders::default();
    borders.add_cell(
        0,
        0,
        CellBorders {
            top: double,
            bottom: double,
            ..CellBorders::default()
        },
    );

    let strokes = borders.strokes(&slots(), &slots());
    let mut painted = Vec::new();
    for stroke in strokes {
        stroke.for_each_segment(|segment| painted.push((segment.top(), segment.bottom())));
    }
    assert_eq!(
        painted,
        [
            (px(0.), px(1.)),
            (px(2.), px(3.)),
            (px(18.), px(19.)),
            (px(20.), px(21.)),
        ]
    );
}

#[test]
fn opposing_styles_follow_excel_priority_in_either_order() {
    let priority = [
        BorderStyle::Hair,
        BorderStyle::DashDotDot,
        BorderStyle::DashDot,
        BorderStyle::Dotted,
        BorderStyle::Dashed,
        BorderStyle::Thin,
        BorderStyle::MediumDashDotDot,
        BorderStyle::SlantDashDot,
        BorderStyle::MediumDashDot,
        BorderStyle::MediumDashed,
        BorderStyle::Medium,
        BorderStyle::Thick,
        BorderStyle::Double,
    ];
    for (i, &style) in priority.iter().enumerate() {
        let chosen = BorderEdge {
            style,
            color: Some(0xfff000),
        };
        for &style in &priority[..i] {
            let other = BorderEdge {
                style,
                color: Some(0x000000),
            };
            assert_eq!(resolve_border(chosen, other), chosen);
            assert_eq!(resolve_border(other, chosen), chosen);
        }
    }
}

#[test]
fn darker_color_wins_when_the_styles_match() {
    for (dark, light) in [
        (Some(0x0000ff), Some(0xff0000)),
        (Some(0xff0000), Some(0x00ff00)),
        (None, Some(0xffffff)),
    ] {
        let chosen = BorderEdge {
            style: BorderStyle::Thin,
            color: dark,
        };
        let other = BorderEdge {
            style: BorderStyle::Thin,
            color: light,
        };
        assert_eq!(resolve_border(chosen, other), chosen);
        assert_eq!(resolve_border(other, chosen), chosen);
    }
}
