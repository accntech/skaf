//! List commands and the paragraph ribbon's list and style state.
use super::format::fmt;
use super::{CmdError, CmdResult, LineSpacing, ListKind, NumRef, ParaProps, Session, Style, StyleKind, Value, json, p, sel_result};
use document::{
    Document, TextColor,
    numbering::{Level, NumberingIndex, levels_for},
    section::NumFormat,
};
use std::{collections::HashMap, sync::Arc};

const LIST_STYLE: &str = "ListParagraph";

struct Preset {
    levels: Vec<Level>,
    named: bool,
}

impl Preset {
    fn matches(&self, numbers: &NumberingIndex<'_>, list: NumRef) -> bool {
        let (num, level) = (list.num(), list.level());
        let Some(actual) = numbers.level(num, level).filter(|_| num != 0) else { return false };
        let Some(wanted) = self.levels.get(usize::from(level)) else { return false };
        if !self.named {
            return (actual.format == NumFormat::Bullet) == (wanted.format == NumFormat::Bullet);
        }
        if !same_marker(actual, wanted) {
            return false;
        }
        // A mixed bullet/number list uses the active level's marker. In a
        // uniform list the first level identifies presets with shared sublevels.
        match numbers.level(num, 0) {
            Some(first) if (first.format == NumFormat::Bullet) == (actual.format == NumFormat::Bullet) => {
                self.levels.first().is_some_and(|wanted_first| same_marker(first, wanted_first))
            }
            _ => true,
        }
    }
}

fn same_marker(a: &Level, b: &Level) -> bool {
    a.custom_format == b.custom_format && a.text == b.text && a.format == b.format
}

fn reset_list_indents(props: &mut ParaProps) {
    props.indent_left = None;
    props.indent_first = None;
    props.indent_left_chars = None;
    props.indent_first_chars = None;
}

fn remove_list(session: &mut Session) -> CmdResult {
    let list_style_has_numbers =
        session.doc.styles.resolve_para(&ParaProps { style: Some(LIST_STYLE.into()), ..ParaProps::default() }).numbering.is_some();
    fmt(session, &|props| {
        // Keep an explicit no-list override when the paragraph inherits numbering.
        props.numbering = Some(NumRef::new(0, 0));
        reset_list_indents(props);
        if !list_style_has_numbers && props.style.as_deref() == Some(LIST_STYLE) {
            props.style = None;
        }
    })
}

pub(super) fn list(session: &mut Session, args: &Value, default: ListKind) -> CmdResult {
    if p::bool(args, "off") == Some(true) {
        return remove_list(session);
    }
    let requested = p::str(args, "kind");
    let kind = requested.and_then(ListKind::parse).unwrap_or(default);
    let preset = Preset { levels: levels_for(kind), named: requested.is_some() };
    let first = session.sel.ordered().0;
    let doc = &session.doc;
    let numbers = NumberingIndex::new(&doc.numbering);
    let selected = crate::cmd::selected_paths(session);
    if !selected.is_empty()
        && selected.iter().all(|path| {
            doc.para(first.story, path).and_then(|p| doc.styles.resolve_para(&p.props).numbering).is_some_and(|n| preset.matches(&numbers, n))
        })
    {
        return remove_list(session);
    }

    let previous = doc
        .prev_para(first.story, &first.path)
        .and_then(|path| doc.para(first.story, &path))
        .and_then(|p| p.props.numbering)
        .filter(|n| preset.matches(&numbers, NumRef::new(n.num(), 0)))
        .map(|n| n.num());
    let num = match previous {
        Some(id) => id,
        None => Arc::make_mut(&mut session.doc.numbering).try_add_levels(None, preset.levels)?,
    };
    fmt(session, &|props| {
        let level = match props.numbering {
            Some(current) if current.num() != 0 => current.level(),
            _ => 0,
        };
        props.numbering = Some(NumRef::new(num, level));
        reset_list_indents(props);
        if matches!(props.style.as_deref(), None | Some("Normal")) {
            props.style = Some(LIST_STYLE.into());
        }
    })
}

pub(super) fn restart_numbering(session: &mut Session, _: &Value) -> CmdResult {
    change_numbering(session, true)
}

pub(super) fn continue_numbering(session: &mut Session, _: &Value) -> CmdResult {
    change_numbering(session, false)
}

fn change_numbering(session: &mut Session, restart: bool) -> CmdResult {
    let focus = &session.sel.drag.end;
    let Some(original) = super::selection_para(session).numbering.filter(|n| n.num() > 0) else {
        return Err(CmdError::Failed("Place the caret in a numbered list item.".into()));
    };
    let paths = session.doc.para_paths(focus.story);
    let doc = &session.doc;
    let target = if restart {
        Arc::make_mut(&mut session.doc.numbering).restart(original.num())
    } else {
        let current = doc.numbering.level(original.num(), original.level());
        paths
            .iter()
            .rev()
            .filter(|path| *path < &focus.path)
            .filter_map(|path| doc.para(focus.story, path).and_then(|para| doc.styles.resolve_para(&para.props).numbering))
            .find(|item| {
                item.level() == original.level() && current.zip(doc.numbering.level(item.num(), item.level())).is_some_and(|(a, b)| same_marker(a, b))
            })
            .map(NumRef::num)
    };
    let id = target.ok_or_else(|| CmdError::Failed("No matching list to continue.".into()))?;
    if id == original.num() {
        return sel_result(session);
    }
    let styles = Arc::clone(&session.doc.styles);
    for path in paths.into_iter().filter(|path| path >= &focus.path) {
        let para = session.doc.para_mut(focus.story, &path)?;
        if let Some(reference) = styles.resolve_para(&para.props).numbering.filter(|item| item.num() == original.num()) {
            para.props.numbering = Some(NumRef::new(id, reference.level()));
            para.touch();
        } else if !para.is_empty() {
            break;
        }
    }
    sel_result(session)
}

fn entry_type(style: &Style, by_id: &HashMap<&str, &Style>) -> Option<&'static str> {
    let partner = style.linked.as_deref().and_then(|id| by_id.get(id).copied());
    let reciprocal = |other: &Style| other.linked.as_deref() == Some(style.id.as_str());
    match style.kind {
        StyleKind::Numbering => None,
        StyleKind::Table => Some("table"),
        StyleKind::Paragraph => {
            let linked = style.linked.is_some() && partner.is_none_or(|other| other.kind == StyleKind::Character && reciprocal(other));
            Some(if linked { "linked" } else { "paragraph" })
        }
        StyleKind::Character if partner.is_some_and(|other| other.kind == StyleKind::Paragraph && reciprocal(other)) => None,
        StyleKind::Character => Some("character"),
    }
}

/// List the styles shown in Manage Styles. A reciprocal link appears as a
/// single entry for its paragraph style.
pub fn manage_list(session: &Session, alphabetical: bool) -> Value {
    let sheet = &session.doc.styles.styles;
    let mut by_id = HashMap::with_capacity(sheet.len());
    for style in sheet {
        by_id.entry(style.id.as_str()).or_insert(style);
    }
    let mut entries: Vec<_> = sheet.iter().filter_map(|style| entry_type(style, &by_id).map(|kind| (style, kind))).collect();
    entries.sort_by_cached_key(|(style, _)| (if alphabetical { 0 } else { style.priority.unwrap_or(99) }, style.name.to_lowercase()));
    Value::Array(
        entries
            .into_iter()
            .map(|(style, kind)| {
                let is_table = style.kind == StyleKind::Table;
                let parent = style.based_on.as_deref().and_then(|id| by_id.get(id)).map(|s| s.name.as_str());
                json!({
                    "id": style.id,
                    "name": style.name,
                    "type": kind,
                    "builtIn": style.builtin || (is_table && crate::cmd::table_style::is_builtin_table_style(style)),
                    "inGallery": style.quick && !style.hidden && !is_table,
                    "hidden": style.hidden,
                    "basedOn": parent,
                    "priority": style.priority,
                    "format": describe_explicit_format(style),
                })
            })
            .collect(),
    )
}

fn describe_explicit_format(style: &Style) -> Value {
    let chr = &style.chr;
    let para = &style.para;
    let fields = [
        ("font", chr.font.as_deref().map(|font| json!(font))),
        ("size", chr.size.map(|size| json!(size))),
        ("bold", chr.bold.map(Value::Bool)),
        ("italic", chr.italic.map(Value::Bool)),
        ("caps", chr.caps.map(Value::Bool)),
        ("smallCaps", chr.small_caps.map(Value::Bool)),
        (
            "color",
            match chr.color {
                Some(TextColor(Some(color))) => Some(Value::String(color.hex())),
                _ => None,
            },
        ),
        ("align", para.align.map(|align| json!(align))),
        ("spaceBefore", para.space_before.map(|points| json!(points))),
        ("spaceAfter", para.space_after.map(|points| json!(points))),
        ("indentLeft", para.indent_left.map(|points| json!(points))),
        ("indentRight", para.indent_right.map(|points| json!(points))),
        ("indentFirst", para.indent_first.map(|points| json!(points))),
        (
            "lineSpacing",
            match para.line_spacing {
                Some(LineSpacing::Multiple(lines)) => Some(json!(lines)),
                _ => None,
            },
        ),
    ];
    Value::Object(fields.into_iter().filter_map(|(key, value)| Some((key.into(), value?))).collect())
}

pub fn touch_all(session: &mut Session) {
    // Layout keys include the current style sheet, so a style edit invalidates
    // the affected layouts without touching individual paragraphs here.
    session.dirty = true;
}

/// Derive toolbar checks from the active numbering system and its depth.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ListButtons {
    current: Option<NumFormat>,
    outline: bool,
}

impl ListButtons {
    pub fn bullets(self) -> bool {
        self.current == Some(NumFormat::Bullet)
    }

    pub fn numbering(self) -> bool {
        self.current.is_some_and(|format| format != NumFormat::Bullet)
    }

    pub fn multilevel(self) -> bool {
        self.outline
    }
}

pub fn list_buttons(doc: &Document, numbering: Option<NumRef>) -> ListButtons {
    let Some(list) = numbering.filter(|n| n.num() != 0) else { return ListButtons::default() };
    let (num, level) = (list.num(), list.level());
    let Some(current) = doc.numbering.level(num, level) else { return ListButtons::default() };
    let outline = {
        (0..9).any(|index| {
            let Some(candidate) = doc.numbering.level(num, index) else { return false };
            candidate.legal
                || candidate
                    .text
                    .match_indices('%')
                    .filter_map(|(offset, marker)| candidate.text[offset + marker.len()..].chars().next()?.to_digit(10))
                    .any(|reference| reference != u32::from(index) + 1)
        })
    };
    ListButtons { current: Some(current.format), outline }
}
