use super::*;
use ShapeKind::*;

const fn shape(kind: ShapeKind, label: &'static str) -> Tool {
    Tool {
        kind,
        label,
        arrow: "none",
        vertical: false,
        scribble: false,
    }
}

const fn arrow(kind: ShapeKind, label: &'static str) -> Tool {
    Tool {
        arrow: "end",
        ..shape(kind, label)
    }
}
const BOX: Tool = shape(TextBox, "Text box");
const VERTICAL: Tool = Tool {
    vertical: true,
    ..shape(TextBox, "Vertical text box")
};
const BASIC: &[Tool] = &[
    shape(Rectangle, "Rectangle"),
    shape(RoundedRectangle, "Rounded rectangle"),
    shape(Ellipse, "Oval"),
    shape(Triangle, "Triangle"),
    shape(RightTriangle, "Right triangle"),
    shape(Diamond, "Diamond"),
    shape(Frame, "Frame"),
    shape(FlowchartOr, "Flowchart OR"),
    BOX,
];
const LINES: &[Tool] = &[
    shape(Line, "Line"),
    arrow(Line, "Line arrow"),
    Tool {
        arrow: "both",
        ..shape(Line, "Double arrow")
    },
    shape(StraightConnector, "Straight connector"),
    arrow(StraightConnector, "Straight arrow connector"),
    shape(ElbowConnector, "Elbow connector"),
    arrow(ElbowConnector, "Elbow arrow connector"),
    shape(CurvedConnector, "Curved connector"),
    arrow(CurvedConnector, "Curved arrow connector"),
];
const ARROWS: &[Tool] = &[
    shape(Arrow, "Right arrow"),
    shape(ArrowLeft, "Left arrow"),
    shape(ArrowUp, "Up arrow"),
    shape(ArrowDown, "Down arrow"),
];
const SYMBOLS: &[Tool] = &[shape(Star, "Star"), shape(Heart, "Heart")];
const FREEFORMS: &[Tool] = &[
    shape(Freeform, "Freeform"),
    Tool {
        scribble: true,
        ..shape(Freeform, "Scribble")
    },
];

impl WordTab {
    pub(in crate::word) fn shape_gallery<Editor: crate::Host>(
        &self,
        panel: DocsPanel,
        c: Colors,
        cx: &Context<Editor>,
    ) -> Div {
        let enabled = self.command_enabled("insert.drawingAt");
        let accent = FileFormat::Docs.color(c);
        let button = |tool: Tool, group: &'static str, index| {
            let active = self.shapes.tool() == Some(tool);
            action_button(
                (group, index),
                tool.label,
                cx.listener(move |e, _, w, cx| e.arm_shape(tool, w, cx)),
            )
            .debug_selector(move || format!("{group}-{index}"))
            .selected(active)
            .enabled(enabled)
            .tip(tool.label)
            .reveal_on_focus(&self.inspector_scroll)
            .h(px(32.))
            .child(
                preview(tool, if active { accent } else { c.fg }, false, false)
                    .w(px(20.))
                    .h(px(18.)),
            )
        };
        let group = |title: &'static str,
                     section: &'static str,
                     id: &'static str,
                     tools: &[Tool]| {
            let grid = col()
                .gap(px(4.))
                .children(tools.chunks(5).enumerate().map(|(r, tools)| {
                    row()
                        .gap(px(4.))
                        .children(
                            tools
                                .iter()
                                .enumerate()
                                .map(|(i, &tool)| button(tool, id, r * 5 + i).flex_1().min_w_0()),
                        )
                        .children((tools.len()..5).map(|_| div().flex_1().min_w_0()))
                }))
                .when(id == "word-shape-freeform", |body| {
                    body.child(
                        div()
                            .mt(px(2.))
                            .text_size(px(12.))
                            .line_height(px(17.))
                            .text_color(c.muted)
                            .child("Click for corners or drag for curves. Double-click or press Return to finish. Click the first point to close. Scribble finishes on release."),
                    )
                });
            self.property_group(section, title, grid, cx)
        };
        let hint = |copy: &'static str| {
            div()
                .text_size(px(12.))
                .line_height(px(17.))
                .text_color(c.muted)
                .child(copy)
        };
        let body = crate::ui::section_list().text_size(px(13.));
        if panel == DocsPanel::TextBox {
            let options = col()
                .gap(px(6.))
                .children([BOX, VERTICAL].into_iter().enumerate().map(|(i, tool)| {
                    button(tool, "word-text-box", i)
                        .outline()
                        .justify_start()
                        .px(px(8.))
                        .gap(px(8.))
                        .child(if tool.vertical { "Vertical" } else { "Horizontal" })
                }))
                .child(hint("Choose an orientation, then drag on the page. Click for the default size or press Enter to insert at the cursor."));
            return body.child(self.property_group(
                "word-text-box-orientation",
                "Orientation",
                options,
                cx,
            ));
        }
        body.child(
            hint("Choose a shape, then drag on the page. Click for the default size or press Enter to insert at the cursor.")
                .px(px(6.))
                .pt(px(4.)),
        )
        .when(!self.shapes.recent.is_empty(), |s| {
            s.child(group(
                "Recently used",
                "word-shapes-recent-section",
                "word-shape-recent",
                &self.shapes.recent,
            ))
        })
        .child(group("Basic shapes", "word-shapes-basic-section", "word-shape-basic", BASIC))
        .child(group("Lines and connectors", "word-shapes-lines-section", "word-shape-line", LINES))
        .child(group("Freeform", "word-shapes-freeform-section", "word-shape-freeform", FREEFORMS))
        .child(group("Block arrows", "word-shapes-arrows-section", "word-shape-arrow", ARROWS))
        .child(group("Symbols", "word-shapes-symbols-section", "word-shape-symbol", SYMBOLS))
        .child(
            hint("Hold Shift for equal sides or to snap a line to 45°.")
                .px(px(6.)),
        )
    }
}

// Gallery buttons and the live drag preview share the same scalable paths.
pub(super) fn preview(tool: Tool, color: Rgba, flip_x: bool, flip_y: bool) -> Div {
    div().child(
        gpui::canvas(
            |_, _, _| (),
            move |b, _, window, _| {
                let at = |x: f32, y: f32| {
                    let (mut x, mut y) = (x / 24., y / 24.);
                    (x, y) = match tool.kind {
                        ArrowUp => (y, 1. - x),
                        ArrowLeft => (1. - x, y),
                        ArrowDown => (1. - y, x),
                        TextBox if tool.vertical => (1. - y, x),
                        _ => (x, y),
                    };
                    point(
                        b.left() + b.size.width * if flip_x { 1. - x } else { x },
                        b.top() + b.size.height * if flip_y { 1. - y } else { y },
                    )
                };
                let mut path = PathBuilder::stroke(px(1.5));
                let poly = |path: &mut PathBuilder, points: &[(f32, f32)], closed: bool| {
                    path.move_to(at(points[0].0, points[0].1));
                    for &(x, y) in &points[1..] {
                        path.line_to(at(x, y));
                    }
                    if closed {
                        path.close();
                    }
                };
                match tool.kind {
                    Rectangle | TextBox | Frame => {
                        poly(
                            &mut path,
                            &[(0., 0.), (24., 0.), (24., 24.), (0., 24.)],
                            true,
                        );
                        if tool.kind == Frame {
                            poly(
                                &mut path,
                                &[(4., 4.), (20., 4.), (20., 20.), (4., 20.)],
                                true,
                            );
                        }
                        if tool.kind == TextBox {
                            poly(
                                &mut path,
                                &[(6., 8.), (6., 6.), (18., 6.), (18., 8.)],
                                false,
                            );
                            poly(&mut path, &[(12., 6.), (12., 18.)], false);
                            poly(&mut path, &[(9., 18.), (15., 18.)], false);
                        }
                    }
                    RoundedRectangle => {
                        path.move_to(at(4., 0.));
                        for (a, b, c) in [
                            ((20., 0.), (24., 0.), (24., 4.)),
                            ((24., 20.), (24., 24.), (20., 24.)),
                            ((4., 24.), (0., 24.), (0., 20.)),
                            ((0., 4.), (0., 0.), (4., 0.)),
                        ] {
                            path.line_to(at(a.0, a.1));
                            path.curve_to(at(c.0, c.1), at(b.0, b.1));
                        }
                        path.close();
                    }
                    Ellipse | FlowchartOr | Star => {
                        let star = tool.kind == Star;
                        let n = if star { 10 } else { 64 };
                        for i in 0..n {
                            let angle = i as f32 * std::f32::consts::TAU / n as f32;
                            let r = if star && i % 2 == 1 { 5. } else { 12. };
                            let p = at(12. + r * angle.sin(), 12. - r * angle.cos());
                            if i == 0 {
                                path.move_to(p);
                            } else {
                                path.line_to(p);
                            }
                        }
                        path.close();
                        if tool.kind == FlowchartOr {
                            poly(&mut path, &[(0., 12.), (24., 12.)], false);
                            poly(&mut path, &[(12., 0.), (12., 24.)], false);
                        }
                    }
                    Triangle => poly(&mut path, &[(12., 0.), (24., 24.), (0., 24.)], true),
                    RightTriangle => poly(&mut path, &[(0., 0.), (24., 24.), (0., 24.)], true),
                    Diamond => poly(
                        &mut path,
                        &[(12., 0.), (24., 12.), (12., 24.), (0., 12.)],
                        true,
                    ),
                    Arrow | ArrowLeft | ArrowUp | ArrowDown => poly(
                        &mut path,
                        &[
                            (0., 6.),
                            (13., 6.),
                            (13., 0.),
                            (24., 12.),
                            (13., 24.),
                            (13., 18.),
                            (0., 18.),
                        ],
                        true,
                    ),
                    Heart => {
                        path.move_to(at(12., 24.));
                        for (x, y, u, v) in [
                            (0., 7., 0., 14.),
                            (12., 4., 2., -5.),
                            (24., 7., 22., -5.),
                            (12., 24., 24., 14.),
                        ] {
                            path.curve_to(at(x, y), at(u, v));
                        }
                        path.close();
                    }
                    Line | StraightConnector | CurvedConnector | ElbowConnector => {
                        path.move_to(at(0., 0.));
                        if tool.kind == ElbowConnector {
                            path.line_to(at(12., 0.));
                            path.line_to(at(12., 24.));
                            path.line_to(at(24., 24.));
                        } else if tool.kind == CurvedConnector {
                            path.curve_to(at(12., 12.), at(12., 0.));
                            path.curve_to(at(24., 24.), at(12., 24.));
                        } else {
                            path.line_to(at(24., 24.));
                        }
                        if tool.arrow != "none" {
                            let end = at(24., 24.);
                            let delta = end
                                - if matches!(tool.kind, ElbowConnector | CurvedConnector) {
                                    at(12., 24.)
                                } else {
                                    at(0., 0.)
                                };
                            let angle = f32::from(delta.y).atan2(f32::from(delta.x));
                            for (tip, dir) in [(end, 1.), (at(0., 0.), -1.)] {
                                if dir < 0. && tool.arrow != "both" {
                                    break;
                                }
                                for a in [angle - 0.5, angle + 0.5] {
                                    path.move_to(tip);
                                    path.line_to(
                                        tip - point(px(dir * 7. * a.cos()), px(dir * 7. * a.sin())),
                                    );
                                }
                            }
                        }
                    }
                    Freeform if tool.scribble => {
                        path.move_to(at(1., 21.));
                        path.curve_to(at(10., 6.), at(2., 5.));
                        path.curve_to(at(13., 17.), at(17., 5.));
                        path.curve_to(at(23., 3.), at(14., 23.));
                    }
                    Freeform => poly(
                        &mut path,
                        &[(1., 20.), (6., 3.), (13., 11.), (22., 5.), (20., 21.)],
                        false,
                    ),
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, color);
                }
            },
        )
        .size_full(),
    )
}
