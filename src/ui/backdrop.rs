use super::*;

/// Keep the clean frame for as long as the backdrop is mounted, including
/// the exit animation and switches from the command palette to another dialog.
pub(crate) fn dialog_backdrop(c: Colors) -> Stateful<Div> {
    let shade = rgba(if c.dark { 0x00000080 } else { 0x00000059 });
    div()
        .id("dialog-backdrop")
        .debug_selector(|| "dialog-backdrop".into())
        .absolute()
        .inset_0()
        .child(
            canvas(
                |_, w, cx| w.use_state(cx, |w, _| capture_backdrop(w)),
                move |bounds, snapshot, w, cx| {
                    if let Some(image) = snapshot.read(cx) {
                        // Combine dialogs cover only the workspace below the title bar.
                        let viewport = Bounds::new(Point::default(), w.viewport_size());
                        let _ = w.paint_image(
                            bounds,
                            viewport,
                            Corners::default(),
                            image.clone(),
                            0,
                            false,
                        );
                    }
                    w.paint_quad(fill(bounds, shade));
                },
            )
            .size_full(),
        )
}

fn capture_backdrop(window: &Window) -> Option<Arc<RenderImage>> {
    let image = window.render_to_image().ok()?;
    let (width, height) = image.dimensions();
    if width == 0 || height == 0 {
        return None;
    }
    // Blur a bounded, downsampled copy of the last frame before drawing the dialog.
    let factor = (0.5 / window.scale_factor()).min(768. / width.max(height) as f32);
    let reduced = image::imageops::resize(
        &image,
        (width as f32 * factor).round().max(1.) as u32,
        (height as f32 * factor).round().max(1.) as u32,
        image::imageops::FilterType::Nearest,
    );
    let radius = 8. * window.scale_factor() * factor;
    let mut blurred = image::imageops::fast_blur(&reduced, radius);
    // GPUI's RenderImage expects BGRA pixels.
    for pixel in blurred.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new([image::Frame::new(blurred)])))
}
