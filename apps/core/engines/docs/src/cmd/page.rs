//! Page setup, section selection and hyphenation commands.

use std::ops::RangeInclusive;

use document::{
    InlineObject, PartKind, Pos, StoryRef,
    props::{TextDirection, TextVert},
    section::{
        Columns, DocGrid, DocGridType, LineNumberRestart, LineNumbering, MAX_CHAR_SPACE, MAX_GRID_PITCH, MAX_NOTE_START, MIN_GRID_PITCH, NumFormat,
        PageVAlign, SectionProps, SectionStart,
    },
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{CmdError, CmdResult, CommandSpec, Selection, Session, p};

const SETUP: &str = "Layout › Page Setup";
const HEADER_OPTIONS: &str = "Header & Footer › Options";
pub const MIN_PAGE_SIDE: f32 = 7.2;
pub const MAX_PAGE_SIDE: f32 = 1584.0;
pub const MIN_TEXT_ROOM: f32 = 36.0;
pub const MAX_COLUMNS: u32 = 12;
pub const MIN_COLUMN_WIDTH: f32 = 18.0;
pub const MAX_COLUMN_GAP: f32 = 300.0;
pub const MARGINS_DONT_FIT: &str = "The margins don't fit this paper size. Reduce them before resizing the page.";

pub fn specs() -> Vec<CommandSpec> {
    macro_rules! setup {
        ($id:literal, $label:literal, $run:expr, $args:literal) => {
            CommandSpec::new(concat!("layout.", $id), $label, SETUP, $run).params($args)
        };
    }
    vec![
        setup!("margins", "Set page margins", margins, r#"{"preset"?: "normal|narrow|moderate|wide|mirrored|office2003", "top"?: pt, "bottom"?: pt, "left"?: pt, "right"?: pt, "gutter"?: pt, "mirror"?: bool, "apply"?: "page|section|document", "page"?: zero-based page index}"#),
        setup!("orientation", "Set page orientation", orientation, r#"{"value": "portrait|landscape", "apply"?: "page|section|document", "page"?: zero-based page index}"#),
        setup!("size", "Choose paper size", size, r#"{"name"?: paper name, "width"?: pt, "height"?: pt, "landscape"?: bool, "apply"?: "page|section|document", "page"?: zero-based page index} (7.2–1584 pt per side)"#),
        setup!("columns", "Set column layout", columns, r#"{"count"?: 1–12, "space"?: pt, "separator"?: bool, "preset"?: "left|right", "widths"?: [[width, space after], …], "apply"?: "page|section|document|forward|selection", "page"?: zero-based page index}"#),
        setup!("break", "Insert layout break", breaks, r#"Choose a break "kind" of page, column or textWrapping. Section options are nextPage, continuous, evenPage and oddPage. Pass zero-based "beforePage" to start a section at a rendered page boundary."#),
        setup!("removeSectionBreak", "Remove section break", remove_section_break, r#"{"section"?: number (zero-based section index after the first section; defaults to the active section)}"#),
        setup!("lineNumbers", "Number document lines", line_numbers, r#"{"value"?: "none|continuous|restartPage|restartSection", "start"?: 1–32767, "countBy"?: 1–100, "distance"?: pt (0 automatic)}"#),
        setup!("hyphenation", "Set word breaks", hyphenation, r#"{"value"?: bool (automatic), "zone"?: pt, "caps"?: bool, "limit"?: n (0 unlimited)}"#),
        CommandSpec::new("layout.manualHyphenation", "Manual Hyphenation", "Layout › Page Setup › Hyphenation", manual_hyphenation)
            .params(r#"{"from"?: Pos (defaults to the caret)} → {"word","pos","points":[character index],"suggest": character index} or {"done":true}"#)
            .pure(),
        setup!("fitOnePage", "Shrink by one page", fit_page::fit_one_page, r#"{"maxDeltaPt"?: pt (default 2), "stepPt"?: pt (omit for predefined steps), "adjustSpacing"?: bool (enabled by default)}"#),
        setup!("pageSetup", "Page Setup", setup_dialog, r#"{"section"?: SectionProps} (replace selected section settings, or open the dialog if omitted)"#),
        CommandSpec::new("layout.verticalAlign", "Align page content vertically", "Layout › Page Setup › Layout", vertical_align)
            .params(r#"{"value": "top|center|justify|bottom"}"#),
        setup!("sectionRtl", "Right-to-Left Section", |session, args| {
            let enabled = p::bool(args, "value").unwrap_or_else(|| !sect_ref(session).rtl);
            with_sect(session, |section| section.rtl = enabled)
        }, r#"{"value"?: bool (toggle when absent)}"#),
        setup!("textDirection", "Set writing direction", text_direction, r#"{"value"?: "horizontal|down|up" (defaults to the next direction)}. Changes selected cells, the text box, or the selected sections."#),
        CommandSpec::new("layout.differentFirstPage", "Use a separate first page", HEADER_OPTIONS, |session, args| {
            let enabled = p::bool(args, "value").unwrap_or_else(|| !sect_ref(session).title_page);
            with_sect(session, |section| section.title_page = enabled)
        }),
        CommandSpec::new("layout.differentOddEven", "Separate Odd and Even Pages", HEADER_OPTIONS, |session, args| {
            let enabled = &mut session.doc.settings.even_odd_headers;
            *enabled = p::bool(args, "value").unwrap_or(!*enabled);
            super::sel_result(session)
        }),
        CommandSpec::new("layout.pageNumberFormat", "Configure page numbering", "Insert › Header & Footer › Page Number", page_number_format)
            .params(r#"{"format"?: "decimal|lowerRoman|upperRoman|lowerLetter|upperLetter", "start"?: n|null (null continues previous section)}"#),
        CommandSpec::new("layout.documentGrid", "Set page grid", "Layout › Page Setup › Document Grid", document_grid)
            .params(r#"{"type"?: "none|lines|linesAndChars|snapToChars", "linesPerPage"?: n, "charsPerLine"?: n, "linePitch"?: pt, "charSpace"?: integer in 4096ths of a point}"#),
        setup!("section", "Section Properties", |s, _| section_value(s), "{}").pure(),
    ]
}

fn setup_dialog(session: &mut Session, request: &Value) -> CmdResult {
    if let Some(raw) = request.get("section") {
        let mut next = SectionProps::deserialize(raw).map_err(|error| CmdError::Params(error.to_string()))?;
        validate_section(&mut next)?;
        with_sect(session, |section| section.clone_from(&next))
    } else {
        session.push_ui_request(json!({"open": "pageSetup"}));
        section_value(session)
    }
}

fn orientation(session: &mut Session, args: &Value) -> CmdResult {
    let landscape = match p::str(args, "value") {
        Some("portrait") => Some(false),
        Some("landscape") => Some(true),
        _ => None,
    };
    let focused = sect_ref(session).landscape;
    let on_page = p::str(args, "apply") == Some("page");
    update_page_geometry(session, args, |section| {
        let current = if on_page { section.landscape } else { focused };
        section.set_landscape(landscape.unwrap_or(!current));
        Ok(())
    })
}

fn vertical_align(session: &mut Session, args: &Value) -> CmdResult {
    let alignment = PageVAlign::parse(p::str(args, "value").unwrap_or_default());
    with_sect(session, |section| section.valign = alignment)
}

fn page_number_format(session: &mut Session, args: &Value) -> CmdResult {
    let format = p::str(args, "format").map(NumFormat::from_ooxml);
    let start = args.get("start").map(|_| p::u64(args, "start").map(|count| count.min(100_000) as u32));
    with_sect(session, |section| {
        section.page_num_format = format.unwrap_or(section.page_num_format);
        section.page_num_start = start.unwrap_or(section.page_num_start);
    })
}

fn line_numbers(session: &mut Session, args: &Value) -> CmdResult {
    let restart = match p::str(args, "value") {
        Some("none") => return with_sect(session, |section| section.line_numbers = None),
        Some("continuous") => Some(LineNumberRestart::Continuous),
        Some("restartPage") => Some(LineNumberRestart::Page),
        Some("restartSection") => Some(LineNumberRestart::Section),
        None => None,
        Some(bad) => return Err(CmdError::Params(format!("unknown value `{bad:.80}`"))),
    };
    let start = p::u64(args, "start").map(|n| n.clamp(1, 32_767) as u32);
    let interval = p::u64(args, "countBy").map(|n| n.clamp(1, 100) as u32);
    let distance = p::f32(args, "distance").map(|n| n.clamp(0.0, MAX_PAGE_SIDE));
    let partial = start.is_some() || interval.is_some() || distance.is_some();
    let defaults = LineNumbering { restart: LineNumberRestart::Continuous, ..LineNumbering::default() };
    with_sect(session, |section| {
        let previous = section.line_numbers.as_ref().filter(|_| partial).unwrap_or(&defaults);
        section.line_numbers = Some(LineNumbering {
            start: start.unwrap_or(previous.start),
            count_by: interval.unwrap_or(previous.count_by),
            distance: distance.unwrap_or(previous.distance),
            restart: restart.unwrap_or(previous.restart),
        });
    })
}

fn hyphenation(session: &mut Session, args: &Value) -> CmdResult {
    let settings = &mut session.doc.settings;
    let partial = ["zone", "caps", "limit"].into_iter().any(|key| args.get(key).is_some_and(|value| !value.is_null()));
    settings.auto_hyphenation = p::bool(args, "value").unwrap_or(partial == settings.auto_hyphenation);
    if let Some(zone) = p::f32(args, "zone") {
        settings.hyphenation_zone = zone.clamp(0.0, MAX_PAGE_SIDE);
    }
    if let Some(limit) = p::u64(args, "limit") {
        settings.consecutive_hyphen_limit = limit.min(32_767) as u32;
    }
    settings.hyphenate_caps = p::bool(args, "caps").unwrap_or(settings.hyphenate_caps);
    Ok(json!({"value": settings.auto_hyphenation, "zone": settings.hyphenation_zone,
        "caps": settings.hyphenate_caps, "limit": settings.consecutive_hyphen_limit}))
}

fn manual_hyphenation(session: &mut Session, args: &Value) -> CmdResult {
    use layout::{LineEnd, Placed};
    let begin = if let Some(input) = args.get("from").filter(|input| !input.is_null()) {
        super::parse_pos(input).ok_or_else(|| CmdError::Params("Provide a valid `from` value.".into()))?
    } else {
        session.sel.ordered().0
    };
    let layout = session.layout();
    let limit = proof::hyphen::Limits::default();
    let allow_caps = session.doc.settings.hyphenate_caps;
    let mut next = None;
    for placed in layout.pages.iter().flat_map(|page| &page.items) {
        let Placed::Lines { story: StoryRef::Body, path, para, l0, l1, .. } = placed else { continue };
        let Some(text) = session.doc.para(StoryRef::Body, path).map(|source| source.text.as_str()) else { continue };
        for index in (*l0).max(1)..*l1 {
            let Some((previous, row)) = para.lines.get(index - 1).zip(para.lines.get(index)) else { break };
            if previous.end != LineEnd::Wrap || previous.hyphen.is_some() {
                continue;
            }
            let at = Pos::new(StoryRef::Body, path.clone(), row.start);
            if at < begin || next.as_ref().is_some_and(|(old, _)| &at >= old) {
                continue;
            }
            let Some(rest) = text.get(row.start..) else { continue };
            let width = rest.find(|c: char| !c.is_alphabetic() && !matches!(c, '\'' | '’')).unwrap_or(rest.len());
            let (word, tail) = rest.split_at(width);
            if tail.starts_with('\u{ad}') || word.chars().count() < limit.min_word || (!allow_caps && word.chars().all(char::is_uppercase)) {
                continue;
            }
            let splits = proof::hyphen::hyphen_points(word, &limit);
            let Some(origin) = para.x_of(index, row.start) else { continue };
            let first = word.chars().next().map_or(0, char::len_utf8);
            let hyphen = para.x_of(index, row.start + first).map_or(6.0, |x| (x - origin) * 0.6);
            let space = previous.right - previous.end_x();
            let mut offsets = word.char_indices().map(|(byte, _)| byte).chain(std::iter::once(word.len())).enumerate().peekable();
            let mut best = None;
            for &point in &splits {
                while offsets.peek().is_some_and(|&(character, _)| character < point) {
                    offsets.next();
                }
                if let Some(&(_, offset)) = offsets.peek()
                    && para.x_of(index, row.start + offset).is_some_and(|end| end - origin + hyphen <= space)
                {
                    best = Some(point);
                }
            }
            if let Some(suggest) = best {
                let report = json!({"word": word, "pos": super::pos_json(&at), "points": splits, "suggest": suggest});
                next = Some((at, report));
            }
        }
    }
    Ok(next.map_or_else(|| json!({"done": true}), |(_, report)| report))
}

fn body_index(pos: &Pos) -> usize {
    pos.path.0.first().copied().unwrap_or_default() as usize
}

fn header_ids(section: &SectionProps) -> [Option<u32>; 6] {
    let header = &section.headers;
    let footer = &section.footers;
    [header.default, header.first, header.even, footer.default, footer.first, footer.even]
}

type Sections<'a> = [(usize, &'a SectionProps)];

pub(crate) fn section_uses_hf_part(sections: &Sections<'_>, section: usize, part: u32) -> bool {
    let upto = section.saturating_add(1).min(sections.len());
    let mut found = [None; 6];
    for &(_, current) in sections[..upto].iter().rev() {
        for (nearest, entry) in found.iter_mut().zip(header_ids(current)) {
            if nearest.is_none() {
                if entry == Some(part) {
                    return true;
                }
                *nearest = entry;
            }
        }
        if found.iter().all(Option::is_some) {
            break;
        }
    }
    false
}

fn containing(sections: &Sections<'_>, block: usize) -> usize {
    let index = sections.partition_point(|(end, _)| *end < block);
    if index == sections.len() { 0 } else { index }
}

fn part_section(session: &Session, sections: &Sections<'_>, id: u32) -> usize {
    if session.doc.parts.get(&id).is_some_and(|part| matches!(part.kind, PartKind::Header | PartKind::Footer)) {
        let at_most = sections.len().saturating_sub(1);
        let hint = session.cached_layout().and_then(|cache| cache.pages.get(session.page_hint)).map(|page| page.section);
        let fallback = session
            .header_footer.position.return_to()
            .filter(|selection| selection.drag.end.story == StoryRef::Body)
            .map(|selection| containing(sections, body_index(&selection.drag.end)));
        for index in [session.header_footer.position.section(), hint, fallback].into_iter().flatten().map(|index| index.min(at_most)) {
            if section_uses_hf_part(sections, index, id) {
                return index;
            }
        }
    }
    if let Some(index) = sections.iter().position(|(_, section)| header_ids(section).contains(&Some(id))) {
        return index;
    }
    let anchor = session.doc.body.iter().position(|block| {
        block.as_para().is_some_and(|para| para.objects.iter().any(|object| matches!(object, InlineObject::NoteRef { id: part, .. } if *part == id)))
    });
    anchor.map_or(0, |block| containing(sections, block))
}

pub(crate) fn section_of_part(session: &Session, id: u32) -> usize {
    part_section(session, &session.doc.sections(), id)
}

fn focused_index(session: &Session, sections: &Sections<'_>) -> usize {
    let pos = &session.sel.drag.end;
    match pos.story {
        StoryRef::Body => containing(sections, body_index(pos)),
        StoryRef(Some(id)) => part_section(session, sections, id),
    }
}

pub fn section_index_of_focus(session: &Session) -> usize {
    let pos = &session.sel.drag.end;
    match pos.story {
        StoryRef::Body => session.doc.section_index_of(body_index(pos)),
        StoryRef(Some(id)) => section_of_part(session, id),
    }
}

pub fn hf_section_of_focus(session: &mut Session) -> usize {
    let StoryRef(Some(id)) = session.sel.drag.end.story else { return section_index_of_focus(session) };
    let layout = session.layout();
    if let Some(page) = layout.pages.get(session.page_hint)
        && [page.header_story, page.footer_story].contains(&Some(id))
    {
        page.section
    } else {
        section_of_part(session, id)
    }
}

pub fn section_end_of_focus(session: &mut Session) -> usize {
    let current = hf_section_of_focus(session);
    session.doc.sections().get(current).map_or(0, |entry| entry.0)
}

fn sect_ref(session: &Session) -> &SectionProps {
    let sections = session.doc.sections();
    let index = focused_index(session, &sections);
    sections.get(index).map_or(&session.doc.last_section, |entry| entry.1)
}

pub fn sect(session: &Session) -> SectionProps {
    sect_ref(session).clone()
}

fn section_value(session: &Session) -> CmdResult {
    Ok(serde_json::to_value(sect_ref(session)).unwrap_or_default())
}

fn edit_range(session: &Session, sections: &Sections<'_>) -> RangeInclusive<usize> {
    let (start, finish) = session.sel.ordered();
    if start.story != StoryRef::Body || finish.story != StoryRef::Body {
        let index = focused_index(session, sections);
        return index..=index;
    }
    let first = containing(sections, body_index(&start));
    let beyond = sections.partition_point(|entry| entry.0 < body_index(&finish));
    let last = if beyond < sections.len() { beyond } else { first };
    first..=last
}

fn section_base(session: &mut Session) {
    // Refresh which page owns an inherited header or footer before an edit.
    if session.sel.drag.end.story != StoryRef::Body {
        session.layout();
    }
}

/// Zero-based section indices affected by page setup at the current selection.
pub fn page_setup_range(session: &Session) -> RangeInclusive<usize> {
    edit_range(session, &session.doc.sections())
}

fn update_page_sections(session: &mut Session, scope: Option<&str>, update: impl Fn(&mut SectionProps) -> Result<(), CmdError>) -> CmdResult {
    section_base(session);
    let sections = session.doc.sections();
    let final_index = sections.len() - 1;
    let range = match scope {
        None | Some("section") => edit_range(session, &sections),
        Some("document") => 0..=final_index,
        Some(unknown) => return Err(CmdError::Params(format!("unknown apply `{unknown:.80}` (section or document)"))),
    };
    update_section_range(session, range, update)?;
    section_value(session)
}

fn update_section_range(
    session: &mut Session,
    range: RangeInclusive<usize>,
    update: impl Fn(&mut SectionProps) -> Result<(), CmdError>,
) -> Result<(), CmdError> {
    let sections = session.doc.sections();
    let final_index = sections.len() - 1;
    // The final section is stored on the document. A last body paragraph can also own a section break.
    let ends: Vec<_> = range.map(|i| if i == final_index { session.doc.body.len() } else { sections[i].0 }).collect();
    for end in ends {
        update(session.doc.section_mut(end))?;
    }
    Ok(())
}

pub(crate) fn with_sect(session: &mut Session, assign: impl Fn(&mut SectionProps)) -> CmdResult {
    update_page_sections(session, None, |section| {
        assign(section);
        Ok(())
    })
}

fn update_page_geometry(session: &mut Session, args: &Value, update: impl Fn(&mut SectionProps) -> Result<(), CmdError>) -> CmdResult {
    let scope = p::str(args, "apply");
    if scope == Some("page") { current::update_page(session, args, update) } else { update_page_sections(session, scope, update) }
}

enum TextTarget {
    Cell,
    Frame(u32),
    Section,
}

fn text_target(session: &Session) -> TextTarget {
    if session.sel.drag.end.path.cell().is_some() {
        TextTarget::Cell
    } else {
        super::objects::text_box_target(session).map_or(TextTarget::Section, |(_, id)| TextTarget::Frame(id))
    }
}

impl TextTarget {
    fn direction(self, session: &Session) -> TextDirection {
        match self {
            Self::Cell => {
                let pos = &session.sel.drag.end;
                pos.path
                    .cell()
                    .and_then(|(path, row, col)| session.doc.table(pos.story, &path)?.rows.get(row)?.cells.get(col))
                    .map_or_else(TextDirection::default, |cell| cell.props.text_direction)
            }
            Self::Frame(id) => session.doc.parts.get(&id).map_or_else(TextDirection::default, |part| part.body.vert.turn()),
            Self::Section => sect_ref(session).text_direction,
        }
    }
}

pub fn text_direction_at(session: &Session) -> TextDirection {
    text_target(session).direction(session)
}

fn text_direction(session: &mut Session, args: &Value) -> CmdResult {
    let target = text_target(session);
    let direction = match p::str(args, "value") {
        Some("horizontal" | "lrTb" | "horz") => TextDirection::Horizontal,
        Some("down" | "tbRl" | "vert" | "rotate90") => TextDirection::Down,
        Some("downLeftToRight" | "tbLrV" | "lrV" | "mongolianVert") => TextDirection::DownLeftToRight,
        Some("up" | "btLr" | "vert270" | "rotate270") => TextDirection::Up,
        Some(unknown) => return Err(CmdError::Params(format!("unknown text direction `{unknown:.80}`"))),
        None => text_direction_at(session).next(),
    };
    match target {
        TextTarget::Cell => super::table::text_direction(session, &json!({"value": direction.ooxml()})),
        TextTarget::Frame(_) => super::objects::set_text_body(session, |body| {
            body.vert = match direction {
                TextDirection::Horizontal => TextVert::Horz,
                TextDirection::Down => TextVert::Vert,
                TextDirection::DownLeftToRight => TextVert::VertLeftToRight,
                TextDirection::Up => TextVert::Vert270,
            };
        }),
        TextTarget::Section => with_sect(session, |section| section.text_direction = direction),
    }
}

fn grid_value(section: &SectionProps, size: f32) -> Value {
    let grid = section.doc_grid.unwrap_or_default();
    let mode = if grid.kind == DocGridType::Default { "none" } else { grid.kind.ooxml() };
    json!({
        "type": mode, "linePitch": grid.line_pitch(), "charSpace": grid.char_space, "charPitch": grid.char_pitch(size),
        "linesPerPage": section.grid_lines_per_page(), "charsPerLine": section.grid_chars_per_line(size),
    })
}

fn document_grid(session: &mut Session, args: &Value) -> CmdResult {
    let kind = match p::str(args, "type") {
        Some("none" | "default") => Some(DocGridType::Default),
        Some(tag) => Some(DocGridType::from_ooxml(tag).ok_or_else(|| CmdError::Params(format!("unknown grid type `{tag:.80}`")))?),
        None => None,
    };
    let number = |key| p::u64(args, key).map(|value| value.clamp(1, 1000) as f32);
    let lines = number("linesPerPage");
    let chars = number("charsPerLine");
    let pitch = p::f32(args, "linePitch").map(|value| value.clamp(MIN_GRID_PITCH, MAX_GRID_PITCH));
    let spacing = args
        .get("charSpace")
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite())
        .map(|value| value.clamp(f64::from(-MAX_CHAR_SPACE), f64::from(MAX_CHAR_SPACE)) as i32);
    let normal_pen = session.doc.styles.resolve_char(Some("Normal"), &Default::default()).size;
    let size = if normal_pen.is_finite() { normal_pen.clamp(1.0, MAX_PAGE_SIDE) } else { 10.5 };
    if kind.is_some() || lines.is_some() || chars.is_some() || pitch.is_some() || spacing.is_some() {
        with_sect(session, |section| {
            let old = section.doc_grid.unwrap_or_default();
            let line_pitch = pitch.or_else(|| lines.map(|n| (section.text_height() / n).clamp(MIN_GRID_PITCH, MAX_GRID_PITCH)));
            let char_space = spacing.or_else(|| chars.map(|n| DocGrid::char_space_for(section.text_width() / n, size)));
            section.doc_grid = Some(DocGrid {
                kind: kind.unwrap_or(old.kind),
                line_pitch: line_pitch.unwrap_or(old.line_pitch),
                char_space: char_space.unwrap_or(old.char_space),
            });
        })?;
    }
    Ok(grid_value(sect_ref(session), size))
}

pub const MARGIN_PRESETS: [(&str, [f32; 4]); 6] = [
    ("normal", [72., 72., 72., 72.]),
    ("narrow", [36., 36., 36., 36.]),
    ("moderate", [72., 72., 54., 54.]),
    ("wide", [72., 72., 144., 144.]),
    ("mirrored", [72., 72., 90., 72.]),
    ("office2003", [72., 72., 90., 90.]),
];

#[derive(Clone, Copy)]
struct Margins([f32; 4]);

impl Margins {
    fn of(section: &SectionProps) -> Self {
        Self([section.margin_top, section.margin_bottom, section.margin_left, section.margin_right])
    }

    fn put(self, section: &mut SectionProps) {
        [section.margin_top, section.margin_bottom, section.margin_left, section.margin_right] = self.0;
    }

    fn extent(self) -> [f32; 2] {
        let [top, bottom, left, right] = self.0;
        [left + right, top.abs() + bottom.abs()]
    }

    fn fits(self, width: f32, height: f32, gutter: f32, tiny_allowed: bool) -> bool {
        let [horizontal, vertical] = self.extent();
        let room = |side| if tiny_allowed { f32::min(side, MIN_TEXT_ROOM) } else { MIN_TEXT_ROOM };
        horizontal + gutter <= width - room(width) && vertical <= height - room(height)
    }

    fn from_command(args: &Value, current: Self) -> Self {
        let mut result = current.0;
        for (index, key) in ["top", "bottom", "left", "right"].into_iter().enumerate() {
            if let Some(value) = p::f32(args, key) {
                result[index] = value.max(0.0);
            }
        }
        Self(result)
    }
}

pub fn margins_fit((width, height): (f32, f32), (top, bottom, left, right): (f32, f32, f32, f32), gutter: f32) -> bool {
    Margins([top, bottom, left, right]).fits(width, height, gutter, false)
}

pub fn margins_preset_at(session: &Session) -> Option<&'static str> {
    let actual = Margins::of(sect_ref(session)).0;
    let mirrored = session.doc.settings.mirror_margins;
    MARGIN_PRESETS.iter().find_map(|&(id, reference)| {
        ((id != "mirrored" || mirrored) && reference.into_iter().zip(actual).all(|(wanted, value)| (value - wanted).abs() < 0.5)).then_some(id)
    })
}

pub fn columns_preset_at(session: &Session) -> Option<&'static str> {
    columns_preset(sect_ref(session))
}

pub fn columns_preset(section: &SectionProps) -> Option<&'static str> {
    let columns = &section.columns;
    if columns.count == 1 {
        return Some("one");
    }
    if let (2, [first, second]) = (columns.count, columns.widths.as_slice()) {
        let difference = if section.rtl { second.0 - first.0 } else { first.0 - second.0 };
        if difference < -0.5 {
            return Some("left");
        }
        if difference > 0.5 {
            return Some("right");
        }
    }
    let uniform = columns.widths.first().is_none_or(|first| columns.widths.iter().all(|other| (other.0 - first.0).abs() < 0.5));
    if uniform {
        match columns.count {
            2 => Some("two"),
            3 => Some("three"),
            _ => None,
        }
    } else {
        None
    }
}

fn validate_section(section: &mut SectionProps) -> Result<(), CmdError> {
    let finite = |values: &[f32], label| {
        if values.iter().all(|value| value.is_finite()) { Ok(()) } else { Err(CmdError::Params(format!("section: {label} must be a finite number"))) }
    };
    finite(
        &[section.page_w, section.page_h, section.header, section.footer, section.gutter, section.columns.space],
        "sizes, distances and column gaps",
    )?;
    finite(&Margins::of(section).0, "margins")?;
    for &(width, gap) in &section.columns.widths {
        finite(&[width, gap], "column widths and gaps")?;
    }
    if let Some(lines) = &mut section.line_numbers {
        finite(&[lines.distance], "line number distance")?;
        lines.start = lines.start.clamp(1, 32_767);
        lines.count_by = lines.count_by.clamp(1, 100);
        lines.distance = lines.distance.clamp(0.0, MAX_PAGE_SIDE);
    }
    if let Some(grid) = &mut section.doc_grid {
        finite(&[grid.line_pitch], "grid pitch")?;
        grid.line_pitch = grid.line_pitch.clamp(MIN_GRID_PITCH, MAX_GRID_PITCH);
        grid.char_space = grid.char_space.clamp(-MAX_CHAR_SPACE, MAX_CHAR_SPACE);
    }
    if let Some(b) = &mut section.page_borders {
        let [top, right, bottom, left] = &mut b.outer;
        for rule in [top, bottom, left, right].into_iter().chain(&mut b.seams).flatten() {
            finite(&[rule.metrics.width, rule.metrics.space], "border thickness and page spacing")?;
            rule.metrics.width = rule.metrics.width.clamp(0.25, 6.0);
            rule.metrics.space = rule.metrics.space.clamp(0.0, 31.0);
        }
    }
    section.page_w = section.page_w.clamp(MIN_PAGE_SIDE, MAX_PAGE_SIDE);
    section.page_h = section.page_h.clamp(MIN_PAGE_SIDE, MAX_PAGE_SIDE);
    if section.page_w != section.page_h {
        section.landscape = section.page_w > section.page_h;
    }
    section.margin_left = section.margin_left.max(0.0);
    section.margin_right = section.margin_right.max(0.0);
    section.gutter = section.gutter.clamp(0.0, MAX_PAGE_SIDE);
    if !Margins::of(section).fits(section.page_w, section.page_h, section.gutter, true) {
        return Err(CmdError::Params("Reduce the margin settings because the current margins leave no room for text.".into()));
    }
    section.header = section.header.clamp(0.0, section.page_h);
    section.footer = section.footer.clamp(0.0, section.page_h);
    section.columns.space = section.columns.space.clamp(0.0, 300.0);
    let widths = &mut section.columns.widths;
    if widths.len() < 2 {
        widths.clear();
        section.columns.count = section.columns.count.clamp(1, 12);
    } else {
        widths.truncate(12);
        for (w, gap) in widths.iter_mut() {
            *w = w.clamp(18.0, MAX_PAGE_SIDE);
            *gap = gap.clamp(0.0, 300.0);
        }
        section.columns.count = widths.len() as u32;
    }
    section.page_num_start = section.page_num_start.map(|start| start.min(100_000));
    for note in [&mut section.footnote_pr, &mut section.endnote_pr] {
        note.num_start = note.num_start.map(|start| start.clamp(1, MAX_NOTE_START));
    }
    Ok(())
}

fn margins(session: &mut Session, args: &Value) -> CmdResult {
    let named = p::str(args, "preset");
    let preset = named
        .map(|name| {
            MARGIN_PRESETS
                .iter()
                .find_map(|&(tag, values)| (tag == name).then_some(Margins(values)))
                .ok_or_else(|| CmdError::Params(format!("unknown preset `{name:.80}`")))
        })
        .transpose()?;
    let gutter = p::f32(args, "gutter").map(|n| n.max(0.0));
    let measure = preset.is_some() || gutter.is_some() || ["top", "bottom", "left", "right"].iter().any(|key| args.get(key).is_some());
    let result = if measure {
        update_page_geometry(session, args, |section| {
            let chosen = preset.unwrap_or_else(|| Margins::from_command(args, Margins::of(section)));
            let gutter = gutter.unwrap_or(section.gutter);
            if !chosen.fits(section.page_w, section.page_h, gutter, false) {
                return Err(CmdError::Params("Reduce the margin settings because the current margins leave no room for text.".into()));
            }
            chosen.put(section);
            section.gutter = gutter;
            Ok(())
        })?
    } else {
        section_value(session)?
    };
    if let Some(mirror) = p::bool(args, "mirror").or_else(|| (named == Some("mirrored")).then_some(true)) {
        session.doc.settings.mirror_margins = mirror;
    }
    Ok(result)
}

fn size(session: &mut Session, args: &Value) -> CmdResult {
    let raw = if let Some(name) = p::str(args, "name") {
        let (_, width, height) = units::paper_by_name(name).ok_or_else(|| CmdError::Params(format!("unknown paper `{name:.80}`")))?;
        (width, height)
    } else {
        (p::req_f32(args, "width")?, p::req_f32(args, "height")?)
    };
    let short = raw.0.min(raw.1).clamp(MIN_PAGE_SIDE, MAX_PAGE_SIDE);
    let long = raw.0.max(raw.1).clamp(MIN_PAGE_SIDE, MAX_PAGE_SIDE);
    let landscape = p::bool(args, "landscape");
    update_page_geometry(session, args, |section| {
        if let Some(landscape) = landscape {
            section.set_landscape(landscape);
        }
        let (width, height) = if section.landscape { (long, short) } else { (short, long) };
        if !Margins::of(section).fits(width, height, section.gutter, false) {
            return Err(CmdError::Params(MARGINS_DONT_FIT.into()));
        }
        if (section.page_w, section.page_h) != (width, height) {
            (section.page_w, section.page_h) = (width, height);
            section.paper_code = None;
        }
        Ok(())
    })
}

fn parse_widths(raw: &Value) -> Result<Vec<(f32, f32)>, CmdError> {
    let bad = || CmdError::Params("Supply 1 to 12 [width, space after] pairs in points for widths.".into());
    let measurements = raw.as_array().filter(|entries| (1..=MAX_COLUMNS as usize).contains(&entries.len())).ok_or_else(bad)?;
    let mut widths = Vec::with_capacity(measurements.len());
    for (index, entry) in measurements.iter().enumerate() {
        let point = |slot: usize| entry.get(slot).and_then(Value::as_f64).map(|n| n as f32).filter(|n| n.is_finite());
        let width = point(0).ok_or_else(bad)?;
        let gap = if index + 1 == measurements.len() { 0.0 } else { point(1).unwrap_or(0.0) };
        if width < MIN_COLUMN_WIDTH || !(0.0..=MAX_COLUMN_GAP).contains(&gap) {
            return Err(CmdError::Params("Give each column at least 0.25 inches of width and between 0 and 300 points of space after it.".into()));
        }
        widths.push((width, gap));
    }
    Ok(widths)
}

fn columns(session: &mut Session, args: &Value) -> CmdResult {
    let gap = p::f32(args, "space").unwrap_or(Columns::default().space).clamp(0.0, MAX_COLUMN_GAP);
    let preset = p::str(args, "preset");
    let separator = p::bool(args, "separator").unwrap_or(false);
    let custom = args.get("widths").filter(|value| !value.is_null()).map(parse_widths).transpose()?;
    let count = custom
        .as_ref()
        .map(|widths| widths.len() as u64)
        .or_else(|| p::u64(args, "count"))
        .unwrap_or(if matches!(preset, Some("left" | "right")) { 2 } else { 1 });
    if !(1..=u64::from(MAX_COLUMNS)).contains(&count) {
        return Err(CmdError::Params("Choose between 1 and 12 columns.".into()));
    }
    let update = |section: &mut SectionProps| {
        let text_width = section.text_width();
        let minimum = MIN_COLUMN_WIDTH * count as f32;
        if text_width < minimum {
            return Err(CmdError::Params(format!("The text area is too narrow for {count} columns.")));
        }
        let unequal_preset = count == 2 && matches!(preset, Some("left" | "right"));
        let reserve = if unequal_preset { (3.0 * MIN_COLUMN_WIDTH).min(text_width) } else { minimum };
        let gap = if count > 1 { gap.min((text_width - reserve) / (count - 1) as f32) } else { gap };
        let widths = if let Some(custom) = &custom {
            let total: f32 = custom.iter().map(|(width, gap)| width + gap).sum();
            if total > text_width + 1.0 {
                return Err(CmdError::Params(format!("The columns ({total:.0} pt) are wider than the text area ({text_width:.0} pt).")));
            }
            if count == 1 { Vec::new() } else { custom.clone() }
        } else if unequal_preset {
            let available = text_width - gap;
            let smaller = (available / 3.0).max(MIN_COLUMN_WIDTH);
            let larger = available - smaller;
            let narrow_first = (preset == Some("left")) != section.rtl;
            let (first, second) = if narrow_first { (smaller, larger) } else { (larger, smaller) };
            vec![(first, gap), (second, 0.0)]
        } else {
            Vec::new()
        };
        section.columns = Columns { count: count as u32, space: widths.first().map_or(gap, |first| first.1), widths, separator };
        Ok(())
    };
    let scope = p::str(args, "apply").unwrap_or_else(|| if selection_sectionable(session) { "selection" } else { "section" });
    match scope {
        "page" => return current::update_page(session, args, update),
        "document" | "section" => return update_page_sections(session, Some(scope), update),
        "forward" => {
            session.sel = Selection::caret(session.sel.ordered().0);
            insert_section_break(session, SectionStart::Continuous)?;
        }
        "selection" => {
            let range = border_selection(session)?;
            let focused = if session.sel.drag.start <= session.sel.drag.end { *range.end() } else { *range.start() };
            update_section_range(session, range, update)?;
            return Ok(serde_json::to_value(session.doc.sections()[focused].1).unwrap_or_default());
        }
        unknown => return Err(CmdError::Params(format!("unknown apply `{unknown:.80}` (page, section, document, forward or selection)"))),
    }
    update_page_sections(session, None, update)
}

pub fn selection_sectionable(session: &Session) -> bool {
    let std::ops::Range { start: anchor, end: focus } = &session.sel.drag;
    anchor != focus && [anchor, focus].into_iter().all(|position| position.story == StoryRef::Body && position.path.depth() == 0)
}

fn drag_order(session: &mut Session, forward: bool, begin: Pos, finish: Pos) {
    let (anchor, focus) = if forward { (begin, finish) } else { (finish, begin) };
    session.sel = Selection::new(anchor, focus);
}

fn border_selection(session: &mut Session) -> Result<RangeInclusive<usize>, CmdError> {
    if !selection_sectionable(session) {
        return Err(CmdError::Params("Select text in the document body outside any table.".into()));
    }
    let forward = session.sel.drag.start <= session.sel.drag.end;
    let (begin, mut finish) = session.sel.ordered();
    let end_block = body_index(&finish);
    // Close at the existing paragraph mark where possible so a list does not
    // acquire an extra numbered item. A selection ending at offset zero keeps
    // its endpoint there, but the next paragraph belongs to the following section.
    let end_exclusive = if finish.off == 0 {
        column_boundary_before(session, &finish)? == finish
    } else {
        let paragraph = session.doc.para_at(&finish).ok_or_else(|| CmdError::Failed("The selection has no ending paragraph.".into()))?;
        if finish.off != paragraph.len() {
            session.doc.split_paragraph(&finish)?;
            mark_column_boundary(session, end_block)?;
        } else if end_block + 1 < session.doc.body.len() {
            mark_column_boundary(session, end_block)?;
        }
        false
    };
    let first = column_boundary_before(session, &begin)?;
    if first != begin {
        finish = after_split(&finish, &begin, &first);
    }
    let first_section = session.doc.section_index_of(body_index(&first));
    let last_section = session.doc.section_index_of(body_index(&finish) - usize::from(end_exclusive));
    drag_order(session, forward, first, finish);
    Ok(first_section..=last_section)
}

fn column_boundary_before(session: &mut Session, at: &Pos) -> Result<Pos, CmdError> {
    let block = body_index(at);
    if at.off == 0 {
        let Some(previous) = block.checked_sub(1) else { return Ok(at.clone()) };
        if session.doc.body.get(previous).is_some_and(|entry| entry.as_para().is_some()) {
            mark_column_boundary(session, previous)?;
            return Ok(at.clone());
        }
        // A table cannot carry section properties. Put the mark between blocks.
        session.doc.insert_block(StoryRef::Body, &at.path, document::Block::Text(document::Paragraph::new()))?;
    } else {
        session.doc.split_paragraph(at)?;
    }
    mark_column_boundary(session, block)?;
    Ok(Pos::body(block + 1, 0))
}

fn mark_column_boundary(session: &mut Session, block: usize) -> Result<(), CmdError> {
    let path = document::Path::top(block);
    if session.doc.para(StoryRef::Body, &path).is_some_and(|para| para.section.is_some()) {
        return Ok(());
    }
    let mut continuation = session.doc.section_mut(block).clone();
    session.doc.para_mut(StoryRef::Body, &path)?.section = Some(Box::new(continuation.clone()));
    continuation.start = SectionStart::Continuous;
    continuation.page_num_start = None;
    continuation.title_page = false;
    *session.doc.section_mut(block + 1) = continuation;
    Ok(())
}

fn breaks(session: &mut Session, args: &Value) -> CmdResult {
    let kind = p::str(args, "kind").unwrap_or("page");
    if let Some(page) = args.get("beforePage") {
        let index = page
            .as_u64()
            .and_then(|index| usize::try_from(index).ok())
            .filter(|index| *index > 0)
            .ok_or_else(|| CmdError::Params("Choose a page after the first page.".into()))?;
        let layout = session.layout();
        let already_starts_section =
            layout.pages.get(index).zip(layout.pages.get(index - 1)).is_some_and(|(page, previous)| page.section != previous.section);
        let anchor = layout
            .page_body_start(index)
            .filter(|pos| !already_starts_section && pos.path.depth() == 0)
            .ok_or_else(|| CmdError::Failed("A section cannot start at this page boundary.".into()))?;
        // Reuse the preceding paragraph at a block boundary to avoid adding
        // an empty paragraph with the next paragraph's page-break formatting.
        if let Some(previous) = anchor.path.last().checked_sub(1).filter(|_| anchor.off == 0) {
            let path = anchor.path.with_last(previous);
            if session.doc.para(StoryRef::Body, &path).is_some_and(|para| para.section.is_none()) {
                let mut settings = session.doc.section_mut(anchor.path.last()).clone();
                session.doc.para_mut(StoryRef::Body, &path)?.section = Some(Box::new(settings.clone()));
                settings.start = SectionStart::NextPage;
                *session.doc.section_mut(anchor.path.last()) = settings;
                session.set_selection(Selection::caret(anchor));
                session.page_hint = index;
                return super::sel_result(session);
            }
        }
        session.set_selection(Selection::caret(anchor));
        session.page_hint = index;
        insert_section_break(session, SectionStart::NextPage)?;
        return super::sel_result(session);
    }
    let id = match kind {
        "page" => "text.pageBreak",
        "column" => "text.columnBreak",
        "textWrapping" => "text.lineBreak",
        _ => {
            let start = match kind {
                "nextPage" => SectionStart::NextPage,
                "continuous" => SectionStart::Continuous,
                "evenPage" => SectionStart::EvenPage,
                "oddPage" => SectionStart::OddPage,
                unknown => return Err(CmdError::Params(format!("unknown break `{unknown:.80}`"))),
            };
            insert_section_break(session, start)?;
            return super::sel_result(session);
        }
    };
    if let Some(run) = session.registry.get(id).map(|action| action.run) { run(session, args) } else { super::sel_result(session) }
}

fn remove_section_break(session: &mut Session, args: &Value) -> CmdResult {
    let sections = session.doc.sections();
    let index = if let Some(section) = args.get("section") {
        section
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .filter(|&n| n >= 1 && n < sections.len())
            .ok_or_else(|| CmdError::Params("Choose a section after the first section.".into()))?
    } else {
        let active = section_index_of_focus(session);
        if active == 0 || active >= sections.len() {
            return Err(CmdError::Failed("The first section cannot be removed.".into()));
        }
        active
    };
    let block = sections[index - 1].0;
    let Some(entry) = session.doc.body.get_mut(block) else {
        return Err(CmdError::Failed("Section break not found.".into()));
    };
    let document::Block::Text(para) = std::sync::Arc::make_mut(entry) else {
        return Err(CmdError::Failed("Section break not found.".into()));
    };
    let Some(preceding) = para.section.take() else {
        return Err(CmdError::Failed("Section break not found.".into()));
    };
    para.touch();
    *session.doc.section_mut(block) = *preceding;
    if let Some(hf) = session.header_footer.position.section()
        && hf >= index
    {
        session.header_footer.position.set_section(Some(hf.saturating_sub(1)));
    }
    super::sel_result(session)
}

fn insert_section_break(session: &mut Session, kind: SectionStart) -> Result<(), CmdError> {
    let forward = session.sel.drag.start <= session.sel.drag.end;
    let (split, end) = session.sel.ordered();
    if split.story != StoryRef::Body || split.path.depth() != 0 {
        return Err(CmdError::Failed("Insert the section break in the main text.".into()));
    }
    let settings = session.doc.sections();
    let index = containing(&settings, body_index(&split));
    let mut next_settings = settings.get(index).map(|entry| entry.1.clone()).unwrap_or_default();
    let next = session.doc.split_paragraph(&split)?;
    let new_index = next.path.last();
    let previous = session.doc.para_mut(split.story, &split.path)?;
    previous.section = Some(Box::new(next_settings.clone()));
    next_settings.start = kind;
    *session.doc.section_mut(new_index) = next_settings;
    let anchor = Pos { off: 0, ..next };
    let finish = after_split(&end, &split, &anchor);
    drag_order(session, forward, anchor, finish);
    Ok(())
}

fn after_split(pos: &Pos, split: &Pos, next: &Pos) -> Pos {
    let mut result = pos.clone();
    if pos.story == split.story {
        match body_index(pos).cmp(&body_index(split)) {
            std::cmp::Ordering::Equal if pos.path == split.path && pos.off >= split.off => {
                result.path.clone_from(&next.path);
                result.off -= split.off;
            }
            std::cmp::Ordering::Greater => {
                if let Some(first) = result.path.0.first_mut() {
                    *first = first.saturating_add(1);
                }
            }
            _ => {}
        }
    }
    result
}

mod current;
mod fit_page;

#[cfg(test)]
mod tests;
