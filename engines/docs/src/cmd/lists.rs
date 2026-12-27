//! List definitions, document numbering and heading presets.

use std::{collections::HashSet, fmt::Write, sync::Arc};

use document::{
    numbering::{Level, LevelSuffix, ListKind, levels_for},
    props::{Align, NumRef, ParaProps, Rgb, TextColor},
    section::NumFormat,
};
use serde_json::{Value, json};

use crate::{CmdError, CmdResult, CommandSpec, Session, p};

pub const LEVELS: usize = 9;
const LIBRARY: &str = "Home › Paragraph › Multilevel List";

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("list.define", "Create multilevel list", LIBRARY, define).params(concat!(
            r#"{"levels":[{"format"?: string (Word numbering format), "text"?: string (%n is the level number), "start"?: integer, "#,
            r#""restartAfter"?: 0-8 (0 never, null previous level), "style"?: string|null, "align"?: "left|center|right", "#,
            r#""alignedAt"?: pt, "indentAt"?: pt, "follow"?: "tab|space|nothing", "tabAt"?: pt|null, "font"?: string|null, "#,
            r#""bold"?: bool, "italic"?: bool, "color"?: "RRGGBB"|null, "legal"?: bool}], "#,
            r#""num"?: non-negative 32-bit integer (omit for new list), "apply"?: bool (default true), "name"?: string}. "#,
            "Each item updates one level. Omitted fields keep their current values.",
        )),
        CommandSpec::new("list.get", "List Definition", LIBRARY, query)
            .params(r#"{"num"?: non-negative 32-bit integer (defaults to the caret's list)} → list ID and levels"#)
            .pure(),
        CommandSpec::new("list.formatLevel", "Format list markers", LIBRARY, format_level)
            .params(r#"{"num": integer, "level": 0-8, "format"?: string, "text"?: string, "font"?: string, "size"?: points, "bold"?: bool, "italic"?: bool, "color"?: string}"#),
        CommandSpec::new("list.multilevelPreset", "Choose list hierarchy", LIBRARY, preset)
            .params(r#"{"preset": "headings|article|outlineHeadings|chapter"}. Links the nine Heading styles and promotes selected body paragraphs to Heading 1."#),
    ]
}

fn format_level(session: &mut Session, args: &Value) -> CmdResult {
    let num = requested_list(args)?.ok_or_else(no_such_list)?;
    let depth = p::u64(args, "level")
        .filter(|&value| value < LEVELS as u64)
        .ok_or_else(|| CmdError::Params("Choose a list level from 0 to 8.".into()))? as u8;
    let original = session.doc.numbering.level(num, depth).ok_or_else(no_such_list)?;
    let mut level = level_from(original.clone(), usize::from(depth), args);
    if args.get("size").is_some() {
        let size = p::req_f32(args, "size")?;
        if !(1. ..=1638.).contains(&size) {
            return Err(CmdError::Params("Choose a size from 1 to 1638 points.".into()));
        }
        let size = (size * 2.).round() / 2.;
        (level.chr.size, level.chr.size_cs) = (Some(size), Some(size));
    }
    if p::str(args, "color") == Some("auto") {
        level.chr.color = Some(TextColor(None));
    }
    if let Some(value) = p::bool(args, "strike") {
        level.chr.strike = Some(value);
    }
    if let Some(value) = p::str(args, "underline") {
        level.chr.underline = Some(document::props::Underline::from_ooxml(value));
    }
    if let Some(value) = p::bool(args, "bold") {
        level.chr.bold_cs = Some(value);
    }
    if let Some(value) = p::bool(args, "italic") {
        level.chr.italic_cs = Some(value);
    }
    if &level != original {
        let numbering = Arc::make_mut(&mut session.doc.numbering);
        let record = numbering.nums.iter_mut().find(|record| record.id == num).ok_or_else(no_such_list)?;
        record.level_overrides.retain(|(index, _)| *index != depth);
        record.level_overrides.push((depth, level));
    }
    super::sel_result(session)
}

pub fn level_json(level: &Level) -> Value {
    let format = if level.custom_format.is_some() { "custom" } else { level.format.ooxml() };
    let color = match level.chr.color {
        Some(TextColor(Some(ink))) => Some(ink.hex()),
        _ => None,
    };
    let repeat = if level.restart { level.restart_after } else { Some(0) };
    json!({
        "format": format, "text": level.text, "start": level.start, "restartAfter": repeat,
        "align": name_of_align(level.align), "alignedAt": level.indent - level.hanging, "indentAt": level.indent,
        "follow": name_of_suffix(level.suffix), "tabAt": level.tab, "style": level.style,
        "font": level.chr.font, "bold": level.chr.bold.unwrap_or(false), "italic": level.chr.italic.unwrap_or(false),
        "color": color, "legal": level.legal,
    })
}

const ALIGNS: [(&str, Align); 3] = [("left", Align::Left), ("center", Align::Center), ("right", Align::Right)];
const SUFFIXES: [(&str, LevelSuffix); 3] = [("tab", LevelSuffix::Tab), ("space", LevelSuffix::Space), ("nothing", LevelSuffix::Nothing)];

fn name_of_align(align: Align) -> &'static str {
    ALIGNS.iter().find_map(|&(name, item)| (item == align).then_some(name)).unwrap_or("left")
}

fn name_of_suffix(suffix: LevelSuffix) -> &'static str {
    SUFFIXES.iter().find_map(|&(name, item)| (item == suffix).then_some(name)).unwrap_or("tab")
}

fn align_choice(name: &str) -> Option<Align> {
    ALIGNS.iter().find_map(|&(key, item)| (name == key).then_some(item))
}

fn optional_field<T>(slot: &mut Option<T>, update: Option<&Value>, parse: impl FnOnce(&Value) -> Option<T>) {
    if let Some(value) = update {
        if value.is_null() {
            *slot = None;
        } else if let Some(update) = parse(value) {
            *slot = Some(update);
        }
    }
}

fn nullable_name(slot: &mut Option<String>, args: &Value, key: &str, size: usize, trim_blank: bool) {
    match args.get(key) {
        Some(Value::Null) => *slot = None,
        Some(Value::String(input)) => {
            let text: String = input.chars().take(size).collect();
            let blank = if trim_blank { text.trim().is_empty() } else { text.is_empty() };
            *slot = (!blank).then_some(text);
        }
        _ => {}
    }
}

pub fn level_from(mut level: Level, index: usize, args: &Value) -> Level {
    let point = |key| p::f32(args, key).map(|value| value.clamp(-1584.0, 1584.0));
    if let Some(format) = p::str(args, "format")
        && (format != "custom" || level.custom_format.is_none())
    {
        level.format = NumFormat::from_ooxml(format);
        level.custom_format = None;
    }
    if let Some(pattern) = p::str(args, "text") {
        level.text = pattern.chars().take(64).collect();
    }
    if let Some(start) = p::u64(args, "start") {
        level.start = start.min(32_767) as u32;
    }
    if let Some(rule) = args.get("restartAfter") {
        if rule.is_null() {
            level.restart = true;
            level.restart_after = None;
        } else if let Some(depth) = rule.as_u64() {
            level.restart = depth > 0;
            let depth = depth.min(8) as u8;
            level.restart_after = (depth > 0 && usize::from(depth) != index).then_some(depth);
        }
    }

    let aligned = point("alignedAt").unwrap_or(level.indent - level.hanging);
    level.indent = point("indentAt").unwrap_or(level.indent);
    level.hanging = level.indent - aligned;
    if let Some(value) = p::str(args, "align") {
        level.align = align_choice(value).unwrap_or(Align::Left);
    }
    if let Some(value) = p::str(args, "follow") {
        level.suffix = SUFFIXES.iter().find_map(|&(key, item)| (key == value).then_some(item)).unwrap_or(LevelSuffix::Tab);
    }
    nullable_name(&mut level.style, args, "style", 253, false);
    nullable_name(&mut level.chr.font, args, "font", 64, true);
    optional_field(&mut level.tab, args.get("tabAt"), |_| point("tabAt"));
    optional_field(&mut level.chr.color, args.get("color"), |input| input.as_str().and_then(Rgb::parse).map(TextColor::explicit));
    for (key, slot) in [("bold", &mut level.chr.bold), ("italic", &mut level.chr.italic)] {
        if let Some(enabled) = p::bool(args, key) {
            *slot = Some(enabled);
        }
    }
    level.legal = p::bool(args, "legal").unwrap_or(level.legal);
    level
}

pub fn caret_list(session: &Session) -> Option<u32> {
    let doc = &session.doc;
    let p = doc.para_at(&session.sel.drag.end)?;
    let n = match p.props.numbering {
        Some(direct) => direct,
        None => doc.styles.resolve_para(&p.props).numbering?,
    };
    std::num::NonZeroU32::new(n.num()).map(std::num::NonZeroU32::get)
}

pub fn levels_of(session: &Session, num: u32) -> Option<Vec<Level>> {
    let numbering = &session.doc.numbering;
    let record = numbering.num(num)?;
    let fallback = numbering.abstracts.iter().find(|definition| definition.id == record.abstract_id);
    let mut overrides = [None; LEVELS];
    for (level, template) in &record.level_overrides {
        if let Some(slot) = overrides.get_mut(*level as usize) {
            slot.get_or_insert(template);
        }
    }
    let defaults = levels_for(ListKind::Numbered);
    Some(
        defaults
            .into_iter()
            .enumerate()
            .map(|(index, default)| overrides[index].or_else(|| fallback.and_then(|base| base.levels.get(index))).cloned().unwrap_or(default))
            .collect(),
    )
}

fn requested_list(args: &Value) -> Result<Option<u32>, CmdError> {
    let Some(raw) = args.get("num") else { return Ok(None) };
    raw.as_u64()
        .and_then(|id| u32::try_from(id).ok())
        .map(Some)
        .ok_or_else(|| CmdError::Params("Provide a non-negative 32-bit JSON integer for `num`.".into()))
}

fn no_such_list() -> CmdError {
    CmdError::Params("The requested list was not found.".into())
}

fn query(session: &mut Session, args: &Value) -> CmdResult {
    let id = requested_list(args)?.or_else(|| caret_list(session)).ok_or_else(|| CmdError::Failed("Place the caret in a list item.".into()))?;
    let data: Vec<_> = levels_of(session, id).ok_or_else(no_such_list)?.iter().map(level_json).collect();
    Ok(json!({"num": id, "levels": data}))
}

fn reset_indent(props: &mut ParaProps) {
    props.indent_left = None;
    props.indent_first = None;
    props.indent_left_chars = None;
    props.indent_first_chars = None;
}

fn apply_to_paragraph(props: &mut ParaProps, id: u32, level: u8) {
    props.numbering = Some(NumRef::new(id, level));
    reset_indent(props);
    if matches!(props.style.as_deref(), None | Some("Normal")) {
        props.style = Some("ListParagraph".into());
    }
}

fn link_styles(session: &mut Session, num: u32, names: impl IntoIterator<Item = (usize, String)>) -> HashSet<String> {
    let mut edited = HashSet::new();
    let sheet = Arc::make_mut(&mut session.doc.styles);
    for (index, name) in names {
        let target = sheet.find(&name).map(|style| style.id.clone());
        if let Some(id) = target
            && let Some(style) = sheet.get_mut(&id)
        {
            style.para.numbering = Some(NumRef::new(num, index as u8));
            style.numbering_from_base = false;
            edited.insert(id);
        }
    }
    if !edited.is_empty() {
        edited.extend(super::fmt_revisions::recompute_inherited_numbering(sheet));
    }
    edited
}

fn response(mut result: Value, num: u32) -> CmdResult {
    result["num"] = json!(num);
    Ok(result)
}

fn define(session: &mut Session, args: &Value) -> CmdResult {
    let patches = args.get("levels").and_then(Value::as_array).ok_or_else(|| CmdError::Params("Provide an array for `levels`.".into()))?;
    let requested = requested_list(args)?;
    let defaults = if let Some(id) = requested { levels_of(session, id).ok_or_else(no_such_list)? } else { levels_for(ListKind::Numbered) };
    let levels: Vec<_> = defaults
        .into_iter()
        .enumerate()
        .map(|(i, level)| match patches.get(i) {
            Some(patch) if patch.is_object() => level_from(level, i, patch),
            _ => level,
        })
        .collect();
    let name = p::str(args, "name").map(|text| text.chars().take(64).collect::<String>()).filter(|text| !text.trim().is_empty());
    let links: Vec<_> = levels.iter().enumerate().filter_map(|(index, level)| level.style.clone().map(|name| (index, name))).collect();
    let numbering = Arc::make_mut(&mut session.doc.numbering);
    let id = if let Some(id) = requested {
        let record = numbering.nums.iter_mut().find(|item| item.id == id).ok_or_else(no_such_list)?;
        let template = record.abstract_id;
        record.level_overrides.clear();
        if let Some(definition) = numbering.abstracts.iter_mut().find(|item| item.id == template) {
            definition.levels = levels;
            if name.is_some() {
                definition.name = name;
            }
        }
        id
    } else {
        numbering.try_add_levels(name, levels)?
    };
    // The layout cache tracks the style and numbering allocations.
    // List edits invalidate it without visiting each paragraph in every story.
    if !links.is_empty() {
        link_styles(session, id, links);
    }
    let status = if p::bool(args, "apply").unwrap_or(true) {
        super::para::fmt(session, &|props| {
            let previous = props.numbering.filter(|list| list.num() != 0).map_or(0, |list| list.level());
            apply_to_paragraph(props, id, previous);
        })?
    } else {
        super::sel_result(session)?
    };
    response(status, id)
}

pub fn define_bullet(session: &mut Session, args: &Value) -> CmdResult {
    let character = match args.get("char") {
        None => '★',
        Some(value) => {
            let text = value.as_str().unwrap_or_default();
            let mut chars = text.chars();
            chars
                .next()
                .filter(|ch| !ch.is_control() && chars.next().is_none())
                .ok_or_else(|| CmdError::Params("Provide exactly one character in `char`.".into()))?
        }
    };
    let font = if let Some(value) = args.get("font") {
        let name = value.as_str().map(str::trim).ok_or_else(|| CmdError::Params("Specify a font family name.".into()))?;
        if name.len() > 128 {
            return Err(CmdError::Params("Use a shorter font name.".into()));
        }
        (!name.is_empty()).then_some(name)
    } else {
        None
    };
    let size = args
        .get("size")
        .map(|v| {
            v.as_f64()
                .filter(|number| (1.0..=1638.0).contains(number))
                .map(|size| size as f32)
                .ok_or_else(|| CmdError::Params("Specify a size from 1 to 1638 points.".into()))
        })
        .transpose()?;
    let mut flags = [None; 2];
    for ((name, field), request) in ["bold", "italic"].into_iter().zip(&mut flags).filter_map(|(name, field)| Some(((name, field), args.get(name)?)))
    {
        *field = Some(request.as_bool().ok_or_else(|| CmdError::Params(format!("{name} must be true or false")))?);
    }
    let color = args
        .get("color")
        .map(|v| v.as_str().and_then(TextColor::parse).ok_or_else(|| CmdError::Params("Use an RRGGBB color or choose auto.".into())))
        .transpose()?;
    let align = args
        .get("align")
        .map(|v| v.as_str().and_then(align_choice).ok_or_else(|| CmdError::Params("Choose left, center or right alignment.".into())))
        .transpose()?;

    let sheet = Arc::clone(&session.doc.styles);
    let level_of = |props: &ParaProps| sheet.resolve_para(props).numbering.filter(|list| list.num() != 0).map_or(0, |list| list.level());
    let story = session.sel.drag.end.story;
    let mut active = [false; LEVELS];
    for path in super::selected_paths(session) {
        if let Some(para) = session.doc.para(story, &path)
            && let Some(used) = active.get_mut(level_of(&para.props) as usize)
        {
            *used = true;
        }
    }
    let mut levels = levels_for(ListKind::marker(character));
    let text = character.to_string();
    for (level, _) in levels.iter_mut().zip(active).filter(|(_, used)| *used) {
        level.text.clone_from(&text);
        level.chr.font = font.map(str::to_owned);
        level.chr.size = size.or(level.chr.size);
        level.chr.bold = flags[0].or(level.chr.bold);
        level.chr.italic = flags[1].or(level.chr.italic);
        level.chr.color = color.or(level.chr.color);
        level.align = align.unwrap_or(level.align);
    }
    let id = Arc::make_mut(&mut session.doc.numbering).try_add_levels(None, levels)?;
    super::para::fmt(session, &|props| apply_to_paragraph(props, id, level_of(props)))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Preset {
    Decimal,
    Article,
    Outline,
    Chapter,
}

impl Preset {
    fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "headings" => Self::Decimal,
            "article" => Self::Article,
            "outlineHeadings" => Self::Outline,
            "chapter" => Self::Chapter,
            _ => return None,
        })
    }

    fn level(self, depth: usize, style: String) -> Level {
        use NumFormat::*;
        let n = depth + 1;
        let (format, text, indent) = match self {
            Self::Decimal => {
                let mut pattern = String::new();
                for index in 1..=n {
                    if index > 1 {
                        pattern.push('.');
                    }
                    let _ = write!(pattern, "%{index}");
                }
                (Decimal, pattern, 21.6 + 7.2 * depth as f32)
            }
            Self::Chapter if n == 1 => (Decimal, "Chapter %1".into(), 0.0),
            Self::Chapter => (NumFormat::None, String::new(), 0.0),
            Self::Article if n == 1 => (UpperRoman, "Article %1.".into(), 0.0),
            Self::Article if n == 2 => (DecimalZero, "Section %1.%2".into(), 0.0),
            Self::Article => {
                const SUFFIX: [NumFormat; 7] = [LowerLetter, LowerRoman, Decimal, LowerLetter, LowerRoman, LowerLetter, LowerRoman];
                let text = match n {
                    3 | 4 => format!("(%{n})"),
                    5..=7 => format!("%{n})"),
                    _ => format!("%{n}."),
                };
                (SUFFIX[n - 3], text, 36.0 + 7.2 * (n - 3) as f32)
            }
            Self::Outline => {
                const OUTLINE: [NumFormat; LEVELS] =
                    [UpperRoman, UpperLetter, Decimal, LowerLetter, Decimal, LowerLetter, LowerRoman, LowerLetter, LowerRoman];
                let text = match n {
                    1..=3 => format!("%{n}."),
                    4 => format!("%{n})"),
                    _ => format!("(%{n})"),
                };
                (OUTLINE[depth], text, 36.0 * n as f32)
            }
        };
        Level { format, text, style: Some(style), legal: self == Self::Article && n == 2, indent, hanging: indent, ..Level::default() }
    }
}

fn preset(session: &mut Session, args: &Value) -> CmdResult {
    let name = p::req_str(args, "preset")?;
    let choice = Preset::parse(name).ok_or_else(|| CmdError::Params("Choose headings, article, outlineHeadings or chapter for `preset`.".into()))?;
    let headings: Vec<_> = (1..=LEVELS).map(|n| super::para::ensure_heading_style(session, n as u8)).collect();
    let levels = headings.iter().enumerate().map(|(depth, style)| choice.level(depth, style.clone())).collect();
    let num = Arc::make_mut(&mut session.doc.numbering).try_add_levels(None, levels)?;
    let first = headings.first().cloned();
    let linked = link_styles(session, num, headings.into_iter().enumerate());
    let status = super::para::fmt(session, &|props| {
        if props.style.as_ref().is_none_or(|style| !linked.contains(style)) {
            props.style.clone_from(&first);
        }
        props.numbering = None;
        reset_indent(props);
    })?;
    response(status, num)
}

#[cfg(test)]
mod tests {
    use super::*;
    use document::{Document, Path, Pos, StoryRef};
    use layout::Placed;

    fn run(session: &mut Session, id: &str, input: Value) -> Value {
        session.run(id, &input).unwrap()
    }

    fn labels(session: &mut Session) -> Vec<Option<String>> {
        let mut results = Vec::new();
        for page in &session.layout().pages {
            for item in &page.items {
                if let Placed::Lines { l0: 0, para, .. } = item {
                    results.push(para.label.as_ref().map(|marker| marker.text.clone()));
                }
            }
        }
        results
    }

    fn with_styles(styles: &[&str]) -> Session {
        let lines: Vec<_> = (0..styles.len()).map(|index| format!("Paragraph {}", index + 1)).collect();
        let mut doc = Document::from_text(&lines.join("\n"));
        for (index, style) in styles.iter().enumerate() {
            doc.para_mut(StoryRef::Body, &Path::top(index)).unwrap().props.style = Some((*style).to_owned());
        }
        Session::new(doc)
    }

    fn round_trip(doc: &Document) -> Session {
        let data = docx::write(doc).unwrap();
        Session::new(docx::read(&data).unwrap())
    }

    fn assert_headings(session: &mut Session, expected: &[(Option<&str>, &str)]) {
        let numbers = labels(session);
        let styles = session.doc.body.iter().filter_map(|block| block.as_para()).map(|para| para.props.style.as_deref().unwrap_or("Normal"));
        let actual: Vec<_> = numbers.iter().map(Option::as_deref).zip(styles).collect();
        assert_eq!(actual, expected);
    }

    #[test]
    fn malformed_explicit_list_ids_do_not_create_or_change_lists() {
        let mut session = Session::new(Document::from_text("Scope"));
        let original = run(&mut session, "list.define", json!({"levels":[{"text":"Scope %1."}]}));
        let state = session.doc.clone();
        let selection = session.sel.clone();
        let dirty = session.dirty;
        for id in [json!(-1), json!(1.5), json!(1.0), json!("1"), Value::Null, json!(true), json!([]), json!({})] {
            for action in ["list.get", "list.define"] {
                assert!(matches!(session.run(action, &json!({"num":id,"levels":[{"text":"bad"}]})), Err(CmdError::Params(_))));
                assert_eq!(serde_json::to_value(&session.doc).unwrap(), serde_json::to_value(&state).unwrap());
                assert_eq!(session.sel, selection);
                assert_eq!(session.dirty, dirty);
            }
        }
        let id = original["num"].clone();
        assert_eq!(run(&mut session, "list.get", json!({}))["num"], id);
        assert_eq!(run(&mut session, "list.get", json!({"num":id}))["levels"][0]["text"], "Scope %1.");
        assert_eq!(run(&mut round_trip(&session.doc), "list.get", json!({}))["levels"][0]["text"], "Scope %1.");
        run(&mut session, "edit.undo", json!({}));
        assert!(session.doc.numbering.nums.is_empty());
    }

    #[test]
    fn oversized_list_ids_do_not_alias_the_maximum_list() {
        let mut session = Session::new(Document::from_text("Range"));
        run(&mut session, "list.define", json!({"levels":[{"text":"Range %1."}]}));
        let number = u32::MAX;
        Arc::make_mut(&mut session.doc.numbering).nums[0].id = number;
        let para = session.doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap();
        para.props.numbering.as_mut().unwrap().set_definition(number);
        para.touch();
        session.relayout();

        let mut definition = |args| run(&mut session, "list.get", args);
        assert_eq!(definition(json!({"num":number}))["levels"][0]["text"], "Range %1.");
        let before = serde_json::to_value(&session.doc).unwrap();
        for value in [u64::from(number) + 1, u64::MAX] {
            for action in ["list.get", "list.define"] {
                assert!(matches!(session.run(action, &json!({"num":value, "levels":[{"text":"bad %1"}]})), Err(CmdError::Params(_))));
                assert_eq!(serde_json::to_value(&session.doc).unwrap(), before);
            }
        }
        run(&mut session, "list.define", json!({"num":number,"levels":[{"text":"changed %1."}]}));
        let read = json!({"num":number});
        assert_eq!(run(&mut session, "list.get", read.clone())["levels"][0]["text"], "changed %1.");
        let native: Document = serde_json::from_value(serde_json::to_value(&session.doc).unwrap()).unwrap();
        assert_eq!(run(&mut Session::new(native), "list.get", read)["levels"][0]["text"], "changed %1.");
    }

    #[test]
    fn a_defined_multilevel_list_numbers_and_round_trips_through_docx() {
        let mut session = Session::new(Document::from_text("Intro\nDetails\nExample"));
        run(&mut session, "select.all", json!({}));
        let levels = [
            json!({
                "start": 4, "text": "%1:", "format": "decimal", "indentAt": 20,
                "alignedAt": 2, "follow": "tab", "tabAt": 27, "font": "Inter", "bold": true
            }),
            json!({
                "restartAfter": 1, "alignedAt": 22, "indentAt": 51, "follow": "space",
                "format": "decimal", "text": "%1-%2"
            }),
            json!({
                "style": "Heading3", "start": 2, "align": "right", "follow": "nothing",
                "format": "lowerLetter", "text": "[%3]", "restartAfter": 0,
                "alignedAt": 57, "indentAt": 75
            }),
        ];
        let report = run(&mut session, "list.define", json!({"levels":levels,"name":"Field notes"}));
        let id = report["num"].as_u64().unwrap() as u32;
        for depth in 1..=2 {
            let para = session.doc.para_mut(StoryRef::Body, &Path::top(depth)).unwrap();
            para.props.numbering = Some(NumRef::new(id, depth as u8));
            para.touch();
        }
        session.relayout();
        let expected = ["4:", "4-1", "[b]"].map(|label| Some(label.to_owned()));
        assert_eq!(labels(&mut session), expected);
        let mut reopened = round_trip(&session.doc);
        assert_eq!(labels(&mut reopened), expected);
        let read = json!({"num":id});
        let live = run(&mut session, "list.get", read.clone());
        let persisted = run(&mut reopened, "list.get", read);
        assert_eq!(persisted["levels"], live["levels"]);
        let first = &persisted["levels"][0];
        assert_eq!((first["tabAt"].as_f64(), first["font"].as_str(), first["bold"].as_bool()), (Some(27.), Some("Inter"), Some(true)));
        let second = &persisted["levels"][1];
        assert_eq!((second["follow"].as_str(), second["alignedAt"].as_f64(), second["indentAt"].as_f64()), (Some("space"), Some(22.), Some(51.)));
        let third = &persisted["levels"][2];
        assert_eq!(
            (&third["restartAfter"], &third["align"], &third["style"], &third["follow"]),
            (&json!(0), &json!("right"), &json!("Heading3"), &json!("nothing"))
        );
        assert!(session.run("list.define", &json!({})).is_err());
    }

    #[test]
    fn a_heading_preset_numbers_headings_and_keeps_their_styles() {
        let mut session = with_styles(&["Heading1", "Heading2", "Heading1"]);
        run(&mut session, "list.multilevelPreset", json!({"preset":"headings"}));
        let expected = [(Some("1"), "Heading1"), (Some("1.1"), "Heading2"), (Some("2"), "Heading1")];
        assert_headings(&mut session, &expected);
        for sheet in [&session.doc.styles, &round_trip(&session.doc).doc.styles] {
            assert_eq!(sheet.get("Heading2").unwrap().para.numbering.unwrap().level(), 1);
        }
        assert_headings(&mut round_trip(&session.doc), &expected);
    }

    #[test]
    fn a_thai_numbered_list_shows_thai_digits_and_survives_docx() {
        let mut session = Session::new(Document::from_text("บท\nบท\nบท\nบท\nบท\nบท\nบท\nบท\nบท\nบท\nบท"));
        run(&mut session, "select.all", json!({}));
        run(&mut session, "list.define", json!({"levels":[{"format":"thaiNumbers","text":"%1.","start":1}]}));
        let expected = ["๑.", "๒.", "๓.", "๔.", "๕.", "๖.", "๗.", "๘.", "๙.", "๑๐.", "๑๑."].map(|text| Some(text.into()));
        assert_eq!(labels(&mut session), expected);
        assert_eq!(labels(&mut round_trip(&session.doc)), expected);
        let mut parens = Session::new(Document::from_text("บท"));
        run(&mut parens, "list.define", json!({"levels":[{"format":"thaiNumbers","text":"(%1)","start":2}]}));
        assert_eq!(labels(&mut parens), [Some("(๒)".into())]);
    }

    #[test]
    fn every_heading_preset_numbers_three_heading_levels() {
        for (name, numbers) in [
            ("headings", ["1", "1.1", "1.1.1"]),
            ("article", ["Article I.", "Section 1.01", "(a)"]),
            ("outlineHeadings", ["I.", "A.", "1."]),
            ("chapter", ["Chapter 1", "", ""]),
        ] {
            let mut editor = with_styles(&["Heading1", "Heading2", "Heading3"]);
            run(&mut editor, "list.multilevelPreset", json!({"preset":name}));
            assert_eq!(labels(&mut editor), numbers.map(|value| Some(value.into())), "{name}");
        }
        let mut editor = with_styles(&["Heading1"]);
        for bad in [json!({}), json!({"preset":"unused"})] {
            assert!(editor.run("list.multilevelPreset", &bad).is_err());
        }
    }

    #[test]
    fn a_heading_preset_keeps_headings_and_makes_other_paragraphs_heading_1() {
        let (h1, h2, h3) = ("Heading1", "Heading2", "Heading3");
        let cases: &[(&[&str], usize, usize, &[(Option<&str>, &str)])] = &[
            (&[h1, h2, h3], 0, 2, &[(Some("1"), h1), (Some("1.1"), h2), (Some("1.1.1"), h3)]),
            (&[h2, h3], 0, 1, &[(Some("1.1"), h2), (Some("1.1.1"), h3)]),
            (&["Normal", h3], 0, 1, &[(Some("1"), h1), (Some("1.1.1"), h3)]),
            (&[h1, "Normal", h2], 0, 2, &[(Some("1"), h1), (Some("2"), h1), (Some("2.1"), h2)]),
            (&[h1, h2, "Normal"], 0, 2, &[(Some("1"), h1), (Some("1.1"), h2), (Some("2"), h1)]),
            (&[h1, h2, h3], 1, 1, &[(Some("1"), h1), (Some("1.1"), h2), (Some("1.1.1"), h3)]),
            (&["Quote", h2], 0, 1, &[(Some("1"), h1), (Some("1.1"), h2)]),
            (&["Title"], 0, 0, &[(Some("1"), h1)]),
            (&[h1, "Normal"], 0, 0, &[(Some("1"), h1), (None, "Normal")]),
        ];
        for &(styles, start, stop, expected) in cases {
            let mut session = with_styles(styles);
            let last_len = session.doc.body[stop].as_para().unwrap().len();
            session.sel = crate::Selection::new(Pos::body(start, 0), Pos::body(stop, last_len));
            run(&mut session, "list.multilevelPreset", json!({"preset":"headings"}));
            assert_headings(&mut session, expected);
        }
    }

    #[test]
    fn a_heading_preset_on_a_lone_normal_paragraph_makes_it_heading_1() {
        let mut session = with_styles(&["Normal"]);
        session.sel = crate::Selection::caret(Pos::body(0, 2));
        run(&mut session, "list.multilevelPreset", json!({"preset":"headings"}));
        assert_headings(&mut session, &[(Some("1"), "Heading1")]);
    }

    #[test]
    fn undo_takes_a_heading_preset_back_in_one_step() {
        let mut session = with_styles(&["Normal", "Heading2"]);
        run(&mut session, "select.all", json!({}));
        let before = labels(&mut session);
        run(&mut session, "list.multilevelPreset", json!({"preset":"headings"}));
        assert_ne!(labels(&mut session), before);
        run(&mut session, "edit.undo", json!({}));
        assert_eq!(labels(&mut session), before);
        assert!(session.doc.styles.styles.iter().filter(|s| s.id.starts_with("Heading")).all(|s| s.para.numbering.is_none()));
        assert_eq!(session.doc.body[0].as_para().unwrap().props.style.as_deref(), Some("Normal"));
    }
}
