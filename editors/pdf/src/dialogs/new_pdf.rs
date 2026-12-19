//! Blank paper presets. Keep preview proportions and PDF dimensions in sync.
use super::*;
use crate::editing::{Paper, Settings};

#[derive(Clone, Copy, PartialEq)]
enum PaperSize {
    Inches(f64, f64),
    Millimeters(f64, f64),
}

use PaperSize::{Inches, Millimeters};

fn size_of(paper: Paper) -> PaperSize {
    match paper {
        Paper::Letter => Inches(8.5, 11.),
        Paper::LongBond => Inches(8.5, 13.),
        Paper::Legal => Inches(8.5, 14.),
        Paper::A5 => Millimeters(148., 210.),
        Paper::A4 => Millimeters(210., 297.),
        Paper::A3 => Millimeters(297., 420.),
    }
}

#[derive(Clone, Copy, Default)]
pub struct NewPdf {
    paper: Paper,
    landscape: bool,
}

impl NewPdf {
    pub(crate) fn from_settings(settings: &Settings) -> Self {
        Self {
            paper: settings.paper,
            landscape: settings.landscape,
        }
    }

    fn dimensions(self) -> (f64, f64) {
        let (width, height) = match size_of(self.paper) {
            Inches(w, h) | Millimeters(w, h) => (w, h),
        };
        if self.landscape {
            (height, width)
        } else {
            (width, height)
        }
    }

    pub(super) fn points(self) -> (f64, f64) {
        let (w, h) = self.dimensions();
        let scale = match size_of(self.paper) {
            Inches(..) => 72.,
            Millimeters(..) => 72. / 25.4,
        };
        (w * scale, h * scale)
    }

    fn choice(
        self,
        id: &'static str,
        label: impl Into<SharedString>,
        selected: bool,
        c: Colors,
        cx: &Context<Editor>,
    ) -> ui::Control {
        ui::control(id, label, c)
            .without_pressed_fill()
            .debug_selector(move || id.to_string())
            .role(Role::RadioButton)
            .aria_toggled(selected.into())
            .aria_selected(selected)
            .surface(
                if selected { c.hover } else { c.bg },
                Some(if selected { c.primary } else { c.line }),
            )
            .on_click(cx.listener(move |editor, _, _, cx| {
                if let Some(Form::New(settings)) = editor.dialog.as_mut().map(|d| &mut d.form) {
                    *settings = self;
                    cx.notify();
                }
            }))
    }

    fn preset(self, paper: Paper, c: Colors, compact: bool, cx: &Context<Editor>) -> ui::Control {
        let selected = self.paper == paper;
        let option = Self { paper, ..self };
        let (w, h) = option.dimensions();
        let unit = match size_of(paper) {
            Inches(..) => "in",
            Millimeters(..) => "mm",
        };
        let caption = format!("{w} × {h} {unit}");
        let (w, h) = option.points();
        // Use the same scale for every sheet, with A3 as the largest.
        let scale = 44. / (420. * 72. / 25.4);
        let sheet = div()
            .w(px((w * scale).round() as f32))
            .h(px((h * scale).round() as f32))
            .bg(white())
            .border_1()
            .border_color(c.ring)
            .shadow_sm();
        option
            .choice(
                paper.label(),
                format!("{}, {caption}", paper.label()),
                selected,
                c,
                cx,
            )
            .relative()
            .flex_col()
            .justify_center()
            .w(px(if compact { 80. } else { 100. }))
            .h(px(98.))
            .child(row().justify_center().h(px(46.)).mb(px(4.)).child(sheet))
            .child(div().font_weight(FontWeight::MEDIUM).child(paper.label()))
            .child(
                div()
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .text_color(c.muted)
                    .child(caption),
            )
            .when(selected, |s| {
                s.child(
                    div()
                        .absolute()
                        .top(px(6.))
                        .right(px(6.))
                        .child(icon("check", 14.)),
                )
            })
    }

    pub(super) fn view(self, pages: Div, c: Colors, compact: bool, cx: &Context<Editor>) -> Div {
        let label = |text: &'static str| {
            div()
                .font_weight(FontWeight::MEDIUM)
                .line_height(px(18.))
                .child(text)
        };
        let sizes = col()
            .id("paper-sizes")
            .role(Role::RadioGroup)
            .aria_label("Paper size")
            .gap(px(8.))
            .child(label("Paper size"))
            .children(Paper::ALL.chunks(3).map(|papers| {
                row().gap(px(8.)).children(
                    papers
                        .iter()
                        .map(|&paper| self.preset(paper, c, compact, cx)),
                )
            }));
        let orientation = col()
            .id("paper-orientation")
            .role(Role::RadioGroup)
            .aria_label("Orientation")
            .gap(px(8.))
            .child(label("Orientation"))
            .child(
                div()
                    .flex()
                    .when(!compact, |s| s.flex_col())
                    .gap(px(8.))
                    .children(
                        [
                            (false, "Portrait", "rectangle-vertical"),
                            (true, "Landscape", "rectangle-horizontal"),
                        ]
                        .into_iter()
                        .map(|(landscape, title, symbol)| {
                            let selected = self.landscape == landscape;
                            Self { landscape, ..self }
                                .choice(title, title, selected, c, cx)
                                .when(compact, |s| s.flex_1())
                                .h(px(40.))
                                .px(px(10.))
                                .gap(px(8.))
                                .child(icon(symbol, 17.))
                                .child(title)
                                .child(spacer())
                                .when(selected, |s| s.child(icon("check", 15.)))
                        }),
                    ),
            );
        div()
            .flex()
            .when(compact, |s| s.flex_col())
            .items_stretch()
            .gap(px(20.))
            .child(sizes)
            .when(!compact, |s| s.child(div().w(px(1.)).bg(c.line)))
            .child(
                col()
                    .when(!compact, |s| s.flex_1())
                    .min_w_0()
                    .gap(px(16.))
                    .child(orientation)
                    .child(col().gap(px(8.)).child(label("Pages")).child(pages)),
            )
    }
}

#[cfg(test)]
mod tests {
    #[cfg(debug_assertions)]
    use super::{Editor, NewFile, Preferences, Root};
    use super::{NewPdf, Paper, Settings};
    #[cfg(debug_assertions)]
    use gpui::{
        AppContext as _, Modifiers, MouseButton, TestAppContext, VisualTestContext, px, size,
    };

    #[test]
    fn presets_use_pdf_points_and_rotate_without_rounding() {
        for (paper, (name, width, height)) in Paper::ALL.into_iter().zip([
            ("Letter", 612., 792.),
            ("Long Bond", 612., 936.),
            ("Legal", 612., 1008.),
            ("A5", 419.528, 595.276),
            ("A4", 595.276, 841.890),
            ("A3", 841.890, 1190.551),
        ]) {
            assert_eq!(paper.label(), name);
            let mut settings = Settings {
                paper,
                ..Settings::default()
            };
            let (w, h) = NewPdf::from_settings(&settings).points();
            assert!(
                (w - width).abs() < 0.001 && (h - height).abs() < 0.001,
                "{name}"
            );
            settings.landscape = true;
            assert_eq!(NewPdf::from_settings(&settings).points(), (h, w));
        }
    }

    #[cfg(debug_assertions)]
    #[gpui::test]
    fn creates_landscape_a4_and_reopens_with_letter_defaults(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut editor = None;
        let window = cx.open_window(size(px(780.), px(530.)), |w, cx| {
            let view = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
            editor = Some(view.clone());
            Root::new(view, w, cx)
        });
        let editor = editor.unwrap();
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        let open = |cx: &mut VisualTestContext| {
            cx.dispatch_action(NewFile);
            cx.update(|w, cx| w.draw(cx).clear(cx));
            cx.simulate_keystrokes("enter");
            cx.update(|w, cx| w.draw(cx).clear(cx));
        };
        cx.update(|w, cx| w.draw(cx).clear(cx));
        open(&mut cx);
        cx.simulate_keystrokes("3 shift-tab");
        cx.update(|w, cx| w.draw(cx).clear(cx));
        // GPUI activates a focused control on release. simulate_keystrokes only sends key down.
        cx.simulate_keystrokes("space");
        cx.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse("space").unwrap(),
        });
        cx.update(|_, cx| {
            let super::Form::New(settings) = editor.read(cx).dialog.as_ref().unwrap().form else {
                panic!("expected the New PDF dialog");
            };
            assert!(settings.landscape);
        });
        for id in ["A4", "accept"] {
            cx.update(|w, cx| w.draw(cx).clear(cx));
            let center = cx.debug_bounds(id).unwrap().center();
            cx.simulate_mouse_down(center, MouseButton::Left, Modifiers::default());
            cx.simulate_mouse_up(center, MouseButton::Left, Modifiers::default());
        }
        cx.update(|_, cx| {
            let editor = editor.read(cx);
            assert!(editor.dialog.is_none());
            let doc = editor.doc().unwrap();
            assert!(doc.dirty && doc.path.is_none());
            assert_eq!(doc.info.pages.len(), 3);
            for page in &doc.info.pages {
                assert!(
                    (page.width - 841.89).abs() < 0.01 && (page.height - 595.28).abs() < 0.01,
                    "unexpected page dimensions {} × {}",
                    page.width,
                    page.height
                );
            }
        });

        cx.update(|w, cx| w.draw(cx).clear(cx));
        open(&mut cx);
        cx.update(|w, cx| {
            let d = editor.read(cx).dialog.as_ref().expect("reopened");
            let input = d.input.as_ref().unwrap();
            assert_eq!(input.read(cx).value(), "1");
            assert!(input.read(cx).has_selection_focus(w, cx));
        });
        cx.simulate_keystrokes("enter");
        cx.update(|_, cx| {
            assert!(
                editor.read(cx).dialog.is_none(),
                "Enter should create the PDF, dialog error {:?}",
                editor.read(cx).dialog.as_ref().unwrap().error
            );
            let doc = editor.read(cx).doc().unwrap();
            assert_eq!(doc.info.pages.len(), 1);
            let page = &doc.info.pages[0];
            assert_eq!((page.width, page.height), (612., 792.));
        });
    }
}
