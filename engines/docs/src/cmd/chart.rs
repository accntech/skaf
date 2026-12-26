//! Chart commands share one validation and rendering path. Edits are applied
//! to a draft, so an invalid series cannot leave a partially changed chart.
mod depth;

use crate::cmd::{delete_selection, objects::selected, sel_result};
use crate::{CmdError, CmdResult, CommandSpec, Selection, Session, p};
use serde_json::{Value, json};
pub use skaf_docs_docx::chart_xml;
use skaf_docs_model::{
    InlineObject, Rgb,
    chart::{self, ChartSeries, ChartSpec, ChartType, LegendPos, MAX_CELLS, MAX_POINTS, MAX_SERIES},
    graphic::{Graphic, GraphicKind},
};
use std::sync::Arc;

const PT_PER_CM: f32 = 72. / 2.54;
pub const DEFAULT_W: f32 = 15. * PT_PER_CM;
pub const DEFAULT_H: f32 = DEFAULT_W / 2.;
const ELEMENTS: &str = "Chart Design › Chart Layouts › Add Chart Element";
const SELECT: &str = "select a chart first";
const IMPORTED: &str = "this chart was made in another program: Skaf Docs shows it but can't edit it";

pub fn specs() -> Vec<CommandSpec> {
    let add=CommandSpec::new("insert.chart","Add chart","Insert › Illustrations",insert)
        .params(r#"{"type"?:string, "data"?:{"categories"?:[string],"series":[{"name":string,"values":[number|null]}]}, "title"?:string, "legend"?:"right|left|top|bottom|none", "dataLabels"?:bool, "width"?:pt, "height"?:pt} (opens the picker without type or data)"#);
    let modify=[
        CommandSpec::new("chart.type","Choose chart type","Chart Design › Type",change_kind)
            .params(r#"{"type":"column|columnStacked|bar|barStacked|line|area|pie|doughnut|scatter|column3d|columnStacked3d|bar3d|barStacked3d|line3d|area3d|pie3d"}"#),
        CommandSpec::new("chart.editData","Edit chart values","Chart Design › Data",replace_data)
            .params(r#"{"data":{"categories"?:[string], "series"?:[{"name":string, "values":[number|null]}]}}"#),
        CommandSpec::new("chart.title","Edit chart title",ELEMENTS,title).params(r#"{"text"?:string|null} (toggle when absent)"#),
        CommandSpec::new("chart.legend","Set legend position",ELEMENTS,legend).params(r#"{"pos"?:"right|left|top|bottom|none"} (toggle when absent)"#),
        CommandSpec::new("chart.dataLabels","Label data points",ELEMENTS,labels).params(r#"{"on"?:bool} (toggle when absent)"#)
    ];
    std::iter::once(add).chain(modify.map(|item| item.when(disabled))).collect()
}

fn target(session: &Session) -> Option<(skaf_docs_model::Pos, Arc<Graphic>, f32, f32)> {
    let (point, InlineObject::Graphic { graphic, w, h, .. }) = selected(session)? else { return None };
    Some((point, graphic, w, h))
}

pub fn selected_chart(session: &Session) -> Option<Arc<ChartSpec>> {
    target(session)?.1.chart.clone()
}

fn disabled(session: &Session) -> Option<&'static str> {
    let Some((_, image, ..)) = target(session) else { return Some(SELECT) };
    image.chart.is_none().then_some(if image.kind == GraphicKind::Chart { IMPORTED } else { SELECT })
}

pub fn chart_graphic(mut data: ChartSpec, palette: &[Rgb], w: f32, h: f32) -> Graphic {
    data.sanitize();
    let render = if data.three_d { depth::items } else { skaf_docs_docx::chart_items };
    let items = render(&data, palette, w, h);
    Graphic { items, chart: Some(Arc::new(data)), w, h, kind: GraphicKind::Chart, source: None, smart_art: None }
}

fn rebuild(image: &mut Arc<Graphic>, data: ChartSpec, palette: &[Rgb], w: f32, h: f32) {
    let mut generated = chart_graphic(data, palette, w, h);
    generated.source = image.source.clone();
    *image = Arc::new(generated);
}

pub fn redraw(object: &mut InlineObject, palette: &[Rgb]) {
    let InlineObject::Graphic { graphic, w, h, .. } = object else { return };
    if let Some(data) = graphic.chart.as_deref().cloned() {
        rebuild(graphic, data, palette, *w, *h);
    }
}

fn update(session: &mut Session, apply: impl FnOnce(&mut ChartSpec) -> Result<(), CmdError>) -> CmdResult {
    let (at, mut next, width, height) = target(session).ok_or_else(|| CmdError::Disabled(SELECT.into()))?;
    let mut data = next.chart.as_deref().cloned().ok_or_else(|| CmdError::Disabled(IMPORTED.into()))?;
    apply(&mut data)?;
    rebuild(&mut next, data, &session.doc.settings.theme_colors, width, height);
    let line = session.doc.para_mut(at.story, &at.path)?;
    let Some(InlineObject::Graphic { graphic, .. }) = line.object_at_mut(at.off) else { return Err(CmdError::Disabled(SELECT.into())) };
    let reply = json!({"chart":next.chart.as_deref()});
    *graphic = next;
    line.touch();
    Ok(reply)
}

fn preset(args: &Value) -> Result<Option<(ChartType, bool)>, CmdError> {
    let Some(raw) = args.get("type").filter(|entry| !entry.is_null()) else { return Ok(None) };
    let name = raw.as_str().ok_or_else(|| CmdError::Params("Expected a chart type name".into()))?.trim();
    if let Some(kind) = ChartType::from_id(name) {
        return Ok(Some((kind, false)));
    }
    for candidate in ChartType::THREE_D {
        if candidate.id_3d().is_some_and(|code| code.eq_ignore_ascii_case(name)) {
            return Ok(Some((candidate, true)));
        }
    }
    Err(CmdError::Params(format!("Unknown chart type {}", chart::clean_text(name))))
}

fn change_kind(session: &mut Session, args: &Value) -> CmdResult {
    let (kind, depth) = preset(args)?.ok_or_else(|| CmdError::Params("A chart type is required".into()))?;
    update(session, |data| {
        let axis = |ty: ChartType| if ty.is_round() { Default::default() } else { chart::value_axis() };
        if kind.is_round() != data.kind.is_round() && data.val_axis == axis(data.kind) {
            data.val_axis = axis(kind);
        }
        let dots = kind == ChartType::Scatter;
        if dots != (data.kind == ChartType::Scatter) {
            for row in &mut data.series {
                row.no_line = dots;
                if dots && row.markers == Some(false) {
                    row.markers = None;
                }
            }
        }
        data.kind = kind;
        data.three_d = depth;
        Ok(())
    })
}

fn title(session: &mut Session, args: &Value) -> CmdResult {
    update(session, |data| {
        data.title = match args.get("text") {
            None => data.title.is_none().then(|| "Chart Title".into()),
            Some(Value::Null) => None,
            Some(Value::String(name)) => Some(chart::clean_text(name)),
            _ => return Err(CmdError::Params("Use text or null for the chart title".into())),
        };
        Ok(())
    })
}

fn position(name: &str) -> Result<Option<LegendPos>, CmdError> {
    if name.eq_ignore_ascii_case("none") {
        return Ok(None);
    }
    LegendPos::from_id(name).map(Some).ok_or_else(|| CmdError::Params("Choose a legend position or none".into()))
}

fn legend(session: &mut Session, args: &Value) -> CmdResult {
    let request = p::str(args, "pos").or_else(|| p::str(args, "position")).map(position).transpose()?;
    update(session, |data| {
        data.legend = request.unwrap_or_else(|| data.legend.is_none().then_some(LegendPos::Bottom));
        Ok(())
    })
}

fn labels(session: &mut Session, args: &Value) -> CmdResult {
    update(session, |data| {
        data.data_labels = p::bool(args, "on").or_else(|| p::bool(args, "value")).unwrap_or(!data.data_labels);
        for row in &mut data.series {
            row.labels = None;
        }
        Ok(())
    })
}

fn caption(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(s) => chart::clean_text(s),
        other => chart::clean_text(&other.to_string()),
    }
}
fn point(value: &Value) -> Option<f64> {
    let n = value.as_f64().or_else(|| value.as_str()?.trim().parse().ok())?;
    n.is_finite().then_some(n)
}

fn assign(data: &mut ChartSpec, params: &Value, initial: bool) -> Result<(), CmdError> {
    let labels = params.get("categories");
    let rows = params.get("series");
    if !initial && labels.is_none() && rows.is_none() {
        return Err(CmdError::Params("Provide categories or series".into()));
    }
    if initial {
        data.series.clear();
        data.categories.clear();
    }
    if let Some(labels) = labels {
        let names = labels.as_array().ok_or_else(|| CmdError::Params("Expected an array of category names".into()))?;
        data.categories = names.iter().take(MAX_POINTS).map(caption).collect();
    }
    if let Some(rows) = rows {
        let input = rows.as_array().ok_or_else(|| CmdError::Params("Expected an array of series".into()))?;
        let input = &input[..input.len().min(MAX_SERIES)];
        // Determine the rectangular model size before allocating any data
        // columns. The longest row controls how many rows fit the budget.
        let values = |row: &'static str| CmdError::Params(format!("Expected an array for {row}"));
        let mut width = data.categories.len();
        for row in input {
            match row.get("values") {
                None | Some(Value::Null) => (),
                Some(Value::Array(points)) => width = width.max(points.len().min(MAX_POINTS)),
                _ => return Err(values("series values")),
            }
        }
        let count = MAX_CELLS.checked_div(width).unwrap_or(MAX_SERIES).min(input.len());
        data.series.truncate(count);
        for (index, row) in input.iter().take(count).enumerate() {
            let name = row.get("name").map(caption).unwrap_or_default();
            let samples = row.get("values").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
            let column = samples.iter().take(MAX_POINTS).map(point).collect();
            if let Some(existing) = data.series.get_mut(index) {
                existing.name = name;
                existing.values = column;
            } else {
                data.series.push(ChartSeries::new(data.kind, name, column));
            }
        }
        // Sanitization uses the original maximum, even if that row was dropped.
        data.categories.resize_with(width, String::new);
    }
    if initial && data.series.is_empty() {
        return Err(CmdError::Params("Chart data requires at least one series".into()));
    }
    Ok(())
}

fn replace_data(session: &mut Session, args: &Value) -> CmdResult {
    update(session, |data| assign(data, args.get("data").unwrap_or(args), false))
}

fn insert(session: &mut Session, args: &Value) -> CmdResult {
    let requested = preset(args)?;
    let input = args.get("data");
    if input.is_none() && requested.is_none() {
        session.push_ui_request(json!({"open":"insertChart"}));
        return sel_result(session);
    }
    let (kind, depth) = requested.unwrap_or_default();
    let mut data = ChartSpec::sample(kind);
    data.three_d = depth;
    if let Some(source) = input {
        assign(&mut data, source, true)?;
    }
    data.title = p::str(args, "title").map(chart::clean_text);
    if let Some(name) = p::str(args, "legend") {
        data.legend = position(name)?;
    }
    data.data_labels = p::bool(args, "dataLabels").unwrap_or_default();
    let size = |name, default| p::f32(args, name).filter(|n| n.is_finite()).unwrap_or(default).clamp(36., 2000.);
    let limit = session.doc.sections().first().map_or(468., |(_, props)| props.text_width());
    let (w, h) = (size("width", DEFAULT_W).min(limit.max(36.)), size("height", DEFAULT_H));
    let graphic = Arc::new(chart_graphic(data, &session.doc.settings.theme_colors, w, h));
    let reply = json!({"chart":graphic.chart.as_deref(),"height":h,"width":w});
    let object = InlineObject::Graphic { graphic, w, h, alt: String::new(), float: Default::default() };
    let style = session.typing_props();
    let anchor = delete_selection(session)?;
    let focus = session.doc.insert_object(&anchor, object, &style)?;
    session.sel = Selection::new(anchor, focus);
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn longest_series_still_sets_the_width_if_outside_the_cell_budget() {
        let mut input = vec![json!({"values":[1," -3 ","NaN"]}); MAX_SERIES];
        input[MAX_SERIES - 1] = json!({"values":vec![0;MAX_POINTS+1]});
        let mut model = ChartSpec::sample(ChartType::Line);
        assign(&mut model, &json!({"series":input}), true).unwrap();
        assert_eq!(model.series.len(), MAX_CELLS / MAX_POINTS);
        assert_eq!(model.categories.len(), MAX_POINTS);
        assert_eq!(model.series[0].values, [Some(1.), Some(-3.), None]);
    }
}
