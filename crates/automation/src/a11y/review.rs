use super::{Args, Automation, DocId, Result, Rule, Status, Value, bad, counts, failed, json, options, status_id, write_atomic};
use sha2::{Digest, Sha256};
use skaf_pdf_engine::Document;
use std::fmt::Write;
use std::path::Path;
const MAX_SIDECAR: u64 = 1 << 20;
fn sha(doc: &Document) -> String {
    let mut text = String::with_capacity(64);
    for b in Sha256::digest(doc.bytes.as_slice()) {
        let _ = write!(text, "{b:02x}");
    }
    text
}
fn decisions(rows: &Value, pages: usize) -> Result<Vec<Value>> {
    let list = rows.as_array().ok_or_else(|| bad("decisions must be an array"))?;
    let mut seen = std::collections::HashSet::new();
    let mut normalized = vec![];
    for row in list {
        let fields = row.as_object().ok_or_else(|| bad("each decision must be an object"))?;
        if fields.keys().any(|key| !["page", "note", "decision", "rule"].contains(&key.as_str())) {
            return Err(bad("unknown decision property"));
        }
        let args = Args(row);
        let key = args.str("rule").ok().and_then(Rule::from_id).ok_or_else(|| bad("decision has an unknown rule"))?.id();
        let status = args.str("decision").map_err(|_| bad("decision status is required"))?;
        if !["needs_work", "skipped", "accepted"].contains(&status) {
            return Err(bad("decision must be accepted, needs_work or skipped"));
        }
        let page = args.get("page").map(|n| n.as_u64().ok_or_else(|| bad("decision page must be positive"))).transpose()?;
        if page.is_some_and(|n| !(1..=pages as u64).contains(&n)) {
            return Err(bad("decision page is outside the document"));
        }
        if !seen.insert((key, page)) {
            return Err(bad("duplicate decision for a rule and page"));
        }
        let note = args.opt_str("note").map_err(|_| bad("decision note must be text"))?;
        if note.is_some_and(|s| s.len() > 4096) {
            return Err(bad("decision note exceeds 4096 bytes"));
        }
        normalized.push(json!({"page":page,"note":note,"rule":key,"decision":status}))
    }
    Ok(normalized)
}
fn read_review_sidecar(path: &Path) -> Result<Value> {
    let invalid = || failed("file is not an accessibility review sidecar");
    let data = skaf_pdf_engine::input::read_limited(path, MAX_SIDECAR)
        .map_err(|e| if e.kind() == std::io::ErrorKind::FileTooLarge { invalid() } else { failed(e) })?;
    let doc: Value = serde_json::from_slice(&data).map_err(|_| invalid())?;
    let hash = doc["sha256"].as_str().ok_or_else(|| failed("review sidecar has no document hash"))?;
    let pages = doc["pages"].as_u64().and_then(|v| usize::try_from(v).ok()).unwrap_or_default();
    if pages == 0 || doc["schema"] != 1 || hash.len() != 64 || hash.bytes().any(|c| !c.is_ascii_hexdigit()) {
        return Err(failed("unsupported or invalid accessibility review sidecar"));
    }
    decisions(&doc["decisions"], pages).map_err(failed)?;
    Ok(doc)
}
fn escaped(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => output.push_str("&amp;"),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            '"' => output.push_str("&quot;"),
            '\'' => output.push_str("&#39;"),
            _ => output.push(c),
        }
    }
    output
}
fn table(html: &mut String, caption: &str, labels: &[&str]) {
    let _ = write!(html, "<table><caption>{caption}</caption><thead><tr>");
    for label in labels {
        let _ = write!(html, r#"<th scope="col">{label}</th>"#);
    }
    html.push_str("</tr></thead><tbody>")
}
fn rule_name(value: &Value) -> Result<String> {
    let name = value.as_str().ok_or_else(|| failed("review record has a rule without an id"))?;
    Ok(match Rule::from_id(name) {
        Some(rule) => escaped(rule.name()),
        None => escaped(name),
    })
}
pub(super) fn review_html(record: &Value) -> Result<String> {
    let missing = |key: &str| failed(format!("review record is missing {key}"));
    let string = |v: &Value, k: &str| v[k].as_str().map(escaped).ok_or_else(|| missing(k));
    let number = |v: &Value, k: &str| v[k].as_u64().ok_or_else(|| missing(k));
    let mut html = String::from(
        r#"<!doctype html>
<html lang="en"><head><meta charset="utf-8"><title>Accessibility review</title>
<style>body{font:1rem/1.55 system-ui,sans-serif;color:#14263b;max-width:68rem;margin:2rem auto;padding:0 1.25rem}table{border-collapse:collapse;width:100%}caption{text-align:left;margin:.5rem 0}thead{background:#edf4fb}th,td{text-align:left;padding:.5rem;border-bottom:1px solid #9ca8b2}code,td{overflow-wrap:anywhere}h1,h2{line-height:1.25}</style></head><body><main><h1>Accessibility review</h1>"#,
    );
    let _ = write!(html, "<p>Record created {}</p><h2>Before and after</h2>", string(record, "date")?);
    table(&mut html, "Accessibility checker outcomes", &["Version", "Document", "Passed", "Failed", "Needs manual check", "Skipped"]);
    let versions = [("Before", &record["before"]), ("After", &record["after"])];
    for (title, version) in versions {
        let _ = write!(html, r#"<tr><th scope="row">{title}</th><td>{}</td>"#, string(version, "name")?);
        for key in ["passed", "failed", "manual", "skipped"] {
            let _ = write!(html, "<td>{}</td>", number(&version["summary"], key)?);
        }
        html.push_str("</tr>")
    }
    html.push_str("</tbody></table>");
    for (title, version) in versions {
        let _ = write!(html, "<p>{title} SHA-256 <code>{}</code></p>", string(version, "sha256")?);
    }
    html.push_str("<h2>Rule comparison</h2>");
    table(&mut html, "Before and after checker results", &["Rule", "Before", "Before findings", "After", "After findings", "Change"]);
    for row in record["rules"].as_array().ok_or_else(|| missing("rules"))? {
        let _ = write!(html, r#"<tr><th scope="row">{}</th>"#, rule_name(&row["rule"])?);
        for step in [&row["before"], &row["after"]] {
            let _ = write!(html, "<td>{}</td><td>{}</td>", string(step, "status")?, number(step, "findings")?);
        }
        let changed = ["findings", "status"].iter().any(|&key| row["before"][key] != row["after"][key]);
        let _ = write!(html, "<td>{}</td></tr>", if changed { "Changed" } else { "Unchanged" });
    }
    html.push_str("</tbody></table><h2>Still requiring review</h2><ul>");
    for key in record["review_required"].as_array().ok_or_else(|| missing("review_required"))? {
        let _ = write!(html, "<li>{}</li>", rule_name(key)?);
    }
    let _ = writeln!(html, "</ul><p>{}</p></main></body></html>", string(record, "note")?);
    Ok(html)
}

impl Automation {
    pub(crate) fn a11y_review_save(&self, a: &Args) -> Result<Value> {
        let doc = self.doc(a)?;
        let pages = doc.info.pages.len();
        let rows = decisions(a.get("decisions").ok_or_else(|| Args::missing("decisions"))?, pages)?;
        let name = a.str("path")?;
        let path = self.resolve(name, true)?;
        let hash = sha(doc);
        let existing = path.try_exists().map_err(failed)?;
        if existing {
            let readable = self.resolve(name, false)?;
            let prior = read_review_sidecar(&readable)?;
            if prior["sha256"] != hash && a.opt_bool("replace")? != Some(true) {
                return Err(failed("review sidecar belongs to a different PDF revision; pass replace: true to replace it"));
            }
        }
        let mut review = json!({"date":self.today_string(),"schema":1,"pages":pages,"sha256":hash});
        review["decisions"] = Value::Array(rows);
        let payload = serde_json::to_vec_pretty(&review).map_err(failed)?;
        if payload.len() as u64 > MAX_SIDECAR {
            return Err(bad("review sidecar exceeds 1 MiB"));
        }
        if existing {
            write_atomic(&path, &payload)?
        } else {
            crate::bates::publish_new(&path, &payload)?
        }
        let mut out = json!({"path":path.to_string_lossy()});
        out["review"] = review;
        Ok(out)
    }
    pub(crate) fn a11y_review_load(&self, a: &Args) -> Result<Value> {
        let source = self.resolve(a.str("path")?, false)?;
        let mut result = json!({"path":source.to_string_lossy()});
        let review = read_review_sidecar(&source)?;
        if review["sha256"] != sha(self.doc(a)?) {
            return Err(failed("review sidecar belongs to a different PDF revision"));
        }
        result["review"] = review;
        Ok(result)
    }
    fn review_pair(&self, a: &Args) -> Result<Value> {
        let config = options(a)?;
        let document = |key: &str| {
            let n = u64::try_from(a.int(key)?).ok().filter(|n| *n != 0).ok_or_else(|| bad(format!("{key} must be positive")))?;
            self.session.get(DocId(n)).ok_or_else(|| failed(format!("no open document with id {n}")))
        };
        let before = document("before")?;
        let after = document("after")?;
        if before.id == after.id {
            return Err(bad("before and after must be separate open documents"));
        }
        let mut result = json!({"date":self.today_string(),"schema":1,"note":"Automated checks cover only part of accessibility. Review remaining findings manually and validate the final PDF independently."});
        let mut check = |doc: &Document, key: &str, name: &str| {
            let report = doc.accessibility_check(&config).ok_or_else(|| failed(format!("the {name} document can't be read for checking")))?;
            result[key] = json!({"name":doc.name,"summary":counts(&report),"sha256":sha(doc)});
            Ok::<_, crate::ToolError>(report)
        };
        let old = check(before, "before", "original")?;
        let new = check(after, "after", "edited")?;
        if old.results.iter().map(|r| r.rule).ne(new.results.iter().map(|r| r.rule)) {
            return Err(failed("the two accessibility checks returned different rule sets"));
        }
        let (mut changed, mut pending, mut entries) = (vec![], vec![], vec![]);
        for (previous, current) in old.results.into_iter().zip(new.results) {
            let name = current.rule.id();
            let prev = (status_id(previous.status), previous.findings.len());
            let now = (status_id(current.status), current.findings.len());
            if prev != now {
                changed.push(name)
            }
            if matches!(current.status, Status::Manual | Status::Failed) {
                pending.push(name)
            }
            entries.push(json!({"rule":name,"before":{"findings":prev.1,"status":prev.0},"after":{"findings":now.1,"status":now.0}}))
        }
        result["rules"] = Value::Array(entries);
        result["review_required"] = json!(pending);
        result["changed"] = json!(changed);
        Ok(result)
    }
    fn review_file(&self, a: &Args, html: bool) -> Result<Value> {
        let target = self.resolve(a.str("path")?, true)?;
        let record = self.review_pair(a)?;
        let data = if html { review_html(&record)?.into_bytes() } else { serde_json::to_vec_pretty(&record).map_err(failed)? };
        write_atomic(&target, &data)?;
        let mut output = json!({"path":target.to_string_lossy()});
        output["record"] = record;
        Ok(output)
    }
    pub(crate) fn a11y_review_record(&self, a: &Args) -> Result<Value> {
        self.review_file(a, false)
    }
    pub(crate) fn a11y_review_html(&self, a: &Args) -> Result<Value> {
        self.review_file(a, true)
    }
}
