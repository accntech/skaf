use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use lopdf::{Dictionary, Document, Object, ObjectId, text_string};
use lopdf::{decode_text_string, dictionary};
use rquickjs::{Context, Runtime};
use serde_json::{Value, json};

use super::registry::tool;
use super::{MAX_SCRIPT_BYTES, Session, SessionDocument, SessionEdit, document_id, get_document};

const TRIGGERS: [(&str, &str); 6] = [
    ("mouse_up", "U"),
    ("mouse_down", "D"),
    ("mouse_enter", "E"),
    ("mouse_exit", "X"),
    ("on_focus", "Fo"),
    ("on_blur", "Bl"),
];

pub(super) fn tools() -> Vec<Value> {
    let id = json!({"type":"integer","minimum":1});
    let field = json!({"type":"integer","minimum":0,"maximum":281474976710655_u64});
    let s = json!({"type":"string"});
    let strings = json!({"type":"array","items":s});
    let trigger = json!({"type":"string","enum":TRIGGERS.map(|e|e.0)});
    let answers =
        json!({"type":"array","maxItems":32,"items":{"type":["string","null"],"maxLength":4096}});
    let actions = json!({"type":"array","items":{"type":"object","required":["trigger"],"properties":{
        "trigger":trigger,"hide":strings,"show":strings,"reset":strings,"menu":s,"javascript":s,"page":id,"submit":s,"url":s}}});
    vec![
        tool(
            "js_enabled",
            "Inspect or opt into document scripting for this session.",
            false,
            None,
            &[],
            json!({"enabled":{"type":"boolean"}}),
        ),
        tool(
            "js_document_scripts",
            "Read the document’s named scripts without executing them.",
            true,
            Some("tools.document_js"),
            &["doc"],
            json!({"doc":id}),
        ),
        tool(
            "js_set_document_script",
            "Store a named script in the PDF catalog.",
            false,
            Some("tools.document_js"),
            &["doc", "name"],
            json!({"doc":id,"name":{"type":"string","minLength":1},"script":s}),
        ),
        tool(
            "js_run",
            "Evaluate a script in the selected document’s restricted runtime.",
            false,
            Some("tools.js_console"),
            &["doc", "script"],
            json!({"doc":id,"field":s,"field_id":field,"answers":answers,"script":s}),
        ),
        tool(
            "js_event",
            "Send an interaction to a field widget.",
            false,
            None,
            &["doc", "field", "event"],
            json!({"doc":id,"field":s,"event":{"type":"string","enum":["mouse_enter","mouse_exit","mouse_down","mouse_up","on_focus","on_blur"]},"field_id":field,"widget":id}),
        ),
        tool(
            "js_page",
            "Process a page change in this document.",
            false,
            None,
            &["doc", "page"],
            json!({"doc":id,"page":id}),
        ),
        tool(
            "js_advance",
            "Advance the document’s timer clock by a number of milliseconds.",
            false,
            None,
            &["doc", "ms"],
            json!({"doc":id,"ms":{"type":"number","minimum":0,"maximum":3600000}}),
        ),
        tool(
            "link_run_javascript",
            "Evaluate an explicitly selected link action.",
            false,
            None,
            &["doc", "page", "index"],
            json!({"doc":id,"page":id,"index":id,"answers":answers}),
        ),
        tool(
            "form_actions",
            "Show the triggers and actions attached to a field.",
            true,
            Some("form.prepare"),
            &["doc", "field"],
            json!({"doc":id,"field":s}),
        ),
        tool(
            "form_set_actions",
            "Replace widget actions on a field.",
            false,
            Some("form.prepare"),
            &["doc", "field", "actions"],
            json!({"doc":id,"field":s,"actions":actions}),
        ),
        tool(
            "form_set_script",
            "Assign or remove a script for a form event.",
            false,
            Some("form.prepare"),
            &["doc", "field", "event"],
            json!({"doc":id,"field":s,"event":{"type":"string","enum":["keystroke","format","validate","calculate","mouse_up"]},"script":s}),
        ),
    ]
}

fn lookup<'a>(pdf: &'a Document, d: &'a Dictionary, key: &[u8]) -> Option<&'a Object> {
    d.get(key)
        .ok()
        .and_then(|o| pdf.dereference(o).ok())
        .map(|(_, v)| v)
}
fn sub(pdf: &Document, d: &Dictionary, key: &[u8]) -> Result<Dictionary, String> {
    if !d.has(key) {
        return Ok(Dictionary::new());
    }
    lookup(pdf, d, key)
        .and_then(|o| o.as_dict().ok())
        .cloned()
        .ok_or_else(|| "invalid PDF dictionary".into())
}
fn string(v: &Object) -> Result<String, String> {
    if let Ok(stream) = v.as_stream() {
        let bytes = stream.get_plain_content().map_err(|e| e.to_string())?;
        if bytes.len() > MAX_SCRIPT_BYTES as usize {
            return Err("script exceeds limit".into());
        }
        return String::from_utf8(bytes).map_err(|e| e.to_string());
    }
    decode_text_string(v).map_err(|e| e.to_string())
}
fn code(pdf: &Document, action: &Dictionary) -> Result<String, String> {
    if action.get(b"S").and_then(Object::as_name).ok() != Some(b"JavaScript") {
        return Err("expected a JavaScript action".into());
    }
    string(lookup(pdf, action, b"JS").ok_or("script missing")?)
}
fn script(s: &str) -> Object {
    dictionary! {"S"=>"JavaScript","JS"=>text_string(s)}.into()
}

fn scripts(pdf: &Document) -> Result<BTreeMap<String, String>, String> {
    let names = sub(pdf, pdf.catalog().map_err(|e| e.to_string())?, b"Names")?;
    let mut queue = vec![sub(pdf, &names, b"JavaScript")?];
    let mut result = BTreeMap::new();
    let mut size = 0;
    let mut nodes = 0;
    while let Some(node) = queue.pop() {
        nodes += 1;
        if nodes > 1024 {
            return Err("excessive script name tree".into());
        }
        if let Some(kids) = lookup(pdf, &node, b"Kids") {
            for kid in kids.as_array().map_err(|e| e.to_string())? {
                if nodes + queue.len() >= 1024 {
                    return Err("excessive script name tree".into());
                }
                queue.push(
                    pdf.dereference(kid)
                        .and_then(|(_, v)| v.as_dict())
                        .map_err(|e| e.to_string())?
                        .clone(),
                )
            }
        }
        if let Some(entries) = lookup(pdf, &node, b"Names") {
            let (pairs, tail) = entries
                .as_array()
                .map_err(|e| e.to_string())?
                .as_chunks::<2>();
            if !tail.is_empty() {
                return Err("unpaired script name".into());
            }
            for [name, value] in pairs {
                let name = string(name)?;
                let source = code(
                    pdf,
                    pdf.dereference(value)
                        .and_then(|(_, v)| v.as_dict())
                        .map_err(|e| e.to_string())?,
                )?;
                size += name.len() + source.len();
                if size > MAX_SCRIPT_BYTES as usize || result.insert(name, source).is_some() {
                    return Err("invalid or oversized script list".into());
                }
            }
        }
    }
    Ok(result)
}
pub(super) struct Change {
    label: &'static str,
    entries: Vec<(ObjectId, Dictionary, Dictionary)>,
}
impl Change {
    pub(super) fn label(&self) -> &str {
        self.label
    }
    pub(super) fn apply(&self, pdf: &mut Document, forward: bool) -> Result<(), String> {
        for (id, old, new) in &self.entries {
            *pdf.get_dictionary_mut(*id).map_err(|e| e.to_string())? =
                if forward { new } else { old }.clone();
        }
        Ok(())
    }
}
fn named(item: &mut SessionDocument, args: &Value, write: bool) -> Result<Value, String> {
    let pdf = &item.pdf;
    let mut list = scripts(pdf)?;
    if write {
        let name = args["name"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("missing script name")?;
        if let Some(text) = args.get("script") {
            list.insert(
                name.to_owned(),
                text.as_str().ok_or("invalid script")?.to_owned(),
            );
        } else if list.remove(name).is_none() {
            return Err("no such script".into());
        }
        let id = pdf
            .trailer
            .get(b"Root")
            .and_then(Object::as_reference)
            .map_err(|e| e.to_string())?;
        let before = pdf.catalog().map_err(|e| e.to_string())?.clone();
        let mut after = before.clone();
        let mut names = sub(pdf, &before, b"Names")?;
        if list.is_empty() {
            names.remove(b"JavaScript");
        } else {
            let values: Vec<Object> = list
                .iter()
                .flat_map(|(n, s)| [text_string(n), script(s)])
                .collect();
            names.set("JavaScript", dictionary! {"Names"=>values});
        }
        after.set("Names", names);
        let edit = Change {
            label: "Edit document JavaScript",
            entries: vec![(id, before, after)],
        };
        edit.apply(&mut item.pdf, true)?;
        item.record_applied(SessionEdit::Scripts(edit));
        item.vm.reset();
    }
    Ok(
        json!({"scripts":list.into_iter().map(|(name,script)|json!({"name":name,"script":script})).collect::<Vec<_>>()}),
    )
}

struct Engine {
    context: Context,
    deadline: Rc<Cell<Instant>>,
}
impl Engine {
    fn new() -> Result<Self, String> {
        let rt = Runtime::new().map_err(|e| e.to_string())?;
        rt.set_memory_limit(32 * 1024 * 1024);
        rt.set_max_stack_size(512 * 1024);
        let deadline = Rc::new(Cell::new(Instant::now() + Duration::from_secs(1)));
        let stop = deadline.clone();
        rt.set_interrupt_handler(Some(Box::new(move || Instant::now() > stop.get())));
        let context = Context::full(&rt).map_err(|e| e.to_string())?;
        context
            .with(|ctx| ctx.eval::<(), _>(include_str!("runtime.js")))
            .map_err(|e| e.to_string())?;
        Ok(Self { context, deadline })
    }
    fn dispatch(&self, request: Value) -> Result<Value, String> {
        self.deadline
            .set(Instant::now() + Duration::from_millis(350));
        let raw = request.to_string();
        if raw.len() > 4 * 1024 * 1024 {
            return Err("script input exceeds limit".into());
        }
        let output: String = self
            .context
            .with(|ctx| {
                let f: rquickjs::Function = ctx.globals().get("dispatchPdfEvent")?;
                f.call((raw,))
            })
            .map_err(|e| format!("script runtime interrupted or failed: {e}"))?;
        if output.len() > 4 * 1024 * 1024 {
            return Err("script result exceeds limit".into());
        }
        serde_json::from_str(&output).map_err(|e| e.to_string())
    }
}
#[derive(Default)]
pub(super) struct State {
    realm: Realm,
    clock: f64,
    page: PagePresence,
}

#[derive(Default)]
enum Realm {
    #[default]
    Cold,
    Resident(Engine),
}

#[derive(Clone, Copy, Default)]
enum PagePresence {
    #[default]
    Outside,
    On(u32),
}

impl PagePresence {
    fn number(self) -> Option<u32> {
        match self {
            Self::Outside => None,
            Self::On(page) => Some(page),
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(super) enum Policy {
    #[default]
    Disabled,
    Enabled,
}

impl Policy {
    pub(super) fn enabled(self) -> bool {
        matches!(self, Self::Enabled)
    }
}

impl State {
    pub(super) fn reset(&mut self) {
        self.realm = Realm::Cold;
        self.page = PagePresence::Outside;
    }

    fn start_if_cold(&mut self, pdf: &Document) -> Result<Vec<String>, String> {
        match self.realm {
            Realm::Resident(_) => Ok(Vec::new()),
            Realm::Cold => {
                let startup = scripts(pdf)?.into_values().collect();
                self.realm = Realm::Resident(Engine::new()?);
                Ok(startup)
            }
        }
    }

    fn dispatch(&mut self, request: Value) -> Result<Value, String> {
        let Realm::Resident(engine) = &self.realm else {
            return Err("the document script runtime is unavailable".into());
        };
        engine.dispatch(request).inspect_err(|_| self.reset())
    }
}
fn encode_action(pdf: &Document, arg: &Value) -> Result<Object, String> {
    let options = arg.as_object().ok_or("action object required")?;
    if options.len() != 2 {
        return Err("each trigger requires exactly one action".into());
    }
    for key in ["javascript", "menu", "url", "submit"] {
        if let Some(text) = arg[key].as_str() {
            return Ok(match key {
                "javascript" => script(text),
                "menu" => {
                    dictionary! {"S"=>"Named","N"=>Object::Name(text.as_bytes().into())}.into()
                }
                "url" => dictionary! {"S"=>"URI","URI"=>text_string(text)}.into(),
                _ => dictionary! {"S"=>"SubmitForm","F"=>text_string(text)}.into(),
            });
        }
    }
    if let Some(page) = arg["page"].as_u64() {
        let page = u32::try_from(page).map_err(|_| "invalid page")?;
        let id = *pdf.get_pages().get(&page).ok_or("page not found")?;
        return Ok(dictionary! {"S"=>"GoTo","D"=>vec![Object::Reference(id),"Fit".into()]}.into());
    }
    for key in ["hide", "show", "reset"] {
        if let Some(fields) = arg[key].as_array() {
            let names = fields
                .iter()
                .map(|f| f.as_str().map(text_string).ok_or("invalid field name"))
                .collect::<Result<Vec<_>, _>>()?;
            return Ok(if key == "reset" {
                dictionary! {"S"=>"ResetForm","Fields"=>names}
            } else {
                dictionary! {"S"=>"Hide","T"=>names,"H"=>key=="hide"}
            }
            .into());
        }
    }
    Err("unknown field action".into())
}
fn read_actions(pdf: &Document, widget: &Dictionary) -> Result<Vec<Value>, String> {
    let aa = sub(pdf, widget, b"AA")?;
    let mut actions = Vec::new();
    for (name, key) in TRIGGERS {
        let Some(object) = lookup(pdf, &aa, key.as_bytes()).or_else(|| {
            if key == "U" {
                lookup(pdf, widget, b"A")
            } else {
                None
            }
        }) else {
            continue;
        };
        let d = object.as_dict().map_err(|e| e.to_string())?;
        let mut result = json!({"trigger":name});
        let get = |k: &[u8]| lookup(pdf, d, k).ok_or("invalid widget action");
        match d
            .get(b"S")
            .and_then(Object::as_name)
            .map_err(|e| e.to_string())?
        {
            b"JavaScript" => result["javascript"] = json!(code(pdf, d)?),
            b"Named" => {
                result["menu"] = json!(String::from_utf8_lossy(
                    get(b"N")?.as_name().map_err(|e| e.to_string())?
                ))
            }
            b"URI" => result["url"] = json!(string(get(b"URI")?)?),
            b"SubmitForm" => result["submit"] = json!(string(get(b"F")?)?),
            b"GoTo" => {
                let target = get(b"D")?
                    .as_array()
                    .ok()
                    .and_then(|a| a.first())
                    .and_then(|o| o.as_reference().ok())
                    .ok_or("unknown widget destination")?;
                result["page"] = json!(
                    pdf.get_pages()
                        .into_iter()
                        .find(|(_, id)| *id == target)
                        .ok_or("missing target page")?
                        .0
                )
            }
            b"Hide" | b"ResetForm" => {
                let reset = d.get(b"S").and_then(Object::as_name).ok() == Some(b"ResetForm");
                let key = if reset {
                    "reset"
                } else if d.get(b"H").and_then(Object::as_bool).unwrap_or(true) {
                    "hide"
                } else {
                    "show"
                };
                let fields = get(if reset { b"Fields" } else { b"T" })?;
                let list = fields
                    .as_array()
                    .map(|a| a.as_slice())
                    .unwrap_or_else(|_| std::slice::from_ref(fields));
                result[key] = json!(list.iter().map(string).collect::<Result<Vec<_>, _>>()?)
            }
            _ => return Err("unsupported PDF widget action".into()),
        }
        actions.push(result)
    }
    Ok(actions)
}
fn field_actions(item: &mut SessionDocument, tool: &str, args: &Value) -> Result<Value, String> {
    let name = args["field"].as_str().ok_or("field name required")?;
    let (field, widgets) = crate::automation::forms::widget_ids(&item.pdf, name, None)?;
    let widget = *widgets.first().ok_or("no field widget")?;
    let script_event = if tool == "form_set_script" {
        Some(match args["event"].as_str() {
            Some("format") => "F",
            Some("validate") => "V",
            Some("calculate") => "C",
            Some("keystroke") => "K",
            Some("mouse_up") => "U",
            _ => return Err("invalid field script event".into()),
        })
    } else {
        None
    };
    if tool != "form_actions" {
        let mut edit = Change {
            label: "Change field properties",
            entries: Vec::new(),
        };
        let ids = if script_event.is_some_and(|k| k != "U") {
            vec![field]
        } else {
            widgets
        };
        for id in ids {
            let old = item
                .pdf
                .get_dictionary(id)
                .map_err(|e| e.to_string())?
                .clone();
            let mut new = old.clone();
            let mut aa = sub(&item.pdf, &old, b"AA")?;
            if let Some(key) = script_event {
                if key == "U" {
                    new.remove(b"A");
                }
                aa.remove(key.as_bytes());
                if let Some(raw) = args.get("script") {
                    aa.set(key, script(raw.as_str().ok_or("invalid script value")?));
                }
            } else {
                new.remove(b"A");
                for (_, key) in TRIGGERS {
                    aa.remove(key.as_bytes());
                }
                for entry in args["actions"]
                    .as_array()
                    .ok_or("expected a list of actions")?
                {
                    let key = TRIGGERS
                        .iter()
                        .find(|(n, _)| entry["trigger"] == *n)
                        .ok_or("invalid trigger")?
                        .1;
                    if !aa.has(key.as_bytes()) {
                        aa.set(key, encode_action(&item.pdf, entry)?);
                    }
                }
            }
            if aa.is_empty() {
                new.remove(b"AA");
            } else {
                new.set("AA", aa);
            }
            edit.entries.push((id, old, new));
        }
        edit.apply(&mut item.pdf, true)?;
        item.record_applied(SessionEdit::Scripts(edit));
    }
    if script_event.is_some() {
        return Ok(json!({"field":name,"event":args["event"],"errors":[],"console":[]}));
    }
    Ok(
        json!({"field":name,"actions":read_actions(&item.pdf,item.pdf.get_dictionary(widget).map_err(|e|e.to_string())?)?}),
    )
}

fn event_sources(
    pdf: &Document,
    state: &State,
    tool: &str,
    args: &Value,
) -> Result<Vec<String>, String> {
    let mut result = Vec::new();
    let event = args["event"].as_str();
    if let Some(field) = args["field"].as_str() {
        let (_, widgets) =
            crate::automation::forms::widget_ids(pdf, field, args["field_id"].as_u64())?;
        let n = args["widget"].as_u64().unwrap_or(1);
        let selected = widgets
            .get(n.checked_sub(1).ok_or("expected a widget number")? as usize)
            .ok_or("unknown widget")?;
        if tool == "js_event" {
            if !TRIGGERS.iter().any(|(n, _)| Some(*n) == event) {
                return Err("invalid form event".into());
            }
            for action in read_actions(
                pdf,
                pdf.get_dictionary(*selected).map_err(|e| e.to_string())?,
            )? {
                if action["trigger"] == args["event"] {
                    result.push(
                        action["javascript"]
                            .as_str()
                            .ok_or("non-script widget action is unsupported")?
                            .to_owned(),
                    );
                }
            }
        }
    } else if tool == "js_event" || args.get("field_id").is_some() {
        return Err("field required".into());
    }
    match tool {
        "js_run" => result.push(args["script"].as_str().ok_or("script required")?.to_owned()),
        "js_page" | "link_run_javascript" => {
            let n = page_number(args)?;
            let pages = pdf.get_pages();
            let page = |n| {
                pdf.get_dictionary(*pages.get(&n).ok_or("invalid page")?)
                    .map_err(|e| e.to_string())
            };
            let current = page(n)?;
            if tool == "js_page" {
                let previous = state.page.number();
                if previous != Some(n) {
                    for (p, key) in [(previous, b"C"), (Some(n), b"O")] {
                        if let Some(p) = p {
                            let aa = sub(pdf, page(p)?, b"AA")?;
                            if aa.has(key) {
                                result.push(code(pdf, &sub(pdf, &aa, key)?)?);
                            }
                        }
                    }
                }
            } else {
                let ordinal = args["index"]
                    .as_u64()
                    .and_then(|v| v.checked_sub(1))
                    .ok_or("missing link index")?;
                let link = lookup(pdf, current, b"Annots")
                    .and_then(|v| v.as_array().ok())
                    .and_then(|a| a.get(ordinal as usize))
                    .and_then(|o| pdf.dereference(o).ok()?.1.as_dict().ok())
                    .filter(|d| d.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Link"))
                    .ok_or("missing link")?;
                result.push(code(pdf, &sub(pdf, link, b"A")?)?)
            }
        }
        _ => {}
    }
    Ok(result)
}
fn page_number(args: &Value) -> Result<u32, String> {
    args["page"]
        .as_u64()
        .and_then(|n| n.try_into().ok())
        .ok_or_else(|| "invalid page number".into())
}

pub(super) fn run_batch(pdf: &mut Document, source: &str, enabled: bool) -> Result<(), String> {
    if !enabled {
        return Err("JavaScript is turned off".into());
    }
    let fields = crate::automation::forms::list(pdf)?;
    let request = json!({
        "args":{},"fields":fields,"start":0.0,"end":0.0,"advance":false,
        "pages":pdf.get_pages().len(),"startup":[],"scripts":[source]
    });
    let mut reply = Engine::new()?.dispatch(request)?;
    if let Some(error) = reply["error"].as_str() {
        return Err(error.to_owned());
    }
    if reply["values"]
        .as_object()
        .is_some_and(|values| !values.is_empty())
    {
        crate::automation::forms::change(
            "form_fill",
            pdf,
            json!({"doc":1,"values":reply["values"].take()}),
        )?;
    }
    Ok(())
}
pub(super) fn run(tool: &str, args: Value, session: &mut Session) -> Result<Value, String> {
    let definition = tools()
        .into_iter()
        .find(|v| v["name"] == tool)
        .ok_or("unknown script command")?;
    let properties = &definition["input_schema"]["properties"];
    if args
        .as_object()
        .is_none_or(|map| map.keys().any(|k| properties.get(k).is_none()))
    {
        return Err("invalid script argument".into());
    }
    if tool == "js_enabled" {
        if let Some(enabled) = args.get("enabled") {
            session.js_policy = match enabled.as_bool().ok_or("enabled must be boolean")? {
                true => Policy::Enabled,
                false => {
                    for item in session.documents.values_mut() {
                        item.vm.reset();
                    }
                    Policy::Disabled
                }
            };
        }
        return Ok(json!({"enabled":session.js_policy.enabled()}));
    }
    let id = document_id(tool, &args)?;
    let item = get_document(&mut session.documents, id)?;
    item.allow_document_access()?;
    match tool {
        "js_document_scripts" | "js_set_document_script" => {
            return named(item, &args, tool == "js_set_document_script");
        }
        "form_actions" | "form_set_actions" | "form_set_script" => {
            return field_actions(item, tool, &args);
        }
        "js_run" | "link_run_javascript" if !session.js_policy.enabled() => {
            return Err("JavaScript is turned off".into());
        }
        _ => {}
    }
    if let Some(answers) = args.get("answers") {
        let answers = answers.as_array().ok_or("invalid answers")?;
        if answers.len() > 32
            || answers
                .iter()
                .any(|a| !a.is_null() && a.as_str().is_none_or(|s| s.len() > 4096))
        {
            return Err("invalid or excessive script answers".into());
        }
    }
    let delta = if tool == "js_advance" {
        args["ms"]
            .as_f64()
            .filter(|n| (0.0..=3600000.).contains(n))
            .ok_or("invalid timer duration")?
    } else {
        0.
    };
    let end = item.vm.clock + delta;
    let sources = event_sources(&item.pdf, &item.vm, tool, &args)?;
    let mut reply = if session.js_policy.enabled() {
        let startup = item.vm.start_if_cold(&item.pdf)?;
        let fields = crate::automation::forms::list(&item.pdf)?;
        let request = json!({"args":args,"fields":fields,"start":item.vm.clock,"end":end,"advance":tool=="js_advance","pages":item.pdf.get_pages().len(),"startup":startup,"scripts":sources});
        item.vm.dispatch(request)?
    } else {
        json!({"errors":[],"alerts":[],"console":[],"requests":[],"ran":0,"stopped_early":false})
    };
    let edited = reply["values"].as_object().is_some_and(|m| !m.is_empty());
    if edited {
        let (_, edit) = crate::automation::forms::change(
            "form_fill",
            &mut item.pdf,
            json!({"doc":id,"values":reply["values"].take()}),
        )?;
        item.record_applied(SessionEdit::ScriptFill(edit));
    }
    if tool == "js_page" {
        item.vm.page = PagePresence::On(page_number(&args)?)
    }
    item.vm.clock = end;
    let mut result =
        json!({"alerts":reply["alerts"],"console":reply["console"],"requests":reply["requests"]});
    let keys: &[&str] = match tool {
        "js_run" | "link_run_javascript" => &["result", "error", "document_errors"],
        "js_event" => {
            result["changed"] = json!(edited);
            &["errors"]
        }
        _ => {
            result["clock_ms"] = json!(end);
            result["edited"] = json!(edited);
            result["layers"] = json!(false);
            result["pages"] = json!([]);
            if tool == "js_advance" {
                &["errors", "ran", "next_timer_in_ms", "stopped_early"]
            } else {
                &["errors", "next_timer_in_ms"]
            }
        }
    };
    for key in keys {
        result[key] = reply[*key].take()
    }
    Ok(result)
}
