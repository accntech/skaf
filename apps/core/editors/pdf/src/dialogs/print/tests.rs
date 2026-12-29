mod controls;
mod docs;
mod layout;
mod preview;
mod submission;

use super::{Command, Editor, Form, Mode, Pages, Preferences, Root, Setup, Subset, pdf};
use gpui::{
    AppContext as _, Entity, Hsla, Modifiers, MouseButton, Rgba, TestAppContext, VisualTestContext,
    px, size,
};
use std::time::Duration;

fn open(cx: &mut TestAppContext) -> (VisualTestContext, Entity<Editor>) {
    open_with_preferences(cx, Preferences::default())
}

fn open_with_preferences(
    cx: &mut TestAppContext,
    prefs: Preferences,
) -> (VisualTestContext, Entity<Editor>) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
        crate::menus::install(cx, Default::default());
    });
    let mut editor = None;
    let window = cx.open_window(size(px(1100.), px(850.)), |w, cx| {
        let view = cx.new(|cx| {
            let mut editor = Editor::new(vec![], prefs, w, cx);
            // The late-render tests need distinct pixels on otherwise identical sheets.
            let pages = ["One", "Two", "Three", "Four", "Five", "Six"].join("\u{c}");
            let pdf = editor
                .workspace
                .primary
                .session
                .create_from_text("Print test", &pages)
                .unwrap();
            let id = editor
                .workspace
                .primary
                .session
                .open("Test document.pdf", None, pdf, None)
                .unwrap();
            editor.switch(Some(id), cx);
            editor
        });
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-p"
    } else {
        "ctrl-p"
    });
    settle(&mut view);
    (view, editor.unwrap())
}

fn setup(editor: &Editor) -> &Setup {
    editor.dialog.as_ref().unwrap().body.print().unwrap()
}

fn draw(view: &mut VisualTestContext) {
    view.update(|w, cx| w.draw(cx).clear(cx));
}

fn settle(view: &mut VisualTestContext) {
    view.run_until_parked();
    view.executor().advance_clock(Duration::from_millis(180));
    view.run_until_parked();
    draw(view);
}

fn click(view: &mut VisualTestContext, id: &'static str) {
    draw(view);
    let center = view
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("Missing {id}"))
        .center();
    view.simulate_click(center, Default::default());
    draw(view);
}

pub(super) struct PreviewGate {
    pub(super) prepared: async_channel::Sender<std::sync::Arc<gpui::RenderImage>>,
    pub(super) release: async_channel::Receiver<()>,
    pub(super) finished: async_channel::Sender<()>,
}

struct PreviewProbe {
    prepared: async_channel::Receiver<std::sync::Arc<gpui::RenderImage>>,
    release: async_channel::Sender<()>,
    finished: async_channel::Receiver<()>,
}

impl PreviewGate {
    fn new() -> (Self, PreviewProbe) {
        let (prepared_sender, prepared) = async_channel::bounded(1);
        let (release, release_receiver) = async_channel::bounded(1);
        let (finished_sender, finished) = async_channel::bounded(1);
        (
            Self {
                prepared: prepared_sender,
                release: release_receiver,
                finished: finished_sender,
            },
            PreviewProbe {
                prepared,
                release,
                finished,
            },
        )
    }

    pub(super) async fn hold(
        self,
        image: &std::sync::Arc<gpui::RenderImage>,
    ) -> anyhow::Result<()> {
        self.prepared.send(image.clone()).await?;
        self.release.recv().await?;
        self.finished.send(()).await?;
        Ok(())
    }
}

pub(super) struct SubmissionGate {
    pub(super) ready: async_channel::Sender<()>,
    pub(super) release: async_channel::Receiver<()>,
    pub(super) finished: async_channel::Sender<()>,
}

fn add_printer(s: &mut Setup) {
    s.printers = vec![super::Printer {
        name: "Office".into(),
        description: "Office LaserJet".into(),
        default: true,
        two_sided: Some(true),
    }];
    s.printer = Some(0);
    s.discovering = None;
}
