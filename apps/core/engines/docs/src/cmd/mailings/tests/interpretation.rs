use super::*;

fn add_rule(file: &mut Session, args: Value) {
    merge(file, "mailings.rules", args);
}

#[test]
fn field_recognition_uses_an_entire_instruction_word_and_the_tested_operand() {
    for (code, name) in [
        (" mergefield City ", Some("City")),
        (r#"MeRgEfIeLd "Given Name""#, Some("Given Name")),
        (r#"MERGEFIELD"Town""#, Some("Town")),
        ("MERGEFIELDX Person", None),
    ] {
        assert_eq!(mergefield_name(code).as_deref(), name);
    }
    assert_eq!(placeholder("mergefield Town").as_deref(), Some("«Town»"));
    let external = r#"IF { PAGE } = "mergefield" "yes" "no""#;
    assert_eq!(placeholder(external), None);
    assert_eq!(placeholder(r#"IF { PAGE } = { MERGEFIELD Town } "yes" "no""#), None);
    assert_eq!(placeholder(r#"if { mergefield Town } = "mergefield" "yes" "no""#).as_deref(), Some(""));
    let mut file = launch();
    rows(&mut file, json!({"rows":[{"Name":"Mina"},{"Name":"Lea"}]}));
    dir(&mut file);
    instr(&mut file, "mergefield Name");
    merge(&mut file, "insert.field", json!({"instr":external,"result":" kept"}));
    instr(&mut file, r#"if { mergefield Name } = "Lea" " (chosen)" """#);
    simple(&mut file, "mailings.finish");
    assert_eq!(text(&file), "Mina kept\nLea kept (chosen)");
}

#[test]
fn error_report_deduplicates_missing_rule_fields_and_ignores_string_literals() {
    let mut file = launch();
    rows(&mut file, json!({"csv":"Given Name\nMina"}));
    for (rule, key) in [("IF", "Town"), ("SKIPIF", "Exclude"), ("NEXTIF", "Group"), ("IF", "Town"), ("IF", "Given_Name")] {
        add_rule(&mut file, json!({"rule":rule,"field":key,"value":"Y"}));
    }
    instr(&mut file, r#"IF { PAGE } = "1" "MERGEFIELD" "other""#);
    let check = simple(&mut file, "mailings.checkErrors");
    assert_eq!(check["ok"], false);
    assert_eq!(check["unknownFields"], json!(["Town", "Exclude", "Group"]));
}

#[test]
fn capitalization_switches_are_applied_during_preview_and_finish() {
    let mut file = launch();
    rows(&mut file, json!({"rows":[{"City":"new cairo","Person":"MAI ward"}]}));
    instr(&mut file, r"MERGEFIELD City \* Upper \* MERGEFORMAT");
    put(&mut file, " | ");
    instr(&mut file, r#"MERGEFIELD "Person" \* Lower"#);
    view(&mut file, true);
    assert_eq!(text(&file), "NEW CAIRO | mai ward");
    simple(&mut file, "mailings.finish");
    assert_eq!(text(&file), "NEW CAIRO | mai ward");
}

#[test]
fn numeric_pictures_keep_literals_and_honor_switch_order() {
    let formatting = [
        ("Precise", r"\#.###", "8.764"),
        ("Price", r#"\# "0.00""#, "8.76"),
        ("Price", "", "8.764"),
        ("Price", r#"\# "0.00 'fee'" \* Upper"#, "8.76 FEE"),
        ("Price", r"\#0.00\*Upper", "8.76"),
        ("Price", r"\*Upper\#0.00", "8.76"),
        ("Price", r"\* MERGEFORMAT\#0.00", "8.76"),
        ("Price", r"\# 0.00'fee'\*Upper", "8.76FEE"),
        ("Price", r"\#0.00'fee'\*Upper\*Lower", "8.76fee"),
        ("Price", r"\#0.00'\*tip'\*Upper", r"8.76\*TIP"),
        ("Price", r"\#0.00\\*tip\*Upper", r"8.76\\*TIP"),
        ("Price", r#"\#"0.00'\\*Upper'""#, r"8.76\*Upper"),
        ("Price", r"\#0.00fee\\*Upper", r"8.76fee\\*Upper"),
        ("Price", r"\#0.00fee\\*Upper \* Lower", r"8.76fee\\*upper"),
        ("Price", r"\#0.00fee\\\*Upper", r"8.76FEE\\"),
        ("Price", r"\#0.00'fee\*Upper\*tip'", r"8.76fee\*Upper\*tip"),
        ("Price", r"\# 0.00'Fee\*Upper\*Tip'\*Lower", r"8.76fee\*upper\*tip"),
        ("Price", r"\* Lower \#0.00'Fee\*Upper\*Tip'", r"8.76fee\*upper\*tip"),
        ("Price", r"\#0.00'Fee\*Lower\*Tip' \*Upper", r"8.76FEE\*LOWER\*TIP"),
        ("Label", r"\#0.00'fee\*Upper\*tip'", "Lot-3"),
        ("D'Ávila", r"\* Upper \#0.00'Fee\*Lower\*Tip'", "MIXED"),
        ("Price", r"\# \* MERGEFORMAT", "8.764"),
        ("Price", r#"\* "literal \# 0.00""#, "8.764"),
        ("Label", r#"\# "0.00""#, "Lot-3"),
        ("Empty", r#"\# "0.00""#, ""),
        ("Group", r#"\# "$#,##0.00""#, "$2,345.60"),
        ("Currency", r"\#0.00", "2345.60"),
        ("Percent", r"\#0.00", "18%"),
    ];
    let mut file = launch();
    rows(
        &mut file,
        json!({"rows":[{"Price":"8.764","Precise":"8.76428","Label":"Lot-3","D'Ávila":"Mixed","Empty":"","Group":"2,345.6","Currency":"$2345.6","Percent":"18%"}]}),
    );
    for (key, switches, _) in formatting {
        instr(&mut file, &format!("MERGEFIELD {key} {switches}"));
        put(&mut file, "|");
    }
    let assert_output = |output: &str| {
        assert_eq!(output.split_terminator('|').collect::<Vec<_>>(), formatting.map(|(_, _, expected)| expected));
    };
    view(&mut file, true);
    assert_output(&text(&file));
    simple(&mut file, "mailings.finish");
    assert_output(&text(&file));
}

#[test]
fn header_matching_resolves_spaces_but_prefers_an_exact_blank_value() {
    let mut file = launch();
    rows(&mut file, json!({"csv":"Given Name,sur_name\nLea,Ward"}));
    instr(&mut file, "MERGEFIELD given_name");
    put(&mut file, " ");
    field(&mut file, "Sur Name");
    add_rule(&mut file, json!({"rule":"IF","field":"given_name","value":"Lea","then":" (chosen)","else":""}));
    view(&mut file, true);
    assert_eq!(text(&file), "Lea Ward (chosen)");
    assert_eq!(simple(&mut file, "mailings.checkErrors")["unknownFields"], json!([]));
    simple(&mut file, "mailings.finish");
    assert_eq!(text(&file), "Lea Ward (chosen)");
    let mut exact = launch();
    rows(&mut exact, json!({"csv":"Given Name,given_name\nBackup,Mina\nBackup,"}));
    field(&mut exact, "Given_Name");
    view(&mut exact, true);
    assert_eq!(text(&exact), "Mina");
    simple(&mut exact, "mailings.next");
    assert_eq!(text(&exact), "");
    for (labels, values) in [("Work Street_2,Work_Street 2", "Oak,Elm"), ("Work_Street 2,Work Street_2", "Elm,Oak")] {
        let mut ambiguous = launch();
        rows(&mut ambiguous, json!({"csv":format!("{labels}\n{values}")}));
        instr(&mut ambiguous, "MERGEFIELD Work_Street_2");
        let check = simple(&mut ambiguous, "mailings.checkErrors");
        assert_eq!(check["ok"], false);
        assert_eq!(check["unknownFields"], json!(["Work_Street_2"]));
        view(&mut ambiguous, true);
        assert_eq!(text(&ambiguous), "");
        simple(&mut ambiguous, "mailings.finish");
        assert_eq!(text(&ambiguous), "");
    }
}

#[test]
fn condition_operands_use_field_formatting_and_accept_unquoted_numbers() {
    let mut amounts = launch();
    rows(&mut amounts, json!({"rows":[{"Price":"8.764","Total":"2345.6","Town":"brno"},{"Price":"3.4","Total":"5","Town":"riga"}]}));
    instr(&mut amounts, r#"IF { MERGEFIELD Price \# "0.00" } = "8.76" "rounded" "raw""#);
    instr(&mut amounts, r#"IF { MERGEFIELD Total \# "$#,##0.00" } > "999" " larger" " smaller""#);
    instr(&mut amounts, r#"IF { MERGEFIELD Town \* Upper } = "BRNO" " match" " other""#);
    view(&mut amounts, true);
    assert_eq!(text(&amounts), "rounded larger match");
    simple(&mut amounts, "mailings.next");
    assert_eq!(text(&amounts), "raw smaller other");

    let mut threshold = launch();
    dir(&mut threshold);
    rows(&mut threshold, json!({"csv":"Count\n6\n7\n14"}));
    instr(&mut threshold, r#"IF { MERGEFIELD Count } >=7 "Ready" "Waiting""#);
    simple(&mut threshold, "mailings.first");
    assert_eq!(text(&threshold), "Waiting");
    simple(&mut threshold, "mailings.next");
    assert_eq!(text(&threshold), "Ready");
    merge(&mut threshold, "insert.field", json!({"instr":"SKIPIF { MERGEFIELD Count } = 14"}));
    simple(&mut threshold, "mailings.finish");
    assert_eq!(text(&threshold), "Waiting\nReady");
}

#[test]
fn command_rules_preserve_quotes_and_escape_characters_through_navigation_and_merge() {
    let contacts = json!([{"Say \"go\"":"X\\Y","Name":"D\"E"},{"Say \"go\"":"stop","Name":"Lee"}]);
    let mut file = launch();
    rows(&mut file, json!({"rows":contacts}));
    dir(&mut file);
    add_rule(&mut file, json!({"rule":"IF","field":"Say \"go\"","value":"X\\Y","then":"Hi \"friend\"","else":"D:\\media\\"}));
    view(&mut file, true);
    assert_eq!(text(&file), "Hi \"friend\"");
    simple(&mut file, "mailings.next");
    assert_eq!(text(&file), "D:\\media\\");
    simple(&mut file, "mailings.previous");
    assert_eq!(text(&file), "Hi \"friend\"");
    simple(&mut file, "mailings.finish");
    assert_eq!(text(&file), "Hi \"friend\"\nD:\\media\\");

    let mut discard = launch();
    rows(&mut discard, json!({"rows":contacts}));
    dir(&mut discard);
    add_rule(&mut discard, json!({"rule":"SKIPIF","field":"Name","value":"D\"E"}));
    field(&mut discard, "Name");
    simple(&mut discard, "mailings.finish");
    assert_eq!(text(&discard), "Lee");
}

#[test]
fn skipif_excludes_matching_records_and_flattened_rules_remain_inert() {
    for (directive, expected) in [
        (Some("SKIPIF { MERGEFIELD Count } = 3"), "Bo"),
        (Some("SKIPIF { MERGEFIELD Count } = 7"), "Mai"),
        (Some("SKIPIF { MERGEFIELD Count } = 5"), "Mai\nBo"),
        (Some("SKIPIF { MERGEFIELD Count } > 0"), ""),
        (Some("SKIPIF 3 = 3"), "Mai\nBo"),
        (Some("NEXTIF 3 = 3"), "Mai\nBo"),
        (None, "Mai\nBo"),
    ] {
        let mut file = launch();
        rows(&mut file, json!({"csv":"Name,Count\nMai,3\nBo,7"}));
        dir(&mut file);
        if let Some(code) = directive {
            merge(&mut file, "insert.field", json!({"instr":code}));
        }
        field(&mut file, "Name");
        simple(&mut file, "mailings.finish");
        assert_eq!(text(&file), expected, "{directive:?}");
    }
}

#[test]
fn next_changes_following_field_values_and_leaves_a_blank_at_the_end() {
    let mut file = launch();
    dir(&mut file);
    rows(&mut file, json!({"csv":"Name\nMai\nBo\nLea"}));
    field(&mut file, "Name");
    put(&mut file, " & ");
    add_rule(&mut file, json!({"rule":"NEXT"}));
    field(&mut file, "Name");
    view(&mut file, true);
    assert_eq!(text(&file), "Mai & Bo");
    simple(&mut file, "mailings.finish");
    assert_eq!(text(&file), "Mai & Bo\nLea & ");
}

#[test]
fn malformed_rules_leave_selection_unchanged() {
    let mut file = Session::new(Document::from_text("Please retain this"));
    merge(&mut file, "select.text", json!({"text":"retain"}));
    let selection = file.sel.clone();
    for rule in [json!("NEX"), json!(""), json!(3), Value::Null] {
        assert!(matches!(file.run("mailings.rules", &json!({"rule":rule})), Err(CmdError::Params(_))));
        assert_eq!(text(&file), "Please retain this");
        assert_eq!(file.sel, selection);
    }
    for config in [json!({}), json!({"rule":"next"})] {
        add_rule(&mut file, config);
    }
    assert_eq!(file.doc.para_at(&file.sel.drag.end).unwrap().objects.len(), 2);
}
