//! Editable charts and their persisted properties.

use serde::{Deserialize, Serialize};
use std::ops::Range;

use crate::props::Rgb;

pub const MAX_SERIES: usize = 255;
pub const MAX_POINTS: usize = 4_000;
pub const MAX_CELLS: usize = 100_000;
pub const MAX_TEXT: usize = 255;
pub const MAX_FMT: usize = 128;

// Chart storage names, command IDs and offered 3-D modes must agree. Variant
// order remains the historical storage order and also drives the 2-D menu.
macro_rules! chart_types {
    ($($(#[$attr:meta])* $kind:ident = $id:literal, $label:literal $(; $depth_id:literal, $depth_label:literal)? |)+) => {
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
        pub enum ChartType {
            $($(#[$attr])* #[serde(rename = $id)] $kind,)+
        }

        impl ChartType {
            pub const ALL: [Self; 9] = [$(Self::$kind,)+];
            pub const THREE_D: [Self; 7] = [$($({ let _ = $depth_id; Self::$kind },)?)+];

            fn names(self) -> ChartNames {
                match self {
                    $(Self::$kind => ($id, $label, chart_types!(@depth $($depth_id, $depth_label)?)),)+
                }
            }
        }
    };

    (@depth $id:literal, $label:literal) => { Some(($id, $label)) };
    (@depth) => { None };
}

chart_types! {
    #[default] Column = "column", "Clustered Column"; "column3d", "3D Column" |
    ColumnStacked = "columnStacked", "Stacked Column"; "columnStacked3d", "3D Stacked Column" |
    Bar = "bar", "Clustered Bar"; "bar3d", "3D Bar" |
    BarStacked = "barStacked", "Stacked Bar"; "barStacked3d", "3D Stacked Bar" |
    Line = "line", "Line"; "line3d", "3D Line" |
    Area = "area", "Area"; "area3d", "3D Area" |
    Pie = "pie", "Pie"; "pie3d", "3D Pie" |
    Doughnut = "doughnut", "Doughnut" |
    Scatter = "scatter", "Scatter" |
}

crate::file_choices::native_choices! {
    #[derive(Hash)]
    LegendPos default Bottom using Slots4 {
        Right = N0: "right",
        Left = N1: "left",
        Top = N2: "top",
        Bottom = N3: "bottom",
    }
}

// An absent line mode in file input depends on the chart type. The editor
// stores a resolved mode. Both shapes use the same field order and defaults.
macro_rules! series_fields {
    ($(#[$attr:meta])* $visibility:vis struct $name:ident, $value:ty) => {
        $(#[$attr])*
        #[serde(rename_all = "camelCase")]
        $visibility struct $name {
            $visibility name: String,
            #[serde(default)]
            $visibility values: Vec<Option<f64>>,
            #[serde(default)]
            $visibility fill: Option<Rgb>,
            #[serde(default)]
            $visibility no_fill: bool,
            #[serde(default)]
            $visibility line_w: Option<f32>,
            #[serde(default)]
            $visibility no_line: $value,
            #[serde(default)]
            $visibility markers: Option<bool>,
            #[serde(default)]
            $visibility smooth: bool,
            #[serde(default)]
            $visibility labels: Option<bool>,
            #[serde(default)]
            $visibility fmt: Option<String>,
        }
    };
}

series_fields! {
    #[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
    pub struct ChartSeries, bool
}

crate::native_record::native_record! {
    #[derive(Clone, Debug, PartialEq)]
    ChartAxis {
        #[serde(default)]
        "title" => title: Option<String>,
        #[serde(default)]
        "min" => min: Option<f64>,
        #[serde(default)]
        "max" => max: Option<f64>,
        #[serde(default)]
        "fmt" => fmt: Option<String>,
        #[serde(default)]
        "gridlines" => gridlines: bool,
        #[serde(default = "visible")]
        "labels" => labels: bool,
        #[serde(default = "visible")]
        "line" => line: bool,
    }
}

// Reader builds accept the saved depth flag but omit it from their output.
// The shared fields also supply the editable chart's initial state.
macro_rules! chart_fields {
    ($($(#[$field_attr:meta])* $field:ident: $ty:ty = $initial:expr,)+) => {
        chart_fields!(@record
            #[derive(Clone, Debug, PartialEq, Serialize)]
            pub struct ChartSpec, ChartSeries;
            [
                #[cfg(not(feature = "reader-schema"))]
                #[serde(default)]
                pub three_d: bool,
            ]
            {$($(#[$field_attr])* $field: $ty,)+}
        );
        chart_fields!(@record
            #[derive(Deserialize)]
            #[serde(rename = "StoredSpec")]
            struct ChartInput, SeriesRecord;
            [#[serde(default, rename = "threeD")] _three_d: bool,]
            {$($(#[$field_attr])* $field: $ty,)+}
        );
        impl Default for ChartSpec {
            fn default() -> Self {
                Self {
                    kind: ChartType::default(),
                    #[cfg(not(feature = "reader-schema"))]
                    three_d: false,
                    categories: Vec::new(),
                    series: Vec::new(),
                    $($field: $initial,)+
                }
            }
        }
    };
    (
        @record $(#[$attr:meta])* $visibility:vis struct $name:ident, $series:ty;
        [$($specific:tt)*]
        {$($(#[$field_attr:meta])* $field:ident: $ty:ty,)+}
    ) => {
        $(#[$attr])*
        #[serde(rename_all = "camelCase")]
        $visibility struct $name {
            #[serde(rename = "type")]
            $visibility kind: ChartType,
            $($specific)*
            #[serde(default)]
            $visibility categories: Vec<String>,
            #[serde(default)]
            $visibility series: Vec<$series>,
            $($(#[$field_attr])* $visibility $field: $ty,)+
        }
    };
}

chart_fields! {
    #[serde(default)] title: Option<String> = None,
    #[serde(default)] legend: Option<LegendPos> = None,
    #[serde(default)] data_labels: bool = false,
    #[serde(default)] cat_axis: ChartAxis = ChartAxis::default(),
    #[serde(default = "value_axis")] val_axis: ChartAxis = value_axis(),
}

// Decode an omitted or null line setting using the chart type.
series_fields! {
    #[derive(Default, Deserialize)]
    #[serde(rename = "StoredSeries")]
    struct SeriesInput, Option<bool>
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Coordinates {
    Categories,
    Radial,
    Points,
}

type ChartNames = (&'static str, &'static str, Option<(&'static str, &'static str)>);
struct SampleData {
    labels: [&'static str; 4],
    lines: &'static [(&'static str, [f64; 4])],
}

impl SampleData {
    fn for_type(kind: ChartType) -> Self {
        match kind.coordinates() {
            Coordinates::Radial => Self { labels: ["North", "East", "South", "West"], lines: &[("Share", [38.0, 24.0, 21.0, 17.0])] },
            Coordinates::Points => {
                Self { labels: ["1", "2", "3", "4"], lines: &[("Series 1", [2.1, 3.4, 3.0, 4.6]), ("Series 2", [1.2, 1.9, 2.8, 3.1])] }
            }
            Coordinates::Categories => Self {
                labels: ["Q1", "Q2", "Q3", "Q4"],
                lines: &[("Series 1", [3.2, 4.1, 3.6, 5.0]), ("Series 2", [2.0, 2.7, 3.9, 3.3]), ("Series 3", [1.5, 2.2, 2.4, 3.8])],
            },
        }
    }
}

impl ChartType {
    pub fn id(self) -> &'static str {
        self.names().0
    }

    pub fn label(self) -> &'static str {
        self.names().1
    }

    pub fn supports_3d(self) -> bool {
        self.names().2.is_some()
    }

    pub fn id_3d(self) -> Option<&'static str> {
        self.names().2.map(|(id, _)| id)
    }

    pub fn label_3d(self) -> Option<&'static str> {
        self.names().2.map(|(_, label)| label)
    }

    pub fn from_id(id: &str) -> Option<Self> {
        let id = id.trim();
        Self::ALL.into_iter().find(|kind| id.eq_ignore_ascii_case(kind.id()))
    }

    pub fn is_round(self) -> bool {
        self.coordinates() == Coordinates::Radial
    }

    fn coordinates(self) -> Coordinates {
        match self {
            Self::Pie | Self::Doughnut => Coordinates::Radial,
            Self::Scatter => Coordinates::Points,
            Self::Column | Self::ColumnStacked | Self::Bar | Self::BarStacked | Self::Line | Self::Area => Coordinates::Categories,
        }
    }
}

impl LegendPos {
    pub const ALL: [Self; 4] = [Self::Right, Self::Top, Self::Left, Self::Bottom];

    pub fn id(self) -> &'static str {
        self.native_name()
    }

    pub fn from_id(id: &str) -> Option<Self> {
        let id = id.trim();
        Self::ALL.into_iter().find(|position| id.eq_ignore_ascii_case(position.id()))
    }
}

impl ChartSeries {
    pub fn new(kind: ChartType, name: String, values: Vec<Option<f64>>) -> Self {
        SeriesInput { name, values, ..Default::default() }.convert(kind)
    }

    fn fit(&mut self, points: usize) {
        self.values.resize(points, None);
        for cell in &mut self.values {
            if cell.is_some_and(|value| !value.is_finite()) {
                *cell = None;
            }
        }
        trim_capacity(&mut self.values, points);
        clean_stored(&mut self.name, TextRule::Label);
        clean_optional(&mut self.fmt, TextRule::Format);
        self.line_w = self.line_w.and_then(|width| width.is_finite().then(|| width.clamp(0.0, 20.0)));
    }
}

fn visible() -> bool {
    true
}

impl Default for ChartAxis {
    fn default() -> Self {
        AxisRole::Category.defaults()
    }
}

/// Defaults for the axis representing series values.
pub fn value_axis() -> ChartAxis {
    AxisRole::Value.defaults()
}

enum AxisRole {
    Category,
    Value,
}

impl AxisRole {
    fn defaults(self) -> ChartAxis {
        let category = matches!(self, Self::Category);
        ChartAxis { labels: true, line: category, gridlines: !category, title: None, min: None, max: None, fmt: None }
    }
}

impl ChartAxis {
    /// Normalize labels, number formats, and finite ordered bounds.
    pub fn sanitize(&mut self) {
        clean_optional(&mut self.title, TextRule::Label);
        clean_optional(&mut self.fmt, TextRule::Format);
        let lower = self.min.filter(|value| value.is_finite());
        let upper = self.max.filter(|value| value.is_finite());
        (self.min, self.max) = match lower.zip(upper) {
            Some((low, high)) if low >= high => (None, None),
            _ => (lower, upper),
        };
    }
}

#[derive(Clone, Copy)]
enum TextRule {
    Label,
    Format,
}

impl TextRule {
    fn limit(self) -> usize {
        match self {
            Self::Label => MAX_TEXT,
            Self::Format => MAX_FMT,
        }
    }

    fn range(self, input: &str) -> Range<usize> {
        enum FormatState {
            Literal,
            Quoted,
            Operand,
        }
        let limit = self.limit();
        let mut selected = input.char_indices().take(limit * 4).skip_while(|&(_, ch)| ch.is_whitespace() || ch.is_control()).take(limit).peekable();
        let Some(&(first, _)) = selected.peek() else { return 0..0 };
        let mut end = first;
        let mut state = FormatState::Literal;
        for (byte, ch) in selected {
            if !ch.is_control() && (!ch.is_whitespace() || !matches!(state, FormatState::Literal)) {
                end = byte + ch.len_utf8();
            }
            if matches!(self, Self::Format) {
                state = match (state, ch) {
                    (FormatState::Operand, _) | (FormatState::Quoted, '"') => FormatState::Literal,
                    (FormatState::Literal, '"') => FormatState::Quoted,
                    (FormatState::Literal, '_' | '*' | '\\') => FormatState::Operand,
                    (mode, _) => mode,
                };
            }
        }
        first..end
    }
}

fn without_control(ch: char) -> char {
    if ch.is_control() { ' ' } else { ch }
}

fn clean_stored(value: &mut String, rule: TextRule) {
    let keep = rule.range(value);
    let slice = &value[keep.clone()];
    if slice.chars().any(char::is_control) {
        *value = slice.chars().map(without_control).collect();
    } else {
        value.truncate(keep.end);
        if keep.start != 0 {
            value.drain(..keep.start);
        }
        // Drop excessive storage when a short label came from a large input.
        if value.capacity() > 8 * rule.limit() {
            value.shrink_to_fit();
        }
    }
}

fn clean_optional(value: &mut Option<String>, rule: TextRule) {
    if let Some(text) = value {
        clean_stored(text, rule);
        if text.is_empty() {
            *value = None;
        }
    }
}

/// Confine a chart label to its supported length and replace controls.
pub fn clean_text(s: &str) -> String {
    s[TextRule::Label.range(s)].chars().map(without_control).collect()
}

/// Confine a format code while keeping spaces consumed by quotes or a directive.
pub fn clean_fmt(s: &str) -> String {
    s[TextRule::Format.range(s)].chars().map(without_control).collect()
}

// Older series records use named fields, even inside a sequence-capable format.
struct SeriesRecord(SeriesInput);

impl<'de> Deserialize<'de> for SeriesRecord {
    fn deserialize<D: serde::Deserializer<'de>>(reader: D) -> Result<Self, D::Error> {
        use serde::de::{MapAccess, Visitor, value::MapAccessDeserializer};

        struct Names;
        impl<'de> Visitor<'de> for Names {
            type Value = SeriesRecord;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("struct StoredSeries")
            }

            fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<SeriesRecord, M::Error> {
                SeriesInput::deserialize(MapAccessDeserializer::new(map)).map(SeriesRecord)
            }
        }

        reader.deserialize_map(Names)
    }
}

impl SeriesInput {
    fn convert(self, kind: ChartType) -> ChartSeries {
        ChartSeries {
            name: self.name,
            values: self.values,
            fill: self.fill,
            no_fill: self.no_fill,
            line_w: self.line_w,
            no_line: self.no_line.unwrap_or_else(|| kind.coordinates() == Coordinates::Points),
            markers: self.markers,
            smooth: self.smooth,
            labels: self.labels,
            fmt: self.fmt,
        }
    }
}

impl<'de> Deserialize<'de> for ChartSpec {
    fn deserialize<D: serde::Deserializer<'de>>(reader: D) -> Result<Self, D::Error> {
        let ChartInput { kind, _three_d, categories, series, title, legend, data_labels, cat_axis, val_axis } = ChartInput::deserialize(reader)?;
        Ok(Self {
            kind,
            #[cfg(not(feature = "reader-schema"))]
            three_d: kind.supports_3d() && _three_d,
            categories,
            series: series.into_iter().map(|SeriesRecord(item)| item.convert(kind)).collect(),
            title,
            legend,
            data_labels,
            cat_axis,
            val_axis,
        })
    }
}

// Drop excess backing storage after capping an oversized chart.
fn trim_capacity<T>(values: &mut Vec<T>, limit: usize) {
    if values.capacity() > limit.saturating_mul(2) {
        values.shrink_to_fit();
    }
}

impl ChartSpec {
    /// Create a chart with the built-in sample dataset for its type.
    pub fn sample(kind: ChartType) -> Self {
        let SampleData { labels, lines } = SampleData::for_type(kind);
        Self {
            kind,
            categories: labels.map(String::from).into(),
            series: lines.iter().map(|&(title, values)| ChartSeries::new(kind, title.into(), values.map(Some).into())).collect(),
            legend: Some(LegendPos::Bottom),
            val_axis: if kind.is_round() { ChartAxis::default() } else { value_axis() },
            ..Self::default()
        }
    }

    pub fn points(&self) -> usize {
        self.categories.len()
    }

    /// Bound the chart and align each series with its categories.
    pub fn sanitize(&mut self) {
        #[cfg(not(feature = "reader-schema"))]
        {
            self.three_d &= self.kind.supports_3d();
        }
        self.series.truncate(MAX_SERIES);
        let mut points = self.categories.len();
        for series in &self.series {
            points = points.max(series.values.len());
        }
        points = points.min(MAX_POINTS);

        let max_series = MAX_CELLS.checked_div(points).unwrap_or(MAX_SERIES).min(MAX_SERIES);
        self.series.truncate(max_series);
        trim_capacity(&mut self.series, max_series);
        self.categories.truncate(points);
        self.categories.iter_mut().for_each(|name| clean_stored(name, TextRule::Label));
        self.categories.resize_with(points, String::new);
        trim_capacity(&mut self.categories, MAX_POINTS);
        self.series.iter_mut().for_each(|series| series.fit(points));

        clean_optional(&mut self.title, TextRule::Label);
        self.cat_axis.sanitize();
        self.val_axis.sanitize();
    }

    pub fn sanitized(mut self) -> Self {
        self.sanitize();
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_scatter_series_defaults_to_markers() {
        let chart: ChartSpec =
            serde_json::from_str(r#"{"type":"scatter","threeD":true,"series":[{"name":"markers"},{"name":"line","noLine":false}]}"#).unwrap();
        #[cfg(not(feature = "reader-schema"))]
        assert!(!chart.three_d);
        #[cfg(feature = "reader-schema")]
        assert!(serde_json::to_value(&chart).unwrap().get("threeD").is_none());
        assert!(chart.series[0].no_line);
        assert!(!chart.series[1].no_line);
        assert_eq!(chart.val_axis, value_axis());
    }

    #[test]
    fn chart_storage_keeps_native_names_and_field_defaults() {
        let input = r#"{"type":"barStacked","threeD":true,"series":[{"name":"one","values":[2,null],"lineW":1.25}],"dataLabels":true}"#;
        let chart: ChartSpec = serde_json::from_str(input).unwrap();
        let stored = serde_json::to_value(&chart).unwrap();
        let expected_series = serde_json::json!({
            "name": "one", "values": [2.0, null], "lineW": 1.25, "fill": null,
            "noFill": false, "noLine": false, "markers": null, "smooth": false,
            "labels": null, "fmt": null
        });
        assert_eq!(stored["series"][0], expected_series);
        assert_eq!(stored["type"], "barStacked");
        assert_eq!(stored["dataLabels"], true);
        #[cfg(not(feature = "reader-schema"))]
        assert_eq!(stored["threeD"], true);
        assert_eq!(serde_json::from_value::<ChartSpec>(stored).unwrap(), chart);
        assert_eq!(ChartType::THREE_D.as_slice(), ChartType::ALL.into_iter().filter(|kind| kind.supports_3d()).collect::<Vec<_>>());
    }

    #[test]
    fn formatting_keeps_terminal_operands_and_quoted_spaces() {
        assert_eq!(clean_fmt("  #,##0_ "), "#,##0_ ");
        assert_eq!(clean_fmt("  0\\   "), "0\\ ");
        assert_eq!(clean_fmt("  \"kg "), "\"kg ");
        assert_eq!(clean_fmt("  0*\t"), "0*");
        assert_eq!(clean_text(" 🦔\u{00a0}A\u{1f}B "), "🦔\u{00a0}A B");
    }

    #[test]
    fn sanitized_chart_reuses_short_labels_and_bounds_excess_capacity() {
        let mut chart = ChartSpec::sample(ChartType::Line);
        let existing = chart.series[0].name.as_ptr();
        chart.categories[0].reserve(100_000);
        chart.categories[1] = "  温度\u{0085}平均  ".into();
        chart.title = Some("\t\r".into());
        chart.sanitize();
        assert_eq!(chart.series[0].name.as_ptr(), existing);
        assert!(chart.categories[0].capacity() <= 8 * MAX_TEXT);
        assert_eq!(chart.categories[1], "温度 平均");
        assert!(chart.title.is_none());
    }

    #[test]
    fn malformed_and_oversized_chart_data_stays_bounded() {
        let mut chart = ChartSpec::sample(ChartType::Bar);
        chart.series.resize(2 * MAX_SERIES + 1, ChartSeries::default());
        chart.series[0].values = vec![Some(f64::INFINITY); 4 * MAX_POINTS];
        chart.series[0].values[1] = Some(3.0);
        chart.series[1].line_w = Some(-3.0);
        chart.val_axis.min = Some(5.0);
        chart.val_axis.max = Some(4.0);
        chart.sanitize();
        assert_eq!(chart.points(), MAX_POINTS);
        assert_eq!(chart.series.len() * chart.points(), MAX_CELLS);
        assert_eq!(chart.series[0].values[..3], [None, Some(3.0), None]);
        assert!(chart.series[0].values.capacity() <= 2 * MAX_POINTS);
        assert_eq!(chart.series[1].line_w, Some(0.0));
        assert_eq!((chart.val_axis.min, chart.val_axis.max), (None, None));
    }
}
