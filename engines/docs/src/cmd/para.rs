//! Registry for paragraph, outline, list, and style commands.

mod exam_choices;
mod format;
mod lists;
mod outline;
mod styles;
mod tabs_borders;
mod tools;

use std::sync::Arc;

use document::{
    numbering::ListKind,
    props::{Align, Border, BorderStyle, Borders, LineSpacing, NumRef, ParaProps, Rgb, TabAlign, TabLeader, TabStop},
    styles::{Style, StyleKind},
};
use serde_json::{Value, json};

use crate::{CmdError, CmdResult, CommandSpec, Session, cmd::sel_result, p};

pub(super) use self::format::drop_direct_indents;
pub(crate) use self::outline::{ensure_builtin_style, ensure_heading_style, set_heading};
use self::{
    format::{align, asian_typography, cancel_line_spacing, cur, direction, line_spacing, set_align, set_line_spacing, set_props, tog},
    lists::{continue_numbering, list, restart_numbering},
    outline::{move_paras, outline_step, sort},
    styles::{
        apply_paragraph_style, apply_style, apply_styles, create_style, delete_style, modify_style, select_style, set_visibility, style_id,
        update_to_match,
    },
    tabs_borders::{borders, tabs},
    tools::{
        blank_between, convert_breaks, indent_to_spaces, remove_blank, remove_extra_spaces, remove_line_breaks, separate_paragraphs,
        spaces_to_indent, trim_leading,
    },
};
pub use self::{
    format::{cur as selection_para, fmt, indent, outdent},
    lists::{ListButtons, list_buttons, manage_list, touch_all},
    tabs_borders::border_sides,
};

const HOME: &str = "Home › Paragraph";
const STYLES: &str = "Home › Styles";
const SETTINGS: &str = "Home › Paragraph › Paragraph";
const LINE_SPACING: &str = "Home › Paragraph › Line Spacing";
const LAYOUT: &str = "Layout › Paragraph";
const TOOLS: &str = "Home › Paragraph › Paragraph Tools";
const PAGE_FLOW: &str = "Home › Paragraph › Line and Page Breaks";
const BATCH_SCOPE: &str = r#"Set the optional "scope" to selection for the selected range or all for the entire document."#;

pub fn specs() -> Vec<CommandSpec> {
    use CommandSpec as Command;

    vec![
        Command::new("para.alignLeft", "Flush left", HOME, |s, _| align(s, Align::Left)).key("Mod+L"),
        Command::new("para.alignCenter", "Center paragraph", HOME, |s, _| align(s, Align::Center)).key("Mod+E"),
        Command::new("para.alignRight", "Flush right", HOME, |s, _| align(s, Align::Right)).key("Mod+R"),
        Command::new("para.justify", "Align both margins", HOME, |s, _| align(s, Align::Justify)).key("Mod+J"),
        Command::new("para.distribute", "Space characters evenly", HOME, |s, _| align(s, Align::Distribute)).key("Mod+Shift+J"),
        Command::new("para.align", "Alignment", HOME, explicit_alignment)
        .params(r#"{"value": "left|center|right|justify|distribute (relative to the page edges) | start|end (relative to the flow of text)"}"#),
        Command::new("para.rtl", "Set right-to-left flow", HOME, |s, v| direction(s, v, true))
            .params(r#"{"value"?: bool (set false for left-to-right flow)}"#),
        Command::new("para.ltr", "Set left-to-right flow", HOME, |s, v| direction(s, v, false))
            .params(r#"{"value"?: bool (set false for right-to-left flow)}"#),
        Command::new("para.indent", "Increase paragraph indent", HOME, indent).key("Mod+M"),
        Command::new("para.outdent", "Decrease paragraph indent", HOME, outdent).key("Mod+Shift+M"),
        Command::new("para.hangingIndent", "Indent following lines", SETTINGS, |s, _| hanging(s, true))
        .key("Mod+T"),
        Command::new("para.removeHanging", "Reduce Hanging Indent", SETTINGS, |s, _| hanging(s, false))
        .key("Mod+Shift+T"),
        Command::new("para.indents", "Indents", LAYOUT, set_indents)
        .params(r#"{"left"?: pt, "right"?: pt, "firstLine"?: pt (negative for a hanging indent), "list"?: {"num": integer, "level": 0-8} (apply to matching list items in the active story)}"#),
        Command::new("para.lineSpacing", "Spacing Within and Between Paragraphs", HOME, line_spacing)
            .params(r#"{"value": number (factor applied to line height) } | {"atLeast": pt} | {"exactly": pt}"#),
        Command::new("para.single", "Single Spacing", LINE_SPACING, |s, _| set_line_spacing(s, LineSpacing::Multiple(1.0))).key("Mod+1"),
        Command::new("para.double", "Double Spacing", LINE_SPACING, |s, _| set_line_spacing(s, LineSpacing::Multiple(2.0))).key("Mod+2"),
        Command::new("para.oneAndHalf", "1.5 Line Spacing", LINE_SPACING, |s, _| set_line_spacing(s, LineSpacing::Multiple(1.5))).key("Mod+5"),
        Command::new("para.spacing", "Paragraph Spacing", LAYOUT, set_spacing)
        .params(r#"{"before"?: pt, "after"?: pt, "beforeAuto"?: bool, "afterAuto"?: bool (use 14 points for automatic web spacing)}"#),
        Command::new("para.addSpaceBefore", "Add Spacing Before the Paragraph", LINE_SPACING, |s, _| toggle_spacing(s, true))
        .key("Mod+0"),
        Command::new("para.removeSpaceAfter", "Clear Spacing After the Paragraph", LINE_SPACING, |s, _| toggle_spacing(s, false)),


        Command::new("para.reset", "Clear Paragraph Overrides", HOME, reset)
        .key(super::mac_or("Ctrl+Q", "Mod+Q")),
        Command::new("para.style", "Apply Style", STYLES, apply_style).params(r#"{"style": string (supply a style ID or display name)}"#),
        Command::new("para.normal", "Normal Style", STYLES, |s, _| apply_paragraph_style(s, "Normal")).key("Mod+Shift+N"),
        Command::new("para.heading1", "Apply heading level 1", STYLES, |s, _| apply_paragraph_style(s, "Heading1")).key("Mod+Alt+1"),
        Command::new("para.heading2", "Apply heading level 2", STYLES, |s, _| apply_paragraph_style(s, "Heading2")).key("Mod+Alt+2"),
        Command::new("para.heading3", "Apply heading level 3", STYLES, |s, _| apply_paragraph_style(s, "Heading3")).key("Mod+Alt+3"),
        Command::new("para.bullets", "Start bulleted list", HOME, |s, v| list(s, v, ListKind::Bullet)).params(r#"The optional "kind" accepts bullet or a single character. Use "off" to remove bullets."#).key("Mod+Shift+L"),
        Command::new("para.numbering", "Start numbered list", HOME, |s, v| list(s, v, ListKind::Numbered))
            .params(r#"For "kind", choose numbered, numberedParen, outline, upperLetter, lowerLetter, lowerLetterDot or lowerRoman. Use "off" to stop numbering. Both settings are optional."#),
        Command::new("para.multilevel", "Apply list hierarchy", HOME, |s, v| list(s, v, ListKind::Legal)).params(r#"Optionally choose legal or outline for the multilevel list "kind"."#),
        Command::new("para.listLevel", "Choose list depth", "Home › Paragraph › Bullets", set_list_level)
        .params(r#"{"level": 0-8}"#),
        Command::new("para.restartNumbering", "Restart at 1", "Home › Paragraph › Numbering", restart_numbering),
        Command::new("para.continueNumbering", "Continue Numbering", "Home › Paragraph › Numbering", continue_numbering),
        Command::new("para.moveUp", "Shift paragraph up", HOME, |s, _| move_paras(s, true))
            .key(if cfg!(target_os = "macos") { "Ctrl+Shift+Up" } else { "Alt+Shift+Up" }),
        Command::new("para.moveDown", "Shift paragraph down", HOME, |s, _| move_paras(s, false))
            .key(if cfg!(target_os = "macos") { "Ctrl+Shift+Down" } else { "Alt+Shift+Down" }),
        Command::new("para.promote", "Raise list level", HOME, |s, _| outline_step(s, true))
            .key(if cfg!(target_os = "macos") { "Ctrl+Shift+Left" } else { "Alt+Shift+Left" }),
        Command::new("para.demote", "Lower list level", HOME, |s, _| outline_step(s, false))
            .key(if cfg!(target_os = "macos") { "Ctrl+Shift+Right" } else { "Alt+Shift+Right" }),
        Command::new("para.shading", "Set paragraph background", HOME, shade)
        .params(
            r#"{"color": "RRGGBB" | null, "paragraph"?: bool} (apply to highlighted text within a paragraph or to selected table cells for a wider selection. Set paragraph to true to shade entire paragraphs)"#,
        ),
        Command::new("para.borders", "Set paragraph borders", HOME, borders).params(
            r#"{"kind": "bottom|top|left|right|none|all|outside|inside|horizontalLine", "width"?: pt, "color"?: "RRGGBB", "style"?: "single|double|dotted|dashed|thick|triple|dotDash|wave", "sides"?: Sides} where Sides = {"top"|"left"|"bottom"|"right"|"between": {"style"?, "width"?: pt, "color"?: "RRGGBB"} | null}: exactly these sides (disable the remaining options), instead of `kind` (for a selection of complete cells, apply the border around the selection as a unit)"#,
        ),
        Command::new("para.sort", "Sort paragraphs", HOME, sort).params(r#"{"descending"?: bool}"#),
        Command::new("para.keepNext", "Keep with following paragraph", PAGE_FLOW, |s, v| tog(s, v, |p| p.keep_next, |p, b| p.keep_next = Some(b)))
            .params(r#"{"value"?: bool}"#),
        Command::new("para.keepLines", "Keep paragraph together", PAGE_FLOW, |s, v| tog(s, v, |p| p.keep_lines, |p, b| p.keep_lines = Some(b)))
            .params(r#"{"value"?: bool}"#),
        Command::new("para.pageBreakBefore", "Start on a new page", PAGE_FLOW, |s, v| tog(s, v, |c| c.page_break_before, |c, on| c.page_break_before = Some(on)))
        .params(r#"{"value"?: bool}"#),
        Command::new("para.widowControl", "Prevent isolated lines", PAGE_FLOW, |s, v| tog(s, v, |c| c.widow_control, |c, on| c.widow_control = Some(on)))
        .params(r#"{"value"?: bool}"#),
        Command::new("para.asianTypography", "East Asian line settings", "Home › Paragraph › Asian Typography", asian_typography).params(
            r#"{"kinsoku"?: bool (respect East Asian restrictions on where lines can break), "wordWrap"?: bool (allow breaks within Latin words when false), "overflowPunct"?: bool (let punctuation extend into the margin), "topLinePunct"?: bool (tighten punctuation on the leading edge), "autoSpaceDE"?: bool (insert spacing where Latin and Asian scripts meet), "autoSpaceDN"?: bool (separate numbers from Asian scripts)} — read the resulting flags at the insertion point. Only supplied flags change"#,
        ),
        Command::new("para.tabs", "Configure tab stops", SETTINGS, tabs).params(
            r#"{"tabs"?: [TabStop] (overwrite explicit tab positions), "set"?: [TabStop], "clear"?: [pt], "clearAll"?: bool, "default"?: pt} where TabStop = {"pos": pt, "align"?: "left|center|right|decimal|bar", "leader"?: "none|dot|hyphen|underscore|middleDot"}"#,
        ),
        Command::new("para.outlineLevel", "Assign outline level", SETTINGS, set_outline_level),
        Command::new("para.set", "Apply Paragraph Formatting", SETTINGS, set_props).params(
            r#"{"props": ParaProps, "onPage"?: {"align"?: "left|center|right|justify|distribute", "left"?: pt, "right"?: pt} (use physical page coordinates. Skaf applies props before resolving each paragraph’s leading edge)}"#,
        ),
        Command::new("para.dialog", "Paragraph Settings", HOME, open_paragraph)
        .pure(),
        Command::new("styles.create", "Create style from text", STYLES, create_style).params(r#"Name the style with "name". Optionally set the parent style in "basedOn" or enable "fromSelection" to use the selected formatting. Use "chr" to override character properties."#),
        Command::new("styles.modify", "Edit named style", STYLES, modify_style).params(r#"{"style": string, "chr"?: CharProps, "para"?: ParaProps (spell property names in camelCase. Examples include pageBreakBefore and spaceBefore in points), "name"?: string, "next"?: string}"#),
        Command::new("styles.updateToMatch", "Apply Selection Formatting to Style", STYLES, update_to_match).params(r#"{"style"?: string}"#),
        Command::new("styles.delete", "Remove named style", STYLES, delete_style).params(r#"{"style": string (identify a custom style by ID or display name)}"#),
        Command::new("styles.manage", "Organize styles", STYLES, manage_styles)
        .params(r#"Optional "sort" accepts recommended or alphabetical. Each result has id, name, type, builtIn, inGallery, hidden, basedOn, priority and format. Types include paragraph, character, linked and table."#)
        .pure(),
        Command::new("styles.setVisibility", "Show or Hide Style", STYLES, set_visibility)
            .params(r#"{"style": string, "gallery"?: bool (include in the style gallery via w:qFormat), "hidden"?: bool (apply w:semiHidden to omit this style from lists)}"#),
        Command::new("styles.list", "Styles", STYLES, list_styles)
        .pure(),
        Command::new("select.style", "Select all text with this style", STYLES, select_style)
            .params(r#"{"style": string (supply a style ID or display name in the active story)}"#)
            .pure(),
        Command::new("styles.pane", "Show style list", STYLES, toggle_styles_pane)
        .key("Mod+Alt+Shift+S")
        .pure(),
        Command::new("styles.apply", "Apply named style", STYLES, apply_styles)
            .params(r#"{"style"?: string (supply a style ID or display name)}"#)
            // Leave Shift-Command-S assigned to Save As on the Mac.
            .key(super::non_mac("Mod+Shift+S"))
            .pure(),
        Command::new("styles.addToGallery", "Add to Style Gallery", STYLES, add_gallery)
        .params(r#"{"style": string (supply a style ID or display name), "value"?: bool (enabled by default)}"#),


        Command::new("para.previewExamChoices", "Preview answer choice formatting", TOOLS, exam_choices::preview)
            .params(r#"{"scope"?: "selection"|"all"|"manual", "layout"?: "auto"|"stacked"|"columns", "columns"?: 2|3|4, "only"?: integer}"#).pure(),
        Command::new("para.formatExamChoices", "Format Answer Choices", TOOLS, exam_choices::apply)
            .params(r#"{"scope"?: "selection"|"all"|"manual", "layout"?: "auto"|"stacked"|"columns", "columns"?: 2|3|4, "only"?: integer, "revision": string, "selection"?: Selection, "excluded"?: [integer]}"#),
        Command::new("para.goToExamChoice", "Go to exam question", TOOLS, exam_choices::go_to)
            .params(r#"{"id": integer, "revision": string}"#).pure(),
        Command::new("para.convertBreaks", "Turn Line Breaks into Paragraph Breaks", TOOLS, convert_breaks)
            .params(BATCH_SCOPE),
        Command::new("para.blankBetween", "Add Empty Paragraphs Between", TOOLS, blank_between)
            .params(r#"{"scope"?: "selection|all", "after"?: bool (include a gap after the final paragraph)}"#),
        Command::new("para.separateParagraphs", "Separate Paragraphs", TOOLS, separate_paragraphs)
            .params(BATCH_SCOPE),
        Command::new("para.removeBlank", "Delete Blank Paragraphs", TOOLS, remove_blank)
            .params(BATCH_SCOPE),
        Command::new("para.trimLeadingSpaces", "Remove Leading Spaces", TOOLS, trim_leading)
            .params(BATCH_SCOPE),
        Command::new("para.removeExtraSpaces", "Remove Extra Spaces", TOOLS, remove_extra_spaces)
            .params(BATCH_SCOPE),
        Command::new("para.spacesToIndent", "Replace Leading Spaces with Indents", TOOLS, spaces_to_indent)
            .params(BATCH_SCOPE),
        Command::new("para.indentToSpaces", "Replace Indents with Leading Spaces", TOOLS, indent_to_spaces)
            .params(BATCH_SCOPE),
        Command::new("para.removeLineBreaks", "Remove Line Breaks", TOOLS, remove_line_breaks)
            .params(BATCH_SCOPE),
    ]
}

fn explicit_alignment(session: &mut Session, request: &Value) -> CmdResult {
    let name = p::req_str(request, "value")?;
    let physical = match name {
        "left" => Align::Left,
        "center" => Align::Center,
        "right" => Align::Right,
        "justify" | "both" => Align::Justify,
        "distribute" => Align::Distribute,
        "start" | "end" => {
            let align = if name == "start" { Align::Left } else { Align::Right };
            return fmt(session, &|props| props.align = Some(align));
        }
        invalid => return Err(CmdError::Params(format!("unknown alignment `{invalid}`"))),
    };
    set_align(session, physical)
}

fn hanging(session: &mut Session, increase: bool) -> CmdResult {
    fmt(session, &|props| {
        let left = props.indent_left.unwrap_or(0.);
        let (first, margin) = if increase { (-36., left + 36.) } else { (0., (left - 36.).max(0.)) };
        (props.indent_first, props.indent_left) = (Some(first), Some(margin));
        props.cancel_char_indents(true, false, true);
    })
}

fn set_indents(session: &mut Session, request: &Value) -> CmdResult {
    let sizes = ["left", "right", "firstLine"].map(|key| p::f32(request, key).map(|points| points.clamp(-1584., 1584.)));
    let apply = |props: &mut ParaProps| {
        let slots = [&mut props.indent_left, &mut props.indent_right, &mut props.indent_first];
        for (&value, dest) in sizes.iter().zip(slots) {
            *dest = value.or(*dest);
        }
        let [left, right, first] = sizes.map(|value| value.is_some());
        props.cancel_char_indents(left, right, first);
    };
    let Some(list) = request.get("list") else { return fmt(session, &apply) };
    let list: NumRef = serde_json::from_value(list.clone()).map_err(|_| CmdError::Params("Choose a valid list and level.".into()))?;
    if session.doc.numbering.level(list.num(), list.level()).is_none() {
        return Err(CmdError::Params("Choose a valid list and level.".into()));
    }
    let story = session.story();
    let doc = &session.doc;
    let mut targets = Vec::new();
    doc.visit_paragraphs(story, |route, paragraph| {
        let path = document::Path(route.to_vec());
        let numbering = paragraph.props.numbering.or_else(|| format::resolved(doc, story, &path, &paragraph.props).numbering);
        if numbering == Some(list) {
            targets.push(path);
        }
    });
    format::fmt_paths(session, targets, &apply)
}

fn set_spacing(session: &mut Session, request: &Value) -> CmdResult {
    let current = cur(session);
    let points = ["before", "after"].map(|name| p::f32(request, name).map(|amount| amount.clamp(0., 1584.)));
    let flags = [
        p::bool(request, "beforeAuto").or((points[0].is_some() && current.before_auto).then_some(false)),
        p::bool(request, "afterAuto").or((points[1].is_some() && current.after_auto).then_some(false)),
    ];
    fmt(session, &|props| {
        props.space_before = points[0].or(props.space_before);
        props.space_after = points[1].or(props.space_after);
        props.space_before_auto = flags[0].or(props.space_before_auto);
        props.space_after_auto = flags[1].or(props.space_after_auto);
    })?;
    cancel_line_spacing(session, points[0].is_some(), points[1].is_some())
}

fn toggle_spacing(session: &mut Session, leading: bool) -> CmdResult {
    let current = cur(session);
    fmt(session, &|props| {
        if leading {
            props.space_before = Some(if current.space_before > 0. { 0. } else { 12. });
            if current.before_auto {
                props.space_before_auto = Some(false);
            }
        } else {
            props.space_after = Some(if current.space_after > 0. { 0. } else { 8. });
            if current.after_auto {
                props.space_after_auto = Some(false);
            }
        }
    })?;
    cancel_line_spacing(session, leading, !leading)
}

fn reset(session: &mut Session, _: &Value) -> CmdResult {
    fmt(session, &|current| {
        let previous = std::mem::take(current);
        current.style = previous.style;
        current.numbering = previous.numbering;
        current.drop_cap = previous.drop_cap;
        current.drop_cap_margin = previous.drop_cap_margin;
        current.drop_cap_distance = previous.drop_cap_distance;
        current.drop_cap_font = previous.drop_cap_font;
    })
}

fn set_list_level(session: &mut Session, request: &Value) -> CmdResult {
    let level = p::u64(request, "level").unwrap_or(0).min(8) as u8;
    fmt(session, &|props| {
        if let Some(item) = props.numbering.as_mut()
            && item.level() != level
        {
            item.set_level(level);
            drop_direct_indents(props);
        }
    })
}

fn shade(session: &mut Session, request: &Value) -> CmdResult {
    let color = p::str(request, "color").and_then(Rgb::parse);
    let paragraph_only = p::bool(request, "paragraph") == Some(true);
    if !paragraph_only {
        if shades_text(session) {
            return super::format::apply(session, &|props| props.set_shading(color));
        }
        if shades_cells(session) {
            super::table::set_cell_paint(session, color)?;
            if color.is_some() {
                return sel_result(session);
            }
        }
    }
    fmt(session, &|props| (props.shading, props.shading_detail) = (color, None))
}

pub fn shades_text(session: &Session) -> bool {
    let (start, end) = session.sel.ordered();
    if start == end || start.story != end.story || start.path != end.path || super::objects::object_selection(session).is_some() {
        return false;
    }
    let Some(para) = session.doc.para_at(&start) else { return false };
    if start.off != 0 || end.off < para.len() {
        return true;
    }
    // A whole final paragraph in a container represents its paragraph mark.
    session.doc.next_para(start.story, &start.path).is_some_and(|next| next.parent() == start.path.parent())
}

pub fn shades_cells(session: &Session) -> bool {
    super::table::in_one_table(session) && !shades_text(session)
}

fn set_outline_level(session: &mut Session, request: &Value) -> CmdResult {
    let level = p::u64(request, "level").map(|value| value.min(9) as u8);
    fmt(session, &|props| props.outline_level = level)
}

fn open_paragraph(session: &mut Session, _: &Value) -> CmdResult {
    session.push_ui_request(json!({"open": "paragraph"}));
    sel_result(session)
}

fn manage_styles(session: &mut Session, request: &Value) -> CmdResult {
    let alphabetical = match p::str(request, "sort").unwrap_or("recommended") {
        "alphabetical" => true,
        "recommended" => false,
        other => return Err(CmdError::Params(format!("unknown sort `{other}` (recommended|alphabetical)"))),
    };
    let listing = manage_list(session, alphabetical);
    session.push_ui_request(json!({"open": "manageStyles"}));
    Ok(listing)
}

fn list_styles(session: &mut Session, _: &Value) -> CmdResult {
    Ok(Value::Array(
        session
            .doc
            .styles
            .styles
            .iter()
            .map(|style| {
                json!({
                    "id": style.id,
                    "name": style.name,
                    "kind": style.kind,
                    "quick": style.quick,
                    "basedOn": style.based_on,
                })
            })
            .collect(),
    ))
}

fn toggle_styles_pane(session: &mut Session, _: &Value) -> CmdResult {
    session.view.styles_pane = !session.view.styles_pane;
    sel_result(session)
}

fn add_gallery(session: &mut Session, request: &Value) -> CmdResult {
    let id = style_id(session, p::req_str(request, "style")?)?;
    if let Some(style) = Arc::make_mut(&mut session.doc.styles).get_mut(&id) {
        style.quick = p::bool(request, "value").unwrap_or(true);
    }
    sel_result(session)
}
