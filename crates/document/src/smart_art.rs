//! Editable diagram settings and bounded outlines. Drawing code and file
//! readers share the layout IDs and keep color overrides on the outline items.

use std::{borrow::Cow, ops::Range};

use serde::{Deserialize, Serialize};

use crate::props::Rgb;

pub const MAX_ITEMS: usize = 100;
pub const MAX_TEXT: usize = 255;
pub const MAX_LEVEL: u8 = 7;

struct GalleryEntry {
    id: &'static str,
    label: &'static str,
    alias: &'static str,
    category: &'static str,
    description: &'static str,
    example: &'static [(&'static str, u8)],
}

// The order in this catalogue is also the order in the picker.
macro_rules! gallery {
    ($first:ident => $initial:expr, $($variant:ident => $entry:expr),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(rename_all = "camelCase")]
        pub enum SmartArtLayout {
            #[default]
            $first,
            $($variant),+
        }
        const GALLERY: &[GalleryEntry] = &[$initial, $($entry),+];
        impl SmartArtLayout {
            pub const ALL: [Self; GALLERY.len()] = [Self::$first, $(Self::$variant),+];
        }
    };
}

const PROJECT: &[(&str, u8)] = &[("Plan", 0), ("Build", 0), ("Test", 0), ("Ship", 0)];
const ASPECTS: &[(&str, u8)] = &[("People", 0), ("Process", 0), ("Tools", 0)];

gallery! {
    BasicList => GalleryEntry {
        id: "basicList", label: "Basic List", alias: "list", category: "List",
        description: "Arrange related items in a grid without ranking them.",
        example: &[("Ideas", 0), ("Notes", 0), ("Drafts", 0), ("Edits", 0), ("Final", 0)],
    },
    Process => GalleryEntry {
        id: "process", label: "Basic Process", alias: "basicprocess", category: "Process",
        description: "Link consecutive steps with arrows pointing to the right.",
        example: PROJECT,
    },
    Cycle => GalleryEntry {
        id: "cycle", label: "Basic Cycle", alias: "basiccycle", category: "Cycle",
        description: "Arrange a recurring sequence around a ring.",
        example: PROJECT,
    },
    Hierarchy => GalleryEntry {
        id: "hierarchy", label: "Hierarchy", alias: "hierarchy", category: "Hierarchy",
        description: "Place each child directly below its parent.",
        example: &[("Lead", 0), ("Design", 1), ("Sketches", 2), ("Build", 1), ("Code", 2), ("Tests", 2)],
    },
    Pyramid => GalleryEntry {
        id: "pyramid", label: "Basic Pyramid", alias: "basicpyramid", category: "Pyramid",
        description: "Stack levels above a wide foundation.",
        example: ASPECTS,
    },
    Radial => GalleryEntry {
        id: "radial", label: "Basic Radial", alias: "basicradial", category: "Relationship",
        description: "Use the first item as a hub and arrange the others around it.",
        example: &[("Goal", 0), ("Plan", 1), ("Build", 1), ("Test", 1), ("Ship", 1)],
    },
    Matrix => GalleryEntry {
        id: "matrix", label: "Basic Matrix", alias: "basicmatrix", category: "Matrix",
        description: "Divide a single shape into four regions.",
        example: &[("Strengths", 0), ("Weaknesses", 0), ("Chances", 0), ("Risks", 0)],
    },
    Venn => GalleryEntry {
        id: "venn", label: "Basic Venn", alias: "basicvenn", category: "Relationship",
        description: "Use intersections between circles to show shared ideas.",
        example: ASPECTS,
    },
}

impl SmartArtLayout {
    fn entry(self) -> &'static GalleryEntry {
        &GALLERY[self as usize]
    }

    pub fn id(self) -> &'static str {
        self.entry().id
    }

    pub fn from_id(id: &str) -> Option<Self> {
        let mut storage = [0; 16];
        let input = key(id, &mut storage)?;
        Self::ALL.into_iter().find(|layout| {
            let entry = layout.entry();
            input.eq_ignore_ascii_case(entry.id.as_bytes()) || input.eq_ignore_ascii_case(entry.alias.as_bytes())
        })
    }

    pub fn label(self) -> &'static str {
        self.entry().label
    }

    pub fn category(self) -> &'static str {
        self.entry().category
    }

    pub fn description(self) -> &'static str {
        self.entry().description
    }
}

crate::file_choices::native_choices! {
    #[derive(Hash)]
    SmartArtColors default Accent1 using Slots7 {
        Accent1 = N0: "accent1",
        Accent2 = N1: "accent2",
        Accent3 = N2: "accent3",
        Accent4 = N3: "accent4",
        Accent5 = N4: "accent5",
        Accent6 = N5: "accent6",
        Colorful = N6: "colorful",
    }
}

const PALETTE_LABELS: [&str; 7] = ["Accent 1", "Accent 2", "Accent 3", "Accent 4", "Accent 5", "Accent 6", "Colorful"];

impl SmartArtColors {
    pub const ALL: [Self; PALETTE_LABELS.len()] =
        [Self::Accent1, Self::Accent2, Self::Accent3, Self::Accent4, Self::Accent5, Self::Accent6, Self::Colorful];

    pub fn id(self) -> &'static str {
        self.native_name()
    }

    pub fn from_id(id: &str) -> Option<Self> {
        let mut storage = [0; 8];
        let input = key(id, &mut storage)?;
        Self::ALL.into_iter().find(|color| input.eq_ignore_ascii_case(color.id().as_bytes()))
    }

    pub fn label(self) -> &'static str {
        PALETTE_LABELS[self.ordinal()]
    }

    /// Accent 1–6 used for the given shape index.
    pub fn accent(self, i: usize) -> usize {
        if self == Self::Colorful { i % 6 + 1 } else { self.ordinal() + 1 }
    }
}

/// IDs are short ASCII words. Reject any input that cannot match one during
/// normalization, without allocating a second copy of the argument.
fn key<'a>(id: &str, bytes: &'a mut [u8]) -> Option<&'a [u8]> {
    let mut used = 0;
    for ch in id.chars() {
        if ch.is_whitespace() || matches!(ch, '-' | '_') {
            continue;
        }
        if !ch.is_ascii() {
            return None;
        }
        *bytes.get_mut(used)? = ch as u8;
        used += 1;
    }
    bytes.get(..used)
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SmartArtItem {
    pub text: String,
    #[serde(default)]
    pub level: u8,
    /// Overrides the palette color for this item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<Rgb>,
    /// Percentage of an override color to display.
    #[cfg(feature = "reader-schema")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opacity: Option<u8>,
}

impl SmartArtItem {
    pub fn new(text: impl Into<String>, level: u8) -> Self {
        Self {
            text: text.into(),
            level,
            color: None,
            #[cfg(feature = "reader-schema")]
            opacity: None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SmartArtSpec {
    pub design: DiagramDesign,
    pub items: Vec<SmartArtItem>,
}

/// Diagram layout paired with the color treatment used to draw it.
#[derive(Clone, Debug, PartialEq, Copy, Eq, Default)]
pub struct DiagramDesign {
    pub layout: SmartArtLayout,
    pub colors: SmartArtColors,
}

impl From<(SmartArtLayout, SmartArtColors)> for DiagramDesign {
    fn from((layout, colors): (SmartArtLayout, SmartArtColors)) -> Self {
        Self { layout, colors }
    }
}

mod smartartspec_wire {
    use super::*;

    #[derive(serde::Deserialize)]
    #[serde(rename = "SmartArtSpec")]
    struct Input {
        #[serde(rename = "layout")]
        layout: SmartArtLayout,
        #[serde(rename = "items", default)]
        items: Vec<SmartArtItem>,
        #[serde(rename = "colors", default)]
        colors: SmartArtColors,
    }

    impl<'de> serde::Deserialize<'de> for SmartArtSpec {
        fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
            let record = Input::deserialize(input)?;
            Ok(SmartArtSpec { design: From::from((record.layout, record.colors)), items: record.items })
        }
    }

    impl serde::Serialize for SmartArtSpec {
        fn serialize<S: serde::Serializer>(&self, output: S) -> Result<S::Ok, S::Error> {
            use serde::ser::SerializeStruct;
            let layout_value = &self.design.layout;
            let items_value = &self.items;
            let colors_value = &self.design.colors;
            let mut fields = output.serialize_struct("SmartArtSpec", 3)?;
            fields.serialize_field("layout", layout_value)?;
            fields.serialize_field("items", items_value)?;
            fields.serialize_field("colors", colors_value)?;
            fields.end()
        }
    }
}

impl SmartArtSpec {
    pub fn sample(layout: SmartArtLayout) -> Self {
        let items = layout.entry().example.iter().map(|&(label, level)| SmartArtItem::new(label, level)).collect();
        Self { design: From::from((layout, SmartArtColors::Accent1)), items }
    }

    /// Limit the outline to the supported depth and length before drawing it.
    pub fn sanitize(&mut self) {
        self.items.truncate(MAX_ITEMS);
        let mut allowed_level = 0;
        for item in &mut self.items {
            let text = tidy(&item.text);
            if text.len() != item.text.len() || item.text.capacity() > MAX_TEXT * 8 || matches!(&text, Cow::Owned(_)) {
                item.text = text.into_owned();
            }
            item.level = item.level.min(allowed_level);
            #[cfg(feature = "reader-schema")]
            {
                item.opacity = match (item.color, item.opacity) {
                    (Some(_), Some(percent)) => Some(percent.min(100)),
                    _ => None,
                };
            }
            allowed_level = (item.level + 1).min(MAX_LEVEL);
        }
    }

    pub fn sanitized(mut self) -> Self {
        self.sanitize();
        self
    }

    pub fn has_custom_colors(&self) -> bool {
        for item in &self.items {
            if let Some(_color) = item.color {
                return true;
            }
        }
        false
    }

    pub fn clear_custom_colors(&mut self) {
        for item in &mut self.items {
            item.color = None;
            #[cfg(feature = "reader-schema")]
            {
                item.opacity = None;
            }
        }
    }

    /// The palette accent for the item's shape, if it owns one.
    pub fn style_accent(&self, i: usize) -> Option<usize> {
        let level = self.items.get(i)?.level;
        if self.design.layout == SmartArtLayout::Hierarchy {
            return Some(self.design.colors.accent(i));
        }
        if self.design.layout == SmartArtLayout::Radial {
            if i == 0 {
                return Some(self.design.colors.accent(0));
            }
            let mut path = Ancestry::new();
            path.push(0, self.items.first()?.level);
            let mut shape = 1;
            for (index, item) in self.items.iter().enumerate().take(i + 1).skip(1) {
                let owns_shape = matches!(path.push(index, item.level), None | Some(0));
                if index == i {
                    return owns_shape.then(|| self.design.colors.accent(shape));
                }
                shape += usize::from(owns_shape);
            }
            return None;
        }
        if level > 0 {
            return None;
        }
        let rank = if self.design.colors == SmartArtColors::Colorful { self.items[..i].iter().filter(|item| item.level == 0).count() } else { 0 };
        Some(self.design.colors.accent(rank))
    }

    /// Index of the nearest parent in outline order, or no parent for a root.
    pub fn parents(&self) -> Vec<Option<usize>> {
        let mut path = Ancestry::new();
        self.items.iter().enumerate().map(|(index, item)| path.push(index, item.level)).collect()
    }

    pub fn descendants(&self, i: usize) -> Range<usize> {
        let Some(item) = self.items.get(i) else { return 0..0 };
        let start = i + 1;
        let size = self.items[start..].iter().take_while(|child| child.level > item.level).count();
        start..start + size
    }
}

struct Ancestry {
    active: [usize; 256],
    depth: usize,
}

impl Ancestry {
    fn new() -> Self {
        Self { active: [0; 256], depth: 0 }
    }

    fn push(&mut self, index: usize, level: u8) -> Option<usize> {
        let slot = self.depth.min(usize::from(level));
        let parent = slot.checked_sub(1).map(|previous| self.active[previous]);
        self.active[slot] = index;
        self.depth = slot + 1;
        parent
    }
}

fn tidy(text: &str) -> Cow<'_, str> {
    let body = text.trim_start_matches(|ch: char| ch.is_whitespace() || ch.is_control());
    let end = body.char_indices().nth(MAX_TEXT).map_or(body.len(), |(index, _)| index);
    let content = body[..end].trim_end_matches(|ch: char| ch.is_whitespace() || ch.is_control());
    if content.chars().any(char::is_control) {
        Cow::Owned(content.chars().map(|ch| if ch.is_control() { ' ' } else { ch }).collect())
    } else {
        Cow::Borrowed(content)
    }
}

pub fn clean_text(s: &str) -> String {
    tidy(s).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn catalogue_keeps_every_saved_id_and_picker_name() {
        for layout in SmartArtLayout::ALL {
            assert_eq!(SmartArtLayout::from_id(layout.id()), Some(layout));
            assert_eq!(SmartArtLayout::from_id(layout.label()), Some(layout));
            assert_eq!(serde_json::to_value(layout).unwrap(), json!(layout.id()));
            let sample = SmartArtSpec::sample(layout);
            assert_eq!(sample.design.layout, layout);
            assert_eq!(sample.clone().sanitized(), sample);
            assert!(!layout.description().is_empty());
        }
        for (alias, expected) in [
            ("VENN", SmartArtLayout::Venn),
            ("basic-list", SmartArtLayout::BasicList),
            ("Basic Process", SmartArtLayout::Process),
            ("basic_cycle", SmartArtLayout::Cycle),
            ("l\u{2003}i-\u{2002}s_t", SmartArtLayout::BasicList),
        ] {
            assert_eq!(SmartArtLayout::from_id(alias), Some(expected));
        }
        assert_eq!(SmartArtLayout::from_id(&"Plan".repeat(8000)), None);
        assert_eq!(SmartArtLayout::from_id("víenn"), None);
        for color in SmartArtColors::ALL {
            assert_eq!(SmartArtColors::from_id(color.label()), Some(color));
            assert_eq!(serde_json::to_value(color).unwrap(), json!(color.id()));
        }
        assert_eq!(SmartArtColors::from_id("accent-4"), Some(SmartArtColors::Accent4));
    }

    #[test]
    fn outline_limits_and_unicode_text_are_stable_after_sanitizing_twice() {
        let long = format!("{}\n\t{}\n", "α".repeat(251), "東京");
        let mut outline =
            SmartArtSpec { items: (0..MAX_ITEMS + 12).map(|_| SmartArtItem::new(long.clone(), u8::MAX)).collect(), ..SmartArtSpec::default() };
        outline.sanitize();
        let expected = format!("{}  東京", "α".repeat(251));
        assert_eq!(outline.items.len(), MAX_ITEMS);
        for (index, item) in outline.items.iter().enumerate() {
            assert_eq!(item.level, index.min(usize::from(MAX_LEVEL)) as u8);
            assert_eq!(item.text, expected);
            assert_eq!(item.text.chars().count(), MAX_TEXT);
        }
        assert_eq!(outline.clone().sanitized(), outline);
        assert_eq!(clean_text(&format!("{}Valid Text", " ".repeat(1500))), "Valid Text");
        assert_eq!(clean_text("\n\u{7} x \u{7}\u{2003}"), "x");
    }

    #[test]
    fn sanitized_text_keeps_its_allocation_and_large_input_releases_it() {
        let mut sample = SmartArtSpec::sample(SmartArtLayout::BasicList);
        let initial = sample.items[0].text.as_ptr();
        sample.sanitize();
        assert_eq!(sample.items[0].text.as_ptr(), initial);

        sample.items[0].text = "a".repeat(300_000);
        sample.sanitize();
        assert_eq!(sample.items[0].text.len(), MAX_TEXT);
        assert!(sample.items[0].text.capacity() <= 4 * MAX_TEXT);
    }

    #[test]
    fn hierarchy_parentage_and_descendant_ranges_follow_outline_order() {
        let sample = SmartArtSpec::sample(SmartArtLayout::Hierarchy).sanitized();
        assert_eq!(sample.parents(), [None, Some(0), Some(1), Some(0), Some(3), Some(3)]);
        for (index, children) in [(0, 1..6), (1, 2..3), (3, 4..6), (5, 6..6), (99, 0..0)] {
            assert_eq!(sample.descendants(index), children);
        }

        let invalid = SmartArtSpec { items: [0, 255, 2, 0].map(|level| SmartArtItem::new("", level)).to_vec(), ..SmartArtSpec::default() };
        assert_eq!(invalid.parents(), [None, Some(0), Some(1), None]);
    }

    #[test]
    fn color_accent_counts_only_the_nodes_with_shapes() {
        let mut diagram = SmartArtSpec {
            design: From::from((Default::default(), SmartArtColors::Colorful)),
            items: [0, 1, 2, 1, 0, 1, 0, 0, 0, 0, 0].map(|level| SmartArtItem::new("", level)).to_vec(),
        };
        let accents = |spec: &SmartArtSpec| (0..=spec.items.len()).map(|i| spec.style_accent(i)).collect::<Vec<_>>();
        assert_eq!(accents(&diagram), [Some(1), None, None, None, Some(2), None, Some(3), Some(4), Some(5), Some(6), Some(1), None]);

        diagram.design.layout = SmartArtLayout::Radial;
        assert_eq!(accents(&diagram)[..7], [Some(1), Some(2), None, Some(3), Some(4), None, Some(5)]);

        diagram.design.layout = SmartArtLayout::Hierarchy;
        assert_eq!(diagram.style_accent(2), Some(3));
        diagram.design.colors = SmartArtColors::Accent5;
        assert_eq!(diagram.style_accent(9), Some(5));

        diagram.items[1].color = Some(Rgb(3, 5, 7));
        assert!(diagram.has_custom_colors());
        diagram.clear_custom_colors();
        assert!(!diagram.has_custom_colors());
    }

    #[test]
    fn diagram_wire_format_preserves_schema_defaults_and_color_overrides() {
        let input = json!({ "layout": "process", "items": [{ "text": "A", "color": [12,34,56], "opacity": 71 }] });
        let spec: SmartArtSpec = serde_json::from_value(input).unwrap();
        assert_eq!(spec.design.colors, SmartArtColors::Accent1);
        assert_eq!(spec.items[0].level, 0);
        assert_eq!(spec.items[0].color, Some(Rgb(12, 34, 56)));
        let written = serde_json::to_value(spec).unwrap();
        let item = &written["items"][0];
        assert_eq!(item["text"], "A");
        assert_eq!(item["color"], json!([12, 34, 56]));
        assert_eq!(item["level"], 0);

        #[cfg(feature = "reader-schema")]
        assert_eq!(item["opacity"], 71);
        #[cfg(not(feature = "reader-schema"))]
        assert!(item.get("opacity").is_none());

        let empty = serde_json::to_value(SmartArtItem::new("", 0)).unwrap();
        assert_eq!(empty, json!({"text": "", "level": 0}));
        let layout_only: SmartArtSpec = serde_json::from_value(json!({ "layout": "cycle" })).unwrap();
        assert!(layout_only.items.is_empty());
    }

    #[cfg(feature = "reader-schema")]
    #[test]
    fn opacity_is_a_percentage_of_an_explicit_color() {
        let mut spec: SmartArtSpec = serde_json::from_value(json!({
            "layout": "process",
            "items": [{"text":"one","opacity":200,"color":[5,6,7]}, {"text":"two","opacity":50}],
        }))
        .unwrap();
        spec.sanitize();
        assert_eq!(spec.items[0].opacity, Some(100));
        assert!(spec.items[1].opacity.is_none());
        spec.clear_custom_colors();
        assert!(spec.items.iter().all(|item| item.color.is_none() && item.opacity.is_none()));
    }
}
