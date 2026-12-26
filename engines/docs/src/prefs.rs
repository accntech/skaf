//! User settings shared by the native and browser editors.
//! Preserve the saved key names when changing the internal organization.
use crate::cmd::{
    tools::AutoCorrectPrefs,
    view::{PaperColor, ReadPageColor, TextSmoothing},
};
use serde::{Deserialize, Deserializer, Serialize, de::DeserializeOwned};
use skaf_docs_geom::Unit;
use skaf_docs_layout::display::{FormattingMarks, MarkupOptions};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Prefs {
    // View and print settings do not change the document's own formatting.
    #[serde(deserialize_with = "display_setting")]
    pub paper_color: PaperColor,
    #[serde(deserialize_with = "display_setting")]
    pub read_page_color: ReadPageColor,
    #[serde(deserialize_with = "display_setting")]
    pub text_smoothing: TextSmoothing,
    pub marks: FormattingMarks,
    pub markup: MarkupOptions,
    pub print_markup: bool,
    pub count_notes: bool,

    // Text entry
    pub overtype: bool,
    pub insert_key_overtype: bool,
    pub typing_replaces_selection: bool,
    pub paste_adjusts_spacing: bool,
    #[serde(deserialize_with = "crate::cmd::tools::lenient_autocorrect")]
    pub autocorrect: AutoCorrectPrefs,

    // Region and proofing
    pub region: Option<String>,
    #[serde(rename = "measurementUnits")]
    pub units: Option<Unit>,
    #[serde(deserialize_with = "language_override")]
    pub default_language: Option<String>,
    pub detect_language: bool,
    pub check_spelling: bool,
    pub mark_grammar: bool,
    pub ignore_internet: bool,
    pub ignore_uppercase: bool,
    pub ignore_numbers: bool,

    // Absence of an override leaves resolution to the host.
    pub default_file_location: Option<String>,
    pub user_templates_folder: Option<String>,
    pub custom_dictionary: Option<String>,
    pub dictionaries_folder: Option<String>,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            overtype: false,
            insert_key_overtype: false,
            typing_replaces_selection: true,
            paste_adjusts_spacing: true,
            autocorrect: AutoCorrectPrefs::default(),
            paper_color: PaperColor::default(),
            read_page_color: ReadPageColor::default(),
            text_smoothing: TextSmoothing::default(),
            marks: FormattingMarks::default(),
            print_markup: false,
            markup: MarkupOptions::default(),
            count_notes: true,
            default_file_location: None,
            user_templates_folder: None,
            custom_dictionary: None,
            dictionaries_folder: None,
            region: None,
            units: None,
            default_language: None,
            check_spelling: true,
            detect_language: true,
            mark_grammar: true,
            ignore_internet: true,
            ignore_numbers: true,
            ignore_uppercase: true,
        }
    }
}

impl Prefs {
    pub fn spelling(&self) -> skaf_docs_proof::Options {
        let &Self { ignore_internet, ignore_numbers, ignore_uppercase, .. } = self;
        skaf_docs_proof::Options::new(ignore_uppercase, ignore_numbers, ignore_internet)
    }
}

// Consume the whole field before falling back. A bad nested value should
// never hide a valid sibling preference that follows it.
fn display_setting<'de, D, T>(input: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + DeserializeOwned,
{
    let raw = serde_json::Value::deserialize(input)?;
    Ok(T::deserialize(raw).unwrap_or_default())
}
fn language_override<'de, D: Deserializer<'de>>(input: D) -> Result<Option<String>, D::Error> {
    let language: Option<String> = display_setting(input)?;
    Ok(language.as_deref().and_then(skaf_docs_proof::lang::normalize_tag))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    #[test]
    fn obsolete_view_choices_do_not_reset_sibling_fields() -> serde_json::Result<()> {
        let baseline: Prefs = serde_json::from_value(json!({"checkSpelling":false}))?;
        assert_eq!(baseline.read_page_color, ReadPageColor::None);
        assert!(!baseline.check_spelling);
        for bad in [Value::Null, json!("unrecognized"), json!(42), json!({"inner":[0,1]})] {
            let settings: Prefs = serde_json::from_value(json!({
                "paperColor":bad,"readPageColor":bad,"textSmoothing":bad,"checkSpelling":false
            }))?;
            assert_eq!(settings, baseline);
        }
        Ok(())
    }

    #[test]
    fn saved_settings_use_the_public_json_keys() -> serde_json::Result<()> {
        let mut data = json!({"readPageColor":"sepia","defaultLanguage":["bogus"],"ignoreNumbers":false});
        let decoded: Prefs = serde_json::from_value(data.take())?;
        assert_eq!(decoded.read_page_color, ReadPageColor::Sepia);
        assert_eq!(decoded.default_language, None);
        assert!(!decoded.spelling().ignore_numbers());
        let saved = serde_json::to_value(&decoded)?;
        assert_eq!(saved["readPageColor"], "sepia");
        assert!(saved.get("measurementUnits").is_some());
        assert_eq!(serde_json::from_value::<Prefs>(saved)?, decoded);
        Ok(())
    }
}
