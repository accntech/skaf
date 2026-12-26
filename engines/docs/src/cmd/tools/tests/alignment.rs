//! Alignment should always consume the complete input, even if only the
//! first window fits the remaining work budget.
use super::*;
use skaf_docs_model::{Path, Revision, StoryRef};
fn replay<T: Eq + std::fmt::Debug>(a: &[T], b: &[T], funds: &mut u64) -> Vec<Op> {
    let script = lcs_ops(a, b, funds);
    let mut i = 0;
    let mut j = 0;
    for step in &script {
        if *step == Op::Same {
            assert_eq!(a[i], b[j], "{i} {j}");
        }
        i += usize::from(*step != Op::Ins);
        j += usize::from(*step != Op::Del);
    }
    assert_eq!((i, j), (a.len(), b.len()));
    script
}
fn count(ops: &[Op], kind: Op) -> usize {
    ops.iter().filter(|&&item| item == kind).count()
}
#[test]
fn alignment_budgets_are_reserved_one_rectangular_window_at_a_time() {
    for (start, rest) in [(6, 0), (5, 5), (0, 0)] {
        let mut budget = start;
        let ops = replay(b"@abc!", b"@xy!", &mut budget);
        assert_eq!(budget, rest);
        assert_eq!(ops, [Op::Same, Op::Del, Op::Del, Op::Del, Op::Ins, Op::Ins, Op::Same]);
    }
    let mut cell = 1;
    assert_eq!(replay(b"1234", b"12x4", &mut cell), [Op::Same, Op::Same, Op::Del, Op::Ins, Op::Same]);
    assert_eq!(cell, 0);
    let input = (0..4500).collect::<Vec<_>>();
    let mut change = input.clone();
    for i in [0, 4000, 4499] {
        change[i] += 10_000;
    }
    for (balance, left, edits) in [(16_000_000, 0, 501), (16_249_999, 249_999, 501), (16_250_000, 0, 3)] {
        let mut budget = balance;
        let ops = replay(&input, &change, &mut budget);
        assert_eq!(budget, left);
        for action in [Op::Del, Op::Ins] {
            assert_eq!(count(&ops, action), edits);
        }
        if edits > 3 {
            assert!(ops.ends_with(&[vec![Op::Del; 500], vec![Op::Ins; 500]].concat()));
        }
    }
}
#[test]
fn sparse_dense_and_unbalanced_windows() {
    let mut budget = u64::MAX;
    for n in [0, 1, 3999, 4000, 4001, 8000] {
        let left: Vec<_> = (0..n).collect();
        assert_eq!(replay(&left, &left, &mut budget), vec![Op::Same; n]);
        assert_eq!(replay(&left, &[], &mut budget), vec![Op::Del; n]);
        assert_eq!(replay(&[], &left, &mut budget), vec![Op::Ins; n]);
    }
    assert_eq!(budget, u64::MAX);
    let a = (0..9000).collect::<Vec<_>>();
    for (locations, charge) in [(vec![0, 4000, 8000, 8999], 33_000_000), (vec![0, 800, 8220, 8999], u64::MAX)] {
        let mut b = a.clone();
        for &i in &locations {
            b[i] += 9000;
        }
        let mut left = charge;
        let script = replay(&a, &b, &mut left);
        if charge != u64::MAX {
            assert_eq!(left, 0);
        }
        let mut used = 0;
        let mut offsets = vec![];
        for step in &script {
            if *step == Op::Del {
                offsets.push(used);
            }
            used += usize::from(*step != Op::Ins);
        }
        assert_eq!(offsets, locations);
        assert_eq!(count(&script, Op::Ins), locations.len());
    }
    let disjoint = (10_000..19_000).collect::<Vec<_>>();
    let no_matches = replay(&a, &disjoint, &mut 36_000_000);
    assert_eq!(count(&no_matches, Op::Same), 0);
    for (x, y) in [(4005, 4005), (4008, 4005), (4005, 4008), (4001, 4000), (4000, 4001), (8000, 8000)] {
        let mut new = a[..y].to_vec();
        new[0] = 90_000;
        let ops = replay(&a[..x], &new, &mut budget);
        assert_eq!(count(&ops, Op::Same), x.min(y) - 1);
    }
}
#[test]
fn isolated_matches_and_adjacent_runs_are_distinct() {
    let raw = replay(b"01.09", b"19.10", &mut 64);
    assert!(raw.contains(&Op::Same));
    assert_eq!(collapse_noise_matches(&raw), [vec![Op::Del; 5], vec![Op::Ins; 5]].concat());
    let single = replay(b"lake", b"late", &mut 1);
    assert_eq!(collapse_noise_matches(&single), single);
}
fn compare(a: &str, b: &str, mut options: Value) -> (Session, Value) {
    options["text"] = json!(b);
    let mut app = Session::new(Document::from_text(a));
    let summary = app.run("review.compare", &options).unwrap();
    (app, summary)
}
fn first(session: &Session) -> &Paragraph {
    session.doc.body[0].as_para().unwrap()
}
fn revisions(p: &Paragraph) -> [String; 3] {
    let mut ranges = [String::new(), String::new(), String::new()];
    for (r, c) in p.run_ranges() {
        let slot = if c.del.is_some() {
            0
        } else if c.ins.is_some() {
            1
        } else {
            2
        };
        ranges[slot].push_str(&p.text[r]);
    }
    ranges
}
fn fallback_count(report: &Value, n: usize) {
    assert_eq!(report["characterFallback"], n);
    assert_eq!(report["notHonoured"].as_array().unwrap().contains(&json!("level")), n != 0);
}
#[test]
fn explicit_and_implicit_word_limits_and_mixed_length_pairs() {
    let prefix = "ab ".repeat(660);
    for len in [1999usize, 2000, 2001, 2150] {
        let stem = "x".repeat(len - prefix.len() - 1);
        let a = format!("{prefix}{stem}A");
        let b = format!("{prefix}{stem}B");
        for level in [None, Some("word"), Some("character")] {
            let (app, summary) = compare(&a, &b, json!({"level":level}));
            let by_char = level == Some("character");
            fallback_count(&summary, usize::from(by_char && len > 2000));
            let expected = if by_char && len <= 2000 { "" } else { &stem };
            let [old, new, _] = revisions(first(&app));
            assert_eq!([old, new], [format!("{expected}A"), format!("{expected}B")]);
        }
    }
    let long = "long ".repeat(450);
    let a = format!("{long}old");
    let b = format!("{long}new");
    for (before, after, n) in [
        (a.clone(), "short".into(), 1),
        ("short".into(), b.clone(), 1),
        (format!("{a}\nshort"), format!("{b}\nbrief"), 1),
        (format!("{a}\nshort\n{a}."), format!("{b}\nbrief\n{b}."), 2),
    ] {
        let (_, result) = compare(&before, &after, json!({"level":"character"}));
        fallback_count(&result, n);
    }
}
#[test]
fn case_space_and_character_options() {
    let a = "North shore\nblue  sea";
    let b = "north shore\nblue sea";
    let (app, result) = compare(a, b, json!({"author":"Editor"}));
    assert_eq!(result["changes"], 2);
    assert!(app.doc.revisions.iter().any(|r| r.author == "Editor"));
    let (app, result) = compare(a, b, json!({"caseChanges":false,"whiteSpace":false}));
    assert_eq!(result["changes"], 0);
    assert_eq!(app.doc.plain_text(StoryRef::Body), b);
    for (old, new, removed, added) in [
        ("flavour", "flavor", "u", ""),
        ("Signed 01.09.2030 here", "Signed 19.10.2030 here", "01.09", "19.10"),
        ("She jumps high", "She jumped high", "s", "ed"),
    ] {
        let (app, result) = compare(old, new, json!({"level":"character"}));
        fallback_count(&result, 0);
        let p = first(&app);
        let [minus, plus, _] = revisions(p);
        assert_eq!(minus, removed);
        assert_eq!(plus, added);
        assert_eq!(p.run_ranges().filter(|(_, ch)| ch.del.is_some()).count(), 1);
        assert_eq!(p.run_ranges().filter(|(_, ch)| ch.ins.is_some()).count(), usize::from(!added.is_empty()));
    }
    let (app, _) = compare("She jumps high", "She jumped high", json!({}));
    assert_eq!(revisions(first(&app)), ["jumps ", "jumped ", "She high"]);
}
#[test]
fn asian_script_density_controls_the_default_level() {
    let before = "火车周三中午到达。";
    let after = "火车周四中午到达。";
    for word in [false, true] {
        let (app, result) = compare(before, after, if word { json!({"level":"word"}) } else { json!({}) });
        fallback_count(&result, 0);
        let changed = revisions(first(&app));
        assert_eq!(changed, if word { [before, after, ""] } else { ["三", "四", "火车周中午到达。"] });
    }
    let (app, _) = compare("Please ask 李华 about this task： today.", "Please ask 李华 about this task：s today.", json!({}));
    let [removed, inserted, kept] = revisions(first(&app));
    assert!(removed.contains("task：") && inserted.contains("task：s"));
    assert!(kept.contains("李华") && kept.contains("today.") && !kept.contains("task"));
}
#[test]
fn many_paragraphs_share_one_budget_and_preserve_the_accepted_text() {
    let make = |edit: bool| {
        (0..12)
            .map(|row| {
                (0..3000)
                    .map(|i| {
                        let letter = if edit && (i % 10 == 0 || i == 2999) { 'b' } else { 'a' };
                        format!("{letter}{row}:{i}")
                    })
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    let after = make(true);
    let (mut app, summary) = compare(&make(false), &after, json!({}));
    assert_eq!(summary["changes"], 12);
    let partial = app.doc.body.iter().map(|b| !revisions(b.as_para().unwrap())[2].is_empty()).collect::<Vec<_>>();
    assert!(partial[0] && !*partial.last().unwrap());
    assert!(partial.iter().filter(|x| **x).count() <= 6);
    app.run("review.acceptAll", &json!({})).unwrap();
    assert_eq!(app.doc.plain_text(StoryRef::Body), after);
}
#[test]
fn moving_a_paragraph_across_windows_preserves_unrelated_text() {
    let old = (0..4600).map(|n| format!("Page {n} contains a constant marker.")).collect::<Vec<_>>();
    let mut changed = old.clone();
    for k in [0, 4599] {
        changed[k] = changed[k].replace("constant", "different");
    }
    changed.insert(4400, old[100].clone());
    changed.remove(100);
    let after = changed.join("\n");
    let (mut app, report) = compare(&old.join("\n"), &after, json!({}));
    assert_eq!(report["changes"], 4);
    let mutations = app
        .doc
        .body
        .iter()
        .enumerate()
        .filter_map(|(i, b)| {
            let p = b.as_para().unwrap();
            p.runs.iter().any(|run| run.props.ins.is_some() || run.props.del.is_some()).then_some(i)
        })
        .collect::<Vec<_>>();
    assert_eq!(mutations, [0, 100, 4400, 4600]);
    assert!(app.doc.body[100].as_para().unwrap().mark.del.is_some());
    assert!(app.doc.body[4400].as_para().unwrap().mark.ins.is_some());
    app.run("review.acceptAll", &json!({})).unwrap();
    assert_eq!(app.doc.plain_text(StoryRef::Body), after);
}

fn formatted(original: Document, other: &Document) -> Session {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("format.docx");
    crate::io::save_path(&file, other).unwrap();
    let mut app = Session::new(original);
    app.run("review.compare", &json!({"path":file,"caseChanges":false,"whiteSpace":false})).unwrap();
    app
}
fn row(doc: &mut Document) -> &mut Paragraph {
    doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap()
}
#[test]
fn matched_formatting_survives_case_expansion_and_word_final_sigma() {
    for (from, to) in [("i\u{307}", "İ"), ("ΟΣ\t\t", "ος\t")] {
        let mut old = Document::from_text(&format!("{from}x retained old"));
        let mut new = Document::from_text(&format!("{to}x retained new"));
        old.revisions.push(Revision::new(RevisionKind::Insert, "Before", ""));
        for (d, head, prior) in [(&mut old, from, true), (&mut new, to, false)] {
            let p = row(d);
            let end = head.trim_end().len();
            let _ = p.format(0, end, &|c| {
                c.bold = Some(true);
                c.ins = prior.then_some(0);
            });
            if end < head.len() && prior {
                let _ = p.format(end, head.len(), &|c| c.ins = Some(0));
            }
            let _ = p.format(head.len(), head.len() + 2, &|c| {
                c.italic = Some(true);
                c.ins = prior.then_some(0);
            });
        }
        let app = formatted(old, &new);
        let line = first(&app);
        for (part, bold, italics) in [(to.trim_end(), Some(true), None), ("x ", None, Some(true))] {
            let (_, style) = line.run_ranges().find(|(range, _)| &line.text[range.clone()] == part).unwrap();
            assert_eq!((style.bold, style.italic, style.fmt_change.as_ref()), (bold, italics, None));
        }
        assert!(line.run_ranges().any(|(r, c)| line.text[r].contains("retained") && c.ins.is_none()));
    }
}
#[test]
fn separately_formatted_tabs_keep_their_own_style_when_whitespace_is_ignored() {
    let mut old = Document::from_text("\tcat old");
    let mut new = Document::from_text("\t\tcat new");
    for (d, n) in [(&mut old, 1), (&mut new, 2)] {
        let _ = row(d).format(0, n, &|c| c.bold = Some(true));
        let _ = row(d).format(n, n + 7, &|c| c.italic = Some(true));
    }
    let app = formatted(old, &new);
    let c = first(&app).props_at(0);
    assert_eq!((c.bold, c.fmt_change.as_ref()), (Some(true), None));
    let mut old = Document::from_text("tea\t old");
    let mut new = Document::from_text("TEA\t new");
    for d in [&mut old, &mut new] {
        let _ = row(d).format(0, 4, &|c| c.bold = Some(true));
        let _ = row(d).format(4, 5, &|c| c.italic = Some(true));
    }
    let _ = row(&mut new).format(3, 4, &|c| c.underline = Some(skaf_docs_model::props::Underline::Single));
    let mut app = formatted(old, &new);
    app.run("review.rejectAll", &json!({})).unwrap();
    let p = first(&app);
    let style = p.props_at(p.text.find('\t').unwrap());
    assert_eq!((style.bold, style.italic, style.underline), (Some(true), None, None));
}
#[test]
fn borrowed_words_and_mixed_field_content_preserve_run_styles() {
    let mut paragraph = Paragraph::with_text("west north south", Default::default());
    let _ = paragraph.format(5, 7, &|c| c.bold = Some(true));
    let (count, borrowed, uniform, footprint) = token_borrowing_stats(&paragraph, false);
    assert_eq!((count, borrowed, uniform), (3, 3, 2));
    assert!(footprint < std::mem::size_of::<CharProps>());
    let mut doc = Document::from_text("catfish left");
    row(&mut doc)
        .insert_object(
            3,
            InlineObject::Field { result: "X".into(), instr: "DATE".into(), form: String::new(), locked: false, dirty: false, code: false },
            &CharProps { bold: Some(true), ..Default::default() },
        )
        .unwrap();
    let mut app = Session::new(doc);
    app.run("review.compare", &json!({"text":"different left"})).unwrap();
    let p = first(&app);
    assert!(p.run_ranges().any(|(r, c)| c.bold == Some(true) && c.del.is_some() && p.text[r].contains('X')));
    assert!(revisions(p)[1].contains("different"));
}
#[test]
fn equal_words_can_have_an_independent_format_revision() {
    let first = Document::from_text("No wording change");
    let mut next = first.clone();
    let _ = row(&mut next).format(0, 2, &|c| c.bold = Some(true));
    let app = formatted(first, &next);
    assert!(app.doc.revisions.iter().any(|r| r.kind == RevisionKind::Format));
    assert!(app.doc.body[0].as_para().unwrap().runs.iter().any(|r| r.props.fmt_change.is_some()));
}
