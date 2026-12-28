//! Session view settings. The saved view and an unsaved session have
//! different defaults for table gridlines in older editor versions.
use crate::{
    cmd::{draw::DrawState, outline::OutlineState, view::ReadPageColor},
    prefs::Prefs,
};
use layout::{NumeralMode, ViewMode};
use serde::{Deserialize, Serialize};

pub(super) const DRAFT_WIDTH: f32 = 800.;

#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub enum StylesPaneDock {
    Docked(DockSide),
    Floating,
}

#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub enum DockSide {
    Right,
    Left,
}

impl Default for StylesPaneDock {
    fn default() -> Self {
        Self::Right
    }
}

#[allow(non_upper_case_globals)]
impl StylesPaneDock {
    pub const Right: Self = Self::Docked(DockSide::Right);
    pub const Left: Self = Self::Docked(DockSide::Left);

    pub fn parse(name: &str) -> Option<Self> {
        use serde::de::value::{Error, StrDeserializer};
        Self::deserialize(StrDeserializer::<Error>::new(name)).ok()
    }

    const fn persisted(self) -> (u32, &'static str) {
        match self {
            Self::Floating => (2, "float"),
            Self::Docked(DockSide::Right) => (0, "right"),
            Self::Docked(DockSide::Left) => (1, "left"),
        }
    }

    pub const fn name(self) -> &'static str {
        self.persisted().1
    }
}

impl Serialize for StylesPaneDock {
    fn serialize<S: serde::Serializer>(&self, output: S) -> Result<S::Ok, S::Error> {
        let (ordinal, label) = self.persisted();
        output.serialize_unit_variant("StylesPaneDock", ordinal, label)
    }
}

impl<'de> Deserialize<'de> for StylesPaneDock {
    fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        // A derived adapter keeps the human-readable labels and the original
        // variant indices used by binary serde formats.
        #[derive(Deserialize)]
        #[serde(rename = "StylesPaneDock")]
        enum Wire {
            #[serde(rename = "right")]
            Right,
            #[serde(rename = "left")]
            Left,
            #[serde(rename = "float")]
            Floating,
        }
        Ok(match Wire::deserialize(input)? {
            Wire::Right => Self::Right,
            Wire::Left => Self::Left,
            Wire::Floating => Self::Floating,
        })
    }
}

fn legacy_gridlines() -> bool {
    true
}
fn draft() -> f32 {
    DRAFT_WIDTH
}
fn column() -> f32 {
    300.
}
fn height() -> f32 {
    500.
}
fn scale() -> f32 {
    1.
}

// A single declaration keeps each field next to its initial value and
// wire policy. Required properties still fail when absent from a saved view.
macro_rules! view_settings {
    ($($(#[$attr:meta])* $key:ident : $ty:ty = $value:expr;)+) => {
        #[derive(Debug, Clone, Deserialize, Serialize)]
        #[serde(rename_all = "camelCase")]
        pub struct ViewState {
            $($(#[$attr])* pub $key: $ty,)+
        }

        impl Default for ViewState {
            fn default() -> Self {
                Self { $($key: $value,)+ }
            }
        }
    };
}

view_settings! {
    zoom: f32 = scale();
    mode: ViewMode = ViewMode::Print;
    read_mode: bool = false;
    focus_mode: bool = false;
    #[serde(default)] full_screen_view: bool = false;
    marks: bool = false;
    ruler: bool = true;
    gridlines: bool = false;
    #[serde(default = "legacy_gridlines")] table_gridlines: bool = false;
    nav_pane: bool = false;
    styles_pane: bool = false;
    #[serde(default)] styles_pane_dock: StylesPaneDock = StylesPaneDock::Right;
    #[serde(default)] style_inspector: bool = false;
    comments_pane: bool = false;
    #[serde(default)] clipboard_pane: bool = false;
    #[serde(default)] smart_art_pane: bool = false;
    #[serde(default)] accessibility_pane: bool = false;
    #[serde(default)] alt_text_pane: bool = false;
    #[serde(default)] format_shape_pane: bool = false;
    multi_page: bool = false;
    #[serde(default)] single_column: bool = false;
    fit: String = String::new();

    // The viewport and reading preferences belong to this device.
    #[serde(skip, default = "draft")] web_width: f32 = draft();
    #[serde(skip, default = "column")] read_width: f32 = column();
    #[serde(skip, default = "height")] read_height: f32 = height();
    #[serde(skip)] read_column_width: Option<f32> = None;
    #[serde(skip, default = "scale")] read_zoom: f32 = scale();
    #[serde(skip)] read_line_spacing: Option<f32> = None;
    #[serde(skip)] read_page_color: ReadPageColor = ReadPageColor::default();

    dark_mode: bool = false;
    show_markup: bool = true;
    track_changes_pane: bool = false;
    proofing: bool = true;
    #[serde(default)] numeral: NumeralMode = NumeralMode::default();
    #[serde(default)] hide_ink: bool = false;
    #[serde(default)] draw: DrawState = DrawState::default();
    #[serde(default)] field_codes: bool = false;
    #[serde(skip)] autofill_fields: bool = false;
    #[serde(default)] hide_white_space: bool = false;
    #[serde(default)] outline: OutlineState = OutlineState::default();
    #[serde(default)] design_mode: bool = false;
    #[serde(default)] full_screen: bool = false;
}

impl ViewState {
    pub(crate) fn follow_prefs(&mut self, prefs: &Prefs) {
        (self.proofing, self.read_page_color) = (prefs.check_spelling, prefs.read_page_color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{from_value, to_value};

    #[test]
    fn reopen_uses_device_dimensions_and_legacy_grid_policy() {
        let view = ViewState { read_width: 412., web_width: 1024., read_zoom: 3., ..ViewState::default() };
        let mut wire = to_value(&view).unwrap();
        for key in ["webWidth", "readZoom", "readWidth", "readHeight", "readPageColor"] {
            assert!(wire.get(key).is_none());
        }
        assert_eq!(wire.as_object_mut().unwrap().remove("tableGridlines"), Some(false.into()));
        let restored: ViewState = from_value(wire.clone()).unwrap();
        assert!(restored.table_gridlines);
        assert_eq!((restored.web_width, restored.read_width, restored.read_height, restored.read_zoom), (800., 300., 500., 1.));
        wire.as_object_mut().unwrap().remove("zoom");
        assert!(from_value::<ViewState>(wire).is_err());
    }

    #[test]
    fn placement_command_and_saved_values_agree() {
        for (key, dock) in [("right", StylesPaneDock::Right), ("left", StylesPaneDock::Left), ("float", StylesPaneDock::Floating)] {
            assert_eq!(to_value(dock).unwrap(), key);
            assert_eq!(from_value::<StylesPaneDock>(key.into()).unwrap(), dock);
        }
        assert!(from_value::<StylesPaneDock>("floating".into()).is_err());
    }
}
