//! Formatting records for text, paragraphs and tables.
//!
//! An absent optional property leaves the existing or inherited value in
//! effect. Explicit values, including false and zero, can override the base.
//! See [`CharProps::overlay`] for how one layer of character formatting is
//! added to another.

use serde::{Deserialize, Serialize};

#[cfg(not(feature = "reader-schema"))]
mod char_props;
#[cfg(not(feature = "reader-schema"))]
mod color;
#[cfg(not(feature = "reader-schema"))]
mod para_props;
mod table_props;

#[cfg(not(feature = "reader-schema"))]
pub use char_props::{
    CharProps, CombineBrackets, DEFAULT_FONT_SIZE, EastAsianLayout, EmphasisMark, Highlight, Ligatures, NumChange, NumeralForm, NumeralSpacing,
    PropChange, RunShading, SmartTag, SmartTagProperty, ThemeFont, Underline, VertAlign,
};
#[cfg(not(feature = "reader-schema"))]
pub use color::{Rgb, TextColor};
#[cfg(feature = "reader-schema")]
pub use skaf_docs_model::props::*;
#[cfg(not(feature = "reader-schema"))]
mod office;
#[cfg(not(feature = "reader-schema"))]
pub use office::{BreakClear, Kashida, LinkHistory};
#[cfg(not(feature = "reader-schema"))]
pub use para_props::{
    Align, Border, BorderStyle, Borders, LineSpacing, NumRef, ParaProps, ParagraphTextDirection, Shading, ShadingPattern, ShadingTheme,
    ShadingThemeColor, TAB_POS_EPS, TabAlign, TabLeader, TabStop, TextAlignment, TextFrame,
};
pub use table_props::{
    CellDiagonalBorders, CellMergeChange, CellPicture, CellProps, CellThemeFill, HeightRule, MergeMark, PictureRepeat, RowProps, TableFloat,
    TableIndent, TableIndentKind, TableLook, TableLookOption, TableProps, TextDirection, TextVert, VAlign, VMerge, anchor_ooxml, valign_from_anchor,
};

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn color_channel_order_and_hex_case() {
        let sample = Rgb(255, 0, 16);
        assert_eq!(sample.hex(), "FF0010");
        assert_eq!(Rgb::parse("#FF0010"), Some(sample));
        for invalid in ["zzzzzz", "é1234"] {
            assert!(Rgb::parse(invalid).is_none(), "{invalid:?}");
        }
    }

    #[test]
    fn rgb_digits_admit_one_optional_hash_and_no_signs() {
        for sample in ["ff0000", "#ff0000"] {
            assert_eq!(Rgb::parse(sample), Some(Rgb(255, 0, 0)));
        }
        for invalid in ["+1+2+3", "-1-2-3", "##ff0000", "ff00 0"] {
            assert!(Rgb::parse(invalid).is_none(), "{invalid:?}");
        }
    }

    #[test]
    fn an_inherited_character_value_is_untouched_by_a_patch() {
        let initial: CharProps = serde_json::from_value(json!({ "bold": true, "size": 12.0 })).unwrap();
        let changes: CharProps = serde_json::from_value(json!({ "italic": true, "size": 14.0 })).unwrap();
        let combined = initial.clone().overlaid(&changes);
        assert_eq!(serde_json::to_value(combined).unwrap(), json!({ "bold": true, "italic": true, "size": 14.0 }));
        assert_eq!(initial.size, Some(12.0));
    }

    #[test]
    fn a_nil_border_erases_only_the_sides_it_addresses() {
        let small = Border::single(0.5);
        let large = Border::single(2.0);
        let cleared = Border { style: BorderStyle::None, color: None, metrics: From::from((0.0, 0.0)) };
        let mut grid = Borders::all(small);
        let override_top = Borders { outer: [Some(large), None, None, None], ..Default::default() };
        grid.overlay(&override_top);
        assert_eq!([grid.outer[0], grid.outer[2], grid.seams[0]], [Some(large), Some(small), Some(small)]);

        grid.overlay(&Borders::box_(cleared));
        let snapshot = grid;
        grid.overlay(&Borders::default());
        assert_eq!(grid, snapshot);
        assert_eq!([grid.outer[0], grid.outer[3], grid.outer[2], grid.outer[1]], [Some(cleared); 4]);
        assert_eq!(grid.seams[0], Some(small));
    }

    #[test]
    fn each_advertised_underline_and_highlight_value_has_a_distinct_xml_name() {
        let underlines = Underline::ALL.map(|underline| underline.ooxml());
        for (index, name) in underlines.iter().enumerate() {
            assert!(!underlines[..index].contains(name));
            assert_eq!(Underline::from_ooxml(name), Underline::ALL[index]);
        }
        let highlights = Highlight::ALL.map(|highlight| highlight.ooxml());
        for (index, name) in highlights.iter().enumerate() {
            assert!(!highlights[..index].contains(name));
            assert_eq!(Highlight::from_ooxml(name), Highlight::ALL[index]);
        }
    }

    #[test]
    fn saved_legacy_dash_spellings_are_plain_dashes() {
        for input in ["dash", "dashHeavy"] {
            let saved: Underline = serde_json::from_value(json!(input)).unwrap();
            assert_eq!((saved, serde_json::to_value(saved).unwrap()), (Underline::Dash, json!("dash")));
        }
    }

    #[test]
    fn new_heavy_dashes_round_trip_as_dashed_heavy() {
        let saved: Underline = serde_json::from_value(json!("dashedHeavy")).unwrap();
        assert_eq!(saved, Underline::DashHeavy);
        assert_eq!(serde_json::to_value(saved).unwrap(), json!("dashedHeavy"));
        assert_eq!(Underline::from_ooxml("dashedHeavy"), saved);
    }

    #[test]
    fn ligature_flags_spell_every_ooxml_combination_in_specification_order() {
        let words = ["standard", "contextual", "historical", "discretional"];
        let spell = |flags: [bool; 4]| {
            let selected: Vec<_> = words.into_iter().zip(flags).filter_map(|(word, on)| on.then_some(word)).collect();
            match selected.as_slice() {
                [] => "none".to_owned(),
                [_, _, _, _] => "all".to_owned(),
                [first, rest @ ..] => {
                    let mut result = (*first).to_owned();
                    for part in rest {
                        let (initial, suffix) = part.split_at(1);
                        result.push_str(&initial.to_ascii_uppercase());
                        result.push_str(suffix);
                    }
                    result
                }
            }
        };

        let mut actual = std::collections::HashSet::new();
        for option in Ligatures::all() {
            let name = spell([option.standard, option.contextual, option.historical, option.discretional]);
            assert!(actual.insert(name.clone()), "repeated ligature name {name}");
            assert_eq!(name, option.ooxml());
            assert_eq!(Ligatures::from_ooxml(&name), Some(option), "{name}");
        }
        assert_eq!(actual.len(), 16);
        for invalid in ["", "Standard", "contextualStandard", "standardstandard", "allx"] {
            assert!(Ligatures::from_ooxml(invalid).is_none(), "{invalid:?}");
        }
    }

    #[test]
    fn writing_directions_cycle_and_read_older_ooxml_names() {
        use TextDirection::{Down, Horizontal, Up};
        for (current, following) in [(Horizontal, Down), (Down, Up), (Up, Horizontal)] {
            assert_eq!(current.next(), following);
            assert_eq!(TextDirection::from_ooxml(current.ooxml()), current);
        }
        for (spelling, expected) in [("rl", Down), ("lr", Up), ("tbRlV", Down), ("tb", Horizontal), ("lrTbV", Horizontal), ("é?", Horizontal)] {
            assert_eq!(TextDirection::from_ooxml(spelling), expected, "{spelling}");
        }
    }

    #[test]
    fn text_color_input_allows_hex_and_automatic_values_without_changing_wire_shape() {
        let ink = TextColor::explicit(Rgb(27, 22, 17));
        let auto = TextColor::Auto;
        for (value, color) in [
            (json!("1B1611"), ink),
            (json!("#1b1611"), ink),
            (json!("auto"), auto),
            (json!("Automatic"), auto),
            (json!({ "Rgb": "1B1611" }), ink),
            (json!({ "Rgb": [27, 22, 17] }), ink),
            (json!("Auto"), auto),
        ] {
            assert_eq!(serde_json::from_value::<TextColor>(value).unwrap(), color);
        }
        assert_eq!(serde_json::to_value(ink).unwrap(), json!({ "Rgb": [27, 22, 17] }));
        assert_eq!(serde_json::to_string(&auto).unwrap(), "\"Auto\"");

        for invalid in [
            json!("1B161"),
            json!("zzzzzz"),
            json!(""),
            json!({ "Rgb": "1B16" }),
            json!({ "Rgb": [1, 2] }),
            json!({ "Hex": [1, 2, 3] }),
            json!(7),
            json!([27, 22, 17]),
        ] {
            let result = serde_json::from_value::<TextColor>(invalid.clone());
            assert!(result.is_err(), "{invalid}");
        }
        let formatted: CharProps = serde_json::from_value(json!({ "color": "#1B1611", "bold": true })).unwrap();
        assert_eq!(formatted.color, Some(ink));
        assert_eq!(formatted.bold, Some(true));
    }

    #[test]
    fn rgb_wire_values_validate_channel_count_and_bounds() {
        let canonical = Rgb(27, 22, 17);
        for input in [json!("#1b1611"), json!("1B1611"), json!([27, 22, 17])] {
            let actual: Rgb = serde_json::from_value(input).unwrap();
            assert_eq!(actual, canonical);
            assert_eq!(serde_json::to_string(&actual).unwrap(), "[27,22,17]");
        }
        for invalid in [
            json!([27, 22]),
            json!([27, 22, 17, 0]),
            json!([27, 22, 300]),
            json!([-1, 0, 0]),
            json!("auto"),
            json!("1B161"),
            json!(""),
            json!(7),
            Value::Null,
            json!({ "r": 1 }),
        ] {
            assert!(serde_json::from_value::<Rgb>(invalid.clone()).is_err(), "{invalid}");
        }
    }

    #[test]
    fn unset_character_properties_do_not_appear_in_saved_json() {
        let value = json!({ "bold": true });
        let decoded: CharProps = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(decoded.bold, Some(true));
        assert_eq!(serde_json::to_value(decoded).unwrap(), value);
    }

    #[test]
    fn direct_font_changes_keep_the_font_used_for_a_symbol() {
        let without_symbol: CharProps = serde_json::from_value(json!({ "font": "Arial" })).unwrap();
        assert!(without_symbol.sym_font.is_none());
        let with_symbol: CharProps = serde_json::from_value(json!({ "font": "Arial", "symFont": "Wingdings" })).unwrap();
        let saved = serde_json::to_value(&with_symbol).unwrap();
        assert_eq!(saved.get("symFont"), Some(&json!("Wingdings")));
        assert_eq!(serde_json::from_value::<CharProps>(saved).unwrap(), with_symbol);
        let different: CharProps = serde_json::from_value(json!({ "font": "Times New Roman" })).unwrap();
        let adjusted = with_symbol.clone().overlaid(&different);
        assert_eq!(adjusted.font.as_deref(), Some("Times New Roman"));
        assert_eq!(adjusted.sym_font.as_deref(), Some("Wingdings"));
        assert_eq!(with_symbol.cleared().sym_font.as_deref(), Some("Wingdings"));
    }

    #[test]
    fn east_asian_font_delta_can_keep_or_remove_its_theme_reference() {
        let font = |name: &str, theme| CharProps { font_ea: Some(name.into()), font_ea_theme: theme, ..CharProps::default() };
        let slot = Some(ThemeFont::MinorEastAsia);
        let defaults = font("Times New Roman", slot);
        let direct = font("SimSun", None);
        let actual = defaults.overlaid(&direct);
        assert_eq!((actual.font_ea.as_deref(), actual.font_ea_theme), (Some("SimSun"), None));

        let themed = font("SimSun", slot);
        for changed in [font("MS Mincho", slot), direct] {
            let delta = changed.clone().minus(&themed);
            assert_eq!(themed.clone().overlaid(&delta), changed);
        }
    }
}
