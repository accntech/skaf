//! `toSource()` on objects and arrays, which older forms use to keep state in a field or a
//! global as text (#269, ported from #344). It writes a JavaScript literal of the value; scripts
//! here can't `eval` it back, since strings never compile. Plain data only: strings, numbers,
//! booleans, null, undefined, arrays and objects of them. Functions and cycles are refused, and
//! so is a value past the depth, size or length bounds, rather than writing something that
//! reads as another value.

use super::host::{error, function, s, text};
use super::{Context, JsArray, JsObject, JsResult, JsValue, NativeFunction, js_string};
use boa_engine::property::{PropertyDescriptor, PropertyKey};

/// Deepest nesting written.
const MAX_DEPTH: usize = 64;
/// Most values (each array item, property and the value itself) written.
const MAX_VALUES: usize = 10_000;
/// Longest source written, in bytes.
const MAX_BYTES: usize = 1 << 20;

/// Install `toSource` on `Object.prototype` (arrays inherit it), not enumerable, as in the
/// engines that had it.
pub(crate) fn install(ctx: &mut Context) -> JsResult<()> {
    let descriptor = PropertyDescriptor::builder()
        .value(function(ctx, NativeFunction::from_fn_ptr(to_source)))
        .configurable(true)
        .writable(true)
        .enumerable(false);
    ctx.intrinsics().constructors().object().prototype().define_property_or_throw(js_string!("toSource"), descriptor, ctx).map(|_| ())
}

fn to_source(this: &JsValue, _: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let mut writer = Writer { output: String::new(), remaining: MAX_VALUES, budget: MAX_BYTES, ancestors: Vec::new() };
    writer.value(this, ctx)?;
    Ok(s(&writer.output))
}

struct Writer {
    output: String,
    remaining: usize,
    budget: usize,
    ancestors: Vec<JsObject>,
}

impl Writer {
    fn append(&mut self, part: &str) -> JsResult<()> {
        if part.len() > MAX_BYTES - self.output.len() {
            return Err(error("toSource: the result would be too long"));
        }
        self.output.push_str(part);
        Ok(())
    }

    fn account(&mut self, bytes: usize) -> JsResult<()> {
        self.budget = self.budget.checked_sub(bytes).ok_or_else(|| error("toSource: the result would be too long"))?;
        Ok(())
    }

    fn value(&mut self, value: &JsValue, ctx: &mut Context) -> JsResult<()> {
        self.remaining = self.remaining.checked_sub(1).ok_or_else(|| error("toSource: the value has too many parts"))?;
        let start = self.output.len();
        if value.is_callable() {
            return Err(error("toSource: functions can't be written"));
        }
        if let Some(object) = value.as_object() {
            self.container(&object, ctx)?;
        } else if let Some(string) = value.as_string() {
            if string.len() > self.budget {
                return Err(error("toSource: the result would be too long"));
            }
            self.quoted(&string.to_std_string_escaped())?;
        } else if value.is_null() {
            self.append("null")?;
        } else if value.is_undefined() {
            self.append("undefined")?;
        } else {
            self.append(&text(value, ctx)?)?;
        }
        self.account(self.output.len() - start)
    }

    fn container(&mut self, object: &JsObject, ctx: &mut Context) -> JsResult<()> {
        if self.ancestors.contains(object) {
            return Err(error("toSource: the value refers to itself"));
        }
        if self.ancestors.len() >= MAX_DEPTH {
            return Err(error("toSource: the value is nested too deeply"));
        }
        self.ancestors.push(object.clone());
        if object.is_array() {
            let length = JsArray::from_object(object.clone())?.length(ctx)?;
            if length > self.remaining as u64 {
                return Err(error("toSource: the array is too long"));
            }
            self.append("[")?;
            for index in 0..length {
                if index > 0 {
                    self.append(", ")?;
                }
                self.value(&object.get(index, ctx)?, ctx)?;
            }
            self.append("]")?;
        } else {
            if !plain(object, ctx) {
                return Err(error("toSource: only plain objects, arrays, strings, numbers, booleans, null and undefined can be written"));
            }
            self.append("({")?;
            let mut first = true;
            for key in object.own_property_keys(ctx)? {
                let name = match &key {
                    PropertyKey::String(name) => name.to_std_string_escaped(),
                    PropertyKey::Index(index) => index.get().to_string(),
                    PropertyKey::Symbol(_) => continue,
                };
                if name == "__proto__" {
                    return Err(error("toSource: a property named __proto__ can't be written"));
                }
                self.account(name.len())?;
                if !first {
                    self.append(", ")?;
                }
                first = false;
                self.quoted(&name)?;
                self.append(":")?;
                self.value(&object.get(key, ctx)?, ctx)?;
            }
            self.append("})")?;
        }
        self.ancestors.pop();
        Ok(())
    }

    fn quoted(&mut self, value: &str) -> JsResult<()> {
        self.append("\"")?;
        let mut start = 0;
        for (offset, ch) in value.char_indices() {
            let escape = match ch {
                '\\' => "\\\\",
                '"' => "\\\"",
                '\n' => "\\n",
                '\r' => "\\r",
                '\t' => "\\t",
                '\u{2028}' => "\\u2028",
                '\u{2029}' => "\\u2029",
                ctrl if ctrl.is_control() => {
                    self.append(&value[start..offset])?;
                    self.append(&format!("\\u{:04x}", ctrl as u32))?;
                    start = offset + ch.len_utf8();
                    continue;
                }
                _ => continue,
            };
            self.append(&value[start..offset])?;
            self.append(escape)?;
            start = offset + ch.len_utf8();
        }
        self.append(&value[start..])?;
        self.append("\"")
    }
}

/// Whether `o` is a plain object: an ordinary one whose prototype is `Object.prototype` (or
/// none), so its own properties are all there is to it. A Date, a RegExp, a boxed value, a
/// proxy or a class instance holds more than a literal of its properties would give back.
fn plain(o: &JsObject, ctx: &Context) -> bool {
    if !o.is_ordinary() {
        return false;
    }
    match o.prototype() {
        None => true,
        Some(parent) => parent == ctx.intrinsics().constructors().object().prototype(),
    }
}
