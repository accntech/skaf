//! Paragraph commands that change alignment, indents, and spacing.

use serde_json::{Value, json};
use document::{
    Document, Path, StoryRef,
    props::{Align, LineSpacing, ParaProps},
    resolve::ResolvedPara,
    styles::PartSet,
};

use crate::{
    CmdError, CmdResult, Session,
    cmd::{sel_result, selected_paths},
    p,
};

fn table_format(doc: &Document, story: StoryRef, path: &Path) -> Option<ParaProps> {
    let (address, row, cell) = path.cell()?;
    let table = doc.table(story, &address)?;
    let style = doc.styles.table_style(table.props.style.as_deref()?)?;
    let current = table.rows.get(row)?.cells.get(cell)?;
    let mut para = style.text.paragraph;
    let regions = PartSet::of_cell(
        &table.props.look,
        (style.parts.band_size.unwrap_or(0), style.parts.col_band_size.unwrap_or(0)),
        (row, table.rows.len()),
        (table.grid_col(row, cell), current.span(), table.cols()),
    )
    .with_declared(table.rows[row].props.table_regions, current.props.table_regions);
    for part in regions.iter() {
        if let Some(paragraph) = style.parts.region_paragraphs.get(&part) {
            para.overlay(paragraph);
        }
        if let Some(alignment) = style.parts.regions.get(&part).and_then(|region| region.align) {
            para.align = Some(alignment);
        }
    }
    Some(para)
}

pub(super) fn resolved(doc: &Document, story: StoryRef, path: &Path, formatting: &ParaProps) -> ResolvedPara {
    doc.styles.resolve_para_in(formatting, table_format(doc, story, path).as_ref())
}

pub fn cur(session: &Session) -> ResolvedPara {
    let focus = &session.sel.drag.end;
    let (start, end) = session.sel.ordered();
    // A selection ending at offset zero of a new paragraph covers the prior paragraph.
    let selected_end = if start != end && focus == &end && end.off == 0 { session.doc.para_paths_in(&start, &end).pop() } else { None };
    let path = selected_end.as_ref().unwrap_or(&focus.path);
    let default = ParaProps::default();
    let props = session.doc.para(focus.story, path).map_or(&default, |para| &para.props);
    resolved(&session.doc, focus.story, path, props)
}

fn cancel_spacing(props: &mut ParaProps, current: &ResolvedPara, sides: [bool; 2]) {
    for ((field, lines), reset) in
        [(&mut props.space_before_lines, current.space_lines[0]), (&mut props.space_after_lines, current.space_lines[1])].into_iter().zip(sides)
    {
        if reset && lines != 0. {
            *field = Some(0.);
        }
    }
}

pub(super) fn cancel_line_spacing(session: &mut Session, before: bool, after: bool) -> CmdResult {
    let story = session.sel.drag.end.story;
    if before || after {
        for path in selected_paths(session) {
            let Some(para) = session.doc.para(story, &path) else { continue };
            let current = resolved(&session.doc, story, &path, &para.props);
            let [leading, trailing] = current.space_lines;
            if (before && leading != 0.) || (after && trailing != 0.) {
                let para = session.doc.para_mut(story, &path)?;
                cancel_spacing(&mut para.props, &current, [before, after]);
                para.touch();
            }
        }
    }
    sel_result(session)
}

pub fn fmt(session: &mut Session, apply: &dyn Fn(&mut ParaProps)) -> CmdResult {
    let targets = selected_paths(session);
    fmt_paths(session, targets, apply)
}

pub(super) fn fmt_paths(session: &mut Session, targets: Vec<Path>, apply: &dyn Fn(&mut ParaProps)) -> CmdResult {
    let story = session.sel.drag.end.story;
    targets.into_iter().try_for_each(|path| {
        session.doc.para_mut(story, &path).map(|paragraph| {
            apply(&mut paragraph.props);
            paragraph.touch();
        })
    })?;
    sel_result(session)
}

pub(super) fn align(session: &mut Session, visual: Align) -> CmdResult {
    let focus = cur(session);
    let requested = visual.visual(focus.bidi);
    let use_start = requested == focus.align && requested != Align::Left;
    if use_start { fmt(session, &|props| props.align = Some(Align::Left)) } else { set_align(session, visual) }
}

pub(super) fn set_align(session: &mut Session, visual: Align) -> CmdResult {
    let story = session.sel.drag.end.story;
    let inherited = cur(session).bidi;
    for path in selected_paths(session) {
        let rtl = session.doc.para(story, &path).map_or(inherited, |para| resolved(&session.doc, story, &path, &para.props).bidi);
        let para = session.doc.para_mut(story, &path)?;
        para.props.align = Some(visual.visual(rtl));
        para.touch();
    }
    sel_result(session)
}

pub(super) fn direction(session: &mut Session, request: &Value, rtl: bool) -> CmdResult {
    let direction = p::bool(request, "value").unwrap_or(true) == rtl;
    fmt(session, &|props| props.bidi = Some(direction))
}

pub(super) fn tog(session: &mut Session, request: &Value, field: fn(&ParaProps) -> Option<bool>, set: fn(&mut ParaProps, bool)) -> CmdResult {
    let value =
        p::bool(request, "value").unwrap_or_else(|| !session.doc.para_at(&session.sel.drag.end).and_then(|para| field(&para.props)).unwrap_or(false));
    fmt(session, &|props| set(props, value))
}

pub(super) fn asian_typography(session: &mut Session, request: &Value) -> CmdResult {
    let flags = ["kinsoku", "wordWrap", "overflowPunct", "topLinePunct", "autoSpaceDE", "autoSpaceDN"].map(|name| p::bool(request, name));
    let mut response = if flags.iter().any(Option::is_some) {
        fmt(session, &|props| {
            let options = [
                &mut props.kinsoku,
                &mut props.word_wrap,
                &mut props.overflow_punct,
                &mut props.top_line_punct,
                &mut props.auto_space_de,
                &mut props.auto_space_dn,
            ];
            for (slot, value) in options.into_iter().zip(flags) {
                if value.is_some() {
                    *slot = value;
                }
            }
        })?
    } else {
        sel_result(session)?
    };
    let current = cur(session);
    if let Some(map) = response.as_object_mut() {
        map.insert(
            "asianTypography".into(),
            json!({
                "kinsoku": current.kinsoku,
                "wordWrap": current.word_wrap,
                "overflowPunct": current.overflow_punct,
                "topLinePunct": current.top_line_punct,
                "autoSpaceDE": current.auto_space_de,
                "autoSpaceDN": current.auto_space_dn,
            }),
        );
    }
    Ok(response)
}

fn points_override(points: Option<f32>, equivalent: Option<f32>) -> bool {
    points.is_some() && equivalent.is_none()
}

pub(super) fn set_props(session: &mut Session, request: &Value) -> CmdResult {
    let patch: ParaProps = p::props(request, "props")?.ok_or_else(|| CmdError::Params("Supply the properties in `props`.".into()))?;
    let on_page = request.get("onPage").unwrap_or(&Value::Null);
    let align = match p::str(on_page, "align") {
        Some("left") => Some(Align::Left),
        Some("center") => Some(Align::Center),
        Some("right") => Some(Align::Right),
        Some("both" | "justify") => Some(Align::Justify),
        Some("distribute") => Some(Align::Distribute),
        Some(other) => return Err(CmdError::Params(format!("unknown alignment `{other}`"))),
        None => None,
    };
    let physical = ["left", "right"].map(|key| p::f32(on_page, key).map(|value| value.clamp(-1584., 1584.)));
    let spacing = [points_override(patch.space_before, patch.space_before_lines), points_override(patch.space_after, patch.space_after_lines)];
    let story = session.sel.drag.end.story;
    for path in selected_paths(session) {
        let Some(para) = session.doc.para(story, &path) else { continue };
        let previous_lock = para.props.frame.as_ref().and_then(|frame| frame.anchor_lock);
        let mut updated = para.props.clone().overlaid(&patch);
        if let Some(frame) = updated.frame.as_mut() {
            frame.anchor_lock = frame.anchor_lock.or(previous_lock);
        }
        let values = resolved(&session.doc, story, &path, &updated);
        let [leading, trailing] = if values.bidi { [physical[1], physical[0]] } else { physical };
        if let Some(align) = align {
            updated.align = Some(align.visual(values.bidi));
        }
        updated.indent_left = leading.or(updated.indent_left);
        updated.indent_right = trailing.or(updated.indent_right);
        let overrides = [
            points_override(leading.or(patch.indent_left), patch.indent_left_chars),
            points_override(trailing.or(patch.indent_right), patch.indent_right_chars),
            points_override(patch.indent_first, patch.indent_first_chars),
        ];
        let [a, b, c] = std::array::from_fn(|i| overrides[i] && values.indent_chars[i] != 0.);
        updated.cancel_char_indents(a, b, c);
        cancel_spacing(&mut updated, &values, spacing);
        let para = session.doc.para_mut(story, &path)?;
        para.props = updated;
        para.touch();
    }
    sel_result(session)
}

pub(in crate::cmd) fn drop_direct_indents(props: &mut ParaProps) {
    (props.indent_left, props.indent_first, props.indent_left_chars, props.indent_first_chars) = (None, None, None, None);
}

fn move_indent(session: &mut Session, increase: bool) -> CmdResult {
    let story = session.sel.ordered().0.story;
    let size = session.doc.settings.default_tab.max(1.);
    for path in selected_paths(session) {
        let Some(para) = session.doc.para(story, &path) else { continue };
        let list = para.props.numbering.filter(|numbering| numbering.num() != 0);
        let points = if list.is_none() { resolved(&session.doc, story, &path, &para.props).indent_left } else { 0. };
        let para = session.doc.para_mut(story, &path)?;
        if let Some(mut item) = list {
            let old_level = item.level();
            item.set_level(if increase { old_level.saturating_add(1).min(8) } else { old_level.saturating_sub(1) });
            para.props.numbering = Some(item);
            if item.level() != old_level {
                drop_direct_indents(&mut para.props);
            }
        } else {
            let tabs = points / size;
            let next = if increase { tabs.floor() + 1. } else { (tabs.ceil() - 1.).max(0.) };
            para.props.indent_left = Some(next * size);
            para.props.cancel_char_indents(true, false, false);
        }
        para.touch();
    }
    sel_result(session)
}

pub fn indent(session: &mut Session, _: &Value) -> CmdResult {
    move_indent(session, true)
}

pub fn outdent(session: &mut Session, _: &Value) -> CmdResult {
    move_indent(session, false)
}

pub(super) fn line_spacing(session: &mut Session, request: &Value) -> CmdResult {
    let spacing = match (p::f32(request, "atLeast"), p::f32(request, "exactly")) {
        (Some(minimum), _) => LineSpacing::minimum(minimum.clamp(0., 1584.)),
        (None, Some(exact)) => LineSpacing::fixed(exact.clamp(0.7, 1584.)),
        (None, None) => LineSpacing::Multiple(p::req_f32(request, "value")?.clamp(0.06, 132.)),
    };
    set_line_spacing(session, spacing)
}

pub(super) fn set_line_spacing(session: &mut Session, spacing: LineSpacing) -> CmdResult {
    let story = session.story();
    for path in selected_paths(session) {
        // Avoid copying a paragraph whose explicit setting already matches.
        if session.doc.para(story, &path).is_some_and(|paragraph| paragraph.props.line_spacing == Some(spacing)) {
            continue;
        }
        let paragraph = session.doc.para_mut(story, &path)?;
        paragraph.props.line_spacing = Some(spacing);
        paragraph.touch();
    }
    sel_result(session)
}
