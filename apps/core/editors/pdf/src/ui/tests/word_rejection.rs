use super::*;
use crate::{FileFormat, Form, SaveAs, SaveFile, word::Action};
use gpui::Entity;
use skaf_docs::{
    Session, Storage,
    doc::{Document, StoryRef},
};
use std::{fs, path::Path};

const TEXT: &str = "Editable document";
const EDIT: &str = " remains editable";

// Reproduce the blank, password-encrypted fixture with the Skaf Docs API.
// io::save_bytes_with("encrypted.docx", &Document::new(), Some("fixture-password"), &Default::default())
const ENCRYPTED: &[u8] = include_bytes!("fixtures/encrypted.docx");

fn redraw(view: &mut VisualTestContext) {
    view.update(|window, cx| window.draw(cx).clear(cx));
}

fn dispatch(view: &mut VisualTestContext, editor: &Entity<Editor>, command: Command) {
    view.update(|window, cx| editor.update(cx, |editor, cx| editor.dispatch(command, window, cx)));
    view.run_until_parked();
    redraw(view);
}

fn assert_error(view: &mut VisualTestContext, editor: &Entity<Editor>, reason: &str) {
    view.update(|_, cx| {
        let editor = editor.read(cx);
        let Some(Form::Error(message)) = editor.dialog.as_ref().map(|dialog| &dialog.form) else {
            panic!("expected a dialog for {reason}");
        };
        assert!(
            message.contains(reason),
            "expected {reason:?}, got {message:?}"
        );
        assert!(!message.contains("readable PDF"), "{message}");
    });
    assert!(view.debug_bounds("dialog-card").is_some(), "{reason}");
}

fn assert_toast(view: &mut VisualTestContext, editor: &Entity<Editor>, reason: &str) {
    view.update(|_, cx| {
        let editor = editor.read(cx);
        assert!(editor.dialog.is_none(), "{reason}");
        assert_eq!(editor.notices.toast.as_ref().unwrap().1, reason);
    });
    assert!(view.debug_bounds("dialog-card").is_none(), "{reason}");
}

fn dismiss(view: &mut VisualTestContext) {
    let close = view.debug_bounds("dismiss").unwrap().center();
    view.simulate_click(close, Modifiers::default());
    redraw(view);
    assert!(view.debug_bounds("dialog-card").is_none());
}

fn enter_opening_password(view: &mut VisualTestContext, password: &str, confirmation: &str) {
    view.simulate_input(password);
    let confirm = view
        .debug_bounds("word-password-confirmation")
        .unwrap()
        .center();
    view.simulate_click(confirm, Modifiers::default());
    view.simulate_input(confirmation);
}

fn assert_existing(
    view: &mut VisualTestContext,
    editor: &Entity<Editor>,
    source: &Path,
    text: &str,
    dirty: bool,
) {
    view.update(|_, cx| {
        let editor = editor.read(cx);
        assert!(editor.workspace.primary.session.docs().is_empty());
        assert_eq!(editor.workspace.secondary.len(), 1);
        let tab = editor.word().unwrap();
        assert_eq!(tab.storage().path(), Some(source));
        assert_eq!(tab.session().doc.plain_text(StoryRef::Body), text);
        assert_eq!(tab.session().dirty, dirty);
    });
}

#[gpui::test]
fn rejected_word_opens_leave_no_document_to_edit_or_write(cx: &mut TestAppContext) {
    cx.update(|cx| {
        ::ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().canonicalize().unwrap();
    let source = root.join("Editable.docx");
    let mut session = Session::new(Document::new());
    session
        .run("text.insert", &serde_json::json!({ "text": TEXT }))
        .unwrap();
    Storage::default()
        .save(&source, &session.doc, true)
        .unwrap();
    let source_bytes = fs::read(&source).unwrap();
    let cases = [
        (
            "Malformed.docx",
            b"PK\x03\x04".as_slice(),
            "Invalid Word package.",
        ),
        (
            "Unrecognized.zip",
            source_bytes.as_slice(),
            "this file type can't be converted",
        ),
    ];
    for (filename, bytes, _) in cases {
        fs::write(root.join(filename), bytes).unwrap();
    }

    let mut editor = None;
    let window = cx.open_window(size(px(1100.), px(770.)), |window, cx| {
        let entity = cx.new(|cx| Editor::new(vec![], Preferences::default(), window, cx));
        editor = Some(entity.clone());
        Root::new(entity, window, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    redraw(&mut view);

    for (filename, bytes, reason) in cases {
        let rejected = root.join(filename);
        dispatch(
            &mut view,
            &editor,
            Command::OpenPaths(vec![rejected.clone()]),
        );
        assert_error(&mut view, &editor, reason);
        dismiss(&mut view);
        assert!(view.debug_bounds("word-paper").is_none());
        assert!(view.debug_bounds("word-save").is_none());
        assert!(view.debug_bounds("word-export").is_none());

        view.simulate_input("Attempted edit");
        view.dispatch_action(SaveFile);
        view.dispatch_action(SaveAs);
        dispatch(&mut view, &editor, Command::Word(Action::Export));
        assert!(!cx.did_prompt_for_new_path(), "{filename}");
        view.update(|_, cx| {
            let editor = editor.read(cx);
            assert!(
                editor.workspace.secondary.is_empty()
                    && editor.workspace.primary.session.docs().is_empty(),
                "{filename}"
            );
            assert!(editor.dialog.is_none(), "{filename}");
        });
        assert_eq!(fs::read(rejected).unwrap(), bytes, "{filename}");
    }

    dispatch(&mut view, &editor, Command::OpenPaths(vec![source.clone()]));
    assert_existing(&mut view, &editor, &source, TEXT, false);
    dispatch(
        &mut view,
        &editor,
        Command::Word(Action::Run("caret.docEnd")),
    );
    view.simulate_input(EDIT);
    let edited = format!("{TEXT}{EDIT}");
    assert_existing(&mut view, &editor, &source, &edited, true);

    for (filename, bytes, reason) in cases {
        let rejected = root.join(filename);
        dispatch(
            &mut view,
            &editor,
            Command::OpenPaths(vec![rejected.clone()]),
        );
        assert_error(&mut view, &editor, reason);
        view.simulate_input("Attempted edit under the error dialog");
        view.dispatch_action(SaveFile);
        view.dispatch_action(SaveAs);
        dispatch(&mut view, &editor, Command::Word(Action::Export));
        assert!(!cx.did_prompt_for_new_path(), "{filename}");
        assert_error(&mut view, &editor, reason);
        dismiss(&mut view);
        assert_existing(&mut view, &editor, &source, &edited, true);

        view.dispatch_action(SaveAs);
        assert!(cx.did_prompt_for_new_path(), "{filename}");
        cx.simulate_new_path_selection(|_| Some(rejected.clone()));
        view.run_until_parked();
        redraw(&mut view);
        if filename.ends_with(".docx") {
            assert_error(
                &mut view,
                &editor,
                "Choose a new filename. The destination could not be created.",
            );
            dismiss(&mut view);
        } else {
            assert_toast(&mut view, &editor, "Choose a Word package (.docx).");
        }
        assert_eq!(fs::read(&rejected).unwrap(), bytes, "{filename}");

        dispatch(&mut view, &editor, Command::Word(Action::Export));
        assert!(cx.did_prompt_for_new_path(), "{filename}");
        cx.simulate_new_path_selection(|_| Some(rejected.clone()));
        view.run_until_parked();
        redraw(&mut view);
        assert_toast(&mut view, &editor, "Choose a PDF filename.");
        assert_existing(&mut view, &editor, &source, &edited, true);
        assert_eq!(fs::read(rejected).unwrap(), bytes, "{filename}");
    }

    assert_eq!(fs::read(&source).unwrap(), source_bytes);
    view.dispatch_action(SaveFile);
    view.run_until_parked();
    assert!(!cx.did_prompt_for_new_path());
    assert_existing(&mut view, &editor, &source, &edited, false);
    let (_, saved) = Storage::open(&source, fs::read(&source).unwrap()).unwrap();
    assert_eq!(saved.plain_text(StoryRef::Body), edited);
}

#[gpui::test]
fn encrypted_word_opens_after_retrying_the_password(cx: &mut TestAppContext) {
    cx.update(|cx| {
        ::ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().canonicalize().unwrap().join("Encrypted.docx");
    fs::write(&path, ENCRYPTED).unwrap();
    let mut editor = None;
    let window = cx.open_window(size(px(1100.), px(770.)), |window, cx| {
        let entity = cx.new(|cx| Editor::new(vec![], Preferences::default(), window, cx));
        editor = Some(entity.clone());
        Root::new(entity, window, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    dispatch(&mut view, &editor, Command::OpenPaths(vec![path.clone()]));
    let field = view.update(|_, cx| {
        let editor = editor.read(cx);
        assert!(editor.workspace.secondary.is_empty());
        let dialog = editor.dialog.as_ref().unwrap();
        assert!(matches!(&dialog.form, Form::UnlockWord(source) if source == &path));
        dialog.input.clone().unwrap()
    });

    view.update(|w, cx| field.update(cx, |input, cx| input.set_value("wrong", w, cx)));
    dispatch(&mut view, &editor, Command::Accept);
    view.update(|_, cx| {
        let editor = editor.read(cx);
        assert!(editor.workspace.secondary.is_empty());
        let message = editor.dialog.as_ref().unwrap().error.as_deref().unwrap();
        assert!(message.contains("the password is incorrect"));
        assert!(field.read(cx).value().is_empty());
    });

    view.update(|w, cx| field.update(cx, |input, cx| input.set_value("fixture-password", w, cx)));
    dispatch(&mut view, &editor, Command::Accept);
    view.update(|_, cx| {
        let editor = editor.read(cx);
        assert!(editor.dialog.is_none());
        let tab = editor.word().unwrap();
        assert_eq!(tab.storage().path(), Some(path.as_path()));
        assert!(tab.storage().is_encrypted() && !tab.storage().read_only());
    });
    assert_eq!(fs::read(path).unwrap(), ENCRYPTED);
}

#[gpui::test]
fn word_sets_and_confirms_an_opening_password_before_save(cx: &mut TestAppContext) {
    cx.update(|cx| {
        ::ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().canonicalize().unwrap().join("Protected.docx");
    let mut editor = None;
    let window = cx.open_window(size(px(1100.), px(770.)), |window, cx| {
        let entity = cx.new(|cx| Editor::new(vec![], Preferences::default(), window, cx));
        editor = Some(entity.clone());
        Root::new(entity, window, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    dispatch(&mut view, &editor, Command::New(FileFormat::Docs));
    dispatch(&mut view, &editor, Command::Word(Action::Protect));
    enter_opening_password(&mut view, "fixture-password", "mismatch");
    dispatch(&mut view, &editor, Command::Accept);
    view.update(|_, cx| {
        let editor = editor.read(cx);
        let dialog = editor.dialog.as_ref().unwrap();
        assert!(matches!(dialog.form, Form::ProtectWord(_)));
        assert_eq!(dialog.error.as_deref(), Some("The passwords don't match."));
        assert!(!editor.word().unwrap().storage().is_encrypted());
    });
    view.simulate_keystrokes("cmd-a");
    view.simulate_input("fixture-password");
    dispatch(&mut view, &editor, Command::Accept);
    view.update(|_, cx| {
        let editor = editor.read(cx);
        assert!(editor.dialog.is_none());
        let tab = editor.word().unwrap();
        assert!(tab.needs_save() && tab.storage().password_pending());
    });
    assert!(!path.exists());

    view.dispatch_action(SaveFile);
    assert!(cx.did_prompt_for_new_path());
    cx.simulate_new_path_selection(|_| Some(path.clone()));
    view.run_until_parked();
    let saved = fs::read(&path).unwrap();
    assert!(matches!(
        Storage::open_for_editor(&path, saved.clone()).unwrap(),
        skaf_docs::WordOpen::PasswordRequired
    ));
    Storage::open_encrypted(&path, saved, skaf_docs::Password::new("fixture-password")).unwrap();
    view.update(|_, cx| {
        let editor = editor.read(cx);
        let tab = editor.word().unwrap();
        assert!(tab.storage().is_encrypted() && !tab.needs_save());
    });
}

#[gpui::test]
fn word_changes_and_removes_the_opening_password_through_document_tools(cx: &mut TestAppContext) {
    cx.update(|cx| {
        ::ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().canonicalize().unwrap().join("Protected.docx");
    let initial_password = || skaf_docs::Password::new("fixture-password");
    let mut initial = Storage::default();
    initial.set_open_password(initial_password()).unwrap();
    initial
        .save(&path, &Document::from_text(TEXT), false)
        .unwrap();
    let original = fs::read(&path).unwrap();
    let (storage, doc) =
        Storage::open_encrypted(&path, original.clone(), initial_password()).unwrap();

    let mut editor = None;
    let window = cx.open_window(size(px(1100.), px(770.)), |window, cx| {
        let entity = cx.new(|cx| Editor::new(vec![], Preferences::default(), window, cx));
        editor = Some(entity.clone());
        Root::new(entity, window, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.update(|window, cx| {
        editor.update(cx, |editor, cx| editor.add_word(storage, doc, window, cx));
    });
    dispatch(&mut view, &editor, Command::Ask(Form::Commands));
    view.simulate_input("change opening password");
    dispatch(&mut view, &editor, Command::Accept);
    enter_opening_password(
        &mut view,
        "updated-fixture-password",
        "updated-fixture-password",
    );
    dispatch(&mut view, &editor, Command::Accept);
    assert_eq!(fs::read(&path).unwrap(), original);
    dispatch(&mut view, &editor, Command::Save(false));
    let encrypted = fs::read(&path).unwrap();
    Storage::open_encrypted(
        &path,
        encrypted.clone(),
        skaf_docs::Password::new("updated-fixture-password"),
    )
    .unwrap();

    dispatch(&mut view, &editor, Command::Ask(Form::Commands));
    view.simulate_input("remove opening password");
    dispatch(&mut view, &editor, Command::Accept);
    view.update(|_, cx| {
        assert!(matches!(
            editor.read(cx).dialog.as_ref().unwrap().form,
            Form::RemoveWordPassword(_)
        ));
    });
    dispatch(&mut view, &editor, Command::Accept);
    assert_eq!(fs::read(&path).unwrap(), encrypted);
    dispatch(&mut view, &editor, Command::Save(false));
    assert_existing(&mut view, &editor, &path, TEXT, false);
    let (_, reopened) = Storage::open(&path, fs::read(&path).unwrap()).unwrap();
    assert_eq!(reopened.plain_text(StoryRef::Body), TEXT);
}

#[gpui::test]
fn new_word_document_cannot_be_saved_as_an_unsupported_type(cx: &mut TestAppContext) {
    cx.update(|cx| {
        ::ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let folder = tempfile::tempdir().unwrap();
    let mut editor = None;
    let window = cx.open_window(size(px(1100.), px(770.)), |window, cx| {
        let entity = cx.new(|cx| Editor::new(vec![], Preferences::default(), window, cx));
        editor = Some(entity.clone());
        Root::new(entity, window, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    dispatch(&mut view, &editor, Command::New(FileFormat::Docs));
    // Blank documents may never replace even a DOCX-shaped destination
    // that is unreadable or encrypted.
    for (name, original) in [
        ("Encrypted.docx", ENCRYPTED),
        ("Malformed.docx", b"PK\x03\x04".as_slice()),
    ] {
        let path = folder.path().join(name);
        fs::write(&path, original).unwrap();
        view.dispatch_action(SaveFile);
        assert!(cx.did_prompt_for_new_path());
        cx.simulate_new_path_selection(|_| Some(path.clone()));
        view.run_until_parked();
        redraw(&mut view);
        assert_error(
            &mut view,
            &editor,
            "Choose a new filename. The destination could not be created.",
        );
        dismiss(&mut view);
        assert_eq!(fs::read(&path).unwrap(), original);
        view.update(|_, cx| assert!(editor.read(cx).word().unwrap().storage().path().is_none()));
    }
    for ext in [
        "doc", "docm", "dot", "dotm", "dotx", "odt", "ott", "rtf", "zip",
    ] {
        let target = folder.path().join(format!("Untitled.{ext}"));
        view.dispatch_action(SaveFile);
        assert!(cx.did_prompt_for_new_path(), "{ext}");
        cx.simulate_new_path_selection(|_| Some(target.clone()));
        view.run_until_parked();
        redraw(&mut view);
        let reason = if matches!(ext, "docm" | "dotm" | "dotx") {
            "Choose .docx, or .dotx when saving a copy of a Word template."
        } else {
            "Choose a Word package (.docx)."
        };
        assert_toast(&mut view, &editor, reason);
        assert!(!target.exists());
        view.update(|_, cx| {
            assert!(editor.read(cx).word().unwrap().storage().path().is_none());
        });
    }
}

#[gpui::test]
fn saving_over_a_word_template_shows_a_toast(cx: &mut TestAppContext) {
    cx.update(|cx| {
        ::ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().canonicalize().unwrap();
    let docx = root.join("Source.docx");
    let template = root.join("Template.dotx");
    Storage::default()
        .save(&docx, &Document::new(), true)
        .unwrap();
    let (mut storage, doc) =
        Storage::open(&docx.with_extension("dotx"), fs::read(&docx).unwrap()).unwrap();
    storage.save(&template, &doc, true).unwrap();
    let original = fs::read(&template).unwrap();

    let mut editor = None;
    let window = cx.open_window(size(px(1100.), px(770.)), |window, cx| {
        let entity = cx.new(|cx| Editor::new(vec![], Preferences::default(), window, cx));
        editor = Some(entity.clone());
        Root::new(entity, window, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    dispatch(
        &mut view,
        &editor,
        Command::OpenPaths(vec![template.clone()]),
    );
    view.simulate_input(TEXT);

    view.dispatch_action(SaveAs);
    assert!(cx.did_prompt_for_new_path());
    cx.simulate_new_path_selection(|_| Some(template.clone()));
    view.run_until_parked();
    redraw(&mut view);

    view.update(|_, cx| {
        let editor = editor.read(cx);
        assert!(editor.dialog.is_none());
        assert_eq!(
            editor.notices.toast.as_ref().unwrap().1,
            "This file requires Save As to preserve its original contents."
        );
    });
    assert_existing(&mut view, &editor, &template, TEXT, true);
    assert_eq!(fs::read(template).unwrap(), original);
}

#[gpui::test]
fn word_picker_replaces_existing_docx_and_pdf_after_confirmation(cx: &mut TestAppContext) {
    cx.update(|cx| {
        ::ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().canonicalize().unwrap();
    let docx = root.join("Report.docx");
    let pdf = root.join("Report.pdf");
    let mut original = Storage::default();
    let blank = Document::new();
    original.save(&docx, &blank, true).unwrap();
    original.export_pdf(&pdf, &blank).unwrap();
    let old_docx = fs::read(&docx).unwrap();
    let old_pdf = fs::read(&pdf).unwrap();

    let mut editor = None;
    let window = cx.open_window(size(px(1100.), px(770.)), |window, cx| {
        let entity = cx.new(|cx| Editor::new(vec![], Preferences::default(), window, cx));
        editor = Some(entity.clone());
        Root::new(entity, window, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    dispatch(&mut view, &editor, Command::New(FileFormat::Docs));
    view.simulate_input(TEXT);

    view.dispatch_action(SaveAs);
    assert!(cx.did_prompt_for_new_path());
    view.simulate_input(EDIT);
    let edited = format!("{TEXT}{EDIT}");
    cx.simulate_new_path_selection(|_| Some(docx.clone()));
    view.run_until_parked();
    redraw(&mut view);
    assert_toast(&mut view, &editor, "This document changed. Save it again.");
    assert!(!cx.has_pending_prompt());
    assert_eq!(fs::read(&docx).unwrap(), old_docx);

    for (command, path, before) in [
        (Command::Save(true), &docx, old_docx),
        (Command::Word(Action::Export), &pdf, old_pdf),
    ] {
        dispatch(&mut view, &editor, command.clone());
        assert!(cx.did_prompt_for_new_path());
        cx.simulate_new_path_selection(|_| Some(path.with_extension("")));
        view.run_until_parked();
        assert!(cx.has_pending_prompt());
        cx.simulate_prompt_answer("Cancel");
        view.run_until_parked();
        assert_eq!(fs::read(path).unwrap(), before);

        dispatch(&mut view, &editor, command);
        assert!(cx.did_prompt_for_new_path());
        cx.simulate_new_path_selection(|_| Some(path.to_path_buf()));
        view.run_until_parked();
        assert!(cx.has_pending_prompt());
        assert_eq!(fs::read(path).unwrap(), before);
        cx.simulate_prompt_answer("Replace");
        view.run_until_parked();
        assert_ne!(fs::read(path).unwrap(), before);
        assert_existing(&mut view, &editor, &docx, &edited, false);
    }
    let (_, saved) = Storage::open(&docx, fs::read(&docx).unwrap()).unwrap();
    assert_eq!(saved.plain_text(StoryRef::Body), edited);
    assert!(fs::read(&pdf).unwrap().starts_with(b"%PDF-"));
}
