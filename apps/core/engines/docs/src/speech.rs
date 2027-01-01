//! Read Aloud keeps position and playback state together. Each user action
//! invalidates pending native output before the next sentence can advance.
use document::{Document, Pos};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, MutexGuard};

#[cfg(not(target_arch = "wasm32"))]
mod process;
mod queue;
#[cfg(all(unix, any(test, not(target_os = "macos")), not(target_arch = "wasm32")))]
#[cfg_attr(target_os = "macos", allow(dead_code))]
mod ssip;
mod voices;
#[cfg(any(test, all(unix, not(target_os = "macos"), not(target_arch = "wasm32"))))]
use queue::MAX_UTTERANCE;
pub use queue::{is_citation_code, sentences};
pub use voices::{detect_language, speech_language};

#[cfg(all(test, not(target_arch = "wasm32")))]
use process::*;
#[cfg(test)]
use queue::{MAX_SENTENCE, Spans, split_sentences, tidy};
#[cfg(test)]
use voices::*;
#[cfg(test)]
mod tests;

#[derive(Debug, PartialEq, Clone)]
pub struct Utterance<Text = String, Position = Pos> {
    pub text: Text,
    pub range: std::ops::Range<Position>,
    pub lang: Option<Text>,
}

impl<Text, Position> std::ops::Deref for Utterance<Text, Position> {
    type Target = std::ops::Range<Position>;

    fn deref(&self) -> &Self::Target {
        &self.range
    }
}
impl Utterance {
    pub fn to_json(&self) -> Value {
        Utterance::json_fields(self.text.clone(), &self.range.start, &self.range.end)
    }

    fn json_fields(text: String, start: &Pos, end: &Pos) -> Value {
        use crate::cmd::pos_json;
        let mut value = json!({"text":null, "start":pos_json(start), "end":pos_json(end)});
        value["text"] = Value::String(text);
        value
    }
}

pub const MIN_RATE: f32 = 0.5;
pub const MAX_RATE: f32 = 3.;
fn speed(input: f32) -> f32 {
    if !input.is_finite() {
        return 1.;
    }
    input.clamp(MIN_RATE, MAX_RATE)
}

#[derive(Default, Debug, Eq, PartialEq, Copy, Clone)]
pub enum State {
    #[default]
    Stopped,
    Playing,
    Paused,
}
impl State {
    pub fn name(self) -> &'static str {
        match self {
            Self::Playing => "playing",
            Self::Paused => "paused",
            Self::Stopped => "stopped",
        }
    }
}

#[derive(Debug, Eq, PartialEq, Copy, Clone)]
pub enum Backend {
    System,
    Hold,
    Instant,
}
impl Default for Backend {
    fn default() -> Self {
        if cfg!(test) || std::env::var_os("SKAF_DOCS_SPEECH").as_deref() == Some(std::ffi::OsStr::new("off")) { Self::Hold } else { Self::System }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Default, PartialEq, Eq)]
enum Worker {
    #[default]
    Idle,
    Serving,
}

#[cfg(not(target_arch = "wasm32"))]
enum PlaybackStep<'a> {
    Retire,
    EndOfQueue,
    CompleteInstantly,
    Speak(&'a Utterance),
}

#[derive(Default)]
struct Shared {
    state: State,
    rate: f32,
    readings: u64,
    index: usize,
    queue: Vec<Utterance>,
    error: Option<String>,
    #[cfg(not(target_arch = "wasm32"))]
    worker: Worker,
    backend: Backend,
}

impl Shared {
    fn sentence(&self) -> Option<&Utterance> {
        match self.state {
            State::Stopped => None,
            _ => self.queue.get(self.index),
        }
    }
    fn play(&mut self) {
        if self.queue.is_empty() {
            self.state = State::Stopped;
            return;
        }
        if self.index >= self.queue.len() {
            self.index = 0;
        }
        self.error = None;
        self.state = State::Playing;
    }
    fn fail(&mut self, reason: String) {
        self.state = State::Stopped;
        self.error = Some(reason);
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn next_step(&self) -> PlaybackStep<'_> {
        match (self.state, self.backend) {
            (State::Stopped | State::Paused, _) | (_, Backend::Hold) => PlaybackStep::Retire,
            (State::Playing, backend) => match self.sentence() {
                None => PlaybackStep::EndOfQueue,
                Some(_) if backend == Backend::Instant => PlaybackStep::CompleteInstantly,
                Some(item) => PlaybackStep::Speak(item),
            },
        }
    }
}

// A worker can poll for cancellation independently of the queue lock.
struct Session {
    data: Mutex<Shared>,
    generation: std::sync::atomic::AtomicUsize,
}

impl Session {
    fn write(&self) -> MutexGuard<'_, Shared> {
        self.data.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn inspect<T>(&self, copy: impl FnOnce(&Shared) -> T) -> T {
        copy(&self.write())
    }

    fn invalidate(&self) {
        self.generation.fetch_add(1, std::sync::atomic::Ordering::Release);
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn revision(&self) -> usize {
        self.generation.load(std::sync::atomic::Ordering::Acquire)
    }
}

pub struct ReadAloud {
    pub document: Option<u64>,
    pub open: bool,
    pub skip_citations: bool,
    pub backend: Backend,
    shared: Arc<Session>,
}

impl Default for ReadAloud {
    fn default() -> Self {
        let data = Shared { rate: 1., ..Shared::default() };
        Self {
            backend: data.backend,
            document: None,
            open: false,
            skip_citations: true,
            shared: Arc::new(Session { data: Mutex::new(data), generation: 0.into() }),
        }
    }
}

impl ReadAloud {
    fn update(&mut self, edit: impl FnOnce(&mut Shared)) {
        let mut s = self.shared.write();
        edit(&mut s);
        s.backend = self.backend;
        self.shared.invalidate();
        if s.state != State::Playing || self.backend == Backend::Hold {
            return;
        }
        #[cfg(target_arch = "wasm32")]
        if self.backend == Backend::System {
            s.fail("Open the desktop app to use Read Aloud".into());
        }
        #[cfg(not(target_arch = "wasm32"))]
        if s.worker == Worker::Idle {
            let session = self.shared.clone();
            match std::thread::Builder::new().name("docs-speech".into()).spawn(move || playback(&session)) {
                Ok(_) => s.worker = Worker::Serving,
                Err(e) => s.fail(format!("Cannot start Read Aloud ({e})")),
            }
        }
    }

    pub fn start(&mut self, queue: Vec<Utterance>) {
        self.open = true;
        let mut retired = Vec::new();
        self.update(|s| {
            retired = std::mem::replace(&mut s.queue, queue);
            s.readings = s.readings.wrapping_add(1);
            s.index = 0;
            s.error = None;
            s.play();
        });
        // Free a previous document outside the transport lock.
        drop(retired);
    }
    pub fn play_pause(&mut self) {
        self.update(|s| if s.state == State::Playing { s.state = State::Paused } else { s.play() });
    }
    pub fn stop(&mut self) {
        self.open = false;
        let mut transport = self.shared.write();
        transport.backend = self.backend;
        transport.state = State::Stopped;
        self.shared.invalidate();
    }
    pub fn skip(&mut self, delta: i64) {
        self.update(|s| {
            let last = s.queue.len().saturating_sub(1);
            s.index = (s.index as i64).saturating_add(delta).clamp(0, last as i64) as usize;
            if s.state == State::Stopped && !s.queue.is_empty() {
                s.state = State::Playing;
            }
        });
    }
    pub fn set_rate(&mut self, rate: f32) {
        self.update(|s| s.rate = speed(rate));
    }
    pub fn state(&self) -> State {
        self.shared.inspect(|data| data.state)
    }
    pub fn rate(&self) -> f32 {
        self.shared.inspect(|data| data.rate)
    }
    pub fn current(&self) -> Option<Utterance> {
        self.shared.inspect(|data| data.sentence().cloned())
    }
    pub fn progress(&self) -> (usize, usize) {
        self.shared.inspect(|data| (data.index, data.queue.len()))
    }
    pub fn error(&self) -> Option<String> {
        self.shared.inspect(|data| data.error.clone())
    }
    pub fn status(&self) -> Value {
        // Capture one consistent position. Allocate the JSON object after
        // releasing the transport, without copying the rest of the queue.
        let (state, index, count, rate, current, error) =
            self.shared.inspect(|data| (data.state, data.index, data.queue.len(), data.rate, data.sentence().cloned(), data.error.clone()));
        let mut status = json!({"state":state.name(), "open":self.open, "index":index, "count":count,
            "rate":rate, "skipCitations":self.skip_citations, "current":null, "error":null});
        if let Some(item) = current {
            status["current"] = Utterance::json_fields(item.text, &item.range.start, &item.range.end);
        }
        if let Some(reason) = error {
            status["error"] = Value::String(reason);
        }
        status
    }
}

impl Drop for ReadAloud {
    fn drop(&mut self) {
        let retired = {
            let mut s = self.shared.write();
            s.state = State::Stopped;
            self.shared.invalidate();
            std::mem::take(&mut s.queue)
        };
        drop(retired);
    }
}

#[cfg(not(target_arch = "wasm32"))]
enum Spoken {
    Done,
    Interrupted,
    #[cfg(all(unix, not(target_os = "macos")))]
    Halted(String),
    Failed(String),
}

#[cfg(not(target_arch = "wasm32"))]
fn playback(session: &Session) {
    let mut driver = process::Driver::default();
    let mut reading = None;
    let mut data = session.write();
    loop {
        let item = match data.next_step() {
            PlaybackStep::Retire => break,
            PlaybackStep::EndOfQueue => {
                data.state = State::Stopped;
                break;
            }
            PlaybackStep::CompleteInstantly => {
                data.index = data.queue.len();
                data.state = State::Stopped;
                break;
            }
            PlaybackStep::Speak(item) => item,
        };
        let (text, lang, rate) = (item.text.clone(), item.lang.clone(), data.rate);
        let reset = reading.replace(data.readings) != Some(data.readings);
        let revision = session.revision();
        drop(data);
        // Releasing the previous native driver can wait on a child process.
        if reset {
            driver = process::Driver::default();
        }
        let changed = || revision != session.revision();
        let result = driver.say(&text, lang.as_deref(), rate, &changed);
        data = session.write();
        if changed() {
            continue;
        }
        match result {
            Spoken::Done => data.index += 1,
            Spoken::Failed(reason) => data.fail(reason),
            #[cfg(all(unix, not(target_os = "macos")))]
            Spoken::Halted(reason) => {
                data.state = State::Paused;
                data.error = Some(reason);
            }
            Spoken::Interrupted => {}
        }
    }
    // Retire under the same lock used when starting. A racing Play either
    // reuses this worker or observes it retired and starts a new one.
    data.worker = Worker::Idle;
}
