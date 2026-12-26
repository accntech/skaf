//! Paragraph tab edits and border commands.
use super::format::fmt;
use super::{Border, BorderStyle, Borders, CmdError, CmdResult, Rgb, Session, TabAlign, TabLeader, TabStop, Value, p, sel_result};
use serde::Deserialize;
use skaf_docs_model::props::TAB_POS_EPS;

const STOP_LIMIT: usize = 64;
const MAX_POINTS: f32 = 1584.0;

fn array<'a, T: Deserialize<'a>>(request: &'a Value, name: &str) -> Result<Option<Vec<T>>, CmdError> {
    let Some(value) = request.get(name).filter(|v| !v.is_null()) else { return Ok(None) };
    if value.as_array().is_some_and(|items| items.len() > STOP_LIMIT) {
        return Err(CmdError::Params(format!("at most {STOP_LIMIT} tab stops")));
    }
    Vec::<T>::deserialize(value).map(Some).map_err(|error| CmdError::Params(format!("`{name}`: {error}")))
}

struct TabEdit {
    replace: Option<Vec<TabStop>>,
    add: Vec<TabStop>,
    remove: Vec<f32>,
    reset: bool,
}

impl TabEdit {
    fn parse(request: &Value) -> Result<Self, CmdError> {
        let edit = Self {
            replace: array(request, "tabs")?,
            add: array(request, "set")?.unwrap_or_default(),
            remove: array(request, "clear")?.unwrap_or_default(),
            reset: p::bool(request, "clearAll") == Some(true),
        };
        if edit.replace.iter().flatten().chain(&edit.add).any(|s| !(-MAX_POINTS..=MAX_POINTS).contains(&s.pos)) {
            return Err(CmdError::Params("Give tab positions from -1584 to 1584 points.".into()));
        }
        if edit.remove.iter().any(|pos| !pos.is_finite()) {
            return Err(CmdError::Params("expected finite tab positions to clear".into()));
        }
        Ok(edit)
    }

    fn apply(&self, direct: Option<Vec<TabStop>>, inherited: &[TabStop]) -> Vec<TabStop> {
        let mut result = if self.reset { Vec::new() } else { self.replace.clone().or(direct).unwrap_or_default() };
        let mut update = |pos: f32, next: Option<TabStop>| {
            result.retain(|s| (s.pos - pos).abs() >= TAB_POS_EPS);
            result.extend(next);
        };
        // A style continues to contribute its stops until explicitly masked.
        let mask = |pos| TabStop { pos, appearance: From::from((TabAlign::Clear, TabLeader::None)) };
        if self.reset {
            for stop in inherited {
                update(stop.pos, Some(mask(stop.pos)));
            }
        }
        for &pos in &self.remove {
            let from_style = inherited.iter().any(|s| (s.pos - pos).abs() < TAB_POS_EPS);
            update(pos, from_style.then(|| mask(pos)));
        }
        for &stop in &self.add {
            update(stop.pos, Some(stop));
        }
        result.sort_by(|x, y| x.pos.total_cmp(&y.pos));
        result.truncate(STOP_LIMIT);
        result
    }
}

pub(super) fn tabs(session: &mut Session, request: &Value) -> CmdResult {
    let edit = TabEdit::parse(request)?;
    if let Some(interval) = p::f32(request, "default") {
        session.doc.settings.default_tab = interval.clamp(1., MAX_POINTS);
    }
    let clearing = edit.reset || !edit.remove.is_empty();
    if !clearing && edit.replace.is_none() && edit.add.is_empty() {
        return sel_result(session);
    }
    let styles = clearing.then(|| session.doc.styles.clone());
    fmt(session, &|props| {
        let direct = props.tabs.take();
        let inherited = styles.as_ref().map(|s| s.resolve_para(props).tabs);
        props.tabs = Some(edit.apply(direct, inherited.as_deref().unwrap_or_default()));
    })
}

fn stroke(spec: &Value, space: f32) -> Border {
    Border {
        style: p::str(spec, "style").map_or(BorderStyle::Single, BorderStyle::from_ooxml),
        color: p::str(spec, "color").and_then(Rgb::parse),
        metrics: From::from((p::f32(spec, "width").unwrap_or(0.5).clamp(0.25, 6.), space)),
    }
}

pub fn border_sides(spec: &Value, vertical: f32, horizontal: f32) -> Result<Borders, CmdError> {
    if !spec.is_object() {
        return Err(CmdError::Params("Supply an object for `sides`.".into()));
    }
    let edge = |name: &str, gap| spec.get(name).filter(|x| x.is_object()).map(|x| stroke(x, gap));
    let outer = [edge("top", vertical), edge("right", horizontal), edge("bottom", vertical), edge("left", horizontal)];
    Ok(Borders { outer, seams: [edge("between", vertical), None] })
}

fn adjust(mut edges: Borders, action: &str, pen: Border) -> Borders {
    match action {
        "all" => edges = Borders::all(pen),
        "none" => return Borders::default(),
        "outside" => edges = Borders { seams: edges.seams, ..Borders::box_(pen) },
        "inside" => edges.seams[0] = Some(pen),
        _ => {
            let target = match action {
                "top" => Some(&mut edges.outer[0]),
                "bottom" => Some(&mut edges.outer[2]),
                "right" => Some(&mut edges.outer[1]),
                "left" => Some(&mut edges.outer[3]),
                _ => None,
            };
            if let Some(slot) = target {
                *slot = (!slot.is_some_and(|b| b.is_visible())).then_some(pen);
            }
        }
    }
    if edges.any_visible() { edges } else { Borders::default() }
}

pub(super) fn borders(session: &mut Session, request: &Value) -> CmdResult {
    let action = p::str(request, "kind").unwrap_or("bottom");
    let pen = stroke(request, if matches!(action, "left" | "right") { 4. } else { 1. });
    let fixed = match request.get("sides") {
        Some(sides) => Some(border_sides(sides, 1., 4.)?),
        None if action == "horizontalLine" => Some(Borders {
            outer: [
                None,
                None,
                Some({
                    let (value_width, mut stroke) = (1.5, pen);
                    stroke.metrics.width = value_width;
                    stroke
                }),
                None,
            ],
            ..Default::default()
        }),
        None => {
            if let Some(selection) = session.cell_range().cloned() {
                return crate::cmd::table::cell_block_borders(session, &selection, action, pen);
            }
            None
        }
    };
    fmt(session, &|props| {
        // Explicit empty borders suppress any edges from the style.
        props.borders = Some(fixed.unwrap_or_else(|| adjust(props.borders.unwrap_or_default(), action, pen)));
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn too_many_entries_are_rejected_before_item_decoding() {
        for key in ["tabs", "set", "clear"] {
            let mut request = json!({});
            request[key] = json!(vec![Value::Null; 65]);
            assert!(matches!(TabEdit::parse(&request),Err(CmdError::Params(s)) if s.contains("64")));
        }
    }

    #[test]
    fn explicit_set_takes_precedence_over_inherited_clear() -> Result<(), CmdError> {
        let edit = TabEdit::parse(&json!({"clearAll":true,"set":[{"pos":15,"align":"bar"}]}))?;
        let styles = TabEdit::parse(&json!({"set":[{"pos":33},{"pos":15}]}))?;
        let result = edit.apply(Some(vec![]), &styles.add);
        assert_eq!(result.iter().map(|s| (s.pos, s.appearance.align)).collect::<Vec<_>>(), [(15., TabAlign::Bar), (33., TabAlign::Clear)]);
        Ok(())
    }
}
