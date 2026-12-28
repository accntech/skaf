//! Scalar conversion at the XML boundary.
macro_rules! integer {
    ($func:ident,$kind:ty) => {
        pub fn $func(raw: &str) -> Option<$kind> {
            raw.trim().parse::<$kind>().ok()
        }
    };
}
integer!(to_i64, i64);
integer!(to_i32, i32);
integer!(to_u32, u32);
pub fn to_bool(raw: &str) -> Option<bool> {
    let v = raw.trim();
    if ["true", "t", "1", "on"].contains(&v) {
        Some(true)
    } else if ["false", "f", "0", "off"].contains(&v) {
        Some(false)
    } else {
        None
    }
}
pub fn to_f64(raw: &str) -> Option<f64> {
    let n = raw.trim().parse::<f64>().ok()?;
    n.is_finite().then_some(n)
}
pub fn to_i64_lossy(raw: &str) -> Option<i64> {
    if let Some(exact) = to_i64(raw) {
        return Some(exact);
    }
    const CAP: f64 = 9e18;
    Some(to_f64(raw)?.clamp(-CAP, CAP).trunc() as i64)
}
pub fn to_i32_lossy(raw: &str) -> Option<i32> {
    let n = to_i64_lossy(raw)?;
    Some(i32::try_from(n).unwrap_or(if n < 0 { i32::MIN } else { i32::MAX }))
}
pub fn to_u32_lossy(raw: &str) -> Option<u32> {
    Some(u32::try_from(to_i64_lossy(raw)?.max(0)).unwrap_or(u32::MAX))
}
