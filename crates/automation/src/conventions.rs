use crate::{Args, Automation, Content, Result, ToolError, failed, info, rendered_content, tools};
use baya_pdf_engine::commands;
use baya_pdf_render::{RenderRequest, RequestKind};
use serde_json::{Value, json};
pub(crate) const MAX_BATCH_STEPS: usize = 1000;
fn invalid(message: impl Into<String>) -> ToolError {
    ToolError::InvalidArgs(message.into())
}
fn no_tool_for(id: &str) -> ToolError {
    let what = if commands::command(id).is_some() {
        format!("command {id:?} has no headless tool; see command_list")
    } else if let Some(t) = tools::find(id) {
        let hint = match t.command {
            None => "call it directly (command ids are in command_list)".into(),
            Some(cmd) => format!("use the command id {cmd:?}, or call the tool directly"),
        };
        format!("{id:?} is a tool, not a command id; {hint}")
    } else {
        format!("unknown command id {id:?}; see command_list")
    };
    failed(what)
}
fn warnings(content: &mut Vec<Content>, added: Vec<Value>) {
    if added.is_empty() {
        return;
    }
    for item in content.iter_mut() {
        if let Content::Json(Value::Object(map)) = item {
            let entry = map.entry("warnings").or_insert_with(|| Value::Array(vec![]));
            if let Value::Array(old) = entry {
                old.extend(added)
            } else {
                let mut list = vec![entry.take()];
                list.extend(added);
                *entry = Value::Array(list)
            }
            return;
        }
    }
    content.push(Content::Json(json!({"warnings":added})))
}
impl Automation {
    pub(crate) fn command_run(&mut self, args: &Args) -> Result<Vec<Content>> {
        let id = args.str("id")?;
        let name = tools::tool_for_command(id).ok_or_else(|| no_tool_for(id))?;
        let t = tools::find(name).ok_or_else(|| failed("command tool is unavailable"))?;
        let schema = t.input_schema["properties"].as_object().ok_or_else(|| failed("tool has no parameter schema"))?;
        let empty = Value::Object(Default::default());
        let input = args.get("params").filter(|v| !v.is_null()).unwrap_or(&empty);
        let params = input.as_object().ok_or_else(|| invalid("params must be an object"))?;
        if let Some(k) = tools::command_needs(id)
            && input[k].is_null()
        {
            return Err(invalid(format!("{id} needs params.{k} (see {name})")));
        }
        let mut notes = Vec::new();
        let clean = if params.keys().all(|k| schema.contains_key(k)) {
            None
        } else {
            let keys = schema.keys().map(String::as_str).collect::<Vec<_>>().join(", ");
            let mut fields = serde_json::Map::new();
            for (k, v) in params {
                if schema.contains_key(k) {
                    fields.insert(k.clone(), v.clone());
                } else {
                    notes.push(Value::String(format!("unknown param {k:?} for {id} (accepted: {keys})")))
                }
            }
            Some(Value::Object(fields))
        };
        let mut response = self.call(name, clean.as_ref().unwrap_or(input))?;
        warnings(&mut response, notes);
        Ok(response)
    }
    pub(crate) fn command_batch(&mut self, args: &Args) -> Result<Value> {
        let items = args.get("steps").and_then(Value::as_array).ok_or_else(|| invalid("steps must be an array"))?;
        let len = items.len();
        if len > MAX_BATCH_STEPS {
            return Err(invalid(format!("a batch has at most {MAX_BATCH_STEPS} steps ({len} given); split it")));
        }
        items.iter().try_for_each(|v| {
            Args(v).str("id")?;
            if v["params"].is_null() || v["params"].is_object() { Ok(()) } else { Err(invalid("step params must be an object")) }
        })?;
        let stop = args.opt_bool("stop_on_error")? != Some(false);
        let mut results = Vec::with_capacity(len);
        let mut failed = 0;
        for v in items {
            let response = match self.command_run(&Args(v)) {
                Err(err) => {
                    failed += 1;
                    json!({"ok":false,"error":err.to_string()})
                }
                Ok(data) => {
                    let result = data.into_iter().find_map(|c| if let Content::Json(v) = c { Some(v) } else { None });
                    json!({"ok":true,"result":result})
                }
            };
            results.push(response);
            if stop && failed > 0 {
                break;
            }
        }
        Ok(json!({"failed":failed,"results":results,"completed":results.len()-failed}))
    }
    pub(crate) fn doc_inspect(&self, a: &Args) -> Result<Value> {
        let boxes = Default::default();
        match a.opt_int("doc")? {
            Some(_) => Ok(info(self.doc(a)?, &boxes)),
            None => {
                let items: Value = self.session.docs().iter().map(|d| info(d, &boxes)).collect();
                Ok(json!({"documents":items}))
            }
        }
    }
    pub(crate) fn render_preview(&mut self, a: &Args) -> Result<Vec<Content>> {
        let doc = match (a.opt_int("doc")?, self.session.docs()) {
            (Some(_), _) => self.doc(a)?,
            (None, [d]) => d,
            _ => return Err(failed("give doc from doc_list (a single open document is selected automatically)")),
        };
        doc.check_copying().map_err(failed)?;
        let id = doc.id;
        let side = a.opt_int("max_side")?.unwrap_or(1024);
        if !(1..=4096).contains(&side) {
            return Err(invalid("max_side must be between 1 and 4096"));
        }
        let n = a.opt_int("page")?.unwrap_or(1);
        let page = usize::try_from(n).ok().and_then(|n| n.checked_sub(1)).ok_or_else(|| failed("page must be at least 1"))?;
        let p = doc.info.pages.get(page).ok_or_else(|| failed("page is out of range"))?;
        let longest = p.height.max(p.width);
        if longest <= 0. || !longest.is_finite() {
            return Err(failed("page has invalid dimensions"));
        }
        let request = RenderRequest { scale: (side as f32 / longest).min(1.), tag: 0, kind: RequestKind::Pixels, tile: None, preview: false, page };
        let image = self.renderer(id)?.render(request);
        match &image.error {
            Some(msg) => Err(failed(msg)),
            None => rendered_content(&image, page),
        }
    }
}
