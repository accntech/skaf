use super::*;

fn workbook(sheets: &[(&str, String)]) -> Vec<u8> {
    const START: &str = concat!(
        "<office:document-content",
        " xmlns:office='urn:oasis:names:tc:opendocument:xmlns:office:1.0'",
        " xmlns:table='urn:oasis:names:tc:opendocument:xmlns:table:1.0'",
        " xmlns:text='urn:oasis:names:tc:opendocument:xmlns:text:1.0'>",
        "<office:body><office:spreadsheet>",
    );
    let mut content = String::from(START);
    for (tab, rows) in sheets {
        content.push_str(&format!("<table:table table:name='{tab}'>{rows}</table:table>"));
    }
    content.push_str("</office:spreadsheet></office:body></office:document-content>");
    let mut archive = odf::PackageWriter::new(odf::mime::SPREADSHEET);
    archive.add("content.xml", "text/xml", content.as_bytes()).unwrap();
    archive.finish().unwrap()
}

fn row(cells: &[String], repeat: u32) -> String {
    let values = cells.concat();
    format!("<table:table-row table:number-rows-repeated='{repeat}'>{values}</table:table-row>")
}

fn value(kind: &str, attr: &str, raw: &str, saved_text: &str) -> String {
    let paragraph = if saved_text.is_empty() { String::new() } else { format!("<text:p>{saved_text}</text:p>") };
    format!("<table:table-cell office:value-type='{kind}' office:{attr}='{raw}'>{paragraph}</table:table-cell>")
}

#[test]
fn ods_recipient_fields_keep_grid_positions_and_read_the_saved_values() {
    let header = row(
        &[
            "<table:table-cell><text:p>Item</text:p></table:table-cell>".into(),
            "<table:table-cell table:number-columns-repeated='2'/>".into(),
            "<table:table-cell><text:p>Due</text:p></table:table-cell>".into(),
            "<table:table-cell table:number-columns-repeated='2'><text:p>Note</text:p></table:table-cell>".into(),
        ],
        1,
    );
    let repeated = row(
        &[
            concat!(
                "<table:table-cell office:value-type='string' table:number-columns-spanned='2'>",
                "<text:p>North<text:s text:c='3'/>Annex</text:p><text:p>Suite C</text:p>",
                "<office:annotation><text:p>internal memo</text:p></office:annotation>",
                "</table:table-cell>",
            )
            .into(),
            "<table:covered-table-cell><text:p>covered entry</text:p></table:covered-table-cell>".into(),
            value("float", "value", "-12.750", "(12,75)"),
            value("date", "date-value", "2028-02-29T00:00:00", "next leap day"),
            value("boolean", "boolean-value", "false", "No"),
            value("time", "time-value", "PT8H5M", "five past eight"),
        ],
        3,
    );
    let end = row(
        &[
            value("date", "date-value", "2028-03-01T07:06:05", "Wednesday"),
            value("date", "date-value", "next week", "to be decided"),
            value("percentage", "value", "0.2", "20 percent"),
            value("currency", "value", "143.50", ""),
            value("boolean", "boolean-value", "true", "Oui"),
        ],
        1,
    );
    let book = workbook(&[("Scratch", String::new()), ("Inventory", header + &repeated + &end)]);
    let (names, rows) = read_rows(&book, Pick::Name("Inventory")).unwrap();
    assert_eq!(names, ["Scratch", "Inventory"]);
    assert_eq!(rows.len(), 5);
    assert_eq!(rows[0], ["Item", "", "", "Due", "Note", "Note"]);
    for row in &rows[1..4] {
        assert_eq!(row, &["North   Annex\nSuite C", "", "-12.75", "2028-02-29", "FALSE", "08:05"]);
    }
    assert_eq!(rows[4], ["2028-03-01 07:06:05", "to be decided", "20 percent", "143.5", "TRUE"]);
}

#[test]
fn ods_invalid_date_zones_fall_back_to_the_displayed_cell() {
    let cells = row(
        &[
            value("date", "date-value", "2027-11-04T06:07:00-06:00Z", "offset first"),
            value("date", "date-value", "2027-11-04T06:07:00Z-06:00", "UTC first"),
            value("date", "date-value", "2027-11-04T06:07:00-06:00", "local time"),
        ],
        1,
    );
    let book = workbook(&[("Bookings", cells)]);
    let (_, rows) = read_rows(&book, Pick::Index(0)).unwrap();
    assert_eq!(rows, [["offset first", "UTC first", "2027-11-04 06:07"]]);
}

#[test]
fn typed_ods_values_are_truncated_after_conversion() {
    let long = format!("2029-01-16T21:03:01.{}", "42".repeat(MAX_CELL_CHARS));
    let cells = row(&[value("date", "date-value", &long, "unused"), value("time", "time-value", "PT21H3M", "compact")], 1);
    let book = workbook(&[("LongFields", cells)]);
    let (_, rows) = read_rows(&book, Pick::Index(0)).unwrap();
    let expected = format!("2029-01-16 21:03:01.{}", "42".repeat(MAX_CELL_CHARS));
    assert_eq!(rows[0][0], expected[..MAX_CELL_CHARS]);
    assert_eq!(rows[0][1], "21:03");
}

#[test]
fn calendar_dates_and_wall_clocks_preserve_nonzero_fractional_seconds() {
    for (source, display) in [
        ("2028-02-29T00:00:00.000000000007", "2028-02-29 00:00:00.000000000007"),
        ("2027-09-18T21:04:08.987654321012Z", "2027-09-18 21:04:08.987654321012"),
        ("2027-09-18T21:04:08.7000-03:30", "2027-09-18 21:04:08.7"),
        ("2027-09-18T00:00:00.000Z", "2027-09-18"),
        ("2027-09-18T00:00:00.120Z", "2027-09-18 00:00:00.12"),
        ("2027-09-18T21:04:08-03:30", "2027-09-18 21:04:08"),
    ] {
        assert_eq!(iso_datetime(source).as_deref(), Some(display), "{source}");
    }
    for (source, display) in [
        ("07:10:00.1234500000010", "07:10:00.123450000001"),
        ("PT7H10M0.1234500000010S", "07:10:00.123450000001"),
        ("7:10:03.1250", "07:10:03.125"),
        ("00:00:00.6250", "00:00:00.625"),
        ("22:08:00Z", "22:08"),
    ] {
        assert_eq!(iso_time(source).as_deref(), Some(display), "{source}");
    }
    for malformed in ["07:10:50.", "07:10:50.8x", "07:10.2", "07:   10.5", "23:59:60.25", "23:59:60", "25:15"] {
        assert_eq!(iso_time(malformed), None, "{malformed}");
    }
    for malformed in ["2028-02-29T", "2028-02-29T23:59:60Z", "2027-19-18", "2027-02-29", "2027-09-18x", "2027-09-18T09:63"] {
        assert_eq!(iso_datetime(malformed), None, "{malformed}");
    }
}

#[test]
fn clock_zones_are_optional_but_have_a_fixed_syntax_and_range() {
    let day = "2030-05-12";
    let clock = "22:08:00";
    for zone in ["", "Z", "+09:35", "-07:00", "+14:00", "-14:00", "+13:59", "-13:59"] {
        assert_eq!(iso_datetime(&format!("{day}{zone}")).as_deref(), Some(day), "{zone}");
        assert_eq!(iso_datetime(&format!("{day}T{clock}{zone}")).as_deref(), Some("2030-05-12 22:08"), "{zone}");
        assert_eq!(iso_time(&format!("{clock}{zone}")).as_deref(), Some("22:08"), "{zone}");
    }
    for zone in ["+14:01", "-14:01", "+15:00", "-16:00", "+09:99", "+09:60", "-9:00", "+ 9:00", "+09:0", "+09:00Z", "Z+09:00"] {
        assert_eq!(iso_datetime(&format!("{day}{zone}")), None, "{zone}");
        assert_eq!(iso_datetime(&format!("{day}T{clock}{zone}")), None, "{zone}");
        assert_eq!(iso_time(&format!("{clock}{zone}")), None, "{zone}");
    }
}

#[test]
fn elapsed_time_accepts_ordered_units_and_carries_seconds_and_minutes() {
    for (source, expected) in [
        ("PT16H8M59.6S", "16:08:59.6"),
        ("PT0.875S", "00:00:00.875"),
        ("PT49M120.7500S", "00:51:00.75"),
        ("PT0H0M56S", "00:00:56"),
        ("PT7H8M9S", "07:08:09"),
        ("-PT9H", "-09:00"),
        ("P3D", "72:00"),
        ("P2DT3H4M", "51:04"),
        ("P0D", "00:00"),
    ] {
        assert_eq!(iso_time(source).as_deref(), Some(expected), "{source}");
    }
    for malformed in ["P3DT", "P0DT", "PT.", "PT.S", "PT5.S", "PT", "PT9", "PT7H8H", "PT3S4H", "P3Y4M", "P9999999999999999999D"] {
        assert_eq!(iso_time(malformed), None, "{malformed}");
    }
}

#[test]
fn numbered_ods_rows_preserve_repeated_blank_rows() {
    let book = workbook(&[("Data", row(&["<table:table-cell/>".into()], 9) + &row(&[value("float", "value", "90", "90")], 1))]);
    let (_, rows) = read_numbered_rows(&book, Pick::Index(0)).unwrap();
    assert_eq!(rows.keys().copied().collect::<Vec<_>>(), [9]);
    assert_eq!(rows[&9], ["90"]);
    assert_eq!(read_rows(&book, Pick::Index(0)).unwrap().1, [["90"]]);
}
