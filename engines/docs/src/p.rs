//! Extract parameters for the JSON command protocol.
use crate::CmdError;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;

pub fn str<'a>(args: &'a Value, name: &str) -> Option<&'a str> {
    args.get(name)?.as_str()
}
pub fn bool(args: &Value, name: &str) -> Option<bool> {
    args.get(name)?.as_bool()
}
pub fn value(args: &Value) -> Option<&Value> {
    args.get("value")
}

pub fn f32(args: &Value, name: &str) -> Option<f32> {
    let narrowed = args.get(name)?.as_f64()? as f32;
    narrowed.is_finite().then_some(narrowed)
}

pub fn u64(args: &Value, name: &str) -> Option<u64> {
    let value = args.get(name)?;
    if let Some(exact) = value.as_u64() {
        return Some(exact);
    }
    let number = value.as_f64()?;
    (number.is_finite() && number >= 0.).then_some(number as u64)
}

pub fn page_index(page: u64) -> usize {
    usize::try_from(page).unwrap_or(usize::MAX).saturating_sub(1)
}

fn missing(name: &str, kind: &str) -> CmdError {
    CmdError::Params(format!("`{name}` ({kind}) is required"))
}

pub fn req_str<'a>(args: &'a Value, name: &str) -> Result<&'a str, CmdError> {
    str(args, name).ok_or_else(|| missing(name, "string"))
}

pub fn req_f32(args: &Value, name: &str) -> Result<f32, CmdError> {
    f32(args, name).ok_or_else(|| missing(name, "number"))
}

fn invalid(e: serde_json::Error) -> CmdError {
    CmdError::Params(e.to_string())
}

/// Parse a partial update directly from the borrowed command. Null properties
/// have no effect. Reject non-null keys that the target can't represent.
pub fn props<T: DeserializeOwned + Serialize>(args: &Value, name: &str) -> Result<Option<T>, CmdError> {
    let Some(raw) = args.get(name) else { return Ok(None) };
    let parsed = T::deserialize(raw).map_err(invalid)?;
    if let Some(source) = raw.as_object()
        && source.values().any(|v| !v.is_null())
        && let Value::Object(supported) = serde_json::to_value(&parsed).map_err(invalid)?
        && let Some((unknown, _)) = source.iter().find(|(key, v)| !v.is_null() && !supported.contains_key(*key))
    {
        return Err(CmdError::Params(format!("unknown field `{unknown}` in `{name}`")));
    }
    Ok(Some(parsed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn conversion_preserves_large_integers_and_refuses_float_overflow() {
        let data = json!({"exact":u64::MAX,"small":0.6,"negative":-0.5,"overflow":1e200});
        assert_eq!(u64(&data, "exact"), Some(u64::MAX));
        assert_eq!(u64(&data, "small"), Some(0));
        assert!(u64(&data, "negative").is_none());
        assert!(req_f32(&data, "overflow").is_err());
        assert_eq!(page_index(0), page_index(1));
        assert_eq!(page_index(u64::MAX), usize::MAX - 1);
    }

    #[test]
    fn unknown_null_overlay_is_inert_but_non_null_is_an_error() {
        use crate::doc::CharProps;
        let mut request = json!({"style":{"bold":true,"extra":null}});
        assert_eq!(props::<CharProps>(&request, "style").unwrap().unwrap().bold, Some(true));
        request["style"]["extra"] = true.into();
        assert!(matches!(props::<CharProps>(&request, "style"), Err(CmdError::Params(_))));
    }
}
