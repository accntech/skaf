//! Commands for applying and maintaining document styles.

use std::sync::Arc;

use document::{CharProps, Paragraph, Path, Pos, Style, StyleKind, StyleSheet, props::ParaProps};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Map, Value, json};

use crate::{
    CmdError, CmdResult, Session,
    cmd::{fmt_revisions::recompute_inherited_numbering, format, objects, protect, sel_result, selected_paths, table_style},
    p,
};

use super::{format::fmt, lists::touch_all};

mod checked_value;

fn missing(name: &str) -> CmdError {
    CmdError::Params(format!("The style named `{name}` was not found."))
}

pub(super) fn style_id(session: &Session, name: &str) -> Result<String, CmdError> {
    let found = session.doc.styles.find(name).ok_or_else(|| missing(name))?;
    Ok(found.id.clone())
}

pub(super) fn apply_styles(session: &mut Session, request: &Value) -> CmdResult {
    if let Some(value) = request.get("style") {
        let name = value.as_str().ok_or_else(|| CmdError::Params("Pass a style name or ID as a string in `style`.".into()))?;
        if name.trim().is_empty() {
            return Err(CmdError::Params("Specify a nonempty `style`.".into()));
        }
        return session.run("para.style", &json!({"style": name}));
    }
    session.view.styles_pane = true;
    Ok(json!({"pane": true}))
}

pub(super) fn select_style(session: &mut Session, request: &Value) -> CmdResult {
    let id = style_id(session, p::req_str(request, "style")?)?;
    let style = session.doc.styles.get(&id).ok_or_else(|| missing(&id))?;
    let story = session.story();
    let mut segments = Vec::<(Pos, Pos)>::new();
    session.doc.visit_paragraphs(story, |route, paragraph| {
        let mut add = |start, end| {
            if let Some((_, previous_end)) = segments.last_mut()
                && previous_end.path.0 == route
                && previous_end.off == start
            {
                previous_end.off = end;
            } else {
                let path = Path(route.to_vec());
                segments.push((Pos::new(story, path.clone(), start), Pos::new(story, path, end)));
            }
        };
        match style.kind {
            StyleKind::Paragraph if !paragraph.is_empty() && paragraph.props.style.as_deref().unwrap_or("Normal") == id => {
                add(0, paragraph.len());
            }
            StyleKind::Character => {
                for (range, props) in paragraph.run_ranges() {
                    if props.style.as_deref() == Some(&id) {
                        add(range.start, range.end);
                    }
                }
            }
            _ => {}
        }
    });
    if let Some((start, end)) = segments.first() {
        let sel = crate::Selection::new(start.clone(), end.clone());
        session.set_selection(sel.clone());
        session.clear_pending_formatting();
        session.also_selected.clear();
        session.column_selection = crate::session::ColumnSelectionState::Selected(crate::ColumnBlock { sel, axes: None, segments, cells: None });
    }
    sel_result(session)
}

pub(super) fn apply_style(session: &mut Session, request: &Value) -> CmdResult {
    let name = p::req_str(request, "style")?;
    apply_named(session, name, StyleApplication::AllowLinked)
}

enum StyleApplication {
    AllowLinked,
    Paragraph,
}

pub(super) fn apply_paragraph_style(session: &mut Session, name: &str) -> CmdResult {
    apply_named(session, name, StyleApplication::Paragraph)
}

fn apply_named(session: &mut Session, name: &str, mode: StyleApplication) -> CmdResult {
    let style = session.doc.styles.find(name).ok_or_else(|| missing(name))?;
    let id = style.id.clone();
    if style.kind == StyleKind::Character {
        return format::apply(session, &|current| current.style = Some(id.clone()));
    }

    if matches!(mode, StyleApplication::AllowLinked)
        && style.kind == StyleKind::Paragraph
        && partial_text(session)
        && let Some(link) = style.linked.as_deref().and_then(|id| session.doc.styles.get(id))
        && link.kind == StyleKind::Character
    {
        let char_id = link.id.clone();
        protect::check_before(session, "format.charStyle", &json!({"style": char_id}))?;
        return format::apply(session, &|current| current.style = Some(char_id.clone()));
    }

    let sample = ParaProps { style: Some(id.clone()), ..Default::default() };
    let supplies_numbering = session.doc.styles.resolve_para(&sample).numbering.is_some();
    let clears_numbering = id.starts_with("Heading") || matches!(id.as_str(), "Title" | "Normal");
    fmt(session, &|current| {
        current.style = Some(id.clone());
        if supplies_numbering || (clears_numbering && current.numbering.is_some_and(|value| value.num() != 0)) {
            current.numbering = None;
        }
    })?;
    remove_overrides(session)?;
    session.clear_pending_formatting();
    sel_result(session)
}

fn partial_text(session: &Session) -> bool {
    let (start, end) = session.sel.ordered();
    if start.story != end.story || start.path != end.path || start.off >= end.off {
        return false;
    }
    let only_text = session.column_segments().is_none() && session.cell_range().is_none() && objects::object_selection(session).is_none();
    only_text && session.doc.para_at(&start).is_some_and(|para| end.off <= para.len() && (start.off != 0 || end.off != para.len()))
}

#[derive(Clone, Copy)]
struct Reset {
    present: fn(&CharProps) -> bool,
    clear: fn(&mut CharProps),
}

macro_rules! direct_properties {
    ($($field:ident),+ $(,)?) => {
        &[
            $(Reset { present: |props| props.$field.is_some(), clear: |props| props.$field = None }),+,
            Reset {
                present: |props| props.font_ea.is_some() || props.font_ea_theme.is_some(),
                clear: |props| (props.font_ea, props.font_ea_theme) = (None, None),
            },
        ]
    };
}

const RESETTABLE: &[Reset] = direct_properties!(
    font,
    font_cs,
    size,
    size_cs,
    color,
    bold,
    bold_cs,
    italic,
    italic_cs,
    underline,
    strike,
    double_strike,
    caps,
    small_caps,
    spacing,
    position,
    kern,
    hidden,
    emboss,
    engrave,
    outline,
    shadow,
    emphasis,
);

fn clear_character_formatting(paragraph: &mut Paragraph, start: usize, stop: usize, mark: bool, fields: u32) -> Result<(), CmdError> {
    if fields == 0 {
        return Ok(());
    }
    let clean = |props: &mut CharProps| {
        let mut selected = fields;
        while selected != 0 {
            let index = selected.trailing_zeros() as usize;
            (RESETTABLE[index].clear)(props);
            selected &= selected - 1;
        }
    };
    paragraph.format(start, stop, &clean)?;
    if mark {
        clean(&mut paragraph.mark);
    }
    paragraph.touch();
    Ok(())
}

fn majority_formatting(paragraph: &Paragraph, start: usize) -> u32 {
    let mut counts = [0usize; RESETTABLE.len()];
    let mut length = 1usize;
    for (index, kind) in RESETTABLE.iter().enumerate() {
        counts[index] = usize::from((kind.present)(&paragraph.mark));
    }
    for (range, props) in paragraph.run_ranges() {
        if range.end <= start {
            continue;
        }
        let chars = paragraph.text.get(range.start.max(start)..range.end).map_or(0, |text| text.chars().count());
        length += chars;
        for (index, kind) in RESETTABLE.iter().enumerate() {
            if (kind.present)(props) {
                counts[index] += chars;
            }
        }
    }
    counts.iter().enumerate().fold(0, |mask, (index, &count)| mask | (u32::from(count >= length.div_ceil(2)) << index))
}

fn remove_overrides(session: &mut Session) -> Result<(), CmdError> {
    let story = session.sel.drag.end.story;
    let (start, end) = session.sel.ordered();
    let paths = selected_paths(session);
    let Some(first) = paths.first() else { return Ok(()) };
    let paragraph = session.doc.para(story, first).ok_or_else(|| CmdError::Failed("The selected paragraph has been removed.".into()))?;
    if start != end && start.path == end.path && paths.len() == 1 {
        let off = paragraph.clamp(start.off);
        let end = paragraph.clamp(end.off);
        if off != 0 || end != paragraph.len() {
            let paragraph = session.doc.para_mut(story, first)?;
            return clear_character_formatting(paragraph, off, end, false, (1 << RESETTABLE.len()) - 1);
        }
    }
    let offset = if start != end && &start.path == first { paragraph.clamp(start.off) } else { 0 };
    let dominant = majority_formatting(paragraph, offset);
    if dominant != 0 {
        for path in paths {
            let paragraph = session.doc.para_mut(story, &path)?;
            clear_character_formatting(paragraph, 0, paragraph.len(), true, dominant)?;
        }
    }
    Ok(())
}

pub(super) fn create_style(session: &mut Session, request: &Value) -> CmdResult {
    let name = p::req_str(request, "name")?.trim();
    if name.is_empty() {
        return Err(CmdError::Params("Provide a nonempty name.".into()));
    }
    if session.doc.styles.find(name).is_some() {
        return Err(duplicate(name));
    }
    let patch = request.get("chr").map(|value| checked_value::read::<CharProps>(value, "chr")).transpose()?;
    let id = session.doc.styles.new_id(name);
    let inheritance =
        p::str(request, "basedOn").and_then(|base| session.doc.styles.find(base)).map_or_else(|| "Normal".into(), |base| base.id.clone());
    let mut definition = Style {
        name: name.to_owned(),
        id: id.clone(),
        kind: StyleKind::Paragraph,
        based_on: Some(inheritance),
        next: Some(id.clone()),
        quick: true,
        priority: Some(50),
        ..Default::default()
    };
    if p::bool(request, "fromSelection").unwrap_or(true)
        && let Some(source) = session.doc.para_at(session.sel.ordered_refs().0)
    {
        definition.para = ParaProps { style: None, numbering: None, ..source.props.formatting() };
        let run = session.typing_props().without_symbol();
        overlay_character_style(&session.doc.styles, run.style.as_deref(), &mut definition.chr);
        definition.chr.overlay(&CharProps { style: None, ..run.formatting() });
    }
    if let Some(mut patch) = patch {
        let base = definition.based_on.as_deref().unwrap_or("Normal");
        preserve_script_distinctions(&session.doc.styles, base, &mut patch);
        definition.chr.overlay(&patch);
    }
    Arc::make_mut(&mut session.doc.styles).upsert(definition);
    apply_named(session, &id, StyleApplication::AllowLinked)?;
    Ok(json!({"id": id}))
}

fn duplicate(name: &str) -> CmdError {
    CmdError::Failed(format!("Choose a different style name. The name `{name}` already exists."))
}

fn preserve_script_distinctions(sheet: &StyleSheet, id: &str, patch: &mut CharProps) {
    let defaults = &sheet.default_chr;
    let mut bold = (defaults.bold, defaults.bold_cs);
    let mut italic = (defaults.italic, defaults.italic_cs);
    for ancestor in sheet.chain(id) {
        bold = (ancestor.chr.bold.or(bold.0), ancestor.chr.bold_cs.or(bold.1));
        italic = (ancestor.chr.italic.or(italic.0), ancestor.chr.italic_cs.or(italic.1));
    }
    if bold.1.is_none() || bold.0 == bold.1 {
        patch.bold_cs = patch.bold_cs.or(patch.bold);
    }
    if italic.1.is_none() || italic.0 == italic.1 {
        patch.italic_cs = patch.italic_cs.or(patch.italic);
    }
}

pub(super) fn modify_style(session: &mut Session, request: &Value) -> CmdResult {
    let id = style_id(session, p::req_str(request, "style")?)?;
    let chars = request.get("chr").map(|value| checked_value::read::<CharProps>(value, "chr")).transpose()?;
    let paragraph = request.get("para").map(|value| checked_value::read::<ParaProps>(value, "para")).transpose()?;
    let name = p::str(request, "name").map(str::trim).filter(|name| !name.is_empty());
    if let Some(name) = name {
        if session.doc.styles.name_taken(&id, name) {
            return Err(duplicate(name));
        }
        if session.doc.styles.get(&id).is_some_and(|style| style.kind == StyleKind::Table) {
            table_style::check_normal_table_name(session, name, Some(&id))?;
        }
    }
    let chars = chars.map(|mut patch| {
        preserve_script_distinctions(&session.doc.styles, &id, &mut patch);
        patch
    });
    let paragraph = paragraph.map(|mut patch| {
        let current = session.doc.styles.para_style_props(&id).0;
        for (lines, points, was) in [
            (&mut patch.space_before_lines, patch.space_before, current.space_before_lines),
            (&mut patch.space_after_lines, patch.space_after, current.space_after_lines),
        ] {
            if lines.is_none() && points.is_some() && was.is_some_and(|units| units != 0.) {
                *lines = Some(0.);
            }
        }
        patch.cancel_char_indents(
            patch.indent_left.is_some() && patch.indent_left_chars.is_none(),
            patch.indent_right.is_some() && patch.indent_right_chars.is_none(),
            patch.indent_first.is_some() && patch.indent_first_chars.is_none(),
        );
        patch
    });
    let sheet = Arc::make_mut(&mut session.doc.styles);
    let style = sheet.get_mut(&id).ok_or_else(|| CmdError::Params("The requested style was not found.".into()))?;
    if let Some(changes) = chars {
        style.chr.overlay(&changes);
    }
    let update_list_chain = paragraph.as_ref().is_some_and(|props| props.numbering.is_some());
    if let Some(changes) = paragraph {
        style.para.overlay(&changes);
        if update_list_chain {
            style.numbering_from_base = false;
        }
    }
    if let Some(next) = p::str(request, "next") {
        style.next = Some(next.to_owned());
    }
    if let Some(name) = name {
        style.name = name.to_owned();
    }
    if update_list_chain {
        recompute_inherited_numbering(sheet);
    }
    touch_all(session);
    sel_result(session)
}

#[derive(Clone, Copy)]
enum FormatDomain {
    Run,
    Paragraph,
}

impl FormatDomain {
    fn preserves(self, key: &str) -> bool {
        match key {
            "style" | "fmtChange" => true,
            "link" | "ins" | "del" => matches!(self, Self::Run),
            "outlineLevel" | "numbering" | "numChange" => matches!(self, Self::Paragraph),
            _ => false,
        }
    }
}

fn fields(props: &impl Serialize) -> Map<String, Value> {
    serde_json::to_value(props)
        .ok()
        .and_then(|value| match value {
            Value::Object(fields) => Some(fields),
            _ => None,
        })
        .unwrap_or_default()
}

fn adjust_to_match<T: Serialize + DeserializeOwned>(
    local: &T,
    resolved: &T,
    target: &Map<String, Value>,
    domain: FormatDomain,
) -> Result<T, CmdError> {
    let mut store = fields(local);
    let current = fields(resolved);
    for name in current.keys().filter(|key| !domain.preserves(key)) {
        if !target.contains_key(name) {
            store.remove(name);
        }
    }
    for (name, value) in target {
        if !domain.preserves(name) && current.get(name) != Some(value) {
            store.insert(name.clone(), value.clone());
        }
    }
    serde_json::from_value(Value::Object(store)).map_err(|error| CmdError::Failed(error.to_string()))
}

fn discard_redundant<T: Serialize + DeserializeOwned + Clone>(local: &T, inherited: &Map<String, Value>, domain: FormatDomain) -> T {
    let mut own = fields(local);
    own.retain(|name, value| domain.preserves(name) || inherited.get(name) != Some(value));
    serde_json::from_value(Value::Object(own)).unwrap_or_else(|_| local.clone())
}

fn overlay_character_style(sheet: &StyleSheet, id: Option<&str>, destination: &mut CharProps) {
    if let Some(id) = id {
        for style in sheet.chain(id) {
            if matches!(style.kind, StyleKind::Character | StyleKind::Paragraph) {
                destination.overlay(&style.chr);
            }
        }
    }
}

pub(super) fn update_to_match(session: &mut Session, request: &Value) -> CmdResult {
    let (start, stop) = session.sel.ordered();
    let Some(source) = session.doc.para_at(&start) else { return sel_result(session) };
    let current_name = source.props.style.as_deref().unwrap_or("Normal");
    let id = match p::str(request, "style") {
        Some(requested) => style_id(session, requested)?,
        None => current_name.to_owned(),
    };
    let sheet = &session.doc.styles;
    let definition = sheet.get(&id).ok_or_else(|| missing(&id))?;
    let kind = definition.kind;
    if !matches!(kind, StyleKind::Paragraph | StyleKind::Character) {
        return Err(CmdError::Failed(format!("The selection cannot update the `{}` style.", definition.name)));
    }
    let run = if session.sel.is_collapsed() { source.props_at(start.off) } else { source.props_of_char(start.off) };
    let run = run.clone().without_symbol();
    let (mut wanted_para, mut wanted_chr) = sheet.para_style_props(current_name);
    overlay_character_style(sheet, run.style.as_deref(), &mut wanted_chr);
    wanted_chr.overlay(&CharProps { style: None, ..run.formatting() });
    wanted_para.overlay(&ParaProps { style: None, numbering: None, ..source.props.formatting() });

    let (actual_para, actual_chr) = if kind == StyleKind::Character {
        let (para, mut chr) = sheet.para_style_props(current_name);
        overlay_character_style(sheet, Some(&id), &mut chr);
        (para, chr)
    } else {
        sheet.para_style_props(&id)
    };
    let preferred_para = fields(&wanted_para);
    let preferred_chr = fields(&wanted_chr);
    let next_chr = adjust_to_match(&definition.chr, &actual_chr, &preferred_chr, FormatDomain::Run)?;
    let next_para = if kind == StyleKind::Paragraph {
        adjust_to_match(&definition.para, &actual_para, &preferred_para, FormatDomain::Paragraph)?
    } else {
        definition.para.clone()
    };
    if let Some(style) = Arc::make_mut(&mut session.doc.styles).get_mut(&id) {
        (style.chr, style.para) = (next_chr, next_para);
    }
    if kind == StyleKind::Paragraph {
        for path in session.doc.paths_between(&start, &stop) {
            let para = session.doc.para_mut(start.story, &path)?;
            para.props.style = Some(id.clone());
            para.props = discard_redundant(&para.props, &preferred_para, FormatDomain::Paragraph);
            let omit = |props: &mut CharProps| *props = discard_redundant(props, &preferred_chr, FormatDomain::Run);
            para.format(0, para.len(), &omit)?;
            omit(&mut para.mark);
        }
    }
    session.clear_pending_formatting();
    touch_all(session);
    sel_result(session)
}

pub(super) fn delete_style(session: &mut Session, request: &Value) -> CmdResult {
    let id = style_id(session, p::req_str(request, "style")?)?;
    let definition = session.doc.styles.get(&id).ok_or_else(|| missing(&id))?;
    if definition.kind == StyleKind::Table {
        let mut result = table_style::delete(session, &id)?;
        if let Some(result) = result.as_object_mut() {
            let count = result.get("tables").cloned().unwrap_or(json!(0));
            result.extend([("deleted".into(), json!([id])), ("restyled".into(), count)]);
        }
        return Ok(result);
    }
    if definition.builtin {
        return Err(CmdError::Failed(format!("The built-in style `{}` cannot be deleted.", definition.name)));
    }
    let partner = definition
        .linked
        .as_deref()
        .and_then(|name| session.doc.styles.get(name))
        .filter(|style| !style.builtin && style.linked.as_deref() == Some(id.as_str()));
    let removed: Vec<_> = std::iter::once(definition).chain(partner).map(|style| (style.id.clone(), style.kind, style.based_on.clone())).collect();
    let mut restyled = 0;
    for (name, kind, base) in &removed {
        Arc::make_mut(&mut session.doc.styles).remove(name);
        let replacement = base.as_deref().filter(|id| session.doc.styles.get(id).is_some_and(|style| style.kind == *kind));
        restyled += session.doc.restyle(name, replacement.map(str::to_owned));
    }
    touch_all(session);
    let ids: Vec<_> = removed.into_iter().map(|(id, _, _)| id).collect();
    Ok(json!({"deleted": ids, "restyled": restyled}))
}

pub(super) fn set_visibility(session: &mut Session, request: &Value) -> CmdResult {
    let id = style_id(session, p::req_str(request, "style")?)?;
    let gallery = p::bool(request, "gallery");
    let hidden = p::bool(request, "hidden");
    if gallery.is_none() && hidden.is_none() {
        return Err(CmdError::Params("Provide `gallery`, `hidden` or both.".into()));
    }
    let style = Arc::make_mut(&mut session.doc.styles).get_mut(&id).ok_or_else(|| missing(&id))?;
    style.quick = gallery.unwrap_or(style.quick);
    style.hidden = gallery != Some(true) && hidden.unwrap_or(style.hidden);
    let visible = style.quick && !style.hidden && style.kind != StyleKind::Table;
    let result = json!({"style": id, "inGallery": visible, "hidden": style.hidden});
    touch_all(session);
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_nested_style_fields_report_their_parameter_path() {
        for (patch, path) in [
            (json!({"lineSpacing": {"rule": "bogus"}}), "para.lineSpacing.rule"),
            (json!({"borders": {"top": {"width": "bad"}}}), "para.borders.top.width"),
            (json!({"tabs": [{"pos": "bad"}]}), "para.tabs[0].pos"),
        ] {
            let error = checked_value::read::<ParaProps>(&patch, "para").unwrap_err();
            assert!(matches!(error, CmdError::Params(message) if message.contains(&format!("`{path}`"))));
        }
    }
}
