use crate::{Args, Automation, Result, ToolError, failed};
use baya_pdf_engine::{DocId, Edit, OutlineNode};
use serde_json::{Value, json};

/// Deepest nesting a bookmark tree may have (the listing reaches 33 levels).
const MAX_DEPTH: usize = 33;

/// The keys a node may have: the ones [`node_json`] writes.
const NODE_KEYS: [&str; 8] = ["title", "page", "view", "color", "bold", "italic", "open", "children"];

const VIEW_TYPES: &str = "view type must be XYZ (3 values: left, top, zoom), Fit, FitB (none), FitH, FitV, FitBH, FitBV (1) or FitR (4)";

use baya_pdf_engine::{MAX_IMPORT_BOOKMARKS, OutlineTree};
impl Automation {
    fn branch(&self, id: DocId, a: &Args) -> Result<OutlineTree> {
        let path = a.opt_path("path")?.unwrap_or_default();
        let tree = self
            .session
            .outline_tree(id, &path)
            .ok_or_else(|| failed(format!("document {} is not open, or its bookmarks can't be read for editing", id.0)))?;
        tree.map_err(|e| {
            if matches!(e, baya_pdf_organize::OutlineError::NoSuchBookmark(_)) {
                failed(format!("there is no bookmark at {:?}", display_path(&path)))
            } else {
                failed(e)
            }
        })
    }
    pub(crate) fn bookmark_export(&self, a: &Args) -> Result<Value> {
        let tree = self.branch(self.doc(a)?.id, a)?;
        let mut answer = json!({});
        answer["bookmarks"] = encode(&tree.nodes);
        if tree.truncated {
            answer["truncated"] = Value::Bool(true)
        }
        if let Some(dest) = a.opt_str("out")? {
            let path = self.resolve(dest, true)?;
            crate::write_atomic(&path, &serde_json::to_vec_pretty(&answer).map_err(failed)?)?;
            answer["path"] = json!(path)
        }
        answer["truncated"] = Value::Bool(tree.truncated);
        Ok(answer)
    }
    pub(crate) fn bookmark_copy(&mut self, a: &Args) -> Result<Value> {
        let n = u64::try_from(a.int("from")?).map_err(|_| ToolError::InvalidArgs("from must be positive".into()))?;
        let tree = self.branch(DocId(n), a)?;
        self.install_tree(a, tree.nodes, tree.truncated)
    }
    pub(crate) fn bookmark_import(&mut self, a: &Args) -> Result<Value> {
        let input: Value;
        let (rows, cut) = if let Some(file) = a.opt_str("file")?.filter(|_| a.get("bookmarks").is_none()) {
            let source = self.resolve(file, false)?;
            input = serde_json::from_slice(&crate::read_input(&source)?).map_err(|e| failed(format!("not a bookmark file: {e}")))?;
            let rows = input.get("bookmarks").ok_or_else(|| failed("not a bookmark file: it has no \"bookmarks\" list"))?;
            (rows, input["truncated"] == true)
        } else if let Some(list) = a.get("bookmarks").filter(|_| a.get("file").is_none()) {
            (list, false)
        } else {
            return Err(ToolError::InvalidArgs("give either bookmarks or file".into()));
        };
        let nodes = Decoder { path: Vec::with_capacity(MAX_DEPTH), remaining: MAX_IMPORT_BOOKMARKS }.list(rows)?;
        self.install_tree(a, nodes, cut)
    }
    fn install_tree(&mut self, a: &Args, bookmarks: Vec<OutlineNode>, cut: bool) -> Result<Value> {
        let index = a.opt_int("position")?.and_then(|v| usize::try_from(v.saturating_sub(1).max(0)).ok()).unwrap_or(usize::MAX);
        let missed = baya_pdf_engine::outline_unmapped(&bookmarks, self.doc(a)?.info.pages.len());
        let command = Edit::ImportBookmarks {
            index,
            bookmarks,
            replace: a.opt_bool("replace")? == Some(true),
            parent: a.opt_path("parent")?.unwrap_or_default(),
        };
        let mut result = self.apply(a, command)?;
        result["truncated"] = Value::Bool(cut);
        result["unmapped"] = Value::Array(missed.iter().map(|path| json!(display_path(path))).collect());
        Ok(result)
    }
    pub(crate) fn bookmark_suggest(&self, a: &Args) -> Result<Value> {
        use baya_pdf_engine::suggest_outline::OutlineSource;
        let document = self.doc_to_copy(a)?;
        let plan = document.suggest_outline().ok_or_else(|| failed(format!("document {} can't be read for editing", document.id.0)))?;
        let from = if matches!(plan.source, OutlineSource::Structure) { "structure" } else { "layout" };
        let mut result =
            json!({"pages_read":plan.pages_read,"pages":plan.pages,"headings":plan.entries.len(),"truncated":plan.truncated,"source":from});
        result["bookmarks"] = encode(&plan.tree());
        if plan.entries.is_empty() {
            result["note"] = json!(
                "no headings found: the text may be in one style; text_styles lists the styles, and bookmark_from_text_styles makes bookmarks from chosen ones"
            )
        }
        Ok(result)
    }
}
fn display_path(path: &[usize]) -> Vec<usize> {
    path.iter().map(|n| n.saturating_add(1)).collect()
}
fn encode(nodes: &[OutlineNode]) -> Value {
    Value::Array(nodes.iter().map(node_json).collect())
}
fn node_json(n: &OutlineNode) -> Value {
    let mut row = json!({"open":n.open,"page":n.page.map(|i|i.saturating_add(1)),"title":n.title});
    for (key, yes) in [("bold", n.bold), ("italic", n.italic)] {
        if yes {
            row[key] = Value::Bool(true)
        }
    }
    if let Some(rgb) = n.color {
        row["color"] = json!(rgb)
    }
    if let Some((mode, coords)) = &n.view {
        row["view"] = json!({"values":coords,"type":String::from_utf8_lossy(mode)})
    }
    if !n.children.is_empty() {
        row["children"] = encode(&n.children)
    }
    row
}
struct Decoder {
    path: Vec<usize>,
    remaining: usize,
}
impl Decoder {
    fn invalid(&self, what: impl std::fmt::Display) -> ToolError {
        let prefix = if self.path.is_empty() { "bookmarks".to_owned() } else { format!("bookmark {:?}", self.path) };
        ToolError::InvalidArgs(format!("{prefix}: {what}"))
    }
    fn list(&mut self, v: &Value) -> Result<Vec<OutlineNode>> {
        let values = v.as_array().ok_or_else(|| self.invalid("children must be a list of bookmarks"))?;
        if values.is_empty() {
            return Ok(vec![]);
        }
        if self.path.len() >= MAX_DEPTH {
            return Err(self.invalid(format!("bookmarks may nest at most {MAX_DEPTH} levels deep")));
        }
        self.remaining = self
            .remaining
            .checked_sub(values.len())
            .ok_or_else(|| ToolError::InvalidArgs(format!("at most {MAX_IMPORT_BOOKMARKS} bookmarks can be imported at once")))?;
        let mut result = Vec::with_capacity(values.len());
        for (i, child) in values.iter().enumerate() {
            self.path.push(i + 1);
            result.push(self.node(child)?);
            self.path.pop();
        }
        Ok(result)
    }
    fn node(&mut self, v: &Value) -> Result<OutlineNode> {
        let obj = v.as_object().ok_or_else(|| self.invalid("must be an object"))?;
        for k in obj.keys() {
            if !NODE_KEYS.contains(&k.as_str()) {
                return Err(self.invalid(format!("unknown key {k:?} (a bookmark has {})", NODE_KEYS.join(", "))));
            }
        }
        let a = Args(v);
        let title = a.str("title").map_err(|_| self.invalid("needs a title"))?.into();
        let page = a
            .get("page")
            .map(|n| {
                n.as_u64().and_then(|p| p.checked_sub(1)).and_then(|i| usize::try_from(i).ok()).ok_or_else(|| self.invalid("page must be 1 or more"))
            })
            .transpose()?;
        let error = || self.invalid("color must be [r, g, b], each from 0 to 1");
        let color = if let Some(rgb) = a.nums::<3>("color").map_err(|_| error())? {
            if !rgb.iter().all(|v| (0.0..=1.0).contains(v)) {
                return Err(error());
            }
            Some(rgb.map(|c| c as f32))
        } else {
            None
        };
        let flag = |k| {
            a.opt_bool(k).map_err(|e| {
                self.invalid(match e {
                    ToolError::InvalidArgs(s) => s,
                    other => other.to_string(),
                })
            })
        };
        let (bold, italic, open) = (flag("bold")? == Some(true), flag("italic")? == Some(true), flag("open")? != Some(false));
        let view = a.get("view").map(|view| self.destination(&Args(view))).transpose()?;
        let children = if let Some(rows) = a.get("children") { self.list(rows)? } else { vec![] };
        Ok(OutlineNode { title, page, view, children, bold, italic, open, color })
    }
    fn destination(&self, a: &Args) -> Result<(Vec<u8>, Vec<Option<f64>>)> {
        let mode = a.str("type").map_err(|_| self.invalid("view needs a type such as XYZ or Fit"))?;
        let count = baya_pdf_engine::outline_view_arity(mode.as_bytes()).ok_or_else(|| self.invalid(VIEW_TYPES))?;
        let mut args = Vec::with_capacity(count);
        if let Some(v) = a.get("values") {
            let values =
                v.as_array().filter(|arr| arr.len() <= 4).ok_or_else(|| self.invalid("view values must be a list of at most 4 numbers or nulls"))?;
            for item in values {
                let n = if item.is_null() { None } else { Some(item.as_f64().ok_or_else(|| self.invalid("view values must be numbers or null"))?) };
                args.push(n)
            }
        }
        if args.len() != count {
            return Err(self.invalid(format!("a {mode} view takes {count} values (numbers, or null to keep the reader's)")));
        }
        if mode == "FitR" && args.contains(&None) {
            return Err(self.invalid("a FitR view needs all four values: left, bottom, right, top"));
        }
        Ok((mode.as_bytes().into(), args))
    }
}
