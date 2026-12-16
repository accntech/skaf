//! Document-bound icon handles. Only object identities minted by this host are accepted.
use crate::host::{FieldKey, arg, error, host, inspect_field, write};
use crate::{Attribute, Context, JsResult, JsValue, ObjectInitializer};

/// Accept omitted/normal face zero only; reject unsupported icon states before touching a field.
fn normal_face(args: &[JsValue], index: usize, c: &mut Context) -> JsResult<()> {
    match args.get(index).filter(|v| !v.is_undefined()) {
        Some(face) if face.to_number(c)? != 0.0 => Err(error("only normal icon face 0 is supported")),
        _ => Ok(()),
    }
}
/// Return a context-minted normal-icon handle, reusing object identity and enforcing the handle limit.
pub(crate) fn get(_: &JsValue, args: &[JsValue], name: &FieldKey, c: &mut Context) -> JsResult<JsValue> {
    normal_face(args, 0, c)?;
    let Some(id) = button_icon(c, name)? else {
        return Ok(JsValue::null());
    };
    let slot = {
        let state = host(c)?.borrow();
        match state.icons.binary_search_by_key(&id, |(_, id)| *id) {
            Ok(at) => return Ok(state.icons[at].0.clone().into()),
            Err(_) if state.icons.len() >= 4096 => return Err(error("too many icon handles")),
            Err(at) => at,
        }
    };
    let handle = ObjectInitializer::new(c).property(crate::js_string!("name"), JsValue::null(), Attribute::READONLY).build();
    host(c)?.borrow_mut().icons.insert(slot, (handle.clone(), id));
    Ok(handle.into())
}
/// Stage a normal-icon copy/clear only for a handle minted in this context, refusing forged objects.
pub(crate) fn set(_: &JsValue, args: &[JsValue], name: &FieldKey, c: &mut Context) -> JsResult<JsValue> {
    normal_face(args, 1, c)?;
    button_icon(c, name)?;
    let value = arg(args, 0);
    let id = if value.is_null() {
        None
    } else {
        let invalid = || error("buttonSetIcon requires an icon from this document");
        let handle = value.as_object().ok_or_else(invalid)?;
        let state = host(c)?.borrow();
        Some(state.icons.iter().find_map(|(object, id)| (object == &handle).then_some(*id)).ok_or_else(invalid)?)
    };
    write(c, name, |f| {
        f.icon = id;
        f.icon_written = true;
    })?;
    Ok(JsValue::undefined())
}

fn button_icon(ctx: &Context, key: &FieldKey) -> JsResult<Option<u64>> {
    inspect_field(ctx, key, |field| (field.kind == crate::FieldType::Button).then_some(field.icon))?
        .ok_or_else(|| error("icons require a push button"))
}
