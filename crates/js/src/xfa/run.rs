use std::sync::Arc;

use super::globals::install;
use super::host::{Shared, XHost};
use super::model::{XfaDoc, XfaEvent, XfaNode, XfaOutcome, clip_result};
use super::{Attribute, Context, JsResult, Limits, RefCell, Source, js_string, refuse, s, text};

/// Run `script` for `event` on the form `root` (the root subform), from node `event.target`.
pub fn run_xfa(script: &str, event: &XfaEvent, doc: &XfaDoc, root: &XfaNode, limits: Limits) -> XfaOutcome {
    if let Some(reason) = refuse(script) {
        return failure(reason);
    }
    let execute = || run_here(script, event, doc, Arc::new(root.clone()), false, limits, &|| {});
    #[cfg(target_arch = "wasm32")]
    {
        execute()
    }
    #[cfg(not(target_arch = "wasm32"))]
    std::thread::scope(|scope| {
        let builder = std::thread::Builder::new().name("baya-pdf-xfa-js".into()).stack_size(crate::SCRIPT_STACK);
        builder
            .spawn_scoped(scope, execute)
            .map_err(|e| format!("the script engine could not start: {e}"))
            .and_then(|worker| worker.join().map_err(|_| String::from("the script stopped with an internal error")))
            .unwrap_or_else(failure)
    })
}

fn failure(message: String) -> XfaOutcome {
    XfaOutcome { error: Some(message), ..XfaOutcome::default() }
}

/// [`run_xfa`] with a time limit: a script still running `timeout` after the engine is ready
/// (loops inside nested function calls can run for hours within the engine's per-frame loop
/// limit) is left on its thread, which ends when the engine's own limits stop it, and an
/// outcome with `abandoned` set comes back at once. In the browser build there are no
/// threads: the script runs to its limits.
pub fn run_xfa_within(script: &str, event: &XfaEvent, doc: &XfaDoc, root: XfaNode, limits: Limits, timeout: std::time::Duration) -> XfaOutcome {
    crate::xfa_session::run_timed(script, event, doc, root, limits, timeout, false)
}

/// Longest the script engine may take to be ready for a script (its thread and context, and
/// for the first script in a process the engine's own set-up) before the script is abandoned.
/// It doesn't count against the script's time: on a busy machine the start alone can take
/// longer than the tightest limit, and abandoning a script turns the form's scripts off.
pub(crate) const ENGINE_START_LIMIT: std::time::Duration = std::time::Duration::from_secs(10);

/// Run `script` on its own thread (with the script stack) and wait at most `timeout` for its
/// outcome, counted from when it calls `started` (once the engine is ready); past that the
/// thread is abandoned and the outcome says so. On wasm there are no threads: the script runs
/// here.
pub(crate) fn run_within(name: &str, timeout: std::time::Duration, script: impl FnOnce(&dyn Fn()) -> XfaOutcome + Send + 'static) -> XfaOutcome {
    run_within_limits(name, ENGINE_START_LIMIT, timeout, script)
}

/// [`run_within`] with the engine's start-up limit given.
pub(crate) fn run_within_limits(
    name: &str,
    start_limit: std::time::Duration,
    timeout: std::time::Duration,
    script: impl FnOnce(&dyn Fn()) -> XfaOutcome + Send + 'static,
) -> XfaOutcome {
    #[cfg(not(target_arch = "wasm32"))]
    {
        use std::sync::mpsc::RecvTimeoutError;
        enum Step {
            Started,
            Done(XfaOutcome),
        }
        let failed = |why: String| XfaOutcome { error: Some(why), ..Default::default() };
        let abandoned = |why: String| XfaOutcome { error: Some(why), abandoned: true, ..Default::default() };
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new().name(name.into()).stack_size(crate::SCRIPT_STACK).spawn(move || {
            // The receiver is gone when the caller stopped waiting: nothing to report then.
            let ready = std::sync::Once::new();
            let outcome = script(&|| {
                ready.call_once(|| {
                    let _ = tx.send(Step::Started);
                })
            });
            let _ = tx.send(Step::Done(outcome));
        });
        if let Err(e) = spawned {
            return failed(format!("the script engine could not start: {e}"));
        }
        // The worker emits at most one Started transition, even if a caller
        // invokes the notification repeatedly. Early completion remains valid.
        match rx.recv_timeout(start_limit) {
            Ok(Step::Done(result)) => result,
            Err(RecvTimeoutError::Timeout) => abandoned(format!("the script engine took longer than {:.0} s to start", start_limit.as_secs_f64())),
            Err(RecvTimeoutError::Disconnected) => failed("the script stopped with an internal error".into()),
            Ok(Step::Started) => match rx.recv_timeout(timeout) {
                Ok(Step::Done(result)) => result,
                Err(RecvTimeoutError::Timeout) => abandoned(format!("the script ran longer than {:.1} s and was abandoned", timeout.as_secs_f64())),
                _ => failed("the script stopped with an internal error".into()),
            },
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (name, start_limit, timeout);
        script(&|| {})
    }
}

/// The first script in a process sets the engine up (its built-ins, parser and compiler come
/// into use): a trivial script takes that on, so a form's script is never timed with it.
pub(crate) fn warm_up() {
    static READY: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    READY.get_or_init(|| {
        let mut probe = Context::default();
        let _ = probe.eval(Source::from_bytes(b"(function(){return eval('0')})()"));
    });
}

/// `started` is called once the engine is ready: a time limit on the script runs from then.
pub(crate) fn run_here(
    script: &str,
    event: &XfaEvent,
    doc: &XfaDoc,
    root: Arc<XfaNode>,
    reuse: bool,
    limits: Limits,
    started: &dyn Fn(),
) -> XfaOutcome {
    warm_up();
    let hooks = std::rc::Rc::new(crate::CheckedCodeFromStrings);
    let mut ctx = match Context::builder().host_hooks(hooks).build() {
        Ok(context) => context,
        Err(err) => return failure(format!("the script engine could not start: {err}")),
    };
    let runtime = ctx.runtime_limits_mut();
    runtime.set_recursion_limit(limits.recursion);
    runtime.set_loop_iteration_limit(limits.loop_iterations);
    let mut state = XHost::new(root, reuse, &event.target, doc);
    let node = state.current;
    state.answers.clone_from(&event.answers);
    ctx.insert_data(RefCell::new(state));

    let run = (|| -> JsResult<_> {
        install(&mut ctx, event, doc, node)?;
        started();
        ctx.register_global_property(js_string!("__xfa_src"), s(script), Attribute::CONFIGURABLE)?;
        ctx.eval(Source::from_bytes(b"(function () { return eval(__xfa_src); }).call(__xfa_this)"))
    })();
    let mut output = match run {
        Err(problem) => failure(problem.to_string()),
        Ok(value) if value.is_undefined() => XfaOutcome::default(),
        Ok(value) => {
            XfaOutcome { result_bool: value.as_boolean(), result: Some(text(&value, &mut ctx).unwrap_or_default()), ..XfaOutcome::default() }
        }
    };
    if let Some(state) = ctx.remove_data::<Shared>().map(|state| state.into_inner()) {
        output.notes = state.notes();
        output.messages = state.messages;
        output.console = state.console;
        output.effects = state.effects;
    }
    clip_result(&mut output);
    output
}
