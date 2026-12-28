use crate::support::run_with_local_home;
use serde_json::json;

#[test]
fn local_inventory_is_read_only_and_unknown_printer_has_no_media() {
    let dir = tempfile::tempdir().unwrap();
    let rows = run_with_local_home(
        dir.path(),
        json!([
            {"tool":"printers","args":{}},
            {"tool":"printer_papers","args":{"printer":"Nonexistent-673e25af"}},
            {"tool":"printer_options","args":{"printer":"Nonexistent-673e25af"}},
            {"tool":"print_color_profiles","args":{}},
            {"tool":"fill_sign_date_format","args":{"format":"yyyy-mm-dd","language":"en"}},
            {"tool":"fill_sign_date_format","args":{}}
        ]),
    );
    for (row, key) in rows
        .iter()
        .zip(["printers", "papers", "options", "profiles"])
    {
        assert_eq!(row["count"], row[key].as_array().unwrap().len());
    }
    assert_eq!(rows[1]["count"], 0);
    assert_eq!(rows[2]["count"], 0);
    assert_eq!(rows[4]["today"].as_str().unwrap().len(), 10);
    assert_eq!(rows[4]["today"], rows[5]["today"]);
}
