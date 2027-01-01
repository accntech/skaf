use std::{
    fmt::Write as _,
    hash::{DefaultHasher, Hash as _, Hasher as _},
};

use gpui::{prelude::*, *};
use skaf_sheets_engine::{CellStyle, HorizontalAlign, TextOrientation, VerticalAlign};
use unicode_segmentation::UnicodeSegmentation;

use super::map_excel_font;

pub(super) fn oriented_text(
    text: String,
    style: CellStyle,
    horizontal: HorizontalAlign,
    font_size: Pixels,
    indent: Pixels,
    color: Rgba,
) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, w, cx| {
            let clipped = bounds.intersect(&w.content_mask().bounds);
            if clipped.size.width <= px(0.) || clipped.size.height <= px(0.) {
                return;
            }
            let mut run = w.text_style().to_run(0);
            run.color = color.into();
            if let Some(family) = style.font.family.as_deref() {
                run.font.family = map_excel_font(family);
            }
            if style.font.bold {
                run.font.weight = FontWeight::BOLD;
            }
            if style.font.italic {
                run.font.style = gpui::FontStyle::Italic;
            }
            if style.font.underline {
                run.underline = Some(UnderlineStyle {
                    thickness: px(1.),
                    color: Some(color.into()),
                    wavy: false,
                });
            }
            if style.font.strike {
                run.strikethrough = Some(StrikethroughStyle {
                    thickness: px(1.),
                    color: Some(color.into()),
                });
            }
            let line_height = (font_size * 1.15).ceil();
            let vertical = style.alignment.vertical;
            match style.alignment.orientation {
                TextOrientation::Vertical => {
                    let clusters: Vec<_> = text.graphemes(true).collect();
                    let height = line_height * clusters.len() as f32;
                    // Keep the first character visible when the row is shorter than the stack.
                    let top = bounds.top() + vertical_offset(vertical, bounds.size.height, height).max(px(0.));
                    for (index, cluster) in clusters.into_iter().enumerate() {
                        let y = top + line_height * index as f32;
                        if y >= clipped.bottom() {
                            break;
                        }
                        if y + line_height <= clipped.top() || cluster == "\n" {
                            continue;
                        }
                        run.len = cluster.len();
                        let line = w.text_system().shape_line(
                            cluster.into(),
                            font_size,
                            std::slice::from_ref(&run),
                            None,
                        );
                        let x = bounds.left() + horizontal_offset(horizontal, bounds.size.width, line.width, indent);
                        let _ = line.paint(point(x, y), line_height, TextAlign::Left, None, w, cx);
                    }
                }
                TextOrientation::Degrees(degrees) => {
                    let angle = -f32::from(degrees);
                    let (sin, cos) = angle.to_radians().sin_cos();
                    let (abs_sin, abs_cos) = (sin.abs(), cos.abs());
                    let text_system = w.text_system();
                    let mut wrapper = text_system.line_wrapper(run.font.clone(), font_size);
                    let wrap_width = (bounds.size.width * abs_cos + bounds.size.height * abs_sin - indent).max(font_size);
                    let mut lines = Vec::new();
                    for paragraph in text.split('\n') {
                        if style.alignment.wrap_text {
                            let fragment = [LineFragment::Text { text: paragraph }];
                            let mut start = 0;
                            for boundary in wrapper.wrap_line(&fragment, wrap_width, IndentAdjustment::NoIndent) {
                                lines.push(&paragraph[start..boundary.ix]);
                                start = boundary.ix;
                            }
                            lines.push(&paragraph[start..]);
                        } else {
                            lines.push(paragraph);
                        }
                    }

                    let width = lines.iter().map(|&line| {
                        let mut run = run.clone();
                        run.len = line.len();
                        text_system.layout_line(line, font_size, &[run], None).width
                    }).fold(px(0.), Pixels::max);
                    let height = line_height * lines.len() as f32;
                    let rotated_width = width * abs_cos + height * abs_sin;
                    let rotated_height = width * abs_sin + height * abs_cos;
                    let left = horizontal_offset(horizontal, bounds.size.width, rotated_width, indent);
                    let top = if rotated_height > bounds.size.height {
                        // Clip the tail before clipping the start of an overflowing label.
                        if angle < 0. { bounds.size.height - rotated_height } else { px(0.) }
                    } else {
                        vertical_offset(vertical, bounds.size.height, rotated_height)
                    };
                    // Rasterize only the visible part of the label, including room for glyph overhang.
                    let margin = font_size / 4.;
                    let ink_bounds = Bounds::new(
                        bounds.origin + point(left - margin, top - margin),
                        size(rotated_width + margin * 2., rotated_height + margin * 2.),
                    ).intersect(&clipped);
                    if ink_bounds.size.width <= px(0.) || ink_bounds.size.height <= px(0.) {
                        return;
                    }
                    let origin = bounds.origin - ink_bounds.origin
                        + point(left + height * sin.max(0.), top + width * (-sin).max(0.));
                    let font = text_system.resolve_font(&run.font);
                    let baseline = text_system.baseline_offset(font, font_size, line_height);
                    let mut svg = format!(
                        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{}" height="{}"><g transform="translate({} {}) rotate({angle})" font-size="{}" font-weight="{}" font-style="{}">"#,
                        f32::from(ink_bounds.size.width),
                        f32::from(ink_bounds.size.height),
                        f32::from(origin.x),
                        f32::from(origin.y),
                        f32::from(font_size),
                        if style.font.bold { "bold" } else { "normal" },
                        if style.font.italic { "italic" } else { "normal" },
                    );
                    let family = xml_text(&run.font.family);
                    let decoration = match (style.font.underline, style.font.strike) {
                        (true, true) => "underline line-through",
                        (true, false) => "underline",
                        (false, true) => "line-through",
                        (false, false) => "none",
                    };
                    let (x, anchor) = match horizontal {
                        HorizontalAlign::Right => (width, "end"),
                        HorizontalAlign::Center | HorizontalAlign::CenterContinuous => (width / 2., "middle"),
                        _ => (px(0.), "start"),
                    };
                    for (index, line) in lines.into_iter().enumerate() {
                        let y = baseline + line_height * index as f32;
                        let _ = write!(svg,
                            r#"<text x="{}" y="{}" text-anchor="{anchor}" font-family="{family}" text-decoration="{decoration}" xml:space="preserve">{}</text>"#,
                            f32::from(x), f32::from(y), xml_text(line),
                        );
                    }
                    svg.push_str("</g></svg>");
                    // GPUI keys SVG sprites by path and size, even for in-memory data.
                    let mut key = DefaultHasher::new();
                    svg.hash(&mut key);
                    let _ = w.paint_svg(
                        ink_bounds,
                        format!("sheets-rotated-text-{:016x}", key.finish()).into(),
                        Some(svg.as_bytes()),
                        Default::default(),
                        color.into(),
                        cx,
                    );
                }
            }
        },
    )
    .absolute()
    .inset_0()
}

fn horizontal_offset(
    alignment: HorizontalAlign,
    available: Pixels,
    width: Pixels,
    indent: Pixels,
) -> Pixels {
    match alignment {
        HorizontalAlign::Right => available - width - indent,
        HorizontalAlign::Center | HorizontalAlign::CenterContinuous => (available - width) / 2.,
        _ => indent,
    }
}

fn vertical_offset(alignment: VerticalAlign, available: Pixels, height: Pixels) -> Pixels {
    match alignment {
        VerticalAlign::Top => px(1.),
        VerticalAlign::Bottom => available - height - px(1.),
        _ => (available - height) / 2.,
    }
}

fn xml_text(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}
