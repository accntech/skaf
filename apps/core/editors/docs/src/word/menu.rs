//! Attach Word commands to the native menu only when the current focus can use them.
use super::*;
use crate::palette::CopyFormat;
use desktop_shell::actions::*;
use gpui_component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};

pub trait WordMenuExt: Host {
    fn word_menu_actions(
        &self,
        root: Stateful<Div>,
        id: WordId,
        window: &Window,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        macro_rules! bind {
            ($root:ident, $($action:ty => $command:expr),+ $(,)?) => {{
                $(let $root = $root.on_action(cx.listener(|editor, _: &$action, window, cx| {
                    editor.dispatch($command, window, cx);
                }));)+
                $root
            }};
        }

        let root = root.on_action(cx.listener(move |editor, _: &CloseTab, window, cx| {
            editor.dispatch(Command::Word(Action::Close(id)), window, cx)
        }));
        let root = bind!(
            root,
            SaveFile => Command::Save(false),
            SaveAs => Command::Save(true),
            ExportOfficeMarkdown => Command::Export(CopyFormat::Markdown),
            ExportOfficeHtml => Command::Export(CopyFormat::Html),
            ExportOfficeRtf => Command::Export(CopyFormat::RichText),
            ExportOfficeOdt => Command::Export(CopyFormat::OpenDocumentText),
            PrintFile => Command::Ask(Form::Print),
            Find => Command::Search,
            FindReplace => Command::Word(Action::FindReplace),
            ZoomIn => Command::Zoom(1.2),
            ZoomOut => Command::Zoom(1. / 1.2),
            ActualSize => Command::Actual,
            FitPage => Command::Fit,
            FitWidth => Command::Width,
            GoToPage => Command::GoToPage,
            NextPage => Command::Next(1),
            PreviousPage => Command::Next(-1),
            ToggleSidebar => Command::Word(Action::Pages),
            ToggleContinuous => Command::ToggleContinuous,
            ToggleFocusMode => Command::ToggleFocusMode,
            ToggleCanvasGrid => Command::Alignment(alignment::Change::ShowGrid),
            ToggleGridSnap => Command::Alignment(alignment::Change::SnapGrid),
        );
        let root = root.when(
            self.word().is_some_and(|tab| {
                !tab.storage.is_encrypted() && tab.command_enabled("review.compare")
            }),
            |root| {
                bind!(root,
                    CompareWordDocuments => Command::Compare { combine: false },
                    CombineWordRevisions => Command::Compare { combine: true },
                )
            },
        );
        root.when(self.focus().is_focused(window), |root| {
            let marker_selected = self
                .word()
                .is_some_and(|tab| tab.selected_list_marker.is_some());
            let root = bind!(
                root,
                Undo => Command::Undo,
                Redo => Command::Redo,
                SelectAll => Command::SelectAll,
                Paste => Command::Word(Action::Clipboard("paste")),
            );
            root.when(!marker_selected, |root| {
                bind!(
                    root,
                    Copy => Command::Copy,
                    Cut => Command::Word(Action::Clipboard("cut")),
                )
            })
        })
    }
}
impl<T: Host> WordMenuExt for T {}
