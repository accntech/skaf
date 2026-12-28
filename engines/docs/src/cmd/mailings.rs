//! Build recipient lists from CSV, JSON or spreadsheets, then choose which rows to merge and in what order.
//! The command set covers field insertion, previews, merged output, envelopes and labels.

use serde_json::{Value, json};
use document::para::InlineObject;
use document::props::CharProps;
use document::section::{SectionProps, SectionStart};
use document::{Block, Blocks, Document, Paragraph, Part, PartKind, StoryRef, para_block};

use super::references::{field_arg, quoted};
use super::{delete_selection, sel_result};
use crate::{CmdError, CmdResult, CommandSpec, Selection, Session, p};

mod filter;
mod labels;
mod merge;
mod recipients;

pub use filter::{FilterOp, FilterRule, SortKey, select_records};
use filter::{apply_filter, filter_result, parse_rules, parse_sort};
pub use labels::{ENVELOPE_SIZES, LABEL_PRODUCTS, LabelProduct};
use labels::{envelopes, labels};
use merge::{address_map, finish, go_to, print_documents, step};
pub use merge::{bind_merge_fields, field_column, has_merge_fields, merge_fields, merge_range, merge_record, refresh};
#[cfg(test)]
use merge::{mergefield_name, placeholder};
pub use recipients::{CsvLimits, MAX_CELLS, MAX_FIELDS, MAX_TEXT_BYTES, RECIPIENT_EXTENSIONS, RECIPIENT_LIMITS, is_spreadsheet_name, parse_csv};
use recipients::{edit, recipients};

/// Recipient data belongs to the current session. Editing uses the input order
/// in `source`. Preview and export share the selected records in `rows`.
#[derive(Debug, Clone, Default)]
pub struct MergeState {
    pub kind: String,
    pub preview: bool,
    pub highlight: bool,
    pub record: usize,
    pub headers: Vec<String>,
    pub source: Vec<Vec<String>>,
    pub filter: Vec<FilterRule>,
    pub sort: Vec<SortKey>,
    pub rows: Vec<Vec<String>>,
}

impl MergeState {
    fn require_data(&self, allow_empty: bool) -> Option<&'static str> {
        let ready = !self.rows.is_empty() || (allow_empty && !self.headers.is_empty());
        (!ready).then_some("select recipients first")
    }

    /// Apply both changes only after validating the complete request.
    fn set_selection(&mut self, value: &Value) -> Result<(), CmdError> {
        let requested = value.get("rules");
        let filter = parse_rules(&self.headers, requested)?;
        let order = match (value.get("sort"), requested) {
            (None, Some(_)) => None,
            (keys, _) => Some(parse_sort(&self.headers, keys)?),
        };
        self.filter = filter;
        if let Some(keys) = order {
            self.sort = keys
        }
        Ok(())
    }
}

fn has_list(session: &Session) -> Option<&'static str> {
    session.merge.require_data(true)
}
fn has_recipients(session: &Session) -> Option<&'static str> {
    session.merge.require_data(false)
}

super::choice_parameter! {
    pub MERGE_KINDS, MERGE_PARAMS;
    "letters", "emails", "envelopes", "labels", "directory", "normal";
    r#"{"kind": ""#;
    r#""}"#,
}

const START: &str = "Mailings › Start Mail Merge";
const EDIT_LIST: &str = "Mailings › Start Mail Merge › Edit Recipient List";
const INSERT: &str = "Mailings › Write & Insert Fields";
const PREVIEW: &str = "Mailings › Preview Results";
const FINISH: &str = "Mailings › Finish";
const CREATE: &str = "Mailings › Create";
const MAX_FIELD_CODE_BYTES: usize = 64 << 10;

pub fn specs() -> Vec<CommandSpec> {
    let start_and_recipients = [
        CommandSpec::new("mailings.start", "Set up mail merge", START, start)
            .params(MERGE_PARAMS).pure(),
        CommandSpec::new("mailings.recipients", "Choose recipient source", START, recipients)
            .params(r#"{"csv"?: string, "path"?: string (read a delimited list in CSV, TSV or TXT format, or select an XLSX, XLSM, XLS or ODS spreadsheet), "data"?: base64 (send the contents of a supported file), "encoding"?: string (Skaf detects the text encoding unless you specify one such as utf-16le, gbk, big5 or shift_jis), "sheet"?: name | number (sheet numbers start at 1. If several sheets are available, omitting this returns {"chooseSheet": true, "sheets": [...]} without importing rows), "headers"?: bool (by default the first row with content supplies names. Turn this off to generate Column 1 through Column N), "rows"?: [{field: value}] | [[value]], "fields"?: [string] (specify the field sequence for array input)}"#).pure(),
        CommandSpec::new("mailings.editRecipients", "Manage recipient list", START, edit)
            .params(r#"{"rows"?: [{field: value}] | [[value]], "fields"?: [string]} (no params: the list as {headers, rows (include all recipients), records (number of recipients to merge), rules, sort})"#)
            .key(super::non_mac("Alt+Shift+E")).when(has_list).pure(),
        CommandSpec::new("mailings.filterRecipients", "Filter mailing list", EDIT_LIST, filter_rows)
            .params(r#"{"rules"?: [{"field": string, "op": "equal|notEqual|less|greater|lessOrEqual|greaterOrEqual|blank|notBlank|contains|notContains", "value"?: string, "join"?: "and|or" (join to the preceding condition. Evaluate And before Or)}], "sort"?: [{"field": string, "descending"?: bool}]} (replace filters and optionally update sort with a single key, field name, list of either or null. Send {} to reset both). Sorting and filtering apply to previews, merged documents and address labels."#)
            .when(has_list).pure(),
        CommandSpec::new("mailings.sortRecipients", "Sort mailing list", EDIT_LIST, sort_rows)
            .params(r#"{"sort"?: [{"field": string, "descending"?: bool}]} | {"field": string, "descending"?: bool} (use a field, key object, key list or null for sort. Lists can contain field names. Send {} for source order)"#)
            .when(has_list).pure(),
    ];
    let fields = [
        CommandSpec::new("mailings.insertField", "Add merge field", INSERT, named_field)
            .params(r#"{"field": string}"#)
            .key(super::non_mac("Alt+Shift+F")),
        CommandSpec::new("mailings.addressBlock", "Add recipient address", INSERT, |s, _| insert_field(s, "ADDRESSBLOCK", "«AddressBlock»")),
        CommandSpec::new("mailings.greetingLine", "Add greeting", INSERT, |s, _| insert_field(s, "GREETINGLINE", "«GreetingLine»")),
        CommandSpec::new("mailings.rules", "Add merge rule", INSERT, add_rule)
            .params(r#"Set "rule" to IF, SKIPIF, NEXTIF, NEXT or MERGEREC. Depending on the rule, also give "field", "value", "then" or "else"."#),
        CommandSpec::new("mailings.matchFields", "Map recipient columns", INSERT, |s, _| {
            Ok(json!({"fields": s.merge.headers, "address": address_map(&s.merge.headers)}))
        })
        .pure(),
        CommandSpec::new("mailings.highlightFields", "Emphasize merge fields", INSERT, |s, v| {
            s.merge.highlight = switch(s.merge.highlight, v);
            Ok(json!({"value": s.merge.highlight}))
        })
        .pure(),
    ];
    let preview = [
        CommandSpec::new("mailings.preview", "Preview merged text", PREVIEW, preview_results).key(super::non_mac("Alt+Shift+K")),
        CommandSpec::new("mailings.next", "Next recipient", PREVIEW, |s, _| step(s, 1)),
        CommandSpec::new("mailings.previous", "Previous recipient", PREVIEW, |s, _| step(s, -1)),
        CommandSpec::new("mailings.first", "First recipient", PREVIEW, |s, _| go_to(s, 0)),
        CommandSpec::new("mailings.last", "Last recipient", PREVIEW, |s, _| go_to(s, i64::MAX)),
        CommandSpec::new("mailings.goToRecord", "Jump to recipient", PREVIEW, go_to_number)
            .params(r#"{"record": n (number records from 1. Out-of-range numbers select the nearest end)}"#),
        CommandSpec::new("mailings.findRecipient", "Search mailing list", PREVIEW, find_record).params(r#"{"text": string}"#),
    ]
    .map(|command| command.when(has_recipients));
    let output = [
        CommandSpec::new("mailings.checkErrors", "Check merge for errors", FINISH, check_fields).pure(),
        CommandSpec::new("mailings.finish", "Complete mail merge", FINISH, finish)
            .params(r#"{"path"?: string (write the result of the merge to disk), "records"?: "all|current" (choose current for the preview, supply from and to for a range, or omit for all), "from"?: n, "to"?: n (start numbering recipients at 1)}"#)
            .key(super::non_mac("Alt+Shift+N")).when(has_recipients),
        CommandSpec::new("mailings.printDocuments", "Print merged copies", "Mailings › Finish › Finish & Merge", print_documents)
            .params(r#"{"records"?: "all|current", "from"?: n, "to"?: n} (open the print dialog for a new merged document)"#)
            .key(super::non_mac("Alt+Shift+M")).when(has_recipients),
        CommandSpec::new("mailings.envelopes", "Prepare envelopes", CREATE, envelopes)
            .params(r#"{"delivery": string, "return"?: string, "size"?: "Envelope #10|#9|Monarch|DL|C4|C5|C6|B5", "width"?: pt, "height"?: pt, "add"?: bool (append here without creating another document)}"#),
        CommandSpec::new("mailings.labels", "Prepare labels", CREATE, labels)
            .params(r#"{"text"?: string, "product"?: "letter-3x10|letter-2x10|letter-2x7|letter-2x5|letter-4x20|a4-3x7|a4-2x7|a4-3x8|a4-2x4", "rows"?: n, "cols"?: n, "fromRecipients"?: bool (print one label for each selected address, adding sheets as needed), "single"?: {"row": n, "col": n}}"#),
    ];
    start_and_recipients.into_iter().chain(fields).chain(preview).chain(output).collect()
}

fn start(s: &mut Session, params: &Value) -> CmdResult {
    let name = p::str(params, "kind").unwrap_or(MERGE_KINDS[0]).trim();
    let kind = MERGE_KINDS
        .iter()
        .find(|kind| kind.eq_ignore_ascii_case(name))
        .ok_or_else(|| CmdError::Params(format!("Choose a supported `kind` from {}.", MERGE_KINDS.join(", "))))?;
    s.merge.kind = (*kind).to_owned();
    Ok(json!({"kind": kind}))
}

fn filter_rows(s: &mut Session, params: &Value) -> CmdResult {
    s.merge.set_selection(params)?;
    apply_filter(s);
    filter_result(s)
}

fn sort_rows(s: &mut Session, params: &Value) -> CmdResult {
    let keys = params.get("sort").or_else(|| params.get("field").map(|_| params));
    s.merge.sort = parse_sort(&s.merge.headers, keys)?;
    apply_filter(s);
    filter_result(s)
}

fn switch(previous: bool, params: &Value) -> bool {
    p::bool(params, "value").unwrap_or(!previous)
}

fn preview_results(s: &mut Session, params: &Value) -> CmdResult {
    s.merge.preview = switch(s.merge.preview, params);
    refresh(s);
    Ok(json!({"preview": s.merge.preview, "record": s.merge.record + 1}))
}

fn go_to_number(s: &mut Session, params: &Value) -> CmdResult {
    let record = params
        .get("record")
        .and_then(|value| value.as_i64().or_else(|| value.as_str()?.trim().parse().ok()))
        .ok_or_else(|| CmdError::Params("Supply a `record` number starting at 1.".into()))?;
    go_to(s, record.saturating_sub(1))
}

fn find_record(s: &mut Session, params: &Value) -> CmdResult {
    let query = p::req_str(params, "text")?.to_lowercase();
    let contains = |text: &str| {
        if text.is_ascii() && !text.bytes().any(|byte| byte.is_ascii_uppercase()) {
            text.contains(&query)
        } else {
            text.to_lowercase().contains(&query)
        }
    };
    let position = s
        .merge
        .rows
        .iter()
        .position(|row| row.iter().any(|cell| contains(cell)))
        .ok_or_else(|| CmdError::Failed("The search found no matching recipient.".into()))?;
    s.merge.record = position;
    s.merge.preview = true;
    refresh(s);
    Ok(json!({"record": position + 1}))
}

fn check_fields(s: &mut Session, _: &Value) -> CmdResult {
    let names = merge_fields(&s.doc);
    let missing: Vec<_> = names.into_iter().filter(|name| field_column(&s.merge.headers, name).is_none()).collect();
    Ok(json!({"ok": missing.is_empty(), "unknownFields": missing, "records": s.merge.rows.len()}))
}

fn named_field(s: &mut Session, params: &Value) -> CmdResult {
    let name = p::req_str(params, "field")?;
    check_field_code_size(name.len())?;
    insert_field(s, &format!("MERGEFIELD {}", field_arg(name)), &format!("«{name}»"))
}

fn add_rule(s: &mut Session, params: &Value) -> CmdResult {
    let command = match params.get("rule") {
        None => "NEXT",
        Some(Value::String(name)) => name.trim(),
        _ => return Err(CmdError::Params("Supply `rule` as a string.".into())),
    };
    if command.eq_ignore_ascii_case("NEXT") {
        return insert_field(s, "NEXT", "");
    }
    if command.eq_ignore_ascii_case("MERGEREC") {
        return insert_field(s, "MERGEREC", "");
    }
    let name = if command.eq_ignore_ascii_case("IF") {
        "IF"
    } else if command.eq_ignore_ascii_case("SKIPIF") {
        "SKIPIF"
    } else if command.eq_ignore_ascii_case("NEXTIF") {
        "NEXTIF"
    } else {
        return Err(CmdError::Params("Use IF, SKIPIF, NEXTIF, NEXT or MERGEREC for `rule`.".into()));
    };
    let field = p::str(params, "field").unwrap_or("Field");
    let value = p::str(params, "value").unwrap_or_default();
    let yes = p::str(params, "then").unwrap_or_default();
    let no = p::str(params, "else").unwrap_or_default();
    check_field_code_size(field.len().saturating_add(value.len()).saturating_add(yes.len()).saturating_add(no.len()))?;
    let mut code = format!("{name} {{ MERGEFIELD {} }} = {}", field_arg(field), quoted(value));
    if name == "IF" {
        use std::fmt::Write;
        let _ = write!(code, " {} {}", quoted(yes), quoted(no));
    }
    insert_field(s, &code, "")
}

fn check_field_code_size(size: usize) -> Result<(), CmdError> {
    if size > MAX_FIELD_CODE_BYTES {
        return Err(CmdError::Params("mail merge field is too long".into()));
    }
    Ok(())
}

fn insert_field(s: &mut Session, code: &str, display: &str) -> CmdResult {
    check_field_code_size(code.len())?;
    let field = InlineObject::Field { instr: code.into(), result: display.into(), locked: false, dirty: false, code: false, form: String::new() };
    let format = s.typing_props();
    let position = delete_selection(s)?;
    s.sel = Selection::caret(s.doc.insert_object(&position, field, &format)?);
    refresh(s);
    sel_result(s)
}

#[cfg(test)]
mod tests;
