use super::*;
use ::ui::surface::SurfaceExt as _;
use image::{GrayImage, Luma};
use qrcodegen::{QrCode, QrCodeEcc, QrSegment};
use std::io::Cursor;

pub(super) struct Preview {
    code: QrCode,
    pub(super) image: Arc<RenderImage>,
}

impl Preview {
    pub(super) fn new(text: &str) -> Result<Self> {
        const TOO_LONG: &str = "This text is too long for a QR code. Shorten it and try again.";
        // Even numeric mode cannot fit more than 5,596 digits at level M.
        ensure!(text.len() <= 5596, TOO_LONG);
        ensure!(!text.trim().is_empty(), "Enter text or a URL.");
        let mut segments = QrSegment::make_segments(text);
        if !text.is_ascii() {
            // Explicit UTF-8 for readers that would otherwise assume Latin-1.
            segments.insert(0, QrSegment::make_eci(26));
        }
        let code =
            QrCode::encode_segments(&segments, QrCodeEcc::Medium).map_err(|_| anyhow!(TOO_LONG))?;
        let pixels = image::DynamicImage::ImageLuma8(render(&code, 288)).into_rgba8();
        let image = Arc::new(RenderImage::new([image::Frame::new(pixels)]));
        Ok(Self { code, image })
    }

    pub(super) fn png(&self) -> Result<Arc<Vec<u8>>> {
        let mut bytes = Cursor::new(Vec::new());
        render(&self.code, 768).write_to(&mut bytes, image::ImageFormat::Png)?;
        Ok(Arc::new(bytes.into_inner()))
    }
}

// Keep whole pixels per module and the four-module white quiet zone in both outputs.
fn render(code: &QrCode, target: u32) -> GrayImage {
    let modules = code.size() as u32 + 8;
    let scale = (target / modules).max(1);
    let side = modules * scale;
    GrayImage::from_fn(side, side, |x, y| {
        let black = code.get_module((x / scale) as i32 - 4, (y / scale) as i32 - 4);
        Luma([if black { 0 } else { 255 }])
    })
}

pub(super) fn update(
    slot: &mut Option<Preview>,
    text: &str,
    cx: &mut Context<Editor>,
) -> Option<String> {
    if let Some(old) = slot.take() {
        cx.defer(move |cx| cx.drop_image(old.image, None));
    }
    if text.is_empty() {
        return None;
    }
    match Preview::new(text) {
        Ok(qr) => {
            *slot = Some(qr);
            None
        }
        Err(error) => Some(error.to_string()),
    }
}

impl Editor {
    pub(super) fn qr_preview(&self, qr: Option<&Preview>) -> Div {
        let colors = self.colors();
        let hint = match self.doc() {
            Some(doc) if doc.allows_modification() => {
                "Save a standalone image without changing the document."
            }
            Some(_) => "This document is read-only. You can save the code as a PNG.",
            None => "Open an image or PDF to place a code on it.",
        };
        let preview = row().size(px(144.)).flex_none().justify_center();
        let preview = match qr {
            Some(qr) => preview.child(img(qr.image.clone()).size_full()),
            None => preview.child(icon("qr-code", 40.).text_color(colors.muted)),
        };
        row()
            .mt(px(20.))
            .p(px(12.))
            .gap(px(16.))
            .flex_none()
            .squircle(px(8.), colors.footer)
            .child(preview)
            .child(
                col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(6.))
                    .text_size(px(13.))
                    .line_height(px(18.))
                    .child(div().font_weight(FontWeight::MEDIUM).child("Preview"))
                    .child(div().text_color(colors.muted).child(hint)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Command, Editor, Form, Preferences, Preview, Root};
    use gpui::{AppContext as _, TestAppContext, VisualTestContext, px, size};

    #[test]
    fn qr_rejects_blank_and_oversized_payloads() {
        assert!(Preview::new("   ").is_err());
        assert!(Preview::new(&"a".repeat(3000)).is_err());
        assert!(Preview::new(&"0".repeat(6000)).is_err());
    }

    #[gpui::test]
    fn qr_from_home_saves_a_square_png_with_a_white_border(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            cx.set_reduce_motion(true);
        });
        let window = cx.open_window(size(px(780.), px(530.)), |w, cx| {
            let view = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
            view.update(cx, |editor, cx| {
                editor.dispatch(Command::Home, w, cx);
                editor.dispatch(Command::Ask(Form::Commands), w, cx);
            });
            Root::new(view, w, cx)
        });
        let mut view = VisualTestContext::from_window(window.into(), cx);
        view.simulate_input("qrcode");
        view.simulate_keystrokes("enter");
        view.simulate_input("Café • 東京");
        view.simulate_keystrokes("enter");
        assert!(cx.did_prompt_for_new_path());
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("code.png");
        cx.simulate_new_path_selection(|_| Some(path.clone()));
        view.run_until_parked();
        let png = image::open(path).unwrap().into_luma8();
        let modules = Preview::new("Café • 東京").unwrap().code.size() as u32 + 8;
        let scale = png.width() / modules;
        assert_eq!(png.dimensions(), (modules * scale, modules * scale));
        let edge = 4 * scale;
        assert_eq!(png.get_pixel(edge, edge)[0], 0);
        for (x, y, pixel) in png.enumerate_pixels() {
            if x.min(y) < edge || x.max(y) >= png.width() - edge {
                assert_eq!(pixel[0], 255);
            }
        }
    }
}
