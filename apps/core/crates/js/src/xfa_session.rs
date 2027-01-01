//! One script engine for a whole form event. Every script of the event runs on one thread
//! (with the script stack), each in a fresh JavaScript context on a fresh copy of the form as
//! the caller holds it, so scripts can't see each other's variables or objects and a script
//! that failed halfway leaves no state behind in the engine; what a script changed (up to its
//! error, when it failed) reaches the next one only through the caller, which applies the
//! effects and sends the form as it then is. Before,
//! every script also got a thread of its own and the caller rebuilt the form for each: a form
//! with hundreds of calculations spent its open-time budget on that.
//!
//! A script that runs past its time limit is abandoned on the thread and the session is dead
//! from then on. A script that fails from a fault in the engine (a panic) loses only itself:
//! the thread is replaced for the next script. On wasm there are no threads: scripts run here.

use crate::Limits;
use crate::xfa::{XfaDoc, XfaEvent, XfaNode, XfaOutcome};

/// Tests: milliseconds the engine is made to take before it is ready for a script.
#[cfg(test)]
pub(crate) static START_DELAY_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

std::thread_local! {
    static ENGINES_STARTED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How many script engine threads the sessions made on this thread have started, for
/// diagnostics and tests: an event's scripts share one, so opening a form with hundreds of
/// calculations starts one. Per thread, so a caller counting its own events is not disturbed
/// by forms on other threads. Always 0 on wasm, where the scripts run on the caller's thread.
pub fn engines_started() -> u64 {
    ENGINES_STARTED.with(std::cell::Cell::get)
}

/// What one script run needs.
#[derive(Clone, Debug)]
pub struct Script {
    pub source: String,
    pub formcalc: bool,
    pub event: XfaEvent,
    /// The form as the caller holds it now. Send the same `Arc` while the form is unchanged:
    /// the next script then starts from the copy the last one was given, without flattening the
    /// form again.
    pub root: std::sync::Arc<XfaNode>,
    pub limits: Limits,
    pub timeout: std::time::Duration,
}

/// Execute a one-shot job after checking the source size, before copying its inputs.
pub(crate) fn run_timed(
    source: &str,
    event: &XfaEvent,
    doc: &XfaDoc,
    root: XfaNode,
    limits: Limits,
    timeout: std::time::Duration,
    formcalc: bool,
) -> XfaOutcome {
    let problem = if formcalc {
        (source.len() > crate::MAX_SCRIPT_BYTES)
            .then(|| format!("the script is too long ({} KiB; the limit is {} KiB)", source.len() / 1024, crate::MAX_SCRIPT_BYTES / 1024))
    } else {
        crate::refuse(source)
    };
    if let Some(reason) = problem {
        return XfaOutcome { error: Some(reason), ..Default::default() };
    }
    let job = Script { source: source.into(), event: event.clone(), root: std::sync::Arc::new(root), formcalc, limits, timeout };
    let info = doc.clone();
    let worker = if formcalc { "skaf-formcalc" } else { "skaf-xfa-js" };
    crate::xfa::run_within(worker, timeout, move |started| {
        if job.formcalc {
            started();
            crate::formcalc::run_formcalc_at(&job.source, &job.event, &info, job.root, false, job.limits, Some(timeout))
        } else {
            crate::xfa::run_here(&job.source, &job.event, &info, job.root, false, job.limits, started)
        }
    })
}

/// Run `s` here: a fresh context (JavaScript) or interpreter (FormCalc) on its copy of the
/// form. `started` is called once the engine is ready for the script (its context built), so
/// a time limit on the script runs from then, not from when it was asked for.
fn run_script(s: Script, doc: &XfaDoc, started: &dyn Fn()) -> XfaOutcome {
    // Tests make the engine slow to be ready, to see that the time isn't the script's.
    #[cfg(test)]
    let started = &|| {
        let ms = START_DELAY_MS.load(std::sync::atomic::Ordering::Relaxed);
        if ms > 0 {
            std::thread::sleep(std::time::Duration::from_millis(ms));
        }
        started();
    };
    let Script { source, formcalc, event, root, limits, timeout } = s;
    if !formcalc && let Some(why) = crate::refuse(&source) {
        started();
        return XfaOutcome { error: Some(why), ..Default::default() };
    }
    if formcalc {
        started();
        crate::formcalc::run_formcalc_at(&source, &event, doc, root, true, limits, Some(timeout))
    } else {
        crate::xfa::run_here(&source, &event, doc, root, true, limits, started)
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
    use std::time::{Duration, Instant};

    use super::{Script, run_script};
    use crate::interaction::{InteractiveEvent, MAX_PROMPTS, Prompt};
    use crate::xfa::{ENGINE_START_LIMIT, XfaDoc, XfaOutcome};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Longest a script waits for the user to answer one message box, as an AcroForm script's
    /// prompt waits; then it gets the buttons' safe default.
    const PROMPT_LIMIT: Duration = Duration::from_secs(300);

    enum Reply {
        /// The engine is ready for the script just sent: its time starts now.
        Started,
        /// The script asks the user (a message box) and waits for the answer.
        Prompt(Prompt, Sender<Option<String>>),
        Outcome(Box<XfaOutcome>),
    }

    /// The engine's thread, started for the first script and kept for the event.
    struct Worker {
        to: Sender<Box<Script>>,
        from: Receiver<Reply>,
    }

    impl Worker {
        fn start(doc: XfaDoc, asking: bool, limit: Duration) -> Result<Self, String> {
            let (to, inbox) = channel::<Box<Script>>();
            let (reply, from) = channel();
            let (ready, started) = channel();
            std::thread::Builder::new()
                .name("skaf-xfa-session".into())
                .stack_size(crate::SCRIPT_STACK)
                .spawn(move || {
                    if asking {
                        let route = reply.clone();
                        crate::interaction::route_prompts(move |prompt, answer| route.send(Reply::Prompt(prompt, answer)).is_ok());
                    }
                    crate::xfa::warm_up();
                    if ready.send(()).is_err() {
                        return;
                    }
                    for job in inbox {
                        let result = run_script(*job, &doc, &|| {
                            let _ = reply.send(Reply::Started);
                        });
                        if reply.send(Reply::Outcome(Box::new(result))).is_err() {
                            break;
                        }
                    }
                })
                .map_err(|e| format!("the script engine could not start: {e}"))?;
            super::ENGINES_STARTED.with(|counter| counter.set(counter.get().saturating_add(1)));
            started.recv_timeout(limit).map_err(|e| match e {
                RecvTimeoutError::Timeout => format!("the script engine took longer than {:.0} s to start", limit.as_secs_f64()),
                RecvTimeoutError::Disconnected => "the script engine stopped with an internal error".into(),
            })?;
            Ok(Self { to, from })
        }
    }

    type PromptRoute = (Sender<InteractiveEvent>, Arc<AtomicUsize>);

    fn prompt_answer(route: Option<&PromptRoute>, prompt: Prompt) -> Option<String> {
        let (sink, count) = route?;
        if count.fetch_add(1, Ordering::Relaxed) >= MAX_PROMPTS {
            return None;
        }
        let (tx, rx) = channel();
        sink.send(InteractiveEvent::Prompt(prompt, tx)).ok()?;
        rx.recv_timeout(PROMPT_LIMIT).ok().flatten()
    }

    struct Deadline {
        began: Instant,
        allowance: Duration,
    }

    impl Deadline {
        fn new(allowance: Duration) -> Self {
            Self { began: Instant::now(), allowance }
        }

        fn remaining(&self) -> Duration {
            self.allowance.saturating_sub(self.began.elapsed())
        }
    }

    enum Execution {
        Starting(Deadline),
        Running(Deadline),
    }

    impl Execution {
        fn deadline(&mut self) -> &mut Deadline {
            match self {
                Self::Starting(deadline) | Self::Running(deadline) => deadline,
            }
        }

        fn started(&mut self, budget: Duration) {
            if matches!(self, Self::Starting(_)) {
                *self = Self::Running(Deadline::new(budget));
            }
        }

        fn timeout(&self, startup: Duration, budget: Duration) -> String {
            match self {
                Self::Starting(_) => format!("the script engine took longer than {:.0} s to start", startup.as_secs_f64()),
                Self::Running(_) => format!("the script ran longer than {:.1} s and was abandoned", budget.as_secs_f64()),
            }
        }
    }

    enum ExecutionResult {
        Complete(Box<XfaOutcome>),
        Abandoned(Box<XfaOutcome>),
    }

    impl Worker {
        fn execute(&self, script: Script, startup: Duration, route: Option<&PromptRoute>) -> Result<ExecutionResult, String> {
            let budget = script.timeout;
            self.to.send(Box::new(script)).map_err(|_| "the script engine stopped with an internal error".to_owned())?;
            let mut execution = Execution::Starting(Deadline::new(startup));
            let mut waiting = Duration::ZERO;
            loop {
                match self.from.recv_timeout(execution.deadline().remaining()) {
                    Ok(Reply::Started) => execution.started(budget),
                    Ok(Reply::Prompt(question, answer)) => {
                        let time = Instant::now();
                        let _ = answer.send(prompt_answer(route, question));
                        let pause = time.elapsed();
                        waiting = waiting.saturating_add(pause);
                        let deadline = execution.deadline();
                        deadline.allowance = deadline.allowance.saturating_add(pause);
                    }
                    Ok(Reply::Outcome(mut report)) => {
                        report.waited = waiting;
                        return Ok(if report.abandoned { ExecutionResult::Abandoned(report) } else { ExecutionResult::Complete(report) });
                    }
                    Err(RecvTimeoutError::Disconnected) => return Err("the script stopped with an internal error".into()),
                    Err(RecvTimeoutError::Timeout) => {
                        let error = execution.timeout(startup, budget);
                        return Ok(ExecutionResult::Abandoned(Box::new(XfaOutcome { error: Some(error), abandoned: true, ..Default::default() })));
                    }
                }
            }
        }
    }

    enum WorkerState {
        Dormant,
        Ready(Worker),
        /// A script ran past its limit. Its thread is left to it and nothing more runs.
        Abandoned(String),
    }

    /// The scripts of one event, run on one thread.
    pub struct XfaSession {
        doc: XfaDoc,
        worker: WorkerState,
        /// How long the engine has to be ready for a script ([`ENGINE_START_LIMIT`] by default).
        start_limit: Duration,
        /// Where the scripts' questions go, when the viewer can ask the user
        /// ([`XfaSession::with_prompts`]), and how many the event has asked.
        prompts: Option<PromptRoute>,
    }

    impl XfaSession {
        pub fn new(doc: XfaDoc) -> XfaSession {
            XfaSession { doc, worker: WorkerState::Dormant, start_limit: ENGINE_START_LIMIT, prompts: None }
        }

        /// Let the scripts' message boxes ask the user: each question goes to `prompts` with a
        /// sender for the answer, and the script waits on its thread (at most [`PROMPT_LIMIT`]
        /// for each), its time limit stopped meanwhile. `asked` counts the event's questions,
        /// across every session the event uses (a script turning field highlighting on or off
        /// starts a new one): past [`MAX_PROMPTS`] nobody is asked and each message box gets its
        /// buttons' safe default, so a form can't keep the user answering. Without it a message
        /// box takes the event's answers, then its buttons' safe default.
        pub fn with_prompts(mut self, prompts: Sender<InteractiveEvent>, asked: Arc<AtomicUsize>) -> XfaSession {
            self.prompts = Some((prompts, asked));
            self
        }

        /// Multiply the time the engine has to be ready for a script by `factor` (a script's
        /// own time is [`Script::timeout`]).
        pub fn with_time_scale(mut self, factor: u32) -> XfaSession {
            self.start_limit = ENGINE_START_LIMIT.saturating_mul(factor);
            self
        }

        /// Why nothing more runs, once a script was abandoned.
        pub fn dead(&self) -> Option<&str> {
            match &self.worker {
                WorkerState::Abandoned(reason) => Some(reason),
                WorkerState::Dormant | WorkerState::Ready(_) => None,
            }
        }

        /// Run one script, waiting at most its `timeout` from when the engine is ready for it
        /// (the engine itself gets [`ENGINE_START_LIMIT`] to be ready, unless
        /// [`XfaSession::with_time_scale`] changed it); past that it is abandoned on its thread
        /// and the session is dead.
        pub fn run(&mut self, script: Script) -> XfaOutcome {
            if matches!(self.worker, WorkerState::Dormant) {
                match Worker::start(self.doc.clone(), self.prompts.is_some(), self.start_limit) {
                    Ok(worker) => self.worker = WorkerState::Ready(worker),
                    Err(reason) => return XfaOutcome { error: Some(reason), ..Default::default() },
                }
            }
            let outcome = match &self.worker {
                WorkerState::Ready(worker) => worker.execute(script, self.start_limit, self.prompts.as_ref()),
                WorkerState::Abandoned(reason) => return XfaOutcome { error: Some(reason.clone()), abandoned: true, ..Default::default() },
                WorkerState::Dormant => return XfaOutcome { error: Some("the script engine is not running".into()), ..Default::default() },
            };
            match outcome {
                Ok(ExecutionResult::Complete(report)) => *report,
                Ok(ExecutionResult::Abandoned(report)) => {
                    let reason = report.error.clone().unwrap_or_else(|| "the script was abandoned".into());
                    self.worker = WorkerState::Abandoned(reason);
                    *report
                }
                Err(reason) => {
                    self.worker = WorkerState::Dormant;
                    XfaOutcome { error: Some(reason), ..Default::default() }
                }
            }
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod native {
    use super::{Script, run_script};
    use crate::xfa::{XfaDoc, XfaOutcome};

    /// The scripts of one event, run here (no threads on wasm: a script's own limits bound it).
    pub struct XfaSession {
        doc: XfaDoc,
    }

    impl XfaSession {
        pub fn new(doc: XfaDoc) -> XfaSession {
            XfaSession { doc }
        }

        /// No engine to start on wasm: nothing to scale.
        pub fn with_time_scale(self, _factor: u32) -> XfaSession {
            self
        }

        pub fn dead(&self) -> Option<&str> {
            None
        }

        pub fn run(&mut self, script: Script) -> XfaOutcome {
            run_script(script, &self.doc, &|| {})
        }
    }

    impl Drop for XfaSession {
        /// The scripts ran on this thread: the form they started from is let go of with the
        /// event (on other targets it goes with the session's thread).
        fn drop(&mut self) {
            crate::xfa::forget_base();
        }
    }
}

pub use native::XfaSession;
