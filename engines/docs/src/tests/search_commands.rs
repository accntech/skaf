use super::*;
use serde_json::Value;
use skaf_docs_model::Document;

fn editor(input: &str) -> Session {
    let mut page = s();
    run(&mut page, "document.setText", json!({"text":input}));
    run(&mut page, "caret.docStart", json!({}));
    page
}

fn query(edit: &mut Session, pattern: &str, opts: Value) -> Value {
    let mut args = json!({"text":pattern});
    args.as_object_mut().unwrap().extend(opts.as_object().unwrap().clone());
    run(edit, "edit.find", args)
}

fn replace_all(edit: &mut Session, pattern: &str, replacement: &str, opts: Value) -> usize {
    let mut args = json!({"text":pattern, "with":replacement});
    args.as_object_mut().unwrap().extend(opts.as_object().unwrap().clone());
    run(edit, "edit.replaceAll", args)["replaced"].as_u64().unwrap() as usize
}

#[test]
fn case_sensitive_replace_and_regex_count() {
    let mut page = editor("bee wasp bee\nBee moth");
    assert_eq!(query(&mut page, "bee", json!({}))["count"], 3);
    assert_eq!(replace_all(&mut page, "bee", "ant", json!({"matchCase":true})), 2);
    assert_eq!(text(&page), "ant wasp ant\nBee moth");
    assert_eq!(query(&mut page, r"\b\w{3}\b", json!({"regex":true,"matchCase":false}))["count"], 3);
}

#[test]
fn bad_replace_parameters_preserve_document_caret_history_and_query() {
    let original = "rose Rose violet";
    for retained in [false, true] {
        let mut page = Session::new(Document::from_text(original));
        if retained {
            assert_eq!(query(&mut page, "rose", json!({"matchCase":true}))["count"], 1);
            page.find.replace = "lily".into();
        }
        let selection = page.sel.clone();
        let history = page.undo_mark();
        let cases = [
            (json!({"text":"violet","with":"iris","matchCase":false,"matchcase":true}), "unknown parameter `matchcase`"),
            (json!({"text":"rose","with":"iris","matchCase":"true"}), "must be a boolean"),
            (json!({"text":"rose","with":"iris","matchCase":3}), "must be a boolean"),
            (json!({"text":"rose","with":"iris","wholeWord":"false"}), "must be a boolean"),
            (json!({"text":42,"with":"iris"}), "`text` must be a string"),
            (json!({"with":17}), "`with` must be a string"),
            (json!("rose"), "parameters must be an object"),
            (json!(69), "parameters must be an object"),
            (json!(["rose"]), "parameters must be an object"),
        ];
        for (args, problem) in cases {
            assert!(matches!(page.run("edit.replaceAll",&args),Err(crate::CmdError::Params(msg)) if msg.contains(problem)), "{args}");
            assert_eq!(text(&page), original);
            assert_eq!(page.sel, selection);
            assert_eq!(page.undo_mark(), history);
            assert!(!page.dirty);
            assert_eq!(page.find.query, if retained { "rose" } else { "" });
            assert_eq!(page.find.replace, if retained { "lily" } else { "" });
            assert_eq!(page.find.match_case, retained);
        }
        if retained {
            assert_eq!(run(&mut page, "edit.replaceAll", Value::Null)["replaced"], 1);
            assert_eq!(text(&page), "lily Rose violet");
        } else {
            assert_eq!(replace_all(&mut page, "rose", "iris", json!({"matchCase":null})), 2);
            assert_eq!(text(&page), "iris iris violet");
        }
    }
    for (opt, count, after) in [(json!({}), 2, "iris iris violet"), (json!({"matchCase":true}), 1, "iris Rose violet")] {
        let mut page = Session::new(Document::from_text(original));
        assert_eq!(replace_all(&mut page, "rose", "iris", opt), count);
        assert_eq!(text(&page), after);
    }
    let mut page = Session::new(Document::from_text(original));
    query(&mut page, "rose", json!({"matchCase":true}));
    assert!(page.run("edit.replaceAll", &json!({"text":"violet","matchcase":true})).is_err());
    assert_eq!(run(&mut page, "edit.replaceAll", json!({"with":"iris"}))["replaced"], 1);
    assert_eq!(text(&page), "iris Rose violet");
}

fn paragraph_count(edit: &Session) -> usize {
    edit.doc.para_paths(StoryRef::Body).len()
}

#[test]
fn special_pattern_codes_work_across_paragraphs_and_undo_as_one_edit() {
    for (input, search, replacement, opts, initial, result, changed, count) in [
        ("elm\npine\nash", "m^pp", "-", "literal", 3, "el-ine\nash", 2, 1),
        ("oak / reed / grass", " / ", "^p", "literal", 1, "oak\nreed\ngrass", 3, 2),
        ("north, south", r"(\w+), (\w+)", r"$1\n$2", "regex", 1, "north\nsouth", 2, 1),
        ("high-low", "-", "^p", "regex", 1, "high\nlow", 2, 1),
    ] {
        let mut page = editor(input);
        assert_eq!(paragraph_count(&page), initial);
        if opts == "literal" {
            assert_eq!(query(&mut page, "^p", json!({}))["count"], initial - 1);
        }
        assert_eq!(replace_all(&mut page, search, replacement, json!({"regex":opts=="regex"})), count);
        assert_eq!((text(&page), paragraph_count(&page)), (result.to_owned(), changed));
        run(&mut page, "edit.undo", json!({}));
        assert_eq!((text(&page), paragraph_count(&page)), (input.to_owned(), initial));
    }
    let mut page = editor("p\tq 89 x^y");
    assert_eq!(query(&mut page, "^#", json!({"special":false}))["count"], 0);
    for (pattern, replacement, count) in [("^t", " ", 1), ("^#", "[^&]", 2), ("^^", "~", 1)] {
        assert_eq!(replace_all(&mut page, pattern, replacement, json!({"special":true})), count);
    }
    assert_eq!(text(&page), "p q [8][9] x~y");
}

#[test]
fn word_wildcards_count_and_reorder_matches() {
    let mut page = editor("Jones, Reid and Hale, Eva / hale, q");
    let flags = json!({"wildcards":true});
    assert_eq!(replace_all(&mut page, "([A-Z][a-z]@), ([A-Z][a-z]@)", r"\2 \1", flags.clone()), 2);
    assert_eq!(text(&page), "Reid Jones and Eva Hale / hale, q");
    let mut page = editor("ram reprogram rams bramble letter");
    for (pat, count) in [("<ram", 2), ("ram>", 2), ("<r*m>", 2), ("t{2}", 1), ("[!rm ]am", 0), ("[!b ]ram", 1)] {
        assert_eq!(query(&mut page, pat, flags.clone())["count"], count, "{pat}");
    }
    let mut page = editor("ram reprogram rams bramble letter");
    for option in ["matchPrefix", "matchSuffix"] {
        let flags = json!({"wildcards":false, "matchPrefix":option=="matchPrefix", "matchSuffix":option=="matchSuffix"});
        assert_eq!(query(&mut page, "ram", flags)["count"], 2, "{option}");
    }
    let mut page = editor("i.e. ie");
    assert_eq!(query(&mut page, "ie", json!({"ignorePunct":true}))["count"], 2);
}

#[test]
fn capture_expansion_handles_numbered_named_missing_and_literal_tokens() {
    for (source, pattern, replacement, after) in [
        ("Blue Red", r"(\w+) (\w+)", r"\2 \1", "Red Blue"),
        ("Blue Red", r"(\w+) (\w+)", "$2 $1", "Red Blue"),
        ("2031-04", r"(?<year>\d{4})-", "${year}/", "2031/04"),
        ("xy", "(x)(y)", "${2}${1}", "yx"),
        ("xy", "x", "[$0|${0}]", "[x|x]y"),
        ("8", r"(\d)", "$$$1", "$8"),
        ("xy", "(?<v>x)", "$v_", "y"),
        ("xy", "(?<v>x)", "${v}_", "x_y"),
        ("xy", "(x)", "$1q", "y"),
        ("xy", "(x)", "<$2>", "<>y"),
        ("xy", "(x)", r"<\9>", "<>y"),
        ("xy", "(x)", "<${absent}>", "<>y"),
        ("xy", "(x)", "<$99999999999999999999999>", "<>y"),
        ("xy", "(x)|(z)", "<$2>", "<>y"),
        ("xy", "x", "$ ${v", "$ ${vy"),
        ("xy", "x", r"\t\\\q", "\t\\\\qy"),
        ("xy", "x", "^&^t^&", "x\txy"),
        ("xy", "(x)", r"\$1\^p", "$1^py"),
    ] {
        let mut page = editor(source);
        assert_eq!(replace_all(&mut page, pattern, replacement, json!({"regex":true,"matchCase":true})), 1);
        assert_eq!(text(&page), after, "{replacement}");
    }
    for (pattern, replacement, opts, after) in [
        ("(x)", "$1^t", json!({"regex":true,"special":false}), "x^ty"),
        ("x", "$1", json!({}), "$1y"),
        ("(x)", r"$1\1", json!({"wildcards":true}), "$1xy"),
    ] {
        let mut page = editor("xy");
        replace_all(&mut page, pattern, replacement, opts);
        assert_eq!(text(&page), after);
    }
}

#[test]
#[cfg_attr(coverage, ignore = "coverage instrumentation changes timing")]
fn parser_limits_and_malformed_replacement_tokens_remain_total() {
    let mut page = editor(&"a".repeat(5000));
    let start = Instant::now();
    for pattern in ["(a@)@b", "(*)@b", "(a{1,1000}){1,1000}", "(((((a*)*)*)*)*)b"] {
        let _ = page.run("edit.find", &json!({"text":pattern,"wildcards":true}));
    }
    assert!(start.elapsed() < Duration::from_secs(20));
    for pattern in ["[z-a]", "a{5", "(ab", r"\1", "x{2000}", "[", "@"] {
        assert!(page.run("edit.find", &json!({"text":pattern,"wildcards":true})).is_err(), "{pattern}");
    }
    assert!(page.run("edit.find", &json!({"text":"x".repeat(2000),"wildcards":false})).is_err());

    let mut page = editor("ab ab");
    for expansion in ["$", "${", "${}", "${0", "$é", r"\", "${😀}", "$18446744073709551616", "${-1}", "$$$", r"\0\n\", "^"] {
        let _ = page.run("edit.replaceAll", &json!({"text":"(a)(?<n>b)?","with":expansion,"regex":true}));
    }
    for pattern in ["^", "^p^", "^u", "^99999999", "^0", "a^"] {
        let _ = page.run("edit.replaceAll", &json!({"text":pattern,"with":r"^&^c\9^p^","wildcards":false}));
    }
}

fn positions(value: &Value) -> Vec<(u64, u64)> {
    value["matches"].as_array().unwrap().iter().map(|hit| (hit["start"]["off"].as_u64().unwrap(), hit["end"]["off"].as_u64().unwrap())).collect()
}

fn tracked(source: &str, ranges: &[(usize, usize)]) -> Session {
    let mut page = editor(source);
    run(&mut page, "review.trackChanges", json!({"value":true}));
    for &(start, end) in ranges.iter().rev() {
        select(&mut page, (0, start), (0, end));
        run(&mut page, "text.delete", json!({}));
    }
    assert_eq!(text(&page), source);
    page
}

#[test]
fn tracked_deletions_change_word_boundaries_and_preserve_raw_offsets() {
    let mut page = tracked("bbb", &[(0, 1)]);
    assert_eq!(positions(&query(&mut page, "bb", json!({}))), [(1, 3)]);
    assert_eq!(positions(&query(&mut page, "^b", json!({"regex":true}))), [(1, 2)]);
    assert_eq!(replace_all(&mut page, "bb", "x", json!({})), 1);

    for (input, range, pattern, whole, case, count) in [
        ("bus stop", (3, 4), "stop", true, false, 0),
        ("bus stop", (3, 4), "busstop", true, false, 0),
        ("bus stop", (3, 4), "stop", false, false, 1),
        ("bus Qstop", (4, 5), "STOP", true, true, 0),
        ("cab", (1, 2), "cab", false, false, 0),
        ("cab", (1, 2), "b", false, false, 1),
    ] {
        let mut page = tracked(input, &[range]);
        assert_eq!(query(&mut page, pattern, json!({"wholeWord":whole,"matchCase":case}))["count"], count);
    }
    let mut page = tracked("bus Qstop", &[(4, 5)]);
    assert_eq!(positions(&query(&mut page, "STOP", json!({"wholeWord":true}))), [(5, 9)]);

    let mut page = tracked("bbb bbb", &[(0, 1), (4, 5)]);
    run(&mut page, "caret.docStart", json!({}));
    assert_eq!(query(&mut page, "bb", json!({}))["count"], 2);
    assert_eq!(run(&mut page, "edit.findNext", json!({}))["index"], 1);
    assert_eq!(run(&mut page, "edit.findPrevious", json!({}))["index"], 0);
    assert_eq!(run(&mut page, "edit.replace", json!({"text":"bb","with":"z"}))["remaining"], 1);
}

#[test]
fn single_replace_reports_action_and_next_selection_with_or_without_tracking() {
    for tracking in [true, false] {
        let mut page = editor("first QQ next QQ");
        run(&mut page, "review.trackChanges", json!({"value":tracking}));
        assert_eq!(query(&mut page, "QQ", json!({}))["count"], 2);
        for left in [1, 0, 0, 0] {
            assert_eq!(run(&mut page, "edit.replace", json!({"text":"QQ","with":"RR"}))["remaining"], left);
        }
        assert_eq!(query(&mut page, "QQ", json!({}))["count"], 0);
        if tracking {
            run(&mut page, "review.acceptAll", json!({}));
        }
        assert_eq!(text(&page), "first RR next RR");
    }
    let mut page = editor("up QQ down QQ end QQ");
    let matches = [3, 11, 18];
    for (i, (replaced, left)) in [(0, 3), (1, 2), (1, 1), (1, 0), (0, 0)].into_iter().enumerate() {
        let report = run(&mut page, "edit.replace", json!({"text":"QQ","with":"RR"}));
        assert_eq!((report["replaced"].as_u64(), report["remaining"].as_u64()), (Some(replaced), Some(left)));
        if let Some(&at) = matches.get(i) {
            assert_eq!(report["selected"]["start"]["off"], at);
            assert_eq!(report["selected"]["end"]["off"], at + 2);
        } else {
            assert!(report["selected"].is_null());
        }
    }
    assert_eq!(text(&page), "up RR down RR end RR");
}

#[test]
fn find_navigation_wraps_and_reads_fresh_dialog_options() {
    let dialog = json!({"text":"oak","with":"","matchCase":false,"wholeWord":false,"regex":false});
    for (len, next, expected) in [(4, true, &[0, 1, 2, 3, 0][..]), (2, true, &[0, 1, 0]), (3, false, &[2, 1, 0, 2])] {
        let mut page = editor(&vec!["oak"; len].join(" "));
        let cmd = if next { "edit.findNext" } else { "edit.findPrevious" };
        for index in expected {
            assert_eq!(run(&mut page, cmd, dialog.clone())["index"], *index);
        }
    }
    let mut page = editor("oak ash oak ash");
    assert_eq!(run(&mut page, "edit.findNext", dialog)["index"], 0);
    let report = run(&mut page, "edit.findNext", json!({"text":"ash"}));
    assert_eq!(report["index"], 0);
    assert_eq!(report["count"], 2);
    assert_eq!(page.sel.ordered().0.off, 4);
}
