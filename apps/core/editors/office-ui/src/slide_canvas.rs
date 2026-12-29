//! Native PowerPoint preview using the positions and paint order stored in the deck.
use std::sync::Arc;

use gpui::{prelude::*, *};
use skaf_slides_engine::{
    Align, EMU_PER_POINT, Geometry, PictureFormat, ShapeBounds, SlideLayout, SlideParagraph,
    SlidePicture, SlideShape, Vertical,
};
use ui::{Colors, action_button, col, row};

pub(crate) fn default_text_box(layout: &SlideLayout) -> ShapeBounds {
    let size = layout.size;
    let width = size.width_emu / 2;
    let height = size.height_emu / 9;
    let x = (size.width_emu - width) as i64 / 2;
    let y = (1..=7)
        .rev()
        .map(|index| (size.height_emu * index / 9) as i64)
        .find(|y| {
            layout.shapes.iter().all(|shape| {
                let other = shape.bounds;
                let right = other.x + other.width as i64;
                let bottom = other.y + other.height as i64;
                x + width as i64 <= other.x
                    || x >= right
                    || *y + height as i64 <= other.y
                    || *y >= bottom
            })
        })
        .unwrap_or((size.height_emu * 7 / 9) as i64);
    ShapeBounds {
        x,
        y,
        width: width.max(1),
        height: height.max(1),
    }
}

pub(crate) fn canvas(
    layout: &SlideLayout,
    selection: Option<u32>,
    width: f32,
    height: f32,
    colors: Colors,
    on_select: impl Fn(u32, &mut Window, &mut App) + 'static,
) -> Div {
    let width = width.max(1.);
    let height = (height - if layout.approximate { 24. } else { 0. }).max(1.);
    let scale = (width / layout.size.width_emu as f32).min(height / layout.size.height_emu as f32);
    let select = Arc::new(on_select);
    let slide = div()
        .relative()
        .flex_none()
        .w(px(layout.size.width_emu as f32 * scale))
        .h(px(layout.size.height_emu as f32 * scale))
        .border_1()
        .border_color(colors.line)
        .overflow_hidden()
        .bg(rgb(layout.background))
        .children(layout.shapes.iter().map(|shape| {
            let select = select.clone();
            let id = shape.id;
            shape_element(shape, scale, selection == Some(id), colors).child(
                action_button(
                    ("office-slide-shape", u64::from(id)),
                    shape.name.clone(),
                    move |_, w, cx| select(id, w, cx),
                )
                .plain()
                .square()
                .absolute()
                .inset_0()
                .size_full(),
            )
        }));
    col()
        .debug_selector(|| "office-slide-canvas".into())
        .w_full()
        .items_center()
        .justify_center()
        .flex_none()
        .gap_1()
        .child(slide)
        .when(layout.approximate, |preview| {
            preview.child(
                row()
                    .text_xs()
                    .text_color(colors.muted)
                    .child("Some objects or styles are simplified in this preview."),
            )
        })
}

fn shape_element(shape: &SlideShape, scale: f32, selected: bool, colors: Colors) -> Div {
    let plot = |value: u32| px(value as f32 * scale);
    let [left, top, right, bottom] = shape.insets;
    let id = shape.id;
    let width = shape.bounds.width as f32 * scale;
    let height = shape.bounds.height as f32 * scale;
    let left = plot(left).min(px(width * 0.3));
    let right = plot(right).min(px(width * 0.3));
    let top = plot(top).min(px(height * 0.3));
    let bottom = plot(bottom).min(px(height * 0.3));
    col()
        .absolute()
        .left(px(shape.bounds.x as f32 * scale))
        .top(px(shape.bounds.y as f32 * scale))
        .w(px(width))
        .h(px(height))
        .min_h_0()
        .min_w_0()
        .overflow_hidden()
        .when(shape.vertical == Vertical::Center, |shape| {
            shape.justify_center()
        })
        .when(shape.vertical == Vertical::Bottom, |shape| {
            shape.justify_end()
        })
        .when_some(shape.fill, |shape, fill| shape.bg(rgb(fill)))
        .when_some(shape.outline, |shape, outline| {
            shape.border_1().border_color(rgb(outline))
        })
        .when(selected, |shape| {
            shape.border_1().border_color(colors.accent)
        })
        .when(shape.geometry == Geometry::Ellipse, |shape| {
            shape.rounded_full()
        })
        .when(shape.geometry == Geometry::RoundedRectangle, |shape| {
            shape.rounded(px(0.12 * width.min(height)))
        })
        .when_some(shape.picture.clone(), |shape, picture| {
            shape.child(CanvasPicture {
                id,
                picture,
                width,
                height,
            })
        })
        .when(shape.geometry == Geometry::Placeholder, |element| {
            element
                .items_center()
                .justify_center()
                .bg(rgb(0xf0_f2f5))
                .border_1()
                .border_color(rgb(0xca_d1dc))
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(0x43_5066))
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .overflow_hidden()
                        .child(shape.name.clone()),
                )
        })
        .child(
            col()
                .min_w_0()
                .pl(left)
                .pt(top)
                .pr(right)
                .pb(bottom)
                .children(
                    shape
                        .paragraphs
                        .iter()
                        .map(|paragraph| paragraph_element(paragraph, scale)),
                ),
        )
}

fn paragraph_element(paragraph: &SlideParagraph, scale: f32) -> Div {
    let mut text = String::new();
    let mut highlights = Vec::new();
    let mut font_size = 100;
    for run in &paragraph.runs {
        font_size = font_size.max(run.size);
        if run.text.is_empty() {
            continue;
        }
        let start = text.len();
        text.push_str(&run.text);
        highlights.push((
            start..text.len(),
            HighlightStyle {
                color: Some(rgb(run.color).into()),
                font_weight: run.bold.then_some(FontWeight::BOLD),
                font_style: run.italic.then_some(FontStyle::Italic),
                ..HighlightStyle::default()
            },
        ));
    }
    let size = (font_size as f32 * EMU_PER_POINT as f32 / 100. * scale).max(1.);
    div()
        .min_w_0()
        .w_full()
        .flex_none()
        .text_size(px(size))
        .line_height(px(size * 1.17))
        .min_h(px(size * 1.17))
        .text_align(match paragraph.alignment {
            Align::Left => TextAlign::Left,
            Align::Center => TextAlign::Center,
            Align::Right => TextAlign::Right,
        })
        .child(StyledText::new(text).with_highlights(highlights))
}

#[derive(IntoElement)]
struct CanvasPicture {
    id: u32,
    picture: SlidePicture,
    width: f32,
    height: f32,
}

impl RenderOnce for CanvasPicture {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let data = self.picture.data;
        let state =
            window.with_element_namespace(("slide-picture", u64::from(self.id)), |window| {
                window.use_keyed_state(data.fingerprint, cx, |_, cx| {
                    let format = match data.format {
                        PictureFormat::Png => ImageFormat::Png,
                        PictureFormat::Jpeg => ImageFormat::Jpeg,
                    };
                    let image = Arc::new(Image::from_bytes(format, data.bytes.clone()));
                    image.claim_asset(cx);
                    cx.on_release(|image: &mut Arc<Image>, cx| image.clone().release_asset(cx))
                        .detach();
                    image
                })
            });
        let [left, top, right, bottom] = self.picture.crop.map(|value| value as f32 / 100_000.);
        let width = self.width / (1. - left - right).max(0.01);
        let height = self.height / (1. - top - bottom).max(0.01);
        img(state.read(cx).clone())
            .absolute()
            .left(px(-left * width))
            .top(px(-top * height))
            .w(px(width))
            .h(px(height))
            .object_fit(ObjectFit::Fill)
    }
}

#[cfg(all(test, debug_assertions))]
#[allow(
    clippy::unwrap_used,
    reason = "GPUI's test macro compiles the test body as an ordinary function"
)]
mod tests {
    use super::{canvas, default_text_box};
    use gpui::{Context, Modifiers, Render, TestAppContext, VisualTestContext, Window, px, size};
    use skaf_slides_engine::SlideLayout;

    #[test]
    fn new_text_box_prefers_space_away_from_existing_shapes() {
        let bytes = skaf_slides_engine::new_presentation().unwrap();
        let mut editor = skaf_slides_engine::PresentationEditor::open(&bytes).unwrap();
        let layout = editor.slide_layout(0).unwrap();
        let first = default_text_box(&layout);
        editor.insert_text_box(0, first, "One").unwrap();
        let second = default_text_box(&editor.slide_layout(0).unwrap());
        assert_ne!(first, second);
        assert!(first.y > second.y);
    }

    struct Preview {
        layout: SlideLayout,
        selected: Option<u32>,
    }

    impl Render for Preview {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
            let weak = cx.weak_entity();
            canvas(
                &self.layout,
                self.selected,
                600.,
                350.,
                ui::palette(cx),
                move |id, _, cx| {
                    let _ = weak.update(cx, |preview, cx| {
                        preview.selected = Some(id);
                        cx.notify();
                    });
                },
            )
        }
    }

    #[gpui::test]
    fn slide_canvas_selects_the_positioned_object(cx: &mut TestAppContext) {
        cx.update(ui::init);
        let bytes = skaf_slides_engine::new_presentation().unwrap();
        let editor = skaf_slides_engine::PresentationEditor::open(&bytes).unwrap();
        let layout = editor.slide_layout(0).unwrap();
        let observed = layout.shapes[1].id;
        let window = cx.open_window(size(px(660.), px(400.)), |_, _| Preview {
            layout,
            selected: None,
        });
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        assert_eq!(observed, 3);
        let position = visual
            .debug_bounds("office-slide-shape-3")
            .unwrap()
            .center();
        visual.simulate_click(position, Modifiers::default());
        cx.read(|cx| assert_eq!(window.read(cx).unwrap().selected, Some(observed)));
    }
}
