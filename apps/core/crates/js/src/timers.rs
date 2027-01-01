//! `app.setInterval`, `app.setTimeOut`, `app.clearInterval` and `app.clearTimeOut` in a
//! document's retained realm (#169, ported from #4751). The realm keeps the timers its scripts
//! set and reports them in every [`crate::Outcome`]; the caller owns the clock and fires one
//! by running a [`crate::session::Job`] with its `timer` when it falls due, in the same realm. A
//! one-off run (a fresh context) keeps none: there the functions return an object and nothing
//! ever fires, as before.

use std::cell::RefCell;

use crate::host::{arg, error, text_with_budget};
use crate::{Context, JsObject, JsResult, JsValue, MAX_SCRIPT_BYTES, ObjectInitializer};

/// Most timers one document's scripts keep at once; setting another is an error.
pub const MAX_TIMERS: usize = 64;
/// The shortest period, in milliseconds: a timer asked to run sooner or more often runs at this.
pub const MIN_TIMER_MS: u32 = 10;

/// A timer a script set, as the realm reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timer {
    /// The realm's name for it, never reused while the realm lives.
    pub id: u32,
    /// Milliseconds between runs (`setInterval`) or before the one run (`setTimeOut`), at least
    /// [`MIN_TIMER_MS`].
    pub period_ms: u32,
    /// `setInterval`: it runs until it is cleared. `setTimeOut`: once.
    pub repeat: bool,
}

/// What a timer runs: its expression, or a function the script gave instead.
#[derive(Clone)]
pub(crate) enum Code {
    Source(String),
    Function(JsObject),
}

#[derive(Clone, Copy)]
enum Cadence {
    Once,
    Repeat,
}

#[derive(Clone)]
struct Entry {
    /// The object `set*` returned, which `clear*` is given back.
    handle: JsObject,
    code: Code,
    id: u32,
    period_ms: u32,
    cadence: Cadence,
}

impl Entry {
    fn summary(&self) -> Timer {
        Timer { id: self.id, period_ms: self.period_ms, repeat: matches!(self.cadence, Cadence::Repeat) }
    }
}

/// A realm's timers by id, in the order they were set (ids only grow).
#[derive(Default)]
struct Timers {
    last: u32,
    entries: Vec<Entry>,
}

/// A rollback restores registration, while ids reserved since the snapshot stay used.
pub(crate) struct Snapshot(Vec<Entry>);

impl Timers {
    fn register(&mut self, handle: JsObject, code: Code, period_ms: u32, cadence: Cadence) -> JsResult<()> {
        if self.entries.len() >= MAX_TIMERS {
            return Err(error(format!("a document's scripts can keep at most {MAX_TIMERS} timers")));
        }
        let id = self.last.checked_add(1).ok_or_else(|| error("no more timers can be set"))?;
        self.last = id;
        self.entries.push(Entry { handle, code, id, period_ms, cadence });
        Ok(())
    }

    fn fire(&mut self, id: u32) -> Option<Code> {
        let pos = self.entries.binary_search_by_key(&id, |entry| entry.id).ok()?;
        match self.entries[pos].cadence {
            Cadence::Once => Some(self.entries.remove(pos).code),
            Cadence::Repeat => Some(self.entries[pos].code.clone()),
        }
    }

    fn clear(&mut self, handle: &JsObject) {
        if let Some(pos) = self.entries.iter().position(|entry| &entry.handle == handle) {
            self.entries.remove(pos);
        }
    }
}

type Shared = RefCell<Timers>;

/// Let the timers of a retained realm run: the functions keep what they are given from now on.
pub(crate) fn enable(ctx: &mut Context) {
    if ctx.get_data::<Shared>().is_none() {
        ctx.insert_data(RefCell::new(Timers::default()));
    }
}

/// The realm's timers as they stand, in the order they were set; none in a one-off run.
pub(crate) fn report(ctx: &Context) -> Vec<Timer> {
    let Some(store) = ctx.get_data::<Shared>() else {
        return Vec::new();
    };
    store.borrow().entries.iter().map(Entry::summary).collect()
}

/// The realm's timers as they stand, to put back with [`restore`]; `None` in a one-off run.
pub(crate) fn save(ctx: &Context) -> Option<Snapshot> {
    ctx.get_data::<Shared>().map(|t| Snapshot(t.borrow().entries.clone()))
}

/// Put the realm's timers back as [`save`] found them: those set since go, those cleared since
/// come back. Ids stay unused once given out.
pub(crate) fn restore(ctx: &Context, saved: Snapshot) {
    if let Some(timers) = ctx.get_data::<Shared>() {
        let mut timers = timers.borrow_mut();
        timers.entries = saved.0;
    }
}

/// What timer `id` runs now that it fell due; a `setTimeOut` timer is gone after this. `None`
/// when it was cleared (or the realm has no timers).
pub(crate) fn due(ctx: &Context, id: u32) -> Option<Code> {
    ctx.get_data::<Shared>()?.borrow_mut().fire(id)
}

/// `app.setInterval(cExpr, nMilliseconds)`: run the expression (or a function) every period
/// until it is cleared.
pub(crate) fn set_interval(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    set(args, Cadence::Repeat, ctx)
}

/// `app.setTimeOut(cExpr, nMilliseconds)`: run the expression (or a function) once, after the
/// period.
pub(crate) fn set_time_out(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    set(args, Cadence::Once, ctx)
}

fn set(args: &[JsValue], cadence: Cadence, ctx: &mut Context) -> JsResult<JsValue> {
    let handle = ObjectInitializer::new(ctx).build();
    if ctx.get_data::<Shared>().is_none() {
        return Ok(handle.into());
    }
    let what = arg(args, 0);
    let code = match what.as_callable() {
        Some(f) => Code::Function(f.clone()),
        None => {
            let limit_error = format!("the timer's script is too long (the limit is {} KiB)", MAX_SCRIPT_BYTES / 1024);
            let source = text_with_budget(&what, ctx, MAX_SCRIPT_BYTES, &limit_error)?;
            Code::Source(source)
        }
    };
    let ms = arg(args, 1).to_number(ctx)?;
    // A missing, negative or NaN period runs as soon as allowed; the float cast saturates.
    let period_ms = (ms as u32).max(MIN_TIMER_MS);
    let Some(timers) = ctx.get_data::<Shared>() else { return Ok(handle.into()) };
    timers.borrow_mut().register(handle.clone(), code, period_ms, cadence)?;
    Ok(handle.into())
}

/// `app.clearInterval(oInterval)` and `app.clearTimeOut(oTime)`: forget the timer the object
/// stands for. Anything else, or a timer already gone, is ignored.
pub(crate) fn clear(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    if let Some(o) = arg(args, 0).as_object()
        && let Some(timers) = ctx.get_data::<Shared>()
    {
        timers.borrow_mut().clear(&o);
    }
    Ok(JsValue::undefined())
}
