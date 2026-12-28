//! Preview and apply native paragraph layouts for clearly marked exam questions.

use std::{
    cell::OnceCell,
    collections::HashSet,
    hash::{DefaultHasher, Hash, Hasher},
    ops::Range,
};

use document::{
    Block, Document, Paragraph, PartKind, Path, Pos, SectionProps, StoryRef,
    numbering::{Level, default_bullet},
    para::{COLUMN_BREAK, LINE_BREAK, PAGE_BREAK, Wrap},
    props::{Align, CharProps, NumRef, TAB_POS_EPS, TabAlign, TabLeader, TabStop},
    section::{NumFormat, SectionStart},
    symbol_fonts,
};
use layout::{
    FieldCtx, HideDeleted, NumeralMode,
    para::{Grid, ParaEnv, layout_para},
};
use serde::Serialize;
use serde_json::{Value, json};

use crate::{CmdError, CmdResult, Selection, Session, cmd::sel_result, p};

mod letter_lists;
use letter_lists::LetterLists;

const QUESTION_LIMIT: usize = 2_000;
const COMPACT_GAP: f32 = 4.;
const LABEL_GAP: f32 = 4.;
const MIN_HANGING: f32 = 16.6;

#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Layout {
    Compact,
    Stacked,
    Skipped,
}

#[derive(Clone, Copy, Hash)]
enum LayoutRequest {
    Auto,
    Stacked,
    Columns(u8),
}

#[derive(Clone, Copy, Hash)]
enum Scope {
    All,
    Selection,
    Manual,
}

#[derive(Clone, Copy, Hash)]
struct Options {
    scope: Scope,
    layout: LayoutRequest,
    only: Option<usize>,
}

impl Options {
    fn parse(request: &Value) -> Result<Self, CmdError> {
        let scope = match p::str(request, "scope").unwrap_or("all") {
            "selection" => Scope::Selection,
            "all" => Scope::All,
            "manual" => Scope::Manual,
            _ => return Err(CmdError::Params("Use all, selection, or manual for the exam scope.".into())),
        };
        let layout = match p::str(request, "layout").unwrap_or("auto") {
            "auto" => LayoutRequest::Auto,
            "stacked" => LayoutRequest::Stacked,
            "columns" => match request["columns"].as_u64() {
                Some(count @ 2..=4) => LayoutRequest::Columns(count as u8),
                _ => return Err(CmdError::Params("Choose two, three, or four answer columns.".into())),
            },
            _ => return Err(CmdError::Params("Use auto, stacked, or columns for the exam layout.".into())),
        };
        let only = if request["only"].is_null() {
            None
        } else {
            Some(
                request["only"]
                    .as_u64()
                    .and_then(|id| usize::try_from(id).ok())
                    .ok_or_else(|| CmdError::Params("Choose one question to format.".into()))?,
            )
        };
        if matches!(scope, Scope::Manual) && only.is_some() {
            return Err(CmdError::Params("Manual formatting uses the selected answer choices.".into()));
        }
        Ok(Self { scope, layout, only })
    }

    fn uses_selection(self) -> bool {
        !matches!(self.scope, Scope::All)
    }
}

#[derive(Serialize)]
struct Item {
    id: usize,
    question: String,
    status: Layout,
    changed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    columns: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'static str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    choices: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    choice_order: Vec<usize>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    marked: bool,
}

impl Item {
    fn new(id: usize, question: String) -> Self {
        Self {
            id,
            question,
            status: Layout::Skipped,
            changed: false,
            columns: None,
            reason: None,
            choices: Vec::new(),
            choice_order: Vec::new(),
            marked: false,
        }
    }

    fn skip(&mut self, reason: &'static str) {
        self.status = Layout::Skipped;
        self.changed = false;
        self.reason = Some(reason);
    }
}

struct Change {
    source: Range<usize>,
    paragraphs: Vec<Paragraph>,
}

struct Candidate {
    item: Item,
    change: Option<Change>,
}

fn revision(session: &Session) -> String {
    format!("{}:{}:{}", session.document_id(), session.rev(), session.ime_body_epoch())
}

fn stale() -> CmdError {
    CmdError::Failed("The document changed. Refresh the exam preview.".into())
}

fn plan_revision(session: &Session, plan: &[Candidate], options: Options) -> Result<String, CmdError> {
    let mut hash = DefaultHasher::new();
    options.hash(&mut hash);
    for candidate in plan {
        let edit = candidate.change.as_ref().map(|change| &change.paragraphs);
        let bytes =
            serde_json::to_vec(&(&candidate.item, edit)).map_err(|error| CmdError::Failed(format!("Could not prepare the exam preview. {error}")))?;
        bytes.hash(&mut hash);
    }
    Ok(format!("{}/{:016x}", revision(session), hash.finish()))
}

fn validate_revision(session: &Session, request: &Value) -> Result<(), CmdError> {
    let source = request["revision"].as_str().and_then(|value| value.split_once('/')).map(|(base, _)| base);
    if source.is_some_and(|source| source == revision(session)) { Ok(()) } else { Err(stale()) }
}

fn question_prefix(text: &str) -> bool {
    let trimmed = text.trim_start();
    let digits = trimmed.bytes().take_while(u8::is_ascii_digit).count();
    (1..=6).contains(&digits)
        && trimmed[digits..].strip_prefix(['.', ')']).is_some_and(|tail| tail.starts_with(char::is_whitespace) && !tail.trim().is_empty())
}

#[derive(Clone, Copy)]
enum Marker {
    Letter(u8, u8),
    Bullet(char),
}

fn bullet_marker(ch: char) -> bool {
    matches!(
        ch,
        '•' | '◦'
            | '▪'
            | '▫'
            | '‣'
            | '∙'
            | '·'
            | '●'
            | '○'
            | '⚫'
            | '■'
            | '□'
            | '◼'
            | '◆'
            | '◇'
            | '❖'
            | '➢'
            | '⮚'
            | '✓'
            | '✔'
            | '➔'
            | '–'
            | '—'
            | '-'
            | '*'
    )
}

// Returns the typed marker and the whitespace between it and the answer.
fn label(text: &str) -> Option<(Marker, Range<usize>)> {
    let trimmed = text.trim_start_matches([' ', '\t']);
    let (marker, len) = match trimmed.as_bytes() {
        [letter, punct @ (b')' | b'.'), ..] if letter.is_ascii_alphabetic() => (Marker::Letter(letter.to_ascii_lowercase() - b'a', *punct), 2),
        _ => {
            let ch = trimmed.chars().next().filter(|&ch| bullet_marker(ch))?;
            (Marker::Bullet(ch), ch.len_utf8())
        }
    };
    let rest = &trimmed[len..];
    let whitespace = rest.len() - rest.trim_start_matches([' ', '\t', '\u{a0}']).len();
    let start = text.len() - trimmed.len() + len;
    (whitespace > 0 || rest.is_empty()).then(|| (marker, start..start + whitespace))
}

fn exam_style(paragraph: &Paragraph, role: &str) -> bool {
    paragraph.props.style.as_deref().is_some_and(|style| style.eq_ignore_ascii_case(role))
}

fn choice_ranges(text: &str) -> Vec<Range<usize>> {
    let mut from = 0;
    let mut content = label(text).map_or(0, |(_, delimiter)| delimiter.end);
    let mut ranges = Vec::new();
    for (offset, _) in text.match_indices(['\t', LINE_BREAK]) {
        if offset >= content
            && let Some((_, delimiter)) = label(&text[offset + 1..])
        {
            ranges.push(from..offset);
            from = offset + 1;
            content = from + delimiter.end;
        }
    }
    ranges.push(from..text.len());
    ranges
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChoiceKind {
    Plain,
    Letters,
    Bullets,
    NativeBullets(NumRef),
    NativeLetters(NumRef),
}

impl ChoiceKind {
    fn typed(self) -> bool {
        matches!(self, Self::Letters | Self::Bullets)
    }

    fn native(self) -> Option<NumRef> {
        match self {
            Self::NativeBullets(reference) | Self::NativeLetters(reference) => Some(reference),
            _ => None,
        }
    }
}

struct ChoiceGroup<'a> {
    end: usize,
    choices: Vec<(&'a Paragraph, Range<usize>)>,
    kind: ChoiceKind,
}

fn numbering(doc: &Document, paragraph: &Paragraph) -> Option<NumRef> {
    doc.styles.resolve_para(&paragraph.props).numbering.filter(|n| n.num() != 0)
}

fn letter_format(format: NumFormat) -> bool {
    matches!(format, NumFormat::LowerLetter | NumFormat::UpperLetter)
}

fn native_choice(doc: &Document, paragraph: &Paragraph) -> Option<ChoiceKind> {
    let reference = numbering(doc, paragraph)?;
    let level = doc.numbering.level(reference.num(), reference.level())?;
    match level.format {
        NumFormat::Bullet => Some(ChoiceKind::NativeBullets(reference)),
        format if letter_format(format) => Some(ChoiceKind::NativeLetters(reference)),
        _ => None,
    }
}

fn collect_choices(doc: &Document, start: usize, limit: usize) -> Option<ChoiceGroup<'_>> {
    let first = raw_block(doc, start)?;
    if let Some(kind) = native_choice(doc, first) {
        let reference = kind.native();
        let mut choices = Vec::with_capacity(4);
        for block in doc.body.get(start..limit)? {
            let Some(p) = block.as_para().filter(|p| numbering(doc, p) == reference) else { break };
            if p.text.trim().is_empty() {
                return None;
            }
            choices.push((p, 0..p.len()));
        }
        return (choices.len() >= 2).then_some(ChoiceGroup { end: start + choices.len(), choices, kind });
    }
    let (first_marker, _) = label(&first.text)?;
    let mut choices = Vec::with_capacity(4);
    let mut letters = Vec::with_capacity(4);
    let mut rows = Vec::new();
    let mut end = start;
    for block in doc.body.get(start..limit)? {
        let Some(paragraph) = block.as_para().filter(|p| label(&p.text).is_some()) else { break };
        let row_start = choices.len();
        for range in choice_ranges(&paragraph.text) {
            let text = &paragraph.text[range.clone()];
            let (marker, delimiter) = label(text)?;
            if text[delimiter.end..].trim().is_empty() {
                return None;
            }
            match (first_marker, marker) {
                (Marker::Letter(_, previous), Marker::Letter(letter, current)) if previous == current && letters.len() < 26 => letters.push(letter),
                (Marker::Bullet(previous), Marker::Bullet(current)) if previous == current => {}
                _ => return None,
            }
            choices.push((paragraph, range));
        }
        rows.push(row_start..choices.len());
        end += 1;
    }
    if choices.len() < 2 {
        return None;
    }
    if !letters.iter().enumerate().all(|(index, letter)| index == usize::from(*letter)) {
        // Some exams order labels down each tabbed column, such as a/c above b/d.
        let width = rows.iter().map(Range::len).max()?;
        let down_columns = (0..width).flat_map(|column| rows.iter().filter_map(move |row| (column < row.len()).then_some(row.start + column)));
        if !down_columns.clone().enumerate().all(|(index, choice)| index == usize::from(letters[choice])) {
            return None;
        }
        choices = down_columns.map(|choice| choices[choice].clone()).collect();
    }
    let kind = if letters.is_empty() { ChoiceKind::Bullets } else { ChoiceKind::Letters };
    Some(ChoiceGroup { end, choices, kind })
}

fn collect_plain_choices(doc: &Document, start: usize, end: usize) -> Option<ChoiceGroup<'_>> {
    let mut choices = Vec::with_capacity(4);
    for block in doc.body.get(start..end)? {
        let paragraph = block.as_para()?;
        let stops = paragraph.text.matches('\t').count();
        if stops != 0
            && !paragraph.props.tabs.as_ref().is_some_and(|tabs| {
                tabs.iter().filter(|tab| tab.appearance.align == TabAlign::Left && tab.appearance.leader == TabLeader::None).count() == stops
            })
        {
            return None;
        }
        let mut offset = 0;
        for text in paragraph.text.split('\t') {
            if text.trim().is_empty() || label(text).is_some() {
                return None;
            }
            choices.push((paragraph, offset..offset + text.len()));
            offset += text.len() + 1;
        }
    }
    (choices.len() >= 2).then_some(ChoiceGroup { end, choices, kind: ChoiceKind::Plain })
}

impl ChoiceGroup<'_> {
    fn paragraphs(self) -> Result<Vec<Paragraph>, CmdError> {
        self.choices
            .into_iter()
            .map(|(source, range)| {
                if range.len() == source.len() {
                    return Ok(source.clone());
                }
                let mut choice = slice(source, range.clone())?;
                if range.start != 0 {
                    choice.props.space_before = Some(0.);
                }
                if range.end != source.len() {
                    choice.props.space_after = Some(0.);
                }
                Ok(choice)
            })
            .collect()
    }
}

fn slice(source: &Paragraph, range: Range<usize>) -> Result<Paragraph, CmdError> {
    let mut copy = source.clone();
    copy.split_off(range.end)?;
    let mut piece = copy.split_off(range.start)?;
    piece.mark.clone_from(&source.mark);
    Ok(piece)
}

fn set_separator(paragraph: &mut Paragraph, delimiter: &str) -> Result<(), CmdError> {
    let Some((_, bytes)) = label(&paragraph.text) else { return Err(CmdError::Failed("An answer label changed.".into())) };
    if &paragraph.text[bytes.clone()] != delimiter {
        let face = paragraph.props_of_char(bytes.start).clone();
        paragraph.delete(bytes.start, bytes.end)?;
        paragraph.insert_text(bytes.start, delimiter, &face)?;
    }
    Ok(())
}

fn native_mark_format(paragraph: &Paragraph, level: &Level) -> CharProps {
    let mut format = paragraph.mark.clone();
    format.overlay(&level.chr);
    format
}

fn inline_markers(doc: &Document, answers: &[Paragraph], level: &Level, markers: &[String]) -> Result<Option<Vec<Paragraph>>, CmdError> {
    let mut choices = Vec::with_capacity(answers.len());
    let mut first_marker = None;
    for (answer, marker) in answers.iter().zip(markers) {
        let marker = marker.trim();
        let Some((kind, separator)) = label(marker) else { return Ok(None) };
        if separator.end != marker.len()
            || matches!(kind, Marker::Bullet(_)) != (level.format == NumFormat::Bullet)
            || matches!(kind, Marker::Bullet(ch) if *first_marker.get_or_insert(ch) != ch)
            || answer.text.starts_with([' ', '\t', '\u{a0}'])
        {
            return Ok(None);
        }
        let format = native_mark_format(answer, level);
        if revised(&format) || doc.styles.resolve_char(answer.props.style.as_deref(), &format).hidden {
            return Ok(None);
        }
        let mut choice = answer.clone();
        // A paragraph style can also supply numbering.
        choice.props.numbering = Some(NumRef::new(0, 0));
        choice.insert_text(0, &format!("{marker} "), &format)?;
        choices.push(choice);
    }
    Ok(Some(choices))
}

fn raw_block(doc: &Document, index: usize) -> Option<&Paragraph> {
    doc.body.get(index)?.as_para()
}

fn revised(props: &CharProps) -> bool {
    props.ins.is_some() || props.del.is_some() || props.fmt_change.is_some()
}

fn supported(doc: &Document, paragraph: &Paragraph) -> bool {
    let style = doc.styles.resolve_para(&paragraph.props);
    paragraph.section.is_none()
        && paragraph.objects.is_empty()
        && paragraph.props.fmt_change.is_none()
        && !revised(&paragraph.mark)
        && !paragraph.run_ranges().any(|(_, props)| revised(props) || doc.styles.resolve_char(paragraph.props.style.as_deref(), props).hidden)
        && !paragraph.text.contains([PAGE_BREAK, COLUMN_BREAK])
        && !style.page_break_before
        && !style.bidi
        && style.frame.is_none()
        && style.drop_cap == 0
}

fn selection_range(session: &Session, options: Options) -> Result<Option<(&Pos, &Pos)>, CmdError> {
    if !options.uses_selection() {
        return Ok(None);
    }
    let (a, b) = session.sel.ordered_refs();
    if a == b
        || a.story != StoryRef::Body
        || b.story != StoryRef::Body
        || a.path.depth() != 0
        || b.path.depth() != 0
        || session.column_segments().is_some()
        || session.cell_range().is_some()
    {
        return Err(CmdError::Failed("Select complete questions in the main document first.".into()));
    }
    Ok(Some((a, b)))
}

fn anchor(index: usize, off: usize) -> Pos {
    Pos::new(StoryRef::Body, Path::top(index), off)
}

fn only_edge_space(doc: &Document, from: &Pos, to: &Pos) -> bool {
    from.path == to.path
        && doc
            .para(StoryRef::Body, &from.path)
            .and_then(|p| p.text.get(from.off..to.off))
            .is_some_and(|gap| gap.chars().all(|ch| matches!(ch, ' ' | '\t' | '\u{a0}')))
}

fn covers_selection(doc: &Document, start: &Pos, end: &Pos, first: &Pos, last: &Pos) -> bool {
    (start <= first || only_edge_space(doc, first, start)) && (end >= last || only_edge_space(doc, end, last))
}

fn paragraph_layout(doc: &Document, section: &SectionProps, paragraph: &Paragraph, width: f32) -> layout::ParaLayout {
    layout_para(
        paragraph,
        &ParaEnv {
            doc,
            fields: &FieldCtx::default(),
            table: None,
            label: None,
            width,
            grid: Grid::of(doc, section),
            space_before: 0.,
            read_line_spacing: None,
            exclusions: &[],
            fit_objects: false,
            fitted: &[],
            eq_number: 0,
            numeral: NumeralMode::Arabic,
            proofing: None,
            typing_word: None,
            show_hidden: false,
            hide_deleted: HideDeleted::ALL,
            field_codes: false,
            joined: false,
        },
    )
}

fn tab(pos: f32, align: TabAlign) -> TabStop {
    TabStop { pos, appearance: (align, TabLeader::None).into() }
}

fn set_tabs(doc: &Document, paragraph: &mut Paragraph, stops: &[f32]) {
    paragraph.props.tabs = None;
    let inherited = doc.styles.resolve_para(&paragraph.props).tabs;
    let mut direct = inherited
        .iter()
        .filter(|old| !stops.iter().any(|pos| (*pos - old.pos).abs() < TAB_POS_EPS))
        .map(|old| tab(old.pos, TabAlign::Clear))
        .chain(stops.iter().map(|pos| tab(*pos, TabAlign::Left)))
        .collect::<Vec<_>>();
    direct.sort_by(|a, b| a.pos.total_cmp(&b.pos));
    paragraph.props.tabs = (!direct.is_empty()).then_some(direct);
}

fn twip(points: f32) -> f32 {
    (points * 20.).round() / 20.
}

fn set_stacked(doc: &Document, section: &SectionProps, options: &mut [Paragraph], width: f32, kind: ChoiceKind) -> Result<(), CmdError> {
    let labeled = kind.typed();
    let mut hang = 0.;
    if labeled {
        hang = MIN_HANGING;
        for paragraph in options.iter() {
            let Some((_, delimiter)) = label(&paragraph.text) else { continue };
            let mut marker = slice(paragraph, 0..delimiter.start)?;
            marker.props.indent_left = Some(0.);
            marker.props.indent_first = Some(0.);
            marker.props.indent_right = Some(0.);
            marker.props.align = Some(Align::Left);
            marker.props.cancel_char_indents(true, true, true);
            let shaped = paragraph_layout(doc, section, &marker, width);
            if let Some(line) = shaped.lines.first() {
                hang = hang.max(line.visual_end_x() - line.left + LABEL_GAP);
            }
        }
    }
    let hang = twip(hang.min((width / 4.).max(1.)));
    for paragraph in options {
        let original = doc.styles.resolve_para(&paragraph.props);
        if original.keep_next {
            paragraph.props.keep_next = Some(false);
        }
        if !original.keep_lines {
            paragraph.props.keep_lines = Some(true);
        }
        if kind.native().is_some() {
            paragraph.touch();
            continue;
        }
        let left = (original.indent_left + original.indent_first).max(0.);
        paragraph.props.align = Some(Align::Left);
        paragraph.props.indent_left = Some(twip(left + hang));
        paragraph.props.indent_first = Some(-hang);
        paragraph.props.cancel_char_indents(true, false, true);
        if labeled {
            set_tabs(doc, paragraph, &[twip(left + hang)]);
            set_separator(paragraph, "\t")?;
        } else {
            set_tabs(doc, paragraph, &[]);
        }
        paragraph.touch();
    }
    Ok(())
}

fn same_for_compact(options: &[Paragraph]) -> bool {
    fn base(paragraph: &Paragraph) -> document::props::ParaProps {
        let mut props = paragraph.props.clone();
        props.tabs = None;
        props.indent_first = None;
        props.indent_left = None;
        props.cancel_char_indents(true, false, true);
        props.keep_next = None;
        props.space_before = None;
        props.space_after = None;
        props.align = None;
        props
    }
    let Some(first) = options.first() else { return false };
    let props = base(first);
    options.iter().all(|p| base(p) == props && p.mark == first.mark)
}

fn compact_choice(source: &Paragraph, labeled: bool) -> Result<Option<Paragraph>, CmdError> {
    let offset = if labeled { label(&source.text).map_or(0, |(_, delimiter)| delimiter.end) } else { 0 };
    let text = &source.text[offset..];
    let unpadded = text.trim_end_matches([' ', '\t', '\u{a0}']);
    // Replace padding from a previous tabbed layout when building the new row.
    let text = if text[unpadded.len()..].contains('\t') { unpadded } else { text };
    if text.contains(['\t', LINE_BREAK]) {
        return Ok(None);
    }

    let mut choice = source.clone();
    let end = offset + text.len();
    if end < choice.len() {
        choice.delete(end, choice.len())?;
    }
    if labeled {
        set_separator(&mut choice, " ")?;
    }
    Ok(Some(choice))
}

fn column_first_order(count: usize, columns: usize) -> Vec<usize> {
    // Put any extra choices in the leftmost columns, so empty cells fall at the end.
    let height = count / columns;
    let extra = count % columns;
    (0..count.div_ceil(columns))
        .flat_map(|row| {
            (0..columns).filter_map(move |column| {
                let column_height = height + usize::from(column < extra);
                (row < column_height).then_some(column * height + column.min(extra) + row)
            })
        })
        .collect()
}

fn column_rows(
    doc: &Document,
    section: &SectionProps,
    options: &[Paragraph],
    width: f32,
    columns: u8,
    labeled: bool,
    choice_order: &[usize],
) -> Result<Option<Vec<Paragraph>>, CmdError> {
    if !same_for_compact(options) {
        return Ok(None);
    }
    let original = doc.styles.resolve_para(&options[0].props);
    let left = twip((original.indent_left + original.indent_first).max(0.));
    let available = width - left - original.indent_right.max(0.) - original.padding[1] - original.padding[3];
    let slot = available / f32::from(columns);
    if slot < COMPACT_GAP {
        return Ok(None);
    }
    let mut chunks = choice_order.chunks(usize::from(columns)).peekable();
    let mut rows = Vec::with_capacity(chunks.len());
    while let Some([first, rest @ ..]) = chunks.next() {
        let first = &options[*first];
        let Some(mut paragraph) = compact_choice(first, labeled)? else { return Ok(None) };
        paragraph.props.align = Some(Align::Left);
        paragraph.props.indent_left = Some(left);
        paragraph.props.indent_first = Some(0.);
        paragraph.props.cancel_char_indents(true, false, true);
        let keep_next = chunks.peek().is_some();
        if doc.styles.resolve_para(&first.props).keep_next != keep_next {
            paragraph.props.keep_next = Some(keep_next);
        }
        let stops = (1..=rest.len()).map(|index| twip(left + slot * index as f32)).collect::<Vec<_>>();
        set_tabs(doc, &mut paragraph, &stops);
        let mut bounds = Vec::with_capacity(rest.len());
        for &index in rest {
            let Some(next) = compact_choice(&options[index], labeled)? else { return Ok(None) };
            let end = paragraph.len();
            let format = paragraph.props_at(end).clone();
            paragraph.insert_text(end, "\t", &format)?;
            bounds.push(end..end + 1);
            paragraph.append(next);
        }
        if let Some(&last) = rest.last() {
            paragraph.props.space_after = options[last].props.space_after;
        }
        let shaped = paragraph_layout(doc, section, &paragraph, width);
        let [line] = shaped.lines.as_slice() else { return Ok(None) };
        let right = twip(left + slot * (rest.len() + 1) as f32);
        if line.rtl || line.stop < paragraph.len() || line.visual_end_x() > right + 0.01 {
            return Ok(None);
        }
        for (limits, position) in bounds.into_iter().zip(stops) {
            if !shaped
                .x_of(0, limits.start)
                .zip(shaped.x_of(0, limits.end))
                .is_some_and(|(before, after)| before + COMPACT_GAP <= position + 0.01 && (after - position).abs() < 0.25)
            {
                return Ok(None);
            }
        }
        paragraph.touch();
        rows.push(paragraph);
    }
    Ok(Some(rows))
}

fn display_choice(text: &str) -> String {
    text.replace('\t', " ")
}

fn wraps_alongside(block: &Block) -> bool {
    match block {
        Block::Text(p) => p.objects.iter().any(|object| {
            object.frame().is_some_and(|(_, _, frame)| !frame.hidden && matches!(frame.wrap, Wrap::Square | Wrap::Tight | Wrap::Through))
        }),
        Block::Grid(table) => table.props.float.is_some(),
    }
}

fn wrapping_sections(doc: &Document, sections: &[(usize, &SectionProps)]) -> Vec<bool> {
    let header_float = doc
        .parts
        .values()
        .filter(|part| matches!(part.kind, PartKind::Header | PartKind::Footer))
        .any(|part| part.blocks.iter().any(|block| wraps_alongside(block)));
    if header_float {
        return vec![true; sections.len()];
    }

    // Continuous and next-column sections may still share a page, so an
    // exclusion in one of them can narrow a paragraph in its neighbor.
    let mut wrapping = Vec::with_capacity(sections.len());
    let mut begin = 0;
    for (index, (end, section)) in sections.iter().enumerate() {
        if index != 0 && !matches!(section.start, SectionStart::Continuous | SectionStart::NextColumn) {
            begin = index;
        }
        let start = index.checked_sub(1).map_or(0, |i| sections[i].0 + 1);
        let wraps = doc.body.get(start..end + 1).is_some_and(|blocks| blocks.iter().any(|block| wraps_alongside(block)));
        wrapping.push(wraps || wrapping.get(begin).copied().unwrap_or(false));
        if wraps {
            wrapping[begin..].fill(true);
        }
    }
    wrapping
}

struct FormatContext<'a> {
    doc: &'a Document,
    sections: Vec<(usize, &'a SectionProps)>,
    wrapping: Vec<bool>,
    layout: LayoutRequest,
    letter_lists: OnceCell<LetterLists<'a>>,
}

impl FormatContext<'_> {
    fn prepare(&self, mut item: Item, source: Range<usize>, group: ChoiceGroup<'_>, question: Option<&Paragraph>) -> Result<Candidate, CmdError> {
        let kind = group.kind;
        let lettered = matches!(kind, ChoiceKind::Letters | ChoiceKind::NativeLetters(_));
        let closing_choice = if lettered {
            raw_block(self.doc, group.end - 1).and_then(|last| {
                group
                    .choices
                    .iter()
                    .position(|(p, range)| std::ptr::eq(*p, last) && range.end == last.len())
                    .map(|index| (index, last.props.space_after))
            })
        } else {
            None
        };
        let mut answers = group.paragraphs()?;
        let native = kind.native().and_then(|reference| self.doc.numbering.level(reference.num(), reference.level()).map(|level| (reference, level)));
        let (markers, can_inline) = if let Some((reference, level)) = native {
            let (markers, compact) = if matches!(kind, ChoiceKind::NativeLetters(_)) {
                let lists = self.letter_lists.get_or_init(|| LetterLists::build(self.doc));
                let Some(choices) = lists.choices(reference, source.end - answers.len()..source.end) else {
                    item.skip("The Word list must start at A and use consecutive letter labels.");
                    return Ok(Candidate { item, change: None });
                };
                choices
            } else {
                let all_bullets =
                    (0..9).filter_map(|depth| self.doc.numbering.level(reference.num(), depth)).all(|level| level.format == NumFormat::Bullet);
                (vec![level.text.as_str(); answers.len()], all_bullets)
            };
            let markers: Vec<_> = answers
                .iter()
                .zip(markers)
                .map(|(paragraph, marker)| {
                    let format = native_mark_format(paragraph, level);
                    let face = self.doc.styles.resolve_char(paragraph.props.style.as_deref(), &format);
                    symbol_fonts::map_text(&face.font, marker)
                })
                .collect();
            (markers, compact && level.picture.is_none())
        } else {
            (Vec::new(), false)
        };
        item.marked = kind != ChoiceKind::Plain;
        item.choices = answers
            .iter()
            .enumerate()
            .map(|(index, p)| {
                let text = display_choice(&p.text);
                if let Some((reference, level)) = native {
                    let marker = &markers[index];
                    if level.format == NumFormat::Bullet
                        && (level.picture.is_some() || marker.trim().is_empty() || marker.chars().any(|ch| matches!(ch, '\u{e000}'..='\u{f8ff}')))
                    {
                        return format!("{} {text}", default_bullet(usize::from(reference.level())));
                    }
                    format!("{marker} {text}")
                } else {
                    text
                }
            })
            .collect();
        let section_index = self.sections.partition_point(|(index, _)| *index < source.start);
        let section = self.sections.get(section_index).map_or(&self.doc.last_section, |(_, section)| *section);
        // The question can reflow into another column. Use the narrowest column it could occupy.
        let width = section.column_boxes().into_iter().map(|(_, width)| width).reduce(f32::min).unwrap_or_else(|| section.text_width());
        let across_wrap = self.wrapping.get(section_index).copied().unwrap_or(false);
        let requested: &[u8] = match &self.layout {
            LayoutRequest::Auto if answers.len() == 2 => &[2],
            LayoutRequest::Auto if answers.len() == 3 => &[3, 2],
            LayoutRequest::Auto => &[4, 2],
            LayoutRequest::Stacked => &[],
            LayoutRequest::Columns(count) => std::slice::from_ref(count),
        };
        item.status = Layout::Stacked;
        item.columns = Some(1);
        let mut native_needs_lines = false;
        if !across_wrap && !requested.is_empty() {
            let inline =
                if let Some((_, level)) = native.filter(|_| can_inline) { inline_markers(self.doc, &answers, level, &markers)? } else { None };
            native_needs_lines = native.is_some() && inline.is_none();
            if !native_needs_lines {
                let choices = inline.as_deref().unwrap_or(&answers);
                for &columns in requested {
                    let choice_order = if lettered { column_first_order(choices.len(), usize::from(columns)) } else { (0..choices.len()).collect() };
                    if let Some(rows) = column_rows(self.doc, section, choices, width, columns, item.marked, &choice_order)? {
                        item.status = Layout::Compact;
                        item.columns = Some(columns);
                        if lettered {
                            item.choice_order = choice_order;
                        }
                        answers = rows;
                        break;
                    }
                }
            }
        }
        if item.status == Layout::Stacked {
            if matches!(self.layout, LayoutRequest::Columns(_)) {
                item.reason = Some(if across_wrap {
                    "Text wraps around an object in this section. The choices use full-width lines."
                } else if native_needs_lines {
                    "One choice per line preserves the Word list labels."
                } else if !same_for_compact(&answers) {
                    "The choices use different paragraph formatting. The choices use full-width lines."
                } else {
                    "At least one choice does not fit on one line in the requested columns. The choices use full-width lines."
                });
            }
            set_stacked(self.doc, section, &mut answers, width, kind)?;
        }
        if let Some((closing, space_after)) = closing_choice
            && let Some((bottom, earlier)) = answers.split_last_mut()
        {
            let row = if item.choice_order.is_empty() {
                Some(closing)
            } else {
                item.choice_order.chunks(usize::from(item.columns.unwrap_or(1))).position(|row| row.last() == Some(&closing))
            };
            if let Some(previous) = row.and_then(|index| earlier.get_mut(index)) {
                previous.props.space_after = bottom.props.space_after;
            }
            bottom.props.space_after = space_after;
        }
        if let Some(question) = question {
            let mut stem = question.clone();
            if !self.doc.styles.resolve_para(&question.props).keep_next {
                stem.props.keep_next = Some(true);
                stem.touch();
            }
            answers.insert(0, stem);
        }
        item.changed = answers.len() != source.len() || source.clone().zip(&answers).any(|(i, p)| raw_block(self.doc, i) != Some(p));
        let change = item.changed.then_some(Change { source, paragraphs: answers });
        Ok(Candidate { item, change })
    }
}

fn table_has_choices(doc: &Document, block: &Block) -> bool {
    block.as_table().is_some_and(|table| {
        table
            .rows
            .iter()
            .flat_map(|row| &row.cells)
            .flat_map(|cell| cell.blocks.iter())
            .take(8)
            .filter_map(|block| block.as_para())
            .any(|p| matches!(label(&p.text), Some((Marker::Letter(0, _) | Marker::Bullet(_), _))) || native_choice(doc, p).is_some())
    })
}

fn continues_list(doc: &Document, kind: ChoiceKind, paragraph: &Paragraph) -> bool {
    match kind {
        ChoiceKind::Bullets => matches!(label(&paragraph.text), Some((Marker::Bullet(_), _))),
        ChoiceKind::NativeBullets(reference) | ChoiceKind::NativeLetters(reference) => {
            native_choice(doc, paragraph).and_then(ChoiceKind::native).is_some_and(|next| next.num() == reference.num())
        }
        _ => false,
    }
}

fn marked_continuation(doc: &Document, kind: ChoiceKind, paragraph: &Paragraph) -> bool {
    match kind {
        ChoiceKind::Plain => false,
        ChoiceKind::Letters => {
            matches!(label(&paragraph.text), Some((Marker::Letter(1.., _) | Marker::Bullet(_), _))) || native_choice(doc, paragraph).is_some()
        }
        _ => label(&paragraph.text).is_some() || native_choice(doc, paragraph).is_some(),
    }
}

fn build_plan(session: &Session, options: Options) -> Result<Vec<Candidate>, CmdError> {
    let scope = selection_range(session, options)?;
    let doc = &session.doc;
    let protected = doc.settings.track_changes || doc.settings.protection.is_some();
    let controls = doc.control_ranges(StoryRef::Body);
    let sections = doc.sections();
    let wrapping = wrapping_sections(doc, &sections);
    let formatter = FormatContext { doc, sections, wrapping, layout: options.layout, letter_lists: OnceCell::new() };
    let safety_issue = |source: Range<usize>, start: &Pos, end: &Pos| -> Option<&'static str> {
        if protected {
            return Some("This document is protected or is tracking changes.");
        }
        if source.filter_map(|i| raw_block(doc, i)).any(|p| !supported(doc, p))
            || controls.iter().any(|span| &span.start <= end && &span.end >= start)
        {
            return Some("This group contains a break, control, or other formatting that needs review.");
        }
        None
    };
    let numbered = |paragraph: &Paragraph| numbering(doc, paragraph).is_some();

    if matches!(options.scope, Scope::Manual) {
        let (start, end) = scope.ok_or_else(|| CmdError::Failed("Select two or more complete answer choices first.".into()))?;
        let id = start.path.last();
        let mut item = Item::new(id, "Selected answer choices".into());
        let selected_end = end.path.last() + usize::from(end.off != 0);
        let with_stem = raw_block(doc, id)
            .filter(|p| {
                label(&p.text).is_none()
                    && native_choice(doc, p).is_none()
                    && (question_prefix(&p.text) || exam_style(p, "ExamQuestion") || numbered(p))
            })
            .and_then(|_| collect_choices(doc, id + 1, selected_end));
        let group = if let Some(group) = with_stem {
            Some((id + 1, group))
        } else {
            collect_choices(doc, id, selected_end).or_else(|| collect_plain_choices(doc, id, selected_end)).map(|group| (id, group))
        };
        if let Some((choice_start, group)) = group {
            let source = choice_start..group.end;
            let first = anchor(choice_start, 0);
            let last = anchor(group.end - 1, raw_block(doc, group.end - 1).map_or(0, Paragraph::len));
            let complete = group.end == selected_end && covers_selection(doc, start, end, &first, &last);
            let continues = raw_block(doc, group.end).is_some_and(|p| marked_continuation(doc, group.kind, p));
            let starts_mid_list = choice_start.checked_sub(1).and_then(|i| raw_block(doc, i)).is_some_and(|p| continues_list(doc, group.kind, p));
            if complete && !continues && !starts_mid_list {
                if group.kind.native().is_none() && group.choices.iter().any(|(p, _)| numbered(p)) {
                    item.skip("Choose answers with consecutive letter labels or matching bullets.");
                } else if let Some(reason) = safety_issue(source.clone(), &first, &last) {
                    item.skip(reason);
                } else {
                    return Ok(vec![formatter.prepare(item, source, group, None)?]);
                }
                return Ok(vec![Candidate { item, change: None }]);
            }
        }
        item.skip("Select two or more complete choices with consecutive letter labels, with bullets, or as separate paragraphs.");
        return Ok(vec![Candidate { item, change: None }]);
    }

    let mut result = Vec::new();
    for (id, block) in doc.body.iter().enumerate() {
        if options.only.is_some_and(|only| only != id) {
            continue;
        }
        let Some(question) = block.as_para() else { continue };
        let exam_question = exam_style(question, "ExamQuestion");
        let text = question.text.trim();
        if text.is_empty()
            || label(text).is_some()
            || (native_choice(doc, question).is_some() && !exam_question)
            || exam_style(question, "ExamChoice")
            || !(exam_question || numbered(question) || question_prefix(text))
        {
            continue;
        }
        let Some(next) = doc.body.get(id + 1) else { continue };
        let first = next.as_para();
        let styled = exam_question || first.is_some_and(|p| exam_style(p, "ExamChoice"));
        let confidently_question = options.uses_selection() || styled || text.ends_with('?');
        let list_choices = first.is_some_and(numbered);
        let table_choices = confidently_question && table_has_choices(doc, next);
        if !table_choices && !first.is_some_and(|p| label(&p.text).is_some() || exam_style(p, "ExamChoice") || (list_choices && confidently_question))
        {
            continue;
        }
        let group = collect_choices(doc, id + 1, doc.body.len());
        let end = group.as_ref().map_or(id + 2, |group| group.end);
        let start_pos = anchor(id, 0);
        let end_pos = if table_choices { anchor(id, question.len()) } else { anchor(end - 1, raw_block(doc, end - 1).map_or(0, Paragraph::len)) };
        if scope.is_some_and(|(a, b)| b <= &start_pos || a >= &end_pos) {
            continue;
        }
        let mut item = Item::new(id, question.plain_text());
        let source = id..end;
        // A gap or a change in numbering can hide part of a choice group.
        let continuation = doc
            .body
            .get(end..)
            .and_then(|rest| rest.iter().find(|block| !block.as_para().is_some_and(|p| p.text.trim().is_empty())).and_then(|block| block.as_para()));
        let unparsed_continuation =
            continuation.is_some_and(|p| {
                matches!(label(&p.text), Some((Marker::Letter(1.., _), _)))
                    || (exam_style(p, "ExamChoice") && label(&p.text).is_none())
                    || group.as_ref().is_some_and(|group| continues_list(doc, group.kind, p))
            }) || group.as_ref().is_some_and(|group| raw_block(doc, end).is_some_and(|p| marked_continuation(doc, group.kind, p)));
        let native_continuation = continuation
            .and_then(|p| numbering(doc, p))
            .and_then(|n| doc.numbering.level(n.num(), n.level()))
            .is_some_and(|level| letter_format(level.format));
        let reason = if scope.is_some_and(|(a, b)| !covers_selection(doc, a, b, &start_pos, &end_pos)) {
            Some("The selection includes only part of this question.")
        } else if !confidently_question {
            Some("This may be a numbered outline. Select the complete question to format it.")
        } else if table_choices {
            Some("This question has choices in a table. Review its table layout in the document.")
        } else if native_continuation
            || (list_choices && first.is_some_and(|p| native_choice(doc, p).is_none()))
            || group.as_ref().is_some_and(|group| group.kind.native().is_none() && group.choices.iter().any(|(p, _)| numbered(p)))
        {
            Some("Use consecutive letter labels or matching bullets for the choices.")
        } else if group.is_none() || unparsed_continuation {
            Some("Expected two or more choices with consecutive letter labels or matching bullets, with no gaps or empty choices.")
        } else {
            safety_issue(source.clone(), &start_pos, &end_pos)
        };
        if let Some(reason) = reason {
            item.skip(reason);
            result.push(Candidate { item, change: None });
        } else if let Some(group) = group {
            result.push(formatter.prepare(item, source, group, Some(question))?);
        }
        if result.len() > QUESTION_LIMIT {
            return Err(CmdError::Failed(format!("Select a range with at most {QUESTION_LIMIT} exam questions.")));
        }
    }
    Ok(result)
}

pub(super) fn preview(session: &mut Session, request: &Value) -> CmdResult {
    let options = Options::parse(request)?;
    let plan = build_plan(session, options)?;
    let revision = plan_revision(session, &plan, options)?;
    let items = plan.into_iter().map(|candidate| candidate.item).collect::<Vec<_>>();
    let mut report = json!({ "revision": revision, "items": items });
    if options.uses_selection() {
        report["selection"] = json!(session.sel);
    }
    Ok(report)
}

pub(super) fn apply(session: &mut Session, request: &Value) -> CmdResult {
    validate_revision(session, request)?;
    let options = Options::parse(request)?;
    if options.uses_selection() && request["selection"] != json!(session.sel) {
        return Err(CmdError::Failed("The selection changed. Refresh the exam preview.".into()));
    }
    let excluded: HashSet<usize> = if request["excluded"].is_null() {
        HashSet::new()
    } else {
        serde_json::from_value(request["excluded"].clone()).map_err(|e| CmdError::Params(format!("Invalid excluded questions. {e}")))?
    };
    let plan = build_plan(session, options)?;
    if request["revision"].as_str() != Some(&plan_revision(session, &plan, options)?) {
        return Err(stale());
    }
    let changes =
        plan.into_iter().filter(|candidate| !excluded.contains(&candidate.item.id)).filter_map(|candidate| candidate.change).collect::<Vec<_>>();
    if let Some(first) = changes.first() {
        let selection = if matches!(options.scope, Scope::Selection) && options.only.is_some() {
            let remap = |point: &Pos| {
                let block = point.path.last();
                if block >= first.source.end {
                    return anchor(block - first.source.len() + first.paragraphs.len(), point.off);
                }
                if block == first.source.end - 1
                    && let Some(last) = first.paragraphs.last()
                {
                    return anchor(first.source.start + first.paragraphs.len() - 1, last.len());
                }
                point.clone()
            };
            Selection::new(remap(&session.sel.drag.start), remap(&session.sel.drag.end))
        } else {
            Selection::caret(anchor(first.source.start, 0))
        };
        if changes.iter().any(|c| c.source.len() != c.paragraphs.len()) {
            session.note_body_replaced();
            session.find.clear_results();
        }
        for change in changes.into_iter().rev() {
            replace_question(&mut session.doc, change)?;
        }
        session.sel = selection;
        session.goal_x = None;
        session.page_hint = 0;
    }
    sel_result(session)
}

// Comments, bookmarks, note references and drawing anchors live in their source
// paragraphs. The planner excludes edited groups containing any of those markers.
// Unedited paragraphs move with their own markers when their block index changes.
fn replace_question(doc: &mut Document, change: Change) -> Result<(), CmdError> {
    let start = change.source.start;
    let original_count = change.source.len();
    let final_count = change.paragraphs.len();
    for i in (start + final_count..change.source.end).rev() {
        doc.remove_block(StoryRef::Body, &Path::top(i))?;
    }
    for (i, paragraph) in change.paragraphs.into_iter().enumerate() {
        let path = Path::top(start + i);
        if i >= original_count {
            doc.insert_block(StoryRef::Body, &path, Block::Text(paragraph))?;
        } else if doc.para(StoryRef::Body, &path) != Some(&paragraph) {
            *doc.para_mut(StoryRef::Body, &path)? = paragraph;
        }
    }
    Ok(())
}

pub(super) fn go_to(session: &mut Session, request: &Value) -> CmdResult {
    validate_revision(session, request)?;
    let id = request["id"].as_u64().and_then(|id| usize::try_from(id).ok()).ok_or_else(|| CmdError::Params("Choose a question to review.".into()))?;
    if raw_block(&session.doc, id).is_none() {
        return Err(CmdError::Failed("The question is no longer available.".into()));
    }
    session.sel = Selection::caret(anchor(id, 0));
    session.goal_x = None;
    session.page_hint = 0;
    sel_result(session)
}
