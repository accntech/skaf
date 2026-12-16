//! The "reading colours" view setting (Acrobat's Replace Document Colors): solid text and
//! line-art paints are remapped for readability while rendering. Display only — the document
//! itself never changes. The setting flows into [`craft_pdf::raster::Options`] through
//! `RenderConfig`.

/// The reading-colours setting for one document. `params: None` means off.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReadingColors {
    /// The colours and flags, or `None` when the setting is off.
    pub params: Option<ReadingParams>,
}

/// Colours and flags of the reading-colours mapping.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReadingParams {
    /// The sRGB colour that dark paints are mapped towards.
    pub text: [u8; 3],
    /// The sRGB colour that light paints are mapped towards.
    pub background: [u8; 3],
    /// When `true`, only near-black paints are mapped; lighter ones keep their colour.
    pub only_black: bool,
    /// When `true`, line-art paints are mapped in addition to text paints.
    pub line_art: bool,
}

impl ReadingColors {
    const fn palette(text: [u8; 3], background: [u8; 3]) -> Self {
        Self { params: Some(ReadingParams { text, background, only_black: false, line_art: true }) }
    }
    pub const BLACK_ON_WHITE: Self = Self::palette([0; 3], [255; 3]);
    pub const WHITE_ON_BLACK: Self = Self::palette([255; 3], [0; 3]);
    pub const YELLOW_ON_BLACK: Self = Self::palette([255, 255, 0], [0; 3]);
    pub const GREEN_ON_BLACK: Self = Self::palette([0, 255, 0], [0; 3]);
    const NAMES: [(&'static str, Self); 4] = [
        ("black-on-white", Self::BLACK_ON_WHITE),
        ("white-on-black", Self::WHITE_ON_BLACK),
        ("yellow-on-black", Self::YELLOW_ON_BLACK),
        ("green-on-black", Self::GREEN_ON_BLACK),
    ];
    pub fn parse(mode: &str, text: Option<&str>, background: Option<&str>, only_black: Option<bool>, line_art: Option<bool>) -> Result<Self, String> {
        let mut colors = match mode {
            "off" => return Ok(Self::default()),
            "custom" => {
                if text.is_none() && background.is_none() {
                    return Err("custom needs text and background as #rrggbb".into());
                }
                let fg = text.ok_or("custom needs text as #rrggbb")?;
                let bg = background.ok_or("custom needs background as #rrggbb")?;
                Self::palette(rgb("text", fg)?, rgb("background", bg)?)
            }
            _ => Self::NAMES.into_iter().find_map(|(key, v)| (key == mode).then_some(v)).ok_or_else(|| {
                format!("unknown mode {mode:?}; expected one of: off, black-on-white, white-on-black, yellow-on-black, green-on-black, custom")
            })?,
        };
        if let Some(p) = &mut colors.params {
            p.only_black = only_black.unwrap_or(false);
            p.line_art = line_art.unwrap_or(true);
        }
        Ok(colors)
    }
    pub fn mode_name(&self) -> &'static str {
        if self.params.is_none() {
            return "off";
        }
        Self::NAMES.iter().find_map(|(name, v)| (self == v).then_some(*name)).unwrap_or("custom")
    }
    pub fn text_hex(&self) -> Option<String> {
        Some(hex(self.params?.text))
    }
    pub fn background_hex(&self) -> Option<String> {
        Some(hex(self.params?.background))
    }
}
impl From<ReadingParams> for craft_pdf::raster::ColorReplacement {
    fn from(ReadingParams { text, background, only_black, line_art }: ReadingParams) -> Self {
        Self { text, background, only_black, line_art }
    }
}
fn rgb(name: &str, value: &str) -> Result<[u8; 3], String> {
    let parsed =
        value.strip_prefix('#').filter(|v| v.len() == 6 && v.as_bytes()[0].is_ascii_hexdigit()).and_then(|s| u32::from_str_radix(s, 16).ok());
    let [_, r, g, b] =
        parsed.ok_or_else(|| format!("invalid {name} colour {value:?}; expected #rrggbb (six hex digits, e.g. #00ff00)"))?.to_be_bytes();
    Ok([r, g, b])
}
fn hex([r, g, b]: [u8; 3]) -> String {
    format!("#{:06x}", u32::from_be_bytes([0, r, g, b]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_round_trips_every_mode() {
        let off = ReadingColors::parse("off", None, None, None, None).unwrap();
        assert_eq!(off, ReadingColors::default());
        assert_eq!(off.mode_name(), "off");
        assert_eq!(off.text_hex(), None);
        assert_eq!(off.background_hex(), None);
        // `off` ignores colour and flag arguments.
        assert_eq!(ReadingColors::parse("off", Some("zzz"), Some("#000000"), Some(true), Some(false)).unwrap(), off);

        for (mode, text, background) in [
            ("black-on-white", "#000000", "#ffffff"),
            ("white-on-black", "#ffffff", "#000000"),
            ("yellow-on-black", "#ffff00", "#000000"),
            ("green-on-black", "#00ff00", "#000000"),
        ] {
            let colors = ReadingColors::parse(mode, None, None, None, None).unwrap();
            assert_eq!(colors.mode_name(), mode, "{mode}");
            assert_eq!(colors.text_hex().as_deref(), Some(text), "{mode}");
            assert_eq!(colors.background_hex().as_deref(), Some(background), "{mode}");
            let params = colors.params.unwrap();
            assert!(!params.only_black && params.line_art, "{mode}");
        }

        // The flags override the preset defaults; a changed preset is no longer one.
        let overridden = ReadingColors::parse("white-on-black", None, None, Some(true), Some(false)).unwrap();
        let params = overridden.params.unwrap();
        assert!(params.only_black && !params.line_art);
        assert_eq!(overridden.mode_name(), "custom");

        // `custom` takes either case of hex and echoes lowercase.
        let custom = ReadingColors::parse("custom", Some("#AaBbCc"), Some("#123456"), Some(true), None).unwrap();
        assert_eq!(custom.mode_name(), "custom");
        assert_eq!(custom.text_hex().as_deref(), Some("#aabbcc"));
        assert_eq!(custom.background_hex().as_deref(), Some("#123456"));
        let params = custom.params.unwrap();
        assert!(params.only_black && params.line_art);
    }

    #[test]
    fn parse_rejects_unknown_mode() {
        assert_eq!(
            ReadingColors::parse("nope", None, None, None, None),
            Err("unknown mode \"nope\"; expected one of: off, black-on-white, white-on-black, yellow-on-black, green-on-black, custom".to_string())
        );
    }

    #[test]
    fn parse_rejects_malformed_hex() {
        for bad in ["zzz", "000000", "#000", "#0000000", "#00g000", ""] {
            assert_eq!(
                ReadingColors::parse("custom", Some(bad), Some("#000000"), None, None),
                Err(format!("invalid text colour {bad:?}; expected #rrggbb (six hex digits, e.g. #00ff00)")),
                "{bad}"
            );
        }
        assert_eq!(
            ReadingColors::parse("custom", Some("#000000"), Some("ffffff"), None, None),
            Err("invalid background colour \"ffffff\"; expected #rrggbb (six hex digits, e.g. #00ff00)".to_string())
        );
    }

    #[test]
    fn parse_rejects_custom_missing_colours() {
        assert_eq!(ReadingColors::parse("custom", None, None, None, None), Err("custom needs text and background as #rrggbb".to_string()));
        assert_eq!(ReadingColors::parse("custom", None, Some("#000000"), None, None), Err("custom needs text as #rrggbb".to_string()));
        assert_eq!(ReadingColors::parse("custom", Some("#000000"), None, None, None), Err("custom needs background as #rrggbb".to_string()));
    }
}
