use super::{cmd, json, run, s, text};
use skaf_docs_model::{Document, Pos, StoryRef};

#[test]
fn legacy_word_extension_load_rejects_non_documents() {
    let incomplete = [0xa5; 48];
    for name in ["meeting.doc", "form.dot"] {
        assert!(crate::io::open_bytes(name, &incomplete).is_err(), "{name}");
    }
}

// Synthetic legacy Word container with a password-required record and an opaque payload.
fn protected_legacy_streams() -> Vec<u8> {
    use std::io::{Cursor, Write};
    let mut document = [0u8; 256];
    document[..12].copy_from_slice(&[0xec, 0xa5, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]);
    let mut table = [0x3c; 52];
    table[..4].copy_from_slice(&[1, 0, 1, 0]);
    let mut legacy = cfb::CompoundFile::create(Cursor::new(Vec::new())).unwrap();
    legacy.create_stream("/0Table").unwrap().write_all(&table).unwrap();
    legacy.create_stream("/WordDocument").unwrap().write_all(&document).unwrap();
    legacy.into_inner().into_inner()
}

#[test]
fn password_requests_in_legacy_word_files_are_recognized_by_extension_and_content() {
    let archive = protected_legacy_streams();
    for filename in ["ledger.doc", "input.dot", "copy"] {
        let missing = crate::io::open_bytes_with(filename, &archive, None).unwrap_err();
        assert!(crate::io::needs_password(&missing), "{filename}: {missing}");
        let denied = crate::io::open_bytes_with(filename, &archive, Some("unrelated guess")).unwrap_err();
        assert!(crate::io::wrong_password(&denied), "{filename}: {denied}");
    }
}

#[test]
fn protected_ooxml_recovers_document_content_and_metadata_regardless_of_word_suffix() {
    let secret = "Shared agenda";
    let mut source = Document::from_text("Discussion notes from the board");
    source.core.title = "Board briefing".into();
    let content = skaf_docs_docx::write(&source).unwrap();
    let packages = [
        skaf_docs_docx::encrypt_standard_for_tests(&content, secret, 128).unwrap(),
        skaf_docs_docx::encrypt_with_spin_count(&content, secret, 9).unwrap(),
    ];
    for (variant, package) in packages.iter().enumerate() {
        for name in ["board.doc", "board.docx", "board.dot", "board-copy"] {
            for (password, category) in
                [(None, crate::io::needs_password as fn(&str) -> bool), (Some("A different password"), crate::io::wrong_password)]
            {
                let error = crate::io::open_bytes_with(name, package, password).unwrap_err();
                assert!(category(&error), "{variant} {name}: {error}");
            }

            let (opened, protected) = crate::io::open_bytes_with(name, package, Some(secret)).unwrap();
            assert!(protected, "{variant} {name}");
            assert_eq!(opened.plain_text(StoryRef::Body), "Discussion notes from the board");
            assert_eq!(opened.core.title, "Board briefing");
        }
    }
}

#[test]
fn common_text_encodings_decode_on_file_open() {
    for (raw, decoded) in
        [(&[0x80][..], "€"), (b"M\0N\0", "MN"), (b"\0M\0N", "MN"), ("Crème €".as_bytes(), "Crème €"), (b"\xff\xfeM\0N\0", "MN"), (b"M\0N", "MN")]
    {
        let page = crate::io::open_bytes("notes.txt", raw).unwrap();
        assert_eq!(page.plain_text(StoryRef::Body), decoded, "{raw:?}");
    }
    assert_eq!(crate::io::decode_text(b"touch\xe9 \x80"), "touché €");
}

#[test]
fn plain_text_export_carries_list_labels_and_crlf_paragraph_delimiters() {
    for (markdown, expected) in [
        ("- tea\n- sugar\n\n1. Wash\n2. Serve\n", "•\ttea\r\n•\tsugar\r\n1.\tWash\r\n2.\tServe"),
        ("Text above\n\nText below\n", "Text above\r\nText below"),
    ] {
        let doc = crate::io::open_bytes("checklist.md", markdown.as_bytes()).unwrap();
        assert_eq!(crate::io::save_bytes("checklist.txt", &doc).unwrap(), expected.as_bytes());
    }
}

#[test]
fn the_registry_gives_each_command_and_shortcut_a_unique_entry() {
    let commands = cmd::registry();
    assert!(commands.all().len() > 150);
    let mut ids = std::collections::HashSet::new();
    let mut keys = std::collections::HashMap::new();
    for descriptor in commands.all() {
        assert!(ids.insert(descriptor.id), "duplicate command {}", descriptor.id);
        for alias in descriptor.shortcut.split(" / ").filter(|key| !key.is_empty()) {
            let previous = keys.insert(alias.to_ascii_lowercase(), descriptor.id);
            assert_eq!(previous, None, "{alias} would shadow {}", descriptor.id);
        }
    }
    assert_eq!(commands.by_shortcut("Shift+F3").map(|c| c.id), Some("format.changeCase"));
}

fn shortcuts(expected: &[(&str, Option<&str>)]) {
    let commands = cmd::registry();
    for &(shortcut, wanted) in expected {
        assert_eq!(commands.by_shortcut(shortcut).map(|action| action.id), wanted, "{shortcut}");
    }
}

#[test]
fn default_keyboard_bindings_resolve_to_document_actions() {
    let defaults = [
        ("Alt+F7", "review.spelling"),
        ("Mod+Alt+1", "para.heading1"),
        ("Mod+Alt+P", "view.printLayout"),
        ("Mod+Alt+O", "view.outline"),
        ("Mod+Alt+N", "view.draft"),
        ("Mod+Alt+S", "view.split"),
        ("Mod+Alt+-", "text.emDash"),
        ("Mod+Shift+F5", "insert.bookmark"),
        ("Shift+F12", "file.save"),
        (cmd::mac_or("Ctrl+Q", "Mod+Q"), "para.reset"),
        (cmd::mac_or("Ctrl+Space", "Mod+Space"), "format.resetChar"),
        (cmd::mac_or("Ctrl+Shift+D", "Alt+Shift+D"), "insert.dateField"),
        ("Alt+Left", "caret.wordLeft"),
        ("Alt+Right", "caret.wordRight"),
        ("Mod+Left", cmd::mac_or("caret.home", "caret.wordLeft")),
        ("Mod+Right", cmd::mac_or("caret.end", "caret.wordRight")),
        ("Shift+F1", "styles.inspector"),
        ("Alt+F8", "tools.macros"),
        ("Mod+Shift+X", "format.strikethrough"),
        ("Shift+F4", "edit.findNext"),
        ("Mod+Insert", "edit.copy"),
        ("Shift+Insert", "edit.paste"),
        ("Mod+Alt+Z", "edit.goBack"),
        ("Mod+Alt+F2", "file.open"),
        ("Alt+Shift+F2", "file.save"),
        ("Mod+Alt+I", "file.print"),
        ("Alt+Shift+F1", "fields.previous"),
        ("Mod+PageUp", "edit.findPrevious"),
        ("Mod+F3", "edit.spike"),
        ("Mod+Shift+F3", "edit.insertSpike"),
        ("F3", "edit.findNext"),
        ("Shift+F3", "format.changeCase"),
        ("F12", "file.saveAs"),
        ("Mod+Alt+M", "review.newComment"),
        ("Mod+H", "edit.findReplace"),
    ];
    shortcuts(&defaults.map(|(key, command)| (key, Some(command))));
}

#[test]
fn each_platform_retains_its_platform_specific_default_bindings() {
    let mappings: &[(&str, Option<&str>)] = if cfg!(target_os = "macos") {
        &[
            ("Mod+Shift+S", Some("file.saveAs")),
            ("Mod+Alt+D", None),
            ("Mod+Alt+E", Some("references.endnote")),
            ("Mod+Shift+G", Some("edit.findPrevious")),
            ("Mod+Alt+A", Some("review.newComment")),
            ("Mod+Alt+L", Some("review.spelling")),
            ("Ctrl+H", Some("edit.findReplace")),
        ]
    } else {
        &[
            ("Alt+F1", Some("fields.next")),
            ("Alt+F2", Some("file.saveAs")),
            ("Alt+F3", Some("insert.autoText")),
            ("Mod+Shift+S", Some("styles.apply")),
            ("Mod+Alt+C", Some("text.copyright")),
            ("Mod+Alt+D", Some("references.endnote")),
            ("Mod+Alt+A", None),
            ("Mod+Shift+G", Some("review.wordCount")),
            ("Mod+Alt+H", Some("format.highlight")),
            ("Alt+Shift+L", Some("outline.firstLineOnly")),
            ("Alt+Shift+>", Some("references.nextFootnote")),
            ("Alt+Shift+.", Some("references.nextFootnote")),
            ("Alt+Shift+R", Some("layout.linkToPrevious")),
        ]
    };
    shortcuts(mappings);
}

#[test]
fn resetting_direct_styles_leaves_the_heading_style_effective() {
    let mut editor = s();
    run(&mut editor, "text.insert", json!({"text": "Quarterly review"}));
    for action in ["para.heading1", "para.indent", "para.alignCenter", "para.reset"] {
        run(&mut editor, action, json!({}));
    }
    let p = editor.doc.para_at(&Pos::body(0, 0)).unwrap();
    assert_eq!((p.props.align, p.props.indent_left), (None, None));
    assert_eq!(p.props.style.as_deref(), Some("Heading1"));

    for action in ["select.all", "format.bold", "format.resetChar"] {
        run(&mut editor, action, json!({}));
    }
    let p = editor.doc.para_at(&Pos::body(0, 0)).unwrap();
    assert_eq!(p.props_of_char(3).bold, None);
    assert_eq!(p.props.style.as_deref(), Some("Heading1"));

    for action in ["caret.docEnd", "text.emDash"] {
        run(&mut editor, action, json!({}));
    }
    assert_eq!(text(&editor), "Quarterly review—");
}

use skaf_docs_proof as proof;
use std::path::Path;

fn dictionary_guard() -> std::sync::MutexGuard<'static, ()> {
    crate::custom_dict::DICT_TEST_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn remembered(word: &str) -> bool {
    proof::user_dictionary().iter().any(|entry| entry == word)
}

fn persisted_word(path: &Path, word: &str) -> bool {
    std::fs::read_to_string(path).unwrap().lines().any(|entry| entry == word)
}

#[test]
fn dictionary_edits_persist_while_ignored_words_stay_out_of_user_storage() {
    let _guard = dictionary_guard();
    let local = tempfile::tempdir().unwrap();
    let wordfile = local.path().join("my-words.txt");
    let mut editor = s();
    editor.user_dict_path = Some(wordfile.clone());

    let accepted = "zjqdictionarykept";
    run(&mut editor, "review.addToDictionary", json!({"word": accepted}));
    assert!(persisted_word(&wordfile, accepted));
    run(&mut editor, "file.options", json!({"removeWords": [accepted]}));
    assert!(!persisted_word(&wordfile, accepted));

    let ignored = "zjqsessiononly";
    assert!(!proof::is_correct(ignored));
    run(&mut editor, "review.ignoreAll", json!({"word": ignored}));
    assert!(proof::is_correct(ignored));
    assert!(!remembered(ignored));
    assert!(!persisted_word(&wordfile, ignored));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn profile_path_settings_respect_automation_read_and_write_roots() {
    let _guard = dictionary_guard();
    let workspace = tempfile::tempdir().unwrap();
    let input = workspace.path().join("sources");
    let output = workspace.path().join("exports");
    let outside = workspace.path().join("private");
    for location in [&input, &output, &outside] {
        std::fs::create_dir(location).unwrap();
    }
    let roots = crate::file_access::AutomationRoots::new(Some(&input), Some(&output)).unwrap();
    let mut editor = s();
    let forbidden_dictionary = outside.join("dictionary.txt");
    editor.user_dict_path = Some(forbidden_dictionary.clone());
    let try_run =
        |editor: &mut crate::Session, command, args: serde_json::Value| crate::file_access::confine(roots.as_ref(), || editor.run(command, &args));
    let transient = "zjqconfinedwrite";
    try_run(&mut editor, "review.addToDictionary", json!({"word": transient})).unwrap();
    assert!(remembered(transient));
    proof::remove_word(transient);
    assert!(!forbidden_dictionary.exists());

    std::fs::write(&forbidden_dictionary, "outsideterm\n").unwrap();
    assert!(try_run(&mut editor, "file.options", json!({"customDictionary": forbidden_dictionary})).is_err());
    for setting in ["dictionariesFolder", "userTemplatesFolder", "defaultFileLocation"] {
        assert!(try_run(&mut editor, "file.options", json!({setting: outside})).is_err(), "{setting}");
    }
    assert!(editor.prefs.custom_dictionary.is_none());
    assert!(editor.prefs.dictionaries_folder.is_none());
    assert!(editor.prefs.default_file_location.is_none());
    assert!(editor.prefs.user_templates_folder.is_none());
    try_run(&mut editor, "file.options", json!({"userTemplatesFolder": input})).unwrap();
    assert_eq!(editor.prefs.user_templates_folder.as_deref(), input.to_str());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn default_location_round_trips_through_preferences_and_invalid_updates_leave_it_alone() {
    let sandbox = tempfile::tempdir().unwrap();
    let projects = sandbox.path().join("Projects");
    std::fs::create_dir(&projects).unwrap();
    let ordinary_file = sandbox.path().join("brief.txt");
    std::fs::write(&ordinary_file, "brief").unwrap();
    let mut editor = s();
    assert_eq!(editor.prefs.default_file_location, None);
    assert!(run(&mut editor, "file.options", json!({"author": "A. Writer"}))["defaultFileLocation"].is_null());
    let selected = run(&mut editor, "file.options", json!({"defaultFileLocation": projects}));
    assert_eq!(selected["defaultFileLocation"], json!(projects));
    assert_eq!(selected["opened"], false);
    let stored = serde_json::to_value(&editor.prefs).unwrap();
    assert_eq!(stored["defaultFileLocation"], json!(projects));
    let restored: crate::Prefs = serde_json::from_value(stored).unwrap();
    assert_eq!(restored.default_file_location.as_deref(), projects.to_str());

    for malformed in [
        json!("relative/example"),
        json!(projects.join("ghost")),
        json!(ordinary_file),
        json!("/tmp/contains\u{0}nul"),
        json!("n".repeat(5000)),
        json!(17),
        json!(["nested"]),
    ] {
        assert!(editor.run("file.options", &json!({"defaultFileLocation": malformed})).is_err(), "{malformed}");
        assert_eq!(editor.prefs.default_file_location.as_deref(), projects.to_str());
    }
    for network in [r"\\files\public\projects", "//files/public"] {
        let rejected = editor.run("file.options", &json!({"defaultFileLocation": network})).unwrap_err().to_string();
        assert!(rejected.contains("network folder"), "{rejected}");
        assert_eq!(editor.prefs.default_file_location.as_deref(), projects.to_str());
    }
    for reset in ["auto", ""] {
        run(&mut editor, "file.options", json!({"defaultFileLocation": projects}));
        run(&mut editor, "file.options", json!({"defaultFileLocation": reset}));
        assert_eq!(editor.prefs.default_file_location, None);
    }
}

#[test]
fn dictionary_commands_validate_words_under_the_same_rules_as_storage() {
    let _guard = dictionary_guard();
    let mut editor = s();
    let long = "w".repeat(65);
    for invalid in ["with space", "column\tbreak", "control\u{7}character", &long] {
        assert!(editor.run("review.addToDictionary", &json!({"word": invalid})).is_err());
        assert!(!remembered(invalid));
    }
    run(&mut editor, "review.addToDictionary", json!({"word": "  zjqtrimthis  "}));
    assert!(remembered("zjqtrimthis"));
    proof::remove_word("zjqtrimthis");
}

fn utf16le(text: &str) -> Vec<u8> {
    [0xff, 0xfe].into_iter().chain(text.encode_utf16().flat_map(u16::to_le_bytes)).collect()
}

#[test]
fn switching_dictionary_files_replaces_active_words_and_saves_using_the_file_encoding() {
    let _guard = dictionary_guard();
    let folder = tempfile::tempdir().unwrap();
    let defaults = folder.path().join("defaults.txt");
    let custom = folder.path().join("personal.dic");
    std::fs::write(&defaults, "zjqdefaultword\n").unwrap();
    std::fs::write(&custom, utf16le("zjqpersonal\r\nzjqanother\r\n")).unwrap();
    crate::custom_dict::load_custom_dictionary(&defaults).unwrap();
    let mut editor = s();
    editor.default_user_dict_path = Some(defaults.clone());
    editor.user_dict_path = Some(defaults.clone());

    assert!(proof::is_correct("zjqdefaultword"));
    assert!(!proof::is_correct("zjqpersonal"));
    let selected = run(&mut editor, "file.options", json!({"customDictionary": custom}));
    assert_eq!(selected["customDictionary"], json!(custom));
    assert_eq!(editor.prefs.custom_dictionary.as_deref(), custom.to_str());
    assert_eq!(editor.user_dict_path.as_ref(), Some(&custom));
    assert!(!proof::is_correct("zjqdefaultword"));
    assert!(proof::is_correct("zjqpersonal"));
    assert!(proof::is_correct("zjqanother"));

    run(&mut editor, "review.addToDictionary", json!({"word": "zjqjustadded"}));
    let raw = std::fs::read(&custom).unwrap();
    assert!(raw.starts_with(&[0xff, 0xfe]));
    let decoded = crate::custom_dict::decode_dictionary_bytes(&raw).unwrap();
    assert!(decoded.contains("zjqpersonal"));
    assert!(decoded.contains("zjqjustadded"));

    run(&mut editor, "file.options", json!({"customDictionary": "auto"}));
    assert!(editor.prefs.custom_dictionary.is_none());
    assert_eq!(editor.user_dict_path.as_ref(), Some(&defaults));
    assert!(!proof::is_correct("zjqpersonal"));
    assert!(!proof::is_correct("zjqjustadded"));
    assert!(proof::is_correct("zjqdefaultword"));
    editor.prefs.custom_dictionary = Some("/stale/not-found.dic".into());
    run(&mut editor, "file.options", json!({"customDictionary": "auto"}));
    assert!(editor.prefs.custom_dictionary.is_none());
    proof::remove_word("zjqdefaultword");
}

#[test]
fn dictionary_binding_rejects_missing_nonfiles_relative_and_oversized_paths() {
    let _guard = dictionary_guard();
    let folder = tempfile::tempdir().unwrap();
    let mut editor = s();
    let set_by = |editor: &mut crate::Session, value: serde_json::Value| editor.run("file.options", &json!({"customDictionary": value}));
    assert!(set_by(&mut editor, json!(folder.path().join("absent.dic"))).is_err());
    for (path, reason) in [(json!(folder.path()), "is a folder, not a file"), (json!("relative.dic"), "isn't a full path")] {
        let error = set_by(&mut editor, path).unwrap_err();
        assert!(format!("{error:?}").contains(reason), "{error:?}");
    }
    let too_large = folder.path().join("oversize.txt");
    std::fs::File::create(&too_large).unwrap().set_len(crate::custom_dict::MAX_CUSTOM_FILE_BYTES + 1).unwrap();
    assert!(set_by(&mut editor, json!(too_large)).is_err());
    assert_eq!(editor.prefs.custom_dictionary, None);
}

#[test]
fn malformed_dictionaries_leave_all_settings_and_words_unchanged() {
    let _guard = dictionary_guard();
    let folder = tempfile::tempdir().unwrap();
    let defaults = folder.path().join("builtin-user.txt");
    let bound = folder.path().join("personal.dic");
    let corrupt = folder.path().join("invalid.dic");
    std::fs::write(&bound, "zjqboundterm\n").unwrap();
    std::fs::write(&corrupt, [b'a', 0xff, b'b']).unwrap();
    let mut editor = s();
    editor.default_user_dict_path = Some(defaults.clone());
    run(
        &mut editor,
        "file.options",
        json!({
            "author": "Anna", "initials": "AW", "units": "centimeters", "region": "pl-PL",
            "dictionariesFolder": folder.path(), "customDictionary": bound, "markGrammar": true, "checkSpelling": true,
        }),
    );
    assert!(proof::is_correct("zjqboundterm"));
    let before = cmd::options::current(&editor);
    let error = editor
        .run(
            "file.options",
            &json!({
                "author": "Liam", "initials": "LS", "units": "inches", "region": "en-US",
                "dictionariesFolder": "auto", "customDictionary": corrupt, "markGrammar": false,
                "checkSpelling": false, "addWords": ["zjqdiscardedterm"],
            }),
        )
        .unwrap_err();
    assert!(format!("{error:?}").contains("malformed"));
    assert_eq!(cmd::options::current(&editor), before);
    assert_eq!(editor.user_dict_path.as_ref(), Some(&bound));
    assert!(!proof::is_correct("zjqdiscardedterm"));

    std::fs::write(defaults, [b'c', 0xff]).unwrap();
    let error = editor.run("file.options", &json!({"customDictionary": "auto", "units": "points"})).unwrap_err();
    assert!(format!("{error:?}").contains("malformed"));
    assert_eq!(cmd::options::current(&editor), before);
    assert_eq!(editor.prefs.custom_dictionary.as_deref(), bound.to_str());
    proof::remove_word("zjqboundterm");
}

#[cfg(unix)]
#[test]
fn unix_dictionary_binding_requires_a_usable_regular_file() {
    let _guard = dictionary_guard();
    let folder = tempfile::tempdir().unwrap();
    let original = folder.path().join("personal.dic");
    let link = folder.path().join("linked.dic");
    std::fs::write(&original, "example\n").unwrap();
    std::os::unix::fs::symlink(&original, &link).unwrap();
    let mut editor = s();
    let result = editor.run("file.options", &json!({"customDictionary": link})).unwrap_err();
    assert!(format!("{result:?}").contains("is a symbolic link"));

    let mut permissions = std::fs::metadata(&original).unwrap().permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(&original, permissions).unwrap();
    let result = editor.run("file.options", &json!({"customDictionary": original})).unwrap_err();
    let reason = format!("{result:?}");
    assert!(reason.contains("read-only") || reason.contains("Permission denied"), "{reason}");
}

#[test]
fn proofing_skips_runs_without_a_dictionary_and_continues_to_check_english() {
    let mut primary = s();
    run(&mut primary, "text.insert", json!({"text": "ąžuolas labas"}));
    assert!(!run(&mut primary, "review.issues", json!({})).as_array().unwrap().is_empty());
    run(&mut primary, "select.all", json!({}));
    run(&mut primary, "review.language", json!({"lang": "lt-LT"}));
    assert_eq!(run(&mut primary, "review.issues", json!({})), json!([]));

    let mut english = s();
    run(&mut english, "text.insert", json!({"text": "Hello helo world"}));
    assert_eq!(run(&mut english, "review.issues", json!({})).as_array().unwrap().len(), 1);
}
