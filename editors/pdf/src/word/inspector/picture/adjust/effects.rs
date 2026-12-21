use super::*;
use crate::word::inspector::formatting::word_choice_button;
use image::{ImageEncoder as _, codecs::png::PngEncoder};
use skaf_docs::picture_appearance;
use std::cell::OnceCell;

const COMMAND: &str = "picture.effects";
const EFFECTS: [(&str, &str); 6] = [
    ("None", "none"),
    ("Soften (blur)", "blur"),
    ("Sharpen", "sharpen"),
    ("Invert", "invert"),
    ("Posterize", "posterize"),
    ("Pixelate", "pixelate"),
];
type Thumbnails = [Option<Arc<RenderImage>>; EFFECTS.len()];

pub(super) fn menu(
    editor: &Editor,
    tab: &WordTab,
    c: Colors,
    cx: &Context<Editor>,
) -> impl IntoElement {
    let source = picture_source(tab);
    let selected = source
        .as_ref()
        .and_then(|(_, effect)| effect.as_deref())
        .unwrap_or("none");
    let (label, active) = EFFECTS
        .into_iter()
        .find(|(_, mode)| *mode == selected)
        .unwrap_or(EFFECTS[0]);
    let bytes = source.map(|(bytes, _)| bytes);
    editor.word_choice_menu(
        word_choice_button("word-picture-artistic-effects", "Artistic effects", label),
        ("Artistic effects", Side::Right),
        COMMAND,
        move |window, cx| {
            let previews = Rc::new(OnceCell::<Thumbnails>::new());
            if let Some(bytes) = bytes.clone() {
                let job = cx.background_spawn(async move {
                    let source = picture_appearance::source_bitmap(&bytes).unwrap_or(&bytes);
                    thumbnails(source).unwrap_or_default()
                });
                let previews = previews.clone();
                cx.spawn_in(window, async move |menu, cx| {
                    let ready = job.await;
                    _ = menu.update(cx, |_, cx| {
                        _ = previews.set(ready);
                        cx.notify();
                    });
                })
                .detach();
            }
            EFFECTS
                .into_iter()
                .enumerate()
                .map(|(i, (label, effect))| {
                    let previews = previews.clone();
                    (
                        PopupMenuItem::element(move |_, _| {
                            let tile = row()
                                .size(px(28.))
                                .flex_none()
                                .rounded(px(4.))
                                .border_1()
                                .border_color(c.line)
                                .bg(c.soft)
                                .overflow_hidden()
                                .justify_center();
                            let tile = match previews.get().and_then(|images| images[i].clone()) {
                                Some(image) => tile
                                    .debug_selector(move || {
                                        format!("word-picture-effect-preview-{effect}")
                                    })
                                    .child(img(image).size_full().object_fit(ObjectFit::Contain)),
                                None => tile.child(icon("image", 15.).text_color(c.muted)),
                            };
                            row()
                                .flex_1()
                                .py(px(3.))
                                .gap(px(8.))
                                .child(tile)
                                .child(div().flex_1().child(label))
                        })
                        .accessibility_label(label)
                        .checked(active == effect),
                        json!({"effect": effect}),
                    )
                })
                .collect()
        },
        cx,
    )
}

fn picture_source(tab: &WordTab) -> Option<(Arc<Vec<u8>>, Option<String>)> {
    let (_, InlineObject::Image { media, .. }) = skaf_docs::object_selection(&tab.session)? else {
        return None;
    };
    let images = &tab.session.doc.media;
    let current = images.get(media)?;
    if let Some((_, effect)) = picture_appearance::saved_settings(current) {
        return Some((current.clone(), effect));
    }
    let base = tab
        .session
        .picture_looks
        .get(media)
        .filter(|look| Arc::ptr_eq(current, &look.drawn))
        .and_then(|look| Some((images.get(&look.base)?.clone(), look.effect.clone())));
    Some(base.unwrap_or_else(|| (current.clone(), None)))
}

fn thumbnails(bytes: &[u8]) -> Option<Thumbnails> {
    const EDGE: u32 = 56;
    let decoded = skaf_docs::render::decode_pixmap(bytes)?;
    let (width, height) = (u32::from(decoded.width()), u32::from(decoded.height()));
    let source = image::ImageBuffer::<image::Rgba<u8>, _>::from_raw(
        width,
        height,
        decoded.data_as_u8_slice(),
    )?;
    let longest = width.max(height);
    let width = (width * EDGE / longest).max(1);
    let height = (height * EDGE / longest).max(1);
    let reduced = image::imageops::thumbnail(&source, width, height);
    let rgba = skaf_docs::render::Rendered {
        width,
        height,
        pixels: reduced.into_raw(),
    }
    .to_straight();
    let mut png = Vec::new();
    PngEncoder::new(&mut png)
        .write_image(&rgba, width, height, image::ExtendedColorType::Rgba8)
        .ok()?;

    let samples =
        picture_appearance::sample_effects(png, (width, height), EFFECTS.map(|(_, mode)| mode))?;
    Some(samples.map(|bytes| {
        let pixels = image::load_from_memory_with_format(&bytes?, image::ImageFormat::Png)
            .ok()?
            .into_rgba8();
        ui::raster(width, height, pixels.into_raw()).ok()
    }))
}
