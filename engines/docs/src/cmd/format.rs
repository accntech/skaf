//! Commands for editing character properties and querying the ribbon state.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, PoisonError};

use serde_json::{Value, json};
use skaf_docs_model::eq::{self, EncloseShape, EncloseStyle, Enclosure};
use skaf_docs_model::para::OBJ;
use skaf_docs_model::props::{Border, CharProps, EmphasisMark, Highlight, Rgb, TextColor, Underline, VertAlign};
use skaf_docs_model::resolve::ResolvedChar;
use skaf_docs_model::{Document, InlineObject, Paragraph, PartKind, Pos, RevisionKind, StoryRef};

use super::sel_result;
use super::tools::{is_turkic, lower_char, upper_char};
use crate::doc_state::{ColumnBlock, MathEdit, Selection};
use crate::{CmdError, CmdResult, CommandSpec, Session, p};

pub const SIZES: [f32; 17] = [8., 9., 10., 10.5, 11., 12., 14., 16., 18., 20., 22., 24., 26., 28., 36., 48., 72.];

const FONT: &str = "Home › Font";
const DIALOG: &str = "Home › Font › Font";
const ADVANCED: &str = "Home › Font › Font › Advanced";
const UNDERLINE: &str = "Home › Font › Underline";
const EFFECTS: &str = "Home › Font › Text Effects";
const SWITCH: &str = r#"{"value"?: bool}"#;
const COLOR: &str = r#"Supply "color" as auto or a six-digit hexadecimal RGB value (RRGGBB)."#;

pub fn specs() -> Vec<CommandSpec> {
    type Action = fn(&mut Session, &Value) -> CmdResult;
    type Entry = (&'static str, &'static str, &'static str, &'static str, &'static str, Action);
    macro_rules! flag {
        ($field:ident) => {
            |editor, args| switch(editor, args, |view| view.$field, |format, active| format.$field = Some(active))
        };
    }

    let entries: [Entry; 35] = [
        ("format.bold", "Make bold", FONT, "Mod+B", SWITCH, bold),
        ("format.italic", "Make italic", FONT, "Mod+I", SWITCH, italic),
        (
            "format.underline",
            "Underline text",
            FONT,
            "Mod+U",
            r#"Optional "value" turns underlining on or off. Choose "style" from single, double, thick, dotted, dash, dotDash, dotDotDash, wave and words."#,
            underline,
        ),
        ("format.doubleUnderline", "Underline twice", UNDERLINE, "Mod+Shift+D", "", |s, _| force_underline(s, Underline::Double)),
        ("format.wordUnderline", "Underline Words Only", UNDERLINE, "Mod+Shift+W", "", |s, _| force_underline(s, Underline::from_ooxml("words"))),
        ("format.strikethrough", "Strike through text", FONT, "Mod+Shift+X", SWITCH, flag!(strike)),
        ("format.border", "Add text border", FONT, "", SWITCH, |s, args| {
            switch(s, args, |view| view.border.is_some(), |props, on| props.border = on.then(|| Border::single(0.5)))
        }),
        ("format.doubleStrikethrough", "Strike twice", DIALOG, "", "", flag!(double_strike)),
        ("format.subscript", "Lower as subscript", FONT, "Mod+=", "", |s, args| vertical(s, args, VertAlign::Subscript)),
        ("format.superscript", "Raise as superscript", FONT, "Mod+Shift+=", "", |s, args| vertical(s, args, VertAlign::Superscript)),
        ("format.allCaps", "Display in capitals", DIALOG, "Mod+Shift+A", "", flag!(caps)),
        ("format.smallCaps", "Use small capitals", DIALOG, "Mod+Shift+K", "", flag!(small_caps)),
        ("format.hidden", "Hide text", DIALOG, "Mod+Shift+H", "", flag!(hidden)),
        ("format.outline", "Outline", EFFECTS, "", "", flag!(outline)),
        ("format.shadow", "Shadow", EFFECTS, "", "", flag!(shadow)),
        ("format.emboss", "Raise lettering", DIALOG, "", "", flag!(emboss)),
        ("format.engrave", "Inset lettering", DIALOG, "", "", flag!(engrave)),
        (
            "format.font",
            "Choose typeface",
            FONT,
            "Mod+Shift+F",
            r#"Optionally specify the font family in "name" and the East Asian family in "eastAsia"."#,
            font,
        ),
        ("format.size", "Set font size", FONT, "Mod+Shift+P", r#"{"size": number}"#, size),
        ("format.growFont", "Enlarge text", FONT, "Mod+Shift+. / Mod+Shift+>", "", |s, _| resize(s, grow)),
        ("format.shrinkFont", "Reduce text size", FONT, "Mod+Shift+, / Mod+Shift+<", "", |s, _| resize(s, shrink)),
        ("format.growFont1", "Grow Font 1 Point", FONT, "Mod+]", "", |s, _| resize(s, |size| size + 1.)),
        ("format.shrinkFont1", "Shrink Font 1 Point", FONT, "Mod+[", "", |s, _| resize(s, |size| size - 1.)),
        ("format.color", "Choose text color", FONT, "", COLOR, |s, args| {
            let color = requested_color(args)?;
            apply(s, &|props| props.color = Some(color))
        }),
        (
            "format.underlineColor",
            "Choose underline color",
            UNDERLINE,
            "",
            r#"{"color": "RRGGBB" | "auto"} (set a separate line color or use auto to match the glyphs)"#,
            underline_color,
        ),
        (
            "format.highlight",
            "Highlight text",
            FONT,
            super::non_mac("Mod+Alt+H"),
            r#"{"color"?: "yellow|brightGreen|turquoise|pink|blue|red|darkBlue|teal|green|violet|darkRed|darkYellow|gray50|gray25|black|none"} (choose a color or omit it to toggle the previous color. The initial color is yellow)"#,
            highlight,
        ),
        (
            "format.shading",
            "Set text background",
            FONT,
            "",
            r#"Use a six-digit RGB string (RRGGBB) for "color", or null to remove the background."#,
            |s, args| {
                let value = p::str(args, "color").and_then(Rgb::parse);
                apply(s, &|props| props.set_shading(value))
            },
        ),
        (
            "format.changeCase",
            "Convert letter case",
            FONT,
            "Shift+F3",
            r#"Choose an optional case conversion "mode" from sentence, lower, upper, title and toggle."#,
            change_case,
        ),
        ("format.clear", "Remove formatting", FONT, "", "", clear),
        ("format.resetChar", "Clear Character Overrides", FONT, super::mac_or("Ctrl+Space", "Mod+Space"), "", reset_char),
        ("format.spacing", "Adjust character spacing", ADVANCED, "", r#"{"points": number}"#, |s, args| {
            let value = p::req_f32(args, "points")?.clamp(-100., 100.);
            apply(s, &|props| props.spacing = Some(value))
        }),
        ("format.scale", "Stretch text horizontally", ADVANCED, "", r#"{"percent": number}"#, |s, args| {
            let value = p::req_f32(args, "percent")?.clamp(1., 600.);
            apply(s, &|props| props.scale = Some(value))
        }),
        ("format.position", "Raise or lower text", ADVANCED, "", r#"{"points": number}"#, |s, args| {
            let value = p::req_f32(args, "points")?.clamp(-1584., 1584.);
            apply(s, &|props| props.position = Some(value))
        }),
        (
            "format.emphasisMark",
            "Add emphasis marks",
            DIALOG,
            "",
            r#"The optional emphasis "mark" can be dot, comma, circle, underDot or none."#,
            emphasis,
        ),
        ("format.charStyle", "Apply Character Style", "Home › Styles", "", r#"{"style": string}"#, char_style),
    ];
    let mut commands = Vec::with_capacity(entries.len() + 4);
    for (id, label, location, key, params, action) in entries {
        let mut command = CommandSpec::new(id, label, location, action);
        if !key.is_empty() {
            command = command.key(key);
        }
        if !params.is_empty() {
            command = command.params(params);
        }
        commands.push(command);
    }
    commands.extend([
        CommandSpec::new("format.set", "Apply Character Formatting", DIALOG, set).params(r#"{"props": CharProps}"#),
        CommandSpec::new("format.fontDialog", "More font settings", FONT, |editor, _| {
            editor.push_ui_request(json!({ "open": "font" }));
            sel_result(editor)
        })
        .key("Mod+D")
        .pure(),
        CommandSpec::new("format.enclose", "Add character enclosure", FONT, enclose)
            .params(r#"Choose circle, square, triangle or diamond for "shape", or null to remove it. Optional "style" accepts shrink or enlarge. Supply "text" to specify the characters."#),
        CommandSpec::new("format.state", "Formatting at Selection", FONT, |s, _| Ok(state(s))).pure(),
    ]);
    commands
}

#[derive(Clone, Copy)]
enum TextScope {
    Selection,
    WordAtCaret,
}

type TextRange = (Pos, Pos);

fn word_character(ch: char) -> bool {
    ch.is_alphanumeric() || matches!(ch, '\'' | '’' | '_')
}

fn range(editor: &Session, scope: TextScope) -> Option<TextRange> {
    let (mut start, mut end) = editor.sel.ordered();
    if start != end {
        return Some((start, end));
    }
    let TextScope::WordAtCaret = scope else {
        return None;
    };
    let paragraph = editor.doc.para_at(&start)?;
    let (previous, following) = paragraph.text.split_at_checked(start.off)?;
    if !previous.chars().next_back().is_some_and(word_character) || !following.chars().next().is_some_and(word_character) {
        return None;
    }
    let (left, right) = paragraph.word_at(start.off);
    start.off = left;
    end.off = paragraph.text.get(left..right).map_or(right, |word| left + word.trim_end().len());
    Some((start, end))
}

fn framed_story(editor: &Session) -> Option<StoryRef> {
    let (_, InlineObject::Shape { story: Some(id), .. }) = super::objects::object_selection(editor)? else {
        return None;
    };
    (editor.doc.parts.get(id)?.kind == PartKind::TextBox).then_some(StoryRef::part(*id))
}

fn stream_range(editor: &Session, scope: TextScope) -> Option<TextRange> {
    if let Some(story) = framed_story(editor) { Some((editor.doc.start_of(story), editor.doc.end_of(story))) } else { range(editor, scope) }
}

fn columns(editor: &Session) -> impl Iterator<Item = TextRange> + '_ {
    let whole_cells = editor.cell_range().is_some();
    editor.column_segments().into_iter().flatten().filter_map(move |(start, end)| {
        let mut start = editor.doc.clamp(start);
        let mut end = editor.doc.clamp(end);
        if start.story != end.story || start.path != end.path || (start.off == end.off && !whole_cells) {
            return None;
        }
        if end.off < start.off {
            std::mem::swap(&mut start, &mut end);
        }
        Some((start, end))
    })
}

/// Apply a character property change to the active text or pending caret formatting.
pub fn apply(editor: &mut Session, transform: &dyn Fn(&mut CharProps)) -> CmdResult {
    format_text(editor, TextScope::WordAtCaret, transform)
}

fn format_text(editor: &mut Session, scope: TextScope, transform: &dyn Fn(&mut CharProps)) -> CmdResult {
    let rows: Vec<_> = columns(editor).collect();
    if !rows.is_empty() {
        for (start, end) in rows {
            editor.doc.format_range(&start, &end, transform)?;
            if start == end {
                editor.doc.para_mut(start.story, &start.path)?.touch();
            }
        }
    } else if let Some((start, end)) = stream_range(editor, scope) {
        editor.doc.format_range(&start, &end, transform)?;
        if editor.sel.is_collapsed() {
            editor.pending.iter_mut().for_each(transform);
        }
    } else {
        let mut pending = editor.typing_props();
        transform(&mut pending);
        editor.pending = Some(pending);
        let at = &editor.sel.drag.end;
        if editor.doc.para_at(at).is_some_and(Paragraph::is_empty)
            && let Ok(paragraph) = editor.doc.para_mut(at.story, &at.path)
        {
            transform(&mut paragraph.mark);
            paragraph.touch();
        }
    }
    sel_result(editor)
}

fn span(start: &Pos, end: &Pos, path: &skaf_docs_model::Path, length: usize) -> Range<usize> {
    let lower = if path == &start.path { start.off } else { 0 };
    let upper = if path == &end.path { end.off } else { length };
    lower..upper
}

fn runs(paragraph: &Paragraph, scope: Range<usize>) -> impl Iterator<Item = &CharProps> {
    paragraph.run_ranges().take_while(move |(run, _)| run.start < scope.end).filter_map(move |(run, props)| (scope.start < run.end).then_some(props))
}

fn resolve(editor: &Session, paragraph: Option<&Paragraph>, props: &CharProps) -> ResolvedChar {
    editor.doc.styles.resolve_char(paragraph.and_then(|para| para.props.style.as_deref()), props)
}

// Keep the ribbon's sampling boundary at the end of a paragraph or column row.
fn sample(editor: &Session, mut visit: impl FnMut(ResolvedChar) -> bool) {
    const SAMPLE_LIMIT: usize = 10_000;
    let mut count = 0;
    for (start, end) in columns(editor) {
        let Some(paragraph) = editor.doc.para_at(&start) else {
            continue;
        };
        let mark = (start == end).then_some(&paragraph.mark);
        for props in mark.into_iter().chain(runs(paragraph, start.off..end.off)) {
            count += 1;
            if !visit(resolve(editor, Some(paragraph), props)) {
                return;
            }
        }
        if count > SAMPLE_LIMIT {
            return;
        }
    }
    if count != 0 {
        return;
    }

    let waiting = editor.sel.is_collapsed() && editor.waiting().is_some();
    if !waiting && let Some((start, end)) = stream_range(editor, TextScope::WordAtCaret) {
        for path in editor.doc.paths_between(&start, &end) {
            let Some(paragraph) = editor.doc.para(start.story, &path) else {
                continue;
            };
            for props in runs(paragraph, span(&start, &end, &path, paragraph.len())) {
                count += 1;
                if !visit(resolve(editor, Some(paragraph), props)) {
                    return;
                }
            }
            if count > SAMPLE_LIMIT {
                return;
            }
        }
        if count == 0 {
            let paragraph = editor.doc.para_at(&start);
            if let (Some(_), Some(para)) = (framed_story(editor), paragraph) {
                visit(resolve(editor, paragraph, &para.mark));
            } else {
                visit(resolve(editor, paragraph, &editor.typing_props()));
            }
        }
    } else {
        visit(resolve(editor, editor.doc.para_at(&editor.sel.drag.end), &editor.typing_props()));
    }
}

fn toggle_value(editor: &Session, args: &Value, active: impl Fn(&ResolvedChar) -> bool) -> bool {
    if let Some(explicit) = p::bool(args, "value") {
        return explicit;
    }
    let mut all_on = true;
    sample(editor, |run| {
        all_on = active(&run);
        all_on && editor.sel.is_collapsed()
    });
    !all_on
}

fn switch(editor: &mut Session, args: &Value, active: impl Fn(&ResolvedChar) -> bool, transform: impl Fn(&mut CharProps, bool)) -> CmdResult {
    let on = toggle_value(editor, args, active);
    apply(editor, &|props| transform(props, on))
}

fn drawn_bold(run: &ResolvedChar) -> bool {
    if run.rtl || run.cs { run.bold_cs } else { run.bold }
}

fn drawn_italic(run: &ResolvedChar) -> bool {
    if run.rtl || run.cs { run.italic_cs } else { run.italic }
}

fn bold(editor: &mut Session, args: &Value) -> CmdResult {
    if editor.math.is_some() {
        return super::equation::bold_at_caret(editor, args);
    }
    let on = toggle_value(editor, args, drawn_bold);
    let result = apply(editor, &|props| (props.bold, props.bold_cs) = (Some(on), Some(on)))?;
    if columns(editor).next().is_none() {
        super::equation::bold_selected_equations(editor, on)?;
    }
    Ok(result)
}

fn italic(editor: &mut Session, args: &Value) -> CmdResult {
    switch(editor, args, drawn_italic, |props, on| (props.italic, props.italic_cs) = (Some(on), Some(on)))
}

fn vertical(editor: &mut Session, args: &Value, position: VertAlign) -> CmdResult {
    switch(
        editor,
        args,
        |run| run.vert_align == position,
        |props, on| {
            props.vert_align = Some(if on { position } else { VertAlign::Baseline });
        },
    )
}

fn force_underline(editor: &mut Session, style: Underline) -> CmdResult {
    apply(editor, &|props| props.underline = Some(style))
}

fn underline(editor: &mut Session, args: &Value) -> CmdResult {
    let requested = p::str(args, "style").map(Underline::from_ooxml);
    let active = p::bool(args, "value").unwrap_or_else(|| requested.is_some() || toggle_value(editor, args, |run| run.underline != Underline::None));
    force_underline(editor, if active { requested.unwrap_or(Underline::Single) } else { Underline::None })
}

fn font_argument<'a>(args: &'a Value, key: &str) -> Result<Option<&'a str>, CmdError> {
    let Some(value) = args.get(key) else {
        return Ok(None);
    };
    value
        .as_str()
        .map(str::trim)
        .filter(|name| !name.is_empty() && name.len() <= 128)
        .map(Some)
        .ok_or_else(|| CmdError::Params(format!("`{key}` must be a non-empty font name of at most 128 bytes")))
}

fn font(editor: &mut Session, args: &Value) -> CmdResult {
    let family = font_argument(args, "name")?;
    let explicit_east_asian = font_argument(args, "eastAsia")?;
    if family.or(explicit_east_asian).is_none() {
        return Err(CmdError::Params("Give a string for either `name` or `eastAsia`.".into()));
    }
    let east_asian = explicit_east_asian.or_else(|| {
        family.filter(|family| {
            let rendered = skaf_docs_fonts::word::resolve(family, false, false);
            !rendered.substituted && rendered.face.is_east_asian()
        })
    });
    apply(editor, &|props| {
        if let Some(family) = family {
            props.font = Some(family.into());
            props.font_cs = Some(family.into());
        }
        if let Some(family) = east_asian {
            props.font_ea = Some(family.into());
            props.font_ea_theme = None;
        }
    })
}

fn set_size(props: &mut CharProps, size: f32) {
    props.size_cs = Some(size);
    props.size = Some(size);
}

fn size(editor: &mut Session, args: &Value) -> CmdResult {
    let points = p::req_f32(args, "size")?;
    if !(1. ..=1638.).contains(&points) {
        return Err(CmdError::Params("Choose a size in the range 1–1638.".into()));
    }
    let half_points = (points * 2.).round();
    apply(editor, &|props| set_size(props, half_points / 2.))
}

fn grow(points: f32) -> f32 {
    SIZES.get(SIZES.partition_point(|size| *size <= points + 0.01)).copied().unwrap_or((points / 10.).floor() * 10. + 10.)
}

fn shrink(points: f32) -> f32 {
    let smaller_count = SIZES.partition_point(|size| *size < points - 0.01);
    smaller_count.checked_sub(1).map_or(1., |index| SIZES[index])
}

fn resize(editor: &mut Session, change: fn(f32) -> f32) -> CmdResult {
    let mut ranges: Vec<_> = columns(editor).collect();
    if ranges.is_empty() {
        ranges.extend(stream_range(editor, TextScope::WordAtCaret));
    }
    let resize_to = |props: &mut CharProps, old| set_size(props, change(old).clamp(1., 1638.));
    if ranges.is_empty() {
        let mut current = 12.;
        sample(editor, |run| {
            current = run.size;
            false
        });
        return apply(editor, &|props| resize_to(props, current));
    }
    let styles = Arc::clone(&editor.doc.styles);
    for (start, end) in ranges {
        for path in editor.doc.paths_between(&start, &end) {
            let paragraph = editor.doc.para_mut(start.story, &path)?;
            let selected = span(&start, &end, &path, paragraph.len());
            let style = paragraph.props.style.clone();
            let resize_run = |props: &mut CharProps| resize_to(props, styles.resolve_char(style.as_deref(), props).size);
            paragraph.format(selected.start, selected.end, &resize_run)?;
            if selected.start == 0 && selected.end == paragraph.len() {
                let linked_style = paragraph.mark.style.as_deref() == Some("Hyperlink");
                resize_run(&mut paragraph.mark);
                if paragraph.mark.link.take().is_some() && linked_style {
                    paragraph.mark.style = None;
                }
            }
        }
        if start == end {
            editor.doc.para_mut(start.story, &start.path)?.touch();
        }
    }
    sel_result(editor)
}

fn requested_color(args: &Value) -> Result<TextColor, CmdError> {
    TextColor::parse(p::req_str(args, "color")?).ok_or_else(|| CmdError::Params("Use an RRGGBB color or choose auto.".into()))
}

fn underline_color(editor: &mut Session, args: &Value) -> CmdResult {
    let color = match requested_color(args)? {
        TextColor(Some(rgb)) => Some(rgb),
        TextColor::Auto => None,
    };
    apply(editor, &|props| props.underline_color = color)
}

fn normalized_palette_name(input: &str) -> impl Iterator<Item = u8> + '_ {
    input.bytes().filter(|ch| !matches!(ch, b'-' | b' ' | b'%')).map(|ch| ch.to_ascii_lowercase())
}

fn read_highlight(name: &str) -> Result<Highlight, CmdError> {
    Highlight::ALL
        .into_iter()
        .find(|color| color.ooxml().eq_ignore_ascii_case(name) || normalized_palette_name(color.name()).eq(normalized_palette_name(name)))
        .ok_or_else(|| CmdError::Params(format!("unknown highlight colour `{name}`")))
}

fn highlight_matches(editor: &Session, expected: Highlight) -> bool {
    let expected = expected.rgb();
    let mut found = false;
    let mut scan = |para: &Paragraph, offsets: Range<usize>, include_mark: bool| {
        let mark = include_mark.then_some(&para.mark);
        mark.into_iter().chain(runs(para, offsets)).all(|props| {
            found = true;
            resolve(editor, Some(para), props).highlight == expected
        })
    };
    for (start, end) in columns(editor) {
        if let Some(para) = editor.doc.para_at(&start) {
            let include_mark = start == end || (start.off == 0 && end.off == para.len());
            if !scan(para, start.off..end.off, include_mark) {
                return false;
            }
        }
    }
    if found {
        return true;
    }
    if let Some((start, end)) = stream_range(editor, TextScope::Selection) {
        let mut checked = false;
        for path in editor.doc.paths_between(&start, &end) {
            if let Some(para) = editor.doc.para(start.story, &path) {
                let offsets = span(&start, &end, &path, para.len());
                let include_mark = offsets.start == 0 && offsets.end == para.len();
                let mark = include_mark.then_some(&para.mark);
                for props in mark.into_iter().chain(runs(para, offsets)) {
                    checked = true;
                    if resolve(editor, Some(para), props).highlight != expected {
                        return false;
                    }
                }
            }
        }
        if checked {
            return true;
        }
        let mut matching = true;
        sample(editor, |run| {
            matching = run.highlight == expected;
            matching
        });
        matching
    } else {
        resolve(editor, editor.doc.para_at(&editor.sel.drag.end), &editor.typing_props()).highlight == expected
    }
}

fn highlight(editor: &mut Session, args: &Value) -> CmdResult {
    let explicit = args.get("color").map(|_| p::req_str(args, "color").and_then(read_highlight)).transpose()?;
    let palette = explicit.unwrap_or(editor.last_highlight);
    let value = if explicit.is_none() && highlight_matches(editor, palette) { Highlight::None } else { palette };
    let result = format_text(editor, TextScope::Selection, &|props| props.highlight = Some(value))?;
    editor.last_highlight = palette;
    Ok(result)
}

fn emphasis(editor: &mut Session, args: &Value) -> CmdResult {
    let name = p::str(args, "mark").unwrap_or("dot");
    let selected = EmphasisMark::ALL
        .into_iter()
        .find(|item| item.ooxml().eq_ignore_ascii_case(name.trim()))
        .ok_or_else(|| CmdError::Params(format!("Choose none, dot, comma, circle or underDot in place of the emphasis mark `{name}`.")))?;
    apply(editor, &|props| props.emphasis = Some(selected))
}

#[derive(Clone, Copy)]
enum CaseMode {
    Upper,
    Lower,
    Title,
    Toggle,
    Sentence,
}

impl CaseMode {
    fn explicit(name: &str) -> Self {
        match name {
            "upper" => Self::Upper,
            "lower" => Self::Lower,
            "title" => Self::Title,
            "toggle" => Self::Toggle,
            _ => Self::Sentence,
        }
    }
}

fn visible_runs(paragraph: &Paragraph, selected: Range<usize>) -> impl Iterator<Item = (usize, &str, &CharProps)> {
    paragraph.run_ranges().filter_map(move |(offsets, props)| {
        let begin = offsets.start.max(selected.start);
        let end = offsets.end.min(selected.end);
        if props.del.is_some() || begin >= end {
            return None;
        }
        Some((begin, paragraph.text.get(begin..end)?, props))
    })
}

fn cycle_case(document: &Document, start: &Pos, end: &Pos, paths: &[skaf_docs_model::Path]) -> CaseMode {
    let (mut upper, mut lower) = (false, false);
    for path in paths {
        let Some(para) = document.para(start.story, path) else {
            continue;
        };
        for (_, text, _) in visible_runs(para, span(start, end, path, para.len())) {
            for ch in text.chars() {
                upper |= ch.is_uppercase();
                lower |= ch.is_lowercase();
                if upper && lower {
                    return CaseMode::Lower;
                }
            }
        }
    }
    if upper { CaseMode::Title } else { CaseMode::Upper }
}

struct CaseMapper {
    mode: CaseMode,
    capital: bool,
    previous: Option<char>,
}

impl CaseMapper {
    fn new(mode: CaseMode, paragraph_start: bool) -> Self {
        Self { mode, capital: matches!(mode, CaseMode::Title) || paragraph_start, previous: None }
    }

    fn write(&mut self, output: &mut String, ch: char, next: Option<char>, turkic: bool) {
        let upper = match self.mode {
            CaseMode::Upper => true,
            CaseMode::Lower => false,
            CaseMode::Toggle => !ch.is_uppercase(),
            CaseMode::Title | CaseMode::Sentence => {
                let capitalize = self.capital && ch.is_alphabetic();
                if capitalize {
                    self.capital = false;
                }
                let decimal = self.previous.is_some_and(|c| c.is_ascii_digit()) && next.is_some_and(|c| c.is_ascii_digit());
                self.capital |= match self.mode {
                    CaseMode::Title => ch.is_whitespace(),
                    _ => matches!(ch, '!' | '?') || ch == '.' && !decimal,
                };
                capitalize
            }
        };
        if upper && ch.is_ascii() && !(turkic && ch == 'i') {
            output.push(ch.to_ascii_uppercase());
        } else if upper && turkic {
            output.push_str(&upper_char(ch, true));
        } else if upper {
            output.extend(ch.to_uppercase());
        } else if ch == 'Σ' && self.previous.is_some_and(char::is_alphabetic) && !next.is_some_and(char::is_alphabetic) {
            output.push('ς');
        } else if ch.is_ascii() && !(turkic && ch == 'I') {
            output.push(ch.to_ascii_lowercase());
        } else if turkic {
            output.push_str(&lower_char(ch, true));
        } else {
            output.extend(ch.to_lowercase());
        }
        self.previous = Some(ch);
    }
}

struct CaseEdit {
    original: Range<usize>,
    replacement: String,
    tracked: bool,
}

impl CaseEdit {
    fn map_offset(&self, original: usize, adjusted: usize) -> usize {
        let removed = (original - self.original.start).min(self.original.len());
        let inserted = self.replacement.len() + if self.tracked { self.original.len() } else { 0 };
        adjusted.saturating_sub(removed).saturating_add(inserted)
    }
}

fn plan_case(editor: &Session, paragraph: &Paragraph, selected: Range<usize>, mode: CaseMode) -> Vec<CaseEdit> {
    let mut mapper = CaseMapper::new(mode, selected.start == 0);
    let mut ranges = visible_runs(paragraph, selected).peekable();
    let mut edits: Vec<CaseEdit> = Vec::new();
    let mut encoded = String::with_capacity(8);
    while let Some((base, text, props)) = ranges.next() {
        let run_start = edits.len();
        let language = resolve(editor, Some(paragraph), props).lang;
        let turkic = is_turkic(language.as_deref().or(editor.editing_lang.as_deref()));
        let own_insertion = props.ins.and_then(|id| editor.doc.revisions.get(id as usize)).is_some_and(|change| change.author == editor.author);
        let tracked = editor.doc.settings.track_changes && !own_insertion;
        let following = ranges.peek().and_then(|(_, text, _)| text.chars().next());
        let mut chars = text.char_indices().peekable();
        while let Some((offset, ch)) = chars.next() {
            let start = base + offset;
            let end = start + ch.len_utf8();
            let next = chars.peek().map(|(_, ch)| *ch).or(following);
            encoded.clear();
            mapper.write(&mut encoded, ch, next, turkic);
            if encoded.as_bytes() == &paragraph.text.as_bytes()[start..end] {
                continue;
            }
            if edits.len() > run_start
                && let Some(edit) = edits.last_mut()
                && edit.original.end == start
            {
                edit.original.end = end;
                edit.replacement.push_str(&encoded);
            } else {
                edits.push(CaseEdit { original: start..end, replacement: encoded.clone(), tracked });
            }
        }
    }
    edits
}

fn replace_case(paragraph: &mut Paragraph, change: CaseEdit, revisions: Option<(u32, u32)>) -> Result<(), CmdError> {
    let CaseEdit { original: range, replacement, tracked } = change;
    let (start, end) = (range.start, range.end);
    if tracked && let Some((deletion, insertion)) = revisions {
        let mut props = paragraph.props_of_char(start).clone();
        paragraph.format(start, end, &|props| props.del = Some(deletion))?;
        props.ins = Some(insertion);
        props.del = None;
        props.fmt_change = None;
        paragraph.insert_text(end, &replacement, &props)?;
    } else if replacement.len() == range.len() {
        if paragraph.text.get(range.clone()).is_some() {
            paragraph.text.replace_range(range, &replacement);
        }
    } else {
        let props = paragraph.props_of_char(start).clone();
        paragraph.delete(start, end)?;
        paragraph.insert_text(start, &replacement, &props)?;
    }
    Ok(())
}

fn change_case(editor: &mut Session, args: &Value) -> CmdResult {
    let Some((start, end)) = stream_range(editor, TextScope::WordAtCaret) else {
        return sel_result(editor);
    };
    if start == end {
        return sel_result(editor);
    }
    super::controls::check_edit(editor, &start, &end)?;
    let paths = editor.doc.paths_between(&start, &end);
    let mode = p::str(args, "mode").map_or_else(|| cycle_case(&editor.doc, &start, &end, &paths), CaseMode::explicit);

    for path in paths {
        let Some(paragraph) = editor.doc.para(start.story, &path) else {
            continue;
        };
        let plan = plan_case(editor, paragraph, span(&start, &end, &path, paragraph.len()), mode);
        if plan.is_empty() {
            continue;
        }
        let tracked = plan.iter().any(|change| change.tracked);
        let revisions = tracked.then(|| (super::new_revision(editor, RevisionKind::Delete), super::new_revision(editor, RevisionKind::Insert)));
        let relocated = [&editor.sel.drag.start, &editor.sel.drag.end].map(|position| {
            let offset = position.off;
            if position.story == start.story && position.path == path {
                plan.iter().take_while(|edit| edit.original.start < offset).fold(offset, |out, edit| edit.map_offset(offset, out))
            } else {
                offset
            }
        });
        let paragraph = editor.doc.para_mut(start.story, &path)?;
        for change in plan.into_iter().rev() {
            replace_case(paragraph, change, revisions)?;
        }
        paragraph.touch();
        [editor.sel.drag.start.off, editor.sel.drag.end.off] = relocated;
    }
    sel_result(editor)
}

fn clear(editor: &mut Session, _: &Value) -> CmdResult {
    let selected = stream_range(editor, TextScope::WordAtCaret);
    let (start, end) = if let Some((start, end)) = selected {
        editor.doc.format_range(&start, &end, &|props| *props = props.cleared())?;
        (start, end)
    } else {
        editor.pending = Some(CharProps::default());
        let caret = editor.sel.drag.end.clone();
        (caret.clone(), caret)
    };
    editor.doc.format_paragraphs(&start, &end, &|props| *props = Default::default())?;
    sel_result(editor)
}

fn reset_char(editor: &mut Session, _: &Value) -> CmdResult {
    if let Some((start, end)) = stream_range(editor, TextScope::WordAtCaret) {
        editor.doc.format_range(&start, &end, &|props| {
            let previous = props.style.take();
            *props = props.cleared();
            props.style = previous;
        })?;
    } else {
        editor.pending = Some(CharProps::default());
    }
    sel_result(editor)
}

fn char_style(editor: &mut Session, args: &Value) -> CmdResult {
    let requested = p::req_str(args, "style")?;
    let Some(style) = editor.doc.styles.find(requested) else {
        return Err(CmdError::Params(format!("no style `{requested}`")));
    };
    let id = style.id.clone();
    apply(editor, &|props| props.style = Some(id.clone()))
}

fn set(editor: &mut Session, args: &Value) -> CmdResult {
    let delta = p::props::<CharProps>(args, "props")?.ok_or_else(|| CmdError::Params("Supply the properties in `props`.".into()))?;
    let effective = CharProps {
        bold_cs: delta.bold_cs.or(delta.bold),
        italic_cs: delta.italic_cs.or(delta.italic),
        size_cs: delta.size_cs.or(delta.size),
        ..delta
    };
    apply(editor, &|props| props.overlay(&effective))
}

pub(crate) struct StateCache {
    document: u64,
    revision: u64,
    font_generation: u64,
    selection: Selection,
    pending: Option<CharProps>,
    pending_at: Option<Pos>,
    columns: Option<ColumnBlock>,
    math: Option<MathEdit>,
    response: Arc<Value>,
}

impl StateCache {
    pub(crate) fn rev(&self) -> u64 {
        self.revision
    }

    fn matches(&self, editor: &Session, font_generation: u64) -> bool {
        self.document == editor.document_id()
            && self.revision == editor.rev()
            && self.font_generation == font_generation
            && self.selection == editor.sel
            && self.pending == editor.pending
            && self.pending_at == editor.pending_at
            && self.columns == editor.column
            && self.math == editor.math
    }
}

/// Return the ribbon state shared by calls for the same editor inputs.
pub fn cached_state(editor: &Session) -> Arc<Value> {
    let generation = skaf_docs_fonts::FontDb::global().generation();
    let hit = |entry: &StateCache| entry.matches(editor, generation);
    {
        let cache = editor.format_state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(entry) = cache.as_ref().filter(|entry| hit(entry)) {
            return Arc::clone(&entry.response);
        }
    }

    // Release the lock before consulting other services, including the font database.
    let response = Arc::new(compute_state(editor));
    let mut cache = editor.format_state.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(entry) = cache.as_ref().filter(|entry| hit(entry)) {
        return Arc::clone(&entry.response);
    }
    *cache = Some(StateCache {
        document: editor.document_id(),
        revision: editor.rev(),
        font_generation: generation,
        selection: editor.sel.clone(),
        pending: editor.pending.clone(),
        pending_at: editor.pending_at.clone(),
        columns: editor.column.clone(),
        math: editor.math.clone(),
        response: Arc::clone(&response),
    });
    response
}

pub fn state(editor: &Session) -> Value {
    cached_state(editor).as_ref().clone()
}

#[derive(Default)]
enum Common<T> {
    #[default]
    Empty,
    Same(T),
    Mixed,
}

impl<T: Clone + PartialEq> Common<T> {
    fn observe(&mut self, next: &T) {
        match self {
            Self::Empty => *self = Self::Same(next.clone()),
            Self::Same(value) if value != next => *self = Self::Mixed,
            _ => {}
        }
    }

    fn value(self) -> Option<T> {
        match self {
            Self::Same(value) => Some(value),
            _ => None,
        }
    }
}

fn color_name(color: TextColor) -> String {
    match color {
        TextColor::Auto => String::from("auto"),
        TextColor(Some(rgb)) => rgb.hex(),
    }
}

fn compute_state(editor: &Session) -> Value {
    let [mut font, mut eastern, mut lang] = std::array::from_fn::<_, 3, _>(|_| Common::<Option<String>>::default());
    let [mut size, mut spacing, mut kern] = std::array::from_fn::<_, 3, _>(|_| Common::<f32>::default());
    let [mut underline_color, mut shade, mut highlight] = std::array::from_fn::<_, 3, _>(|_| Common::<Option<Rgb>>::default());
    let mut color = Common::default();
    let mut emphasis = Common::default();
    let mut themes = HashMap::new();
    let mut named_eastern = false;
    let mut switches = [true; 11];
    sample(editor, |run| {
        let east = if let Some(slot) = run.font_ea_theme {
            let named = themes.entry(slot).or_insert_with(|| skaf_docs_layout::para::east_asian_font(&editor.doc, &run).map(str::to_owned));
            named_eastern |= named.is_some();
            named.clone().or_else(|| Some(run.font.clone()))
        } else {
            named_eastern |= run.font_ea.as_deref().is_some_and(|name| !name.trim().is_empty());
            run.font_ea.clone()
        };
        eastern.observe(&east);
        for (common, value) in [(&mut size, run.size), (&mut spacing, run.spacing), (&mut kern, run.kern)] {
            common.observe(&value);
        }
        for (common, value) in [(&mut underline_color, run.underline_color), (&mut shade, run.shading), (&mut highlight, run.highlight)] {
            common.observe(&value);
        }
        color.observe(&run.color);
        emphasis.observe(&run.emphasis.ooxml());
        lang.observe(&run.lang);
        for (all, active) in switches.iter_mut().zip([
            drawn_bold(&run),
            drawn_italic(&run),
            run.underline != Underline::None,
            run.strike,
            run.border.is_some(),
            run.vert_align == VertAlign::Subscript,
            run.vert_align == VertAlign::Superscript,
            run.small_caps,
            run.caps,
            run.hidden,
            run.no_proof,
        ]) {
            *all &= active;
        }
        font.observe(&Some(run.font));
        true
    });
    let [bold, italic, underline, strike, border, subscript, superscript, small_caps, caps, hidden, no_proof] = switches;
    let bold = editor.math.as_ref().map_or(bold, |math| super::equation::bold_shown(editor, math));
    let font = font.value().flatten();
    let eastern = eastern.value().flatten();
    let shown_as = font.as_deref().and_then(|name| super::font::shown_as(&editor.doc, name));
    let framed = framed_story(editor).map(|story| editor.doc.start_of(story));
    let position = framed.as_ref().unwrap_or(&editor.sel.drag.end);
    let style = editor.doc.para_at(position).and_then(|para| para.props.style.as_deref()).unwrap_or("Normal");
    let style_name = editor.doc.styles.get(style).map_or(style, |style| &style.name);
    json!({
        "font": font,
        "fontShownAs": shown_as,
        "fontEastAsia": eastern,
        "namedEastAsianFont": eastern.is_some() && named_eastern,
        "size": size.value(),
        "bold": bold,
        "italic": italic,
        "underline": underline,
        "underlineColor": underline_color.value().map(|value| value.map_or_else(|| String::from("auto"), |rgb| rgb.hex())),
        "shading": shade.value().flatten().map(|rgb| rgb.hex()),
        "strike": strike,
        "border": border,
        "subscript": subscript,
        "superscript": superscript,
        "smallCaps": small_caps,
        "caps": caps,
        "hidden": hidden,
        "spacing": spacing.value(),
        "emphasisMark": emphasis.value(),
        "kern": kern.value(),
        "color": color.value().map(color_name),
        "highlight": highlight.value().flatten().map(|rgb| rgb.hex()),
        "style": style,
        "styleName": style_name,
        "lang": lang.value().flatten(),
        "noProof": no_proof,
    })
}

/// Return the common highlight, or no result when the sampled formatting is mixed.
pub fn uniform_highlight(editor: &Session) -> Option<Option<Rgb>> {
    let mut result = Common::default();
    sample(editor, |run| {
        result.observe(&run.highlight);
        !matches!(result, Common::Mixed)
    });
    result.value()
}

#[derive(Clone, Debug, PartialEq)]
pub struct EncloseTarget<Text = String> {
    pub range: Selection,
    pub text: Text,
    pub props: CharProps,
    pub current: Option<Enclosure>,
}

impl<Text: Into<String>> EncloseTarget<Text> {
    fn owned(self) -> EncloseTarget {
        let Self { range, text, props, current } = self;
        EncloseTarget { range, text: text.into(), props, current }
    }
}

pub fn enclose_target(editor: &Session) -> Result<EncloseTarget, CmdError> {
    enclose_preview(editor).map(EncloseTarget::owned)
}

fn enclose_preview(editor: &Session) -> Result<EncloseTarget<std::borrow::Cow<'_, str>>, CmdError> {
    let (start, end) = editor.sel.ordered_refs();
    if (start.story, &start.path) != (end.story, &end.path) {
        return Err(CmdError::Failed("Keep the character selection inside one paragraph.".into()));
    }
    let paragraph = editor.doc.para_at(start).ok_or_else(|| CmdError::Failed("Make the selection inside a paragraph.".into()))?;
    let field = |at: usize| {
        let InlineObject::Field { instr, .. } = paragraph.object_at(at)? else {
            return None;
        };
        let enclosure = Enclosure::parse(instr)?;
        let mut from = start.clone();
        let mut to = start.clone();
        from.off = at;
        to.off = at + OBJ.len_utf8();
        let props = paragraph.props_at(to.off).clone();
        Some(EncloseTarget {
            range: Selection::new(from, to),
            props,
            text: std::borrow::Cow::Owned(enclosure.text.clone()),
            current: Some(enclosure),
        })
    };
    if start == end {
        let previous = start.off.checked_sub(OBJ.len_utf8()).and_then(field);
        return previous.or_else(|| field(start.off)).ok_or_else(|| CmdError::Failed("Select the characters before enclosing them.".into()));
    }
    let text = paragraph.text.get(start.off..end.off).ok_or_else(|| CmdError::Failed("Choose a valid selection range.".into()))?;
    if text.starts_with(OBJ)
        && text.len() == OBJ.len_utf8()
        && let Some(target) = field(start.off)
    {
        return Ok(target);
    }
    if !eq::fits_enclosure(text) {
        return Err(CmdError::Failed("Choose one full-width character or no more than two half-width characters.".into()));
    }
    let first_end = start.off + text.chars().next().map_or(0, char::len_utf8);
    Ok(EncloseTarget {
        range: Selection::new(start.clone(), end.clone()),
        text: text.into(),
        props: paragraph.props_at(first_end).clone(),
        current: None,
    })
}

fn enclose(editor: &mut Session, args: &Value) -> CmdResult {
    let Some(shape) = args.get("shape") else {
        return Err(CmdError::Params("Choose circle, square, triangle or diamond for `shape`, or pass null to remove it.".into()));
    };
    let shape = if shape.is_null() {
        None
    } else {
        let parsed = shape
            .as_str()
            .and_then(EncloseShape::parse)
            .ok_or_else(|| CmdError::Params("Choose circle, square, triangle, diamond or null for shape.".into()))?;
        Some(parsed)
    };
    let style = p::str(args, "style")
        .map(|name| EncloseStyle::parse(name).ok_or_else(|| CmdError::Params("Choose shrink or enlarge for style.".into())))
        .transpose()?;
    let typed = p::str(args, "text").filter(|_| shape.is_some());
    if typed.is_some_and(|text| !eq::fits_enclosure(text)) {
        return Err(CmdError::Params("Provide one full-width character or at most two half-width characters in text.".into()));
    }

    let mut target = enclose_target(editor).or_else(|cause| {
        if typed.is_some() && editor.sel.is_collapsed() {
            let caret = editor.sel.drag.end.clone();
            Ok(EncloseTarget { range: Selection::caret(caret), text: String::new(), props: editor.typing_props(), current: None })
        } else {
            Err(cause)
        }
    })?;
    if let Some(text) = typed {
        text.clone_into(&mut target.text);
    }
    if shape.is_none() && target.current.is_none() {
        return Err(CmdError::Failed("The selection has no enclosed characters.".into()));
    }

    editor.sel = Selection::new(target.range.drag.start, target.range.drag.end);
    let at = super::delete_selection(editor)?;
    let after = if let Some(shape) = shape {
        let style = style.or_else(|| target.current.as_ref().map(Enclosure::style)).unwrap_or_default();
        let enclosure = Enclosure::new(shape, style, target.text);
        let object =
            InlineObject::Field { instr: enclosure.instr(), result: enclosure.text, locked: false, dirty: false, code: false, form: String::new() };
        editor.doc.insert_object(&at, object, &target.props)?
    } else {
        editor.doc.insert_text(&at, &target.text, &target.props)?
    };
    editor.sel = Selection::new(at, after);
    sel_result(editor)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn converted(source: &str, mode: CaseMode, paragraph_start: bool) -> String {
        let mut output = String::new();
        let mut mapper = CaseMapper::new(mode, paragraph_start);
        let mut letters = source.chars().peekable();
        while let Some(letter) = letters.next() {
            mapper.write(&mut output, letter, letters.peek().copied(), false);
        }
        output
    }

    #[test]
    fn case_mapping_retains_decimal_boundaries_and_unicode_expansions() {
        use CaseMode::*;
        for (mode, paragraph_start, original, expected) in [
            (Sentence, true, "red kite. again", "Red kite. Again"),
            (Sentence, true, "two 1.25 and 9.1 pears.", "Two 1.25 and 9.1 pears."),
            (Sentence, true, "use 3.5. next", "Use 3.5. Next"),
            (Title, true, "one EXAMPLE", "One Example"),
            (Title, false, "middle WORD", "Middle Word"),
            (Toggle, true, "Quick", "qUICK"),
            (Upper, true, "gruß", "GRUSS"),
            (Lower, true, "ΝΟΜΟΣ ΚΟΣΜΟΣ", "νομος κοσμος"),
        ] {
            assert_eq!(converted(original, mode, paragraph_start), expected);
        }
    }

    #[test]
    fn ribbon_cache_reuses_the_arc_and_updates_for_text_pending_format_and_selection() {
        let mut editor = Session::new(Document::new());
        let mut old = cached_state(&editor);
        for (command, args, bold) in [
            ("text.insert", json!({ "text": "alpha beta" }), false),
            ("format.bold", json!({}), true),
            ("select.text", json!({ "text": "alpha" }), false),
        ] {
            assert!(Arc::ptr_eq(&old, &cached_state(&editor)));
            editor.run(command, &args).unwrap();
            let state = cached_state(&editor);
            assert!(!Arc::ptr_eq(&old, &state));
            assert_eq!(state["bold"], bold);
            old = state;
        }
        assert!(Arc::ptr_eq(&old, &cached_state(&editor)));
    }
}
