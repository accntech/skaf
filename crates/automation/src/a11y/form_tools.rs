use super::{Args, Automation, Result, Value, failed, json, with_warnings, write_atomic};
use crate::printing::bad;
use baya_pdf_engine::{
    DocId, Document, Edit, FieldAction as Action, FieldTrigger, ScriptRun,
    js::{self, FieldFocus, JsOutput, Message, Outcome, Request},
};
fn request_json(request: &Request) -> Value {
    use Request::*;
    match request {
        SpawnTemplate { page, overlay, name, rename } => {
            json!({"page":page.saturating_add(1),"overlay":overlay,"spawn_template":name,"rename":rename})
        }
        SetTemplateHidden { name, hidden } => json!({"hidden":hidden,"template":name}),
        OpenAttachment { name, open } => json!({"open":open,"attachment":name}),
        FocusField { name, object_id } => json!({"field_id":object_id,"focus":name}),
        Focus(name) => json!({"focus":name}),
        GoToPage(page) => json!({"page":page.saturating_add(1)}),
        ShowPanel(panel) => json!({"panel":panel.id()}),
        OpenDoc(file) => json!({"open_doc":file}),
        Zoom(pct) => json!({"zoom":pct}),
        Highlight(enable) => json!({"highlight":enable}),
        Submit(url) => json!({"submit":url}),
        LaunchUrl(url) => json!({"url":url}),
        Reset(fields) => json!({"reset":fields}),
        Print => json!({"print":true}),
        SaveAs => json!({"save_as":true}),
        Beep => json!({"beep":true}),
    }
}
pub(crate) fn alert_json(msg: &Message) -> Value {
    json!({"title":msg.title,"buttons":msg.buttons.name(),"icon":msg.icon.name(),"message":msg.text})
}
pub(crate) fn js_output_json(log: &JsOutput) -> Value {
    let mut value = json!({"errors":log.errors,"console":log.console});
    value["requests"] = Value::Array(log.requests.iter().map(request_json).collect());
    value["alerts"] = Value::Array(log.alerts.iter().map(alert_json).collect());
    value
}
fn outcome((raw, extra): (Outcome, JsOutput), direct: bool) -> Value {
    let console: Vec<_> = raw.console.iter().chain(&extra.console).collect();
    let mut out = json!({"result":raw.result,"console":console,"error":raw.error});
    out["alerts"] = Value::Array(raw.alerts.iter().chain(&extra.alerts).map(alert_json).collect());
    out["requests"] = Value::Array(raw.requests.iter().chain(&extra.requests).map(request_json).collect());
    if direct {
        out["document_errors"] = json!(raw.doc_errors)
    }
    with_warnings(out, extra.errors)
}
fn answers(a: &Args) -> Result<Vec<Option<String>>> {
    let Some(v) = a.0.get("answers") else { return Ok(vec![]) };
    let list = v.as_array().filter(|items| items.len() <= 32).ok_or_else(|| bad("answers must be an array of at most 32 strings or null"))?;
    let mut replies = Vec::with_capacity(list.len());
    for item in list {
        if item.is_null() {
            replies.push(None);
            continue;
        }
        let reply = item.as_str().filter(|s| s.len() <= 4096).ok_or_else(|| bad("answers must contain strings or null"))?;
        replies.push(Some(reply.to_owned()));
    }
    Ok(replies)
}
fn field_id(a: &Args) -> Result<Option<u64>> {
    let Some(value) = a.0.get("field_id") else { return Ok(None) };
    match value.as_u64() {
        Some(n @ 0..=281474976710655) => Ok(Some(n)),
        _ => Err(bad("field_id must be an integer between 0 and 281474976710655")),
    }
}
fn widget(doc: &Document, a: &Args, name: &str, focus: bool) -> Result<(u64, usize)> {
    let requested = if focus { None } else { field_id(a)? };
    let field = doc.form.iter().find(|item| item.name == name && requested.is_none_or(|n| js::field_object_id(item.obj) == n)).ok_or_else(|| {
        let id = requested.map_or_else(String::new, |n| format!(" with field_id {n}"));
        failed(format!("there is no field named {name:?}{id} (see form_fields)"))
    })?;
    let n = field.widgets.len();
    if n == 0 {
        return Err(bad(format!("{name:?} has no widget{}", if focus { " to focus" } else { "" })));
    }
    let number = usize::try_from(a.opt_int("widget")?.unwrap_or(1))
        .ok()
        .filter(|i| (1..=n).contains(i))
        .ok_or_else(|| bad(format!("widget must be 1 to {n} for {name:?}")))?;
    Ok((js::field_object_id(field.obj), number - 1))
}
fn read_action(v: &Value) -> Result<(FieldTrigger, Action)> {
    let key = v["trigger"].as_str().unwrap_or_default();
    let trigger = FieldTrigger::from_id(key).ok_or_else(|| bad(format!("unknown trigger {key:?}")))?;
    let a = Args(v);
    let mut candidates = ["javascript", "url", "reset", "menu", "page", "show", "hide", "submit"].into_iter().filter(|k| a.get(k).is_some());
    let problem = || bad(format!("{key}: give one action (javascript, url, reset, menu, page, show, hide or submit)"));
    let k = candidates.next().ok_or_else(problem)?;
    if candidates.next().is_some() {
        return Err(problem());
    }
    let names = || a.strs(k).map(|v| v.into_iter().map(String::from).collect());
    let action = match k {
        "javascript" => Action::JavaScript(a.str(k)?.into()),
        "menu" => Action::Named(a.str(k)?.into()),
        "url" => Action::Uri(a.str(k)?.into()),
        "submit" => Action::Submit(a.str(k)?.into()),
        "reset" => Action::Reset(names()?),
        "hide" | "show" => Action::ShowHide { fields: names()?, hide: k == "hide" },
        "page" => Action::GoTo(v[k].as_u64().and_then(|p| p.checked_sub(1)).and_then(|p| usize::try_from(p).ok()).ok_or_else(problem)?),
        _ => return Err(problem()),
    };
    Ok((trigger, action))
}
impl Automation {
    pub(crate) fn js_run(&mut self, a: &Args) -> Result<Value> {
        let replies = answers(a)?;
        let id = self.doc(a)?.id;
        let target = field_id(a)?;
        let field = a.opt_str("field")?;
        let body = a.str("script")?;
        let result = self
            .session
            .with_own_js_output(id, |session| session.run_javascript_answers_target(id, body, field, target, &replies))
            .map_err(failed)?;
        Ok(outcome(result, true))
    }
    pub(crate) fn link_run_javascript(&mut self, a: &Args) -> Result<Value> {
        let offset =
            |key: &str| usize::try_from(a.int(key)?).ok().and_then(|n| n.checked_sub(1)).ok_or_else(|| bad(format!("{key} must be 1 or more")));
        let page = offset("page")?;
        let index = offset("index")?;
        let replies = answers(a)?;
        let doc = self.doc(a)?;
        let id = doc.id;
        if !doc.info.links.iter().any(|it| (it.page, it.index) == (page, index) && matches!(it.target, baya_pdf_render::LinkTarget::JavaScript(_))) {
            return Err(failed(format!("page {} has no JavaScript link {} (see link_list)", page + 1, index + 1)));
        }
        self.session.with_own_js_output(id, |api| api.run_link_javascript(id, page, index, &replies)).map(|r| outcome(r, false)).map_err(failed)
    }
    fn script_report(&mut self, id: DocId, run: ScriptRun) -> Value {
        self.renderers.remove(&id);
        let now = self.session.script_clock(id).unwrap_or_default();
        let mut data = js_output_json(&run.output);
        data["clock_ms"] = json!(now);
        data["layers"] = json!(run.layers);
        data["edited"] = json!(run.edited);
        data["next_timer_in_ms"] = json!(self.session.next_timer(id).map(|at| (at - now).max(0.)));
        data["pages"] = Value::Array(run.pages.iter().map(|p| json!(p + 1)).collect());
        data
    }
    pub(crate) fn js_page(&mut self, a: &Args) -> Result<Value> {
        let page = self.page(a)?;
        let id = self.doc(a)?.id;
        let time = self.session.script_clock(id).unwrap_or_default();
        let effects = self.session.show_page(id, page, time);
        Ok(self.script_report(id, effects))
    }
    pub(crate) fn js_advance(&mut self, a: &Args) -> Result<Value> {
        let ms = a.opt_num("ms")?.ok_or_else(|| bad("ms is required"))?;
        if !(0.0..=3600000.).contains(&ms) {
            return Err(bad("ms must be between 0 and 3600000"));
        }
        let id = self.doc(a)?.id;
        let initial = self.session.script_clock(id).unwrap_or_default();
        let end = initial + ms;
        let mut combined = ScriptRun::default();
        let mut pages = std::collections::HashSet::new();
        let mut finishing = false;
        let mut stopped = false;
        loop {
            let left = 6000usize.saturating_sub(combined.ran);
            let due = self.session.next_timer(id).filter(|t| *t <= end);
            let final_tick = finishing || left == 0 || due.is_none();
            let now = if final_tick {
                stopped = due.is_some();
                end
            } else {
                due.unwrap_or(end).max(initial)
            };
            let next = self.session.run_timers_at_most(id, now, left);
            combined.edited |= next.edited;
            combined.layers |= next.layers;
            combined.ran += next.ran;
            combined.output.append(next.output);
            combined.pages.extend(next.pages.into_iter().filter(|p| pages.insert(*p)));
            if final_tick {
                break;
            }
            finishing = next.ran == 0;
        }
        let count = combined.ran;
        let mut out = self.script_report(id, combined);
        out["ran"] = json!(count);
        out["stopped_early"] = json!(stopped);
        Ok(out)
    }

    pub(crate) fn js_enabled(&mut self, a: &Args) -> Result<Value> {
        let enabled = a.opt_bool("enabled")?.unwrap_or_else(|| self.session.javascript());
        if enabled != self.session.javascript() {
            self.session.set_javascript(enabled)
        }
        Ok(json!({"enabled":self.session.javascript()}))
    }
    pub(crate) fn js_document_scripts(&self, a: &Args) -> Result<Value> {
        let mut scripts = vec![];
        for (label, body) in self.doc(a)?.document_scripts() {
            scripts.push(json!({"script":body,"name":label}))
        }
        Ok(json!({"scripts":scripts}))
    }
    pub(crate) fn js_set_document_script(&mut self, a: &Args) -> Result<Value> {
        let id = self.doc(a)?.id;
        let script = a.opt_str("script")?.map(String::from);
        let warnings = self.apply_with_warnings(id, Edit::SetDocumentScript { name: a.str("name")?.to_owned(), script })?;
        self.js_document_scripts(a).map(|data| with_warnings(data, warnings))
    }
    pub(crate) fn form_set_script(&mut self, a: &Args) -> Result<Value> {
        let name = a.str("field")?;
        let event = a.str("event")?;
        let id = self.doc(a)?.id;
        let change = Edit::SetFieldScript { event: event.into(), name: name.into(), script: a.opt_str("script")?.map(String::from) };
        let (_, log) = self.session.with_own_js_output(id, |api| api.apply(id, change)).map_err(failed)?;
        Ok(json!({"console":log.console,"errors":log.errors,"event":event,"field":name}))
    }
    pub(crate) fn form_focus(&mut self, a: &Args) -> Result<Value> {
        let name = a.str("field")?;
        let doc = self.doc(a)?;
        let id = doc.id;
        let key = a.str("event")?;
        let event = match key {
            "exit" => FieldFocus::Exit,
            "enter" => FieldFocus::Enter,
            _ => return Err(bad(format!("event must be enter or exit, not {key:?}"))),
        };
        let (_, index) = widget(doc, a, name, true)?;
        let changed = self.session.field_focus(id, name, index, event).map_err(failed)?;
        let mut data = js_output_json(&self.session.take_js_output(id));
        data["changed"] = json!(changed);
        Ok(data)
    }
    pub(crate) fn js_event(&mut self, a: &Args) -> Result<Value> {
        let doc = self.doc(a)?;
        let key = a.str("event")?;
        let name = a.str("field")?;
        let trigger = FieldTrigger::from_id(key)
            .ok_or_else(|| bad(format!("event must be mouse_enter, mouse_exit, mouse_down, mouse_up, on_focus or on_blur, not {key:?}")))?;
        let id = doc.id;
        let (object, at) = widget(doc, a, name, false)?;
        let (ran, log) = self.session.with_own_js_output(id, |api| api.field_trigger_target(id, name, Some(object), at, trigger)).map_err(failed)?;
        let mut report = js_output_json(&log);
        report["changed"] = json!(ran);
        Ok(report)
    }
    pub(crate) fn form_merge_data(&mut self, a: &Args) -> Result<Value> {
        let out = self.resolve(a.str("path")?, true)?;
        let files = a
            .strs("paths")?
            .into_iter()
            .map(|name| {
                let source = self.resolve(name, false)?;
                let data = crate::read_input_bytes(&source).map_err(|e| failed(format!("{name}: {e}")))?;
                Ok((name.to_owned(), data))
            })
            .collect::<Result<Vec<_>>>()?;
        let (content, labels) = baya_pdf_engine::merge_data_files_with_columns(&files).map_err(failed)?;
        write_atomic(&out, content.as_bytes())?;
        Ok(json!({"columns":labels,"rows":files.len(),"path":out.to_string_lossy()}))
    }
    pub(crate) fn form_detect_fields(&mut self, a: &Args) -> Result<Value> {
        use baya_pdf_engine::detect::Kind;
        let id = self.doc(a)?.id;
        let pages = a.get("pages").map(|_| self.pages(a, "pages")).transpose()?.unwrap_or_default();
        let mut rows = vec![];
        for (page, candidate) in self.session.detect_fields(id, &pages) {
            let kind = match &candidate.kind {
                Kind::CheckBox => "checkbox",
                Kind::Signature => "signature",
                Kind::Radio { .. } => "radio",
                Kind::Text | Kind::Comb { .. } => "text",
            };
            let rect = candidate.rect.map(|x| (x * 100.).round() / 100.);
            let mut field = json!({"rect":rect,"name":candidate.name,"kind":kind,"page":page+1});
            match candidate.kind {
                Kind::Comb { cells } => field["comb"] = json!(cells),
                Kind::Radio { export } => field["export"] = json!(export),
                _ => {}
            }
            rows.push(field)
        }
        let warnings = if a.opt_bool("add")? != Some(false) && !rows.is_empty() {
            self.session.with_own_js_output(id, |s| s.auto_detect_fields(id, &pages)).map_err(failed)?.1.errors
        } else {
            vec![]
        };
        Ok(with_warnings(json!({"fields":rows}), warnings))
    }
    pub(crate) fn form_actions(&self, a: &Args) -> Result<Value> {
        let name = a.str("field")?;
        let mut rows = vec![];
        for (event, action) in self.doc(a)?.field_actions(name).iter() {
            let (key, content) = match action {
                Action::GoTo(page) => ("page", json!(page + 1)),
                Action::ShowHide { fields, hide } => (if *hide { "hide" } else { "show" }, json!(fields)),
                Action::JavaScript(code) => ("javascript", json!(code)),
                Action::Uri(url) => ("url", json!(url)),
                Action::Named(tag) => ("menu", json!(tag)),
                Action::Submit(dst) => ("submit", json!(dst)),
                Action::Reset(list) => ("reset", json!(list)),
                Action::Other(raw) => ("other", json!(raw)),
            };
            let mut row = json!({"trigger":event.id()});
            row[key] = content;
            rows.push(row)
        }
        Ok(json!({"actions":rows,"field":name}))
    }
    pub(crate) fn form_set_actions(&mut self, a: &Args) -> Result<Value> {
        let rows = a.0["actions"].as_array().ok_or_else(|| bad("actions must be an array"))?;
        let props = baya_pdf_engine::FieldProps { actions: Some(rows.iter().map(read_action).collect::<Result<_>>()?), ..Default::default() };
        let edit = Edit::SetFieldProps { name: a.str("field")?.to_owned(), props: Box::new(props) };
        let errors = self.apply_with_warnings(self.doc(a)?.id, edit)?;
        self.form_actions(a).map(|data| with_warnings(data, errors))
    }
}
