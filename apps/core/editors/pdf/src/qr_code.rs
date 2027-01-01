use super::*;
use ::ui::surface::SurfaceExt as _;
use skaf_docs::qr_code::Code;

pub(super) struct Preview {
    code: Code,
    pub(super) image: Arc<RenderImage>,
}

impl Preview {
    pub(super) fn new(text: &str) -> Result<Self> {
        let code = Code::new(text).map_err(|message| anyhow!(message))?;
        let pixels = image::DynamicImage::ImageLuma8(code.render(288)).into_rgba8();
        let image = Arc::new(RenderImage::new([image::Frame::new(pixels)]));
        Ok(Self { code, image })
    }

    pub(super) fn png(&self) -> Result<Arc<Vec<u8>>> {
        Ok(Arc::new(self.code.png()?))
    }
}

#[derive(Default)]
pub(super) enum PreviewState {
    #[default]
    Empty,
    Ready(Preview),
    Invalid(String),
}

impl PreviewState {
    pub(super) fn from_existing(text: &str) -> Self {
        Preview::new(text).map_or(Self::Empty, Self::Ready)
    }

    pub(super) fn preview(&self) -> Option<&Preview> {
        match self {
            Self::Ready(preview) => Some(preview),
            _ => None,
        }
    }

    pub(super) fn error(&self) -> Option<&String> {
        match self {
            Self::Invalid(error) => Some(error),
            _ => None,
        }
    }

    pub(super) fn update(&mut self, text: &str, cx: &mut Context<Editor>) {
        if let Self::Ready(old) = std::mem::take(self) {
            cx.defer(move |cx| cx.drop_image(old.image, None));
        }
        if !text.is_empty() {
            *self = match Preview::new(text) {
                Ok(preview) => Self::Ready(preview),
                Err(error) => Self::Invalid(error.to_string()),
            };
        }
    }
}

impl Editor {
    pub(super) fn qr_preview(&self, qr: Option<&Preview>, word: bool) -> Div {
        let colors = self.colors();
        let hint = match (word, self.doc()) {
            (true, _) => "Microsoft Word displays the QR code as a picture.",
            (false, Some(doc)) if doc.allows_modification() => {
                "Save a standalone image without changing the document."
            }
            (false, Some(_)) => "This document is read-only. You can save the code as a PNG.",
            (false, None) => "Open an image or PDF to place a code on it.",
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
        assert_eq!(png.width(), png.height());
        let (edge, y, _) = png
            .enumerate_pixels()
            .find(|(_, _, pixel)| pixel[0] == 0)
            .unwrap();
        assert_eq!(edge, y);
        assert!(edge >= 4 && edge % 4 == 0);
        assert_eq!(png.get_pixel(edge, edge)[0], 0);
        for (x, y, pixel) in png.enumerate_pixels() {
            if x.min(y) < edge || x.max(y) >= png.width() - edge {
                assert_eq!(pixel[0], 255);
            }
        }
    }
}
