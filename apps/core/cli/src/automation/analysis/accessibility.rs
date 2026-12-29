use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use lopdf::{Dictionary, Document, Object, ObjectId, content::Content, decode_text_string};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const LIMIT: usize = 10_000;
const SIDECAR_LIMIT: usize = 8 * 1024 * 1024;
const CATEGORIES: &[&str] = &[
    "document",
    "page_content",
    "forms",
    "alternate_text",
    "tables",
    "lists",
    "headings",
];

struct Rule(&'static str, &'static str, usize);
const RULES: &[Rule] = &[
    Rule("permission-flag", "Accessibility permission flag", 0),
    Rule("image-only", "Image-only PDF", 0),
    Rule("tagged-pdf", "Tagged PDF", 0),
    Rule("logical-reading-order", "Logical Reading Order", 0),
    Rule("primary-language", "Primary language", 0),
    Rule("title", "Title", 0),
    Rule("bookmarks", "Bookmarks", 0),
    Rule("color-contrast", "Color contrast", 0),
    Rule("tagged-content", "Tagged content", 1),
    Rule("tagged-annotations", "Tagged annotations", 1),
    Rule("tab-order", "Tab order", 1),
    Rule("character-encoding", "Character encoding", 1),
    Rule("tagged-multimedia", "Tagged multimedia", 1),
    Rule("screen-flicker", "Screen flicker", 1),
    Rule("scripts", "Scripts", 1),
    Rule("timed-responses", "Timed responses", 1),
    Rule("navigation-links", "Navigation links", 1),
    Rule("tagged-form-fields", "Tagged form fields", 2),
    Rule("field-descriptions", "Field descriptions", 2),
    Rule("figures-alt-text", "Figures alternate text", 3),
    Rule("nested-alt-text", "Nested alternate text", 3),
    Rule("alt-text-associated", "Associated with content", 3),
    Rule("alt-text-hides-annotation", "Hides annotation", 3),
    Rule(
        "other-elements-alt-text",
        "Other elements alternate text",
        3,
    ),
    Rule("table-rows", "Rows", 4),
    Rule("table-cells", "TH and TD", 4),
    Rule("table-headers", "Headers", 4),
    Rule("table-regularity", "Regularity", 4),
    Rule("table-summary", "Summary", 4),
    Rule("list-items", "List items", 5),
    Rule("lbl-lbody", "Lbl and LBody", 5),
    Rule("heading-nesting", "Appropriate nesting", 6),
];

pub(crate) fn names() -> &'static [&'static str] {
    &[
        "accessibility_check",
        "accessibility_figures",
        "accessibility_tags",
    ]
}

pub(crate) fn tools() -> Vec<Value> {
    let id = json!({"type":"integer","minimum":1});
    let offset = json!({"type":"integer","minimum":0});
    let flag = json!({"type":"boolean"});
    let path = json!({"type":"string"});
    let pages = json!({"type":"array","minItems":1,"items":id});
    let strings = json!({"type":"array","items":{"type":"string"}});
    let compare = json!({"before":id,"after":id,"path":path,"all":flag});
    let decisions = json!({"type":"array","items":{"type":"object","additionalProperties":false,
        "properties":{"rule":{"type":"string"},"page":id,"decision":{"type":"string","enum":["accepted","needs_work","skipped"]},"note":{"type":"string"}},
        "required":["rule","decision"]}});
    [
      ("accessibility_check","Inspect PDF accessibility evidence by rule.",true,Some("a11y.check"),json!(["doc"]),
       json!({"doc":id,"all":flag,"pages":pages,"rules":strings,"categories":{"type":"array","items":{"type":"string","enum":CATEGORIES}}})),
      ("accessibility_report","Write the current check evidence as an HTML report.",false,Some("a11y.report"),json!(["doc","path"]),
       json!({"doc":id,"all":flag,"pages":pages,"rules":strings,"categories":strings,"path":path})),
      ("accessibility_review_record","Compare two documents and save JSON evidence.",false,None,json!(["before","after","path"]),compare.clone()),
      ("accessibility_review_html","Compare two documents and save an HTML summary.",false,None,json!(["before","after","path"]),compare),
      ("accessibility_review_save","Write human review decisions tied to the current PDF bytes.",false,None,json!(["doc","path","decisions"]),
       json!({"doc":id,"path":path,"decisions":decisions,"replace":flag})),
      ("accessibility_review_load","Read review decisions for the currently opened PDF.",true,None,json!(["doc","path"]),
       json!({"doc":id,"path":path})),
      ("accessibility_figures","List tagged figures and alternate text.",true,Some("a11y.alt_text"),json!(["doc"]),
       json!({"doc":id})),
      ("accessibility_tags","List reachable tags in structure order.",true,Some("a11y.tags"),json!(["doc"]),
       json!({"doc":id,"limit":{"type":"integer","minimum":1,"maximum":1000},"offset":offset,"max_depth":offset,
           "types":strings,"pages":{"type":"array","items":id}})),
    ].into_iter().map(|(name,description,read_only,command,required,properties)|json!({
        "name":name,"description":description,"read_only":read_only,"command":command,
        "input_schema":{"type":"object","additionalProperties":false,"required":required,"properties":properties}
    })).collect()
}

pub(crate) struct Output {
    pub path: PathBuf,
    pub bytes: Option<Vec<u8>>,
    pub result: Value,
}
pub(crate) struct Version<'a> {
    pub pdf: &'a Document,
    pub bytes: &'a [u8],
    pub name: &'a str,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Selection {
    #[serde(rename = "doc")]
    _doc: Option<usize>,
    #[serde(default)]
    all: bool,
    pages: Option<Vec<u32>>,
    rules: Option<Vec<String>>,
    categories: Option<Vec<String>>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TagSelection {
    #[serde(rename = "doc")]
    _doc: usize,
    limit: Option<usize>,
    #[serde(default)]
    offset: usize,
    max_depth: Option<usize>,
    pages: Option<Vec<u32>>,
    types: Option<Vec<String>>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DocumentOnly {
    #[serde(rename = "doc")]
    _doc: usize,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviewLoad {
    #[serde(rename = "doc")]
    _doc: usize,
    path: PathBuf,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviewSave {
    #[serde(rename = "doc")]
    _doc: usize,
    path: PathBuf,
    decisions: Vec<Decision>,
    #[serde(default)]
    replace: bool,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Review {
    schema: u32,
    date: String,
    decisions: Vec<Decision>,
    pages: usize,
    sha256: String,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Decision {
    rule: String,
    decision: Choice,
    note: Option<String>,
    page: Option<u32>,
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Choice {
    Accepted,
    NeedsWork,
    Skipped,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Comparison {
    #[serde(rename = "before")]
    _before: usize,
    #[serde(rename = "after")]
    _after: usize,
    path: PathBuf,
    #[serde(default)]
    all: bool,
}

pub(crate) fn inspect(name: &str, pdf: &Document, args: Value) -> Result<Value, String> {
    match name {
        "accessibility_check" => check(pdf, &decode(args)?),
        "accessibility_tags" => tags(pdf, decode(args)?),
        "accessibility_figures" => {
            let _: DocumentOnly = decode(args)?;
            let tree = Tree::read(pdf)?;
            let figures: Vec<_> = tree
                .entries
                .into_iter()
                .filter(|t| t.mapped == "Figure")
                .map(|tag| {
                    json!({
                        "alt":tag.alt,"figure":tag.id.map(|id|id.0),"page":tag.page,"rect":null
                    })
                })
                .collect();
            Ok(json!({"count":figures.len(),"figures":figures}))
        }
        _ => Err(format!("unknown tool {name:?}")),
    }
}

pub(crate) fn sidecar(
    name: &str,
    pdf: &Document,
    bytes: &[u8],
    mut args: Value,
    read: impl Fn(&Path) -> Result<Option<Vec<u8>>, String>,
) -> Result<Output, String> {
    match name {
        "accessibility_report" => {
            let path = serde_json::from_value(
                args.as_object_mut()
                    .and_then(|values| values.remove("path"))
                    .ok_or("missing report path")?,
            )
            .map_err(|error| error.to_string())?;
            let report = check(pdf, &decode(args)?)?;
            let output = report_html("Accessibility review", &report);
            Ok(Output {
                path,
                bytes: Some(output),
                result: report,
            })
        }
        "accessibility_review_save" => {
            let args: ReviewSave = decode(args)?;
            let sha256 = hash(bytes);
            let pages = pdf.get_pages().len();
            validate_decisions(&args.decisions, pages)?;
            if let Some(existing) = read(&args.path)?
                && !args.replace
            {
                let review = read_review(&existing)?;
                if review.sha256 != sha256 {
                    return Err("review sidecar belongs to different PDF bytes; use replace to overwrite it".into());
                }
            }
            let review = Review {
                schema: 1,
                date: date()?,
                decisions: args.decisions,
                pages,
                sha256,
            };
            let bytes = pretty(&review)?;
            Ok(Output {
                path: args.path,
                bytes: Some(bytes),
                result: json!({"review":review}),
            })
        }
        "accessibility_review_load" => {
            let args: ReviewLoad = decode(args)?;
            let sidecar = read(&args.path)?.ok_or("review sidecar does not exist")?;
            let review = read_review(&sidecar)?;
            if review.sha256 != hash(bytes) {
                return Err("review sidecar belongs to different PDF bytes".into());
            }
            let pages = pdf.get_pages().len();
            if review.pages != pages {
                return Err("review page count does not match the open PDF".into());
            }
            validate_decisions(&review.decisions, pages)?;
            Ok(Output {
                path: args.path,
                bytes: None,
                result: json!({"review":review}),
            })
        }
        _ => Err(format!("unknown tool {name:?}")),
    }
}

pub(crate) fn compare(
    name: &str,
    before: Version<'_>,
    after: Version<'_>,
    args: Value,
) -> Result<Output, String> {
    let args: Comparison = decode(args)?;
    let selected = Selection {
        all: args.all,
        ..Default::default()
    };
    let prior = check(before.pdf, &selected)?;
    let current = check(after.pdf, &selected)?;
    let reference = |pdf: &Version<'_>, check: &Value| {
        json!({"name":pdf.name,"sha256":hash(pdf.bytes),"summary":{
            "failed":check["failed"],"manual":check["manual"],"passed":check["passed"],"skipped":check["skipped"]
        }})
    };
    let brief = |rule: &Value| json!({"findings":rule["findings"].as_array().map_or(0,Vec::len),"status":rule["status"]});
    let mut rules = Vec::new();
    let mut changed = Vec::new();
    let mut review = Vec::new();
    let old_results = prior["results"]
        .as_array()
        .ok_or("missing baseline accessibility results")?;
    let new_results = current["results"]
        .as_array()
        .ok_or("missing current accessibility results")?;
    for (old, new) in old_results.iter().zip(new_results) {
        let before = brief(old);
        let after = brief(new);
        let entry = json!({"rule":new["rule"],"before":before,"after":after});
        if before != after {
            changed.push(new["rule"].clone());
        }
        if matches!(after["status"].as_str(), Some("failed" | "manual")) {
            review.push(new["rule"].clone());
        }
        rules.push(entry);
    }
    let record = json!({"schema":1,"date":date()?,"before":reference(&before,&prior),"after":reference(&after,&current),
        "rules":rules,"changed":changed,"review_required":review,
        "note":"The automated results are evidence for review. Validate remaining issues and independently review the final document."});
    let bytes = if name == "accessibility_review_html" {
        report_html("Accessibility review comparison", &record)
    } else {
        pretty(&record)?
    };
    Ok(Output {
        path: args.path,
        bytes: Some(bytes),
        result: json!({"record":record}),
    })
}

fn decode<T: DeserializeOwned>(value: Value) -> Result<T, String> {
    serde_json::from_value(value).map_err(|error| error.to_string())
}

fn hash(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut output = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        let _ = write!(output, "{byte:02x}");
    }
    output
}

fn pretty(value: &impl Serialize) -> Result<Vec<u8>, String> {
    let mut bytes = serde_json::to_vec_pretty(value).map_err(|error| error.to_string())?;
    if bytes.len() > SIDECAR_LIMIT {
        return Err("review evidence exceeds the sidecar size limit".into());
    }
    bytes.push(b'\n');
    Ok(bytes)
}

fn read_review(bytes: &[u8]) -> Result<Review, String> {
    if bytes.len() > SIDECAR_LIMIT {
        return Err("review sidecar is too large".into());
    }
    let review: Review = serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
    if review.schema != 1 {
        return Err("unsupported review sidecar schema".into());
    }
    Ok(review)
}

fn validate_decisions(decisions: &[Decision], pages: usize) -> Result<(), String> {
    if decisions.len() > LIMIT {
        return Err("too many review decisions".into());
    }
    let mut seen = BTreeSet::new();
    for decision in decisions {
        if !RULES.iter().any(|rule| rule.0 == decision.rule) {
            return Err("decision has an unknown rule".into());
        }
        if decision
            .page
            .is_some_and(|page| page == 0 || page as usize > pages)
        {
            return Err("An accessibility decision refers to a missing page".into());
        }
        if !seen.insert((&decision.rule, decision.page)) {
            return Err("Choose one decision per accessibility rule on each page".into());
        }
    }
    Ok(())
}

fn date() -> Result<String, String> {
    use std::time::{SystemTime, UNIX_EPOCH};
    // Start the civil-era calculation in March, avoiding a leap-day special case.
    let days = i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_secs()
            / 86400,
    )
    .map_err(|e| e.to_string())?
        + 719468;
    let era = days.div_euclid(146097);
    let day = days.rem_euclid(146097);
    let year_in_era = (day - day / 1460 + day / 36524 - day / 146096) / 365;
    let ordinal = day - (365 * year_in_era + year_in_era / 4 - year_in_era / 100);
    let march_month = (5 * ordinal + 2) / 153;
    let month = if march_month < 10 {
        march_month + 3
    } else {
        march_month - 9
    };
    let year = year_in_era + era * 400 + i64::from(month <= 2);
    let day = ordinal - (153 * march_month + 2) / 5 + 1;
    Ok(format!("{year:04}-{month:02}-{day:02}"))
}

fn report_html(title: &str, value: &Value) -> Vec<u8> {
    let body = serde_json::to_string_pretty(value)
        .unwrap_or_default()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!("<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><title>{title}</title><h1>{title}</h1><p>Review the document manually before making accessibility claims.</p><pre>{body}</pre></html>\n").into_bytes()
}

struct Tag {
    id: Option<ObjectId>,
    parent: Option<ObjectId>,
    depth: usize,
    role: String,
    mapped: String,
    page: Option<u32>,
    alt: Option<String>,
    actual: Option<String>,
    language: Option<String>,
    title: Option<String>,
    scope: Option<String>,
    summary: Option<String>,
    has_content: bool,
}

struct Tree<'a> {
    pdf: &'a Document,
    pages: BTreeMap<ObjectId, u32>,
    entries: Vec<Tag>,
    roles: Option<&'a Dictionary>,
    visited: BTreeSet<ObjectId>,
    marked: BTreeSet<(u32, i64)>,
    budget: usize,
}

fn deref<'a>(pdf: &'a Document, value: &'a Object) -> Option<&'a Object> {
    match value {
        Object::Reference(id) => pdf.get_object(*id).ok(),
        _ => Some(value),
    }
}

fn entry<'a>(pdf: &'a Document, dictionary: &'a Dictionary, key: &[u8]) -> Option<&'a Object> {
    deref(pdf, dictionary.get(key).ok()?)
}

fn dict<'a>(pdf: &'a Document, dictionary: &'a Dictionary, key: &[u8]) -> Option<&'a Dictionary> {
    entry(pdf, dictionary, key)?.as_dict().ok()
}

fn string(pdf: &Document, dictionary: &Dictionary, key: &[u8]) -> Option<String> {
    decode_text_string(entry(pdf, dictionary, key)?).ok()
}

impl<'a> Tree<'a> {
    fn read(pdf: &'a Document) -> Result<Self, String> {
        let catalog = pdf.catalog().map_err(|e| e.to_string())?;
        let root = dict(pdf, catalog, b"StructTreeRoot");
        let mut tree = Self {
            pdf,
            pages: pdf
                .get_pages()
                .into_iter()
                .map(|(number, id)| (id, number))
                .collect(),
            entries: Vec::new(),
            roles: root.and_then(|root| dict(pdf, root, b"RoleMap")),
            visited: BTreeSet::new(),
            marked: BTreeSet::new(),
            budget: LIMIT,
        };
        if let Some(kids) = root.and_then(|root| root.get(b"K").ok()) {
            tree.walk(kids, None, None, 0, 0)?;
        }
        Ok(tree)
    }

    fn walk(
        &mut self,
        value: &Object,
        parent: Option<ObjectId>,
        page: Option<u32>,
        depth: usize,
        recursion: usize,
    ) -> Result<bool, String> {
        self.budget = self
            .budget
            .checked_sub(1)
            .ok_or("structure tree exceeds node limit")?;
        if recursion > 64 {
            return Err("structure tree exceeds depth limit".into());
        }
        let id = value.as_reference().ok();
        let Some(resolved) = deref(self.pdf, value) else {
            return Err("missing structure tree object".into());
        };
        if let Ok(children) = resolved.as_array() {
            let mut has_content = false;
            for child in children {
                has_content |= self.walk(child, parent, page, depth, recursion + 1)?;
            }
            return Ok(has_content);
        }
        if let Ok(mcid) = resolved.as_i64() {
            if let Some(page) = page
                && mcid >= 0
            {
                self.marked.insert((page, mcid));
            }
            return Ok(mcid >= 0);
        }
        let Ok(node) = resolved.as_dict() else {
            return Ok(false);
        };
        let page = node
            .get(b"Pg")
            .and_then(Object::as_reference)
            .ok()
            .and_then(|id| self.pages.get(&id).copied())
            .or(page);
        let Ok(role) = node.get(b"S").and_then(Object::as_name) else {
            if let Ok(kind) = node.get(b"Type").and_then(Object::as_name) {
                if kind == b"MCR"
                    && let Ok(mcid) = node.get(b"MCID").and_then(Object::as_i64)
                {
                    if let Some(page) = page
                        && mcid >= 0
                        && !node.has(b"Stm")
                    {
                        self.marked.insert((page, mcid));
                    }
                    return Ok(mcid >= 0);
                }
                return Ok(kind == b"OBJR" && node.has(b"Obj"));
            }
            return Ok(false);
        };
        if let Some(id) = id
            && !self.visited.insert(id)
        {
            return Err("structure tree repeats an element".into());
        }
        let role = String::from_utf8_lossy(role).into_owned();
        let mapped = self
            .roles
            .and_then(|roles| entry(self.pdf, roles, role.as_bytes()))
            .and_then(|item| item.as_name().ok())
            .map(|v| String::from_utf8_lossy(v).into_owned())
            .unwrap_or_else(|| role.clone());
        let mut attrs = Vec::new();
        if let Some(value) = entry(self.pdf, node, b"A") {
            if let Ok(array) = value.as_array() {
                attrs.extend(
                    array
                        .iter()
                        .filter_map(|item| deref(self.pdf, item)?.as_dict().ok())
                        .take(LIMIT),
                );
            } else if let Ok(dictionary) = value.as_dict() {
                attrs.push(dictionary);
            }
        }
        let index = self.entries.len();
        self.entries.push(Tag {
            has_content: false,
            id,
            parent,
            depth,
            page,
            role,
            mapped,
            alt: string(self.pdf, node, b"Alt"),
            actual: string(self.pdf, node, b"ActualText"),
            language: string(self.pdf, node, b"Lang"),
            title: string(self.pdf, node, b"T"),
            scope: attrs
                .iter()
                .find_map(|v| entry(self.pdf, v, b"Scope")?.as_name().ok())
                .map(|name| String::from_utf8_lossy(name).into_owned()),
            summary: attrs.iter().find_map(|v| string(self.pdf, v, b"Summary")),
        });
        let has_content = if let Ok(kids) = node.get(b"K") {
            self.walk(kids, id.or(parent), page, depth + 1, recursion + 1)?
        } else {
            false
        };
        self.entries[index].has_content = has_content;
        Ok(has_content)
    }
}

fn tags(pdf: &Document, args: TagSelection) -> Result<Value, String> {
    let limit = args.limit.unwrap_or(100);
    if !(1..=1000).contains(&limit) {
        return Err("limit must be between 1 and 1000".into());
    }
    let tree = Tree::read(pdf)?;
    let tags: Vec<_> = tree
        .entries
        .iter()
        .filter(|tag| {
            tag.id.is_some()
                && args.max_depth.is_none_or(|depth| tag.depth <= depth)
                && args
                    .pages
                    .as_ref()
                    .is_none_or(|pages| tag.page.is_some_and(|page| pages.contains(&page)))
                && args
                    .types
                    .as_ref()
                    .is_none_or(|types| types.contains(&tag.role))
        })
        .collect();
    let page: Vec<_> = tags
        .iter()
        .skip(args.offset)
        .take(limit)
        .filter_map(|tag| {
            let id = tag.id?;
            Some(json!({"object":id.0,"generation":id.1,"parent":tag.parent.map(|p|json!({"object":p.0,"generation":p.1})),"page":tag.page,
            "depth":tag.depth,"type":tag.role,"alternate_text":tag.alt,"actual_text":tag.actual,
            "language":tag.language,"title":tag.title,"scope":tag.scope,"summary":tag.summary}))
        })
        .collect();
    let end = args.offset.saturating_add(page.len());
    let next = (end < tags.len()).then_some(end);
    Ok(json!({"count":tags.len(),"next":next,"tags":page}))
}

fn finding(message: impl Into<String>, page: Option<u32>, id: Option<ObjectId>) -> Value {
    json!({"message":message.into(),"page":page,"object":id.map(|v|v.0),
        "object_generation":id.map(|v|v.1),"bbox_user_space":null})
}

fn check(pdf: &Document, selection: &Selection) -> Result<Value, String> {
    let catalog = pdf.catalog().map_err(|e| e.to_string())?;
    let pages = pdf.get_pages();
    if selection.pages.as_ref().is_some_and(|selected| {
        selected.is_empty() || selected.iter().any(|n| !pages.contains_key(n))
    }) {
        return Err("selected page is outside the document".into());
    }
    if let Some(rules) = &selection.rules
        && let Some(rule) = rules
            .iter()
            .find(|id| !RULES.iter().any(|rule| rule.0 == *id))
    {
        return Err(format!("unknown accessibility rule {rule:?}"));
    }
    if let Some(categories) = &selection.categories
        && let Some(category) = categories
            .iter()
            .find(|name| !CATEGORIES.contains(&name.as_str()))
    {
        return Err(format!("unknown accessibility category {category:?}"));
    }
    let mut summary = [0usize; 4];
    let mut results = Vec::with_capacity(RULES.len());
    let selected = |rule: &Rule| {
        selection
            .rules
            .as_ref()
            .is_none_or(|rules| rules.iter().any(|id| id == rule.0))
            && selection
                .categories
                .as_ref()
                .is_none_or(|categories| categories.iter().any(|name| name == CATEGORIES[rule.2]))
    };
    let tree = Tree::read(pdf);
    let tagged = dict(pdf, catalog, b"StructTreeRoot").is_some();
    let selected_pages: Vec<_> = pages
        .iter()
        .filter(|(n, _)| {
            selection
                .pages
                .as_ref()
                .is_none_or(|chosen| chosen.contains(n))
        })
        .collect();
    let mut contents_complete = true;
    let mut text_seen = false;
    let mut image_seen = false;
    let mut other_objects = false;
    let mut uncertain_encoding = false;
    let mut annotations = Vec::new();
    let mut annotation_complete = true;
    let mut unmarked = BTreeSet::new();
    for (&number, &id) in selected_pages {
        if let Ok(page) = pdf.get_dictionary(id)
            && let Some(raw) = entry(pdf, page, b"Annots")
        {
            if let Ok(list) = raw.as_array() {
                let remaining = LIMIT.saturating_sub(annotations.len());
                annotation_complete &= list.len() <= remaining;
                for item in list.iter().take(remaining) {
                    if let Some(annotation) =
                        deref(pdf, item).and_then(|object| object.as_dict().ok())
                    {
                        annotations.push((number, id, item.as_reference().ok(), annotation));
                    } else {
                        annotation_complete = false;
                    }
                }
            } else {
                annotation_complete = false;
            }
        }
        if let Some(content) = pdf
            .get_page_content_with_limit(id, 8 * 1024 * 1024)
            .ok()
            .and_then(|data| Content::decode(&data).ok())
        {
            let mut marks = Vec::new();
            for op in content.operations {
                match op.operator.as_str() {
                    "BMC" | "BDC" => {
                        let artifact = op.operands.first().and_then(|value| value.as_name().ok())
                            == Some(b"Artifact");
                        let mcid = op
                            .operands
                            .get(1)
                            .and_then(|value| value.as_dict().ok())
                            .and_then(|properties| properties.get(b"MCID").ok())
                            .and_then(|id| id.as_i64().ok());
                        let present = mcid.is_some_and(|mcid| {
                            tree.as_ref()
                                .is_ok_and(|tree| tree.marked.contains(&(number, mcid)))
                        });
                        if op
                            .operands
                            .get(1)
                            .is_some_and(|value| value.as_name().is_ok())
                        {
                            other_objects = true;
                        }
                        marks.push(artifact || present);
                    }
                    "EMC" => contents_complete &= marks.pop().is_some(),
                    _ => {}
                }
                if matches!(
                    op.operator.as_str(),
                    "Tj" | "TJ"
                        | "'"
                        | "\""
                        | "Do"
                        | "BI"
                        | "S"
                        | "s"
                        | "f"
                        | "F"
                        | "f*"
                        | "B"
                        | "B*"
                        | "b"
                        | "b*"
                        | "sh"
                ) && !marks.iter().any(|marked| *marked)
                {
                    unmarked.insert(number);
                }
                match op.operator.as_str() {
                    "Tj" | "TJ" | "'" | "\"" => {
                        text_seen = true;
                        uncertain_encoding |= op.operands.iter().any(non_ascii_operand);
                    }
                    "BI" => image_seen = true,
                    "Do" => {
                        let name = op.operands.first().and_then(|value| value.as_name().ok());
                        match name.and_then(|name| xobject_subtype(pdf, id, name)) {
                            Some(b"Image") => image_seen = true,
                            _ => other_objects = true,
                        }
                    }
                    _ => {}
                }
            }
            contents_complete &= marks.is_empty();
        } else {
            contents_complete = false;
        }
        if pdf.get_page_fonts(id).ok().is_none_or(|fonts| {
            fonts.values().any(|font| {
                font.get(b"Subtype").and_then(Object::as_name).ok() != Some(b"Type1")
                    || font.get(b"Encoding").is_ok()
            })
        }) {
            uncertain_encoding = true;
        }
    }
    let has_forms = dict(pdf, catalog, b"AcroForm")
        .and_then(|form| entry(pdf, form, b"Fields"))
        .is_some_and(|fields| fields.as_array().is_ok_and(|fields| !fields.is_empty()))
        || annotations
            .iter()
            .any(|(_, _, _, a)| subtype(a) == Some(b"Widget"));
    let missing = |message: &str| finding(message, None, None);
    for rule in RULES {
        let mut findings = Vec::new();
        let mut manual = false;
        let mut skipped = !selected(rule);
        if !skipped {
            match rule.0 {
                "permission-flag" => {
                    if pdf.trailer.has(b"Encrypt") {
                        manual = true;
                    }
                }
                "image-only" => {
                    if !contents_complete || other_objects && !text_seen {
                        manual = true;
                    } else if image_seen && !text_seen {
                        findings.push(missing(
                            "The document contains images but no extractable text",
                        ));
                    }
                }
                "tagged-pdf" => {
                    if !tagged {
                        findings.push(missing("The PDF catalog does not define a structure tree"));
                    }
                    if dict(pdf, catalog, b"MarkInfo")
                        .and_then(|mark| entry(pdf, mark, b"Marked"))
                        .and_then(|value| value.as_bool().ok())
                        != Some(true)
                    {
                        findings.push(missing(
                            "Set the Marked flag in the document’s MarkInfo dictionary",
                        ));
                    }
                }
                "primary-language" => {
                    if string(pdf, catalog, b"Lang").is_none_or(|lang| lang.trim().is_empty()) {
                        findings.push(missing("The PDF catalog is missing a primary language"));
                    }
                }
                "title" => {
                    if dict(pdf, &pdf.trailer, b"Info")
                        .and_then(|info| string(pdf, info, b"Title"))
                        .is_none_or(|title| title.trim().is_empty())
                    {
                        findings.push(missing(
                            "The document information dictionary is missing a title",
                        ));
                    }
                    if dict(pdf, catalog, b"ViewerPreferences")
                        .and_then(|prefs| entry(pdf, prefs, b"DisplayDocTitle"))
                        .and_then(|value| value.as_bool().ok())
                        != Some(true)
                    {
                        findings.push(missing("DisplayDocTitle is off in the viewer preferences"));
                    }
                }
                "bookmarks" => {
                    if pages.len() >= 21
                        && dict(pdf, catalog, b"Outlines")
                            .is_none_or(|outlines| !outlines.has(b"First"))
                    {
                        findings.push(missing("The document has no bookmarks"));
                    }
                }
                "color-contrast" => {
                    skipped = !selection.all
                        && selection
                            .rules
                            .as_ref()
                            .is_none_or(|r| !r.iter().any(|r| r == "color-contrast"));
                    manual = !skipped;
                }
                "tagged-content" => {
                    if !tagged {
                        findings.push(missing(
                            "Page content cannot be traced to tags without a structure tree",
                        ));
                    } else if tree.is_err() || !contents_complete || other_objects {
                        manual = true;
                    } else {
                        for &number in &unmarked {
                            findings.push(finding(
                                "Page contains content outside the structure tree",
                                Some(number),
                                None,
                            ));
                        }
                    }
                }
                "tagged-annotations" | "tagged-multimedia" => {
                    manual = !annotation_complete;
                    for &(number, _, id, annot) in &annotations {
                        let media = matches!(
                            subtype(annot),
                            Some(b"Screen" | b"Movie" | b"Sound" | b"RichMedia" | b"3D")
                        );
                        let applicable = if rule.0 == "tagged-multimedia" {
                            media
                        } else {
                            subtype(annot) != Some(b"Popup")
                        };
                        if applicable {
                            if annot
                                .get(b"StructParent")
                                .and_then(Object::as_i64)
                                .ok()
                                .is_some_and(|parent| parent >= 0)
                            {
                                manual = true;
                            } else {
                                findings.push(finding(
                                    "Annotation has no structure parent",
                                    Some(number),
                                    id,
                                ));
                            }
                        }
                    }
                }
                "tab-order" => {
                    manual = !annotation_complete;
                    let mut seen = BTreeSet::new();
                    for &(number, page, _, annotation) in &annotations {
                        if matches!(subtype(annotation), Some(b"Link" | b"Widget"))
                            && seen.insert(number)
                            && pdf
                                .get_dictionary(page)
                                .ok()
                                .and_then(|v| v.get(b"Tabs").ok())
                                .and_then(|v| v.as_name().ok())
                                != Some(b"S")
                        {
                            findings.push(finding(
                                "Page does not use structure order for tabbing",
                                Some(number),
                                None,
                            ));
                        }
                    }
                }
                "character-encoding" => {
                    manual =
                        !contents_complete || other_objects || (text_seen && uncertain_encoding)
                }
                "tagged-form-fields" | "field-descriptions" => {
                    manual = has_forms || !annotation_complete
                }
                "logical-reading-order"
                | "screen-flicker"
                | "scripts"
                | "timed-responses"
                | "navigation-links" => manual = true,
                _ => match &tree {
                    Ok(tree) => {
                        let tags = tree.entries.iter().filter(|tag| {
                            selection.pages.as_ref().is_none_or(|pages| {
                                tag.page.is_none_or(|page| pages.contains(&page))
                            })
                        });
                        match rule.0 {
                            "figures-alt-text" => {
                                for tag in tags.filter(|tag| {
                                    tag.mapped == "Figure"
                                        && tag.alt.as_ref().is_none_or(|alt| alt.trim().is_empty())
                                }) {
                                    findings.push(finding(
                                        "Figure is missing alternate text",
                                        tag.page,
                                        tag.id,
                                    ));
                                }
                            }
                            "heading-nesting" => {
                                let mut level = 0;
                                for tag in tags {
                                    let Some(next) = tag
                                        .mapped
                                        .strip_prefix('H')
                                        .and_then(|n| n.parse::<u8>().ok())
                                        .filter(|n| (1..=6).contains(n))
                                    else {
                                        continue;
                                    };
                                    if next > level + 1 {
                                        findings.push(finding(
                                            "Heading skips a level",
                                            tag.page,
                                            tag.id,
                                        ));
                                    }
                                    level = next;
                                }
                            }
                            "alt-text-associated" => {
                                for tag in tags.filter(|tag| tag.alt.is_some() && !tag.has_content)
                                {
                                    let location = tag.page.map_or_else(String::new, |page| {
                                        format!(" on page {page}")
                                    });
                                    findings.push(finding(format!("{} element{} has a description without associated content",tag.role,location),tag.page,tag.id));
                                }
                            }
                            "nested-alt-text" => {
                                let mut alternate_ancestors = Vec::new();
                                for tag in tags {
                                    while alternate_ancestors
                                        .last()
                                        .is_some_and(|depth| *depth >= tag.depth)
                                    {
                                        alternate_ancestors.pop();
                                    }
                                    if tag.alt.is_some() {
                                        if !alternate_ancestors.is_empty() {
                                            findings.push(finding("Alternate text is nested under another alternate description",tag.page,tag.id));
                                        }
                                        alternate_ancestors.push(tag.depth);
                                    }
                                }
                            }
                            "alt-text-hides-annotation" => {
                                manual = !annotations.is_empty()
                                    && tags.filter(|tag| tag.alt.is_some()).count() > 0
                            }
                            "other-elements-alt-text" => {
                                manual = tags
                                    .filter(|tag| {
                                        matches!(tag.mapped.as_str(), "Formula" | "Annot" | "Media")
                                    })
                                    .count()
                                    > 0
                            }
                            "table-rows" | "table-cells" | "table-headers" | "table-regularity"
                            | "table-summary" => {
                                manual = tags
                                    .filter(|tag| {
                                        matches!(tag.mapped.as_str(), "Table" | "TR" | "TH" | "TD")
                                    })
                                    .count()
                                    > 0
                            }
                            "list-items" | "lbl-lbody" => {
                                manual = tags
                                    .filter(|tag| {
                                        matches!(tag.mapped.as_str(), "L" | "LI" | "Lbl" | "LBody")
                                    })
                                    .count()
                                    > 0
                            }
                            _ => return Err(format!("missing accessibility rule {}", rule.0)),
                        }
                    }
                    Err(_) => manual = true,
                },
            }
        }
        let (index, status) = if skipped {
            (3, "skipped")
        } else if !findings.is_empty() {
            (0, "failed")
        } else if manual {
            (1, "manual")
        } else {
            (2, "passed")
        };
        summary[index] += 1;
        results.push(json!({"category":CATEGORIES[rule.2],"findings":findings,"name":rule.1,"rule":rule.0,"status":status}));
    }
    Ok(
        json!({"failed":summary[0],"manual":summary[1],"passed":summary[2],"skipped":summary[3],"results":results}),
    )
}

fn subtype(annotation: &Dictionary) -> Option<&[u8]> {
    annotation.get(b"Subtype").and_then(Object::as_name).ok()
}

fn non_ascii_operand(value: &Object) -> bool {
    match value {
        Object::String(bytes, _) => !bytes.is_ascii(),
        Object::Array(values) => values
            .iter()
            .any(|value| matches!(value,Object::String(bytes,_) if !bytes.is_ascii())),
        _ => false,
    }
}

fn xobject_subtype<'a>(pdf: &'a Document, page: ObjectId, name: &[u8]) -> Option<&'a [u8]> {
    let (direct, ids) = pdf.get_page_resources(page).ok()?;
    direct
        .into_iter()
        .chain(ids.into_iter().filter_map(|id| pdf.get_dictionary(id).ok()))
        .find_map(|resources| {
            let objects = dict(pdf, resources, b"XObject")?;
            entry(pdf, objects, name)?
                .as_stream()
                .ok()?
                .dict
                .get(b"Subtype")
                .ok()?
                .as_name()
                .ok()
        })
}
