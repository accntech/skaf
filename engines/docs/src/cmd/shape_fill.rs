//! Fill commands and the gradient controls shared by the drawing UI.

use std::sync::Arc;

use serde_json::{Value, json};
use skaf_docs_model::{
    fill::{Fill, Gradient, GradientFlip, GradientKind, PathShape},
    para::InlineObject,
    props::Rgb,
    wordart::GradStop,
};

use crate::{CmdError, CmdResult, CommandSpec, Session, p};

const MAX_PARAM_STOPS: usize = 64;

pub fn specs() -> Vec<CommandSpec> {
    let fill = CommandSpec::new("shape.fill", "Choose interior paint", "Shape Format › Shape Styles", shape_fill)
            .params(r#"{"color": "RRGGBB" | null, "transparency"?: %} | {"gradient": {"stops": [{"pos": %, "color": "RRGGBB", "transparency"?: %}], "type"?: "linear|radial|rectangular|path", "angle"?: deg, "focus"?: [l,t,r,b], "tile"?: [l,t,r,b], "scaled"?: bool, "rotateWithShape"?: bool}}"#)
            .when(super::objects::has_shape_or_canvas);
    Vec::from([fill])
}

enum Change {
    Replace(Option<Fill>),
    Paint { color: Rgb, transparency: Option<f32> },
}

impl Change {
    fn replace(&self, target: &mut Option<Fill>) {
        let new_fill = match self {
            Self::Replace(value) => value.clone(),
            Self::Paint { color, transparency } => {
                let inherited = match target {
                    Some(Fill::Flat(skaf_docs_model::wordart::ColorOpacity { transparency, .. })) => *transparency,
                    _ => 0.0,
                };
                Fill::Flat(skaf_docs_model::wordart::ColorOpacity { color: *color, transparency: transparency.unwrap_or(inherited) }).sanitized()
            }
        };
        *target = new_fill;
    }
}

fn shape_fill(session: &mut Session, args: &Value) -> CmdResult {
    let change = parse(args)?;
    let selection = super::objects::target_objects(session, |object| matches!(object, InlineObject::Shape { .. }) || object.is_canvas());
    let positions = selection.into_iter().map(|(pos, _)| pos).collect::<Vec<_>>();
    let count = positions.len();
    if count == 0 {
        return Err(CmdError::Disabled("Choose a shape first.".into()));
    }
    let mut last = None;
    for position in positions {
        last = Some(super::objects::edit_obj(session, &position, |object| {
            if let InlineObject::Shape { fill, .. } = object {
                change.replace(fill);
            } else if let Some(canvas) = super::canvas::style_mut(object) {
                change.replace(&mut canvas.fill);
            }
        })?);
    }
    let object = serde_json::to_value(last).unwrap_or(Value::Null);
    Ok(json!({"object": object, "count": count}))
}

fn color(args: &Value) -> Result<Rgb, CmdError> {
    let parsed = match args.get("color") {
        Some(Value::String(input)) => Rgb::parse(input),
        _ => None,
    };
    parsed.ok_or_else(|| CmdError::Params("Give `color` as an RRGGBB string.".into()))
}

fn gradient_error(error: &str) -> CmdError {
    CmdError::Params(format!("`gradient`: {error}"))
}

fn rectangle(args: &Value, key: &str, default: f32) -> Option<[f32; 4]> {
    let values = args.get(key)?.as_array()?;
    Some(std::array::from_fn(|index| values.get(index).and_then(Value::as_f64).map_or(default, |n| n as f32)))
}

fn linear(angle: f32, scaled: bool) -> GradientKind {
    GradientKind::Linear { angle, scaled }
}

fn circle(focus: [f32; 4]) -> GradientKind {
    GradientKind::Path { shape: PathShape::Circle, focus }
}

fn make_gradient(stops: Vec<GradStop>, kind: GradientKind, tile: Option<[f32; 4]>, rot_with_shape: bool) -> Fill {
    Fill::Gradient(Arc::new(Gradient { stops, kind, tile, rot_with_shape, flip: GradientFlip::None }))
}

fn parse(args: &Value) -> Result<Change, CmdError> {
    let Some(input) = args.get("gradient") else {
        return if args.get("color").is_none_or(Value::is_null) {
            Ok(Change::Replace(None))
        } else {
            Ok(Change::Paint { color: color(args)?, transparency: p::f32(args, "transparency") })
        };
    };
    if !input.is_object() {
        return Err(gradient_error("an object"));
    }
    let list = input["stops"].as_array().ok_or_else(|| gradient_error("`stops` is a list"))?;
    let mut stops = Vec::with_capacity(list.len().min(MAX_PARAM_STOPS));
    for stop in list.iter().take(MAX_PARAM_STOPS) {
        stops.push(GradStop {
            pos: p::f32(stop, "pos").unwrap_or_default(),
            ink: From::from((color(stop)?, p::f32(stop, "transparency").unwrap_or_default())),
        });
    }
    if stops.len() < 2 {
        return Err(gradient_error("two or more stops"));
    }
    let kind = match input["type"].as_str().unwrap_or("linear") {
        "linear" => linear(p::f32(input, "angle").unwrap_or(90.0), p::bool(input, "scaled").unwrap_or(false)),
        path => {
            let shape = match path {
                "radial" => PathShape::Circle,
                "rectangular" => PathShape::Rect,
                "path" => PathShape::Shape,
                kind => return Err(gradient_error(&format!("unknown type `{kind}`"))),
            };
            GradientKind::Path { shape, focus: rectangle(input, "focus", 50.0).unwrap_or([50.0; 4]) }
        }
    };
    make_gradient(stops, kind, rectangle(input, "tile", 0.0), p::bool(input, "rotateWithShape").unwrap_or(true))
        .sanitized()
        .map(|fill| Change::Replace(Some(fill)))
        .ok_or_else(|| gradient_error("no stops"))
}

pub fn params(fill: Option<&Fill>) -> Value {
    let Some(fill) = fill else { return json!({"color": null}) };
    let gradient = match fill {
        Fill::Flat(skaf_docs_model::wordart::ColorOpacity { color, transparency }) => {
            return json!({"color": color.hex(), "transparency": transparency});
        }
        Fill::Gradient(value) => value,
    };
    let mut command = match gradient.kind {
        GradientKind::Linear { angle, scaled } => json!({"type": "linear", "angle": angle, "scaled": scaled}),
        GradientKind::Path { shape, focus } => {
            let kind = match shape {
                PathShape::Circle => "radial",
                PathShape::Rect => "rectangular",
                PathShape::Shape => "path",
            };
            json!({"type": kind, "focus": focus})
        }
    };
    let stops = &gradient.stops;
    command["stops"] =
        Value::Array(stops.iter().map(|s| json!({"pos": s.pos, "color": s.ink.color.hex(), "transparency": s.ink.transparency})).collect());
    command["rotateWithShape"] = Value::Bool(gradient.rot_with_shape);
    if let Some(tile) = gradient.tile {
        command["tile"] = json!(tile);
    }
    json!({"gradient": command})
}

/// Linear angles in the order offered by the gradient picker.
pub const LINEAR_DIRECTIONS: [f32; 8] = {
    let mut result = [0.0; 8];
    let mut source = 0;
    let mut target = 0;
    while source < VARIATION_GRID.len() {
        if let Direction::Linear(angle) = VARIATION_GRID[source] {
            result[target] = angle;
            target += 1;
        }
        source += 1;
    }
    assert!(target == result.len());
    result
};
pub const PATH_DIRECTIONS: [[f32; 4]; 5] = [corner(0), corner(1), [50.0; 4], corner(2), corner(3)];

const fn corner(index: usize) -> [f32; 4] {
    let left = if index.is_multiple_of(2) { 100.0 } else { 0.0 };
    let top = if index < 2 { 100.0 } else { 0.0 };
    [left, top, 100.0 - left, 100.0 - top]
}

pub fn corner_tile(focus: [f32; 4]) -> Option<[f32; 4]> {
    (0..4).any(|i| corner(i) == focus).then(|| focus.map(|inset| inset - 100.0))
}

fn stops_at<const N: usize>(positions: [f32; N], colors: [Rgb; N]) -> Vec<GradStop> {
    positions.into_iter().zip(colors).map(|(pos, color)| GradStop { pos, ink: From::from((color, 0.0)) }).collect()
}

pub fn default_gradient(accent: Rgb) -> Fill {
    let colors = [0.95, 0.55, 0.55, 0.70].map(|light| accent.modified("lumMod", 1.0 - light).modified("lumOff", light));
    make_gradient(stops_at([0.0, 74.0, 83.0, 100.0], colors), linear(90.0, true), None, true)
}

enum Direction {
    Linear(f32),
    Radial([f32; 4]),
}

const VARIATION_GRID: [Direction; 13] = [
    Direction::Linear(45.0),
    Direction::Linear(90.0),
    Direction::Linear(135.0),
    Direction::Radial(corner(0)),
    Direction::Radial(corner(1)),
    Direction::Linear(0.0),
    Direction::Radial([50.0; 4]),
    Direction::Linear(180.0),
    Direction::Radial(corner(2)),
    Direction::Radial(corner(3)),
    Direction::Linear(315.0),
    Direction::Linear(270.0),
    Direction::Linear(225.0),
];

pub fn variations(color: Rgb) -> [Vec<(Fill, String)>; 2] {
    [("tint", [0.66, 0.445, 0.235], 1.6), ("shade", [0.3, 0.675, 1.0], 1.15)].map(|(operation, levels, saturation)| {
        let colors = levels.map(|level| color.modified(operation, level).modified("satMod", saturation));
        let stops = stops_at([0.0, 50.0, 100.0], colors);
        VARIATION_GRID
            .iter()
            .map(|dir| match *dir {
                Direction::Linear(angle) => (make_gradient(stops.clone(), linear(angle, true), None, true), linear_direction_name(angle)),
                Direction::Radial(focus) => (make_gradient(stops.clone(), circle(focus), corner_tile(focus), true), path_direction_name(focus)),
            })
            .collect()
    })
}

const STYLES: [&[(f32, &str, f64)]; 5] = [
    &[(0.0, "tint", 0.2), (100.0, "tint", 0.6)],
    &[(0.0, "tint", 0.4), (50.0, "", 1.0), (100.0, "shade", 0.75)],
    &[(0.0, "", 1.0), (100.0, "shade", 0.5)],
    &[(0.0, "shade", 0.75), (50.0, "", 1.0), (100.0, "tint", 0.4)],
    &[(0.0, "tint", 0.4), (100.0, "shade", 0.75)],
];

pub fn presets(theme: &[Rgb]) -> Vec<Fill> {
    let mut fills = Vec::with_capacity(30);
    for (index, style) in STYLES.iter().enumerate() {
        let kind = if index == STYLES.len() - 1 { circle([50.0; 4]) } else { linear(90.0, false) };
        for accent in 4..10 {
            let base = theme.get(accent).copied().unwrap_or(Rgb(68, 114, 196));
            let stops = style
                .iter()
                .map(|&(pos, transform, amount)| GradStop {
                    pos,
                    ink: From::from((if transform.is_empty() { base } else { base.modified(transform, amount) }, 0.0)),
                })
                .collect();
            fills.push(make_gradient(stops, kind, None, true));
        }
    }
    fills
}

pub const PRESET_STYLES: [&str; 5] = ["Soft", "Lit from Top", "Deep", "Lit from Bottom", "Center Glow"];

pub fn linear_direction_name(angle: f32) -> String {
    let names = [
        "Linear Right",
        "Linear Diagonal - Top Left to Bottom Right",
        "Linear Down",
        "Linear Diagonal - Top Right to Bottom Left",
        "Linear Left",
        "Linear Diagonal - Bottom Right to Top Left",
        "Linear Up",
        "Linear Diagonal - Bottom Left to Top Right",
    ];
    let exact = angle.round() as i32;
    if (0..360).contains(&exact) && exact % 45 == 0 { names[(exact / 45) as usize] } else { "Linear" }.into()
}

pub fn path_direction_name(focus: [f32; 4]) -> String {
    let names = ["From Bottom Right Corner", "From Bottom Left Corner", "From Top Right Corner", "From Top Left Corner"];
    (0..4).find(|&i| focus.map(|v| v.round() as i32) == corner(i).map(|v| v as i32)).map_or("From Center", |index| names[index]).into()
}

pub mod stops {
    use skaf_docs_model::{
        props::Rgb,
        wordart::{GradStop, MAX_STOPS},
    };

    pub fn at(stops: &[GradStop], pos: f32) -> (Rgb, f32) {
        let i = stops.partition_point(|s| s.pos.partial_cmp(&pos).is_none_or(|order| order.is_lt()));
        let Some(first) = stops.get(i.saturating_sub(1)) else { return (Rgb::BLACK, 0.0) };
        let Some(second) = stops.get(i).filter(|_| i != 0) else { return (first.ink.color, first.ink.transparency) };
        let span = second.pos - first.pos;
        let ratio = if span > 0.0 { (pos - first.pos) / span } else { 0.0 };
        let lerp = |a, b| a + (b - a) * ratio;
        let channel = |a, b| lerp(f32::from(a), f32::from(b)).round().clamp(0.0, 255.0) as u8;
        (
            Rgb(
                channel(first.ink.color.0, second.ink.color.0),
                channel(first.ink.color.1, second.ink.color.1),
                channel(first.ink.color.2, second.ink.color.2),
            ),
            lerp(first.ink.transparency, second.ink.transparency),
        )
    }

    pub fn add(stops: &mut Vec<GradStop>, pos: f32) -> Option<usize> {
        if stops.len() >= MAX_STOPS {
            return None;
        }
        let pos = if pos.is_finite() { pos.clamp(0.0, 100.0) } else { 50.0 };
        let (color, transparency) = at(stops, pos);
        Some(insert_ordered(stops, GradStop { pos, ink: From::from((color, transparency)) }))
    }

    fn insert_ordered(stops: &mut Vec<GradStop>, stop: GradStop) -> usize {
        let index = stops.partition_point(|s| s.pos <= stop.pos);
        stops.insert(index, stop);
        index
    }

    pub fn remove(stops: &mut Vec<GradStop>, index: usize) -> bool {
        // A gradient remains editable only with two or more stops.
        if stops.len() > 2 && stops.get(index).is_some() {
            stops.remove(index);
            return true;
        }
        false
    }

    pub fn move_to(stops: &mut Vec<GradStop>, index: usize, pos: f32) -> usize {
        if index >= stops.len() || !pos.is_finite() {
            return index;
        }
        let mut moved = stops.remove(index);
        moved.pos = pos.clamp(0.0, 100.0);
        insert_ordered(stops, moved)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use skaf_docs_model::wordart::MAX_STOPS;

    fn sample(pos: f32, value: u8, transparency: f32) -> GradStop {
        GradStop { pos, ink: From::from((Rgb(value, value, value), transparency)) }
    }

    #[test]
    fn fill_commands_round_trip_the_supported_gradient_fields() {
        let sample_stops = vec![sample(0.0, 10, 0.0), sample(40.0, 90, 25.0), sample(100.0, 250, 100.0)];
        let directions = [
            linear(135.0, false),
            linear(45.0, true),
            circle(corner(0)),
            GradientKind::Path { shape: PathShape::Rect, focus: [50.0; 4] },
            GradientKind::Path { shape: PathShape::Shape, focus: [50.0; 4] },
        ];
        let solid = Fill::Flat(skaf_docs_model::wordart::ColorOpacity { color: Rgb(1, 2, 3), transparency: 35.0 });
        assert!(matches!(parse(&params(Some(&solid))), Ok(Change::Paint { color: Rgb(1, 2, 3), transparency: Some(35.0) })));
        assert!(matches!(parse(&params(None)), Ok(Change::Replace(None))));
        for direction in directions {
            let expected = make_gradient(sample_stops.clone(), direction, None, false);
            let back = parse(&params(Some(&expected))).unwrap_or_else(|err| panic!("{err}"));
            assert!(matches!(back, Change::Replace(Some(actual)) if actual == expected));
        }
        let tiled = &variations(Rgb(9, 9, 9))[0][3].0;
        assert!(matches!(parse(&params(Some(tiled))), Ok(Change::Replace(Some(actual))) if actual == *tiled));
    }

    #[test]
    fn variation_slots_keep_expected_tints_geometry_and_names() {
        let accent = Rgb(21, 96, 130);
        let [light, dark] = variations(accent);
        for set in [&light, &dark] {
            assert_eq!(set.len(), 13);
            assert_eq!(set[1].1, "Linear Down");
            assert_eq!(set[6].1, "From Center");
            for (index, (fill, _)) in set.iter().enumerate() {
                let Fill::Gradient(fill) = fill else { panic!("gradient") };
                assert_eq!(fill.stops.iter().map(|s| s.pos).collect::<Vec<_>>(), [0.0, 50.0, 100.0]);
                match VARIATION_GRID[index] {
                    Direction::Linear(angle) => assert_eq!((fill.kind, fill.tile), (linear(angle, true), None)),
                    Direction::Radial(focus) => assert_eq!((fill.kind, fill.tile), (circle(focus), corner_tile(focus))),
                }
            }
        }
        let Fill::Gradient(corner_fill) = &light[3].0 else { panic!("corner") };
        assert_eq!(corner_fill.tile, Some([0.0, 0.0, -100.0, -100.0]));
        assert_eq!(corner_fill.kind, circle([100.0, 100.0, 0.0, 0.0]));
        let Fill::Gradient(soft) = &light[0].0 else { panic!("light") };
        assert_eq!(soft.kind, linear(45.0, true));
        assert_eq!(soft.stops.iter().map(|stop| stop.ink.color).collect::<Vec<_>>(), [Rgb(79, 158, 195), Rgb(137, 189, 213), Rgb(192, 221, 234)]);
        let Fill::Gradient(start) = default_gradient(accent) else { panic!("default") };
        assert_eq!(start.stops.iter().map(|stop| stop.pos).collect::<Vec<_>>(), [0.0, 74.0, 83.0, 100.0]);
        assert_eq!(start.stops[1].ink.color, start.stops[2].ink.color);
        assert!(start.stops.iter().all(|stop| stop.ink.color.0 > accent.0 && stop.ink.color.1 > accent.1));
        let Fill::Gradient(shade) = &dark[1].0 else { panic!("dark") };
        assert_eq!(shade.stops[2].ink.color, accent.modified("satMod", 1.15));
    }

    #[test]
    fn stop_edits_interpolate_and_respect_capacity_and_ties() {
        let mut ramp = vec![sample(0.0, 0, 0.0), sample(100.0, 200, 50.0)];
        assert_eq!(stops::add(&mut ramp, 25.0), Some(1));
        assert_eq!(ramp[1], sample(25.0, 50, 12.5));
        assert_eq!(stops::add(&mut ramp, f32::NAN), Some(2));
        assert_eq!(stops::move_to(&mut ramp, 1, 300.0), 3);
        assert_eq!(ramp.iter().map(|stop| stop.pos).collect::<Vec<_>>(), [0.0, 50.0, 100.0, 100.0]);
        assert_eq!(stops::move_to(&mut ramp, 3, -1.0), 1);
        assert_eq!(stops::at(&ramp, 0.0), (ramp[0].ink.color, ramp[0].ink.transparency));
        assert!(!stops::remove(&mut ramp, 9));
        for _ in 0..2 {
            assert!(stops::remove(&mut ramp, 0));
        }
        assert!(!stops::remove(&mut ramp, 0));
        for _ in 2..MAX_STOPS {
            assert!(stops::add(&mut ramp, 10.0).is_some());
        }
        assert_eq!(stops::add(&mut ramp, 10.0), None);
        assert_eq!(stops::at(&ramp, 200.0).0, ramp.last().unwrap().ink.color);
        assert_eq!(stops::at(&[], 5.0), (Rgb::BLACK, 0.0));
    }

    #[test]
    fn command_limits_how_many_gradient_stops_it_parses() {
        let mut input = vec![json!({"pos":0,"color":"565656"}); MAX_PARAM_STOPS];
        input.push(json!({"color":"not a valid sample"}));
        let result = parse(&json!({"gradient":{"stops":input}}));
        assert!(matches!(result, Ok(Change::Replace(Some(Fill::Gradient(gradient)))) if (2..=MAX_STOPS).contains(&gradient.stops.len())));
    }
}
