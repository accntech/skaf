use std::{
    fmt::Write as _,
    hash::{DefaultHasher, Hash, Hasher},
    sync::Arc,
};

use desktop_shell::handles::BoxFrame;
use gpui::{
    App, AppContext as _, Bounds, DevicePixels, IntoElement, ObjectFit, Pixels, Point, RenderImage,
    SvgSize, Task, Window, div, img, point, prelude::*, px, size,
};

pub(in crate::render) fn coordinates(point: Point<Pixels>) -> [f64; 2] {
    [f64::from(f32::from(point.x)), f64::from(f32::from(point.y))]
}

pub(in crate::render) fn pixels([x, y]: [f64; 2]) -> Point<Pixels> {
    point(px(x as f32), px(y as f32))
}

pub(in crate::render) fn box_frame(rect: Bounds<Pixels>, angle: f32) -> BoxFrame {
    let [left, top] = coordinates(rect.origin);
    let [right, bottom] = coordinates(rect.bottom_right());
    BoxFrame {
        angle: f64::from(angle),
        ..BoxFrame::from_rect([left, top, right, bottom])
    }
}

pub(in crate::render) fn rotated_bounds(frame: BoxFrame) -> Bounds<Pixels> {
    let [left, top, right, bottom] = frame.bounds();
    Bounds::from_corners(pixels([left, top]), pixels([right, bottom]))
}

pub(in crate::render) fn escape(text: &str) -> String {
    let mut xml = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => xml.push_str("&amp;"),
            '<' => xml.push_str("&lt;"),
            '>' => xml.push_str("&gt;"),
            '"' => xml.push_str("&quot;"),
            other => xml.push(other),
        }
    }
    xml
}

#[derive(Default)]
struct Preview {
    image: Option<Arc<RenderImage>>,
    _task: Option<Task<()>>,
}

#[derive(IntoElement)]
pub(in crate::render) struct RotatedArtwork {
    pub id: (&'static str, usize),
    pub rect: Bounds<Pixels>,
    pub angle: f32,
    pub content_key: u64,
    pub content: Box<dyn FnOnce(&mut String, f32, f32) + Send>,
}

impl RenderOnce for RotatedArtwork {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let bounds = rotated_bounds(box_frame(self.rect, self.angle));
        let width = f32::from(self.rect.size.width);
        let height = f32::from(self.rect.size.height);
        let outer_width = f32::from(bounds.size.width);
        let outer_height = f32::from(bounds.size.height);
        let scale = window
            .scale_factor()
            .min(2048. / outer_width.max(1.))
            .min(2048. / outer_height.max(1.));
        let mut hash = DefaultHasher::new();
        self.content_key.hash(&mut hash);
        for value in [width, height, scale, self.angle] {
            value.to_bits().hash(&mut hash);
        }
        let state = window.with_element_namespace(self.id, |window| {
            window.use_keyed_state::<Preview>(hash.finish(), cx, |_, cx| {
                let renderer = cx.svg_renderer();
                let angle = self.angle;
                let content = self.content;
                let render = cx.background_spawn(async move {
                    let mut svg = format!(
                        r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="{outer_width}" height="{outer_height}"><g transform="translate({} {}) rotate({angle}) translate({} {})"><svg width="{width}" height="{height}" overflow="hidden">"#,
                        outer_width / 2., outer_height / 2., -width / 2., -height / 2.,
                    );
                    content(&mut svg, width, height);
                    svg.push_str("</svg></g></svg>");
                    let parsed = renderer.parse_svg(svg.as_bytes()).ok()?;
                    let side = |points: f32| DevicePixels((points * scale).ceil().max(1.) as i32);
                    renderer.render_parsed(&parsed, SvgSize::ExactSize(size(side(outer_width), side(outer_height)))).ok()
                });
                let task = cx.spawn(async move |state, cx| {
                    let image = render.await;
                    let _ = state.update(cx, |preview, cx| {
                        preview.image = image;
                        cx.notify();
                    });
                });
                Preview { image: None, _task: Some(task) }
            })
        });
        div()
            .absolute()
            .left(bounds.left())
            .top(bounds.top())
            .w(bounds.size.width)
            .h(bounds.size.height)
            .children(
                state
                    .read(cx)
                    .image
                    .clone()
                    .map(|image| img(image).size_full().object_fit(ObjectFit::Fill)),
            )
    }
}

pub(in crate::render) fn svg_text(
    svg: &mut String,
    text: &str,
    font: &str,
    size: f32,
    at: (f32, f32),
    attrs: &str,
) {
    let (x, y) = at;
    let _ = write!(
        svg,
        r#"<text x="{x}" y="{y}" font-family="{font}" font-size="{size}" {attrs}>{}</text>"#,
        escape(text)
    );
}
