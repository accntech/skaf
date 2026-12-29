use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

use lopdf::{Dictionary, Document, Object, ObjectId, Stream, dictionary, text_string};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const SHAPES: &[&str] = &[
    "distance",
    "perimeter",
    "area",
    "angle",
    "radius",
    "diameter",
];
const MEASURE: &[u8] = b"SkafStandaloneMeasurement";
const SCALES: &[u8] = b"SkafStandaloneScales";
const GROUPS: &[u8] = b"SkafStandaloneMeasurementGroups";

pub(crate) fn names() -> &'static [&'static str] {
    &[
        "measure_distance",
        "measure_perimeter",
        "measure_area",
        "measure_angle",
        "measure_radius",
        "measure_diameter",
        "measure_info",
        "measure_list",
        "measure_scale",
        "measure_groups",
        "measure_group_add",
        "measure_group_rename",
        "measure_group_delete",
        "measure_group_assign",
        "measure_snap",
    ]
}

pub(crate) fn is_read(name: &str, args: &Value) -> bool {
    matches!(
        name,
        "measure_info" | "measure_list" | "measure_groups" | "measure_snap"
    ) || name == "measure_scale"
        && args.get("units_per_point").is_none()
        && args.get("distance").is_none()
}

pub(crate) fn tools() -> Vec<Value> {
    let id = json!({"type":"integer","minimum":1});
    let group = json!({"type":"integer","minimum":0});
    let name = json!({"type":"string","minLength":1,"maxLength":256});
    let point = json!({"type":"array","minItems":2,"maxItems":2,"items":{"type":"number"}});
    let points = json!({"type":"array","minItems":1,"maxItems":2048,"items":point});
    let specs = [
        (
            "measure_distance",
            "Measure along a path.",
            Some("measure.distance"),
        ),
        (
            "measure_perimeter",
            "Measure the length of a closed outline.",
            Some("measure.perimeter"),
        ),
        (
            "measure_area",
            "Measure the area of a closed outline.",
            Some("measure.area"),
        ),
        (
            "measure_angle",
            "Measure an angle at the middle point.",
            None,
        ),
        (
            "measure_radius",
            "Fit a circle and measure its radius.",
            None,
        ),
        (
            "measure_diameter",
            "Fit a circle and measure its diameter.",
            None,
        ),
    ];
    let mut tools = specs
        .into_iter()
        .map(|(name, description, command)| {
            entry(
                name,
                description,
                false,
                command,
                &["doc", "page", "points"],
                json!({
                    "doc":id,"page":id,"points":points,"label":{"type":"string","maxLength":512},
                    "author":{"type":"string","maxLength":512,"default":"User"}
                }),
            )
        })
        .collect::<Vec<_>>();
    tools.extend([
        entry("measure_info","Calculate a measurement without marking the page.",true,Some("measure.info"),&["doc","page","points"],json!({"doc":id,"page":id,"points":points,"type":{"type":"string","enum":SHAPES}})),
        entry("measure_list","List the saved measurements.",true,None,&["doc"],json!({"doc":id,"page":id})),
        entry("measure_scale","Read or set the scale used for measurements.",false,Some("measure.scale"),&["doc","page"],json!({
            "doc":id,"page":id,"at":point,"points":points,"name":{"type":"string"},"unit":{"type":"string"},
            "distance":{"type":["number","string"]},"page_distance":{"type":"number","exclusiveMinimum":0},
            "page_unit":{"type":"string","enum":["pt","in","mm","cm"]},"units_per_point":{"type":"number","exclusiveMinimum":0},
            "rect":{"type":"array","minItems":4,"maxItems":4,"items":{"type":"number"}},"precision":{"type":"integer","minimum":0,"maximum":6}
        })),
        entry("measure_export","Write saved measurements to a CSV file.",false,Some("measure.export"),&["doc","out"],json!({"doc":id,"out":{"type":"string"}})),
        entry("measure_groups","List measurement groups and members.",true,None,&["doc"],json!({"doc":id})),
        entry("measure_group_add","Create a named measurement group.",false,None,&["doc","name"],json!({"doc":id,"name":name})),
        entry("measure_group_rename","Rename a measurement group.",false,None,&["doc","group","name"],json!({"doc":id,"group":group,"name":name})),
        entry("measure_group_delete","Remove a measurement group and optionally move its members.",false,None,&["doc","group"],json!({"doc":id,"group":group,"move_to":group})),
        entry("measure_group_assign","Assign measurements to a group.",false,None,&["doc","group","members"],json!({"doc":id,"group":group,
            "members":{"type":"array","minItems":1,"items":{"type":"object","additionalProperties":false,"required":["page","index"],"properties":{"page":id,"index":id}}}
        })),
    ]);
    tools.push(entry("measure_snap","Find a nearby vector point without changing the page.",true,Some("measure.snap"),
        &["doc","page","at"],json!({"doc":id,"page":id,"at":point,"tolerance":{"type":"number","minimum":0,"maximum":10000},
            "endpoints":{"type":"boolean"},"intersections":{"type":"boolean"},"midpoints":{"type":"boolean"},"paths":{"type":"boolean"}})));
    tools
}

fn entry(
    name: &str,
    description: &str,
    read_only: bool,
    command: Option<&str>,
    required: &[&str],
    properties: Value,
) -> Value {
    json!({"name":name,"description":description,"read_only":read_only,"command":command,"input_schema":{
        "type":"object","additionalProperties":false,"required":required,"properties":properties}})
}

#[derive(Clone, Serialize, Deserialize)]
struct Scale {
    units_per_point: f64,
    unit: String,
    precision: usize,
    ratio: String,
    rect: Option<[f64; 4]>,
    name: Option<String>,
}

impl Default for Scale {
    fn default() -> Self {
        Self {
            units_per_point: 1.0 / 72.0,
            unit: "in".into(),
            precision: 2,
            ratio: "1 pt = 0.013888888888888888 in".into(),
            rect: None,
            name: None,
        }
    }
}

impl Scale {
    fn json(&self) -> Value {
        json!({"x":self.units_per_point,"y":self.units_per_point,"unit":self.unit,
            "area_unit":format!("{}^2",self.unit),"area_factor":1.0,"distance_factor":1.0,"precision":self.precision,"ratio":self.ratio})
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Measurement {
    kind: String,
    points: Vec<[f64; 2]>,
    label: String,
    author: String,
    id: String,
    scale: Scale,
    group: usize,
}

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(deny_unknown_fields)]
struct Member {
    page: u32,
    index: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GeometryArgs {
    #[serde(rename = "doc")]
    _doc: u32,
    page: u32,
    points: Vec<[f64; 2]>,
    label: Option<String>,
    author: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PageArgs {
    #[serde(rename = "doc")]
    _doc: u32,
    page: Option<u32>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScaleArgs {
    #[serde(rename = "doc")]
    _doc: u32,
    page: u32,
    at: Option<[f64; 2]>,
    points: Option<Vec<[f64; 2]>>,
    name: Option<String>,
    unit: Option<String>,
    distance: Option<Value>,
    page_distance: Option<f64>,
    page_unit: Option<String>,
    units_per_point: Option<f64>,
    rect: Option<[f64; 4]>,
    precision: Option<usize>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GroupArgs {
    #[serde(rename = "doc")]
    _doc: u32,
    name: Option<String>,
    group: Option<usize>,
    move_to: Option<usize>,
    members: Option<Vec<Member>>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExportArgs {
    #[serde(rename = "doc")]
    _doc: u32,
    out: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SnapArgs {
    #[serde(rename = "doc")]
    _doc: u32,
    page: u32,
    at: [f64; 2],
    tolerance: Option<f64>,
    endpoints: Option<bool>,
    intersections: Option<bool>,
    midpoints: Option<bool>,
    paths: Option<bool>,
}

pub(crate) struct Change {
    label: String,
    objects: Vec<(ObjectId, Option<Object>, Option<Object>)>,
    max_id: u32,
}

impl Change {
    pub(crate) fn label(&self) -> &str {
        &self.label
    }
    pub(crate) fn apply(&self, pdf: &mut Document, forward: bool) -> Result<(), String> {
        for (id, before, after) in &self.objects {
            if let Some(object) = if forward { after } else { before } {
                pdf.objects.insert(*id, object.clone());
            } else {
                pdf.objects.remove(id);
            }
        }
        pdf.max_id = pdf.max_id.max(self.max_id);
        Ok(())
    }
}

pub(crate) fn query(name: &str, pdf: &Document, args: Value) -> Result<Value, String> {
    match name {
        "measure_info" => {
            let args: GeometryArgs = input(args)?;
            if args.label.is_some() || args.author.is_some() {
                return Err("measure_info only accepts geometry and type".into());
            }
            let page = page_id(pdf, args.page)?;
            validate_points(&args.points)?;
            let scale = page_scale(pdf, page, args.points.first().copied())?;
            let reading = reading(
                args.kind.as_deref().unwrap_or("distance"),
                &args.points,
                &scale,
                false,
            )?;
            Ok(json!({"reading":reading,"scale":scale.json()}))
        }
        "measure_snap" => snap(pdf, input(args)?),
        "measure_list" => {
            let args: PageArgs = input(args)?;
            let (items, unsupported) = measurements(pdf, args.page)?;
            let values = items.iter().map(|item| {
                let m=&item.measure;
                Ok(json!({"page":item.member.page,"index":item.member.index,"id":m.id,"author":m.author,
                    "label":m.label,"points":m.points,"reading":reading(&m.kind,&m.points,&m.scale,false)?,"scale":m.scale.json()}))
            }).collect::<Result<Vec<Value>,String>>()?;
            Ok(
                json!({"count":values.len(),"measurements":values,"unsupported":unsupported,"truncated":false}),
            )
        }
        "measure_groups" => {
            let args: PageArgs = input(args)?;
            if args.page.is_some() {
                return Err("measure_groups takes the document only".into());
            }
            let (entries, _) = measurements(pdf, None)?;
            let groups = groups(pdf)?
                .into_iter()
                .map(|(id, name)| {
                    let members: Vec<_> = entries
                        .iter()
                        .filter(|entry| entry.measure.group == id)
                        .map(|entry| entry.member)
                        .collect();
                    json!({"id":id,"name":name,"count":members.len(),"members":members})
                })
                .collect::<Vec<_>>();
            Ok(json!({"groups":groups,"read_only":false}))
        }
        "measure_scale" => {
            let args: ScaleArgs = input(args)?;
            let scale = page_scale(pdf, page_id(pdf, args.page)?, args.at)?;
            Ok(json!({"scale":scale.json()}))
        }
        _ => Err(format!("unknown tool {name:?}")),
    }
}

pub(crate) fn change(
    name: &str,
    pdf: &mut Document,
    args: Value,
) -> Result<(Value, Change), String> {
    let mut revised = pdf.clone();
    let (label, extra) = match name {
        "measure_scale" => set_scale(&mut revised, input(args)?)?,
        "measure_group_add"
        | "measure_group_rename"
        | "measure_group_delete"
        | "measure_group_assign" => change_group(name, &mut revised, input(args)?)?,
        _ => {
            let kind = name
                .strip_prefix("measure_")
                .filter(|kind| SHAPES.contains(kind))
                .ok_or("unknown measurement tool")?;
            add_measurement(&mut revised, kind, input(args)?)?;
            (format!("Measure {kind}"), json!({}))
        }
    };
    let max_id = revised.max_id;
    let objects = revised
        .objects
        .into_iter()
        .filter_map(|(id, after)| {
            let before = pdf.objects.get(&id);
            (before != Some(&after)).then(|| (id, before.cloned(), Some(after)))
        })
        .collect();
    let delta = Change {
        label,
        objects,
        max_id,
    };
    delta.apply(pdf, true)?;
    Ok((extra, delta))
}

fn input<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, String> {
    serde_json::from_value(value).map_err(|error| error.to_string())
}

fn page_id(pdf: &Document, page: u32) -> Result<ObjectId, String> {
    pdf.get_pages()
        .get(&page)
        .copied()
        .ok_or_else(|| format!("page {page} does not exist"))
}

fn dictionary_data<T: serde::de::DeserializeOwned>(
    pdf: &Document,
    id: ObjectId,
    key: &[u8],
) -> Result<Option<T>, String> {
    let dictionary = pdf.get_dictionary(id).map_err(|error| error.to_string())?;
    let Ok(value) = dictionary.get(key) else {
        return Ok(None);
    };
    let value = value.as_str().map_err(|error| error.to_string())?;
    serde_json::from_slice(value)
        .map(Some)
        .map_err(|error| error.to_string())
}

fn set_data(
    pdf: &mut Document,
    id: ObjectId,
    key: &[u8],
    value: &impl Serialize,
) -> Result<(), String> {
    let bytes = serde_json::to_vec(value).map_err(|error| error.to_string())?;
    let dictionary = pdf
        .get_dictionary_mut(id)
        .map_err(|error| error.to_string())?;
    dictionary.set(key, Object::string_literal(bytes));
    Ok(())
}

fn page_scale(pdf: &Document, page: ObjectId, at: Option<[f64; 2]>) -> Result<Scale, String> {
    let scales: Vec<Scale> = dictionary_data(pdf, page, SCALES)?.unwrap_or_default();
    Ok(scales
        .into_iter()
        .rev()
        .find(|scale| match (scale.rect, at) {
            (Some([left, top, right, bottom]), Some([x, y])) => {
                (left..=right).contains(&x) && (top..=bottom).contains(&y)
            }
            (Some(_), None) => false,
            (None, _) => true,
        })
        .unwrap_or_default())
}

fn validate_points(points: &[[f64; 2]]) -> Result<(), String> {
    if points.is_empty()
        || points.len() > 2048
        || points
            .iter()
            .flatten()
            .any(|v| !v.is_finite() || v.abs() > 1e9)
    {
        return Err("invalid measurement points".into());
    }
    Ok(())
}

fn reading(
    kind: &str,
    points: &[[f64; 2]],
    scale: &Scale,
    construct: bool,
) -> Result<Value, String> {
    validate_points(points)?;
    let pair_count = match kind {
        "distance" => 2,
        "perimeter" | "area" | "angle" | "radius" | "diameter" => 3,
        _ => return Err(format!("unknown measurement type {kind:?}")),
    };
    if (construct || kind != "distance") && points.len() < pair_count {
        return Err(format!("{kind} needs at least {pair_count} points"));
    }
    let scale_x = scale.units_per_point;
    let metric = |p: [f64; 2], q: [f64; 2]| ((q[0] - p[0]).hypot(q[1] - p[1])) * scale_x;
    let first = points[0];
    let last = *points
        .last()
        .ok_or("at least one measurement point is required")?;
    let (mut dx, mut dy) = (
        (last[0] - first[0]) * scale_x,
        (first[1] - last[1]) * scale_x,
    );
    let mut bearing = dy.atan2(dx).to_degrees();
    let mut area = 0.0;
    let mut length = points
        .windows(2)
        .map(|pair| metric(pair[0], pair[1]))
        .sum::<f64>();
    let mut unit = scale.unit.clone();
    let mut shown = String::new();
    let mut circle = None;
    match kind {
        "area" | "perimeter" => {
            let mut twice_area = 0.0;
            for (&a, &b) in points.iter().zip(points.iter().cycle().skip(1)) {
                twice_area +=
                    (a[0] - first[0]) * (b[1] - first[1]) - (b[0] - first[0]) * (a[1] - first[1]);
            }
            area = twice_area.abs() * 0.5 * scale_x * scale_x;
            if kind == "area" {
                length = area;
                unit = format!("{}^2", unit);
            }
        }
        "angle" => {
            let vector = |a: [f64; 2]| [a[0] - points[1][0], a[1] - points[1][1]];
            let (a, b) = (vector(first), vector(points[2]));
            if a[0].hypot(a[1]) == 0.0 || b[0].hypot(b[1]) == 0.0 {
                return Err("angle arms must have positive length".into());
            }
            bearing = (a[0] * b[1] - a[1] * b[0])
                .abs()
                .atan2(a[0] * b[0] + a[1] * b[1])
                .to_degrees();
            unit = "°".into();
            shown = format!("{bearing:.1}°");
            length = 0.0;
            dx = 0.0;
            dy = 0.0;
        }
        "radius" | "diameter" => {
            let (center, radius, residual) = fit_circle(points)?;
            circle = Some(json!({"center":center,"radius":radius,"residual":residual}));
            length = radius * scale_x * if kind == "diameter" { 2.0 } else { 1.0 };
            bearing = 0.0;
            dx = length;
            dy = 0.0;
            let prefix = if kind == "diameter" { "Ø" } else { "R" };
            shown = format!(
                "{prefix} {length:.precision$} {unit}",
                precision = scale.precision
            );
        }
        _ => {}
    }
    if shown.is_empty() {
        shown = format!("{length:.precision$} {unit}", precision = scale.precision);
    }
    let value = if kind == "angle" { bearing } else { length };
    let mut result = json!({"kind":kind,"length":length,"area":area,"delta_x":dx,"delta_y":dy,
        "angle":bearing,"value":value,"unit":unit,"label":shown});
    if let Some(circle) = circle {
        result["circle"] = circle;
    }
    Ok(result)
}

fn fit_circle(points: &[[f64; 2]]) -> Result<([f64; 2], f64, f64), String> {
    let n = points.len() as f64;
    let origin = [
        points.iter().map(|p| p[0]).sum::<f64>() / n,
        points.iter().map(|p| p[1]).sum::<f64>() / n,
    ];
    let (mut xx, mut xy, mut yy, mut xz, mut yz) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for point in points {
        let (x, y) = (point[0] - origin[0], point[1] - origin[1]);
        let z = x * x + y * y;
        xx += x * x;
        yy += y * y;
        xy += x * y;
        xz += x * z * 0.5;
        yz += y * z * 0.5;
    }
    let determinant = xx * yy - xy * xy;
    if determinant <= f64::EPSILON * (xx * yy).max(f64::MIN_POSITIVE) {
        return Err("the circle points are collinear".into());
    }
    let center = [
        origin[0] + (xz * yy - yz * xy) / determinant,
        origin[1] + (yz * xx - xz * xy) / determinant,
    ];
    let radius = points
        .iter()
        .map(|p| (p[0] - center[0]).hypot(p[1] - center[1]))
        .sum::<f64>()
        / n;
    let residual = (points
        .iter()
        .map(|p| ((p[0] - center[0]).hypot(p[1] - center[1]) - radius).powi(2))
        .sum::<f64>()
        / n)
        .sqrt();
    Ok((center, radius, residual))
}

fn set_scale(pdf: &mut Document, args: ScaleArgs) -> Result<(String, Value), String> {
    let page = page_id(pdf, args.page)?;
    let previous = page_scale(
        pdf,
        page,
        args.at
            .or_else(|| args.points.as_ref().and_then(|p| p.first().copied())),
    )?;
    let mut unit = args.unit.unwrap_or(previous.unit);
    let mut ratio_unit = String::from("pt");
    let (units, ratio_length, distance) = if let Some(units) = args.units_per_point {
        (units, 1.0, units)
    } else {
        let distance = args
            .distance
            .ok_or("measurement scale requires a distance")?;
        let distance = if let Some(n) = distance.as_f64() {
            n
        } else {
            let text = distance.as_str().ok_or("invalid distance")?;
            let (value, parsed_unit) = parse_distance(text)?;
            if let Some(parsed_unit) = parsed_unit {
                unit = parsed_unit;
            }
            value
        };
        if let Some(points) = args.points {
            validate_points(&points)?;
            let page_points = points
                .windows(2)
                .map(|p| (p[1][0] - p[0][0]).hypot(p[1][1] - p[0][1]))
                .sum::<f64>();
            (distance / page_points, page_points, distance)
        } else {
            let page_distance = args
                .page_distance
                .ok_or("measurement scale needs page_distance or points")?;
            ratio_unit = args.page_unit.unwrap_or_else(|| String::from("pt"));
            let factor = match ratio_unit.as_str() {
                "pt" => 1.0,
                "in" => 72.0,
                "mm" => 72.0 / 25.4,
                "cm" => 72.0 / 2.54,
                _ => return Err("unsupported page unit".into()),
            };
            (distance / (page_distance * factor), page_distance, distance)
        }
    };
    if !units.is_finite()
        || units <= 0.0
        || unit.trim().is_empty()
        || unit.len() > 128
        || args.precision.unwrap_or(2) > 6
    {
        return Err("invalid measurement scale".into());
    }
    let rect = args
        .rect
        .map(|[l, t, r, b]| [l.min(r), t.min(b), l.max(r), t.max(b)]);
    if rect
        .is_some_and(|[l, t, r, b]| [l, t, r, b].iter().any(|v| !v.is_finite()) || l == r || t == b)
    {
        return Err("invalid scale rectangle".into());
    }
    let scale = Scale {
        units_per_point: units,
        unit: unit.clone(),
        precision: args.precision.unwrap_or(2),
        ratio: format!("{ratio_length} {ratio_unit} = {distance} {unit}"),
        rect,
        name: args.name,
    };
    let mut records: Vec<Scale> = dictionary_data(pdf, page, SCALES)?.unwrap_or_default();
    records.retain(|record| record.rect != scale.rect);
    records.push(scale.clone());
    set_data(pdf, page, SCALES, &records)?;
    Ok((
        "Set measurement scale".into(),
        json!({"scale":scale.json()}),
    ))
}

fn parse_distance(text: &str) -> Result<(f64, Option<String>), String> {
    fn number(text: &str) -> Option<f64> {
        let mut total = 0.0;
        let mut count = 0;
        for part in text.split_whitespace() {
            total += if let Some((n, d)) = part.split_once('/') {
                let divisor = d.parse::<f64>().ok()?;
                if divisor == 0.0 {
                    return None;
                }
                n.parse::<f64>().ok()? / divisor
            } else {
                part.parse::<f64>().ok()?
            };
            count += 1;
        }
        (count > 0 && total.is_finite()).then_some(total)
    }
    let text = text.trim();
    if let Some((feet, inches)) = text.split_once('\'') {
        let feet = number(feet).ok_or("invalid feet")?;
        let inches = inches
            .trim()
            .trim_start_matches('-')
            .trim()
            .trim_end_matches('"')
            .trim();
        let inches = if inches.is_empty() {
            0.0
        } else {
            number(inches).ok_or("invalid inches")?
        };
        return Ok((feet + inches / 12.0, Some("ft".into())));
    }
    if let Some(inches) = text.strip_suffix('"') {
        return Ok((number(inches).ok_or("invalid inches")?, Some("in".into())));
    }
    let split = text
        .find(|ch: char| ch.is_alphabetic())
        .unwrap_or(text.len());
    let unit = text[split..].trim();
    Ok((
        number(text[..split].trim()).ok_or("invalid distance")?,
        (!unit.is_empty()).then(|| unit.into()),
    ))
}

fn add_measurement(pdf: &mut Document, kind: &str, args: GeometryArgs) -> Result<(), String> {
    if args.kind.is_some() {
        return Err("select the measurement type by tool name".into());
    }
    let (label, author) = (
        args.label.unwrap_or_default(),
        args.author.unwrap_or_else(|| "User".into()),
    );
    if label.len() > 512 || author.len() > 512 {
        return Err("measurement label or author exceeds 512 bytes".into());
    }
    let page = page_id(pdf, args.page)?;
    let scale = page_scale(pdf, page, args.points.first().copied())?;
    let read = reading(kind, &args.points, &scale, true)?;
    let mut display_points = args.points.clone();
    if let Some(circle) = read.get("circle") {
        let center: [f64; 2] =
            serde_json::from_value(circle["center"].clone()).map_err(|error| error.to_string())?;
        let radius = circle["radius"].as_f64().ok_or("invalid circle radius")?;
        let angle = (args.points[0][1] - center[1]).atan2(args.points[0][0] - center[0]);
        let direction = [radius * angle.cos(), radius * angle.sin()];
        let end = [center[0] + direction[0], center[1] + direction[1]];
        let start = if kind == "diameter" {
            [center[0] - direction[0], center[1] - direction[1]]
        } else {
            center
        };
        display_points = vec![start, end];
    }
    let projected = annotation_points(pdf, page, &display_points)?;
    let mut annotation = Dictionary::new();
    let mut box_rect = [
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    ];
    for [x, y] in &projected {
        box_rect = [
            box_rect[0].min(*x),
            box_rect[1].min(*y),
            box_rect[2].max(*x),
            box_rect[3].max(*y),
        ];
    }
    box_rect = [
        box_rect[0] - 2.0,
        box_rect[1] - 2.0,
        box_rect[2] + 2.0,
        box_rect[3] + 2.0,
    ];
    let id = uuid::Uuid::new_v4().to_string();
    annotation.set("Type", "Annot");
    annotation.set(
        "Subtype",
        if kind == "area" {
            "Polygon"
        } else if projected.len() == 2 {
            "Line"
        } else {
            "PolyLine"
        },
    );
    annotation.set("Rect", real_array(&box_rect));
    annotation.set("P", page);
    annotation.set("NM", text_string(&id));
    annotation.set("T", text_string(&author));
    annotation.set(
        "Contents",
        text_string(read["label"].as_str().unwrap_or_default()),
    );
    annotation.set("C", real_array(&[0.0, 0.28, 0.78]));
    annotation.set("F", 4);
    let vertices: Vec<_> = projected.iter().flatten().copied().collect();
    annotation.set(
        if projected.len() == 2 {
            "L"
        } else {
            "Vertices"
        },
        real_array(&vertices),
    );
    annotation.set("Measure",dictionary! {"Type"=>"Measure","Subtype"=>"RL","R"=>text_string(&scale.ratio),
        "X"=>vec![Object::Dictionary(dictionary! {"U"=>text_string(&scale.unit),"C"=>scale.units_per_point as f32})],
        "D"=>vec![Object::Dictionary(dictionary! {"U"=>text_string(&scale.unit),"C"=>1.0f32})],
        "A"=>vec![Object::Dictionary(dictionary! {"U"=>text_string(&format!("{}^2",scale.unit)),"C"=>1.0f32})],
    });
    let data = Measurement {
        kind: kind.into(),
        points: args.points,
        label,
        author,
        id,
        scale,
        group: 0,
    };
    annotation.set(
        MEASURE,
        Object::string_literal(serde_json::to_vec(&data).map_err(|error| error.to_string())?),
    );
    let mut annots = annotations(pdf, page)?;
    let appearance = pdf.add_object(measurement_appearance(kind, &projected, box_rect));
    annotation.set("AP", dictionary! {"N" => appearance});
    let id = pdf.add_object(annotation);
    annots.push(Object::Reference(id));
    pdf.get_dictionary_mut(page)
        .map_err(|error| error.to_string())?
        .set("Annots", annots);
    Ok(())
}

fn measurement_appearance(kind: &str, points: &[[f32; 2]], rect: [f32; 4]) -> Stream {
    use std::fmt::Write as _;

    let mut strokes = String::from("q 0 0.28 0.78 RG 1.25 w 1 J 1 j\n");
    for (index, [x, y]) in points.iter().enumerate() {
        let operator = if index == 0 { "m" } else { "l" };
        let x = x - rect[0];
        let y = y - rect[1];
        let _ = writeln!(strokes, "{x:.4} {y:.4} {operator}");
    }
    if kind == "area" {
        strokes.push_str("h\n");
    }
    strokes.push_str("S Q\n");
    Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Form",
            "BBox" => real_array(&[0.0, 0.0, rect[2] - rect[0], rect[3] - rect[1]]),
            "Resources" => Dictionary::new(),
        },
        strokes.into_bytes(),
    )
}

fn real_array(values: &[f32]) -> Vec<Object> {
    values.iter().copied().map(Object::from).collect()
}

fn annotation_points(
    pdf: &Document,
    page: ObjectId,
    points: &[[f64; 2]],
) -> Result<Vec<[f32; 2]>, String> {
    let inspect = crate::pdf::Summary { document: pdf };
    let object = inspect
        .inherited(page, b"CropBox")
        .or_else(|| inspect.inherited(page, b"MediaBox"))
        .ok_or("page has no dimensions")?;
    let values = object.as_array().map_err(|error| error.to_string())?;
    let [left, bottom, right, top] = values.as_slice() else {
        return Err("invalid page dimensions".into());
    };
    let value = |value: &Object| {
        value
            .as_float()
            .map(f64::from)
            .map_err(|error| error.to_string())
    };
    let (left, bottom, right, top) = (value(left)?, value(bottom)?, value(right)?, value(top)?);
    let rotation = inspect
        .inherited(page, b"Rotate")
        .and_then(|value| value.as_i64().ok())
        .unwrap_or(0)
        .rem_euclid(360);
    let unit = inspect
        .inherited(page, b"UserUnit")
        .and_then(|value| value.as_float().ok())
        .map(f64::from)
        .unwrap_or(1.0);
    if !matches!(rotation, 0 | 90 | 180 | 270) || unit <= 0.0 {
        return Err("unsupported page geometry".into());
    }
    Ok(points
        .iter()
        .map(|[x, y]| {
            let (x, y) = (x / unit, y / unit);
            let result = match rotation {
                90 => [left + y, bottom + x],
                180 => [right - x, bottom + y],
                270 => [right - y, top - x],
                _ => [left + x, top - y],
            };
            result.map(|value| value as f32)
        })
        .collect())
}

fn annotations(pdf: &Document, page: ObjectId) -> Result<Vec<Object>, String> {
    let dictionary = pdf
        .get_dictionary(page)
        .map_err(|error| error.to_string())?;
    let Ok(annots) = dictionary.get(b"Annots") else {
        return Ok(Vec::new());
    };
    let value = pdf
        .dereference(annots)
        .map_err(|error| error.to_string())?
        .1;
    match value {
        Object::Null => Ok(Vec::new()),
        Object::Array(array) => Ok(array.clone()),
        _ => Err("invalid page annotations".into()),
    }
}

struct Entry {
    member: Member,
    id: ObjectId,
    measure: Measurement,
}
fn measurements(pdf: &Document, selected: Option<u32>) -> Result<(Vec<Entry>, Vec<Value>), String> {
    let pages = pdf.get_pages();
    if let Some(page) = selected
        && !pages.contains_key(&page)
    {
        return Err(format!("page {page} does not exist"));
    }
    let mut supported = Vec::new();
    let mut unsupported = Vec::new();
    for (number, page) in pages {
        if selected.is_some_and(|page| page != number) {
            continue;
        }
        let mut index = 0;
        for value in annotations(pdf, page)? {
            let (id, value) = pdf.dereference(&value).map_err(|error| error.to_string())?;
            let Ok(dict) = value.as_dict() else { continue };
            if !dict.has(b"Measure") && !dict.has(MEASURE) {
                continue;
            }
            index += 1;
            let (Some(id), Ok(raw)) = (id, dict.get(MEASURE).and_then(Object::as_str)) else {
                unsupported.push(json!({"page":number,"index":index,"reason":"measurement annotation uses an unsupported representation"}));
                continue;
            };
            let measure: Measurement =
                serde_json::from_slice(raw).map_err(|error| error.to_string())?;
            supported.push(Entry {
                member: Member {
                    page: number,
                    index,
                },
                id,
                measure,
            });
        }
    }
    Ok((supported, unsupported))
}

#[derive(Serialize, Deserialize)]
struct Groups {
    next: usize,
    names: BTreeMap<usize, String>,
}

impl Default for Groups {
    fn default() -> Self {
        Self {
            next: 1,
            names: BTreeMap::from([(0, "Default".into())]),
        }
    }
}

fn groups(pdf: &Document) -> Result<BTreeMap<usize, String>, String> {
    let catalog = pdf
        .trailer
        .get(b"Root")
        .and_then(Object::as_reference)
        .map_err(|error| error.to_string())?;
    Ok(dictionary_data::<Groups>(pdf, catalog, GROUPS)?
        .unwrap_or_default()
        .names)
}

fn change_group(
    name: &str,
    pdf: &mut Document,
    args: GroupArgs,
) -> Result<(String, Value), String> {
    let catalog = pdf
        .trailer
        .get(b"Root")
        .and_then(Object::as_reference)
        .map_err(|error| error.to_string())?;
    let mut groups: Groups = dictionary_data(pdf, catalog, GROUPS)?.unwrap_or_default();
    let validate_name = |name: Option<&str>, except: Option<usize>| -> Result<String, String> {
        let name = name.unwrap_or_default().trim();
        if name.is_empty() || name.len() > 256 {
            return Err("invalid measurement group name".into());
        }
        if groups
            .names
            .iter()
            .any(|(id, existing)| Some(*id) != except && existing.eq_ignore_ascii_case(name))
        {
            return Err("Choose a unique measurement group name".into());
        }
        Ok(name.into())
    };
    let id = args.group.filter(|group| groups.names.contains_key(group));
    let mut extra = json!({});
    let label = match name {
        "measure_group_add" => {
            let name = validate_name(args.name.as_deref(), None)?;
            let id = groups.next;
            groups.next = id
                .checked_add(1)
                .ok_or("measurement group limit exceeded")?;
            groups.names.insert(id, name);
            extra["group"] = json!(id);
            "Add measurement group"
        }
        "measure_group_rename" => {
            let id = id.ok_or("measurement group does not exist")?;
            let new = validate_name(args.name.as_deref(), Some(id))?;
            groups.names.insert(id, new);
            "Rename measurement group"
        }
        "measure_group_delete" => {
            let id = id.ok_or("measurement group does not exist")?;
            if id == 0 {
                return Err(
                    "Keep the default group and select another measurement group to delete".into(),
                );
            }
            let (entries, _) = measurements(pdf, None)?;
            let members = entries
                .into_iter()
                .filter(|entry| entry.measure.group == id)
                .collect::<Vec<_>>();
            if !members.is_empty() {
                let move_to = args
                    .move_to
                    .filter(|move_to| *move_to != id && groups.names.contains_key(move_to))
                    .ok_or_else(|| {
                        format!(
                            "the group still has {} measurement{}: choose a group to move them to",
                            members.len(),
                            if members.len() == 1 { "" } else { "s" }
                        )
                    })?;
                for mut entry in members {
                    entry.measure.group = move_to;
                    set_data(pdf, entry.id, MEASURE, &entry.measure)?;
                }
            }
            groups.names.remove(&id);
            "Delete measurement group"
        }
        "measure_group_assign" => {
            let id = id.ok_or("measurement group does not exist")?;
            let members: BTreeSet<_> = args.members.unwrap_or_default().into_iter().collect();
            if members.is_empty() {
                return Err("select one or more measurements".into());
            }
            let (entries, _) = measurements(pdf, None)?;
            let mut found = BTreeSet::new();
            for mut entry in entries
                .into_iter()
                .filter(|entry| members.contains(&entry.member))
            {
                found.insert(entry.member);
                entry.measure.group = id;
                set_data(pdf, entry.id, MEASURE, &entry.measure)?;
            }
            if found != members {
                return Err("a selected measurement does not exist".into());
            }
            "Move to measurement group"
        }
        _ => return Err("unknown measurement group operation".into()),
    };
    set_data(pdf, catalog, GROUPS, &groups)?;
    Ok((label.into(), extra))
}

pub(crate) fn export(pdf: &Document, args: Value) -> Result<(PathBuf, Vec<u8>, Value), String> {
    use std::fmt::Write;
    let args: ExportArgs = input(args)?;
    let (entries, unsupported) = measurements(pdf, None)?;
    let mut csv = String::from("Page,Index,Type,Value,Unit,Label,Author,Scale\r\n");
    let quote = |value: &str| format!("\"{}\"", value.replace('"', "\"\""));
    for entry in &entries {
        let m = &entry.measure;
        let value = reading(&m.kind, &m.points, &m.scale, false)?;
        write!(
            &mut csv,
            "{},{},{},{},{},{},{},{}\r\n",
            entry.member.page,
            entry.member.index,
            m.kind,
            value["value"],
            quote(value["unit"].as_str().unwrap_or_default()),
            quote(&m.label),
            quote(&m.author),
            quote(&m.scale.ratio)
        )
        .map_err(|error| error.to_string())?;
    }
    let reply = json!({"count":entries.len(),"truncated":false,"unsupported":unsupported.len()});
    Ok((args.out, csv.into_bytes(), reply))
}

type Point = [f64; 2];
type Matrix = [f64; 6];
type Segment = (Point, Point);

fn snap(pdf: &Document, args: SnapArgs) -> Result<Value, String> {
    validate_points(&[args.at])?;
    let page = page_id(pdf, args.page)?;
    let tolerance = args.tolerance.unwrap_or(8.0);
    if !(0.0..=10_000.0).contains(&tolerance) {
        return Err("invalid snap tolerance".into());
    }
    let (segments, truncated) = vector_segments(pdf, page)?;
    let mut selected = None;
    let mut nearest = f64::INFINITY;
    let mut consider = |kind: &str, point: Point| {
        let distance = (point[0] - args.at[0]).hypot(point[1] - args.at[1]);
        if distance <= tolerance && distance < nearest - 1e-10 {
            selected = Some(json!({"kind":kind,"point":point,"distance":distance}));
            nearest = distance;
        }
    };
    for &(a, b) in &segments {
        if args.endpoints.unwrap_or(true) {
            consider("endpoint", a);
            consider("endpoint", b);
        }
        if args.midpoints.unwrap_or(true) {
            consider("midpoint", [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5]);
        }
    }
    let mut limited = false;
    if args.intersections.unwrap_or(true) {
        const MAX_PAIRS: usize = 500_000;
        let mut examined = 0;
        'pairs: for (index, &first) in segments.iter().enumerate() {
            for &second in &segments[index + 1..] {
                if examined >= MAX_PAIRS {
                    limited = true;
                    break 'pairs;
                }
                examined += 1;
                if let Some(point) = intersection(first, second) {
                    consider("intersection", point);
                }
            }
        }
    }
    if selected.is_none() && args.paths.unwrap_or(true) {
        for &(a, b) in &segments {
            let d = [b[0] - a[0], b[1] - a[1]];
            let len = d[0] * d[0] + d[1] * d[1];
            if len > 0.0 {
                let t = (((args.at[0] - a[0]) * d[0] + (args.at[1] - a[1]) * d[1]) / len)
                    .clamp(0.0, 1.0);
                let point = [a[0] + t * d[0], a[1] + t * d[1]];
                let distance = (point[0] - args.at[0]).hypot(point[1] - args.at[1]);
                if distance <= tolerance && distance < nearest {
                    nearest = distance;
                    selected = Some(json!({"kind":"path","point":point,"distance":distance}));
                }
            }
        }
    }
    Ok(
        json!({"snap":selected,"segments":segments.len(),"intersection_limited":limited,"truncated":truncated}),
    )
}

fn intersection((a, b): Segment, (c, d): Segment) -> Option<Point> {
    let (u, v, w) = (
        [b[0] - a[0], b[1] - a[1]],
        [d[0] - c[0], d[1] - c[1]],
        [c[0] - a[0], c[1] - a[1]],
    );
    let cross = |p: Point, q: Point| p[0] * q[1] - p[1] * q[0];
    let denominator = cross(u, v);
    if denominator.abs() < 1e-12 {
        return None;
    }
    let (t, s) = (cross(w, v) / denominator, cross(w, u) / denominator);
    ((0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&s))
        .then_some([a[0] + t * u[0], a[1] + t * u[1]])
}

fn vector_segments(pdf: &Document, page: ObjectId) -> Result<(Vec<Segment>, bool), String> {
    use lopdf::content::Content;
    const MAX_BYTES: usize = 8 * 1024 * 1024;
    const MAX_SEGMENTS: usize = 10_000;
    let mut encoded = Vec::new();
    for id in pdf.get_page_contents(page) {
        let stream = pdf
            .get_object(id)
            .and_then(Object::as_stream)
            .map_err(|e| e.to_string())?;
        let parts = stream
            .get_plain_content_with_limit(MAX_BYTES.saturating_sub(encoded.len()))
            .map_err(|e| e.to_string())?;
        if parts.len() >= MAX_BYTES.saturating_sub(encoded.len()) {
            return Err("page paths exceed the snap byte budget".into());
        }
        encoded.extend_from_slice(&parts);
        encoded.push(b'\n');
    }
    if encoded.is_empty() {
        return Ok((Vec::new(), false));
    }
    let inspect = crate::pdf::Summary { document: pdf };
    let bounds = inspect
        .inherited(page, b"CropBox")
        .or_else(|| inspect.inherited(page, b"MediaBox"))
        .and_then(|value| value.as_array().ok())
        .ok_or("page has no bounds")?;
    let [l, b, r, t] = bounds.as_slice() else {
        return Err("invalid page bounds".into());
    };
    let number = |value: &Object| value.as_float().map(f64::from).map_err(|e| e.to_string());
    let (l, b, r, t) = (number(l)?, number(b)?, number(r)?, number(t)?);
    let unit = inspect
        .inherited(page, b"UserUnit")
        .and_then(|v| v.as_float().ok())
        .map(f64::from)
        .unwrap_or(1.0);
    let rotation = inspect
        .inherited(page, b"Rotate")
        .and_then(|v| v.as_i64().ok())
        .unwrap_or(0)
        .rem_euclid(360);
    if !matches!(rotation, 0 | 90 | 180 | 270) || unit <= 0.0 {
        return Err("unsupported page geometry".into());
    }
    let view = |[x, y]: Point| {
        match rotation {
            90 => [y - b, x - l],
            180 => [r - x, y - b],
            270 => [t - y, r - x],
            _ => [x - l, t - y],
        }
        .map(|a| a * unit)
    };
    let transform =
        |[a, b, c, d, e, f]: Matrix, [x, y]: Point| [a * x + c * y + e, b * x + d * y + f];
    let mut matrix: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    let mut matrices = Vec::new();
    let mut segments = Vec::new();
    let mut pending = Vec::new();
    let (mut start, mut current) = (None, None);
    let push = |pending: &mut Vec<Segment>, a, b| {
        if a != b {
            pending.push((a, b));
        }
    };
    for command in Content::decode(&encoded)
        .map_err(|e| e.to_string())?
        .operations
    {
        let props = command.operands.as_slice();
        match command.operator.as_str() {
            "q" => {
                if matrices.len() >= 64 {
                    return Err("path graphics stack exceeds the snap limit".into());
                }
                matrices.push(matrix);
            }
            "Q" => {
                matrix = matrices.pop().ok_or("unbalanced path graphics state")?;
            }
            "cm" => {
                let [a, b, c, d, e, f] = props else {
                    return Err("invalid path transform".into());
                };
                let (x, y, z) = (
                    transform(matrix, [number(a)?, number(b)?]),
                    transform(matrix, [number(c)?, number(d)?]),
                    transform(matrix, [number(e)?, number(f)?]),
                );
                matrix = [
                    x[0] - matrix[4],
                    x[1] - matrix[5],
                    y[0] - matrix[4],
                    y[1] - matrix[5],
                    z[0],
                    z[1],
                ];
            }
            "m" | "l" => {
                let [x, y] = props else {
                    return Err("invalid path point".into());
                };
                let p = view(transform(matrix, [number(x)?, number(y)?]));
                if command.operator == "m" {
                    start = Some(p);
                } else if let Some(last) = current {
                    push(&mut pending, last, p);
                }
                current = Some(p);
            }
            "re" => {
                let [x, y, w, h] = props else {
                    return Err("invalid rectangle path".into());
                };
                let (x, y, w, h) = (number(x)?, number(y)?, number(w)?, number(h)?);
                let points = [[x, y], [x + w, y], [x + w, y + h], [x, y + h]]
                    .map(|point| view(transform(matrix, point)));
                for i in 0..4 {
                    push(&mut pending, points[i], points[(i + 1) % 4]);
                }
                start = Some(points[0]);
                current = start;
            }
            "h" => {
                if let (Some(a), Some(b)) = (current, start) {
                    push(&mut pending, a, b);
                }
                current = start;
            }
            "S" | "s" | "f" | "F" | "f*" | "B" | "B*" | "b" | "b*" => {
                if !matches!(command.operator.as_str(), "S" | "B" | "B*")
                    && let (Some(a), Some(b)) = (current, start)
                {
                    push(&mut pending, a, b);
                }
                segments.append(&mut pending);
                current = None;
                start = None;
            }
            "n" => {
                pending.clear();
                current = None;
                start = None;
            }
            "c" | "v" | "y" | "W" | "W*" => {
                return Err("snap geometry for curved or clipped paths is not supported".into());
            }
            "Do" => {
                let [name] = props else {
                    return Err("invalid path external object".into());
                };
                let name = name.as_name().map_err(|e| e.to_string())?;
                let Some(object) = inspect
                    .inherited(page, b"Resources")
                    .and_then(|v| v.as_dict().ok())
                    .and_then(|v| inspect.dictionary(v, b"XObject"))
                    .and_then(|v| inspect.value(v, name))
                    .and_then(|v| v.as_stream().ok())
                else {
                    return Err("cannot inspect a path external object".into());
                };
                if object.dict.get(b"Subtype").and_then(Object::as_name).ok() != Some(b"Image") {
                    return Err("snap geometry inside form objects is not supported".into());
                }
            }
            _ => {}
        }
        if segments.len() + pending.len() > MAX_SEGMENTS {
            segments.truncate(MAX_SEGMENTS);
            return Ok((segments, true));
        }
    }
    Ok((segments, false))
}
