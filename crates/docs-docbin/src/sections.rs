//! Physical page setup and story boundaries in a Word section directory.

use crate::{
    properties::Modifiers,
    stream::{Source, long, short, window},
};
use skaf_docs_model::{
    Rgb, SectionProps,
    props::{Border, BorderStyle, Borders},
    section::{NotePos, NoteRestart, PageBorderArt, PageBorderEffect, PageBorderPages, PageBorderSettings, SectionStart},
};
use std::collections::BTreeMap;

const MAX_COLUMNS: usize = 44;

/// Section-scoped legacy list metadata. The offsets in the level records
/// index a shared pool of 32 UTF-16 code units.
#[derive(Default, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Outline {
    pub records: Option<Box<[u8; 212]>>,
    pub colors: Option<[[u8; 4]; 9]>,
}

pub(crate) struct Sections {
    pub outlines: BTreeMap<usize, Outline>,
    pub closes: BTreeMap<usize, SectionProps>,
    pub last: SectionProps,
}

impl Sections {
    pub fn load(source: &Source, body_end: usize) -> Option<Self> {
        let mut sections = Self { outlines: BTreeMap::new(), closes: BTreeMap::new(), last: SectionProps::default() };
        if source.legacy() {
            // These older formats expose their own page breaks through the text.
            return Some(sections);
        }
        let directory = source.record(6).ok()?;
        if directory.is_empty() {
            return Some(sections);
        }
        let len = directory.len().checked_sub(4)?;
        if !len.is_multiple_of(16) {
            return None;
        }
        let count = len / 16;
        if !(1..=1024).contains(&count) {
            return None;
        }
        let entries = 4 * (count + 1);
        let mut prior = long(directory, 0).ok()?;
        if prior != 0 {
            return None;
        }
        for index in 0..count {
            let end = long(directory, 4 * (index + 1)).ok()?;
            let last = index + 1 == count;
            let valid = if last { (body_end..=source.lengths.iter().sum::<usize>() + 1).contains(&end) } else { end < body_end };
            if end <= prior || !valid {
                return None;
            }
            let start = prior;
            prior = end;
            let mut outline = Outline::default();
            let location = long(directory, entries + 2 + 12 * index).ok()?;
            let props = if location == u32::MAX as usize {
                SectionProps::default()
            } else {
                let n = usize::from(short(source.word(), location).ok()?);
                let bytes = window(source.word(), location + 2, n).ok()?;
                decode_section(bytes, &mut outline)?
            };
            // An empty record ends the preceding section's numbering.
            if outline.records.is_some() || sections.outlines.last_key_value().is_some_and(|(_, o)| o.records.is_some()) {
                sections.outlines.insert(start, outline);
            }
            if last {
                sections.last = props;
            } else {
                sections.closes.insert(end, props);
            }
        }
        Some(sections)
    }
}

pub(super) fn page_setup(data: &[u8]) -> Option<SectionProps> {
    decode_section(data, &mut Outline::default())
}

fn decode_section(data: &[u8], outline: &mut Outline) -> Option<SectionProps> {
    let mut section = SectionProps::default();
    let mut restart = false;
    let mut page_start = 0;
    let mut orientation = None;
    let mut equal_columns = true;
    let mut column_gap = None;
    let mut widths = [None; MAX_COLUMNS];
    let mut gaps = [None; MAX_COLUMNS];
    let mut border_settings = 0;
    let mut borders = [None; 4];
    let mut input = Modifiers::new(data, false);
    while let Some((code, arg)) = input.entry()? {
        let val = arg.first().copied().unwrap_or_default();
        let points = || Some((f32::from(short(arg, 0).ok()? as i16) / 20.).clamp(0., 1584.));
        match code {
            0xf203 | 0xf204 => {
                let index = usize::from(val);
                let width = code == 0xf203;
                let dest = if width { &mut widths } else { &mut gaps };
                let size = short(arg, 1).ok()?;
                if size > 31680 || (width && size < 718) {
                    return None;
                }
                *dest.get_mut(index)? = Some(size);
            }
            0x3005 if val <= 1 => equal_columns = val == 1,
            0x3006 if val <= 1 => section.form_prot = Some(val == 0),
            0x5007 => section.paper_src_first = Some(short(arg, 0).ok()?),
            0x5008 => section.paper_src_other = Some(short(arg, 0).ok()?),
            0x303b => {
                section.footnote_pr.pos = Some(match val {
                    1 => NotePos::PageBottom,
                    2 => NotePos::BeneathText,
                    _ => return None,
                });
            }
            0x303c | 0x303e | 0x503f..=0x5042 => {
                let foot = matches!(code, 0x303c | 0x503f | 0x5040);
                let notes = if foot { &mut section.footnote_pr } else { &mut section.endnote_pr };
                match code {
                    0x303c | 0x303e => {
                        notes.num_restart = Some(match val {
                            0 => NoteRestart::Continuous,
                            1 => NoteRestart::EachSect,
                            2 if foot => NoteRestart::EachPage,
                            _ => return None,
                        })
                    }
                    0x503f | 0x5041 => {
                        let offset = short(arg, 0).ok()?;
                        if offset > 16383 {
                            return None;
                        }
                        notes.num_start = Some(u32::from(offset.max(1)));
                    }
                    _ => notes.num_fmt = Some(crate::lists::format(u8::try_from(short(arg, 0).ok()?).ok()?)),
                }
            }
            // Older section records also store a header presence mask,
            // chapter numbering descriptors and an obsolete revision mark.
            // The actual header stories are read from their own directory.
            0x3014 if val <= 63 => (),
            0xd202 => {
                let [212, record @ ..] = arg else { return None };
                outline.records = Some(Box::new(record.try_into().ok()?));
            }
            0xd238 => {
                let [36, data @ ..] = arg else { return None };
                let (colors, rest) = data.as_chunks::<4>();
                if !rest.is_empty() {
                    return None;
                }
                outline.colors = Some(colors.try_into().ok()?);
            }
            0x3009 => {
                section.start = match val {
                    0 => SectionStart::Continuous,
                    1 => SectionStart::NextColumn,
                    3 => SectionStart::EvenPage,
                    4 => SectionStart::OddPage,
                    _ => SectionStart::NextPage,
                }
            }
            0x300a => section.title_page = val != 0,
            0x500b => {
                let count = usize::from(short(arg, 0).ok()?) + 1;
                if count > MAX_COLUMNS {
                    return None;
                }
                section.columns.count = count as u32;
            }
            0x900c => {
                let space = short(arg, 0).ok()?;
                if space > 31680 {
                    return None;
                }
                column_gap = Some(f32::from(space) / 20.);
            }
            0x300e => section.page_num_format = crate::lists::format(val),
            0x3011 if val <= 1 => restart = val == 1,
            0x3012 if val == 0 => (), // Endnotes follow the document setting.
            0x501c => page_start = u32::from(short(arg, 0).ok()?),
            0x7044 => page_start = u32::try_from(long(arg, 0).ok()?.min(0x7fff_fffe)).ok()?,
            0x301d if matches!(val, 1 | 2) => orientation = Some(val == 2),
            0xb017 => section.header = points()?,
            0xb018 => section.footer = points()?,
            0x3019 if val <= 1 => section.columns.separator = val == 1,
            0xb01f => section.page_w = points()?.max(7.2),
            0xb020 => section.page_h = points()?.max(7.2),
            0xb021 => section.margin_left = points()?,
            0xb022 => section.margin_right = points()?,
            0x9023 => section.margin_top = points()?,
            0x9024 => section.margin_bottom = points()?,
            0xb025 => section.gutter = points()?,
            0x3228 if val <= 1 => section.rtl = val == 1,
            0x702b..=0x702e => borders[usize::from(code - 0x702b)] = Some((arg, true)),
            0xd234..=0xd237 => borders[usize::from(code - 0xd234)] = Some((arg, false)),
            0x522f => border_settings = short(arg, 0).ok()?,
            // These low-level grid/printer values have no effect on the
            // existing WordBinary editor mapping.
            0x5026 | 0x5032 | 0x5033 | 0x9031 | 0x7030 | 0x703a => {}
            _ => return None,
        }
    }
    for notes in [&mut section.footnote_pr, &mut section.endnote_pr] {
        if matches!(notes.num_restart, Some(NoteRestart::EachSect | NoteRestart::EachPage)) {
            notes.num_start = None;
        }
    }
    let count = section.columns.count as usize;
    if equal_columns && count > 1 {
        section.columns.space = column_gap.unwrap_or(section.columns.space);
    } else if !equal_columns && (count > 1 || widths[0].is_some()) {
        if widths[count..].iter().any(Option::is_some) || gaps[count - 1..].iter().flatten().any(|&gap| gap != 0) {
            return None;
        }
        section.columns.widths.reserve_exact(count);
        for i in 0..count {
            section.columns.widths.push((f32::from(widths[i]?) / 20., f32::from(gaps[i].unwrap_or(0)) / 20.));
        }
    }
    if borders.iter().any(Option::is_some) {
        let mut edges = Borders::default();
        let targets = crate::properties::word_border_order(&mut edges);
        let mut effects = [PageBorderEffect::default(); 4];
        for ((target, edge), effect) in targets.into_iter().zip(borders).zip(&mut effects) {
            if let Some((raw, legacy)) = edge
                && let Some((border, imported_effect)) = page_border(raw, legacy)?
            {
                *target = Some(border);
                *effect = imported_effect;
            }
        }
        if edges.any_visible() {
            let pages = match border_settings & 7 {
                0 => PageBorderPages::All,
                1 => PageBorderPages::First,
                2 => PageBorderPages::AfterFirst,
                _ => return None,
            };
            let behind = match border_settings >> 3 & 3 {
                0 => false,
                1 => true,
                _ => return None,
            };
            let from_page = match border_settings >> 5 {
                0 => false,
                1 => true,
                _ => return None,
            };
            section.page_border_settings = PageBorderSettings { pages, behind, from_page, effects };
            section.page_borders = Some(edges);
        }
    }
    section.landscape = orientation.unwrap_or(section.page_w > section.page_h);
    section.page_num_start = restart.then_some(page_start);
    Some(section)
}

fn page_border(arg: &[u8], legacy: bool) -> Option<Option<(Border, PageBorderEffect)>> {
    let (weight, kind, color, spacing) = if legacy {
        let &[weight, kind, color, spacing] = arg else { return None };
        if arg == [255; 4] {
            return Some(None);
        }
        (weight, kind, if color == 0 { None } else { Some(crate::properties::palette(color)?) }, spacing)
    } else {
        let &[8, red, green, blue, auto, weight, kind, spacing, _] = arg else { return None };
        if arg[1..] == [255; 8] {
            return Some(None);
        }
        let color = match auto {
            0 => Some(Rgb(red, green, blue)),
            255 => None,
            _ => return None,
        };
        (weight, kind, color, spacing)
    };
    let art = PageBorderArt::from_binary_code(kind);
    if kind == 0 {
        return Some(None);
    }
    let style = if art.is_some() { BorderStyle::Single } else { crate::properties::line_border_style(kind)? };
    let width = if art.is_some() { f32::from(weight.clamp(1, 31)) } else { f32::from(weight.max(2)) / 8. };
    let border = Border { style, color, metrics: From::from((width, f32::from(spacing & 31))) };
    let effect = PageBorderEffect { art, shadow: spacing & 0x20 != 0, frame: spacing & 0x40 != 0 };
    Some(Some((border, effect)))
}

#[cfg(test)]
mod section_records {
    use super::*;
    #[test]
    fn import_note_scope_trays_and_form_exception() {
        let section = page_setup(&[6, 48, 1, 7, 80, 11, 0, 8, 80, 4, 0, 59, 48, 2, 60, 48, 0, 63, 80, 6, 0, 66, 80, 2, 0]).unwrap();
        assert_eq!(section.form_prot, Some(false));
        assert_eq!((section.paper_src_first, section.paper_src_other), (Some(11), Some(4)));
        assert_eq!(section.footnote_pr.pos, Some(NotePos::BeneathText));
        assert_eq!(section.footnote_pr.num_start, Some(6));
        assert_eq!(section.footnote_pr.num_restart, Some(NoteRestart::Continuous));
        assert_eq!(section.endnote_pr.num_fmt, Some(crate::lists::format(2)));
        assert!(page_setup(&[62, 48, 2]).is_none());
        assert!(page_setup(&[63, 80, 0, 64]).is_none());
    }

    #[test]
    fn art_uses_points_while_lines_use_eighths() {
        let (art, fx) = page_border(&[12, 64, 0, 32], true).unwrap().unwrap();
        assert_eq!(art.metrics.width, 12.);
        assert!(fx.art.is_some() && fx.shadow);
        assert_eq!(page_border(&[12, 1, 0, 0], true).unwrap().unwrap().0.metrics.width, 1.5);
        assert!(page_border(&[1, 230, 0, 0], true).is_none());
    }

    #[test]
    fn page_borders_decode_distinct_compound_and_patterned_lines() {
        for (kind, style) in [
            (0x09, BorderStyle::DotDotDash),
            (0x15, BorderStyle::DoubleWave),
            (0x16, BorderStyle::DashSmallGap),
            (0x17, BorderStyle::DashDotStroked),
            (0x18, BorderStyle::ThreeDEmboss),
            (0x19, BorderStyle::ThreeDEngrave),
        ] {
            assert_eq!(page_border(&[24, kind, 0, 0], true).unwrap().unwrap().0.style, style);
            assert_eq!(page_border(&[8, 0, 0, 0, 255, 24, kind, 0, 0], false).unwrap().unwrap().0.style, style);
        }
    }
}
