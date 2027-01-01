//! Bounded formatting pages and style entries for Word binary files.

use document::{
    CharProps, Document, ParaProps, Rgb, Style, StyleKind, StyleSheet, TextColor,
    encoding::{charset_code_page, windows_byte},
    props::{
        Align, Border, BorderStyle, BreakClear, EmphasisMark, Highlight, LineSpacing, NumRef, RowProps, RunShading, TabAlign, TabLeader, TabStop,
        TextAlignment, Underline, VertAlign,
    },
    styles::{TablePart, TableStyleParts},
};
use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    sync::Arc,
};

use crate::stream::{Source, long, short, window};

pub(crate) mod groups;
mod legacy_lists;
mod revisions;
pub(crate) mod shading;
mod table_styles;

use legacy_lists::LegacyLists;
use revisions::{PropertyHistory, RevisionMarks, Revisions};

pub(crate) struct Modifiers<'a> {
    tail: &'a [u8],
    old: bool,
    phase: ModifierPhase<'a>,
    links: Vec<(usize, &'a [u8])>,
    data: Option<&'a [u8]>,
    linked_bytes: usize,
}

#[derive(Clone, Copy)]
enum OverlayCategory {
    Character,
    Paragraph,
}

enum ModifierPhase<'a> {
    Direct { overlay: Option<(&'a [u8], OverlayCategory)> },
    Overlay(OverlayCategory),
    Finished,
}

impl<'a> Modifiers<'a> {
    pub fn new(bytes: &'a [u8], old: bool) -> Self {
        Self { tail: bytes, old, phase: ModifierPhase::Direct { overlay: None }, links: Vec::new(), data: None, linked_bytes: 0 }
    }

    fn with_overlay(mut self, bytes: &'a [u8], category: OverlayCategory) -> Self {
        self.phase = ModifierPhase::Direct { overlay: (!bytes.is_empty()).then_some((bytes, category)) };
        self
    }

    pub(super) fn with_data(mut self, data: Option<&'a [u8]>) -> Self {
        self.data = data;
        self
    }

    /// Return None for a truncated operand. End-of-group is Some(None).
    pub fn entry(&mut self) -> Option<Option<(u16, &'a [u8])>> {
        loop {
            if let Some((code, value)) = self.next_record()? {
                let relevant = match self.phase {
                    ModifierPhase::Overlay(OverlayCategory::Character) => (code >> 10) & 7 == 2,
                    ModifierPhase::Overlay(OverlayCategory::Paragraph) => matches!((code >> 10) & 7, 1 | 5),
                    ModifierPhase::Direct { .. } => true,
                    ModifierPhase::Finished => return Some(None),
                };
                if relevant {
                    if matches!(code, 0x646b | 0x6646) {
                        // Word can chain table properties and large paragraph
                        // formatting. Remember suspended readers to detect
                        // cycles without scanning any part of the Data stream.
                        let data = self.data?;
                        let offset = long(value, 0).ok()?;
                        if self.links.len() == 16 || self.links.iter().any(|&(active, _)| active == offset) {
                            return None;
                        }
                        let count = usize::from(short(data, offset).ok()?);
                        self.linked_bytes = self.linked_bytes.checked_add(count)?;
                        if self.linked_bytes > u16::MAX as usize {
                            return None;
                        }
                        let group = window(data, offset.checked_add(2)?, count).ok()?;
                        self.links.push((offset, std::mem::replace(&mut self.tail, group)));
                    } else {
                        return Some(Some((code, value)));
                    }
                }
            } else if let Some((_, remainder)) = self.links.pop() {
                self.tail = remainder;
            } else {
                match self.phase {
                    ModifierPhase::Direct { overlay: Some((bytes, category)) } => {
                        self.tail = bytes;
                        self.phase = ModifierPhase::Overlay(category);
                    }
                    ModifierPhase::Direct { overlay: None } | ModifierPhase::Overlay(_) | ModifierPhase::Finished => {
                        self.phase = ModifierPhase::Finished;
                        return Some(None);
                    }
                }
            }
        }
    }

    fn next_record(&mut self) -> Option<Option<(u16, &'a [u8])>> {
        if self.tail.is_empty() || self.tail == [0] {
            return Some(None);
        }
        let (code, args) =
            if self.old { (u16::from(*self.tail.first()?), self.tail.get(1..)?) } else { (short(self.tail, 0).ok()?, self.tail.get(2..)?) };
        let length = if self.old {
            match code {
                0x05 | 0x08 | 0x0d | 0x0e | 0x18 | 0x19 | 0x1d | 0x25 | 0x2c | 0x33 | 0x55..=0x5c | 0x5e | 0x62 | 0x68 | 0x75 | 0xb7 | 0xb9 => 1,
                0x10
                | 0x11
                | 0x13
                | 0x15
                | 0x16
                | 0x1a
                | 0x1b
                | 0x26..=0x29
                | 0x2f
                | 0x50
                | 0x5d
                | 0x60
                | 0x61
                | 0x63
                | 0x6b
                | 0xb6
                | 0xb8
                | 0xbd
                | 0xc0 => 2,
                0x14 => 4,
                0x0c | 0x0f | 0x44 | 0xbf => 1 + usize::from(*args.first()?),
                0xbe => 1 + usize::from(short(args, 0).ok()?),
                _ => crate::legacy_sections::modifier(code)?.1,
            }
        } else if code == 0xd608 {
            1 + usize::from(short(args, 0).ok()?)
        } else {
            match code >> 13 {
                0 | 1 => 1,
                2 | 4 | 5 => 2,
                3 => 4,
                6 if code == 0xc615 && args.first() == Some(&255) => {
                    let inserted = 2 + 4 * usize::from(*args.get(1)?);
                    inserted + 1 + 3 * usize::from(*args.get(inserted)?)
                }
                6 => 1 + usize::from(*args.first()?),
                7 => 3,
                _ => return None,
            }
        };
        let (value, rest) = args.split_at_checked(length)?;
        self.tail = rest;
        Some(Some((if self.old { legacy_opcode(code) } else { code }, value)))
    }
}

fn legacy_opcode(op: u16) -> u16 {
    match op {
        0x55 => 0x0835,
        0x56 => 0x0836,
        0x5a => 0x083a,
        0x5b => 0x083b,
        0x5d => 0x4a4f,
        0x5e => 0x2a3e,
        0x62 => 0x2a42,
        0x63 => 0x4a43,
        0x05 => 0x2403,
        0x08 => 0x2406,
        0x10 => 0x840e,
        0x11 => 0x840f,
        0x13 => 0x8411,
        0x14 => 0x6412,
        0x18 => 0x2416,
        0x19 => 0x2417,
        0xb6 => 0x5400,
        0xbd => 0x9407,
        0xbe => 0xd608,
        _ => crate::legacy_sections::modifier(op).map_or(op, |(code, _)| code),
    }
}

#[derive(Clone, Copy, Default)]
struct Run<'a> {
    begin: usize,
    end: usize,
    style: usize,
    bytes: &'a [u8],
}

fn fkp<'a>(source: &'a Source, paragraph: bool) -> Option<Vec<Run<'a>>> {
    let directory = source.record(if paragraph { 13 } else { 12 }).ok()?;
    if directory.is_empty() {
        return Some(vec![]);
    }
    let legacy = source.legacy();
    let index_width = if legacy { 2 } else { 4 };
    let row_width = if !paragraph {
        1
    } else if legacy {
        7
    } else {
        13
    };
    let len = directory.len().checked_sub(4)?;
    if !len.is_multiple_of(4 + index_width) {
        return None;
    }
    let pages = len / (4 + index_width);
    if pages > 100_000 {
        return None;
    }
    let positions = 4 * (pages + 1);
    let mut seen = HashSet::new();
    let mut runs = Vec::new();
    for i in 0..pages {
        let at = positions + index_width * i;
        let number = if legacy { usize::from(short(directory, at).ok()?) } else { long(directory, at).ok()? & 0x003f_ffff };
        if !seen.insert(number) {
            continue;
        }
        let page = window(source.word(), number.checked_mul(512)?, 512).ok()?;
        let count = usize::from(page[511]);
        let offsets = (count + 1) * 4;
        let content = offsets + row_width * count;
        if runs.len().saturating_add(count) > 1_000_000 || content >= 511 {
            return None;
        }
        for item in 0..count {
            let begin = long(page, item * 4).ok()?;
            let end = long(page, (item + 1) * 4).ok()?;
            if begin >= end {
                return None;
            }
            let value = usize::from(page[offsets + item * row_width]) * 2;
            if value == 0 {
                runs.push(Run { begin, end, ..Default::default() });
                continue;
            }
            if value < content {
                return None;
            }
            let count = usize::from(page[value]);
            let (len, start) = if paragraph && !legacy {
                if count == 0 { (usize::from(*page.get(value + 1)?) * 2, value + 2) } else { (count * 2 - 1, value + 1) }
            } else {
                (count * if paragraph { 2 } else { 1 }, value + 1)
            };
            let bytes = window(&page[..511], start, len).ok()?;
            let (style, bytes) = if paragraph { (usize::from(short(bytes, 0).ok()?), bytes.get(2..)?) } else { (0, bytes) };
            runs.push(Run { begin, end, style, bytes });
        }
    }
    runs.sort_unstable_by_key(|run| run.begin);
    if runs.windows(2).any(|pair| pair[0].end > pair[1].begin) {
        return None;
    }
    Some(runs)
}

#[derive(Default)]
struct NamedStyle<'a> {
    name: String,
    kind: StyleKind,
    base: usize,
    paragraph: &'a [u8],
    character: &'a [u8],
    table: [&'a [u8]; 3],
}
#[derive(Default)]
struct Faces {
    names: Vec<String>,
    charsets: Vec<u8>,
}

/// A contiguous legacy story that only uses the ASCII range needs no
/// multibyte decoding, even if its default font has a multibyte charset.
fn legacy_ascii(source: &Source) -> bool {
    if !source.legacy() || !short(source.word(), 10).is_ok_and(|flags| flags & 0x1004 == 0) {
        return false;
    }
    long(source.word(), 0x18).and_then(|start| window(source.word(), start, source.lengths[0])).is_ok_and(<[u8]>::is_ascii)
}

fn text(data: &[u8], unicode: bool) -> String {
    if unicode {
        let units = data.as_chunks::<2>().0.iter().copied().map(u16::from_le_bytes).take_while(|n| *n != 0);
        char::decode_utf16(units).map(|ch| ch.unwrap_or(char::REPLACEMENT_CHARACTER)).collect()
    } else {
        data.iter().take_while(|&&byte| byte != 0).map(|&byte| windows_byte(1252, byte)).collect()
    }
}

fn font_records(source: &Source) -> Option<Faces> {
    let mut input = source.record(15).ok()?;
    let legacy = source.legacy();
    let count = if input.is_empty() { 0 } else { usize::from(short(input, 0).ok()?) };
    let mut faces = Faces { names: vec![], charsets: vec![] };
    if count == 0 {
        return Some(faces);
    }
    input = input.get(if legacy { 2 } else { 4 }..)?;
    while !input.is_empty() && (legacy || faces.names.len() < count) {
        let size = usize::from(*input.first()?) + 1;
        let (font, next) = input.split_at_checked(size)?;
        let family = text(font.get(if legacy { 6 } else { 40 }..)?, !legacy);
        faces.names.push(family);
        faces.charsets.push(*font.get(4)?);
        if faces.names.len() > 8192 {
            return None;
        }
        input = next;
    }
    Some(faces)
}

fn style_records(source: &Source) -> Option<(Vec<NamedStyle<'_>>, [Option<usize>; 3])> {
    let raw = source.record(1).ok()?;
    let legacy = source.legacy();
    if raw.is_empty() {
        return Some((vec![], [None; 3]));
    }
    let body = usize::from(short(raw, 0).ok()?);
    let preamble = raw.get(2..2 + body)?;
    let count = usize::from(short(preamble, 0).ok()?);
    let prefix = usize::from(short(preamble, 2).ok()?);
    if count > 4096 || !matches!(prefix, 8 | 10 | 18) {
        return None;
    }
    let defaults = if legacy { [None; 3] } else { [12, 14, 18].map(|at| short(preamble, at).ok().map(usize::from)) };
    let mut tail = raw.get(2 + body..)?;
    let mut entries = Vec::with_capacity(count);
    for index in 0..count {
        let size = usize::from(short(tail, 0).ok()?);
        if size > tail.len().checked_sub(2)? {
            if index + 1 != count || legacy {
                return None;
            }
            let start = raw.len().checked_sub(tail.len())?;
            tail = source.record_tail(1, 512)?.get(start..)?;
        }
        let (bytes, next) = tail.get(2..)?.split_at_checked(size)?;
        tail = next;
        if bytes.is_empty() {
            entries.push(NamedStyle::default());
            continue;
        }
        let kind = match *bytes.get(2)? & 15 {
            1 => StyleKind::Paragraph,
            2 => StyleKind::Character,
            3 => StyleKind::Table,
            4 => StyleKind::Numbering,
            _ => return None,
        };
        let based = usize::from(short(bytes, 2).ok()? >> 4);
        let chunks = usize::from(short(bytes, 4).ok()? & 15);
        let mut tail = bytes.get(prefix..)?;
        let (start, length, terminator) = if legacy { (1, usize::from(*tail.first()?), 1) } else { (2, usize::from(short(tail, 0).ok()?) * 2, 2) };
        let name = text(tail.get(start..start + length)?, !legacy);
        let code = short(bytes, 0).ok()? & 0xfff;
        let name = match code {
            0 => "Normal".into(),
            1..=9 => format!("Heading {code}"),
            0x1d => "Footnote Text".into(),
            0x1e => "Annotation Text".into(),
            0x1f => "Header".into(),
            0x20 => "Footer".into(),
            0x26 => "Footnote Reference".into(),
            0x27 => "Annotation Reference".into(),
            0x2a => "Endnote Reference".into(),
            0x2b => "Endnote Text".into(),
            47 => "List".into(),
            65 => "Default Paragraph Font".into(),
            66 => "Body text".into(),
            67 => "Body text indent".into(),
            0x55 => "Hyperlink".into(),
            0x5e => "Normal (Web)".into(),
            0x69 => "Normal Table".into(),
            0x6a => "Annotation Subject".into(),
            0x6b => "No List".into(),
            0x99 => "Balloon Text".into(),
            _ => name,
        };
        tail = tail.get((start + length + terminator).next_multiple_of(2)..)?;
        let mut groups = [&[][..]; 3];
        if chunks > groups.len() {
            return None;
        }
        for group in groups.iter_mut().take(chunks) {
            let n = usize::from(short(tail, 0).ok()?);
            *group = tail.get(2..2 + n)?;
            tail = tail.get(2 + n.next_multiple_of(2)..)?;
        }
        let paragraph = if kind == StyleKind::Paragraph { groups[0].get(2..).unwrap_or_default() } else { &[] };
        let character = match kind {
            StyleKind::Paragraph => groups[1],
            StyleKind::Character => groups[0],
            _ => &[],
        };
        let table = if kind == StyleKind::Table { groups } else { [&[][..]; 3] };
        entries.push(NamedStyle { name, kind, base: based, paragraph, character, table });
    }
    Some((entries, defaults))
}

fn style_id(name: &str) -> String {
    if name.eq_ignore_ascii_case("Body text") {
        return "Body text".into();
    }
    if name.eq_ignore_ascii_case("Body text indent") {
        return "Body text indent".into();
    }
    let mut id = String::with_capacity(name.len());
    let mut word_start = true;
    for ch in name.trim().chars() {
        if word_start {
            id.extend(ch.to_uppercase());
        } else {
            id.push(ch);
        }
        word_start = ch == ' ';
    }
    id
}

fn apply_toggle(value: &mut Option<bool>, operand: u8, inherited: Option<bool>) -> Option<()> {
    match operand {
        0 => *value = Some(false),
        1 => *value = Some(true),
        0x80 => {}
        0x81 => *value = Some(!inherited.unwrap_or(false)),
        _ => return None,
    }
    Some(())
}

pub(crate) fn palette(index: u8) -> Option<Rgb> {
    let tint = match index {
        1 => 0x000000,
        2 => 0x0000ff,
        3 => 0x00ffff,
        4 => 0x00ff00,
        5 => 0xff00ff,
        6 => 0xff0000,
        7 => 0xffff00,
        8 => 0xffffff,
        9 => 0x000080,
        10 => 0x008080,
        11 => 0x008000,
        12 => 0x800080,
        13 => 0x800000,
        14 => 0x808000,
        15 => 0x808080,
        16 => 0xc0c0c0,
        _ => return None,
    };
    let [_, r, g, b] = u32::to_be_bytes(tint);
    Some(Rgb(r, g, b))
}

fn character(
    props: &mut CharProps,
    base: &CharProps,
    mut record: Modifiers<'_>,
    faces: &Faces,
) -> Option<(RevisionMarks, PropertyHistory<CharProps>)> {
    let legacy = record.old;
    let mut revisions = RevisionMarks::default();
    let mut history = PropertyHistory::default();
    let mut character_style = 10;
    while let Some((code, arg)) = record.entry()? {
        if revisions.property(code, arg)? {
            continue;
        }
        let val = arg.first().copied().unwrap_or_default();
        let font = || faces.names.get(usize::from(short(arg, 0).ok()?)).cloned();
        let integer = || Some(short(arg, 0).ok()? as i16);
        match code {
            0x0868 => apply_toggle(&mut props.snap_to_grid, val, base.snap_to_grid)?,
            0x484e if matches!(arg, [0 | 1, 0]) => (), // Default and suppressed word breaking.
            0x0802 => apply_toggle(&mut props.hidden, val, base.hidden)?,
            0x0811 => apply_toggle(&mut props.web_hidden, val, base.web_hidden)?,
            0x0818 => apply_toggle(&mut props.spec_vanish, val, base.spec_vanish)?,
            0x0882 => apply_toggle(&mut props.cs, val, base.cs)?,
            0x2879 => {
                props.break_clear = Some(match val {
                    0 => BreakClear::None,
                    1 => BreakClear::Left,
                    2 => BreakClear::Right,
                    3 => BreakClear::All,
                    _ => return None,
                });
            }
            0x0875 => apply_toggle(&mut props.no_proof, val, base.no_proof)?,
            0x0835 => apply_toggle(&mut props.bold, val, base.bold)?,
            0x0836 => apply_toggle(&mut props.italic, val, base.italic)?,
            0x0837 => apply_toggle(&mut props.strike, val, base.strike)?,
            0x0838 => apply_toggle(&mut props.outline, val, base.outline)?,
            0x0839 => apply_toggle(&mut props.shadow, val, base.shadow)?,
            0x083a => apply_toggle(&mut props.small_caps, val, base.small_caps)?,
            0x083b => apply_toggle(&mut props.caps, val, base.caps)?,
            0x083c => apply_toggle(&mut props.hidden, val, base.hidden)?,
            0x2a53 => apply_toggle(&mut props.double_strike, val, base.double_strike)?,
            0x0854 => apply_toggle(&mut props.engrave, val, base.engrave)?,
            0x0858 => apply_toggle(&mut props.emboss, val, base.emboss)?,
            0x085a => apply_toggle(&mut props.rtl, val, base.rtl)?,
            0x085c => apply_toggle(&mut props.bold_cs, val, base.bold_cs)?,
            0x085d => apply_toggle(&mut props.italic_cs, val, base.italic_cs)?,
            0x2a34 => {
                // [MS-DOC] 2.6.1, sprmCKcd. A zero cancels inherited emphasis.
                props.emphasis = Some(match val {
                    0 => EmphasisMark::None,
                    1 => EmphasisMark::Dot,
                    2 => EmphasisMark::Comma,
                    3 => EmphasisMark::Circle,
                    4 => EmphasisMark::UnderDot,
                    _ => return None,
                });
            }
            0x2a3e => {
                props.underline = Some(match val {
                    0 => Underline::None,
                    1 => Underline::Single,
                    2 => Underline::Words,
                    3 => Underline::Double,
                    4 | 20 => Underline::Dotted,
                    6 => Underline::Thick,
                    7 | 24 => Underline::Dash,
                    9 | 25 => Underline::DotDash,
                    10 | 26 => Underline::DotDotDash,
                    11 => Underline::Wave,
                    23 => Underline::DashHeavy,
                    27 => Underline::DoubleWave,
                    _ => return None,
                })
            }
            0x2a42 => {
                if val == 0 {
                    props.color = Some(TextColor::Auto);
                } else if let Some(rgb) = palette(val) {
                    props.color = Some(TextColor::explicit(rgb));
                }
            }
            0x6870 => {
                if let [r, g, b, 0] = arg {
                    props.color = Some(TextColor::explicit(Rgb(*r, *g, *b)));
                }
            }
            0x6865 | 0xca72 => {
                let mut line = border(arg, code == 0x6865)?;
                line.metrics.space = 0.;
                props.border = Some(line);
            }
            0x4866 | 0xca71 => {
                let mask = if code == 0x4866 {
                    shading::indexed(arg)?
                } else {
                    let [10, bytes @ ..] = arg else { return None };
                    shading::direct(bytes)?
                };
                props.shading = mask.preview();
                props.shading_detail = Some(Arc::new(RunShading { mask, foreground_theme: None, background_theme: None }));
            }
            // The run is already decoded through the declared code page.
            0x486b if arg == 1252u16.to_le_bytes() => (),
            // A LISTNUM result without a revision has no preceding result to save.
            0xca62 if arg.len() == 40 && arg[..2] == [39, 0] => (),
            0xca57 => history.mark(arg)?,
            0x2a83 => history.wall(bool_operand(val)?, props),
            // Field and picture readers resolve the storage referenced by these markers.
            0x080a | 0x0856 if matches!(val, 0 | 1) => (),
            0x4a43 => props.size = Some((f32::from(short(arg, 0).ok()?) * 0.5).clamp(1., 1638.)),
            0x4a61 => props.size_cs = Some((f32::from(short(arg, 0).ok()?) * 0.5).clamp(0., 1638.)),
            0x4845 => props.position = Some((f32::from(integer()?) / 2.).clamp(-1584., 1584.)),
            0x8840 => props.spacing = integer().filter(|i| (-31_680..=31_680).contains(i)).map(|v| f32::from(v) / 20.).or(props.spacing),
            0x4852 => props.scale = integer().filter(|i| (1..=600).contains(i)).map(f32::from).or(props.scale),
            0x484b => props.kern = integer().filter(|i| (0..=3276).contains(i)).map(|v| f32::from(v) / 2.).or(props.kern),
            0x2a0c => {
                // The legacy marker palette ends at Gray25. Its last two
                // slots both clear highlighting instead of applying a color.
                props.highlight = match val {
                    0..=14 => Some(Highlight::ALL[usize::from(val)]),
                    15 | 16 => Some(Highlight::None),
                    _ => props.highlight,
                };
            }
            0x4a4f => props.font = font(),
            0x4a50 => props.font_ea = font(),
            0x4a5e => props.font_cs = font(),
            0x4a30 => character_style = short(arg, 0).ok()?,
            0xca47 => {
                if character_style == 10 {
                    majority(props, base, arg.get(1..)?, faces)?;
                }
            }
            // The story reader replaces the placeholder with the stored symbol.
            0x6a09 => {
                symbol(arg, faces)?;
            }
            0x2a48 => {
                props.vert_align = match val {
                    0 => Some(VertAlign::Baseline),
                    1 => Some(VertAlign::Superscript),
                    2 => Some(VertAlign::Subscript),
                    _ => return None,
                }
            }
            // Legacy language/translation flags and later revision-session identifiers
            // are outside the binary reader's editable character properties.
            0x61 | 0x68 | 0x75 | 0x0806 | 0x0855 | 0x286f | 0x4873 | 0x4874 | 0x486d | 0x486e | 0x6815 | 0x6816 | 0x6817 | 0x6887 | 0x6a03
            | 0x4888 | 0x485f | 0x4a51 => {}
            _ if legacy => {}
            _ => return None,
        }
    }
    Some((revisions, history))
}

fn majority(props: &mut CharProps, base: &CharProps, data: &[u8], faces: &Faces) -> Option<()> {
    // Validate this miniature formatting group before evaluating its
    // comparisons. It cannot contain another conditional formatting group.
    let mut records = Modifiers::new(data, false);
    while let Some((code, _)) = records.entry()? {
        if !matches!(
            code,
            0x0835..=0x083c | 0x0854 | 0x0858 | 0x085c | 0x085d | 0x0875 | 0x2a34 | 0x2a3e | 0x2a42 | 0x2a48 | 0x2a53
                | 0x485f | 0x4845 | 0x486d | 0x486e | 0x4873 | 0x4874 | 0x4a43 | 0x4a4f..=0x4a51 | 0x4a5e | 0x4a61 | 0x6870 | 0x8840
        ) {
            return None;
        }
    }
    let mut matching = CharProps::default();
    character(&mut matching, &CharProps::default(), Modifiers::new(data, false), faces)?;
    // Reset only direct values. Inherited values already use the paragraph style.
    macro_rules! reset {
        ($($field:ident => $default:expr),+ $(,)?) => {
            $(
                if props.$field.is_some() && props.$field == matching.$field.or($default) {
                    props.$field.clone_from(&base.$field);
                }
            )+
        };
    }
    reset!(
        bold => Some(false), italic => Some(false), small_caps => Some(false), hidden => Some(false),
        bold_cs => Some(false), italic_cs => Some(false), strike => Some(false), caps => Some(false),
        shadow => Some(false), outline => Some(false), double_strike => Some(false),
        emboss => Some(false), engrave => Some(false),
        font => faces.names.first().cloned(), font_cs => faces.names.first().cloned(),
        size => Some(10.), size_cs => None, position => Some(0.), vert_align => Some(VertAlign::Baseline),
        emphasis => Some(EmphasisMark::None), underline => Some(Underline::None),
        spacing => Some(0.), color => Some(TextColor::Auto),
    );
    if props.no_proof == Some(false) && !matching.no_proof.unwrap_or(false) {
        props.no_proof = base.no_proof;
    }
    if props.font_ea.is_some()
        && props.font_ea == matching.font_ea.or_else(|| faces.names.first().cloned())
        && base.font_ea.as_deref() != Some("Times New Roman")
    {
        props.font_ea.clone_from(&base.font_ea);
    }
    Some(())
}

pub(crate) fn line_border_style(kind: u8) -> Option<BorderStyle> {
    use BorderStyle::*;
    Some(match kind {
        0 => BorderStyle::None,
        1 | 5 => Single,
        3 => Double,
        6 => Dotted,
        7 => Dashed,
        8 => DotDash,
        9 => DotDotDash,
        10 => Triple,
        11 => ThinThickSmallGap,
        12 => ThickThinSmallGap,
        13 => ThinThickThinSmallGap,
        14 => ThinThickMediumGap,
        15 => ThickThinMediumGap,
        16 => ThinThickThinMediumGap,
        17 => ThinThickLargeGap,
        18 => ThickThinLargeGap,
        19 => ThinThickThinLargeGap,
        20 => Wave,
        21 => DoubleWave,
        22 => DashSmallGap,
        23 => DashDotStroked,
        24 => ThreeDEmboss,
        25 => ThreeDEngrave,
        26 => Outset,
        27 => Inset,
        _ => return Option::None,
    })
}

/// Decode outside borders in binary Word's top, left, bottom, right order.
pub(crate) fn word_border_order(borders: &mut document::props::Borders) -> [&mut Option<Border>; 4] {
    let [top, right, bottom, left] = &mut borders.outer;
    [top, left, bottom, right]
}

pub(crate) fn border(data: &[u8], legacy_color: bool) -> Option<Border> {
    if data.iter().all(|&byte| byte == 255) || data == [8, 255, 255, 255, 255, 255, 255, 255, 255] {
        return Some(Border::default());
    }
    let (weight, kind, color, padding) = if legacy_color {
        let &[weight, kind, color, padding] = data else { return None };
        (weight, kind, palette(color), padding)
    } else {
        let &[8, r, g, b, alpha, weight, kind, padding, _] = data else { return None };
        (weight, kind, ([r, g, b, alpha] != [0; 4]).then_some(Rgb(r, g, b)), padding)
    };
    let style = if kind == 2 { BorderStyle::Thick } else { line_border_style(kind).unwrap_or(BorderStyle::Single) };
    let width = if kind >= 64 { f32::from(weight) } else { f32::from(weight.clamp(2, 96)) / 8. };
    Some(Border { style, color, metrics: From::from((width, f32::from(padding & 31))) })
}

fn symbol<'font>(operand: &[u8], fonts: &'font Faces) -> Option<(&'font str, u16)> {
    let [index_lo, index_hi, code_lo, code_hi] = *operand else { return None };
    let index = usize::from(u16::from_le_bytes([index_lo, index_hi]));
    let face = fonts.names.get(index)?.as_str();
    let code = u16::from_le_bytes([code_lo, code_hi]);
    char::from_u32(u32::from(code)).filter(|value| *value != '\0')?;
    Some((face, code))
}

fn tabs(props: &mut ParaProps, data: &[u8], close_values: bool) -> Option<()> {
    let remove = usize::from(*data.get(1)?);
    let added_at = 2 + remove * if close_values { 4 } else { 2 };
    let add = usize::from(*data.get(added_at)?);
    let positions = data.get(added_at + 1..added_at + 1 + add * 2)?;
    let descriptors = data.get(added_at + 1 + add * 2..added_at + 1 + add * 3)?;
    if remove > 64 || add > 64 {
        return None;
    }
    let point = |b: [u8; 2]| f32::from(i16::from_le_bytes(b)) / 20.;
    let values = props.tabs.get_or_insert_with(Vec::new);
    if values.len() + remove + add > 512 {
        return None;
    }
    for &raw in data.get(2..2 + remove * 2)?.as_chunks::<2>().0 {
        let pos = point(raw);
        values.retain(|tab| (tab.pos - pos).abs() > 1.25);
        values.push(TabStop { pos, appearance: From::from((TabAlign::Clear, TabLeader::None)) });
    }
    for (&raw, &kind) in positions.as_chunks::<2>().0.iter().zip(descriptors) {
        let pos = point(raw);
        let align = [TabAlign::Left, TabAlign::Center, TabAlign::Right, TabAlign::Decimal, TabAlign::Bar];
        let leader = [TabLeader::None, TabLeader::Dot, TabLeader::Hyphen, TabLeader::Underscore, TabLeader::Underscore, TabLeader::MiddleDot];
        values.retain(|tab| (tab.pos - pos).abs() > 0.05);
        values.push(TabStop {
            pos,
            appearance: From::from((
                align.get(usize::from(kind & 7)).copied().unwrap_or_default(),
                leader.get(usize::from((kind >> 3) & 7)).copied().unwrap_or_default(),
            )),
        });
    }
    values.sort_by(|a, b| a.pos.total_cmp(&b.pos));
    Some(())
}

fn set_default_true(property: &mut Option<bool>, value: u8) -> Option<()> {
    match value {
        0 => *property = Some(false),
        1 => *property = None,
        _ => return None,
    }
    Some(())
}

fn bool_operand(value: u8) -> Option<bool> {
    match value {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}

/// The editor stores one paragraph background colour. Percentage patterns
/// contribute their area-weighted foreground colour to that background.
/// Non-percentage patterns remain available through the compatibility path.
fn paragraph_fill(operand: &[u8]) -> Option<Option<Rgb>> {
    let [10, r1, g1, b1, auto1, r2, g2, b2, auto2, pattern_lo, pattern_hi] = *operand else { return None };
    fn colour(r: u8, g: u8, b: u8, flag: u8) -> Option<Option<Rgb>> {
        match flag {
            0 => Some(Some(Rgb(r, g, b))),
            0xff if [r, g, b] == [0; 3] => Some(None),
            _ => None,
        }
    }
    if [r1, g1, b1, auto1, r2, g2, b2, auto2, pattern_lo, pattern_hi] == [0xff; 10] {
        return Some(None);
    }
    let foreground = colour(r1, g1, b1, auto1)?;
    let background = colour(r2, g2, b2, auto2)?;
    let pattern = u16::from_le_bytes([pattern_lo, pattern_hi]);
    let per_mille = match pattern {
        0 => return Some(background),
        1 => return Some(Some(foreground.unwrap_or(Rgb(0, 0, 0)))),
        2..=13 => [50, 100, 200, 250, 300, 400, 500, 600, 700, 750, 800, 900][usize::from(pattern - 2)],
        _ => return None,
    };
    let Rgb(red, green, blue) = foreground.unwrap_or(Rgb(0, 0, 0));
    let Rgb(back_r, back_g, back_b) = background.unwrap_or(Rgb(255, 255, 255));
    let mix = |foreground: u8, background: u8| ((u32::from(foreground) * per_mille + u32::from(background) * (1000 - per_mille) + 500) / 1000) as u8;
    Some(Some(Rgb(mix(red, back_r), mix(green, back_g), mix(blue, back_b))))
}

struct ParagraphRead<'a> {
    linked_bytes: usize,
    number_inserted: bool,
    number_revision: Option<&'a [u8]>,
    row_history: PropertyHistory<RowProps>,
    paragraph_history: PropertyHistory<ParaProps>,
}

fn read_table_style(
    [tap, pap, chp]: [&[u8]; 3],
    para: &mut ParaProps,
    chr: &mut CharProps,
    approximate: &Cell<bool>,
    lists: (&RefCell<LegacyLists>, &Faces),
) -> Option<TableStyleParts> {
    let mut table = table_styles::table(tap)?;
    for (part, group) in table_styles::groups(pap.get(2..).unwrap_or_default(), 0xc666)? {
        let mut values = ParaProps::default();
        paragraph(&mut values, Modifiers::new(&group, false), None, None, approximate, (lists.0, lists.1, None))?;
        if part == TablePart::WholeTable {
            para.overlay(&values);
        } else {
            table.region_paragraphs.insert(part, values);
        }
    }
    for (part, group) in table_styles::groups(chp, 0xca85)? {
        let mut values = CharProps::default();
        character(&mut values, chr, Modifiers::new(&group, false), lists.1)?;
        if part == TablePart::WholeTable {
            chr.overlay(&values);
        } else {
            let mut format = table.part(part);
            format.chr.overlay(&values);
            table.set_part(part, format);
        }
    }
    Some(table)
}

fn paragraph<'a>(
    props: &mut ParaProps,
    mut record: Modifiers<'a>,
    mut table: Option<&mut crate::tables::Mark>,
    styles: Option<&Formatting<'_>>,
    approximate: &Cell<bool>,
    legacy_lists: (&RefCell<LegacyLists>, &Faces, Option<&crate::sections::Outline>),
) -> Option<ParagraphRead<'a>> {
    let legacy = record.old;
    let mut numbering = None;
    let mut fallback_list = None;
    let mut fallback_color = None;
    let mut number_inserted = false;
    let mut number_revision = None;
    let mut group_ids = [None; 2];
    let mut row_history = PropertyHistory::default();
    let mut paragraph_history = PropertyHistory::default();
    let mut level = 0;
    let mut frame = crate::frames::FrameRecord::default();
    let mut blended = false;
    while let Some((code, arg)) = record.entry()? {
        if let Some(mark) = table.as_deref_mut()
            && mark.property(code, arg, legacy)?
        {
            continue;
        }
        if !legacy && frame.property(code, arg)? {
            continue;
        }
        let val = arg.first().copied().unwrap_or_default();
        let twips = || Some((short(arg, 0).ok()? as i16) as f32 / 20.);
        let characters = || Some(f32::from(short(arg, 0).ok()? as i16) / 100.);
        match code {
            0x2403 | 0x2461 => {
                props.align = Some(match val {
                    0 => Align::Left,
                    1 => Align::Center,
                    2 => Align::Right,
                    3 | 4 => Align::Justify,
                    _ => return None,
                })
            }
            // An in-run style application replaces earlier direct paragraph
            // properties. The table state is tracked independently.
            0x4600 => {
                let style = styles?.style(usize::from(short(arg, 0).ok()?))?;
                if style.kind != StyleKind::Paragraph {
                    return None;
                }
                *props = ParaProps { style: Some(style.id.clone()), ..Default::default() };
                numbering = None;
                fallback_list = None;
                fallback_color = None;
                level = 0;
                frame = crate::frames::FrameRecord::default();
                blended = false;
            }
            0x2405 => props.keep_lines = Some(val != 0),
            0x2406 => props.keep_next = Some(val != 0),
            0x2407 => props.page_break_before = Some(val != 0),
            0x2431 => props.widow_control = Some(bool_operand(val)?),
            0x2433 => set_default_true(&mut props.kinsoku, val)?,
            0x2435 => set_default_true(&mut props.overflow_punct, val)?,
            0x2437 => set_default_true(&mut props.auto_space_de, val)?,
            0x2438 => set_default_true(&mut props.auto_space_dn, val)?,
            0x2441 => props.bidi = Some(bool_operand(val)?),
            0x2443 => number_inserted = bool_operand(val)?,
            0xc645 => number_revision = Some(arg),
            0xc66f => paragraph_history.mark(arg)?,
            0x2664 => paragraph_history.wall(bool_operand(val)?, props),
            0xd667 => row_history.mark(arg)?,
            0x3668 => row_history.wall(bool_operand(val)?, &table.as_deref()?.row),
            0x2447 => props.snap_to_grid = Some(bool_operand(val)?),
            0x2448 => props.adjust_right_indent = Some(bool_operand(val)?),
            0x246d => props.contextual_spacing = Some(bool_operand(val)?),
            0x4439 => {
                props.text_alignment = Some(match short(arg, 0).ok()? {
                    0 => TextAlignment::Top,
                    1 => TextAlignment::Center,
                    2 => TextAlignment::Baseline,
                    3 => TextAlignment::Bottom,
                    4 => TextAlignment::Auto,
                    _ => return None,
                });
            }
            0x245b if table.is_some() => props.space_before_auto = Some(val != 0),
            0x245c if table.is_some() => props.space_after_auto = Some(val != 0),
            0x260a => level = val.min(8),
            0x460b => {
                let reference = short(arg, 0).ok()? as i16;
                numbering = match reference {
                    0 => None,
                    1..=2047 => Some(reference as u32),
                    -2047..=-1 => Some(u32::from(reference.unsigned_abs())),
                    _ => return None,
                };
            }
            0xc63e => {
                let [84, bytes @ ..] = arg else { return None };
                fallback_list = Some(<[u8; 84]>::try_from(bytes).ok()?);
            }
            0x6654 => fallback_color = Some(<[u8; 4]>::try_from(arg).ok()?),
            0xc60d | 0xc615 => tabs(props, arg, code == 0xc615)?,
            0xc64d | 0x442d => {
                let mask = if code == 0x442d {
                    shading::indexed(arg)
                } else {
                    let [10, bytes @ ..] = arg else { return None };
                    shading::direct(bytes)
                };
                if let Some(mask) = mask {
                    props.shading = mask.preview();
                    props.shading_detail = Some(mask);
                    blended = false;
                } else {
                    props.shading = paragraph_fill(arg)?;
                    props.shading_detail = None;
                    blended = props.shading.is_some();
                }
            }

            0x6424..=0x6428 | 0xc64e..=0xc652 => {
                let old_color = code < 0x8000;
                let line = border(arg, old_color)?;
                let borders = props.borders.get_or_insert_with(Default::default);
                let index = code - if old_color { 0x6424 } else { 0xc64e };
                let side = match index {
                    0 => &mut borders.outer[0],
                    1 => &mut borders.outer[3],
                    2 => &mut borders.outer[2],
                    3 => &mut borders.outer[1],
                    _ => &mut borders.seams[0],
                };
                *side = Some(line);
            }
            0x840e | 0x845d => props.indent_right = twips(),
            0x840f | 0x845e => props.indent_left = twips(),
            0x8411 | 0x8460 => props.indent_first = twips(),
            0x4455 => props.indent_right_chars = characters(),
            0x4456 => props.indent_left_chars = characters(),
            0x4457 => props.indent_first_chars = characters(),
            0xa413 => props.space_before = twips(),
            0xa414 => props.space_after = twips(),
            0x2640 => props.outline_level = Some(val.min(9)),
            0x6412 => {
                let value = short(arg, 0).ok()? as i16;
                let multiple = short(arg, 2).ok()? != 0;
                props.line_spacing = Some(if multiple {
                    LineSpacing::Multiple(f32::from(value) / 240.)
                } else if value < 0 {
                    LineSpacing::fixed(-f32::from(value) / 20.)
                } else {
                    LineSpacing::minimum(f32::from(value) / 20.)
                });
            }
            0x6465 | 0x7469 => group_ids[usize::from(code == 0x7469)] = Some(long(arg, 0).ok()?),
            0x245b | 0x245c if table.is_none() => {}
            // [MS-DOC] 2.6.2 specifies that PTIstdInfo has no effect.
            0xc66c if arg.first() == Some(&16) => {}
            0x33 | 0x15 | 0x16 | 0xa40b | 0x6467 | 0x6645 | 0x261b | 0x240c | 0x2423 | 0x242a | 0x442c | 0x244b => {}
            _ if legacy && code < 0x100 => {}
            _ => return None,
        }
    }
    if let Some(table) = table {
        table.settle_depth()?;
        if numbering == Some(2047)
            && let Some(raw) = fallback_list.as_ref()
        {
            table.single_label = raw[16] == 1;
        }
        for (index, key) in group_ids.iter().enumerate() {
            if let Some(key) = key {
                let depth = table.level().checked_sub(usize::from(index == 1 || table.row_end))?;
                let group = styles?.groups.as_ref()?.resolve(*key, depth)?;
                if index == 0 && !table.row_end {
                    table.group = group;
                } else {
                    table.row_group.combine(group);
                }
            }
        }
        if let Some(num) = numbering {
            props.numbering = Some(NumRef::new(num, level));
        }
    }
    if numbering == Some(2047) {
        let (registry, faces, section) = legacy_lists;
        props.numbering = Some(registry.borrow_mut().resolve(fallback_list, fallback_color, faces, section, level)?);
    }
    frame.finish(&mut props.frame)?;
    if blended {
        approximate.set(true);
    }
    Some(ParagraphRead { linked_bytes: record.linked_bytes, number_inserted, number_revision, row_history, paragraph_history })
}

pub(super) fn references_data_stream(bytes: &[u8]) -> bool {
    // Most paragraphs have no linked property. Use a cheap rejection and
    // only inspect record boundaries when the bytes resemble an opcode.
    if !bytes.windows(2).any(|pair| matches!(pair, [0x6b, 0x64] | [0x46, 0x66])) {
        return false;
    }
    let mut properties = Modifiers::new(bytes, false);
    while let Some(Some((code, _))) = properties.next_record() {
        if matches!(code, 0x646b | 0x6646) {
            return true;
        }
    }
    false
}

pub(crate) struct Formatting<'a> {
    paragraph: Vec<Run<'a>>,
    character: Vec<Run<'a>>,
    pub sheet: Arc<StyleSheet>,
    fonts: Faces,
    index: Vec<Option<usize>>,
    old: bool,
    groups: Option<groups::Groups>,
    legacy_ascii: bool,
    legacy_language: Option<u16>,
    pub approximate_shading: Cell<bool>,
    legacy_lists: RefCell<LegacyLists>,
    revision_authors: Option<&'a [u8]>,
    revisions: RefCell<Revisions>,
}

pub(crate) type TextRun<'a> = (usize, usize, &'a [u8]);
impl<'a> Formatting<'a> {
    pub fn read(source: &'a Source) -> Option<Self> {
        let fonts = font_records(source)?;
        let (styles, default_fonts) = style_records(source)?;
        let mut sheet = StyleSheet::empty();
        sheet.default_chr.size = Some(10.);
        let get_font = |index: usize| fonts.names.get(index).cloned();
        sheet.default_chr.font = default_fonts[0].and_then(get_font).or_else(|| fonts.names.first().cloned());
        sheet.default_chr.font_ea = default_fonts[1].and_then(get_font);
        sheet.default_chr.font_cs = default_fonts[2].and_then(get_font);
        let old = source.legacy();
        let legacy_ascii = legacy_ascii(source);
        let legacy_language = if old { short(source.word(), 6).ok() } else { None };
        if old
            && !legacy_ascii
            && let Some(normal) = styles.first()
        {
            let mut default = Modifiers::new(normal.character, true);
            let mut page = None;
            while let Some((code, value)) = default.entry()? {
                if code == 0x4a4f {
                    page = fonts.charsets.get(usize::from(short(value, 0).ok()?)).and_then(|&n| charset_code_page(i32::from(n)));
                }
            }
            if page.is_some_and(document::encoding::is_multibyte_code_page) {
                return None;
            }
        }
        let approximate_shading = Cell::new(false);
        let legacy_lists = RefCell::new(LegacyLists::default());
        let mut index = vec![None; styles.len()];
        for (id, item) in styles.iter().enumerate().filter(|(_, item)| !item.name.is_empty()) {
            let mut chain = [0; 16];
            chain[0] = id;
            let mut len = 1;
            let valid_base = |id: usize| styles.get(id).is_some_and(|style| !style.name.is_empty());
            let parent = valid_base(item.base).then_some(item.base).filter(|&base| base != id);
            let mut next = parent;
            while let Some(base) = next.filter(|base| len < chain.len() && !chain[..len].contains(base)) {
                chain[len] = base;
                len += 1;
                next = valid_base(styles[base].base).then_some(styles[base].base);
            }
            let mut chr = CharProps::default();
            let mut para = ParaProps::default();
            for &style_index in chain[..len].iter().rev() {
                let entry = &styles[style_index];
                let base = chr.clone();
                character(&mut chr, &base, Modifiers::new(entry.character, old), &fonts)?;
                paragraph(&mut para, Modifiers::new(entry.paragraph, old), None, None, &approximate_shading, (&legacy_lists, &fonts, None))?;
            }
            let table = if item.kind == StyleKind::Table {
                Some(read_table_style(item.table, &mut para, &mut chr, &approximate_shading, (&legacy_lists, &fonts))?)
            } else {
                None
            };
            if item.kind == StyleKind::Paragraph
                && para.outline_level.is_none()
                && let Some(level) =
                    item.name.to_ascii_lowercase().strip_prefix("heading ").and_then(|n| n.parse::<u8>().ok()).filter(|level| (1..=9).contains(level))
            {
                para.outline_level = Some(level - 1);
            }
            let name = style_id(&item.name);
            let display = if name == "Body text" { "Body Text".into() } else { name.clone() };
            index[id] = Some(sheet.styles.len());
            sheet.styles.push(Style {
                id: name,
                name: display,
                kind: item.kind,
                based_on: parent.map(|base| style_id(&styles[base].name)),
                para,
                chr,
                table,
                ..Default::default()
            });
        }
        let character = fkp(source, false)?;
        let paragraph = fkp(source, true)?;
        Some(Self {
            paragraph,
            character,
            sheet: Arc::new(sheet),
            fonts,
            index,
            old,
            groups: if old { None } else { source.record(109).ok().and_then(groups::Groups::read) },
            legacy_ascii,
            legacy_language,
            approximate_shading,
            legacy_lists,
            revision_authors: if old { Some(&[]) } else { source.record(51).ok() },
            revisions: RefCell::new(Revisions::default()),
        })
    }

    fn find_run<'r>(runs: &'r [Run<'a>], fc: usize) -> Option<&'r Run<'a>> {
        let end = runs.partition_point(|entry| entry.begin <= fc);
        runs.get(end.checked_sub(1)?).filter(|entry| entry.end > fc)
    }

    pub fn text_record(&self, fc: usize) -> TextRun<'a> {
        let index = self.character.partition_point(|entry| entry.begin <= fc);
        let before = index.checked_sub(1).and_then(|i| self.character.get(i));
        if let Some(run) = before.filter(|run| fc < run.end) {
            (run.begin, run.end, run.bytes)
        } else {
            (before.map_or(0, |run| run.end), self.character.get(index).map_or(usize::MAX, |run| run.begin), &[])
        }
    }

    pub fn symbol_at(&self, fc: usize, overlay: &[u8]) -> Option<(&str, u16)> {
        let (_, _, bytes) = self.text_record(fc);
        if self.old {
            return None;
        }
        let mut records = Modifiers::new(bytes, false).with_overlay(overlay, OverlayCategory::Character);
        let mut resolved = None;
        while let Some((code, operand)) = records.entry()? {
            if code == 0x6a09 {
                resolved = Some(symbol(operand, &self.fonts)?);
            }
        }
        resolved
    }

    pub fn run_props(&self, bytes: &[u8]) -> Option<CharProps> {
        let mut props = CharProps::default();
        character(&mut props, &CharProps::default(), Modifiers::new(bytes, self.old), &self.fonts)?;
        Some(props)
    }

    pub fn story_run(&self, fc: usize, bytes: &[u8], overlay: &[u8], doc: &mut Document) -> Option<CharProps> {
        let mut props = CharProps::default();
        let defaults = CharProps::default();
        let needs_paragraph_style = [bytes, overlay].into_iter().any(|group| group.windows(2).any(|pair| pair == [0x47, 0xca]));
        let base = if needs_paragraph_style {
            Self::find_run(&self.paragraph, fc).and_then(|span| self.style(span.style)).map_or(&self.sheet.default_chr, |style| &style.chr)
        } else {
            &defaults
        };
        let combined = Modifiers::new(bytes, self.old).with_overlay(overlay, OverlayCategory::Character);
        let (marks, history) = character(&mut props, base, combined, &self.fonts)?;
        let mut revisions = self.revisions.borrow_mut();
        props.fmt_change = history.finish(self.revision_authors, &mut revisions, &props, doc)?;
        revisions.apply(self.revision_authors, marks, &mut props, doc)?;
        Some(props)
    }

    pub fn paragraph_needs_data(&self, fc: usize, overlay: &[u8]) -> bool {
        let bytes = Self::find_run(&self.paragraph, fc).map(|span| span.bytes).unwrap_or_default();
        !self.old && [bytes, overlay].into_iter().any(references_data_stream)
    }

    pub fn paragraph_props(
        &self,
        fc: usize,
        overlay: &[u8],
        data: Option<&[u8]>,
        doc: &mut Document,
        outline: Option<&crate::sections::Outline>,
    ) -> Option<(ParaProps, crate::tables::Mark, usize)> {
        let span = Self::find_run(&self.paragraph, fc).copied().unwrap_or_default();
        let mut props = ParaProps { style: self.style(span.style).map(|style| style.id.clone()), ..Default::default() };
        let mut table = crate::tables::Mark::default();
        let combined = Modifiers::new(span.bytes, self.old).with_overlay(overlay, OverlayCategory::Paragraph).with_data(data);
        let parsed =
            paragraph(&mut props, combined, Some(&mut table), Some(self), &self.approximate_shading, (&self.legacy_lists, &self.fonts, outline))?;
        let mut revisions = self.revisions.borrow_mut();
        props.fmt_change = parsed.paragraph_history.finish(self.revision_authors, &mut revisions, &props, doc)?;
        table.row.fmt_change = parsed.row_history.finish(self.revision_authors, &mut revisions, &table.row, doc)?;
        props.num_change = revisions.number(self.revision_authors, parsed.number_inserted, parsed.number_revision, doc)?.map(Box::new);
        if let Some(index) = table.style {
            let style = self.style(index)?;
            if style.kind != StyleKind::Table {
                return None;
            }
            table.style_name = Some(style.id.clone());
        }
        Some((props, table, parsed.linked_bytes))
    }

    pub fn level_paragraph(&self, bytes: &[u8]) -> Option<ParaProps> {
        let mut props = ParaProps::default();
        paragraph(&mut props, Modifiers::new(bytes, self.old), None, Some(self), &self.approximate_shading, (&self.legacy_lists, &self.fonts, None))?;
        Some(props)
    }

    fn style(&self, slot: usize) -> Option<&Style> {
        self.sheet.styles.get(self.index.get(slot).copied().flatten()?)
    }

    pub fn attach_legacy_lists(&self, doc: &mut Document) -> Option<()> {
        let mut legacy = self.legacy_lists.take();
        if !legacy.is_empty() {
            legacy.arrange_columns(doc)?;
            legacy.append_to(Arc::make_mut(&mut doc.numbering));
        }
        Some(())
    }

    pub fn legacy_page(&self, fc: usize, default: u16) -> Option<u16> {
        if !self.old || default != 1252 || self.legacy_ascii {
            return Some(default);
        }
        let (_, _, bytes) = self.text_record(fc);
        let mut modifiers = Modifiers::new(bytes, true);
        let mut page = None;
        let mut language = None;
        while let Some((code, value)) = modifiers.entry()? {
            if code == 0x4a4f {
                page = self.fonts.charsets.get(usize::from(short(value, 0).ok()?)).and_then(|&n| charset_code_page(i32::from(n)));
            } else if code == 0x61 {
                language = short(value, 0).ok();
            }
        }
        page = page.or_else(|| language.and_then(legacy_language_page));
        let span = Self::find_run(&self.paragraph, fc).copied().unwrap_or_default();
        if page.is_none()
            && let Some(name) = self.style(span.style).and_then(|style| style.chr.font.as_deref())
        {
            page = self
                .fonts
                .names
                .iter()
                .position(|value| value == name)
                .and_then(|i| self.fonts.charsets.get(i))
                .and_then(|&n| charset_code_page(i32::from(n)));
        }
        let code = page.or_else(|| self.legacy_language.and_then(legacy_language_page)).unwrap_or(default);
        (!document::encoding::is_multibyte_code_page(code)).then_some(code)
    }
}

fn legacy_language_page(language: u16) -> Option<u16> {
    match language & 0x3ff {
        0x05 | 0x0e | 0x15 | 0x18 | 0x1b | 0x24 => Some(1250),
        0x02 | 0x19 | 0x22 | 0x23 | 0x2f | 0x3f => Some(1251),
        0x08 => Some(1253),
        0x1f => Some(1254),
        0x0d => Some(1255),
        0x01 => Some(1256),
        0x25..=0x27 => Some(1257),
        0x2a => Some(1258),
        0x1e => Some(874),
        0x11 => Some(932),
        0x12 => Some(949),
        0x04 if matches!(language, 0x0404 | 0x0c04 | 0x1404) => Some(950),
        0x04 => Some(936),
        _ => None,
    }
}

#[cfg(test)]
mod shading_tests {
    use super::*;

    #[test]
    fn legacy_document_language_resolves_cyrillic_without_a_run_font() {
        let formatting = Formatting {
            paragraph: vec![],
            character: vec![],
            sheet: Arc::new(StyleSheet::empty()),
            fonts: Faces { names: vec![], charsets: vec![] },
            index: vec![],
            old: true,
            groups: None,
            legacy_ascii: false,
            legacy_language: Some(0x0419),
            approximate_shading: Cell::new(false),
            legacy_lists: RefCell::new(LegacyLists::default()),
            revision_authors: Some(&[]),
            revisions: RefCell::new(Revisions::default()),
        };
        let page = formatting.legacy_page(0, 1252).unwrap();
        let title: String = [0xce, 0xcf, 0xc5, 0xd0, 0xc0, 0xd6, 0xc8, 0xdf].into_iter().map(|byte| windows_byte(page, byte)).collect();
        assert_eq!(title, "ОПЕРАЦИЯ");
    }

    #[test]
    fn validates_and_blends_percentage_shading() {
        let operand = [10, 0, 0, 0, 0, 255, 255, 255, 0, 4, 0];
        assert_eq!(paragraph_fill(&operand), Some(Some(Rgb(204, 204, 204))));
        let mut stripe = operand;
        stripe[9] = 14;
        assert_eq!(paragraph_fill(&stripe), None);
        assert_eq!(paragraph_fill(&operand[..10]), None);
        for pattern in [0, 1] {
            let mut solid = operand;
            solid[9] = pattern;
            assert_eq!(paragraph_fill(&solid), Some(Some(if pattern == 0 { Rgb(255, 255, 255) } else { Rgb::BLACK })));
        }
    }

    #[test]
    fn nested_paragraph_property_links_resume_in_order_and_reject_cycles() {
        let initial = [0x46, 0x66, 0, 0, 0, 0, 0x07, 0x24, 1];
        let nested = [9, 0, 0x6b, 0x64, 11, 0, 0, 0, 0x06, 0x24, 1, 3, 0, 0x05, 0x24, 1];
        let mut records = Modifiers::new(&initial, false).with_data(Some(&nested));
        for opcode in [0x2405, 0x2406, 0x2407] {
            assert_eq!(records.entry(), Some(Some((opcode, &[1][..]))));
        }
        assert_eq!(records.entry(), Some(None));
        let mut bad = nested;
        bad[4] = 0;
        assert_eq!(Modifiers::new(&initial, false).with_data(Some(&bad)).entry(), None);
    }

    #[test]
    fn table_styles_keep_body_defaults_and_conditional_shading_and_emphasis() {
        let mut base_table = vec![0x34, 0xd6, 6, 0, 1, 0x0a, 3, 180, 0];
        base_table.extend([0x6a, 0xd6, 15, 1, 0, 0x60, 0xd6, 10, 0, 0, 0, 255, 10, 20, 30, 0, 0, 0]);
        let para = [0, 0, 0x61, 0x24, 2, 0x66, 0xc6, 5, 1, 0, 0x61, 0x24, 1];
        let chr = [0x85, 0xca, 5, 1, 0, 0x35, 0x08, 1];
        let mut base_paragraph = ParaProps::default();
        let mut base_character = CharProps::default();
        let styles = read_table_style(
            [&base_table, &para, &chr],
            &mut base_paragraph,
            &mut base_character,
            &Cell::new(false),
            (&RefCell::new(LegacyLists::default()), &Faces::default()),
        )
        .unwrap();
        assert_eq!(styles.cell_margins, Some([0., 9., 0., 9.]));
        assert_eq!(base_paragraph.align, Some(Align::Right));
        assert!(base_character.is_empty());
        let first_row = styles.part(TablePart::FirstRow);
        assert_eq!(first_row.fill, Some(Rgb(10, 20, 30)));
        assert_eq!(first_row.chr.bold, Some(true));
        assert_eq!(styles.region_paragraphs[&TablePart::FirstRow].align, Some(Align::Center));
    }
}
