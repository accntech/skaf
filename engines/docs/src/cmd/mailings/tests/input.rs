use super::*;

fn csv(source: &str) -> Vec<Vec<String>> {
    parse_csv(source, &RECIPIENT_LIMITS).unwrap()
}

#[test]
fn csv_detects_the_separator_over_the_entire_first_record() {
    for separator in [',', ';', '\t'] {
        for newline in ["\r", "\r\n", "\n"] {
            let label = format!("Given,;\t \"first\"{newline}Surname,;\t \"last\"");
            let quoted = label.replace('"', "\"\"");
            for prefix in ["", "\r\r", "\n\r\n", "\r"] {
                let header = format!("{prefix}\"{quoted}\"{separator}Office{separator}{separator}");
                let body = format!("{newline}Mai{separator}Berlin{separator}{separator}\nRio{separator}Nice{separator}{separator}");
                assert_eq!(csv(&(header + &body)), [[label.as_str(), "Office", "", ""], ["Mai", "Berlin", "", ""], ["Rio", "Nice", "", ""]]);
            }
            let source = format!("ID{separator}\"{quoted}\"{separator}Office\n7{separator}Mai{separator}Berlin");
            assert_eq!(csv(&source), [["ID", label.as_str(), "Office"], ["7", "Mai", "Berlin"]]);
        }
    }

    for (source, expected) in [
        ("X,Y;Z\n1,2;3", [["X,Y", "Z"], ["1,2", "3"]]),
        ("X;Y\tZ\n1;2\t3", [["X;Y", "Z"], ["1;2", "3"]]),
        ("Name;Town\rMai;Berlin,,,,", [["Name", "Town"], ["Mai", "Berlin,,,,"]]),
        ("\r\n\r\nName;Town\r\nMai;Berlin", [["Name", "Town"], ["Mai", "Berlin"]]),
        ("\"Name, surname, suffix\";Town\nMai;Berlin", [["Name, surname, suffix", "Town"], ["Mai", "Berlin"]]),
        ("Name,Town\nMai,\"Berlin\nNice", [["Name", "Town"], ["Mai", "Berlin\nNice"]]),
    ] {
        assert_eq!(csv(source), expected, "{source:?}");
    }
    assert_eq!(csv("Name,Town\n\"Mai, J.\",\"Berlin \"\"N\"\"\"\r\n\n"), [["Name", "Town"], ["Mai, J.", "Berlin \"N\""]]);
    assert_eq!(csv("\nName\nMai,Berlin;Nice"), [["Name"], ["Mai,Berlin;Nice"]]);
    assert!(csv("").is_empty());
}

#[test]
fn recipient_csv_preserves_literal_rows_and_strips_an_initial_bom() {
    let mut file = launch();
    for delimiter in [',', ';', '\t'] {
        for newline in ["\r", "\r\n", "\n"] {
            let header = format!("Given{newline}name");
            let input = format!(" \t{newline}\"{header}\"{delimiter}City{newline}Mai{delimiter}Berlin");
            assert_eq!(rows(&mut file, json!({"csv":input})), json!({"fields":[header,"City"],"records":1}));
            assert_eq!(simple(&mut file, "mailings.editRecipients")["rows"], json!([["Mai", "Berlin"]]));
        }
    }
    let literal = " \nName,City\nMai,Berlin";
    rows(&mut file, json!({"csv":literal,"headers":false}));
    assert_eq!(file.merge.rows, [[" ", ""], ["Name", "City"], ["Mai", "Berlin"]]);
    assert_eq!(csv(literal)[0], [" "]);
    rows(&mut file, json!({"csv":"\" \",City\nMai,Berlin"}));
    let current = file.merge.rows.clone();
    assert_eq!(current, [["Mai", "Berlin"]]);
    assert!(file.run("mailings.recipients", &json!({"csv":" \t\r\n \r"})).is_err());
    assert_eq!(file.merge.rows, current);
    rows(&mut file, json!({"csv":"\u{feff}\r\nName,City\r\nMai,Berlin"}));
    field(&mut file, "Name");
    view(&mut file, true);
    assert_eq!(text(&file), "Mai");
    rows(&mut file, json!({"csv":"\u{feff}Mai,Ber\u{feff}lin","headers":false}));
    assert_eq!(file.merge.rows, [["Mai", "Ber\u{feff}lin"]]);
}

#[test]
fn recipient_budgets_account_for_columns_cells_text_and_padding() {
    let caps = CsvLimits::new(3, 6, 10);
    for (source, message) in [("a,b,c,d", "3 columns"), ("a,b\nc,d\ne,f\ng,h", "6 cells"), ("abcdefghijk", "of text")] {
        let error = parse_csv(source, &caps).unwrap_err();
        assert!(error.to_string().contains(message), "{error}");
    }
    assert_eq!(parse_csv("s,t\nu,v", &caps).unwrap(), [["s", "t"], ["u", "v"]]);
    let header = (0..MAX_FIELDS).map(|index| format!("Field {index}")).collect::<Vec<_>>().join(",");
    assert_eq!(csv(&format!("{header}\nvalue"))[0].len(), MAX_FIELDS);
    let wide = format!("{header},extra\nvalue");
    assert!(parse_csv(&wide, &RECIPIENT_LIMITS).unwrap_err().to_string().contains("columns"));
    let padded = format!("{header}\n{}", "value\n".repeat(MAX_CELLS / MAX_FIELDS + 1));
    assert!(parse_csv(&padded, &RECIPIENT_LIMITS).unwrap_err().to_string().contains("cells"));
    let mut file = launch();
    rows(&mut file, json!({"rows":[{"Person":"Mai"}]}));
    assert!(matches!(file.run("mailings.recipients", &json!({"csv":wide})),Err(CmdError::Failed(message)) if message.contains("columns")));
    let long_list = json!({"fields":vec!["column";MAX_FIELDS+1],"rows":[["different"]]});
    assert!(
        matches!(file.run("mailings.editRecipients",&long_list),Err(CmdError::Failed(message)) if message.contains(&format!("{MAX_FIELDS} columns")))
    );
    assert_eq!(file.merge.headers, ["Person"]);
    assert_eq!(file.merge.rows, [["Mai"]]);
}

#[test]
fn explicit_fields_preserve_order_and_convert_missing_values_to_blank_cells() {
    let mut file = launch();
    let summary = rows(&mut file, json!({"fields":["Surname"," City ","Count"],"rows":[["Ward","Berlin",12],["King"],17]}));
    assert_eq!(summary, json!({"fields":["Surname","City","Count"],"records":2}));
    assert_eq!(file.merge.rows, [["Ward", "Berlin", "12"], ["King", "", ""]]);
    merge(&mut file, "mailings.editRecipients", json!({"fields":["Name","City"],"rows":[{"City":"Pune","Name":null},{"Name":"Lea"}]}));
    assert_eq!(file.merge.headers, ["Name", "City"]);
    assert_eq!(file.merge.rows, [["", "Pune"], ["Lea", ""]]);
    assert!(matches!(file.run("mailings.recipients", &json!({"rows":[["invalid"]]})), Err(CmdError::Params(_))));
    assert!(file.ui_requests.is_empty());
}

#[test]
fn merge_kind_validation_and_list_editing_follow_command_state() {
    let mut file = launch();
    for kind in MERGE_KINDS {
        assert_eq!(merge(&mut file, "mailings.start", json!({"kind":kind})), json!({"kind":kind}));
    }
    assert_eq!(merge(&mut file, "mailings.start", json!({"kind":" Directory "})), json!({"kind":"directory"}));
    assert!(matches!(file.run("mailings.start", &json!({"kind":"fax"})), Err(CmdError::Params(_))));
    assert_eq!(file.merge.kind, "directory");
    assert!(matches!(file.run("mailings.editRecipients", &json!({})), Err(CmdError::Disabled(_))));
    rows(&mut file, json!({"csv":"Name\nLea"}));
    assert_eq!(simple(&mut file, "mailings.editRecipients"), json!({"headers":["Name"],"rows":[["Lea"]],"records":1,"rules":[],"sort":[]}));
}

#[test]
fn a_multisheet_ods_workbook_requires_the_user_to_choose_a_sheet() {
    use skaf_docs_archive::{Compression, Writer};
    let xml=br#"<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0">
    <office:body><office:spreadsheet>
    <table:table table:name="Instructions"><table:table-row><table:table-cell office:value-type="string"><text:p>Choose participants</text:p></table:table-cell></table:table-row></table:table>
    <table:table table:name="Participants">
      <table:table-row><table:table-cell office:value-type="string"><text:p>Person</text:p></table:table-cell><table:table-cell/><table:table-cell office:value-type="string"><text:p>Person</text:p></table:table-cell></table:table-row>
      <table:table-row><table:table-cell office:value-type="string"><text:p>Ward</text:p></table:table-cell><table:table-cell office:value-type="string"><text:p>Berlin</text:p></table:table-cell><table:table-cell office:value-type="string"><text:p>R</text:p></table:table-cell></table:table-row>
      <table:table-row><table:table-cell office:value-type="string"><text:p>King</text:p></table:table-cell><table:table-cell office:value-type="string"><text:p>Nice</text:p></table:table-cell><table:table-cell office:value-type="string"><text:p>S</text:p></table:table-cell></table:table-row>
    </table:table></office:spreadsheet></office:body></office:document-content>"#;
    let mut package = Writer::new();
    package.add("mimetype", b"application/vnd.oasis.opendocument.spreadsheet", Compression::Stored).unwrap();
    package.add("content.xml", xml, Compression::Deflated).unwrap();
    let data = encoded(&package.finish().unwrap());
    let mut file = launch();
    assert_eq!(rows(&mut file, json!({"data":data})), json!({"sheets":["Instructions","Participants"],"chooseSheet":true}));
    assert!(file.merge.headers.is_empty());
    assert_eq!(
        rows(&mut file, json!({"data":data,"sheet":"participants"})),
        json!({"fields":["Person","Column 2","Person 2"],"records":2,"sheet":"Participants"})
    );
    assert_eq!(file.merge.rows, [["Ward", "Berlin", "R"], ["King", "Nice", "S"]]);
    let all = rows(&mut file, json!({"data":data,"sheet":2,"headers":false}));
    assert_eq!(all["fields"], json!(["Column 1", "Column 2", "Column 3"]));
    assert_eq!(all["records"], 3);
    assert_eq!(file.merge.rows[0], ["Person", "", "Person"]);
    for request in [json!({"data":data,"sheet":3}), json!({"data":data,"sheet":"missing"}), json!({"data":"%%%"})] {
        assert!(file.run("mailings.recipients", &request).is_err());
    }
    assert!(
        matches!(file.run("mailings.recipients",&json!({"data":data,"sheet":0})),Err(CmdError::Params(message)) if message.contains("positive integer"))
    );
}

#[test]
fn legacy_workbooks_use_content_detection_and_report_mislabeled_exports() {
    let input = [["姓名", "城市"], ["李四", "上海"], ["王五", "北京"]];
    let book = skaf_docs_formats::sheet::xls_fixture(&[("名单", input.map(|row| row.into_iter().map(str::to_owned).collect()).into())]).unwrap();
    let mut file = launch();
    let mut request = json!({"path":"records.XLS","data":encoded(&book)});
    let expectation = json!({"fields":["姓名","城市"],"records":2,"sheet":"名单"});
    assert_eq!(rows(&mut file, request.clone()), expectation);
    assert_eq!(file.merge.rows, [["李四", "上海"], ["王五", "北京"]]);
    request.as_object_mut().unwrap().remove("path");
    assert_eq!(rows(&mut file, request), expectation);
    let source = |bytes: &[u8]| json!({"path":"export.xls","data":encoded(bytes)});
    assert_eq!(rows(&mut file, source(b"Person\tCity\nMai\tRiga\n"))["fields"], json!(["Person", "City"]));
    for (bytes, hint) in [
        (b"<html><p>Export</p></html>".as_slice(), "web page"),
        (br#"<?xml version="1.0"?><Workbook xmlns="urn:schemas-microsoft-com:office:spreadsheet"/>"#.as_slice(), "XML spreadsheet"),
    ] {
        assert!(matches!(file.run("mailings.recipients",&source(bytes)),Err(CmdError::Failed(message)) if message.contains(hint)));
    }
    let broken = [0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1, 0, 1];
    assert!(file.run("mailings.recipients", &source(&broken)).is_err());
    assert!(is_spreadsheet_name("a.XLS") && is_spreadsheet_name("b.ods"));
    assert!(!is_spreadsheet_name("c.csv"));
    assert!(RECIPIENT_EXTENSIONS.contains(&"xls"));
}

#[test]
fn encoded_recipient_lists_preserve_local_names_and_bom_endianness() {
    let mut file = launch();
    for (encoding, source) in [
        (encoding_rs::GBK, "物料编号,收件日期,检验日期,批号,数量\nBN0109,2025/6/12,2025/6/14,6124007,12\nKR45,2025/6/18,2025/6/19,6184008,6"),
        (encoding_rs::BIG5, "姓名,城市\n陳大文,臺北市\n林小明,高雄市"),
        (encoding_rs::SHIFT_JIS, "氏名,住所\n山田太郎,東京都\n鈴木花子,大阪府"),
        (encoding_rs::UTF_8, "Name,City\nZoë,Brno"),
    ] {
        let (bytes, _, errors) = encoding.encode(source);
        assert!(!errors);
        rows(&mut file, json!({"path":"records.csv","data":encoded(&bytes)}));
        let mut expected = source.lines();
        assert_eq!(file.merge.headers.join(","), expected.next().unwrap(), "{}", encoding.name());
        assert_eq!(file.merge.rows.iter().map(|row| row.join(",")).collect::<Vec<_>>(), expected.collect::<Vec<_>>(), "{}", encoding.name());
    }
    rows(&mut file, json!({"data":encoded(b"Name\nNo\xE9mie\n")}));
    assert_eq!(file.merge.rows, [["Noémie"]]);
    let utf16 = [0xff, 0xfe].into_iter().chain("姓名\t城市\r\n王五\t北京\r\n".encode_utf16().flat_map(u16::to_le_bytes)).collect::<Vec<_>>();
    rows(&mut file, json!({"path":"records.txt","data":encoded(&utf16)}));
    assert_eq!(file.merge.headers, ["姓名", "城市"]);
    assert_eq!(file.merge.rows, [["王五", "北京"]]);
    let utf32 = [0, 0, 0xfe, 0xff].into_iter().chain("Name,City\nLee,🌍\n".chars().flat_map(|c| (c as u32).to_be_bytes())).collect::<Vec<_>>();
    rows(&mut file, json!({"data":encoded(&utf32),"encoding":"utf-32"}));
    assert_eq!(file.merge.headers, ["Name", "City"]);
    assert_eq!(file.merge.rows, [["Lee", "🌍"]]);
    let (shift_jis, _, _) = encoding_rs::SHIFT_JIS.encode("名前\n田中\n");
    let data = encoded(&shift_jis);
    rows(&mut file, json!({"data":data,"encoding":"shift_jis"}));
    assert_eq!(file.merge.rows, [["田中"]]);
    assert!(matches!(file.run("mailings.recipients", &json!({"data":data,"encoding":"unrecognized"})), Err(CmdError::Params(_))));
}
