mod capture;
mod geometry;
mod inventory;
mod placement;
mod qr;

use super::{Draft, Drag, DragKind, ImageSource, dimensions, image_box, intersects, resized};
use crate::{Command, Edit, Editor, Panel, Preferences, Root, Tool};
use gpui::{AppContext as _, TestAppContext, VisualTestContext, point, px, size};
use std::sync::Arc;

use gpui::{Entity, MouseButton, Pixels, Point};
use skaf_pdf_engine::ContentTarget;

pub(super) fn page_fixture(path: &str) -> Arc<Vec<u8>> {
    let stream = format!("<< /Length {} >>\nstream\n{path}\nendstream", path.len());
    pdf_fixture([
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 500 580] /Contents 4 0 R >>",
        &stream,
    ])
}

fn pdf_fixture<const N: usize>(objects: [&str; N]) -> Arc<Vec<u8>> {
    use std::io::Write as _;
    let entries = N + 1;
    let mut pdf = b"%PDF-1.4\n".to_vec();
    let mut offsets = [0; N];
    for (index, object) in objects.into_iter().enumerate() {
        offsets[index] = pdf.len();
        write!(pdf, "{} 0 obj\n{object}\nendobj\n", index + 1).unwrap();
    }
    let xref = pdf.len();
    write!(pdf, "xref\n0 {entries}\n0000000000 65535 f \n").unwrap();
    for offset in offsets {
        writeln!(pdf, "{offset:010} 00000 n ").unwrap();
    }
    write!(
        pdf,
        "trailer\n<< /Size {entries} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n"
    )
    .unwrap();
    Arc::new(pdf)
}

fn picture_view(cx: &mut TestAppContext, overlap: bool) -> (Entity<Editor>, VisualTestContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        crate::menus::install(cx, Default::default());
        cx.set_reduce_motion(true);
    });
    let mut entity = None;
    let window = cx.open_window(size(px(1060.), px(780.)), |w, cx| {
        let editor = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        entity = Some(editor.clone());
        Root::new(editor, w, cx)
    });
    let editor = entity.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.update(|w, cx| {
        w.activate_window();
        editor.update(cx, |e, cx| {
            let id = e
                .workspace
                .primary
                .session
                .open_new(
                    "Picture edits.pdf",
                    page_fixture("0 0 1 rg 240 200 100 80 re f"),
                )
                .unwrap();
            let mut png = std::io::Cursor::new(Vec::new());
            image::RgbImage::new(40, 30)
                .write_to(&mut png, image::ImageFormat::Png)
                .unwrap();
            e.workspace
                .primary
                .session
                .apply(
                    id,
                    Edit::AddImage {
                        page: 0,
                        rect: Some([60., 340., 160., 420.]),
                        name: "Image.png".into(),
                        bytes: Arc::new(png.into_inner()),
                    },
                )
                .unwrap();
            if overlap {
                e.workspace
                    .primary
                    .session
                    .apply(
                        id,
                        Edit::AddField {
                            page: 0,
                            rect: [173., 350., 226., 398.],
                            kind: skaf_pdf_engine::NewField::Text { multiline: false },
                            name: Some("Form field".into()),
                        },
                    )
                    .unwrap();
            }
            e.switch(Some(id), cx);
            e.dispatch(Command::Mode(Tool::EditImage), w, cx);
            e.prepare_content_targets(cx);
        });
    });
    view.run_until_parked();
    (editor, view)
}

fn screen_at(
    view: &mut VisualTestContext,
    editor: &Entity<Editor>,
    [x, y]: [f64; 2],
) -> Point<Pixels> {
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        let e = editor.read(cx);
        let pos = e.doc().unwrap().info.pages[0].user_to_view_f64(x, y);
        e.page_bounds.get().origin + point(px(pos[0] as f32 * e.scale), px(pos[1] as f32 * e.scale))
    })
}

fn check_rect(actual: [f64; 4], expected: [f64; 4]) {
    assert!(
        actual
            .into_iter()
            .zip(expected)
            .all(|(a, b)| (a - b).abs() < 0.1),
        "{actual:?} != {expected:?}"
    );
}

impl Editor {
    // Observe the actual effect boundary, after all gates that can defer a command.
    pub(crate) fn observe_command_effect(&mut self, command: &Command) {
        if matches!(
            command,
            Command::TogglePanel(_) | Command::Close(_) | Command::SetCommentLock(_)
        ) && let Some(doc) = self.doc()
        {
            let effect = (command.clone(), doc.id, self.page(), doc.undo_depth());
            self.content.effects.push(effect);
        }
    }
}
