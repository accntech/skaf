//! Native PowerPoint preview using the positions and paint order stored in the deck.
use std::{rc::Rc, sync::Arc};

use gpui::{prelude::*, *};
use gpui_component::input::{Textarea, TextareaState};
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CanvasAction {
    Select(u32),
    Edit(u32),
    Bounds(u32, ShapeBounds),
}

type Action = Rc<dyn Fn(CanvasAction, &mut Window, &mut App)>;
type InlineEditor = Option<(u32, Entity<TextareaState>)>;

pub(crate) fn canvas(
    layout: &SlideLayout,
    selection: Option<u32>,
    width: f32,
    height: f32,
    colors: Colors,
    editor: InlineEditor,
    on_action: impl Fn(CanvasAction, &mut Window, &mut App) + 'static,
) -> Div {
    let scale = fit_scale(
        layout,
        width,
        height - if layout.approximate { 24. } else { 0. },
    );
    col()
        .debug_selector(|| "office-slide-canvas".into())
        .w_full()
        .items_center()
        .justify_center()
        .flex_none()
        .gap_1()
        .child(EditableCanvas {
            layout_key: layout.shapes.as_ptr() as usize,
            layout: layout.clone(),
            selection,
            scale,
            colors,
            editor,
            action: Rc::new(on_action),
        })
        .when(layout.approximate, |preview| {
            preview.child(
                row()
                    .text_xs()
                    .text_color(colors.muted)
                    .child("Some objects or styles are simplified in this preview."),
            )
        })
}

pub(crate) fn thumbnail(layout: &SlideLayout, width: f32, height: f32, colors: Colors) -> Div {
    let scale = fit_scale(layout, width, height);
    slide_surface(layout, scale, colors).children(
        layout
            .shapes
            .iter()
            .map(|shape| shape_element(shape, shape.bounds, scale, true)),
    )
}

fn fit_scale(layout: &SlideLayout, width: f32, height: f32) -> f32 {
    (width.max(1.) / layout.size.width_emu.max(1) as f32)
        .min(height.max(1.) / layout.size.height_emu.max(1) as f32)
}

fn slide_surface(layout: &SlideLayout, scale: f32, colors: Colors) -> Div {
    div()
        .relative()
        .flex_none()
        .w(px(layout.size.width_emu as f32 * scale))
        .h(px(layout.size.height_emu as f32 * scale))
        .border_1()
        .border_color(colors.line)
        .overflow_hidden()
        .bg(rgb(layout.background))
}

#[derive(Clone, Copy)]
enum DragOperation {
    Move,
    Resize([i8; 2]),
}

#[derive(Clone, Copy)]
struct DragStart {
    id: u32,
    origin: Point<Pixels>,
    original: ShapeBounds,
    operation: DragOperation,
}

#[derive(Clone, Copy)]
struct ActiveDrag {
    start: DragStart,
    preview: ShapeBounds,
}

#[derive(Clone, Copy, Default)]
enum Drag {
    #[default]
    Idle,
    Pressed(DragStart),
    Active(ActiveDrag),
}

impl Drag {
    fn active(self) -> Option<ActiveDrag> {
        match self {
            Self::Active(drag) => Some(drag),
            _ => None,
        }
    }

    fn update(&mut self, position: Point<Pixels>, scale: f32) -> bool {
        let (start, previous) = match *self {
            Self::Idle => return false,
            Self::Pressed(start) => (start, None),
            Self::Active(drag) => (drag.start, Some(drag.preview)),
        };
        let delta = position - start.origin;
        if previous.is_none() && delta.x.abs().max(delta.y.abs()) < px(3.) {
            return false;
        }
        let delta_x = (f32::from(delta.x) / scale).round() as i64;
        let delta_y = (f32::from(delta.y) / scale).round() as i64;
        let original = start.original;
        let preview = match start.operation {
            DragOperation::Move => ShapeBounds {
                x: original.x.saturating_add(delta_x),
                y: original.y.saturating_add(delta_y),
                ..original
            },
            DragOperation::Resize([horizontal, vertical]) => {
                let (x, width) = resize(original.x, original.width, delta_x, horizontal);
                let (y, height) = resize(original.y, original.height, delta_y, vertical);
                ShapeBounds {
                    x,
                    y,
                    width,
                    height,
                }
            }
        };
        *self = Self::Active(ActiveDrag { start, preview });
        previous != Some(preview)
    }
}

fn resize(origin: i64, length: u64, delta: i64, grip: i8) -> (i64, u64) {
    match grip {
        -1 => {
            let offset = delta.min((length - 1) as i64);
            (
                origin.saturating_add(offset),
                length.saturating_add_signed(offset.saturating_neg()),
            )
        }
        1 => (origin, length.saturating_add_signed(delta).max(1)),
        _ => (origin, length),
    }
}

struct DragTarget {
    state: Entity<Drag>,
    id: u32,
    bounds: ShapeBounds,
    operation: DragOperation,
}

impl DragTarget {
    fn listen(self, element: Div) -> Div {
        element.on_mouse_down(MouseButton::Left, move |event, window, cx| {
            if event.click_count != 1 {
                return;
            }
            let start = DragStart {
                id: self.id,
                origin: event.position,
                original: self.bounds,
                operation: self.operation,
            };
            self.state.update(cx, |state, _| *state = Drag::Pressed(start));
            if matches!(self.operation, DragOperation::Resize(_)) {
                window.prevent_default();
                cx.stop_propagation();
            }
        })
    }
}

#[derive(IntoElement)]
struct EditableCanvas {
    // The projection stays in place while pointers are moving. Loading a
    // different slide creates a different gesture scope.
    layout_key: usize,
    layout: SlideLayout,
    selection: Option<u32>,
    scale: f32,
    colors: Colors,
    editor: InlineEditor,
    action: Action,
}

impl RenderOnce for EditableCanvas {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state =
            window.use_keyed_state(("office-slide-drag", self.layout_key as u64), cx, |_, _| {
                Drag::Idle
            });
        let active = state.read(cx).active();
        let selection = active.map(|drag| drag.start.id).or(self.selection);
        let scale = self.scale;
        let action = self.action.clone();
        let update = state.clone();
        let finish = move |event: &MouseUpEvent, window: &mut Window, cx: &mut App| {
            if event.button != MouseButton::Left {
                return;
            }
            let drag = update.update(cx, |state, cx| {
                let drag = std::mem::take(state);
                if drag.active().is_some() {
                    cx.notify();
                }
                drag
            });
            let mut drag = drag;
            drag.update(event.position, scale);
            if let Some(drag) = drag.active() {
                cx.stop_propagation();
                if drag.preview != drag.start.original {
                    action(
                        CanvasAction::Bounds(drag.start.id, drag.preview),
                        window,
                        cx,
                    );
                }
            }
        };
        let finish_outside = finish.clone();
        let movement = state.clone();
        let shapes = self.layout.shapes.iter().map(|shape| {
            let id = shape.id;
            let bounds = active
                .filter(|drag| drag.start.id == id)
                .map_or(shape.bounds, |drag| drag.preview);
            let editing = self.editor.as_ref().filter(|(target, _)| *target == id);
            let element = shape_element(shape, bounds, scale, editing.is_none());
            if let Some((_, input)) = editing {
                let run = shape
                    .paragraphs
                    .iter()
                    .flat_map(|paragraph| &paragraph.runs)
                    .next();
                let text_size = run.map_or(14., |run| {
                    run.size as f32 * EMU_PER_POINT as f32 * scale / 100.
                });
                let [left, top, right, bottom] = shape.insets;
                return element.child(
                    div().absolute().inset_0().child(
                        Textarea::new(input)
                            .aria_label(format!("Edit {}", shape.name))
                            .appearance(false)
                            .bordered(false)
                            .h(px(bounds.height as f32 * scale))
                            .pl(px(left as f32 * scale))
                            .pt(px(top as f32 * scale))
                            .pr(px(right as f32 * scale))
                            .pb(px(bottom as f32 * scale))
                            .text_size(px(text_size.max(10.)))
                            .when_some(run, |input, run| {
                                input
                                    .text_color(rgb(run.color))
                                    .when(run.bold, |input| input.font_weight(FontWeight::BOLD))
                                    .when(run.italic, |input| input.italic())
                                    .when_some(run.font.as_ref(), |input, font| {
                                        input.font_family(font.clone())
                                    })
                            }),
                    ),
                );
            }
            let edit_text = !shape.paragraphs.is_empty();
            let action = self.action.clone();
            let element = element.child(
                action_button(
                    ("office-slide-shape", u64::from(id)),
                    shape.name.clone(),
                    move |event, w, cx| {
                        let edit = edit_text
                            && match event {
                                ClickEvent::Mouse(click) => click.down.click_count == 2,
                                ClickEvent::Keyboard(_) => selection == Some(id),
                                ClickEvent::Touch(_) => false,
                            };
                        action(
                            if edit {
                                CanvasAction::Edit(id)
                            } else {
                                CanvasAction::Select(id)
                            },
                            w,
                            cx,
                        );
                    },
                )
                .plain()
                .square()
                .absolute()
                .inset_0()
                .size_full(),
            );
            if shape.editable && self.editor.is_none() {
                DragTarget {
                    state: state.clone(),
                    id,
                    bounds: shape.bounds,
                    operation: DragOperation::Move,
                }
                .listen(element)
            } else {
                element
            }
        });
        slide_surface(&self.layout, scale, self.colors)
            .capture_any_mouse_up(finish)
            .on_mouse_up_out(MouseButton::Left, finish_outside)
            .on_mouse_move(move |event, _, cx| {
                if event.pressed_button == Some(MouseButton::Left) {
                    movement.update(cx, |state, cx| {
                        if state.update(event.position, scale) {
                            cx.notify();
                        }
                    });
                }
            })
            .children(shapes)
            .when_some(selection, |surface, id| {
                let Some(shape) = self.layout.shapes.iter().find(|shape| shape.id == id) else {
                    return surface;
                };
                let bounds = active
                    .filter(|drag| drag.start.id == id)
                    .map_or(shape.bounds, |drag| drag.preview);
                surface
                    .child(selection_frame(bounds, scale, self.colors))
                    .when(shape.editable && self.editor.is_none(), |surface| {
                        surface.children(HANDLES.into_iter().map(|(grip, cursor)| {
                            let handle = resize_handle(bounds, scale, grip, cursor, self.colors);
                            DragTarget {
                                state: state.clone(),
                                id,
                                bounds: shape.bounds,
                                operation: DragOperation::Resize(grip),
                            }
                            .listen(handle)
                        }))
                    })
            })
    }
}

const HANDLES: [([i8; 2], CursorStyle); 8] = [
    ([-1, -1], CursorStyle::ResizeUpLeftDownRight),
    ([0, -1], CursorStyle::ResizeUpDown),
    ([1, -1], CursorStyle::ResizeUpRightDownLeft),
    ([1, 0], CursorStyle::ResizeLeftRight),
    ([1, 1], CursorStyle::ResizeUpLeftDownRight),
    ([0, 1], CursorStyle::ResizeUpDown),
    ([-1, 1], CursorStyle::ResizeUpRightDownLeft),
    ([-1, 0], CursorStyle::ResizeLeftRight),
];

fn selection_frame(bounds: ShapeBounds, scale: f32, colors: Colors) -> Div {
    div()
        .absolute()
        .left(px(bounds.x as f32 * scale))
        .top(px(bounds.y as f32 * scale))
        .w(px(bounds.width as f32 * scale))
        .h(px(bounds.height as f32 * scale))
        .border_1()
        .border_color(colors.accent)
}

fn resize_handle(
    bounds: ShapeBounds,
    scale: f32,
    grip: [i8; 2],
    cursor: CursorStyle,
    colors: Colors,
) -> Div {
    let [horizontal, vertical] = grip.map(|axis| (f32::from(axis) + 1.) * 0.5);
    let x = (bounds.x as f32 + bounds.width as f32 * horizontal) * scale;
    let y = (bounds.y as f32 + bounds.height as f32 * vertical) * scale;
    div()
        .absolute()
        .left(px(x - 6.))
        .top(px(y - 6.))
        .size(px(12.))
        .flex()
        .items_center()
        .justify_center()
        .cursor(cursor)
        .child(
            div()
                .size(px(6.))
                .bg(colors.bg)
                .border_1()
                .border_color(colors.accent),
        )
}

fn shape_element(shape: &SlideShape, bounds: ShapeBounds, scale: f32, show_text: bool) -> Div {
    let plot = |value: u32| px(value as f32 * scale);
    let [left, top, right, bottom] = shape.insets;
    let id = shape.id;
    let width = bounds.width as f32 * scale;
    let height = bounds.height as f32 * scale;
    let left = plot(left).min(px(width * 0.3));
    let right = plot(right).min(px(width * 0.3));
    let top = plot(top).min(px(height * 0.3));
    let bottom = plot(bottom).min(px(height * 0.3));
    col()
        .absolute()
        .left(px(bounds.x as f32 * scale))
        .top(px(bounds.y as f32 * scale))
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
        .when(show_text, |element| {
            element.child(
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
        })
}

fn paragraph_element(paragraph: &SlideParagraph, scale: f32) -> Div {
    let mut text = if paragraph.bullets {
        String::from("•  ")
    } else {
        String::new()
    };
    let mut highlights = Vec::new();
    let mut fonts = Vec::new();
    let mut font_size = 100;
    for run in &paragraph.runs {
        font_size = font_size.max(run.size);
        if run.text.is_empty() {
            continue;
        }
        let start = text.len();
        text.push_str(&run.text);
        let range = start..text.len();
        if let Some(font) = run.font.as_ref() {
            fonts.push((range.clone(), font.clone().into()));
        }
        highlights.push((
            range,
            HighlightStyle {
                color: Some(rgb(run.color).into()),
                font_weight: run.bold.then_some(FontWeight::BOLD),
                font_style: run.italic.then_some(FontStyle::Italic),
                underline: run.underline.then_some(UnderlineStyle {
                    thickness: px(0.75),
                    color: Some(rgb(run.color).into()),
                    wavy: false,
                }),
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
        .child(
            StyledText::new(text)
                .with_highlights(highlights)
                .with_font_family_overrides(fonts),
        )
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
    use super::{CanvasAction, canvas, default_text_box};
    use gpui::{
        Context, Modifiers, MouseButton, Render, TestAppContext, VisualTestContext, Window, point,
        px, size,
    };
    use skaf_slides_engine::{ShapeBounds, SlideLayout};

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
        drag_changes: Vec<(u32, ShapeBounds)>,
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
                None,
                move |action, _, cx| {
                    let _ = weak.update(cx, |preview, cx| {
                        match action {
                            CanvasAction::Select(id) => preview.selected = Some(id),
                            CanvasAction::Bounds(id, bounds) => {
                                preview.drag_changes.push((id, bounds))
                            }
                            CanvasAction::Edit(_) => {}
                        }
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
            drag_changes: Vec::new(),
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

    #[gpui::test]
    fn moving_a_shape_commits_once_on_release(cx: &mut TestAppContext) {
        cx.update(ui::init);
        let bytes = skaf_slides_engine::new_presentation().unwrap();
        let editor = skaf_slides_engine::PresentationEditor::open(&bytes).unwrap();
        let layout = editor.slide_layout(0).unwrap();
        let shape = &layout.shapes[1];
        let original = shape.bounds;
        let id = shape.id;
        assert!(shape.editable);
        let window = cx.open_window(size(px(660.), px(400.)), |_, _| Preview {
            layout,
            selected: None,
            drag_changes: Vec::new(),
        });
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        let start = visual
            .debug_bounds("office-slide-shape-3")
            .unwrap()
            .center();
        let end = start + point(px(24.), px(-14.));
        let modifiers = Modifiers::default();
        visual.simulate_mouse_down(start, MouseButton::Left, modifiers);
        visual.simulate_mouse_move(
            start + point(px(10.), px(-8.)),
            MouseButton::Left,
            modifiers,
        );
        visual.simulate_mouse_move(end, MouseButton::Left, modifiers);
        cx.read(|cx| assert!(window.read(cx).unwrap().drag_changes.is_empty()));
        visual.simulate_mouse_up(end, MouseButton::Left, modifiers);
        cx.read(|cx| {
            let preview = window.read(cx).unwrap();
            assert_eq!(preview.drag_changes.len(), 1);
            let (observed, bounds) = preview.drag_changes[0];
            assert_eq!(observed, id);
            assert!(bounds.x > original.x && bounds.y < original.y);
            assert_eq!(bounds.width, original.width);
            assert_eq!(bounds.height, original.height);
            assert_eq!(preview.selected, None);
        });
    }
}
