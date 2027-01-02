use std::{cell::Cell, rc::Rc};

use gpui::{App, Bounds, Context, Div, PathBuilder, Pixels, Window, canvas, prelude::*, px, rgb};
use gpui_component::WindowExt as _;
use skaf_sheets_engine::{ShapePreset, WorksheetShape};
use ui::{InputState, action_button, col, row};

use super::OfficeView;
use crate::document::{DraftValue, Edits, Target};

#[derive(Clone, Copy)]
pub(super) enum DrawingTool {
    Shapes,
    Icons,
    TextBox,
    WordArt,
}

impl DrawingTool {
    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Shapes => "Shapes",
            Self::Icons => "Icons",
            Self::TextBox => "Text Box",
            Self::WordArt => "WordArt",
        }
    }

    pub(super) fn symbol(self) -> &'static str {
        match self {
            Self::Shapes => "layout-grid",
            Self::Icons => "star",
            Self::TextBox => "type",
            Self::WordArt => "pencil",
        }
    }

    fn choices(self) -> &'static [ShapePreset] {
        use ShapePreset::*;
        match self {
            Self::Shapes => &[Rectangle, RoundedRectangle, Ellipse, Diamond, RightArrow],
            Self::Icons => &[Star, Heart, Lightning],
            Self::TextBox => &[TextBox],
            Self::WordArt => &[WordArt],
        }
    }
}

const COLORS: [(&str, u32); 5] = [
    ("Blue", 0x3459ae),
    ("Teal", 0x087f76),
    ("Purple", 0x7152aa),
    ("Orange", 0xbe570d),
    ("Ink", 0x273246),
];

impl OfficeView {
    pub(super) fn open_sheet_drawing(
        &mut self,
        tool: DrawingTool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.allow_navigation(cx) {
            return;
        }
        let Some(Target::Cell(sheet, r, c)) = self.selection else {
            return;
        };
        let revision = self.history.revision();
        let preset = Rc::new(Cell::new(tool.choices()[0]));
        let paint = Rc::new(Cell::new(COLORS[0].1));
        let text = cx.new(|cx| InputState::new(w, cx).placeholder("Text"));
        let this = cx.weak_entity();
        w.open_dialog(cx, move |dialog, _, app| {
            let colors = ui::palette(app);
            let shown = preset.get();
            let name = tool.title();
            let controls = col()
                .gap_3()
                .when(tool.choices().len() > 1, |body| {
                    body.child(row().gap_2().flex_wrap().children(
                        tool.choices().iter().copied().map(|choice| {
                            let state = preset.clone();
                            action_button(choice.label(), choice.label(), move |_, w, _| {
                                state.set(choice);
                                w.refresh();
                            })
                            .outline()
                            .selected(shown == choice)
                            .labeled("", choice.label())
                        }),
                    ))
                })
                .child(
                    row()
                        .gap_2()
                        .flex_wrap()
                        .children(COLORS.map(|(label, value)| {
                            let state = paint.clone();
                            let selected = state.get() == value;
                            action_button(label, label, move |_, w, _| {
                                state.set(value);
                                w.refresh();
                            })
                            .outline()
                            .selected(selected)
                            .child(gpui::div().size(px(12.)).bg(rgb(value)))
                            .child(label)
                        })),
                )
                .when(!matches!(tool, DrawingTool::Icons), |body| {
                    body.child(ui::field(&text, false, |field| {
                        field.aria_label("Drawing text")
                    }))
                });
            let apply = {
                let (preset, paint, text, this) =
                    (preset.clone(), paint.clone(), text.clone(), this.clone());
                move |w: &mut Window, cx: &mut App| {
                    let shape = preset.get();
                    let ink = paint.get();
                    let label = text.read(cx).value().to_string();
                    if shape.text_box() && label.trim().is_empty() {
                        return false;
                    }
                    let _ = this.update(cx, |view, cx| {
                        if view.index != sheet
                            || view.history.revision() != revision
                            || !view.allow_navigation(cx)
                        {
                            view.set_sheet_error(
                                anyhow::anyhow!(
                                    "The worksheet changed. Open the drawing tool again."
                                ),
                                cx,
                            );
                            return;
                        }
                        let Some(mut book) = view.workbook_session().cloned() else {
                            return;
                        };
                        view.run(
                            w,
                            cx,
                            move || {
                                book.insert_worksheet_shape(sheet, (r, c), shape, &label, ink)?;
                                Ok(book)
                            },
                            |view, book, w, cx| {
                                if let Some(opened) = &mut view.opened {
                                    let previous =
                                        std::mem::replace(&mut opened.edits, Edits::Workbook(book));
                                    let weight = previous.snapshot_weight();
                                    view.history.apply(previous, weight);
                                    view.status = Some((false, "Drawing inserted.".into()));
                                    view.refresh_sheet_results(w, cx);
                                }
                            },
                        );
                    });
                    true
                }
            };
            let insert = action_button("sheets-insert-shape", "Insert", {
                let apply = apply.clone();
                move |_, w, cx| {
                    if apply(w, cx) {
                        w.close_dialog(cx);
                    }
                }
            })
            .primary()
            .labeled("", "Insert");
            ui::dialog::form(
                dialog,
                "sheets-drawing-tools",
                name,
                controls,
                insert,
                colors,
            )
            .width(px(440.))
            .on_ok(move |_, w, cx| apply(w, cx))
        });
    }

    pub(super) fn open_sheet_symbols(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.allow_navigation(cx) || !self.can_edit_selected_cell() {
            return;
        }
        let Some(target @ Target::Cell(sheet, r, c)) = self.selection else {
            return;
        };
        let Some(book) = self.workbook_session() else {
            return;
        };
        let Ok(cell) = book.cell(sheet, r, c) else {
            return;
        };
        if cell.formula.is_some() {
            self.set_sheet_error(
                anyhow::anyhow!("Select a cell without a formula to insert a text symbol."),
                cx,
            );
            return;
        }
        let original = cell.value.map_or_else(String::new, |value| value.text);
        let revision = self.history.revision();
        let this = cx.weak_entity();
        let symbol = cx.new(|cx| InputState::new(w, cx).placeholder("Symbol or text"));
        w.open_dialog(cx, move |dialog, w, app| {
            let buttons = row().flex_wrap().gap_1().children(
                [
                    "±", "×", "÷", "≈", "≠", "≤", "≥", "∞", "√", "π", "∑", "°", "Ω", "µ", "€", "£",
                    "¥", "₱", "✓", "→",
                ]
                .map(|glyph| {
                    let symbol = symbol.clone();
                    action_button(glyph, glyph, move |_, w, cx| {
                        symbol.update(cx, |input, cx| input.set_value(glyph, w, cx));
                    })
                    .outline()
                    .labeled("", glyph)
                }),
            );
            let contents =
                col()
                    .gap_3()
                    .child(buttons)
                    .child(ui::field(&symbol, false, |control| {
                        control.aria_label("Symbol")
                    }));
            let apply = {
                let (symbol, this, original) = (symbol.clone(), this.clone(), original.clone());
                move |w: &mut Window, app: &mut App| {
                    let glyph = symbol.read(app).value();
                    if glyph.is_empty() {
                        return false;
                    }
                    let _ = this.update(app, |view, cx| {
                        if view.selection != Some(target) || view.history.revision() != revision {
                            return;
                        }
                        view.stage(
                            target,
                            DraftValue::Text(format!("{original}{glyph}")),
                            w,
                            cx,
                        );
                    });
                    true
                }
            };
            let insert = action_button("sheets-symbol-apply", "Insert Symbol", {
                let apply = apply.clone();
                move |_, w, cx| {
                    if apply(w, cx) {
                        w.close_dialog(cx);
                    }
                }
            })
            .primary()
            .labeled("", "Insert Symbol");
            let _ = w;
            ui::dialog::form(
                dialog,
                "sheets-insert-symbol",
                "Insert Symbol",
                contents,
                insert,
                ui::palette(app),
            )
            .width(px(375.))
            .on_ok(move |_, w, cx| apply(w, cx))
        });
    }
}

pub(in crate::render) fn worksheet_shape(
    shape: &WorksheetShape,
    rect: Bounds<Pixels>,
    zoom: f32,
    angle: f32,
) -> Div {
    use super::drawing_artwork::{RotatedArtwork, box_frame, pixels, svg_text};
    use std::hash::{DefaultHasher, Hash, Hasher};
    let WorksheetShape {
        id,
        preset,
        text,
        fill,
        text_color,
        ..
    } = shape;
    let (id, preset, text, fill, foreground) = (*id, *preset, text.clone(), *fill, *text_color);
    let font_size = zoom
        * if preset == ShapePreset::WordArt {
            28.
        } else {
            14.
        };
    let weight = if preset == ShapePreset::WordArt {
        "bold"
    } else {
        "normal"
    };
    let rotated_text = (angle != 0. && !text.is_empty()).then(|| {
        let mut hash = DefaultHasher::new();
        text.hash(&mut hash);
        foreground.hash(&mut hash);
        font_size.to_bits().hash(&mut hash);
        weight.hash(&mut hash);
        let text = text.clone();
        RotatedArtwork {
            id: ("sheet-shape-text-rotation", id as usize),
            rect: Bounds::new(gpui::Point::default(), rect.size),
            angle,
            content_key: hash.finish(),
            content: Box::new(move |svg, width, height| {
                let attrs = format!(r##"fill="#{foreground:06x}" font-weight="{weight}" text-anchor="middle" dominant-baseline="central""##);
                svg_text(svg, &text.replace('\n', " "), "sans-serif", font_size, (width / 2., height / 2.), &attrs);
            }),
        }
    });
    gpui::div()
        .absolute()
        .left(rect.left())
        .top(rect.top())
        .w(rect.size.width)
        .h(rect.size.height)
        .debug_selector(move || format!("sheet-shape-{id}"))
        .when(angle == 0., |node| node.overflow_hidden())
        .flex()
        .items_center()
        .justify_center()
        .children(fill.map(|paint| {
            canvas(
                |_, _, _| (),
                move |bounds, _, w, _| {
                    let frame = box_frame(bounds, angle);
                    let at =
                        |x: f32, y: f32| {
                            pixels(frame.world([
                                frame.size[0] * f64::from(x),
                                frame.size[1] * f64::from(y),
                            ]))
                        };
                    let mut path = PathBuilder::fill();
                    match preset {
                        ShapePreset::Ellipse => {
                            for index in 0..48 {
                                let angle = std::f32::consts::TAU * index as f32 / 48.;
                                let p = at(0.5 + angle.cos() * 0.5, 0.5 + angle.sin() * 0.5);
                                if index == 0 {
                                    path.move_to(p);
                                } else {
                                    path.line_to(p);
                                }
                            }
                        }
                        ShapePreset::Heart => {
                            path.move_to(at(0.5, 0.94));
                            path.cubic_bezier_to(at(0.5, 0.24), at(0.0, 0.55), at(0.0, 0.0));
                            path.cubic_bezier_to(at(0.5, 0.94), at(1.0, 0.0), at(1.0, 0.55));
                        }
                        ShapePreset::Star => {
                            for index in 0..10 {
                                let angle = std::f32::consts::TAU * index as f32 / 10.
                                    - std::f32::consts::FRAC_PI_2;
                                let radius = if index % 2 == 0 { 0.5 } else { 0.23 };
                                let p = at(0.5 + angle.cos() * radius, 0.5 + angle.sin() * radius);
                                if index == 0 {
                                    path.move_to(p);
                                } else {
                                    path.line_to(p);
                                }
                            }
                        }
                        ShapePreset::RoundedRectangle => {
                            path.move_to(at(0.13, 0.));
                            path.line_to(at(0.87, 0.));
                            path.curve_to(at(1., 0.16), at(1., 0.));
                            path.line_to(at(1., 0.84));
                            path.curve_to(at(0.87, 1.), at(1., 1.));
                            path.line_to(at(0.13, 1.));
                            path.curve_to(at(0., 0.84), at(0., 1.));
                            path.line_to(at(0., 0.16));
                            path.curve_to(at(0.13, 0.), at(0., 0.));
                        }
                        _ => {
                            let vertices: &[(f32, f32)] = match preset {
                                ShapePreset::Diamond => {
                                    &[(0.5, 0.), (1., 0.5), (0.5, 1.), (0., 0.5)]
                                }
                                ShapePreset::RightArrow => &[
                                    (0., 0.24),
                                    (0.6, 0.24),
                                    (0.6, 0.),
                                    (1., 0.5),
                                    (0.6, 1.),
                                    (0.6, 0.76),
                                    (0., 0.76),
                                ],
                                ShapePreset::Lightning => &[
                                    (0.54, 0.),
                                    (0.20, 0.49),
                                    (0.50, 0.49),
                                    (0.37, 1.),
                                    (0.86, 0.36),
                                    (0.56, 0.36),
                                    (0.75, 0.),
                                ],
                                _ => &[(0., 0.), (1., 0.), (1., 1.), (0., 1.)],
                            };
                            path.move_to(at(vertices[0].0, vertices[0].1));
                            for &(x, y) in &vertices[1..] {
                                path.line_to(at(x, y));
                            }
                        }
                    }
                    path.close();
                    if let Ok(path) = path.build() {
                        w.paint_path(path, rgb(paint));
                    }
                },
            )
            .absolute()
            .inset_0()
        }))
        .children(rotated_text)
        .when(angle == 0. && !text.is_empty(), |node| {
            node.child(
                gpui::div()
                    .relative()
                    .text_center()
                    .truncate()
                    .text_color(rgb(foreground))
                    .font_weight(if preset == ShapePreset::WordArt {
                        gpui::FontWeight::BOLD
                    } else {
                        gpui::FontWeight::NORMAL
                    })
                    .text_size(px(font_size))
                    .child(text),
            )
        })
}

#[cfg(test)]
mod tests {
    use std::{path::PathBuf, sync::Arc};

    use gpui::{
        AnyWindowHandle, HeadlessAppContext, Modifiers, TestAppContext, VisualTestContext, size,
    };
    use skaf_sheets_engine::{CellValue, WorkbookSession, new_workbook};

    use super::*;
    use crate::{PreparedOffice, Root};

    #[test]
    fn drawing_and_sparkline_dialogs_insert_visible_editable_workbook_objects() -> anyhow::Result<()>
    {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("Drawings and sparklines.xlsx");
        let mut workbook = WorkbookSession::open(new_workbook()?.into())?;
        for (col, value) in [12., 9., 16., 21.].into_iter().enumerate() {
            workbook.set_cell(0, 1, col as u32, CellValue::Number(value))?;
        }
        std::fs::write(&path, workbook.save_bytes()?)?;
        let prepared = PreparedOffice::open(path)?;
        let output = std::env::var_os("SKAF_SHEET_DRAWING_CAPTURE").map(PathBuf::from);
        if let Some(output) = &output {
            std::fs::create_dir_all(output)?;
        }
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
        let mut editor = None;
        let window: AnyWindowHandle = app
            .open_window(size(px(1080.), px(650.)), |w, cx| {
                let view = cx.new(|cx| OfficeView::workbook_tab(Some(prepared), w, cx));
                editor = Some(view.clone());
                cx.new(|cx| Root::new(view, w, cx))
            })?
            .into();
        let editor = editor.unwrap();
        let mut harness = TestAppContext::single();
        harness.app = app.app.clone();
        let mut visual = VisualTestContext::from_window(window, &harness);
        let frame = |app: &mut HeadlessAppContext, file: &str| -> anyhow::Result<()> {
            app.run_until_parked();
            app.update_window(window, |_, w, cx| w.draw(cx).clear(cx))?;
            if let Some(output) = &output {
                app.capture_screenshot(window)?.save(output.join(file))?;
            }
            Ok(())
        };
        app.update_window(window, |_, w, cx| {
            editor.update(cx, |view, cx| {
                view.go_to_range((0, 1, 0), (0, 1, 3), w, cx);
                view.open_sheet_sparklines(w, cx);
            })
        })?;
        frame(&mut app, "sparkline-dialog.png")?;
        let button = visual
            .debug_bounds("sheets-sparkline-insert")
            .unwrap()
            .center();
        visual.simulate_click(button, Modifiers::default());
        frame(&mut app, "sparkline-on-sheet.png")?;
        assert!(visual.debug_bounds("sheet-sparkline-1-4").is_some());
        app.update_window(window, |_, w, cx| {
            editor.update(cx, |view, cx| {
                view.go_to_range((0, 4, 1), (0, 4, 1), w, cx);
                view.open_sheet_drawing(DrawingTool::Icons, w, cx);
            })
        })?;
        frame(&mut app, "drawing-dialog.png")?;
        let button = visual.debug_bounds("sheets-insert-shape").unwrap().center();
        visual.simulate_click(button, Modifiers::default());
        frame(&mut app, "drawing-on-sheet.png")?;
        assert!(visual.debug_bounds("sheet-shape-1").is_some());
        app.update(|cx| {
            let book = editor.read(cx).workbook_session().unwrap();
            assert_eq!(book.worksheet_shapes(0)[0].preset, ShapePreset::Star);
            assert_eq!(book.worksheet_sparklines(0).len(), 1);
        });
        Ok(())
    }
}
