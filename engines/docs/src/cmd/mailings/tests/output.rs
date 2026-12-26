use super::*;
use crate::cmd::mailings::filter::compare_cells;

#[test]
fn letter_merge_rebuilds_header_and_footer_stories_for_each_recipient() {
    let mut file = launch();
    rows(&mut file, json!({"csv":"Name\nMina\nBo"}));
    let mut story_ids = Vec::new();
    for (command, close, prefix) in [("insert.header", "insert.closeHeader", "For "), ("insert.footer", "insert.closeHeader", "Copy to ")] {
        let id = merge(&mut file, command, json!({"text":prefix}))["story"].as_u64().unwrap() as u32;
        simple(&mut file, "caret.docEnd");
        field(&mut file, "Name");
        simple(&mut file, close);
        story_ids.push((id, prefix));
    }
    put(&mut file, "Hello ");
    field(&mut file, "Name");
    let story = |file: &Session, id| file.doc.plain_text(StoryRef::part(id));
    for enabled in [true, false] {
        view(&mut file, enabled);
        for &(id, prefix) in &story_ids {
            assert_eq!(story(&file, id), format!("{prefix}{}", if enabled { "Mina" } else { "«Name»" }));
        }
    }
    simple(&mut file, "mailings.finish");
    assert_eq!(text(&file), "Hello Mina\nHello Bo");
    let sections = file.doc.sections();
    assert_eq!(sections.len(), 2);
    for ((_, section), name) in sections.into_iter().zip(["Mina", "Bo"]) {
        assert_eq!(story(&file, section.headers.default.unwrap()), format!("For {name}"));
        assert_eq!(story(&file, section.footers.default.unwrap()), format!("Copy to {name}"));
    }
    for (id, _) in story_ids {
        assert!(!file.doc.parts.contains_key(&id));
    }
}

fn first_label_table(file: &Session) -> &skaf_docs_model::Table {
    match &*file.doc.body[0] {
        Block::Grid(table) => table,
        other => panic!("label sheet starts with {other:?}"),
    }
}

#[test]
fn envelopes_and_label_products_keep_geometry_and_bound_output_size() {
    let mut file = launch();
    let too_long = "x".repeat(2_001);
    for (command, params) in [
        ("mailings.envelopes", json!({"delivery":too_long})),
        ("mailings.envelopes", json!({"return":too_long})),
        ("mailings.labels", json!({"text":too_long})),
    ] {
        assert!(matches!(file.run(command, &params), Err(CmdError::Params(_))));
    }
    merge(&mut file, "mailings.envelopes", json!({"delivery":"Bo\nMain Street"}));
    assert!(file.doc.last_section.page_w > file.doc.last_section.page_h);
    merge(&mut file, "mailings.labels", json!({"text":"Delivery"}));
    assert_eq!(text(&file).matches("Delivery").count(), 30);

    let mut letter = Session::new(Document::from_text("Hello Bo,"));
    let dims = merge(&mut letter, "mailings.envelopes", json!({"size":"C5","add":true,"return":"Ward","delivery":"Bo\nMain Street"}));
    assert_eq!(dims["width"].as_f64().unwrap().round(), 649.0);
    assert_eq!(dims["height"].as_f64().unwrap().round(), 459.0);
    let sections = letter.doc.sections();
    assert_eq!(sections.len(), 2);
    assert!(sections[0].1.landscape && (sections[0].1.page_w - 649.1).abs() < 0.1);
    let combined = text(&letter);
    assert!(combined.starts_with("Ward") && combined.contains("Main Street") && combined.trim_end().ends_with("Hello Bo,"));
    assert!(letter.run("mailings.envelopes", &json!({"size":"Unknown"})).is_err());

    let report = merge(&mut file, "mailings.labels", json!({"product":"a4-2x7","text":"Mai"}));
    assert_eq!(report["labels"], 14);
    assert!((file.doc.last_section.page_w - 595.3).abs() < 0.1);
    let table = first_label_table(&file);
    assert_eq!((table.rows.len(), table.grid.len()), (7, 3));
    assert_eq!(text(&file).matches("Mai").count(), 14);
    let report = merge(&mut file, "mailings.labels", json!({"product":"letter-3x10","text":"Bo","single":{"row":2,"col":3}}));
    assert_eq!(report["filled"], 1);
    let slot = &first_label_table(&file).rows[1].cells[4].blocks[0];
    assert!(matches!(&**slot,Block::Text(para) if para.text=="Bo"));
    assert!(file.run("mailings.labels", &json!({"product":"Unknown"})).is_err());

    merge(&mut file, "mailings.labels", json!({"text":"x".repeat(2_000),"rows":40,"cols":10}));
    assert_eq!(text(&file).chars().filter(|&c| c == 'x').count(), 400 * 2_000);
}

#[test]
fn every_label_product_continues_onto_sheets_with_matching_geometry() {
    for product in LABEL_PRODUCTS {
        let slots = product.vertical.count * product.horizontal.count;
        for count in [1, slots, slots + 1, slots * 2, slots * 2 + 5] {
            let mut file = Session::new(Document::from_text("Keep source"));
            let names = (0..count).map(|index| format!("Guest-{index:03}")).collect::<Vec<_>>();
            let contacts = names.iter().map(|name| json!({"FirstName":name,"Address":"2 Cedar Lane"})).collect::<Vec<_>>();
            rows(&mut file, json!({"rows":contacts}));
            let result = merge(&mut file, "mailings.labels", json!({"product":product.id,"fromRecipients":true}));
            let sheets = count.div_ceil(slots);
            assert_eq!(result["filled"], count, "{}", product.id);
            assert_eq!(result["labels"], sheets * slots);
            assert_eq!(file.doc.sections().len(), sheets);
            let tables = file
                .doc
                .body
                .iter()
                .filter_map(|block| match &**block {
                    Block::Grid(table) => Some(table),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(tables.len(), sheets);
            for table in &tables {
                assert_eq!(table.rows.len(), product.vertical.count);
            }
            assert!(tables.windows(2).all(|pair| pair[0].grid == pair[1].grid && pair[0].props == pair[1].props));
            let printed = tables
                .into_iter()
                .flat_map(|table| &table.rows)
                .flat_map(|row| &row.cells)
                .flat_map(|cell| &cell.blocks)
                .filter_map(|block| match &**block {
                    Block::Text(para) if !para.text.is_empty() => Some(para.text.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(printed, names.iter().flat_map(|name| [name.as_str(), "2 Cedar Lane"]).collect::<Vec<_>>());
        }
    }
}

#[test]
fn filtered_label_sheets_use_sorted_recipients_and_keep_the_source_undo_history() {
    let mut file = Session::new(Document::from_text("Letter"));
    put(&mut file, " draft");
    let id = file.document_id();
    let saved = file.doc.clone();
    rows(&mut file, json!({"rows":(0..65).map(|index|json!({"FirstName":format!("Guest-{index:03}")})).collect::<Vec<_>>()}));
    merge(
        &mut file,
        "mailings.filterRecipients",
        json!({"rules":[{"field":"FirstName","op":"notEqual","value":"Guest-011"}],"sort":[{"field":"FirstName","descending":true}]}),
    );
    let selection = simple(&mut file, "mailings.editRecipients");
    let output = merge(&mut file, "mailings.labels", json!({"fromRecipients":true}));
    assert_eq!(output["filled"], 64);
    assert_eq!(output["labels"], 90);
    assert_eq!(file.undo_depth(), 0);
    let labels = text(&file);
    let printed = labels.split_whitespace().filter(|word| word.starts_with("Guest-")).collect::<Vec<_>>();
    assert_eq!(printed, (0..65).rev().filter(|&index| index != 11).map(|index| format!("Guest-{index:03}")).collect::<Vec<_>>());
    merge(&mut file, "view.switchWindows", json!({"id":id}));
    assert_eq!(file.doc, saved);
    assert_eq!(file.undo_depth(), 1);
    assert_eq!(simple(&mut file, "mailings.editRecipients"), selection);
}

fn roster() -> Session {
    let mut file = launch();
    rows(
        &mut file,
        json!({"csv":"Name,City,Points,Email\nMai,Reno,36,mai@firm.org\nBo,Turin,41,\nLea,Nice,85,lea@site.net\nChen,Lyon,101,\nRio,Oslo,9,rio@team.org"}),
    );
    file
}

fn active_names(file: &Session) -> Vec<&str> {
    file.merge.rows.iter().map(|row| row[0].as_str()).collect()
}

fn rules(file: &mut Session, clauses: Value) -> Value {
    merge(file, "mailings.filterRecipients", json!({"rules":clauses}))
}

#[test]
fn filters_support_numeric_text_and_blank_comparisons_with_and_or_precedence() {
    let mut file = roster();
    for (field_name, op, value, expected) in [
        ("city", "equal", json!("reno"), vec!["Mai"]),
        ("City", "<>", json!("Reno"), vec!["Bo", "Lea", "Chen", "Rio"]),
        ("Points", "less", json!("36"), vec!["Rio"]),
        ("Points", "greater", json!("41"), vec!["Lea", "Chen"]),
        ("Points", "lessOrEqual", json!(36), vec!["Mai", "Rio"]),
        ("Points", ">=", json!("85"), vec!["Lea", "Chen"]),
        ("Email", "blank", Value::Null, vec!["Bo", "Chen"]),
        ("Email", "isNotBlank", Value::Null, vec!["Mai", "Lea", "Rio"]),
        ("Email", "contains", json!(".ORG"), vec!["Mai", "Rio"]),
        ("Email", "doesNotContain", json!("org"), vec!["Bo", "Lea", "Chen"]),
    ] {
        rules(&mut file, json!([{"field":field_name,"op":op,"value":value}]));
        assert_eq!(active_names(&file), expected, "{op}");
    }
    rules(
        &mut file,
        json!([
            {"field":"City","value":"Reno"},
            {"field":"Email","op":"blank","join":"or"},
            {"field":"Points","op":">","value":50,"join":"and"}
        ]),
    );
    assert_eq!(active_names(&file), ["Mai", "Chen"]);
    let condition = json!({"field":"City","op":"contains","value":"ren","join":"and"});
    let report = rules(&mut file, json!([{"field":"Points","op":"less","value":50},condition]));
    assert_eq!(report["records"], 1);
    assert_eq!(report["of"], 5);
    assert_eq!(report["rules"][1], condition);
    assert_eq!(simple(&mut file, "mailings.filterRecipients")["records"], 5);
    rules(&mut file, json!([{"field":"City","value":"Lyon"}]));
    let saved = simple(&mut file, "mailings.editRecipients");
    for input in [
        json!({"rules":[{"field":"Missing","value":"x"}]}),
        json!({"rules":[{"field":"City","op":"resembles","value":"x"}]}),
        json!({"rules":[{"field":"City","join":"xor"}]}),
        json!({"rules":[{"op":"equal"}]}),
        json!({"rules":"City = Lyon"}),
        json!({"rules":[],"sort":[{"field":"Missing"}]}),
    ] {
        assert!(matches!(file.run("mailings.filterRecipients", &input), Err(CmdError::Params(_))), "{input}");
        assert_eq!(active_names(&file), ["Chen"]);
        assert_eq!(simple(&mut file, "mailings.editRecipients"), saved);
    }
    rows(&mut file, json!({"csv":"Name\nNew\nOther"}));
    assert!(file.merge.filter.is_empty());
    assert_eq!(active_names(&file), ["New", "Other"]);
}

#[test]
fn sorting_is_stable_and_remains_active_during_edits_and_filter_changes() {
    let mut file = roster();
    merge(&mut file, "mailings.sortRecipients", json!({"field":"Points","descending":true}));
    assert_eq!(active_names(&file), ["Chen", "Lea", "Bo", "Mai", "Rio"]);
    merge(&mut file, "mailings.sortRecipients", json!({"sort":[{"field":"Email"},{"field":"Name","descending":true}]}));
    assert_eq!(active_names(&file), ["Chen", "Bo", "Lea", "Mai", "Rio"]);
    merge(&mut file, "mailings.filterRecipients", json!({"rules":[{"field":"Points","op":">","value":20}],"sort":[{"field":"City"}]}));
    assert_eq!(active_names(&file), ["Chen", "Lea", "Mai", "Bo"]);
    let saved = simple(&mut file, "mailings.editRecipients");
    assert!(matches!(file.run("mailings.editRecipients", &json!({"rows":[["Bad","Input"]]})), Err(CmdError::Params(_))));
    assert_eq!(simple(&mut file, "mailings.editRecipients"), saved);
    assert_eq!(active_names(&file), ["Chen", "Lea", "Mai", "Bo"]);
    rules(&mut file, json!([{"field":"Points","op":"<","value":90}]));
    assert_eq!(active_names(&file), ["Lea", "Rio", "Mai", "Bo"]);
    simple(&mut file, "mailings.sortRecipients");
    assert_eq!(active_names(&file), ["Mai", "Bo", "Lea", "Rio"]);
    let list = simple(&mut file, "mailings.editRecipients");
    let mut all = list["rows"].as_array().unwrap().clone();
    assert_eq!((all.len(), list["records"].as_u64()), (5, Some(4)));
    all.push(json!(["Tao", "Pune", "87", ""]));
    merge(&mut file, "mailings.editRecipients", json!({"fields":list["headers"],"rows":all}));
    assert_eq!(active_names(&file), ["Mai", "Bo", "Lea", "Rio", "Tao"]);
    assert_eq!(file.merge.filter.len(), 1);
    merge(&mut file, "mailings.editRecipients", json!({"fields":["Name"],"rows":[["Lee"],["Mina"]]}));
    assert_eq!(active_names(&file), ["Lee", "Mina"]);
    assert!(file.merge.filter.is_empty());
}

#[test]
fn mixed_type_sort_keys_use_numeric_order_keep_ties_and_match_filter_semantics() {
    let mut file = launch();
    rows(&mut file, json!({"csv":"Name,Balance\nMina,0\nLea,-0.00\nBo,-1"}));
    merge(&mut file, "mailings.sortRecipients", json!({"field":"Balance"}));
    assert_eq!(active_names(&file), ["Bo", "Mina", "Lea"]);
    rules(&mut file, json!([{"field":"Balance","value":0}]));
    assert_eq!(active_names(&file), ["Mina", "Lea"]);
    rules(&mut file, json!([{"field":"Balance","op":"<","value":0}]));
    assert_eq!(active_names(&file), ["Bo"]);

    let ordered = |input: &[String], descending| {
        let source = input.iter().cloned().map(|v| vec![v]).collect::<Vec<_>>();
        let sorting = [SortKey::new("Key".into(), descending)];
        select_records(&["Key".into()], &source, &[], &sorting).into_iter().map(|index| input[index].clone()).collect::<Vec<_>>()
    };
    let keys = ["4c", "13", "24", "m", "3"].map(str::to_owned);
    assert_eq!(ordered(&keys, false), ["3", "13", "24", "4c", "m"]);
    assert_eq!(ordered(&keys, true), ["m", "4c", "24", "13", "3"]);
    let ties = ["z", "2", "Z", "2.0", ""].map(str::to_owned);
    assert_eq!(ordered(&ties, false), ["2", "2.0", "", "z", "Z"]);
    let large = (0..400)
        .map(|index| match index % 3 {
            0 => format!("{}", index * 23 % 91),
            1 => format!("key-{}", index % 19),
            _ => format!("{}b", index * 11 % 57),
        })
        .collect::<Vec<_>>();
    assert!(ordered(&large, false).windows(2).all(|pair| compare_cells(&pair[0], &pair[1]).is_le()));
}

#[test]
fn preview_search_and_finish_use_only_the_sorted_active_list() {
    let mut file = roster();
    field(&mut file, "Name");
    dir(&mut file);
    merge(&mut file, "mailings.filterRecipients", json!({"rules":[{"field":"Email","op":"notBlank"}],"sort":[{"field":"Points","descending":true}]}));
    view(&mut file, true);
    assert_eq!(text(&file), "Lea");
    simple(&mut file, "mailings.next");
    assert_eq!(text(&file), "Mai");
    assert_eq!(simple(&mut file, "mailings.next")["of"], 3);
    assert!(file.run("mailings.findRecipient", &json!({"text":"Bo"})).is_err());
    assert_eq!(simple(&mut file, "mailings.finish")["records"], 3);
    assert_eq!(text(&file), "Lea\nMai\nRio");

    let mut excluded = roster();
    rules(&mut excluded, json!([{"field":"City","value":"Unknown"}]));
    assert!(excluded.merge.rows.is_empty());
    assert!(excluded.run("mailings.finish", &json!({})).is_err());
    assert_eq!(simple(&mut excluded, "mailings.editRecipients")["records"], 0);
}
