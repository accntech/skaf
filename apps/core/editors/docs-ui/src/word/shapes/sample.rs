//! Pick a color from the rendered document, excluding selection handles and other UI.
use super::*;
use skaf_docs::doc::props::Rgb;

pub(super) struct Sample {
    command: &'static str,
    pos: Pos,
    revision: u64,
    reopen: bool,
}

pub(in crate::word) trait WordShapesSampleExt: crate::Host {
    fn sample_shape_color(
        &mut self,
        command: &'static str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.word_mut() else { return };
        let Some((pos, _)) = tab.drawing_frame_selection() else {
            return;
        };
        let reopen = crate::ui::compact_workspace(f32::from(w.viewport_size().width));
        tab.shapes.cancel();
        tab.shapes.mode = Mode::Sample(Sample {
            command,
            pos,
            revision: tab.session.rev(),
            reopen,
        });
        if reopen {
            tab.inspector = false;
        }
        w.focus(self.focus(), cx);
        cx.notify();
    }

    fn finish_sampling(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(tab) = self.word_mut() else {
            return false;
        };
        let sample = match std::mem::take(&mut tab.shapes.mode) {
            Mode::Sample(sample) => sample,
            other => {
                tab.shapes.mode = other;
                return false;
            }
        };
        if sample.reopen && tab.panel == DocsPanel::Picture {
            tab.inspector = true;
        }
        w.focus(self.focus(), cx);
        cx.notify();
        true
    }

    fn apply_page_sample(
        &mut self,
        page: usize,
        at: Point<Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.word() else { return };
        let Mode::Sample(sample) = &tab.shapes.mode else {
            return;
        };
        let command = sample.command;
        let revision = sample.revision;
        if tab.session.rev() != revision
            || !tab.session.also_selected.is_empty()
            || !tab.command_enabled(command)
            || tab
                .drawing_frame_selection()
                .is_none_or(|(pos, _)| pos != sample.pos)
        {
            self.finish_sampling(w, cx);
            return;
        }
        let sheet = tab.viewport.stack.sheet(page);
        let p = at - tab.bounds.get().origin - sheet.origin;
        let Some(color) = tab
            .rasters
            .image(page)
            .and_then(|image| sample_pixel(image, p.x / sheet.size.width, p.y / sheet.size.height))
        else {
            self.message("Wait for the page to load, then pick a color.", cx);
            return;
        };
        self.finish_sampling(w, cx);
        self.run_word(command, json!({"color":color.hex()}), w, cx);
        if let Some(tab) = self.word_mut()
            && tab.session.rev() != revision
        {
            tab.remember_shape_color(color);
        }
    }
}
impl<T: crate::Host> WordShapesSampleExt for T {}

fn sample_pixel(image: &RenderImage, x: f32, y: f32) -> Option<Rgb> {
    if !(0.0..1.).contains(&x) || !(0.0..1.).contains(&y) {
        return None;
    }
    let size = image.size(0);
    let width = usize::from(size.width);
    let height = usize::from(size.height);
    let i = (y * height as f32) as usize * width + (x * width as f32) as usize;
    let &[b, g, r, a] = image.as_bytes(0)?.as_chunks::<4>().0.get(i)?;
    // Transparent document pixels are displayed over the white paper surface.
    let channel = |v: u8| 255 - ((255 - u16::from(v)) * u16::from(a) / 255) as u8;
    Some(Rgb(channel(r), channel(g), channel(b)))
}

#[cfg(test)]
mod tests {
    use super::{Rgb, sample_pixel};
    #[test]
    fn sample_bgra_page_coordinates() {
        let image = ::ui::raster(2, 1, vec![0, 0, 0, 0, 10, 35, 180, 255]).unwrap();
        assert_eq!(sample_pixel(&image, 0.1, 0.5), Some(Rgb::WHITE));
        assert_eq!(sample_pixel(&image, 0.95, 0.5), Some(Rgb(10, 35, 180)));
        assert_eq!(sample_pixel(&image, 1., 0.5), None);
    }
}
