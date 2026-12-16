use super::globals::{event_object, install};
use super::host::{Host, Shared, host, text};
use super::model::{DocInfo, Event, FieldState, Limits, Outcome};
use super::{Arc, Context, HostHooks, JsNativeError, JsObject, JsResult, JsString, JsValue, NativeFunction, Realm, RefCell, Source, js_string};

/// Longest script, in bytes.
pub(crate) const MAX_SCRIPT_BYTES: usize = 256 * 1024;

/// Largest width or precision accepted by `util.printf`.
pub(crate) const MAX_PRINTF_WIDTH_PRECISION: usize = 4096;

/// Longest `util.printf` output, in bytes.
pub(crate) const MAX_PRINTF_OUTPUT_BYTES: usize = 1 << 20;

/// Longest array read item by item (`resetForm`, a field's `value` or colours). A sparse array's
/// length costs the script nothing but the host one string per item; real lists are tiny.
pub(crate) const MAX_ARRAY_LENGTH: u64 = 1 << 20;

/// Maximum calculated field scripts evaluated by `calculateNow()` during one JavaScript run.
pub(crate) const MAX_CALCULATE_STEPS: usize = 4096;

// The retained document realm also bounds the chains boa's parser descends without brackets
// (`preflight`); bracket, prefix and conditional limits are the nesting guard's.
use crate::nesting::{MAX_BRACKET_DEPTH, MAX_CONDITIONALS, MAX_PREFIX_RUN};

/// Longest active arrow-function chain across the currently open bracket levels.
const MAX_ARROW_FUNCTIONS: usize = 256;

/// Assignment and exponentiation associate right-to-left without increasing bracket depth.
/// Bound active chains, rather than the total operators in independent statements.
const MAX_RIGHT_ASSOCIATIVE_OPERATORS: usize = 4096;

/// The script thread's stack.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const SCRIPT_STACK: usize = 1 << 30;

/// Persistent document-worker stack, bounded separately from transient legacy runners.
/// Parser/compiler boundary and hostile-input regressions run through the real worker.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const DOCUMENT_WORKER_STACK: usize = 64 << 20;

mod preflight;

/// Why `source` is refused, if it is: too long, or nested deeper than any form needs, which
/// would overflow the stack in boa's parser ([`crate::nesting`]), or with an arrow-function or
/// right-associative chain longer than the document worker takes ([`preflight`]).
pub(crate) fn refuse(source: &str) -> Option<String> {
    if source.len() > MAX_SCRIPT_BYTES {
        return Some(format!("the script is too long ({} KiB; the limit is {} KiB)", source.len() / 1024, MAX_SCRIPT_BYTES / 1024));
    }
    if crate::nesting::too_deep(source) {
        return Some("the script is nested too deeply to run safely".to_string());
    }
    // The bracket guard understands hashbangs. Begin the operator scanner
    // at the first line terminator, preserving its newline context.
    let code = if source.starts_with("#!") {
        let end = source.find(['\n', '\r', '\u{2028}', '\u{2029}']).unwrap_or(source.len());
        &source[end..]
    } else {
        source
    };
    preflight::refuse(code)
}

/// Run `script` for `event`, after the document-level scripts (`doc_scripts`, which define the
/// functions field scripts call), with the form's `fields`.
pub fn run(script: &str, event: &Event, doc: &DocInfo, fields: &[FieldState], doc_scripts: &[String], limits: Limits) -> Outcome {
    run_shared(script, event, doc, Arc::new(fields.to_vec()), doc_scripts, limits)
}

/// Like [`run`], sharing an immutable initial field snapshot. Scripts still get a fresh
/// context; the first field write copies the snapshot, so neither the caller nor another
/// script can observe uncommitted writes. Read-only calculations avoid copying the whole form.
pub fn run_shared(script: &str, event: &Event, doc: &DocInfo, fields: Arc<Vec<FieldState>>, doc_scripts: &[String], limits: Limits) -> Outcome {
    run_shared_calculations(script, event, doc, fields, doc_scripts, &[], limits)
}

/// Like [`run_shared`], with the document's ordered calculated fields available to
/// `calculateNow()` while this context is running. Each tuple contains the target
/// position in `fields` and its source; the engine resolves positions by PDF object identity.
pub fn run_shared_calculations(
    script: &str,
    event: &Event,
    doc: &DocInfo,
    fields: Arc<Vec<FieldState>>,
    doc_scripts: &[String],
    calculations: &[(usize, String)],
    limits: Limits,
) -> Outcome {
    let evaluate = || run_shared_here(script, event, doc, fields, doc_scripts, calculations, limits);
    #[cfg(target_arch = "wasm32")]
    {
        evaluate()
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let english = crate::format::printd_english();
        std::thread::scope(|scope| {
            let worker = std::thread::Builder::new().name("baya-pdf-js".into()).stack_size(SCRIPT_STACK);
            worker
                .spawn_scoped(scope, || crate::format::with_english_printd(english, evaluate))
                .map_err(|e| format!("the script engine could not start: {e}"))
                .and_then(|thread| thread.join().map_err(|_| String::from("the script stopped with an internal error")))
                .unwrap_or_else(|why| Outcome {
                    rc: true,
                    value: event.value.clone(),
                    change: event.change.clone(),
                    error: Some(why),
                    ..Default::default()
                })
        })
    }
}

/// Run a snapshot in a fresh context on the calling thread, skipping document scripts that fail source preflight.
pub(crate) fn run_shared_here(
    script: &str,
    event: &Event,
    doc: &DocInfo,
    fields: Arc<Vec<FieldState>>,
    doc_scripts: &[String],
    calculations: &[(usize, String)],
    limits: Limits,
) -> Outcome {
    let failed = |why: String| Outcome { rc: true, value: event.value.clone(), change: event.change.clone(), error: Some(why), ..Default::default() };
    if let Some(why) = refuse(script) {
        return failed(why);
    }
    // A document script too long or too deeply nested to run safely is skipped and reported,
    // as one that throws is; the others and the script still run (#3940).
    let checked = CheckedScripts::new(doc_scripts);
    run_here(
        script,
        event,
        doc,
        fields,
        ScriptSetup {
            doc_scripts: &checked.ready,
            skipped: &checked.skipped,
            calculations,
            initialize: true,
            reset_calls: 0,
            calculation_evaluations: 0,
            calculation_limit_exceeded: false,
            call: None,
        },
        limits,
    )
}

pub(crate) struct CheckedScripts<'a> {
    pub(crate) ready: Vec<(usize, &'a str)>,
    pub(crate) skipped: Vec<(usize, String)>,
}
impl<'a> CheckedScripts<'a> {
    pub(crate) fn new(scripts: &'a [String]) -> Self {
        let mut checked = Self { ready: Vec::new(), skipped: Vec::new() };
        for (i, source) in scripts.iter().enumerate() {
            match refuse(source) {
                Some(reason) => checked.skipped.push((i, reason)),
                None => checked.ready.push((i, source)),
            }
        }
        checked
    }
}

/// Host hooks that refuse to compile code from strings (`eval`, `Function` and its generator
/// and async kin). Such code is built at run time, so it never passed [`refuse`], and boa's
/// recursive parser would overflow the stack on a deeply nested one.
pub(crate) struct NoCodeFromStrings;

impl HostHooks for NoCodeFromStrings {
    fn ensure_can_compile_strings(&self, _: Realm, _: &[JsString], _: &JsString, _: bool, _: &mut Context) -> JsResult<()> {
        Err(JsNativeError::typ().with_message("scripts can't compile code from strings (eval, Function)").into())
    }
}

/// Host hooks that hold code compiled from strings to the checks a script passes ([`refuse`]),
/// for runners that start the script itself through `eval`.
pub(crate) struct CheckedCodeFromStrings;

impl HostHooks for CheckedCodeFromStrings {
    fn ensure_can_compile_strings(&self, _: Realm, parameters: &[JsString], body: &JsString, _: bool, _: &mut Context) -> JsResult<()> {
        let too_long = || JsNativeError::range().with_message("the code is too long to compile");
        let units = parameters
            .iter()
            .try_fold(body.len(), |total, parameter| total.checked_add(parameter.len()).filter(|n| *n <= MAX_SCRIPT_BYTES))
            .ok_or_else(too_long)?;
        if units > MAX_SCRIPT_BYTES || parameters.len() > MAX_SCRIPT_BYTES {
            return Err(too_long().into());
        }
        let mut source = String::with_capacity(units.min(MAX_SCRIPT_BYTES));
        for (i, part) in parameters.iter().chain(std::iter::once(body)).enumerate() {
            if i == parameters.len() {
                source.push('\n');
            } else if i > 0 {
                source.push(',');
            }
            for scalar in char::decode_utf16(part.iter()) {
                let ch = scalar.unwrap_or(char::REPLACEMENT_CHARACTER);
                if ch.len_utf8() > MAX_SCRIPT_BYTES.saturating_sub(source.len()) {
                    return Err(too_long().into());
                }
                source.push(ch);
            }
        }
        if let Some(why) = refuse(&source) {
            return Err(JsNativeError::range().with_message(why).into());
        }
        Ok(())
    }
}

/// How [`Outcome::doc_errors`] names a failing document script: by its 1-based place.
fn doc_error(index: usize, error: &dyn std::fmt::Display) -> String {
    format!("document script {}: {error}", index.saturating_add(1))
}

/// `doc_scripts` are the document scripts to run with their places among all of them;
/// `skipped` the ones refused before running, with the reason.
#[derive(Default)]
pub(crate) struct ScriptSetup<'a> {
    pub(crate) doc_scripts: &'a [(usize, &'a str)],
    pub(crate) skipped: &'a [(usize, String)],
    pub(crate) calculations: &'a [(usize, String)],
    pub(crate) initialize: bool,
    pub(crate) reset_calls: usize,
    pub(crate) calculation_evaluations: usize,
    pub(crate) calculation_limit_exceeded: bool,
    /// A timer's function to call in place of the script (#169).
    pub(crate) call: Option<JsObject>,
}

pub(crate) fn restricted_context() -> JsResult<Context> {
    Context::builder().host_hooks(std::rc::Rc::new(NoCodeFromStrings)).build()
}

/// Create a restricted temporary Boa context and convert initialization failures into script outcomes.
fn run_here(script: &str, event: &Event, doc: &DocInfo, fields: Arc<Vec<FieldState>>, setup: ScriptSetup<'_>, limits: Limits) -> Outcome {
    restricted_context().map_or_else(
        |reason| Outcome { rc: true, error: Some(format!("the script engine could not start: {reason}")), ..Outcome::default() },
        |mut context| run_in_context(&mut context, script, event, doc, fields, setup, limits),
    )
}

/// Drop the host's field snapshot once a job is over, keeping the rest of the retained host.
pub(crate) fn release_fields(ctx: &Context) {
    if let Ok(h) = host(ctx) {
        h.borrow_mut().fields = Arc::new(Vec::new());
    }
}

/// Switch both the script's `event` and the host's event-specific behaviour.
fn bind_event(ctx: &mut Context, event: &Event) -> JsResult<(JsObject, JsObject)> {
    let pair = event_object(ctx, event)?;
    let state = host(ctx)?;
    let mut host = state.borrow_mut();
    host.event_name.clone_from(&event.name);
    host.current_event = JsValue::from(pair.0.clone());
    Ok(pair)
}

impl Host {
    /// Only JS references with an unchanged backing identity survive a new action.
    fn begin(ctx: &mut Context, fields: Arc<Vec<FieldState>>, doc: &DocInfo, setup: &ScriptSetup<'_>) {
        let mut next = Self {
            fields,
            doc: doc.clone(),
            calculations: setup.calculations.to_owned(),
            calculation_evaluations: setup.calculation_evaluations,
            calculation_limit_exceeded: setup.calculation_limit_exceeded,
            reset_calls: setup.reset_calls,
            ..Self::default()
        };
        if let Some(cell) = ctx.remove_data::<Shared>() {
            let old = cell.into_inner();
            next.objects = old.objects;
            next.field_keys = old.field_keys;
            next.field_keys.clear();
            if old.doc.icon_epoch == doc.icon_epoch {
                next.icons = old.icons;
                next.icons.retain(|(_, id)| old.doc.icon_versions.get(id) == doc.icon_versions.get(id));
            }
        }
        next.field_keys.reserve(next.fields.len());
        for (index, field) in next.fields.iter().enumerate() {
            next.field_keys.entry(crate::host::field_cache_key(&field.name, field.object_id, field.instance_id)).or_insert(index);
        }
        next.objects.retain(|key, _| next.field_keys.contains_key(key));
        ctx.insert_data(RefCell::new(next));
    }

    fn finish(&mut self, result: &mut Outcome) {
        result.reset_limit_exceeded = self.reset_limit_exceeded;
        result.calculation_limit_exceeded = self.calculation_limit_exceeded;
        if self.calculation_limit_exceeded {
            result.error.get_or_insert_with(|| "script calculation work limit exceeded".into());
        }
        result.changed.extend(self.changed.iter().filter_map(|&i| self.fields.get(i)).cloned());
        result.formatted.extend(self.formatted.iter().filter_map(|&i| self.fields.get(i)).map(|field| field.name.clone()));
        for index in std::mem::take(&mut self.layers_changed) {
            if let Some(layer) = self.doc.layers.get(index) {
                result.layers.push((index, layer.on));
            }
        }
        result.requests = std::mem::take(&mut self.requests);
        result.alerts = std::mem::take(&mut self.alerts);
        result.console = std::mem::take(&mut self.console);
        if self.dropped != 0 {
            result
                .console
                .push(format!("the script's messages, console lines and requests passed their limits; {} more were left out", self.dropped));
        }
    }
}

fn install_event(ctx: &mut Context) -> JsResult<()> {
    install(ctx)?;
    let descriptor = boa_engine::property::PropertyDescriptor::builder()
        .get(crate::host::function(ctx, NativeFunction::from_fn_ptr(get_event)))
        .set(crate::host::function(ctx, NativeFunction::from_fn_ptr(set_event)))
        .enumerable(true)
        .configurable(false);
    ctx.global_object().define_property_or_throw(js_string!("event"), descriptor, ctx)?;
    Ok(())
}

fn initialize_scripts(ctx: &mut Context, setup: &ScriptSetup<'_>, out: &mut Outcome) -> JsResult<()> {
    let mut issues = Vec::with_capacity(setup.skipped.len());
    for (number, reason) in setup.skipped {
        issues.push((*number, doc_error(*number, reason)));
    }
    let ready = if setup.initialize { install_event(ctx) } else { Ok(()) };
    let ready = ready.and_then(|()| {
        if setup.doc_scripts.is_empty() {
            return Ok(());
        }
        bind_event(ctx, &Event::doc("Open"))?;
        // Each initializer may define globals before failing. Continue in that realm.
        for &(number, source) in setup.doc_scripts {
            if let Err(reason) = ctx.eval(Source::from_bytes(source)) {
                issues.push((number, doc_error(number, &reason)));
            }
        }
        Ok(())
    });
    issues.sort_by_key(|issue| issue.0);
    out.doc_errors.extend(issues.into_iter().map(|(_, detail)| detail));
    ready
}

fn execute_event(ctx: &mut Context, script: &str, event: &Event, callback: Option<JsObject>, out: &mut Outcome) -> JsResult<()> {
    let (properties, writes) = bind_event(ctx, event)?;
    let value = if let Some(call) = callback { call.call(&JsValue::undefined(), &[], ctx)? } else { ctx.eval(Source::from_bytes(script))? };
    out.result = (!value.is_undefined()).then(|| text(&value, ctx)).transpose()?;
    // Reading a property or coercing it can run JS. Keep partial output on exceptions.
    out.rc = properties.get(js_string!("rc"), ctx)?.to_boolean();
    out.value = text(&properties.get(js_string!("value"), ctx)?, ctx)?;
    out.value_set = writes.get(js_string!("set"), ctx)?.to_boolean();
    out.change = text(&properties.get(js_string!("change"), ctx)?, ctx)?;
    Ok(())
}

pub(crate) fn run_in_context(
    ctx: &mut Context,
    script: &str,
    event: &Event,
    doc: &DocInfo,
    fields: Arc<Vec<FieldState>>,
    setup: ScriptSetup<'_>,
    limits: Limits,
) -> Outcome {
    let budget = ctx.runtime_limits_mut();
    budget.set_loop_iteration_limit(limits.loop_iterations);
    budget.set_recursion_limit(limits.recursion);
    Host::begin(ctx, fields, doc, &setup);
    let mut result = Outcome { rc: true, value: event.value.clone(), change: event.change.clone(), ..Outcome::default() };
    let action = initialize_scripts(ctx, &setup, &mut result).and_then(|()| execute_event(ctx, script, event, setup.call, &mut result));
    if let Err(reason) = action {
        result.execution_refused = matches!(reason.as_engine(), Some(boa_engine::error::EngineError::RuntimeLimit(_)));
        result.error = Some(reason.to_string());
    }
    if let Ok(cell) = host(ctx) {
        cell.borrow_mut().finish(&mut result);
    }
    result.timers = crate::timers::report(ctx);
    result
}

#[cfg(test)]
mod chain_budget_tests {
    use super::refuse;
    /// Shift assignments remain right-associative while comparison tokens consume no chain budget.
    #[test]
    fn comparisons_and_shift_assignments_are_distinguished() {
        for token in ["==", "===", "!=", "!==", "<=", ">="] {
            assert_eq!(refuse(&format!("var a=1;{}true;", format!("if(a{token}1){{;}}").repeat(5000))), None);
        }
        for token in ["=", ">>=", ">>>=", "<<=", "**=", "&&=", "||=", "??="] {
            assert!(refuse(&format!("var a;{}1", format!("a{token}").repeat(5000))).is_some(), "{token}");
        }
    }
    /// Newline boundaries admit flat libraries but never erase a continued expression.
    #[test]
    fn newline_continuations_keep_their_chain_budget() {
        for part in ["a=>\n", "a=\n", "a=function(){}.\nx=", "a=1\n**", "a=1\nin x=", "a=1\ninstanceof x="] {
            assert!(refuse(&format!("{}1", part.repeat(6000))).is_some(), "{part}");
        }
        for newline in ["\n", "\r\n", "/*\n*/", "// comment\n"] {
            let flat = (0..300).map(|i| format!("const f{i}=()=>1{newline}")).collect::<String>();
            assert_eq!(refuse(&flat), None, "{newline:?}");
        }
    }
    /// Inner statement separators must not reset a surrounding expression's active chain.
    #[test]
    fn inner_separators_do_not_erase_enclosing_chains() {
        assert!(refuse(&format!("{}1", "a=function(){;}.x=".repeat(3000))).is_some());
        assert!(refuse(&format!("{}({}1)", "a=>".repeat(200), "b=>".repeat(100))).is_some());
        assert_eq!(refuse(&format!("var s='{}'; /* {} */ true;", "=>=".repeat(5000), "a=".repeat(5000))), None);
    }
}

#[cfg(test)]
mod literal_chain_tests {
    use super::refuse;
    /// Literal semicolons cannot erase a surrounding assignment chain; interpolations remain code.
    #[test]
    fn literal_separators_cannot_bypass_chain_guards() {
        for part in ["a=`;`.x=", "a=/;/.x=", "a=/[;,]/.x="] {
            assert!(refuse(&format!("{}1", part.repeat(6000))).is_some(), "{part}");
        }
        assert!(refuse(&format!("`${{{}1}}`", "a=".repeat(6000))).is_some());
        assert_eq!(refuse(&format!("var x=`{}${{1+1}}`; true;", "=>;=".repeat(6000))), None);
    }
}

#[cfg(test)]
mod review4_lexical_tests {
    use super::refuse;
    /// Function/control blocks may separate statements; array/object/expression contexts may not.
    #[test]
    fn block_statements_and_control_regex_literals_are_not_expression_chains() {
        for head in ["function f(){", "const f=()=>{", "if(true){"] {
            assert_eq!(refuse(&format!("{head}{} }}", "x=1\n".repeat(6000))), None);
        }
        for head in ["if(true)", "while(false)", "for(;false;)", "with({})", "if(false);else", "do"] {
            assert_eq!(refuse(&format!("{head} /{}/.test('x');", "a=".repeat(6000))), None, "{head}");
        }
        for fragment in ["a=({x:1}).x=\n", "a=()=>{x=1\n}.x=\n", "a=(x\n/2).x=\n"] {
            assert!(refuse(&format!("{}1", fragment.repeat(6000))).is_some(), "{fragment}");
        }
    }
}

/// Read the host-owned event binding without redefining a retained global property.
fn get_event(_: &JsValue, _: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    Ok(host(ctx)?.borrow().current_event.clone())
}
/// Keep script event assignments and nested calculation restoration compatible with frozen globals.
fn set_event(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    host(ctx)?.borrow_mut().current_event = args.first().cloned().unwrap_or_default();
    Ok(JsValue::undefined())
}
