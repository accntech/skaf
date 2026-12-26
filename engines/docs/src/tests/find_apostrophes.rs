//! Quote matching must leave the original byte positions usable for edits.
use super::{run, s, text};
use crate::Session;
use serde_json::{Value, json};

fn loaded(source: &str) -> Session {
    let mut doc = s();
    run(&mut doc, "document.setText", json!({"text":source}));
    doc
}

fn change(doc: &mut Session, pattern: &str, to: &str, count: usize, expected: &str) {
    let report = run(doc, "edit.replaceAll", json!({"text":pattern,"with":to}));
    assert_eq!(report["replaced"], count, "{pattern:?} -> {to:?}");
    assert_eq!(text(doc), expected);
}

#[test]
fn typing_and_search_use_the_same_quote_families() {
    for (keys, rendered, partials) in [("Ada's", "Ada’s", ["Ada'", "'s", "ADA'S"]), ("\"tea\"", "“tea”", ["\"tea", "tea\"", "\"TEA\""])] {
        let mut doc = s();
        for letter in keys.chars() {
            run(&mut doc, "text.insert", json!({"text":letter}));
        }
        assert_eq!(text(&doc), rendered);
        for needle in partials.into_iter().chain([keys]) {
            let found = run(&mut doc, "edit.find", json!({"text":needle}));
            assert_eq!(found["count"], 1, "{needle:?}");
        }
        assert_eq!(run(&mut doc, "edit.find", json!({"text":partials[2],"matchCase":true}))["count"], 0);
        let wrapped = format!("({rendered})");
        change(&mut doc, keys, "(^&)", 1, &wrapped);
        for (op, expected) in [("edit.undo", rendered), ("edit.redo", wrapped.as_str())] {
            run(&mut doc, op, json!({}));
            assert_eq!(text(&doc), expected);
        }
    }
}

fn check_offsets(samples: [&str; 3], outside: &str, codes: &[&str], whole: bool) {
    let source = format!("🌱 {} {outside}", samples.join(" "));
    let mut doc = loaded(&source);
    let query = samples[0];
    let found = run(&mut doc, "edit.find", json!({"text":query,"wholeWord":whole}));
    let slices = found["matches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|hit| {
            let at = |key: &str| hit[key]["off"].as_u64().unwrap() as usize;
            &source[at("start")..at("end")]
        })
        .collect::<Vec<_>>();
    assert_eq!(slices, samples);
    for (flag, value) in [("regex", true), ("wildcards", true), ("special", false)] {
        let args = json!({"text":query,(flag):value});
        assert_eq!(run(&mut loaded(&source), "edit.find", args)["count"], 1, "{flag}");
    }
    for spelling in codes.iter().chain(&samples[1..]) {
        let response = run(&mut doc, "edit.find", json!({"text":spelling}));
        assert_eq!(response["count"], 1, "{spelling}");
    }
    let expected = format!("🌱 {} {outside}", samples.map(|s| format!("<{s}>")).join(" "));
    change(&mut doc, query, "<^&>", 3, &expected);
    run(&mut doc, "edit.undo", json!({}));
    assert_eq!(text(&doc), source);
}

#[test]
fn modifier_apostrophe_is_not_ordinary_punctuation() {
    check_offsets(["D'Art", "D’Art", "D‘Art"], "DʼArt", &["D^u39Art", "D^u8217Art", "DʼArt"], true);
}

#[test]
fn primes_and_single_quotes_are_not_double_quotes() {
    check_offsets(["\"up\"", "“up”", "”up“"], "″up″ 'up'", &["^034up^034", "^u8220up^u8221"], false);
    let mut doc = loaded("“up”");
    assert_eq!(run(&mut doc, "edit.find", json!({"text":"\""}))["count"], 2);
}

#[test]
fn straight_replacements_consider_context_and_undo_as_one_action() {
    let mut doc = loaded("\"red\" or (\"blue\") 'now' I'll");
    let halfway = "“red” or (“blue”) 'now' I'll";
    change(&mut doc, "^034", "\"", 4, halfway);
    change(&mut doc, "^039", "'", 3, "“red” or (“blue”) ‘now’ I’ll");
    run(&mut doc, "edit.undo", json!({}));
    assert_eq!(text(&doc), halfway);
}

#[test]
fn adjacent_replacements_use_the_preceding_output() {
    use skaf_docs_model::Pos;
    change(&mut loaded("zz"), "z", "'\"", 2, "‘“‘“");
    let mut selected = loaded("zz");
    run(&mut selected, "select.range", json!({"anchor":Pos::body(0,1),"focus":Pos::body(0,2)}));
    let result = run(&mut selected, "edit.replace", json!({"text":"z","with":"'\""}));
    assert_eq!(result["replaced"], 1);
    assert_eq!(text(&selected), "z’”");
}

#[test]
fn equal_substitutions_do_not_count_as_edits() {
    let mut doc = loaded("’83 we’re we're 'yes' “no”");
    let styled = "’83 we’re we’re ‘yes’ “no”";
    change(&mut doc, "we're", "we're", 1, "’83 we’re we’re 'yes' “no”");
    change(&mut doc, "'", "'", 2, styled);
    change(&mut doc, "\"", "\"", 0, styled);
}

#[test]
fn single_step_replacement_advances_over_an_unchanged_match() {
    let mut doc = loaded("a’s 'ok");
    for (arguments, count, expected) in [(json!({"text":"'","with":"'"}), 0, "a’s 'ok"), (json!({}), 0, "a’s 'ok"), (json!({}), 1, "a’s ‘ok")]
    {
        let result = run(&mut doc, "edit.replace", arguments);
        assert_eq!(result["replaced"], count);
        assert_eq!(text(&doc), expected);
    }
}

#[test]
fn explicit_modes_can_request_literal_output() {
    let mut doc = loaded("“go” she’s");
    change(&mut doc, "\"", "^034", 2, "\"go\" she’s");
    change(&mut doc, "'", "^039", 1, "\"go\" she's");
    for (mut args, smart, count, expected) in [
        (json!({"text":"[“”]","regex":true}), true, 2, "\"go\""),
        (json!({"text":"“","special":false}), true, 1, "\"go”"),
        (json!({"text":"\"","regex":false,"wildcards":false}), true, 0, "“go”"),
        (json!({"text":"\"","regex":false}), false, 2, "\"go\""),
    ] {
        let mut doc = loaded("“go”");
        doc.prefs.autocorrect.smart_quotes = smart;
        args["with"] = Value::from("\"");
        assert_eq!(run(&mut doc, "edit.replaceAll", args)["replaced"], count);
        assert_eq!(text(&doc), expected);
    }
}
