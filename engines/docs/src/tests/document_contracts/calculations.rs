use super::*;
use skaf_docs_model::{InlineObject, Path, Table};

fn table(e: &Session) -> &Table {
    e.doc.body.iter().find_map(|b| b.as_table()).unwrap()
}
fn pos(e: &Session, r: u32, c: u32, offset: usize) -> Pos {
    let block = e.doc.body.iter().position(|b| b.as_table().is_some()).unwrap();
    Pos::new(StoryRef::Body, Path(vec![block as u32, r, c, 0]), offset)
}
fn value(e: &Session, r: usize, c: usize) -> Option<&str> {
    table(e).rows[r].cells[c].blocks.iter().filter_map(|b| b.as_para()).flat_map(|p| &p.objects).find_map(|o| match o {
        InlineObject::Field { instr, result, .. } if instr.starts_with('=') => Some(result.as_str()),
        _ => None,
    })
}
fn matrix() -> Session {
    let mut e = s();
    run(&mut e, "table.quick", json!({"kind":"matrix"}));
    e.sel = crate::Selection::caret(pos(&e, 3, 1, 0));
    action(&mut e, "table.insertRowBelow");
    e.sel = crate::Selection::caret(pos(&e, 4, 1, 0));
    e
}
fn recalc(e: &mut Session, r: u32, c: u32, n: usize, new: &str) {
    let left = pos(e, r, c, 0);
    let right = pos(e, r, c, n);
    run(e, "select.range", json!({"anchor":left,"focus":right}));
    run(e, "text.insert", json!({"text":new}));
    action(e, "references.updateFields");
}
fn formula(e: &mut Session, source: &str) -> Value {
    run(e, "table.formula", json!({"formula":source}))
}

#[test]
fn aggregates_and_cell_references_report_errors_without_inserting_bad_fields() {
    let mut e = matrix();
    for error in ["=MEDIAN(ABOVE)", "=SUM()"] {
        let reason = e.run("table.formula", &json!({"formula":error})).unwrap_err();
        if error.contains("MEDIAN") {
            assert!(reason.to_string().contains("MEDIAN"));
        }
        assert!(value(&e, 4, 1).is_none());
    }
    for (expression, result) in [("=2*B3+B2", "9"), ("=IF(SUM(ABOVE)>11, 1, 0)", "1"), (r#"=SUM(B2:C3) \# "0.00""#, "12.00"), ("=SUM", "12")] {
        let mut e = matrix();
        let actual = formula(&mut e, expression);
        if expression == "=SUM" {
            assert_eq!(actual["formula"], "=SUM(ABOVE)");
        }
        assert_eq!(actual["result"], result);
        assert_eq!(value(&e, 4, 1), Some(result));
    }
}

#[test]
fn every_display_switch_is_reapplied_when_the_source_changes() {
    for (suffix, before, after) in [
        ("", "12", "21"),
        ("MERGEFORMAT", "12", "21"),
        ("Hex", "C", "15"),
        ("DollarText", "twelve and 00/100", "twenty-one and 00/100"),
        (r"DollarText \* Upper", "TWELVE AND 00/100", "TWENTY-ONE AND 00/100"),
        ("CardText", "twelve", "twenty-one"),
        (r"CardText \* Caps", "Twelve", "Twenty-one"),
        (r"OrdText \* Upper", "TWELFTH", "TWENTY-FIRST"),
    ] {
        let mut expression = "=SUM(ABOVE)".to_owned();
        if !suffix.is_empty() {
            expression.push_str(r" \* ");
            expression.push_str(suffix);
        }
        let mut e = matrix();
        let initial = formula(&mut e, &expression);
        assert_eq!(initial["formula"], expression);
        assert_eq!(initial["result"], before);
        recalc(&mut e, 1, 1, 1, "10");
        assert_eq!(value(&e, 4, 1), Some(after), "{expression}");
    }
}

fn column(tag: &str, words: &[&str]) -> Session {
    let mut e = s();
    if tag.is_empty() {
        e.set_editing_language(Some("pl-PL"));
        Arc::make_mut(&mut e.doc.styles).default_chr.lang = None;
    } else {
        run(&mut e, "review.language", json!({"default":true,"lang":tag}));
    }
    run(&mut e, "insert.table", json!({"cols":1,"rows":words.len()}));
    for (i, word) in words.iter().enumerate() {
        if i != 0 {
            action(&mut e, "text.tab");
        }
        if !word.is_empty() {
            run(&mut e, "text.insert", json!({"text":word}));
        }
    }
    e
}
fn first(e: &Session) -> Vec<&str> {
    table(e).rows.iter().map(|row| row.cells[0].blocks[0].as_para().unwrap().text.as_str()).collect()
}

#[test]
fn locale_determines_valid_grouping_decimal_marks_and_currency() {
    for (tag, left, right, sum) in [
        ("", "3,50", "2,25", "5,75"),
        ("pl-PL", "4,50", "1,25", "5,75"),
        ("pl-PL", "1 200,00", "17", "1217"),
        ("pl-PL", "1\u{a0}200,50 zł", "17", "1217,50"),
        ("en-US", "$1,200.50", "17.25", "1217.75"),
    ] {
        let mut e = column(tag, &[left, right, ""]);
        assert_eq!(formula(&mut e, "=SUM(ABOVE)")["result"], sum);
    }
    for (tag, new, total) in [("en-US", "8,4", "0"), ("en-US", "120,00", "0"), ("de-DE", "120,00", "120"), ("en-US", "1,234", "1234")] {
        let mut e = column(tag, &["11", ""]);
        assert_eq!(formula(&mut e, "=SUM(ABOVE)")["result"], "11");
        recalc(&mut e, 0, 0, 2, new);
        assert_eq!(value(&e, 1, 0), Some(total));
    }
    let mut e = column("en-US", &["120,00", ""]);
    let err = e.run("table.formula", &json!({"formula":"=A1*50"})).unwrap_err();
    assert!(err.to_string().contains("A1"));
    assert_eq!(value(&e, 1, 0), None);
}

#[test]
fn collation_accounts_for_language_and_numeric_conventions() {
    for (lang, expected) in [
        ("sv-SE", vec!["apa", "zebra", "åka", "ödla"]),
        ("de-DE", vec!["Äpfel", "Bach", "Zug"]),
        ("pl-PL", vec!["Kraków", "Łódź", "Zakopane"]),
        ("pl-PL", vec!["1.", "4.", "11."]),
        ("en-US", vec!["(30)", "5", "17"]),
        ("pl-PL", vec!["1,25", "3", "13"]),
        ("en-US", vec!["3", "12.5", "1,200"]),
    ] {
        let mut input = expected.clone();
        input.rotate_left(1);
        let mut e = column(lang, &input);
        for desc in [false, true] {
            run(&mut e, "table.sort", json!({"column":0,"header":false,"descending":desc}));
            let mut result = first(&e);
            if desc {
                result.reverse();
            }
            assert_eq!(result, expected);
        }
    }
    let mut e = draft("dom\rzebra\rćma");
    run(&mut e, "review.language", json!({"lang":"pl-PL","default":true}));
    action(&mut e, "select.all");
    action(&mut e, "para.sort");
    assert_eq!(text(&e), "ćma\ndom\nzebra");
}

#[test]
fn rejected_sort_preserves_selection_and_both_sides_of_history() {
    for index in [
        json!("0"),
        json!(0.0),
        json!(0.25),
        json!(1),
        json!(-1),
        json!(false),
        json!([]),
        json!({}),
        Value::Null,
        json!(1u64 << 32),
        json!(u64::MAX),
    ] {
        let mut e = column("en-US", &["T", "R", "S"]);
        e.close_typing();
        run(&mut e, "text.insert", json!({"text":"!"}));
        let state = (e.doc.clone(), e.sel.clone(), e.dirty);
        assert!(e.run("table.sort", &json!({"column":index,"header":false})).is_err());
        assert_eq!((e.doc.clone(), e.sel.clone(), e.dirty), state);
        action(&mut e, "edit.undo");
        assert_eq!(first(&e), ["T", "R", "S"]);
        action(&mut e, "edit.redo");
        assert_eq!(e.doc, state.0);
    }
    let mut e = crate::tests::table_from("Z\t1\nY\t2\nX\t3");
    for (args, expected) in [
        (json!({"header":false}), ["X", "Y", "Z"]),
        (json!({"column":0,"header":false}), ["X", "Y", "Z"]),
        (json!({"column":1,"header":false,"descending":true}), ["X", "Y", "Z"]),
    ] {
        run(&mut e, "table.sort", args);
        assert_eq!(first(&e), expected);
        action(&mut e, "edit.undo");
        assert_eq!(first(&e), ["Z", "Y", "X"]);
    }
    let mut titled = column("en-US", &["Key", "4", "1", "2"]);
    let block = titled.doc.body.iter().position(|b| b.as_table().is_some()).unwrap();
    titled.doc.table_mut(StoryRef::Body, &Path::top(block)).unwrap().rows[0].props.header = true;
    run(&mut titled, "table.sort", json!({"column":0}));
    assert_eq!(first(&titled), ["Key", "1", "2", "4"]);
}

#[test]
fn generated_indexes_and_bibliographies_follow_polish_order() {
    for references in [true, false] {
        let mut e = s();
        let authors = ["Mazur", "Łukasiewicz", "Lis"];
        run(&mut e, "review.language", json!({"lang":"pl-PL","default":true}));
        for name in authors {
            if references {
                run(&mut e, "references.citation", json!({"source":{"author":name,"title":format!("Paper by {name}"),"year":"2022"}}));
            } else {
                run(&mut e, "text.insert", json!({"text":name}));
                select(&mut e, name);
                action(&mut e, "references.markEntry");
                action(&mut e, "caret.docEnd");
            }
            action(&mut e, "text.newParagraph");
        }
        action(&mut e, if references { "references.bibliography" } else { "references.index" });
        let all = text(&e);
        let list = if references {
            all.rsplit("References").next().unwrap().to_owned()
        } else {
            e.doc
                .body
                .iter()
                .filter_map(|b| b.as_para())
                .filter(|p| p.props.style.as_deref() == Some("ListEntry"))
                .map(|p| p.plain_text())
                .collect::<Vec<_>>()
                .join("\n")
        };
        let positions = authors.map(|a| list.find(a).unwrap_or_else(|| panic!("{a} missing in {list}")));
        assert!(positions[2] < positions[1] && positions[1] < positions[0], "{list}");
    }
}
