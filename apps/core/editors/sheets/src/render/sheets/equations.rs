use gpui::{
    Bounds, Context, Div, Hsla, PathBuilder, Pixels, Window, canvas, div, point, prelude::*, px,
    rgb,
};
use gpui_component::WindowExt as _;
use skaf_sheets_engine::{EquationFace, EquationItem, EquationPathCommand, WorksheetEquation};
use ui::{InputState, action_button, col};

use super::OfficeView;
use crate::document::{Edits, Target};

impl OfficeView {
    pub(super) fn open_sheet_equation(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() || !self.allow_navigation(cx) {
            return;
        }
        let Some(Target::Cell(sheet, row, column)) = self.selection else {
            self.set_sheet_error(anyhow::anyhow!("Select a cell to anchor the equation."), cx);
            return;
        };
        let input = cx.new(|cx| InputState::new(w, cx).placeholder(r"\frac{x^2}{y}"));
        let editor = cx.weak_entity();
        w.open_dialog(cx, move |dialog, _, app| {
            let field = ui::field(&input, false, |input| input.aria_label("LaTeX equation"));
            let apply = action_button("sheets-insert-equation-submit", "Insert Equation", {
                let editor = editor.clone();
                let input = input.clone();
                move |_, w, cx| {
                    let source = input.read(cx).value().trim().to_owned();
                    if source.is_empty() {
                        return;
                    }
                    let _ = editor.update(cx, |view, cx| {
                        if view.index != sheet || view.busy() || !view.allow_navigation(cx) {
                            return;
                        }
                        let Some(mut book) = view.workbook_session().cloned() else {
                            return;
                        };
                        w.close_dialog(cx);
                        view.run(
                            w,
                            cx,
                            move || {
                                book.insert_worksheet_equation(sheet, (row, column), &source)?;
                                Ok(book)
                            },
                            |view, book, w, cx| {
                                if let Some(opened) = &mut view.opened {
                                    let old =
                                        std::mem::replace(&mut opened.edits, Edits::Workbook(book));
                                    let weight = old.snapshot_weight();
                                    view.history.apply(old, weight);
                                    view.refresh_sheet_results(w, cx);
                                    cx.notify();
                                }
                            },
                        );
                    });
                }
            })
            .primary()
            .labeled("sigma", "Insert Equation");
            ui::dialog::form(
                dialog,
                "sheets-insert-equation",
                "Insert Equation",
                col().child(field),
                apply,
                ui::palette(app),
            )
            .width(px(380.))
        });
    }
}

pub(in crate::render) fn worksheet_equation(
    equation: &WorksheetEquation,
    rect: Bounds<Pixels>,
    zoom: f32,
    foreground: Hsla,
    angle: f32,
) -> Div {
    let id = equation.id;
    let layout = &equation.layout;
    let height = layout.total_height();
    let padding = 8. * zoom;
    let width_px = f32::from(rect.size.width);
    let height_px = f32::from(rect.size.height);
    let scale = ((width_px - padding) / layout.width.max(0.01))
        .min((height_px - padding) / height.max(0.01))
        .max(0.);
    let left = (width_px - layout.width * scale) * 0.5;
    // The math layout reports each vertical position from its top edge.
    let top = (height_px - height * scale) * 0.5;
    let paint = move |color: Option<[u8; 3]>| {
        color
            .map(|[r, g, b]| Hsla::from(rgb(u32::from_be_bytes([0, r, g, b]))))
            .unwrap_or(foreground)
    };
    if angle != 0. {
        use super::drawing_artwork::{RotatedArtwork, svg_text};
        use std::{
            fmt::Write as _,
            hash::{DefaultHasher, Hash, Hasher},
        };
        let mut hash = DefaultHasher::new();
        equation.source.hash(&mut hash);
        let foreground = gpui::Rgba::from(foreground);
        let rgb = |color: gpui::Rgba| {
            [color.r, color.g, color.b].map(|channel| (channel * 255.).round() as u8)
        };
        let foreground_rgb = rgb(foreground);
        foreground_rgb.hash(&mut hash);
        zoom.to_bits().hash(&mut hash);
        let items = layout.items.clone();
        return div()
            .absolute().left(rect.left()).top(rect.top()).w(rect.size.width).h(rect.size.height)
            .debug_selector(move || format!("sheet-equation-{id}"))
            .child(RotatedArtwork {
                id: ("sheet-equation-rotation", id as usize),
                rect: Bounds::new(gpui::Point::default(), rect.size),
                angle,
                content_key: hash.finish(),
                content: Box::new(move |svg, _, _| {
                    let _ = write!(svg, r#"<g transform="translate({left} {top}) scale({scale})">"#);
                    let color = |color: Option<[u8; 3]>| {
                        let [r, g, b] = color.unwrap_or(foreground_rgb);
                        format!("#{r:02x}{g:02x}{b:02x}")
                    };
                    for item in items {
                        match item {
                            EquationItem::Glyph(glyph) => {
                                let (em, y) = glyph_position(glyph.face, glyph.height, glyph.depth, glyph.size, glyph.y);
                                let italic = if glyph.face.is_italic() { "italic" } else { "normal" };
                                let weight = if glyph.face.is_bold() { "bold" } else { "normal" };
                                let fill = color(glyph.color);
                                let attrs = format!(r#"fill="{fill}" font-style="{italic}" font-weight="{weight}""#);
                                svg_text(svg, &glyph.ch.to_string(), "Times New Roman,serif", em, (glyph.x, y), &attrs);
                            }
                            EquationItem::Rule(rule) => {
                                let _ = write!(svg, r#"<rect x="{}" y="{}" width="{}" height="{}" fill="{}"/>"#,
                                    rule.x, rule.y, rule.width, rule.height, color(rule.color));
                            }
                            EquationItem::Path(path) => {
                                let ink = color(path.color);
                                let (fill, stroke) = if path.fill { (ink.as_str(), "none") } else { ("none", ink.as_str()) };
                                let _ = write!(svg, r#"<path transform="translate({} {})" fill="{fill}" stroke="{stroke}" stroke-width="0.05" d=""#, path.x, path.y);
                                for command in &path.commands {
                                    let _ = match *command {
                                        EquationPathCommand::MoveTo(x, y) => write!(svg, "M{x} {y}"),
                                        EquationPathCommand::LineTo(x, y) => write!(svg, "L{x} {y}"),
                                        EquationPathCommand::QuadTo(cx, cy, x, y) => write!(svg, "Q{cx} {cy} {x} {y}"),
                                        EquationPathCommand::CubicTo(cx, cy, dx, dy, x, y) => write!(svg, "C{cx} {cy} {dx} {dy} {x} {y}"),
                                        EquationPathCommand::Close => write!(svg, "Z"),
                                    };
                                }
                                svg.push_str("\"/>");
                            }
                        }
                    }
                    svg.push_str("</g>");
                }),
            });
    }
    div()
        .absolute()
        .left(rect.left())
        .top(rect.top())
        .w(rect.size.width)
        .h(rect.size.height)
        .overflow_hidden()
        .debug_selector(move || format!("sheet-equation-{id}"))
        .children(layout.items.iter().map(|item| {
            match item {
                EquationItem::Glyph(glyph) => {
                    let (em, y) =
                        glyph_position(glyph.face, glyph.height, glyph.depth, glyph.size, glyph.y);
                    let font_size = (scale * em).max(1.);
                    let mut text = div()
                        .absolute()
                        .left(px(left + glyph.x * scale))
                        .top(px(top + y * scale - font_size * 0.8))
                        .font_family("Times New Roman")
                        .text_size(px(font_size))
                        .line_height(px(font_size))
                        .text_color(paint(glyph.color))
                        .debug_selector(|| format!("sheet-equation-{id}-glyph-{}", glyph.ch))
                        .child(glyph.ch.to_string());
                    if glyph.face.is_italic() {
                        text = text.italic();
                    }
                    if glyph.face.is_bold() {
                        text = text.font_weight(gpui::FontWeight::BOLD);
                    }
                    text.into_any_element()
                }
                EquationItem::Rule(rule) => div()
                    .absolute()
                    .left(px(left + rule.x * scale))
                    .top(px(top + rule.y * scale))
                    .w(px(rule.width * scale))
                    .h(px((rule.height * scale).max(0.5)))
                    .bg(paint(rule.color))
                    .debug_selector(|| format!("sheet-equation-{id}-rule"))
                    .into_any_element(),
                EquationItem::Path(outline) => {
                    let outline = outline.clone();
                    canvas(
                        |_, _, _| (),
                        move |bounds, _, w, _| {
                            let at = |x, y| {
                                point(
                                    bounds.left() + px(left + (outline.x + x) * scale),
                                    bounds.top() + px(top + (outline.y + y) * scale),
                                )
                            };
                            let mut path = if outline.fill {
                                PathBuilder::fill()
                            } else {
                                PathBuilder::stroke(px(0.05 * scale))
                            };
                            for command in &outline.commands {
                                match *command {
                                    EquationPathCommand::MoveTo(x, y) => path.move_to(at(x, y)),
                                    EquationPathCommand::LineTo(x, y) => path.line_to(at(x, y)),
                                    EquationPathCommand::QuadTo(cx, cy, x, y) => {
                                        path.curve_to(at(x, y), at(cx, cy))
                                    }
                                    EquationPathCommand::CubicTo(cx, cy, dx, dy, x, y) => {
                                        path.cubic_bezier_to(at(x, y), at(cx, cy), at(dx, dy))
                                    }
                                    EquationPathCommand::Close => path.close(),
                                }
                            }
                            if let Ok(path) = path.build() {
                                w.paint_path(path, paint(outline.color));
                            }
                        },
                    )
                    .absolute()
                    .size_full()
                    .into_any_element()
                }
            }
        }))
}

fn glyph_position(face: EquationFace, height: f32, depth: f32, size: f32, y: f32) -> (f32, f32) {
    match face {
        EquationFace::Large(_) => {
            let em = height + depth;
            (em, y + em * 0.8 - height)
        }
        _ => (size, y),
    }
}

#[cfg(test)]
mod tests {
    use std::{path::PathBuf, sync::Arc};

    use gpui::{
        AnyWindowHandle, AppContext as _, HeadlessAppContext, TestAppContext, VisualTestContext,
        px, size,
    };
    use skaf_sheets_engine::{WorkbookSession, new_workbook};

    use super::OfficeView;
    use crate::{PreparedOffice, Root};

    #[test]
    fn saved_equation_draws_as_office_math_in_the_native_sheet() -> anyhow::Result<()> {
        let output = std::env::var_os("SKAF_PRINT_CONTENT_CAPTURE").map(PathBuf::from);
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("Equation.xlsx");
        let mut book = WorkbookSession::open(new_workbook()?.into())?;
        book.insert_worksheet_equation(0, (2, 2), r"\frac{x^{2}+y^{2}}{\sqrt{z+1}} = 10")?;
        assert_eq!(book.worksheet_equations(0)[0].id, 1);
        std::fs::write(&path, book.save_bytes()?)?;
        let prepared = PreparedOffice::open(path)?;
        let mut app = HeadlessAppContext::with_platform(
            gpui_platform::current_text_system(),
            Arc::new(ui::SolarIcons),
            if output.is_some() {
                gpui_platform::current_headless_renderer
            } else {
                || Ok(None)
            },
        );
        app.update(|cx| {
            gpui_component::init(cx);
            ui::init(cx);
            cx.set_reduce_motion(true);
        });
        let window: AnyWindowHandle = app
            .open_window(size(px(1040.), px(680.)), |w, cx| {
                let workbook = cx.new(|cx| OfficeView::workbook_tab(Some(prepared), w, cx));
                cx.new(|cx| Root::new(workbook, w, cx))
            })?
            .into();
        app.run_until_parked();
        app.update_window(window, |_, w, cx| w.draw(cx).clear(cx))?;
        let mut test = TestAppContext::single();
        test.app = app.app.clone();
        let mut visual = VisualTestContext::from_window(window, &test);
        let frame = visual
            .debug_bounds("sheet-equation-1")
            .expect("equation frame");
        let numerator = visual
            .debug_bounds("sheet-equation-1-glyph-x")
            .expect("numerator");
        let denominator = visual
            .debug_bounds("sheet-equation-1-glyph-z")
            .expect("denominator");
        let rule = visual
            .debug_bounds("sheet-equation-1-rule")
            .expect("fraction or root rule");
        assert!(frame.top() <= numerator.top());
        assert!(numerator.top() < rule.top());
        assert!(rule.top() < denominator.bottom());
        assert!(denominator.bottom() <= frame.bottom());
        assert!(rule.bottom() <= frame.bottom());
        if let Some(output) = output {
            std::fs::create_dir_all(&output)?;
            app.capture_screenshot(window)?
                .save(output.join("worksheet-equation.png"))?;
        }
        Ok(())
    }
}
