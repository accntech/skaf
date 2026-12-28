//! Build-time selection rules for the optional typeface bundles.
pub const WHOLE_CJK_FAMILIES: [&str; 3] = ["Shippori Mincho", "BIZ UDPGothic", "BIZ UDMincho"];
pub const MAX_OTHER_CJK_BYTES: u64 = 4 * 1024 * 1024;
pub const NATIVE_UI_CJK_FAMILIES: [&str; 1] = ["LXGW WenKai Lite"];
pub const MAX_NATIVE_UI_CJK_BYTES: u64 = 16 * 1024 * 1024;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CjkSizeDecision {
    Embed,
    Skip,
    Reject,
}
pub fn is_cjk_script(tag: &str) -> bool {
    let value = tag.trim();
    matches!(value.split_once('-').map_or(value, |pair| pair.0), "Hani" | "Hans" | "Hant" | "Jpan" | "Kore" | "Hang")
}
pub fn has_script_tag<S: AsRef<str>>(scripts: &[S], script: &str) -> bool {
    scripts.iter().map(|s| s.as_ref().trim()).any(|code| code == script)
}
pub fn cjk_cap_bytes(family: &str, wasm: bool) -> u64 {
    match wasm || !NATIVE_UI_CJK_FAMILIES.contains(&family) {
        true => MAX_OTHER_CJK_BYTES,
        false => MAX_NATIVE_UI_CJK_BYTES,
    }
}
pub fn cjk_size_decision(family: &str, bytes: u64, wasm: bool, required: bool) -> CjkSizeDecision {
    match (WHOLE_CJK_FAMILIES.contains(&family) || bytes <= cjk_cap_bytes(family, wasm), required) {
        (true, _) => CjkSizeDecision::Embed,
        (false, true) => CjkSizeDecision::Reject,
        (false, false) => CjkSizeDecision::Skip,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Check that a required Chinese manifest needs an exact `Hans` script tag and does not accept
    /// Traditional or region-suffixed tags.
    #[test]
    fn a_required_chinese_manifest_needs_an_exact_hans_entry() {
        assert!(has_script_tag(&["Hans", "Latn"], "Hans"));
        assert!(has_script_tag(&[" Latn ", " Hans "], "Hans"));
        assert!(!has_script_tag(&["Hant", "Latn"], "Hans"), "Traditional Chinese is not the required Simplified face");
        assert!(!has_script_tag(&["Hans-HK", "Latn"], "Hans"), "a regional tag is not the required Hans entry");
        assert!(!has_script_tag(&["Hani", "Jpan", "Kore"], "Hans"));
    }

    /// Check that a native Chinese face over its cap is rejected when required, skipped when optional, and
    /// uses the web cap on the web.
    #[test]
    fn a_required_native_chinese_face_over_its_cap_is_rejected_not_skipped() {
        let at_cap = MAX_NATIVE_UI_CJK_BYTES;
        assert_eq!(cjk_size_decision("LXGW WenKai Lite", at_cap, false, true), CjkSizeDecision::Embed);
        assert_eq!(cjk_size_decision("LXGW WenKai Lite", at_cap + 1, false, true), CjkSizeDecision::Reject);
        assert_eq!(cjk_size_decision("LXGW WenKai Lite", at_cap + 1, false, false), CjkSizeDecision::Skip);
        // The web build keeps the smaller general cap even for the native Chinese family.
        assert_eq!(cjk_size_decision("LXGW WenKai Lite", MAX_OTHER_CJK_BYTES + 1, true, true), CjkSizeDecision::Reject);
        // Japanese document/UI families are embedded whole.
        assert_eq!(cjk_size_decision("BIZ UDPGothic", u64::MAX, false, true), CjkSizeDecision::Embed);
        assert_eq!(cjk_cap_bytes("LXGW WenKai Lite", false), MAX_NATIVE_UI_CJK_BYTES);
        assert_eq!(cjk_cap_bytes("LXGW WenKai Lite", true), MAX_OTHER_CJK_BYTES);
    }
}
