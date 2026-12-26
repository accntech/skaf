use super::*;
use ::ui::inspector::{checkbox, panel_control};

const ICONS: [(NoteIcon, &str); 6] = [
    (NoteIcon::Comment, "message-square"),
    (NoteIcon::Note, "sticky-note"),
    (NoteIcon::Check, "check"),
    (NoteIcon::Star, "star"),
    (NoteIcon::Help, "circle-question-mark"),
    (NoteIcon::RightArrow, "arrow-right"),
];

pub(crate) fn note_glyph(icon: NoteIcon) -> &'static str {
    ICONS
        .iter()
        .find(|(kind, _)| *kind == icon)
        .map_or("sticky-note", |(_, sym)| *sym)
}

// The preview and moving overlay use the same Bézier contours as the saved
// PDF appearance. Only the outside silhouette receives the interior color.
pub(crate) fn draw_symbol(
    icon: NoteIcon,
    style: &Style,
    area: BoxFrame,
    zoom: f32,
) -> impl IntoElement + use<> {
    use skaf_pdf_engine::NoteSegment;
    let ink = |value| rgb(color_number(value)).alpha(style.opacity as f32);
    let stroke = ink(style.color);
    let fill = style.fill.map(ink);
    let symbol = skaf_pdf_engine::note_symbol(icon, fill.is_some());
    let (pen, inset) = skaf_pdf_engine::note_stroke(style.width);
    gpui::canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let Some(symbol) = symbol else { return };
            let [x, y] = area.world([0., 0.]);
            let (s, c) = (area.angle as f32).to_radians().sin_cos();
            let [w, h] = area.size.map(|v| v as f32 * zoom / 24.);
            let matrix = gpui::Transform::new(
                c * w,
                s * w,
                -s * h,
                c * h,
                f32::from(bounds.origin.x) + x as f32 * zoom,
                f32::from(bounds.origin.y) + y as f32 * zoom,
            );
            let pt = |p: [f32; 2]| {
                let [x, y] = p.map(|value| 12. + (value - 12.) * inset as f32);
                point(px(x), px(y))
            };
            let mut paint = |mut path: PathBuilder, color: Rgba, details: bool| {
                for &segment in
                    symbol
                        .outline
                        .iter()
                        .chain(if details { symbol.details } else { &[] })
                {
                    match segment {
                        NoteSegment::Move(p) => path.move_to(pt(p)),
                        NoteSegment::Line(p) => path.line_to(pt(p)),
                        NoteSegment::Curve(a, b, p) => path.cubic_bezier_to(pt(p), pt(a), pt(b)),
                        NoteSegment::Close => path.close(),
                    }
                }
                path.transform(matrix);
                if let Ok(path) = path.build() {
                    window.paint_path(path, color);
                }
            };
            if let Some(color) = fill {
                paint(PathBuilder::fill(), color, false);
            }
            if pen > 0. {
                let pen = StrokeOptions {
                    line_width: pen as f32 * (w * h).sqrt(),
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    ..Default::default()
                };
                paint(
                    PathBuilder::default().with_style(PathStyle::Stroke(pen)),
                    stroke,
                    true,
                );
            }
        },
    )
    .absolute()
    .inset_0()
    .size_full()
}

impl Inspector {
    pub(super) fn note_preview(&self) -> Div {
        let area = BoxFrame::from_rect([0., 0., 20., 20.]);
        // White paper keeps dark icon colors visible in a dark sidebar.
        row()
            .size(px(20.))
            .flex_none()
            .rounded(px(3.))
            .bg(rgb(0xffffff))
            .child(draw_symbol(
                self.current.icon,
                &self.current.style,
                area,
                1.,
            ))
    }

    pub(super) fn note_controls(&self, c: Colors, cx: &Context<Editor>) -> Div {
        let size = self.target.as_ref().and_then(|t| t.size.as_ref());
        let supported = ICONS.iter().any(|(kind, _)| *kind == self.current.icon);
        let caption = |text: &'static str| {
            div()
                .text_size(px(12.))
                .line_height(px(17.))
                .text_color(c.muted)
                .child(text)
        };
        col()
            .w_full()
            .gap(px(8.))
            .child(
                ::ui::inspector::strip(c).children(ICONS.map(|(kind, symbol)| {
                    let selected = self.current.icon == kind;
                    let name = if kind == NoteIcon::RightArrow {
                        "Right arrow"
                    } else {
                        kind.name()
                    };
                    panel_control(
                        ("note-icon", kind as usize),
                        name,
                        selected,
                        c,
                        cx,
                        move |s, w, cx| {
                            s.change_markup(
                                |a| {
                                    if a.icon != kind {
                                        a.icon = kind;
                                        a.original_background = false;
                                    }
                                },
                                w,
                                cx,
                            )
                        },
                    )
                    .without_pressed_fill()
                    .aria_toggled(selected.into())
                    .flex_1()
                    .min_w_0()
                    .px_0()
                    .h(px(32.))
                    .justify_center()
                    .child(icon(symbol, 16.))
                })),
            )
            .when(supported, |p| {
                p.child(self.fill_picker(c, cx))
                    .when(self.open_colors == Some(Property::Fill), |p| {
                        p.child(self.color_palette(Property::Fill, c, cx))
                    })
            })
            .when(!supported, |p| {
                p.child(caption(
                    "Choose an icon to edit its background and stroke width.",
                ))
            })
            .child(
                row()
                    .gap(px(8.))
                    .child(caption("Icon color"))
                    .child(self.ink_picker(c, cx)),
            )
            .when_some(size, |p, size| {
                p.child(
                    row()
                        .justify_between()
                        .child(caption("Icon size"))
                        .child(self.number_control(Number::IconSize(size), cx)),
                )
            })
            .when(size.is_some_and(|s| s.requested(cx).is_none()), |p| {
                p.child(
                    div()
                        .text_size(px(12.))
                        .text_color(c.danger)
                        .child("Choose an icon size that fits on the page."),
                )
            })
            .when(self.open_colors == Some(Property::Color), |p| {
                p.child(self.color_palette(Property::Color, c, cx))
            })
            .when(supported, |p| p.child(self.number_row(Property::Width, cx)))
            .child(self.number_row(Property::Opacity, cx))
    }

    pub(super) fn note_printing(&self, c: Colors, cx: &Context<Editor>) -> Div {
        let printable = self.current.print_icon;
        col()
            .gap(px(4.))
            .child(
                checkbox(
                    "print-note",
                    "Print note icon",
                    printable,
                    c,
                    cx,
                    |s, w, cx| {
                        s.change_markup(|a| a.print_icon = !a.print_icon, w, cx);
                    },
                )
                .h(px(32.)),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .line_height(px(17.))
                    .text_color(c.muted)
                    .child(if printable {
                        "Prints with markups. The message stays in Comments."
                    } else {
                        "Screen only. Flattening adds the icon to the page."
                    }),
            )
    }
}
