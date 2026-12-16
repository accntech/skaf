//! Accessibility tools: the full check, the accessibility report, and the automatic fixes.

use baya_pdf_engine::DocId;
use baya_pdf_engine::a11y::{Category, Options, Report, Rule, Status};
use serde_json::{Value, json};

use std::collections::BTreeSet;

use crate::{Args, Automation, Result, child, failed, write_atomic};

mod documents;
pub(crate) mod form_tools;
mod ocr;

mod review;
use crate::printing::bad;
use craft_pdf::cos::ObjRef;
use baya_pdf_engine::{
    Edit,
    a11y::{TagPlacement, TagProperty},
};
#[cfg(test)]
use review::review_html;
const MAX_RUNNING_LISTED: usize = 200;
const MAX_TAG_PAGE: usize = 1000;
const TAG_PAGE: usize = 200;

fn category_id(kind: Category) -> &'static str {
    use Category::*;
    match kind {
        AlternateText => "alternate_text",
        Lists => "lists",
        Document => "document",
        Tables => "tables",
        PageContent => "page_content",
        Headings => "headings",
        Forms => "forms",
    }
}
fn status_id(item: Status) -> &'static str {
    use Status::*;
    match item {
        Failed => "failed",
        Manual => "manual",
        Skipped => "skipped",
        Passed => "passed",
    }
}
fn counts(report: &Report) -> Value {
    let mut values = [0usize; 4];
    for entry in &report.results {
        let i = match entry.status {
            Status::Passed => 0,
            Status::Failed => 1,
            Status::Manual => 2,
            Status::Skipped => 3,
        };
        values[i] += 1
    }
    let [passed, failed, manual, skipped] = values;
    json!({"passed":passed,"manual":manual,"failed":failed,"skipped":skipped})
}
pub(crate) fn report_json(r: &Report) -> Value {
    let mut out = counts(r);
    let mut rows = Vec::with_capacity(r.results.len());
    for result in &r.results {
        let rule = result.rule;
        let mut row = json!({"name":rule.name(),"status":status_id(result.status),"rule":rule.id(),"category":category_id(rule.category())});
        let mut findings = Vec::with_capacity(result.findings.len());
        for item in &result.findings {
            findings.push(json!({"message":item.message,"object":item.object.map(|o|o.num),"object_generation":item.object.map(|o|o.generation),"page":item.page.map(|p|p+1),"bbox_user_space":item.bbox}))
        }
        row["findings"] = Value::Array(findings);
        rows.push(row)
    }
    out["results"] = Value::Array(rows);
    out
}
pub(crate) fn with_warnings(mut data: Value, warnings: Vec<String>) -> Value {
    if !warnings.is_empty() && data.is_object() {
        let mut messages = data["warnings"].take();
        if !messages.is_array() {
            messages = Value::Array(vec![])
        }
        if let Some(items) = messages.as_array_mut() {
            items.extend(warnings.into_iter().map(Value::String))
        }
        data["warnings"] = messages
    }
    data
}
fn rule_id(name: &str) -> Result<Rule> {
    Rule::from_id(name).ok_or_else(|| bad(format!("unknown rule {name:?}")))
}
fn options(a: &Args) -> Result<Options> {
    let mut opts = Options::default();
    if a.opt_bool("all")? == Some(true) {
        opts.rules.extend(Rule::ALL)
    }
    Ok(opts)
}
fn tag(a: &Args, num: &str, gen_key: &str) -> Result<ObjRef> {
    let n = u32::try_from(a.int(num)?).ok().filter(|&n| n > 0).ok_or_else(|| bad(format!("{num} must be a positive tag object number")))?;
    let generation = u16::try_from(a.int(gen_key)?).map_err(|_| bad(format!("{gen_key} must be a PDF object generation from accessibility_tags")))?;
    Ok(ObjRef::new(n, generation))
}
impl Automation {
    fn apply_with_warnings(&mut self, id: DocId, edit: Edit) -> Result<Vec<String>> {
        self.session.with_own_js_output(id, |api| api.apply(id, edit)).map(|(_, log)| log.errors).map_err(failed)
    }
    fn today_string(&self) -> String {
        let (year, month, day) = self.session.today();
        format!("{year}-{month:02}-{day:02}")
    }
    pub(crate) fn accessibility_autotag_apply(&mut self, a: &Args) -> Result<Value> {
        let doc = self.doc(a)?;
        let blocks = doc.autotag_running_text().unwrap_or_default();
        let running = blocks.len();
        let warnings = self.apply_with_warnings(doc.id, Edit::AutoTagText)?;
        let mut tags = self.accessibility_tags(a)?;
        let text = blocks.iter().take(MAX_RUNNING_LISTED).map(|b| json!({"text":b.text,"page":b.page+1,"subtype":b.subtype})).collect();
        let limit = if running > MAX_RUNNING_LISTED { format!(", first {MAX_RUNNING_LISTED}") } else { String::new() };
        let note = format!(
            "Text objects were tagged as headings (H1-H6, by size and weight against the body text) or paragraphs. {running} text objects repeating at the top or bottom of the pages were marked as running header or footer artifacts instead (listed in running_text{limit}). Review heading roles, the running text, reading order and remaining accessibility findings manually."
        );
        let mut out = json!({"count":tags["count"],"running_count":running,"note":note});
        out["running_text"] = Value::Array(text);
        out["tags"] = tags["tags"].take();
        Ok(with_warnings(out, warnings))
    }
    pub(crate) fn accessibility_autotag_preview(&self, a: &Args) -> Result<Value> {
        let page = self.page(a)?;
        let plan = self.doc(a)?.autotag_preview(page).map_err(failed)?;
        let mut result = json!({"page":page+1,"existing_structure":plan.existing_structure,"unclassified_text_blocks":plan.unclassified_text_blocks,"unclassified_images":plan.unclassified_images,"note":"Text roles are proposals only. Review images, tables, lists, annotations and existing tags before applying structure."});
        let mut entries = Vec::with_capacity(plan.candidates.len());
        for row in plan.candidates {
            entries.push(json!({"type":row.kind,"bbox_user_space":row.rect,"text":row.text,"reason":row.reason,"bold":row.bold,"font_size":row.size,"text_truncated":row.text_truncated,"needs_review":true}))
        }
        result["candidates"] = Value::Array(entries);
        Ok(result)
    }
    fn checked(&self, a: &Args, untagged: bool) -> Result<Report> {
        let mut config = if untagged {
            Options { pages: None, rules: [Rule::TaggedContent, Rule::TaggedFormFields, Rule::TaggedAnnotations].into() }
        } else {
            let mut config = options(a)?;
            if a.get("rules").is_some() {
                config.rules = a.strs("rules")?.into_iter().map(rule_id).collect::<Result<_>>()?
            }
            if a.get("categories").is_some() {
                let mut chosen = BTreeSet::new();
                for category in a.strs("categories")? {
                    if !Category::ALL.iter().any(|&tag| category_id(tag) == category) {
                        return Err(bad(format!("unknown category {category:?}")));
                    }
                    chosen.insert(category);
                }
                config.rules.retain(|r| chosen.contains(category_id(r.category())));
            }
            config
        };
        config.pages = a.get("pages").map(|_| self.pages(a, "pages")).transpose()?;
        self.doc(a)?.accessibility_check(&config).ok_or_else(|| failed("the document can't be read for checking"))
    }
    pub(crate) fn a11y_check(&self, a: &Args) -> Result<Value> {
        Ok(report_json(&self.checked(a, false)?))
    }
    pub(crate) fn a11y_find_untagged(&self, a: &Args) -> Result<Value> {
        Ok(report_json(&self.checked(a, true)?))
    }
    pub(crate) fn a11y_report(&self, a: &Args) -> Result<Value> {
        let file = self.resolve(a.str("path")?, true)?;
        let report = self.checked(a, false)?;
        let content = baya_pdf_engine::a11y::report_html(&report, &self.doc(a)?.name, &self.today_string(), "en", &baya_pdf_engine::a11y::in_english);
        write_atomic(&file, content.as_bytes())?;
        let mut data = report_json(&report);
        data["path"] = json!(file.to_string_lossy());
        Ok(data)
    }
    fn check_fix(&mut self, a: &Args, rule: Rule, edit: Edit, form: bool) -> Result<Value> {
        let id = self.doc(a)?.id;
        let notes = self.apply_with_warnings(id, edit)?;
        let config = Options { pages: None, rules: [rule].into() };
        let report = self.doc(a)?.accessibility_check(&config).ok_or_else(|| failed("the document can't be read"))?;
        let result = report.result(rule);
        let mut out = json!({"status":status_id(result.map_or(Status::Skipped,|r|r.status))});
        if form {
            let field = result.ok_or_else(|| failed("the form field check is unavailable"))?;
            out["remaining_findings"] = json!(field.findings.len());
            out["note"] = json!("Only form widgets were tagged. Review text, figures, links, reading order, and other document content separately.")
        } else {
            out["rule"] = json!(rule.id())
        }
        Ok(with_warnings(out, notes))
    }
    pub(crate) fn a11y_fix(&mut self, a: &Args) -> Result<Value> {
        let rule = rule_id(a.str("rule")?)?;
        let change = self.doc(a)?.accessibility_fix(rule, a.opt_str("value")?).map_err(failed)?;
        self.check_fix(a, rule, change, false)
    }
    pub(crate) fn accessibility_autotag_form_fields(&mut self, a: &Args) -> Result<Value> {
        self.check_fix(a, Rule::TaggedFormFields, Edit::AutoTagFormFields, true)
    }

    pub(crate) fn accessibility_figures(&self, a: &Args) -> Result<Value> {
        let doc = self.doc(a)?;
        let mut rows = vec![];
        for item in doc.figures().iter() {
            let region = item.bbox.zip(item.page).and_then(|(bbox, p)| {
                doc.info.pages.get(p).map(|sheet| {
                    let first = sheet.user_to_view(bbox[0] as f32, bbox[1] as f32);
                    let last = sheet.user_to_view(bbox[2] as f32, bbox[3] as f32);
                    [first[0].min(last[0]), first[1].min(last[1]), first[0].max(last[0]), first[1].max(last[1])]
                        .map(|v| (v as f64 * 100.).round() / 100.)
                })
            });
            rows.push(json!({"alt":item.alt,"figure":item.obj.num,"rect":region,"page":item.page.map(|i|i+1)}))
        }
        let mut result = json!({"count":rows.len()});
        result["figures"] = Value::Array(rows);
        Ok(result)
    }
    pub(crate) fn accessibility_set_alt(&mut self, a: &Args) -> Result<Value> {
        let figure = u32::try_from(a.int("figure")?).map_err(|_| bad("figure must be a figure number from accessibility_figures"))?;
        let edit = match a.opt_bool("decorative")? {
            Some(true) => Edit::MarkDecorative { figure },
            _ => Edit::SetAltText { figure, alt: a.opt_str("alt")?.map(String::from) },
        };
        let notes = self.apply_with_warnings(self.doc(a)?.id, edit)?;
        self.accessibility_figures(a).map(|data| with_warnings(data, notes))
    }
    pub(crate) fn accessibility_tags(&self, a: &Args) -> Result<Value> {
        let natural = |key: &str| a.opt_int(key)?.map(usize::try_from).transpose().map_err(|_| bad(format!("{key} must be 0 or more")));
        let first = natural("offset")?.unwrap_or_default();
        let max_depth = natural("max_depth")?.unwrap_or(usize::MAX);
        let limit = usize::try_from(a.opt_int("limit")?.unwrap_or(TAG_PAGE as i64)).unwrap_or_default();
        if !(1..=MAX_TAG_PAGE).contains(&limit) {
            return Err(bad(format!("limit must be from 1 to {MAX_TAG_PAGE}")));
        }
        let types = a.get("types").map(|_| a.strs("types")).transpose()?.map(|v| v.into_iter().collect::<BTreeSet<_>>());
        let pages = if let Some(selection) = a.opt_ints("pages")? {
            let indices = crate::json::one_based(&selection).map_err(|_| bad("pages must be 1-based page numbers"))?;
            Some(indices.into_iter().collect::<BTreeSet<_>>())
        } else {
            None
        };
        let mut count = 0;
        let mut rows = vec![];
        for t in self.doc(a)?.tags() {
            if t.depth > max_depth
                || types.as_ref().is_some_and(|kinds| !kinds.contains(t.kind.as_str()))
                || pages.as_ref().is_some_and(|ids| t.page.is_none_or(|n| !ids.contains(&n)))
            {
                continue;
            }
            count += 1;
            if count <= first || rows.len() == limit {
                continue;
            }
            let parent = t.parent.map(|p| json!({"generation":p.generation,"object":p.num}));
            rows.push(json!({"type":t.kind,"object":t.object.num,"generation":t.object.generation,"depth":t.depth,"parent":parent,"scope":t.scope,"page":t.page.map(|p|p+1),"language":t.language,"summary":t.summary,"actual_text":t.actual_text,"alternate_text":t.alt,"title":t.title}))
        }
        let end = first.saturating_add(rows.len());
        let mut data = json!({"count":count,"next":(end<count).then_some(end)});
        data["tags"] = Value::Array(rows);
        Ok(data)
    }
    pub(crate) fn accessibility_tag_content(&self, a: &Args) -> Result<Value> {
        let items = self.doc(a)?.tag_content(tag(a, "object", "generation")?).map_err(failed)?;
        let mut result = json!({"count":items.len()});
        result["content"] =
            Value::Array(items.into_iter().map(|piece| json!({"text":piece.text,"mcid":piece.mcid,"page":piece.page.map(|p|p+1)})).collect());
        Ok(result)
    }
    fn modify_tag(&mut self, a: &Args, edit: Edit) -> Result<Value> {
        let messages = self.apply_with_warnings(self.doc(a)?.id, edit)?;
        self.accessibility_tags(a).map(|data| with_warnings(data, messages))
    }
    pub(crate) fn accessibility_set_tag_property(&mut self, a: &Args) -> Result<Value> {
        let key = a.str("property")?;
        let property = TagProperty::from_id(key).ok_or_else(|| bad(format!("unknown tag property {key:?}")))?;
        let change = Edit::SetTagProperty { object: tag(a, "object", "generation")?, property, value: a.opt_str("value")?.map(String::from) };
        self.modify_tag(a, change)
    }
    pub(crate) fn accessibility_mark_tag_artifact(&mut self, a: &Args) -> Result<Value> {
        self.modify_tag(a, Edit::MarkTagArtifact { object: tag(a, "object", "generation")? })
    }
    pub(crate) fn accessibility_layout_table_to_blocks(&mut self, a: &Args) -> Result<Value> {
        self.modify_tag(a, Edit::LayoutTableToBlocks { object: tag(a, "object", "generation")? })
    }
    pub(crate) fn accessibility_move_tag(&mut self, a: &Args) -> Result<Value> {
        let placement = match a.str("placement")? {
            "after" => TagPlacement::After,
            "before" => TagPlacement::Before,
            s => return Err(bad(format!("placement must be before or after, not {s:?}"))),
        };
        self.modify_tag(a, Edit::MoveTag { object: tag(a, "object", "generation")?, anchor: tag(a, "anchor", "anchor_generation")?, placement })
    }
    pub(crate) fn accessibility_mark_untagged_artifact(&mut self, a: &Args) -> Result<Value> {
        let pages = if a.get("pages").is_some() { self.pages(a, "pages")? } else { vec![] };
        let doc = self.doc(a)?;
        let plan = doc.untagged_artifacts(&pages).map_err(|e| failed(e.to_string()))?;
        let changed = plan.sequences > 0;
        let notes = if changed { self.apply_with_warnings(doc.id, Edit::MarkUntaggedArtifact { pages })? } else { vec![] };
        let mut out = json!({"notes":plan.notes,"items":plan.items,"sequences":plan.sequences,"changed":changed});
        out["pages"] = Value::Array(plan.marked.iter().map(|row| json!({"items":row.items,"sequences":row.sequences,"page":row.page+1})).collect());
        out["skipped"] = Value::Array(plan.skipped.iter().map(|row| json!({"reason":row.reason,"page":row.page+1})).collect());
        out["document"] = crate::summary(self.doc(a)?);
        Ok(with_warnings(out, notes))
    }
}
#[cfg(test)]
mod review_html_tests {
    use super::*;

    #[test]
    fn document_names_are_escaped_in_review_html() {
        let record = json!({
            "date": "2026-10-12",
            "before": { "name": "<script>alert('x')</script>.pdf", "sha256": "a", "summary": { "passed": 0, "failed": 1, "manual": 0, "skipped": 0 } },
            "after": { "name": "safe.pdf", "sha256": "b", "summary": { "passed": 1, "failed": 0, "manual": 0, "skipped": 0 } },
            "rules": [{ "rule": "primary-language", "before": { "status": "failed", "findings": 1 }, "after": { "status": "passed", "findings": 0 } }],
            "review_required": [],
            "note": "Review independently.",
        });
        let html = review_html(&record).unwrap();
        assert!(html.contains("&lt;script&gt;alert(&#39;x&#39;)&lt;/script&gt;.pdf"));
        assert!(!html.contains("<script>"));
    }
}
