//! `this.getOCGs()`: the document's layers (optional content groups) as OCG objects with
//! `name`, `state` and `initState` (#169, ported from #4751). Setting `state` turns a layer on
//! or off as the Layers panel does: how the document is shown, not the document; the caller
//! reads the layers a run turned in [`crate::Outcome::layers`].

use crate::host::{arg, error, function, host, s};
use crate::{Attribute, Context, JsArray, JsResult, JsValue, NativeFunction, ObjectInitializer, js_string};

/// A layer as `getOCGs` shows it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Layer {
    pub name: String,
    /// Shown now (`ocg.state`).
    pub on: bool,
    /// Shown as the file opens (`ocg.initState`).
    pub initial: bool,
}

/// `this.getOCGs(nPage)`: every layer of the document, whatever the page (which pages a layer
/// is on isn't known here), or `null` when it has none.
pub(crate) fn get_ocgs(_: &JsValue, _: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let n = host(ctx)?.borrow().doc.layers.len();
    if n == 0 {
        return Ok(JsValue::null());
    }
    let mut items = Vec::with_capacity(n);
    for index in 0..n {
        items.push(ocg(ctx, index));
    }
    Ok(JsArray::from_iter(items, ctx).into())
}

fn ocg(ctx: &mut Context, index: usize) -> JsValue {
    fn read(_: &JsValue, _: &[JsValue], capture: &(usize, u8), ctx: &mut Context) -> JsResult<JsValue> {
        let (index, kind) = *capture;
        let doc = host(ctx)?.borrow();
        let layer = doc.doc.layers.get(index).ok_or_else(|| error("the layer is no longer available"))?;
        Ok(match kind {
            0 => s(&layer.name),
            1 => JsValue::from(layer.on),
            _ => JsValue::from(layer.initial),
        })
    }
    fn set(_: &JsValue, args: &[JsValue], index: &usize, ctx: &mut Context) -> JsResult<JsValue> {
        let on = arg(args, 0).to_boolean();
        let mut doc = host(ctx)?.borrow_mut();
        let layer = doc.doc.layers.get_mut(*index).ok_or_else(|| error("the layer is no longer available"))?;
        layer.on = on;
        doc.layers_changed.insert(*index);
        Ok(JsValue::undefined())
    }
    let [name, state, initial] = [0, 1, 2].map(|kind| function(ctx, NativeFunction::from_copy_closure_with_captures(read, (index, kind))));
    let set_state = function(ctx, NativeFunction::from_copy_closure_with_captures(set, index));
    let rw = Attribute::CONFIGURABLE | Attribute::ENUMERABLE;
    ObjectInitializer::new(ctx)
        .accessor(js_string!("name"), Some(name), None, rw)
        .accessor(js_string!("state"), Some(state), Some(set_state), rw)
        .accessor(js_string!("initState"), Some(initial), None, rw)
        .build()
        .into()
}
