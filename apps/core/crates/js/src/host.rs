use super::model::{DocInfo, FieldState, FieldType, Request};
use super::run::MAX_ARRAY_LENGTH;
use super::{
    Arc, BTreeSet, Context, FunctionObjectBuilder, JsArray, JsError, JsFunction, JsNativeError, JsResult, JsString, JsValue, Message, NativeFunction,
    RefCell, xfa,
};

#[derive(Default)]
pub(crate) struct Host {
    pub(crate) event_name: String,
    pub(crate) fields: Arc<Vec<FieldState>>,
    pub(crate) icons: Vec<(super::JsObject, u64)>,
    pub(crate) objects: std::collections::HashMap<(String, Option<u64>, u64), super::JsObject>,
    pub(crate) field_keys: std::collections::HashMap<(String, Option<u64>, u64), usize>,
    pub(crate) changed: BTreeSet<usize>,
    pub(crate) formatted: BTreeSet<usize>,
    pub(crate) alerts: Vec<Message>,
    pub(crate) console: Vec<String>,
    pub(crate) requests: Vec<Request>,
    pub(crate) doc: DocInfo,
    pub(crate) calculations: Vec<(usize, String)>,
    pub(crate) calculate_depth: usize,
    pub(crate) calculation_evaluations: usize,
    pub(crate) calculation_limit_exceeded: bool,
    pub(crate) calculation_work: usize,
    pub(crate) current_event: JsValue,
    pub(crate) reset_calls: usize,
    pub(crate) reset_limit_exceeded: bool,
    /// Bytes of text kept in alerts, console lines and requests, against [`xfa::MAX_PAYLOAD`].
    pub(crate) kept: usize,
    /// Bytes of text the script has added to the fields' values and colours, net of what it
    /// replaced, against [`xfa::MAX_PAYLOAD`]: each assignment alone is capped, so without this
    /// many fields could each hold a maximal array.
    pub(crate) retained: usize,
    /// Alerts, console lines and requests the limits left out.
    pub(crate) dropped: usize,
    /// Layers a script turned on or off (`ocg.state`), by their places in [`DocInfo::layers`].
    pub(crate) layers_changed: BTreeSet<usize>,
}

pub(crate) fn charge_payload(used: &mut usize, dropped: &mut usize, size: usize) -> bool {
    if size > xfa::MAX_PAYLOAD.saturating_sub(*used) {
        *dropped = dropped.saturating_add(1);
        return false;
    }
    *used += size;
    true
}

impl Host {
    /// Room for `bytes` more bytes of kept text: charged when there is, a drop counted when not.
    fn room(&mut self, bytes: usize) -> bool {
        charge_payload(&mut self.kept, &mut self.dropped, bytes)
    }

    pub(crate) fn highlight(&mut self, on: bool) {
        if self.doc.runtime_highlight == on {
            return;
        }
        if let Some(slot) = self.requests.iter().position(|r| matches!(r, Request::Highlight(_))) {
            self.requests.remove(slot);
        }
        if self.request(Request::Highlight(on)) {
            self.doc.runtime_highlight = on;
        }
    }

    pub(crate) fn go_to_page(&mut self, requested: usize) {
        let page = requested.min(self.doc.num_pages.saturating_sub(1));
        self.doc.page = page;
        self.request(Request::GoToPage(page));
    }

    fn accept_output(&mut self, count: usize, limit: usize, size: usize) -> bool {
        if count < limit {
            return self.room(size);
        }
        self.dropped = self.dropped.saturating_add(1);
        false
    }

    /// Keep message `m`, its text and title charged to the run's byte budget, up to
    /// [`xfa::MAX_ALERTS`] messages.
    pub(crate) fn alert(&mut self, m: Message) {
        if self.accept_output(self.alerts.len(), xfa::MAX_ALERTS, m.bytes()) {
            self.alerts.push(m);
        }
    }

    pub(crate) fn print(&mut self, m: String) {
        if self.accept_output(self.console.len(), xfa::MAX_CONSOLE, m.len()) {
            self.console.push(m);
        }
    }

    /// Record `r`, its names and URLs cut to a message's length, up to [`xfa::MAX_EFFECTS`]
    /// requests and the run's byte budget.
    pub(crate) fn request(&mut self, r: Request) -> bool {
        if self.requests.len() >= xfa::MAX_EFFECTS {
            self.dropped = self.dropped.saturating_add(1);
            return false;
        }
        let mut request = r;
        let trimmed = |s: &mut String| {
            *s = xfa::clip(std::mem::take(s));
            s.len()
        };
        let size = match &mut request {
            Request::Reset(names) => {
                names.iter_mut().fold(0usize, |total, name| total.saturating_add(std::mem::size_of::<String>()).saturating_add(trimmed(name)))
            }
            Request::LaunchUrl(s) | Request::Submit(s) | Request::Focus(s) | Request::OpenDoc(s) | Request::FocusField { name: s, .. } => trimmed(s),
            Request::SpawnTemplate { name, .. } | Request::SetTemplateHidden { name, .. } | Request::OpenAttachment { name, .. } => name.len(),
            _ => 0,
        };
        if !self.room(size) {
            return false;
        }
        self.requests.push(request);
        true
    }
}

pub(crate) type Shared = RefCell<Host>;

/// The host state, installed before scripts run.
pub(crate) fn host(ctx: &Context) -> JsResult<&Shared> {
    ctx.get_data::<Shared>().ok_or_else(|| error("the script host is not set up"))
}

pub(crate) fn s(v: &str) -> JsValue {
    JsValue::from(JsString::from(v))
}

pub(crate) fn text(v: &JsValue, ctx: &mut Context) -> JsResult<String> {
    if let Some(raw) = v.as_string() {
        return Ok(raw.to_std_string_escaped());
    }
    if v.is_null() || v.is_undefined() {
        return Ok(String::new());
    }
    v.to_string(ctx).map(|raw| raw.to_std_string_escaped())
}

/// [`text`] cut to a message's length ([`xfa::clip`]), without first copying all of a longer
/// string.
pub(crate) fn text_line(v: &JsValue, ctx: &mut Context) -> JsResult<String> {
    if v.is_null() || v.is_undefined() {
        return Ok(String::new());
    }
    let input = v.to_string(ctx)?;
    let (mut line, cut) = bounded_text(&input, usize::MAX, xfa::MAX_LINE);
    if cut {
        line.push('…');
    }
    Ok(line)
}

pub(crate) fn arg(args: &[JsValue], i: usize) -> JsValue {
    args.get(i).cloned().unwrap_or_default()
}

pub(crate) fn error(msg: impl Into<String>) -> JsError {
    JsNativeError::typ().with_message(msg.into()).into()
}

/// A JavaScript number for a text value that reads as one, as Acrobat's `field.value` gives.
pub(crate) fn as_number(t: &str) -> Option<f64> {
    let input = t.trim();
    match input.as_bytes() {
        [] | [b'+', ..] => None,
        [b'0', second, ..] if *second != b'.' => None,
        _ => input.parse::<f64>().ok().filter(|value| value.is_finite()),
    }
}

pub(crate) fn function(ctx: &mut Context, f: NativeFunction) -> JsFunction {
    FunctionObjectBuilder::new(ctx.realm(), f).build()
}

/// Format exactly the escaped UTF-8 representation used by `text`, refusing a
/// write before it exceeds the remaining aggregate budget. No full Rust copy of
/// an oversized JavaScript string is made just to discover its byte length.
pub(crate) fn text_with_budget(v: &JsValue, ctx: &mut Context, remaining: usize, limit_error: &str) -> JsResult<String> {
    if v.is_null() || v.is_undefined() {
        return Ok(String::new());
    }
    let units = v.to_string(ctx)?;
    if units.len() > remaining {
        return Err(error(limit_error));
    }
    let (result, cut) = bounded_text(&units, remaining, usize::MAX);
    if cut { Err(error(limit_error)) } else { Ok(result) }
}

/// Stop Boa's escaped-string formatter when either the byte or character allowance runs out.
fn bounded_text(units: &JsString, bytes: usize, characters: usize) -> (String, bool) {
    use std::fmt::{self, Write};
    struct Buffer {
        text: String,
        bytes: usize,
        chars: usize,
    }
    impl Write for Buffer {
        fn write_str(&mut self, s: &str) -> fmt::Result {
            for ch in s.chars() {
                self.write_char(ch)?;
            }
            Ok(())
        }
        fn write_char(&mut self, ch: char) -> fmt::Result {
            if self.chars == 0 || ch.len_utf8() > self.bytes {
                return Err(fmt::Error);
            }
            self.bytes -= ch.len_utf8();
            self.chars -= 1;
            self.text.push(ch);
            Ok(())
        }
    }
    let mut buf = Buffer { text: String::with_capacity(units.len().min(bytes).min(characters)), bytes, chars: characters };
    let cut = write!(&mut buf, "{}", units.display_escaped()).is_err();
    (buf.text, cut)
}

pub(crate) fn strings(v: &JsValue, ctx: &mut Context) -> JsResult<Vec<String>> {
    const LIMIT: &str = "string array byte limit exceeded";
    if v.is_undefined() || v.is_null() {
        return Ok(Vec::new());
    }
    let Some(array) = v.as_object().filter(|o| o.is_array()) else {
        return Ok(vec![text_with_budget(v, ctx, xfa::MAX_PAYLOAD, LIMIT)?]);
    };
    let array = JsArray::from_object(array)?;
    let length = array.length(ctx)?;
    if length > MAX_ARRAY_LENGTH {
        return Err(error(format!("array length exceeds {MAX_ARRAY_LENGTH}")));
    }
    let mut available = xfa::MAX_PAYLOAD;
    (0..length)
        .map(|index| {
            let element = array.get(index, ctx)?;
            let value = text_with_budget(&element, ctx, available, LIMIT)?;
            available -= value.len();
            Ok(value)
        })
        .collect()
}

pub(crate) fn colour(c: Option<&[String]>, ctx: &mut Context) -> JsValue {
    let Some(parts) = c else { return JsArray::from_iter([s("T")], ctx).into() };
    let mut parts = parts.iter();
    let model = parts.next().map(|name| s(name));
    let channels = parts.map(|value| JsValue::from(value.parse::<f64>().unwrap_or_default()));
    JsArray::from_iter(model.into_iter().chain(channels), ctx).into()
}

// ── field objects ───────────────────────────────────────────────────────────────────────────

pub(crate) type FieldKey = (JsString, Option<u64>, u64);

/// PDF identities survive renames; name-only synthetic fields retain name lookup semantics.
pub(crate) fn field_cache_key(name: &str, id: Option<u64>, token: u64) -> (String, Option<u64>, u64) {
    (if id.is_some() { String::new() } else { name.to_string() }, id, token)
}

fn field_index(h: &Host, name: &FieldKey) -> JsResult<usize> {
    let index = match name.1 {
        Some(id) => h.field_keys.get(&(String::new(), Some(id), name.2)).copied(),
        None => {
            let field_name = name.0.to_std_string_escaped();
            h.fields.iter().position(|field| field.name == field_name)
        }
    };
    index.filter(|&i| i < h.fields.len()).ok_or_else(|| error(format!("no field named {}", name.0.to_std_string_escaped())))
}

/// Give a getter a stable view while allowing it to build Boa objects in the same context.
pub(crate) fn with_field<T>(ctx: &mut Context, key: &FieldKey, convert: impl FnOnce(&FieldState, &mut Context) -> T) -> JsResult<T> {
    let (index, snapshot) = {
        let h = host(ctx)?.borrow();
        (field_index(&h, key)?, Arc::clone(&h.fields))
    };
    Ok(convert(&snapshot[index], ctx))
}

pub(crate) fn inspect_field<T>(ctx: &Context, key: &FieldKey, getter: impl FnOnce(&FieldState) -> T) -> JsResult<T> {
    let h = host(ctx)?.borrow();
    let index = field_index(&h, key)?;
    Ok(getter(&h.fields[index]))
}

pub(crate) fn write(ctx: &Context, name: &FieldKey, change: impl FnOnce(&mut FieldState)) -> JsResult<()> {
    write_index(ctx, name, false, change)
}

/// [`write`] a new value, which the field shows through its Format script, as it shows a
/// calculated one.
pub(crate) fn write_value(ctx: &Context, name: &FieldKey, vals: Vec<String>) -> JsResult<()> {
    write_index(ctx, name, true, |field| field.value = vals)
}

fn write_index(ctx: &Context, name: &FieldKey, format: bool, change: impl FnOnce(&mut FieldState)) -> JsResult<()> {
    let mut state = host(ctx)?.borrow_mut();
    let index = field_index(&state, name)?;
    change(&mut Arc::make_mut(&mut state.fields)[index]);
    state.changed.insert(index);
    if format {
        state.formatted.insert(index);
    }
    Ok(())
}

pub(crate) fn value_of(f: &FieldState, ctx: &mut Context) -> JsValue {
    let first = f.value.first().map(String::as_str);
    if matches!(f.kind, FieldType::CheckBox | FieldType::RadioButton) {
        return s(first.unwrap_or("Off"));
    }
    if f.kind == FieldType::ListBox && f.value.len() > 1 {
        return JsArray::from_iter(f.value.iter().map(|v| s(v)), ctx).into();
    }
    let value = first.unwrap_or_default();
    as_number(value).map_or_else(|| s(value), JsValue::from)
}

/// Bytes of text in `v`, counting each string's heap size and its handle.
pub(crate) fn text_bytes(v: &[String]) -> usize {
    v.iter().fold(std::mem::size_of_val(v), |sum, value| sum.saturating_add(value.len()))
}

/// Charge the replacement of the text `old` selects from field `name` with `new_bytes` of text to
/// the run's retained-text budget; an assignment the budget has no room for is an error and
/// charges nothing.
pub(crate) fn charge(ctx: &Context, name: &FieldKey, old: impl FnOnce(&FieldState) -> usize, new_bytes: usize) -> JsResult<()> {
    let removed = inspect_field(ctx, name, old)?;
    let mut state = host(ctx)?.borrow_mut();
    let retained = state.retained.saturating_sub(removed);
    if new_bytes > xfa::MAX_PAYLOAD.saturating_sub(retained) {
        return Err(error(format!("the fields' values and colours hold more than {} bytes of text", xfa::MAX_PAYLOAD)));
    }
    state.retained = retained + new_bytes;
    Ok(())
}

pub(crate) fn kind_of(ctx: &Context, name: &FieldKey) -> JsResult<FieldType> {
    inspect_field(ctx, name, |field| field.kind)
}

/// What a field of `kind` keeps of the values assigned to it.
pub(crate) fn value_for(kind: FieldType, vals: Vec<String>) -> Vec<String> {
    let mut values = vals;
    if matches!(kind, FieldType::CheckBox | FieldType::RadioButton) {
        if let Some(i) = values.iter().position(|v| !v.is_empty() && v != "Off") {
            values.swap(0, i);
        } else {
            values.clear();
        }
    }
    if kind != FieldType::ListBox {
        values.truncate(1);
    }
    values
}

pub(crate) fn set_value(f: &mut FieldState, vals: Vec<String>) {
    f.value = value_for(f.kind, vals);
}

#[cfg(test)]
mod string_budget_review_tests {
    use super::*;
    #[test]
    fn escaped_text_budget_counts_exact_utf8_bytes() {
        let mut ctx = Context::default();
        for (script, bytes) in [("'ascii'", 5), ("'é'", 2), ("'😀'", 4), ("'\\uD800'", 6)] {
            let value = ctx.eval(boa_engine::Source::from_bytes(script)).unwrap();
            let expected = text(&value, &mut ctx).unwrap();
            assert_eq!(expected.len(), bytes);
            assert_eq!(text_with_budget(&value, &mut ctx, bytes, "text limit").unwrap(), expected);
            assert!(text_with_budget(&value, &mut ctx, bytes - 1, "text limit").is_err());
        }
        assert_eq!(text_with_budget(&JsValue::null(), &mut ctx, 0, "text limit").unwrap(), "");
    }
}
