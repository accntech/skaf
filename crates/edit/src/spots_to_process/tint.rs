//! A PDF function (ISO 32000-1 §7.10) read from the document and evaluated by the renderer's own
//! evaluator, so a converted colour is the one the page already shows on screen.
//!
//! The evaluator reads one self-contained object, so the function is written out with every
//! reference replaced by what it names. A function stream's data is written decoded. A stitching
//! function whose pieces are streams can't be written that way and is refused.

use craft_pdf::cos::{Dict, Document, Object, Stream};
use craft_pdf::interpret::Function;
use craft_pdf::syntax::object::{FromBytes, Object as Parsed};

/// Nesting followed while writing a function out.
const MAX_DEPTH: usize = 16;
/// Values written out for one function.
const MAX_VALUES: usize = 1 << 16;
/// The most a function stream's data may decode to.
const MAX_DATA: usize = 16 << 20;

/// A function and the number of inputs its `/Domain` gives it.
pub(super) struct Func {
    f: Function,
    inputs: usize,
}

impl Func {
    /// The function `obj` names, or why it can't be read.
    pub(super) fn load(doc: &Document, obj: &Object) -> Result<Self, String> {
        let whole = Materialize { doc, remaining: MAX_VALUES }.value(obj, 0, true)?;
        let dict = whole.as_dict().ok_or("it is not a function")?;
        let inputs = dict.get(b"Domain").and_then(Object::as_array).map_or(0, |v| v.len() / 2);
        let mut encoded = Vec::new();
        craft_pdf::cos::serialize(&whole, &mut encoded);
        let parsed = Parsed::from_bytes(&encoded).ok_or("it is not a function")?;
        Function::new(&parsed).map(|f| Self { f, inputs }).ok_or_else(|| "it is not a function the renderer evaluates".into())
    }

    pub(super) fn inputs(&self) -> usize {
        self.inputs
    }

    /// The outputs for `input`, or `None` when the function fails on it.
    pub(super) fn eval(&self, input: &[f64]) -> Option<Vec<f64>> {
        let converted = input.iter().copied().map(|x| x as f32).collect();
        self.f.eval(converted).map(|values| values.iter().copied().map(f64::from).collect())
    }
}

struct Materialize<'d> {
    doc: &'d Document,
    remaining: usize,
}

impl Materialize<'_> {
    fn value(&mut self, value: &Object, depth: usize, root: bool) -> Result<Object, String> {
        if depth > MAX_DEPTH {
            return Err("it nests too deeply".into());
        }
        self.remaining = self.remaining.checked_sub(1).ok_or("it is too large")?;
        match value {
            Object::Ref(id) => {
                let referred = self.doc.get(*id);
                self.value(&referred, depth + 1, root)
            }
            Object::Array(values) => {
                if values.len() > self.remaining {
                    return Err("it is too large".into());
                }
                values.iter().map(|v| self.value(v, depth + 1, false)).collect::<Result<_, _>>().map(Object::Array)
            }
            Object::Dict(d) => self.dictionary(d, depth).map(Object::Dict),
            Object::Stream(stream) => {
                if !root {
                    return Err("one of its pieces is a stream, which is not read inside another function here".into());
                }
                let raw = stream.decoded_within(MAX_DATA).map_err(|e| format!("its data cannot be read ({e})"))?;
                let mut dict = self.dictionary(&stream.dict, depth)?;
                for key in [b"Length".as_slice(), b"Filter", b"DecodeParms", b"DL"] {
                    dict.remove(key);
                }
                Ok(Object::Stream(Stream::from_raw(dict, raw)))
            }
            scalar => Ok(scalar.clone()),
        }
    }
    fn dictionary(&mut self, d: &Dict, depth: usize) -> Result<Dict, String> {
        d.iter().try_fold(Dict::new(), |mut out, (key, value)| {
            out.set(key.clone(), self.value(value, depth + 1, false)?);
            Ok(out)
        })
    }
}
