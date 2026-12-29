//! Render editable charts and SmartArt directly from the document model.

use document::{
    Rgb, THEME_COLORS,
    graphic::{GraphicItem, PathSeg, TextAlign},
    para::ShapeKind,
};

mod charts;
mod smart_art;

pub use charts::chart_items;
pub(crate) use charts::{Plot, plot_items};
pub use smart_art::smart_art_items;

const WHITE: Rgb = Rgb(255, 255, 255);

type Point = [f32; 2];
type Rect = [f32; 4];

fn valid_dimensions(w: f32, h: f32) -> bool {
    // Preview coordinates are in points. Reject oversized frames before
    // they reach drawing backends that use narrower coordinate types.
    (0.0..=1.0e8).contains(&w) && (0.0..=1.0e8).contains(&h) && w > 0.0 && h > 0.0
}

fn accent(theme: &[Rgb], i: usize) -> Option<Rgb> {
    theme.get(4 + i % 6).copied()
}

fn default_accent(i: usize) -> Rgb {
    THEME_COLORS[4 + i % 6]
}

fn shape(rect: Rect, kind: ShapeKind, fill: Option<Rgb>, stroke: Option<Rgb>, stroke_width: f32) -> GraphicItem {
    GraphicItem::Shape { rect, kind, fill, stroke, stroke_width, alpha: 1. }
}

fn path(segs: Vec<PathSeg>, fill: Option<Rgb>, stroke: Option<Rgb>, stroke_width: f32) -> GraphicItem {
    GraphicItem::Path { segs, fill, stroke, stroke_width }
}

fn line([x0, y0]: Point, [x1, y1]: Point, color: Option<Rgb>, width: f32) -> GraphicItem {
    path(vec![PathSeg::Move(x0, y0), PathSeg::Line(x1, y1)], None, color, width)
}

fn text(rect: Rect, text: String, size: f32, color: Rgb, align: TextAlign) -> GraphicItem {
    GraphicItem::Text { rect, text, size, color, align, font: None, bold: false, angle: 0.0 }
}

fn lighten(color: Option<Rgb>, opacity: f32) -> Option<Rgb> {
    color.map(|Rgb(r, g, b)| {
        // Mix in linear-light sRGB to keep the connector and Venn colors
        // consistent with the theme's tint.
        let mix = |c: u8| {
            let c = f32::from(c) / 255.0;
            let linear = if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
            let tinted = 1.0 + (linear - 1.0) * opacity;
            let srgb = if tinted <= 0.0031308 { tinted * 12.92 } else { 1.055 * tinted.powf(1.0 / 2.4) - 0.055 };
            (srgb * 255.0).round() as u8
        };
        Rgb(mix(r), mix(g), mix(b))
    })
}

fn centered([x, y]: Point, w: f32, h: f32) -> Rect {
    [x - w * 0.5, y - h * 0.5, w, h]
}

#[cfg(test)]
mod tests {
    use super::*;
    use document::{
        chart::{ChartSpec, ChartType, MAX_CELLS, MAX_POINTS, MAX_SERIES},
        smart_art::{MAX_ITEMS, SmartArtColors, SmartArtItem, SmartArtLayout, SmartArtSpec},
    };

    #[test]
    fn editable_charts_keep_titles_styles_and_markers() {
        let mut spec = ChartSpec::sample(ChartType::Scatter);
        spec.title = Some("Chart".into());
        spec.series.truncate(1);
        spec.series[0].markers = Some(true);
        spec.series[0].fill = Some(Rgb(248, 4, 30));
        spec.series[0].fmt = Some("0.0%".into());
        spec.series[0].values[2] = None;
        spec.data_labels = true;
        let items = chart_items(&spec, &[], 400.0, 250.0);
        assert!(items.iter().any(|item| matches!(item, GraphicItem::Text { text, bold: true, .. } if text == "Chart")));
        assert_eq!(
            items.iter().filter(|item| matches!(item, GraphicItem::Shape { kind: ShapeKind::Ellipse, fill: Some(Rgb(248, 4, 30)), .. })).count(),
            3
        );
        assert!(items.iter().any(|item| matches!(item, GraphicItem::Text { text, .. } if text == "210.0%")));
    }

    #[test]
    fn wide_legends_wrap_up_to_three_lines() {
        use document::chart::{ChartSeries, LegendPos};
        let mut spec = ChartSpec::sample(ChartType::Column);
        spec.series = (0..15).map(|i| ChartSeries::new(spec.kind, format!("Series number {i}"), vec![Some(i as f64); 4])).collect();
        for legend in [LegendPos::Top, LegendPos::Bottom] {
            spec.legend = Some(legend);
            let items = chart_items(&spec, &[], 360.0, 230.0);
            let labels: Vec<_> = items
                .iter()
                .filter_map(|item| match item {
                    GraphicItem::Text { text, rect, .. } if text.starts_with("Series number ") => Some((&**text, rect[1])),
                    _ => None,
                })
                .collect();
            assert_eq!(labels.len(), 9);
            for (row, group) in labels.as_chunks::<3>().0.iter().enumerate() {
                let start = if legend == LegendPos::Top { 6.0 } else { 188.9 };
                let expected = start + row as f32 * 11.7;
                assert!(group.iter().all(|(_, y)| (y - expected).abs() < 0.01));
            }
            assert_eq!(labels[0].0, "Series number 0");
            assert_eq!(labels[8].0, "Series number 8");
        }
    }

    #[test]
    fn large_or_nonfinite_values_stay_in_finite_preview_coordinates() {
        let mut spec = ChartSpec::sample(ChartType::ColumnStacked);
        spec.series[0].values = vec![Some(f64::MAX), Some(f64::MIN), Some(f64::INFINITY), Some(f64::NAN)];
        spec.series[1].values[0] = Some(f64::MAX);
        spec.val_axis.min = Some(f64::NAN);
        spec.val_axis.max = Some(f64::INFINITY);
        let items = chart_items(&spec, &[], 400.0, 250.0);
        assert!(!items.is_empty());
        for item in items {
            let finite = match item {
                GraphicItem::Shape { rect, .. } | GraphicItem::Text { rect, .. } | GraphicItem::Image { rect, .. } => {
                    rect.into_iter().all(f32::is_finite)
                }
                GraphicItem::Path { segs, .. } => segs.into_iter().all(|seg| match seg {
                    PathSeg::Move(x, y) | PathSeg::Line(x, y) => x.is_finite() && y.is_finite(),
                    PathSeg::Cubic(a, b, c, d, x, y) => [a, b, c, d, x, y].into_iter().all(f32::is_finite),
                    PathSeg::Close => true,
                }),
            };
            assert!(finite);
        }
        assert!(chart_items(&spec, &[], f32::INFINITY, 100.0).is_empty());
        assert!(chart_items(&spec, &[], 0.0, 100.0).is_empty());
    }

    #[test]
    fn dense_chart_clips_input_to_model_cell_budget() {
        let mut spec = ChartSpec::sample(ChartType::Scatter);
        spec.series[0].values = vec![Some(10.0); MAX_POINTS * 2];
        spec.series.resize(MAX_SERIES + 1, Default::default());
        for series in &mut spec.series[1..=MAX_CELLS / MAX_POINTS] {
            series.values = vec![Some(3.0); MAX_POINTS];
        }
        let items = chart_items(&spec, &[], 400.0, 250.0);
        let markers = items.iter().filter(|item| matches!(item, GraphicItem::Shape { kind: ShapeKind::Ellipse, .. })).count();
        assert_eq!(markers, MAX_CELLS);
    }

    #[test]
    fn all_smart_art_layouts_keep_sample_labels() {
        for layout in SmartArtLayout::ALL {
            let spec = SmartArtSpec::sample(layout);
            let items = smart_art_items(&spec, &[], 400.0, 250.0);
            for node in &spec.items {
                assert!(items.iter().any(|item| matches!(item, GraphicItem::Text { text, .. } if text == &node.text)), "{layout:?}: {}", node.text);
            }
        }
    }

    #[test]
    fn radial_diagrams_attach_nested_items_to_their_facing_shape() {
        let spec = SmartArtSpec {
            design: From::from((SmartArtLayout::Radial, SmartArtColors::Colorful)),
            items: vec![
                SmartArtItem { color: Some(Rgb(0, 90, 125)), ..SmartArtItem::new("Center", 0) },
                SmartArtItem::new("Arm", 1),
                SmartArtItem::new("Leaf", 2),
            ],
        };
        let items = smart_art_items(&spec, &[], 400.0, 250.0);
        assert_eq!(items.iter().filter(|item| matches!(item, GraphicItem::Shape { .. })).count(), 2);
        assert!(items.iter().any(|item| matches!(item, GraphicItem::Text { text, align: TextAlign::Left, .. } if text == "• Leaf")));
        assert!(items.iter().any(|item| matches!(item, GraphicItem::Shape { fill: Some(Rgb(0, 90, 125)), .. })));
    }

    #[test]
    fn limits_untrusted_diagram_outlines_before_calculating_hierarchy() {
        let spec = SmartArtSpec {
            design: From::from((SmartArtLayout::Hierarchy, Default::default())),
            items: vec![SmartArtItem::new("Example", u8::MAX); MAX_ITEMS + 1],
        };
        let items = smart_art_items(&spec, &[], 150.0, 100.0);
        assert_eq!(items.iter().filter(|item| matches!(item, GraphicItem::Shape { .. })).count(), MAX_ITEMS);
        assert!(smart_art_items(&spec, &[], 50.0, f32::NAN).is_empty());
    }
}
