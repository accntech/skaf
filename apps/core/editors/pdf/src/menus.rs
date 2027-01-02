use super::*;
use gpui_component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};

actions!(skaf_view, [IncreaseShortcut, DecreaseShortcut]);

pub(super) fn install(cx: &mut App, alignment: alignment::Settings) {
    macro_rules! shortcut {
        ($key:literal, $action:expr, $context:expr) => {
            KeyBinding::new(
                if cfg!(target_os = "macos") {
                    concat!("cmd-", $key)
                } else {
                    concat!("ctrl-", $key)
                },
                $action,
                $context,
            )
        };
    }

    cx.bind_keys([
        shortcut!("q", Quit, None),
        shortcut!(",", OpenSettings, None),
        shortcut!("o", OpenFile, None),
        shortcut!("n", NewFile, None),
        shortcut!("w", CloseTab, None),
        shortcut!("p", PrintFile, None),
        shortcut!("s", SaveFile, None),
        shortcut!("shift-s", SaveAs, None),
        shortcut!("z", Undo, Some("Skaf")),
        shortcut!("shift-z", Redo, Some("Skaf")),
        shortcut!("c", Copy, Some("Skaf")),
        shortcut!("x", Cut, Some("Skaf")),
        shortcut!("v", Paste, Some("Skaf")),
        shortcut!("a", SelectAll, Some("Skaf")),
        shortcut!("f", Find, None),
        #[cfg(target_os = "macos")]
        shortcut!("alt-f", FindReplace, None),
        #[cfg(not(target_os = "macos"))]
        shortcut!("h", FindReplace, None),
        shortcut!("g", FindNext, None),
        shortcut!("shift-g", FindPrevious, None),
        shortcut!("k", Palette, None),
        shortcut!("shift-o", Organize, None),
        // Keep native View menu actions separate from the keys shared with Sheets.
        shortcut!("+", IncreaseShortcut, None),
        shortcut!("=", IncreaseShortcut, None),
        #[cfg(target_os = "macos")]
        shortcut!("shift-=", IncreaseShortcut, None),
        shortcut!("-", DecreaseShortcut, None),
        shortcut!("0", FitPage, None),
        shortcut!("l", GoToPage, None),
        shortcut!("shift-f", ToggleFocusMode, Some("Skaf")),
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "ctrl-cmd-f"
            } else {
                "f11"
            },
            ToggleFullscreen,
            None,
        ),
        KeyBinding::new("ctrl-tab", NextTab, None),
        KeyBinding::new("ctrl-shift-tab", PreviousTab, None),
    ]);
    #[cfg(target_os = "macos")]
    cx.bind_keys([
        KeyBinding::new("cmd-h", HideApp, None),
        KeyBinding::new("cmd-alt-h", HideOthers, None),
        KeyBinding::new("cmd-m", MinimizeWindow, None),
    ]);
    cx.on_action(|_: &HideApp, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAllApps, cx| cx.unhide_other_apps());

    set(cx, alignment);
}

pub(super) fn set(cx: &mut App, alignment: alignment::Settings) {
    use MenuItem as M;
    cx.set_menus([
        Menu::new(APP_NAME).items([
            M::action(format!("About {APP_NAME}"), About),
            M::separator(),
            M::action("Settings…", OpenSettings),
            M::separator(),
            M::os_submenu("Services", SystemMenuType::Services),
            M::separator(),
            M::action(format!("Hide {APP_NAME}"), HideApp),
            M::action("Hide Others", HideOthers),
            M::action("Show All", ShowAllApps),
            M::separator(),
            M::action(format!("Quit {APP_NAME}"), Quit),
        ]),
        Menu::new("File").items([
            M::submenu(Menu::new("New").items([
                M::action("Choose file type…", NewFile),
                M::separator(),
                M::action(FileFormat::Pdf.new_label(), NewPdfFile),
                M::action(FileFormat::Docs.new_label(), NewDocument),
                M::action(FileFormat::Sheets.new_label(), NewSheet),
                M::action(FileFormat::Slides.new_label(), NewSlide),
            ])),
            M::action("Open…", OpenFile),
            M::action("Show Recent Files", RecentFiles),
            M::action("Show Recovery Folder", ShowRecoveryFolder),
            M::action("Combine Files…", CombineFiles),
            M::separator(),
            M::action("Close Tab", CloseTab),
            M::action("Save", SaveFile),
            M::action("Save As…", SaveAs),
            M::submenu(Menu::new("Export").items([
                M::action("Pages as Images…", ExportImages),
                M::action("Plain Text…", ExportText),
                M::action("Flattened PDF…", SaveFlattenedCopy),
                M::separator(),
                M::action("Word Document (.docx)…", ExportOfficeDocx),
                M::action("PowerPoint Presentation (.pptx)…", ExportOfficePptx),
                M::action("Markdown…", ExportOfficeMarkdown),
                M::action("Web Page (.html)…", ExportOfficeHtml),
                M::action("Rich Text (.rtf)…", ExportOfficeRtf),
                M::action("OpenDocument Text (.odt)…", ExportOfficeOdt),
            ])),
            M::separator(),
            M::action("Print", PrintFile),
            M::action("Document Info", DocumentInfo),
        ]),
        Menu::new("Edit").items([
            M::action("Undo", Undo),
            M::action("Redo", Redo),
            M::separator(),
            M::os_action("Cut", Cut, OsAction::Cut),
            M::os_action("Copy", Copy, OsAction::Copy),
            M::os_action("Paste", Paste, OsAction::Paste),
            M::os_action("Select All", SelectAll, OsAction::SelectAll),
            M::separator(),
            M::action("Find…", Find),
            M::action("Find and Replace…", FindReplace),
            M::action("Find Next", FindNext),
            M::action("Find Previous", FindPrevious),
        ]),
        Menu::new("View").items([
            M::action("Toggle Sidebar", ToggleSidebar),
            M::action("Organize Pages", Organize),
            M::action("Continuous Scrolling", ToggleContinuous),
            M::action("Focus Mode", ToggleFocusMode),
            M::separator(),
            M::action("Zoom In", ZoomIn),
            M::action("Zoom Out", ZoomOut),
            M::action("Actual Size", ActualSize),
            M::action("Fit Page", FitPage),
            M::action("Fit Width", FitWidth),
            M::separator(),
            M::submenu(Menu::new("Canvas Alignment").items([
                M::action("Show Grid", ToggleCanvasGrid).checked(alignment.grid),
                M::action("Snap to Grid", ToggleGridSnap).checked(alignment.snap_grid),
                M::action("Snap to Page", TogglePageSnap).checked(alignment.snap_page),
            ])),
            M::separator(),
            M::action("Toggle Dark Mode", ToggleTheme),
            M::action("Use System Theme", UseSystemTheme),
            // AppKit adds its own Enter/Exit Full Screen item to View.
            #[cfg(not(target_os = "macos"))]
            M::action("Toggle Full Screen", ToggleFullscreen),
        ]),
        Menu::new("PDF Tools").items([
            M::action("Save Accessibility Report…", CheckAccessibility),
            M::submenu(Menu::new("Check PDF/A").items([
                M::action("Save PDF/A-2b Report…", CheckPdfa2b),
                M::action("Save PDF/A-3b Report…", CheckPdfa3b),
            ])),
            M::action("Compare With PDF…", ComparePdf),
            M::action("Recognize Text on This Page", RecognizePage),
            M::action("Create Digitally Signed Copy…", SignPdfCopy),
            M::action("Save Signature Validation Report…", SaveSignatureReport),
            M::separator(),
            M::action("Mark Selected Text for Redaction", RedactSelection),
            M::action("Create Redacted Copy…", CreateRedactedCopy),
            M::action("Save Redaction Audit…", SaveRedactionAudit),
        ]),
        Menu::new("Docs Review").items([
            M::action("Compare With Document…", CompareWordDocuments),
            M::action("Combine Revisions With Document…", CombineWordRevisions),
        ]),
        Menu::new("Go").items([
            M::action("First Page", FirstPage),
            M::action("Previous Page", PreviousPage),
            M::action("Next Page", NextPage),
            M::action("Last Page", LastPage),
            M::separator(),
            M::action("Go to Page…", GoToPage),
        ]),
        Menu::new("Window").items([
            M::action("Minimize", MinimizeWindow),
            M::action("Zoom Window", ZoomWindow),
            M::separator(),
            M::action("Show Previous Tab", PreviousTab),
            M::action("Show Next Tab", NextTab),
        ]),
        Menu::new("Help").items([M::action("Find a Command…", Palette)]),
    ]);
}

impl Editor {
    fn apply_zoom_or_cell_shortcut(&mut self, increase: bool, w: &mut Window, cx: &mut Context<Self>) {
        let sheet = self.active_office().and_then(|id| self.office_tabs.get(&id))
            .is_some_and(|tab| tab.format == FileFormat::Sheets);
        if sheet {
            self.office_command(skaf_sheets::OfficeCommand::ShiftCells(increase), w, cx);
        } else {
            self.dispatch(Command::Zoom(if increase { 1.2 } else { 1. / 1.2 }), w, cx);
        }
    }

    pub(super) fn menu_actions(
        &self,
        root: Stateful<Div>,
        window: &Window,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let busy = self.organizer.busy();
        let ready_to_leave = !self.content.is_editing()
            || self.clean_text_format(cx)
            || self.clean_picture_selection();
        let ready = !busy && self.dialog.is_none();
        let can_show_about = !busy
            && self
                .dialog
                .as_ref()
                .is_none_or(|d| matches!(d.form, Form::Settings(_)));
        let combine = self.combine_open();
        let can_use_pdf = ready && !combine;
        let doc = self.doc().filter(|_| can_use_pdf);
        let can_edit_pdf = ready_to_leave
            && self.comment.is_none()
            && self.inline_field.is_none()
            && self.zoom_input.is_none()
            && !self.page_input.focus_handle(cx).is_focused(window)
            && !self.find_ui.search.focus_handle(cx).is_focused(window)
            && !self.studio_property_input_focused(window, cx)
            && !self.markup.input_focused(window, cx)
            && !self
                .split_setup()
                .is_some_and(|setup| setup.input_focused(window, cx))
            && !(self.grid() && self.organizer.range_focused(window, cx));

        // macOS validates each command by checking for an action listener on the focus path.
        macro_rules! command {
            ($root:ident, $action:ty, $command:expr) => {
                $root.on_action(cx.listener(|editor, _: &$action, window, cx| {
                    let command = ($command)(editor);
                    editor.dispatch(command, window, cx);
                }))
            };
        }
        macro_rules! bind {
            ($root:ident, $($action:ty => $command:expr),+ $(,)?) => {{
                $(let $root = command!($root, $action, |_: &Editor| $command);)+
                $root
            }};
        }

        root.on_action(cx.listener(|_, _: &ToggleFullscreen, window, _| {
            window.toggle_fullscreen()
        }))
        .on_action(cx.listener(|_, _: &MinimizeWindow, window, _| window.minimize_window()))
        .on_action(cx.listener(|_, _: &ZoomWindow, window, _| window.zoom_window()))
        .when(ready && !combine && self.active_document().is_some(), |root| {
            root.on_action(cx.listener(|editor, _: &IncreaseShortcut, w, cx| {
                editor.apply_zoom_or_cell_shortcut(true, w, cx);
            }))
            .on_action(cx.listener(|editor, _: &DecreaseShortcut, w, cx| {
                editor.apply_zoom_or_cell_shortcut(false, w, cx);
            }))
        })
        .when(!busy, |root| {
            bind!(root, Quit => Command::Quit)
        })
        .when(can_show_about, |root| {
            bind!(root, About => Command::Ask(Form::Settings(SettingsSection::About)))
        })
        .when(ready, |root| {
            bind!(
                root,
                OpenSettings => Command::Ask(Form::Settings(SettingsSection::General)),
                NewFile => Command::Ask(Form::NewFile),
                NewPdfFile => Command::New(FileFormat::Pdf),
                NewDocument => Command::New(FileFormat::Docs),
                NewSheet => Command::New(FileFormat::Sheets),
                NewSlide => Command::New(FileFormat::Slides),
                OpenFile => Command::Pick(Pick::Open),
                CombineFiles => Command::Pick(Pick::Combine),
                RecentFiles => Command::Home,
                ShowRecoveryFolder => Command::ShowRecoveryFolder,
                Palette => Command::Ask(Form::Commands),
                ToggleTheme => Command::SwitchTheme,
                UseSystemTheme => Command::SetTheme(ThemeMode::System),
            )
        })
        .when_some(self.pdf_active().filter(|_| can_use_pdf), |root, id| {
            root.on_action(cx.listener(move |editor, _: &CloseTab, window, cx| {
                editor.dispatch(Command::Close(id), window, cx)
            }))
        })
        .when_some(self.active_office().filter(|_| ready && !combine), |root, id| {
            let root = root.on_action(cx.listener(move |editor, _: &CloseTab, window, cx| {
                editor.dispatch(Command::CloseTabs(vec![OpenDocument::Office(id)]), window, cx);
            }))
            .on_action(cx.listener(|editor, _: &Copy, window, cx| {
                editor.office_command(skaf_sheets::OfficeCommand::Copy, window, cx);
            }))
            .on_action(cx.listener(|editor, _: &Paste, window, cx| {
                editor.office_command(skaf_sheets::OfficeCommand::Paste, window, cx);
            }));
            bind!(root, SaveFile => Command::Save(false), SaveAs => Command::Save(true),
                Find => Command::Search, ToggleFocusMode => Command::ToggleFocusMode,
                ZoomIn => Command::Zoom(1.2), ZoomOut => Command::Zoom(1. / 1.2),
                ActualSize => Command::Actual, Undo => Command::Undo, Redo => Command::Redo)
        })
        .when(ready && combine, |root| {
            root.on_action(cx.listener(|editor, _: &CloseTab, window, cx| {
                editor.close_combine(cx);
                window.focus(&editor.focus, cx);
            }))
        })
        .when_some(self.active_word().filter(|_| ready && !combine), |root, id| {
            self.word_menu_actions(root, id, window, cx)
        })
        .when(ready && self.open_document_ids().count() > usize::from(self.active_document().is_some()), |root| {
            root.on_action(cx.listener(|editor, _: &PreviousTab, window, cx| {
                editor.step_tab(true, window, cx)
            }))
            .on_action(cx.listener(|editor, _: &NextTab, window, cx| {
                editor.step_tab(false, window, cx)
            }))
        })
        .when_some(doc, |root, doc| {
            let root = bind!(
                root,
                SaveFile => Command::Save(false),
                SaveAs => Command::Save(true),
                PrintFile => Command::Ask(Form::Print),
                DocumentInfo => Command::TogglePanel(Panel::Properties),
                CheckAccessibility => Command::AccessibilityReport,
                SaveSignatureReport => Command::SignatureReport,
                CheckPdfa2b => Command::PdfaReport(skaf_pdf_engine::pdfa::Level::A2b),
                CheckPdfa3b => Command::PdfaReport(skaf_pdf_engine::pdfa::Level::A3b),
                Find => Command::Search,
                Organize => Command::Grid,
                ToggleSidebar => Command::ToggleLeft,
                ToggleContinuous => Command::ToggleContinuous,
                ToggleFocusMode => Command::ToggleFocusMode,
                ZoomIn => Command::Zoom(1.2),
                ZoomOut => Command::Zoom(1. / 1.2),
                ActualSize => Command::Actual,
                FitPage => Command::Fit,
                FitWidth => Command::Width,
                GoToPage => Command::GoToPage,
            );
            root.when(!self.grid(), |root| {
                bind!(
                    root,
                    ToggleCanvasGrid => Command::Alignment(alignment::Change::ShowGrid),
                    ToggleGridSnap => Command::Alignment(alignment::Change::SnapGrid),
                    TogglePageSnap => Command::Alignment(alignment::Change::SnapPage),
                )
            })
            .when(!self.find_ui.results().is_empty(), |root| {
                bind!(root, FindNext => Command::Match(false), FindPrevious => Command::Match(true))
            })
            .when(self.page() > 0, |root| {
                let root = command!(root, PreviousPage, |editor: &Editor| Command::Jump(
                    editor.page().saturating_sub(1)
                ));
                bind!(root, FirstPage => Command::Jump(0))
            })
            .when(self.page() + 1 < self.count(), |root| {
                let root = command!(root, NextPage, |editor: &Editor| Command::Jump(
                    editor.page() + 1
                ));
                command!(root, LastPage, |editor: &Editor| Command::Jump(
                    editor.count().saturating_sub(1)
                ))
            })
            .when(!doc.is_signed(), |root| {
                bind!(root, SaveFlattenedCopy => Command::StaticCopy)
            })
            .when(doc.allows_copying(), |root| {
                use skaf_pdf_engine::compare::OfficeFormat;
                bind!(
                    root,
                    ExportImages => Command::Images,
                    ExportText => Command::Text,
                    ComparePdf => Command::ComparePdf,
                    SaveRedactionAudit => Command::AuditRedactions,
                    ExportOfficeDocx => Command::ExportPdfOffice(OfficeFormat::Docx),
                    ExportOfficePptx => Command::ExportPdfOffice(OfficeFormat::Pptx),
                    ExportOfficeMarkdown => Command::ExportPdfOffice(OfficeFormat::Markdown),
                    ExportOfficeHtml => Command::ExportPdfOffice(OfficeFormat::Html),
                    ExportOfficeRtf => Command::ExportPdfOffice(OfficeFormat::Rtf),
                ).when(
                    can_edit_pdf && self.selected_text.as_ref().is_some_and(|range| !range.is_empty()),
                    |root| bind!(root, Copy => Command::Copy),
                )
            })
            .when(can_edit_pdf, |root| {
                let root = root.when(doc.allows_modification(), |root| {
                    root.when(self.page_recognition.is_idle(), |root| bind!(root, RecognizePage => Command::RecognizePage))
                        .when(doc.allows_annotation(), |root| bind!(root, SignPdfCopy => Command::ChooseSigningIdentity))
                        .when(!doc.is_signed(), |root| {
                            root.when(doc.redaction_marks() > 0 && doc.info.attachments.is_empty(), |root| bind!(root, CreateRedactedCopy => Command::CreateRedactedCopy))
                                .when(self.selected_text.as_ref().is_some_and(|range| !range.is_empty()), |root| bind!(root, RedactSelection => Command::MarkRedaction))
                        })
                });
                root.when(doc.can_undo().is_some(), |root| bind!(root, Undo => Command::Undo))
                    .when(doc.can_redo().is_some(), |root| bind!(root, Redo => Command::Redo))
                    .when(self.grid() || self.preview.text(self.page()).is_some_and(|text| !text.glyphs.is_empty()), |root| {
                        bind!(root, SelectAll => Command::SelectAll)
                    })
            })
        })
    }

    fn step_tab(&mut self, backward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let docs = self.ordered_tabs();
        if docs.is_empty() {
            return;
        }
        let index = docs.iter().position(|doc| doc.id.active(self));
        let target = match (index, backward) {
            (Some(0) | None, true) => docs.len() - 1,
            (Some(index), true) => index - 1,
            (Some(index), false) => (index + 1) % docs.len(),
            (None, false) => 0,
        };
        self.dispatch(docs[target].id.switch_command(), window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CloseTab, CombineFiles, Command, Editor, Find, FitPage, GoToPage, NextPage, Organize,
        PreviousPage, RecentFiles, Redo, Root, SaveFile, Undo, install,
    };
    use gpui::{AppContext as _, Focusable as _, TestAppContext, VisualTestContext, px, size};

    #[gpui::test]
    fn menu_actions_track_the_reader_combine_and_home(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            install(cx, Default::default());
            cx.set_reduce_motion(true);
        });
        let mut editor = None;
        let window = cx.open_window(size(px(1000.), px(800.)), |window, cx| {
            let view = cx.new(|cx| Editor::with_test_document(window, cx));
            editor = Some(view.clone());
            Root::new(view, window, cx)
        });
        let editor = editor.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        let draw = |view: &mut VisualTestContext| view.update(|w, cx| w.draw(cx).clear(cx));

        draw(&mut view);
        let document = view.update(|w, cx| {
            assert!(w.is_action_available(&NextPage, cx));
            assert!(!w.is_action_available(&PreviousPage, cx));
            assert!(!w.is_action_available(&Undo, cx));
            editor.read(cx).pdf_active()
        });
        view.dispatch_action(NextPage);
        view.update(|_, cx| assert_eq!(editor.read(cx).page(), 1));

        view.dispatch_action(Organize);
        draw(&mut view);
        view.dispatch_action(GoToPage);
        draw(&mut view);
        view.update(|w, cx| {
            let editor = editor.read(cx);
            assert!(!editor.grid());
            assert!(editor.page_input.focus_handle(cx).is_focused(w));
        });
        view.simulate_keystrokes("3 enter");
        view.update(|_, cx| assert_eq!(editor.read(cx).page(), 2));

        view.dispatch_action(CombineFiles);
        draw(&mut view);
        view.update(|w, cx| {
            assert!(editor.read(cx).combine_open());
            assert!(w.is_action_available(&CloseTab, cx));
            assert!(!w.is_action_available(&SaveFile, cx));
        });
        view.dispatch_action(CloseTab);
        draw(&mut view);
        view.update(|_, cx| {
            let editor = editor.read(cx);
            assert!(!editor.combine_open());
            assert_eq!(editor.pdf_active(), document);
        });

        view.dispatch_action(RecentFiles);
        draw(&mut view);
        view.update(|w, cx| {
            assert!(editor.read(cx).pdf_active().is_none());
            assert!(!w.is_action_available(&CloseTab, cx));
            assert!(!w.is_action_available(&FitPage, cx));
            assert!(w.is_action_available(&CombineFiles, cx));
        });
    }

    #[gpui::test]
    fn edit_history_follows_text_focus(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            install(cx, Default::default());
            cx.set_reduce_motion(true);
        });
        let mut editor = None;
        let window = cx.open_window(size(px(1000.), px(800.)), |window, cx| {
            let view = cx.new(|cx| Editor::with_test_document(window, cx));
            editor = Some(view.clone());
            Root::new(view, window, cx)
        });
        let editor = editor.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        view.update(|w, cx| {
            editor.update(cx, |editor, cx| editor.dispatch(Command::Rotate(90), w, cx));
            w.draw(cx).clear(cx);
            assert!(w.is_action_available(&Undo, cx));
        });
        view.dispatch_action(Find);
        view.update(|w, cx| w.draw(cx).clear(cx));
        view.simulate_keystrokes("a");
        view.dispatch_action(Undo);
        view.dispatch_action(Undo);
        view.update(|w, cx| {
            editor.update(cx, |editor, cx| {
                assert!(editor.find_ui.search.read(cx).value().is_empty());
                assert!(editor.doc().unwrap().can_undo().is_some());
                w.focus(&editor.focus, cx);
            });
            w.draw(cx).clear(cx);
        });
        view.dispatch_action(Undo);
        view.update(|w, cx| {
            w.draw(cx).clear(cx);
            assert!(!w.is_action_available(&Undo, cx));
            assert!(w.is_action_available(&Redo, cx));
        });
    }
}
