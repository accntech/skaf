//! Assemble UTF-16 stories incrementally. An invalid boundary cancels the
//! entire import so callers never receive a partly decoded document.
use crate::DocbinError as Error;
use crate::bookmarks::Boundary;
use crate::fields::Fields;
use crate::properties::{Formatting, TextRun};
use crate::sections::Sections;
use crate::stream::{PieceAttrs, Pieces, Source, long};
use crate::tables::{Mark, Tables};
use document::{Blocks, CharProps, Document, InlineObject, Paragraph, PartKind, SectionProps, para::NoteKind};
use std::{collections::BTreeMap, ops::Range, sync::Arc};

type Result<T> = std::result::Result<T, Error>;
const MAX_MARKS: usize = 2_000_000;
const MAX_NOTES: usize = 50_000;
const MAX_FIELDS: usize = 100_000;
const MAX_LINK_TARGET: usize = 4096;
const MAX_LINK_BYTES: usize = 32 << 20;
const MAX_OVERLAY_WORK: usize = 128 << 20;
type Notes = BTreeMap<usize, (NoteKind, u32)>;

#[derive(Default)]
struct Budget<'a> {
    pictures: crate::pictures::Pictures<'a>,
    paragraphs: usize,
    fields: usize,
    link_bytes: usize,
    overlay_bytes: usize,
}

impl Budget<'_> {
    fn link(&mut self, size: usize) -> Result<()> {
        self.link_bytes = self.link_bytes.saturating_add(size);
        if self.link_bytes > MAX_LINK_BYTES {
            return Err(Error::Limit("Word hyperlink targets exceed the formatting budget".into()));
        }
        Ok(())
    }

    fn overlay(&mut self, size: usize) -> Result<()> {
        self.overlay_bytes = self.overlay_bytes.saturating_add(size);
        if self.overlay_bytes > MAX_OVERLAY_WORK {
            return Err(Error::Limit("Word piece properties exceed the formatting budget".into()));
        }
        Ok(())
    }
}

#[derive(Default)]
enum FieldRead {
    #[default]
    Body,
    Instruction {
        start: usize,
        code: String,
    },
    Scalar {
        code: String,
        result: String,
    },
    Hyperlink {
        code: String,
        target: String,
    },
}

impl FieldRead {
    fn is_open(&self) -> bool {
        !matches!(self, Self::Body)
    }

    fn has_result(&self) -> bool {
        matches!(self, Self::Scalar { .. } | Self::Hyperlink { .. })
    }

    fn code(&self) -> Option<&str> {
        match self {
            Self::Body => None,
            Self::Instruction { code, .. } | Self::Scalar { code, .. } | Self::Hyperlink { code, .. } => Some(code),
        }
    }

    fn link(&self) -> Option<&String> {
        if let Self::Hyperlink { target, .. } = self { Some(target) } else { None }
    }
}

#[derive(Default)]
struct Story<'a> {
    blocks: Blocks,
    tables: Tables,
    para: Paragraph,
    pending: String,
    field: FieldRead,
    form: String,
    toc_end: Option<usize>,
    lead: Option<u16>,
    link_range: Option<(usize, String)>,
    shape_preview: Option<usize>,
    storage_id: Option<i32>,
    displayed_object: bool,
    run: Option<TextRun<'a>>,
    piece_key: u16,
    formatting: CharProps,
    legacy_run: Option<(usize, usize, u16)>,
    section_marks: usize,
    mark_cursor: usize,
    open_bookmarks: BTreeMap<&'a str, usize>,
    invalid: bool,
}

impl<'a> Story<'a> {
    fn bookmark_boundaries(&mut self, cp: usize, markers: &'a [Boundary], budget: &mut Budget<'_>) -> Result<()> {
        while let Some(mark) = markers.get(self.mark_cursor).filter(|mark| mark.cp == cp) {
            self.mark_cursor += 1;
            let object = if mark.opening {
                *self.open_bookmarks.entry(mark.name.as_str()).or_default() += 1;
                InlineObject::BookmarkStart { name: mark.name.clone() }
            } else {
                let Some(count) = self.open_bookmarks.get_mut(mark.name.as_str()).filter(|count| **count > 0) else {
                    continue;
                };
                *count -= 1;
                InlineObject::BookmarkEnd { name: mark.name.clone() }
            };
            self.flush();
            if let Some(target) = self.active_link() {
                budget.link(target.len())?;
            }
            self.para.push_object(object, &CharProps::default());
        }
        Ok(())
    }

    fn append(&mut self, ch: char) {
        match &mut self.field {
            FieldRead::Body | FieldRead::Hyperlink { .. } => self.pending.push(ch),
            FieldRead::Instruction { code, .. } => code.push(ch),
            FieldRead::Scalar { result, .. } => result.push(ch),
        }
    }

    fn active_link(&self) -> Option<&String> {
        self.field.link().or_else(|| self.link_range.as_ref().map(|pair| &pair.1))
    }

    fn flush(&mut self) {
        if !self.pending.is_empty() {
            if let Some(target) = self.active_link() {
                let props = CharProps { link: Some(target.clone()), ..self.formatting.clone() };
                self.para.push_text(&self.pending, &props);
            } else {
                self.para.push_text(&self.pending, &self.formatting);
            }
            self.pending.clear();
        }
    }

    fn paragraph(&mut self, mark: Mark, cell_end: bool, budget: &mut Budget<'_>) -> Result<()> {
        if budget.paragraphs >= MAX_MARKS {
            return Err(Error::Limit("Too many paragraphs across Word stories".into()));
        }
        budget.paragraphs += 1;
        if let Some(target) = self.active_link() {
            budget.link(target.len())?;
        }
        self.flush();
        if self.tables.paragraph(std::mem::take(&mut self.para), mark, cell_end, &mut self.blocks).is_none() {
            self.invalid = true;
        }
        Ok(())
    }

    fn unit(
        &mut self,
        (cp, fc): (usize, usize),
        mut unit: u16,
        attrs: PieceAttrs<'a>,
        context: &Context<'a>,
        budget: &mut Budget<'_>,
        doc: &mut Document,
    ) -> Result<()> {
        self.bookmark_boundaries(cp, context.markers, budget)?;
        let formats = context.formats;
        if self.piece_key != attrs.key || self.run.is_none_or(|(start, end, _)| !(start..end).contains(&fc)) {
            let run = formats.text_record(fc);
            let overlay = attrs.overlay.bytes();
            budget.overlay(overlay.len())?;
            if let Some(props) = formats.story_run(fc, run.2, overlay, doc) {
                if props != self.formatting {
                    self.flush();
                    if let Some(target) = self.active_link() {
                        budget.link(target.len())?;
                    }
                    self.formatting = props;
                }
                self.run = Some(run);
                self.piece_key = attrs.key;
            } else {
                self.invalid = true;
                return Ok(());
            }
        }
        if let Some(default) = attrs.page {
            if self.legacy_run.is_none_or(|(start, end, _)| !(start..end).contains(&fc)) {
                let Some(page) = formats.legacy_page(fc, default) else {
                    self.invalid = true;
                    return Ok(());
                };
                let (start, end, _) = formats.text_record(fc);
                self.legacy_run = Some((start, end, page));
            }
            let page = self.legacy_run.map_or(default, |run| run.2);
            unit = document::encoding::windows_byte(page, unit as u8) as u16;
        }
        if let Some(high) = self.lead.take() {
            if (0xdc00..=0xdfff).contains(&unit) {
                let scalar = 0x10000 + ((u32::from(high) - 0xd800) << 10) + u32::from(unit) - 0xdc00;
                self.append(char::from_u32(scalar).unwrap_or(char::REPLACEMENT_CHARACTER));
                return Ok(());
            }
            self.append(char::REPLACEMENT_CHARACTER);
        }
        // Word stores a placeholder in the text stream and the actual
        // Unicode value and font in a CSymbol run. Keep adjacent text in
        // its original font, even if both came from the same piece.
        if unit == 0x28
            && let Some((font, code)) = formats.symbol_at(fc, attrs.overlay.bytes())
        {
            let scalar = char::from_u32(u32::from(code)).unwrap_or(char::REPLACEMENT_CHARACTER);
            if self.field.is_open() && self.field.link().is_none() {
                self.append(scalar);
            } else {
                self.flush();
                budget.overlay(font.len())?;
                if let Some(target) = self.active_link() {
                    budget.link(target.len())?;
                }
                let props = CharProps { sym_font: Some(font.to_owned()), link: self.active_link().cloned(), ..self.formatting.clone() };
                self.para.push_text(scalar.encode_utf8(&mut [0; 4]), &props);
            }
            return Ok(());
        }
        match unit {
            // Old Word can pad a hidden run with NUL, which has no
            // representation in XML. Keep rejecting visible control bytes.
            0 if !self.field.is_open() && self.formatting.hidden == Some(true) => (),
            0xd800..=0xdbff => self.lead = Some(unit),
            0x13 if !self.field.is_open() => {
                if budget.fields == MAX_FIELDS {
                    return Err(Error::Limit("Too many Word fields".into()));
                }
                budget.fields += 1;
                self.flush();
                self.field = FieldRead::Instruction { start: cp, code: String::new() };
            }
            0x14 if !self.field.has_result() => {
                let FieldRead::Instruction { start, code } = &mut self.field else {
                    self.invalid = true;
                    return Ok(());
                };
                let field_start = *start;
                if let Some(keyword) = context.fields.keyword(field_start)
                    && let Some(local) = code.split_whitespace().next()
                    && !local.eq_ignore_ascii_case(keyword)
                {
                    let start = code.len() - code.trim_start().len();
                    code.replace_range(start..start + local.len(), keyword);
                }
                let is_toc = code.split_whitespace().next().is_some_and(|command| command.eq_ignore_ascii_case("TOC"));
                if is_toc && self.toc_end.is_none() {
                    let Some((end, flags)) = context.fields.matching_end(field_start, self.toc_end.is_some() || self.link_range.is_some()) else {
                        self.invalid = true;
                        return Ok(());
                    };
                    if flags.private_result || flags.flip_code_visibility || end <= cp {
                        self.invalid = true;
                        return Ok(());
                    }
                    self.toc_end = Some(end);
                    let instr = code.trim().to_owned();
                    self.field = FieldRead::Body;
                    self.para.push_object(
                        InlineObject::FieldStart { form: String::new(), instr, locked: flags.locked, dirty: flags.dirty },
                        &CharProps::default(),
                    );
                    return Ok(());
                }
                let extent = context.fields.matching_end(field_start, self.toc_end.is_some() || self.link_range.is_some());
                let private = extent.is_some_and(|(_, flags)| flags.private_result);
                if code.split_whitespace().next().is_some_and(|name| name.eq_ignore_ascii_case("EMBED")) {
                    self.storage_id = self.run.and_then(|run| crate::pictures::object_storage_id(run.2));
                }
                let target = (!private && code.len() <= MAX_LINK_TARGET)
                    .then(|| document::link::hyperlink_target(code))
                    .flatten()
                    .filter(|target| document::link::is_safe_href(target));
                if let Some(target) = &target {
                    budget.link(target.len())?;
                }
                // The result of a TOC hyperlink often contains a nested
                // PAGEREF. Keep the link on the label and nested object.
                if let Some((end, _)) = extent
                    && let Some(target) = target.as_ref()
                    && self.link_range.is_none()
                    && end > cp
                {
                    self.link_range = Some((end, target.clone()));
                    self.field = FieldRead::Body;
                    return Ok(());
                }
                let code = std::mem::take(code);
                self.field =
                    if let Some(target) = target { FieldRead::Hyperlink { code, target } } else { FieldRead::Scalar { code, result: String::new() } };
            }
            0x15 if self.link_range.as_ref().is_some_and(|(end, _)| *end == cp) && !self.field.is_open() => {
                self.flush();
                self.link_range = None;
            }
            0x15 if self.toc_end == Some(cp) && !self.field.is_open() => {
                self.toc_end = None;
                self.flush();
                self.para.push_object(InlineObject::FieldEnd, &CharProps::default());
            }
            0x15 if self.field.is_open() => {
                self.shape_preview = None;
                self.storage_id = None;
                if std::mem::take(&mut self.displayed_object) {
                    self.field = FieldRead::Body;
                    return Ok(());
                }
                if matches!(self.field, FieldRead::Hyperlink { .. }) {
                    self.flush();
                    self.field = FieldRead::Body;
                    return Ok(());
                }
                let (instr, mut result) = match std::mem::take(&mut self.field) {
                    FieldRead::Instruction { code, .. } => (code, String::new()),
                    FieldRead::Scalar { code, result } => (code, result),
                    FieldRead::Body | FieldRead::Hyperlink { .. } => return Ok(()),
                };
                let first = instr.split_whitespace().next().unwrap_or_default();
                if ["TOC", "ADDIN"].iter().any(|key| first.eq_ignore_ascii_case(key)) {
                    self.invalid = true;
                } else {
                    let Some(flags) = context.fields.end(cp, self.toc_end.is_some() || self.link_range.is_some()) else {
                        self.invalid = true;
                        return Ok(());
                    };
                    // Private field data can include non-display strings.
                    // Use the decoded form state, never expose that cache.
                    if flags.private_result {
                        result.clear();
                        if let Some(control) = document::legacy_form::LegacyForm::parse(&self.form)
                            && let Some(label) = control.shown_text()
                        {
                            result.push_str(label);
                        }
                    }
                    let field = InlineObject::Field {
                        instr: instr.trim().to_owned(),
                        result,
                        locked: flags.locked,
                        dirty: flags.dirty,
                        code: flags.flip_code_visibility,
                        form: std::mem::take(&mut self.form),
                    };
                    if let Some(link) = self.active_link() {
                        budget.link(link.len())?;
                    }
                    self.para.push_object(field, &CharProps { link: self.active_link().cloned(), ..Default::default() });
                }
            }
            0x08 if !self.field.is_open() || (self.field.has_result() && self.field.code().is_some_and(is_shape_instruction)) => {
                let (before, after) = budget.pictures.take_object_markers(cp);
                let Some(image) = budget.pictures.floating_at(cp, doc) else {
                    self.invalid = true;
                    return Ok(());
                };
                let plain = CharProps::default();
                let in_field = self.field.is_open();
                if in_field {
                    self.shape_preview = Some(cp + 1);
                } else {
                    self.flush();
                }
                // A preview may carry the only copy of a bookmark in its
                // textbox. Keep its range around the replacement picture.
                for marker in before {
                    self.para.push_object(marker, &plain);
                }
                let inherit = !in_field && matches!(&image, InlineObject::Image { .. });
                self.para.push_object(image, if inherit { &self.formatting } else { &plain });
                for marker in after {
                    self.para.push_object(marker, &plain);
                }
            }
            // Word stores an inline preview immediately after an editable
            // OfficeArt anchor in the result of the SHAPE field.
            0x01 if !self.field.has_result() && self.field.is_open() && self.run.is_some_and(|run| crate::pictures::is_field_data(run.2)) => {
                let name = self.field.code().and_then(|code| code.split_whitespace().next()).unwrap_or_default();
                if ["FORMDROPDOWN", "FORMTEXT", "FORMCHECKBOX"].iter().any(|n| name.eq_ignore_ascii_case(n)) {
                    let form = self.run.and_then(|run| crate::forms::read(run.2, budget.pictures.data()?, name));
                    if let Some(xml) = form {
                        budget.overlay(xml.len())?;
                        self.form = xml;
                    } else {
                        self.invalid = true;
                    }
                }
                // For all other fields this marker points at private data.
                // Never turn it into an image, execute it or follow a link.
                // Keep the public instruction and result in the field model.
            }
            0x01 if self.field.has_result() && self.field.code().is_some_and(is_preview_instruction) => {
                // Read only the local result. An EMBED separator can identify
                // a storage in this same container. LINK paths stay inert.
                let mut tokens = self.field.code().unwrap_or_default().split_whitespace();
                let name = tokens.next().unwrap_or_default();
                let Some(mut image) = self.run.and_then(|run| budget.pictures.read_object_preview(run.2, doc)) else {
                    if name.eq_ignore_ascii_case("INCLUDEPICTURE") && self.run.is_some_and(|run| budget.pictures.has_uncached_picture_link(run.2)) {
                        // A link-only picture has no bytes to display. Retain
                        // its field without requesting a file or remote URL.
                        return Ok(());
                    }
                    self.invalid = true;
                    return Ok(());
                };
                if name.eq_ignore_ascii_case("EMBED")
                    && let Some(id) = self.storage_id.take()
                    && let Some(program) = tokens.next()
                    && budget.pictures.retain_embedded(&mut image, id, program.trim_matches('"'), doc).is_none()
                {
                    self.invalid = true;
                    return Ok(());
                }
                self.para.push_object(image, &self.formatting);
                self.displayed_object = true;
            }
            0x01 if self.shape_preview == Some(cp) => self.shape_preview = None,
            0x01 if !self.field.is_open() && attrs.key == 0 => {
                let Some(image) = self.run.and_then(|run| budget.pictures.read(run.2, doc)) else {
                    self.invalid = true;
                    return Ok(());
                };
                self.flush();
                let props = CharProps { no_proof: None, ..self.formatting.clone() };
                self.para.push_object(image, &props);
            }
            0x02 if !self.field.is_open() => {
                if let Some(&(kind, id)) = context.notes.get(&cp) {
                    self.flush();
                    self.para.push_object(InlineObject::NoteRef { kind, id, custom: String::new() }, &CharProps::default());
                }
            }
            0x07 | 0x0d | 0x0c if !self.field.is_open() && (unit != 0x0c || context.closes.is_some_and(|s| s.contains_key(&(cp + 1)))) => {
                let overlay = attrs.overlay.bytes();
                budget.overlay(overlay.len())?;
                let data = if formats.paragraph_needs_data(fc, overlay) { budget.pictures.data() } else { None };
                let outline = context.outlines.and_then(|map| map.range(..=cp).next_back()).map(|(_, record)| record);
                let Some((props, mark, linked_bytes)) = formats.paragraph_props(fc, overlay, data, doc, outline) else {
                    self.invalid = true;
                    return Ok(());
                };
                budget.overlay(linked_bytes)?;
                self.para.props = props;
                self.para.mark.clone_from(&self.formatting);
                if let Some(section) = context.closes.and_then(|sections| sections.get(&(cp + 1))) {
                    self.para.section = Some(Box::new(section.clone()));
                    self.section_marks += 1;
                }
                self.paragraph(mark, unit == 0x07, budget)?;
            }
            0x0b => self.append('\n'),
            0x1e => self.append('\u{2011}'),
            0x1f => self.append('\u{ad}'),
            // Some header streams contain a stale end marker after the
            // closing paragraph. Never close an unrelated or listed field.
            0x15 if context.closes.is_none() && !self.field.is_open() && self.toc_end.is_none() && !context.fields.listed(cp) => {}
            0x05 => {} // Annotation anchors have no inline object in the model.
            9 | 12 | 14 | 32.. => self.append(char::from_u32(u32::from(unit)).unwrap_or(char::REPLACEMENT_CHARACTER)),
            _ => self.invalid = true,
        }
        Ok(())
    }

    fn build(pieces: &Pieces<'a>, span: Range<usize>, context: &Context<'a>, budget: &mut Budget<'_>, doc: &mut Document) -> Result<Option<Blocks>> {
        let mut out = Self {
            tables: Tables::with_styles(std::sync::Arc::clone(&doc.styles)),
            mark_cursor: context.markers.partition_point(|mark| mark.cp < span.start),
            ..Self::default()
        };
        let limit = span.end;
        pieces.visit(span, |cp, fc, unit, attrs| {
            out.unit((cp, fc), unit, attrs, context, budget, doc)?;
            Ok(!out.invalid)
        })?;
        // Do not carry open ranges into an unrelated story.
        if out.open_bookmarks.values().any(|n| *n != 0) || context.markers.get(out.mark_cursor).is_some_and(|mark| mark.cp < limit) {
            return Ok(None);
        }
        if out.invalid
            || out.field.is_open()
            || out.link_range.is_some()
            || out.toc_end.is_some()
            || context.closes.is_some_and(|s| s.len() != out.section_marks)
        {
            return Ok(None);
        }
        if out.lead.is_some() {
            out.append(char::REPLACEMENT_CHARACTER);
        }
        if !out.pending.is_empty() || !out.para.is_empty() {
            out.paragraph(Mark::default(), false, budget)?;
        }
        if out.invalid || out.tables.end(&mut out.blocks).is_none() {
            return Ok(None);
        }
        if out.blocks.is_empty() {
            out.paragraph(Mark::default(), false, budget)?;
        }
        Ok(Some(out.blocks))
    }
}

fn is_preview_instruction(code: &str) -> bool {
    code.split_whitespace()
        .next()
        .is_some_and(|keyword| ["EMBED", "LINK", "CONTROL", "INCLUDEPICTURE"].iter().any(|name| name.eq_ignore_ascii_case(keyword)))
}

fn is_shape_instruction(code: &str) -> bool {
    code.split_whitespace().next().is_some_and(|keyword| keyword.eq_ignore_ascii_case("SHAPE"))
}

struct Context<'a> {
    formats: &'a Formatting<'a>,
    notes: &'a Notes,
    markers: &'a [Boundary],
    fields: &'a Fields,
    closes: Option<&'a BTreeMap<usize, SectionProps>>,
    outlines: Option<&'a BTreeMap<usize, crate::sections::Outline>>,
}

pub(super) fn decode(input: &[u8], password: Option<&str>) -> Result<Option<Document>> {
    let Some(source) = Source::open(input, password)? else {
        return Ok(None);
    };
    let Some(pieces) = source.pieces()? else {
        return Ok(None);
    };
    let Some(formats) = Formatting::read(&source) else {
        return Ok(None);
    };
    let (mut sections, legacy_headers) = if source.legacy() && source.lengths[2] != 0 {
        let Some((sections, headers)) = crate::legacy_sections::load(&source, &pieces) else {
            return Ok(None);
        };
        (sections, Some(headers))
    } else {
        let Some(sections) = Sections::load(&source, source.lengths[0]) else {
            return Ok(None);
        };
        (sections, None)
    };
    let Some(lists) = crate::lists::read(&source, &formats) else {
        return Ok(None);
    };
    let mut doc = Document::new();
    doc.numbering = Arc::new(lists);
    doc.styles = formats.sheet.clone();
    doc.core.clone_from(&source.core);
    doc.settings.compat_mode = Some(11);
    let mut notes = Notes::new();
    let mut budget = Budget::default();
    let picf_input = if crate::stream::short(source.word(), 10)? & 0x100 == 0 { input } else { &[] };
    let Some(pictures) = crate::pictures::Pictures::new(picf_input, &source) else {
        return Ok(None);
    };
    budget.pictures = pictures;
    let Some(markers) = crate::bookmarks::load(&source, source.lengths.iter().sum()) else {
        return Ok(None);
    };
    let Some(fields) = Fields::load(&source) else {
        return Ok(None);
    };
    let headers = Context { formats: &formats, notes: &notes, markers: &markers, fields: &fields, closes: None, outlines: None };
    if !textbox_stories(&source, &pieces, &mut doc, &headers, &mut budget)?
        || !header_stories(&source, &pieces, &mut doc, &mut sections, legacy_headers, &headers, &mut budget)?
    {
        return Ok(None);
    }
    doc.last_section = sections.last;
    for (index, directory, kind, tag) in [(1, 2, PartKind::Footnote, NoteKind::Footnote), (4, 46, PartKind::Endnote, NoteKind::Endnote)] {
        let refs = source.record(directory)?;
        let offsets = source.record(directory + 1)?;
        let units = source.lengths[index];
        if units == 0 && refs.is_empty() && offsets.is_empty() {
            continue;
        }
        let Some(bytes) = refs.len().checked_sub(4).filter(|count| count.is_multiple_of(6)) else {
            return Ok(None);
        };
        let count = bytes / 6;
        if count + notes.len() > MAX_NOTES {
            return Err(Error::Limit("Too many Word notes".into()));
        }
        if offsets.len() < 4 * (count + 1) || count == 0 || long(offsets, 0)? != 0 {
            return Ok(None);
        }
        let base = source.lengths[..index].iter().sum::<usize>();
        // A trailing guard story may follow the referenced stories. Retain
        // its part for stable note IDs but never create an anchor to it.
        let ranges = (offsets.len() / 4).saturating_sub(1).min(count + 1);
        for i in 0..ranges {
            let start = long(offsets, i * 4)?;
            let limit = long(offsets, i * 4 + 4)?;
            let end = if i == count { limit.min(units) } else { limit };
            if i == count && start == end {
                continue;
            }
            if start >= end || end > units {
                return Ok(None);
            }
            let ctx = Context { formats: &formats, notes: &Notes::new(), markers: &markers, fields: &fields, closes: None, outlines: None };
            let Some(blocks) = Story::build(&pieces, base + start..base + end, &ctx, &mut budget, &mut doc)? else {
                return Ok(None);
            };
            let id = doc.try_add_part(kind, blocks).map_err(|err| Error::Malformed(err.to_string()))?;
            if i < count && notes.insert(long(refs, i * 4)?, (tag, id)).is_some() {
                return Ok(None);
            }
        }
    }
    let ctx = Context {
        formats: &formats,
        notes: &notes,
        markers: &markers,
        fields: &fields,
        closes: Some(&sections.closes),
        outlines: Some(&sections.outlines),
    };
    let Some(body) = Story::build(&pieces, 0..source.lengths[0], &ctx, &mut budget, &mut doc)? else {
        return Ok(None);
    };
    doc.body = body;
    if budget.pictures.has_remaining_drawings() {
        return Ok(None);
    }
    if formats.approximate_shading.get() {
        log::warn!("Percentage paragraph shading was converted to a solid colour on Word import");
    }
    budget.pictures.finish(&mut doc);
    if formats.attach_legacy_lists(&mut doc).is_none() {
        return Ok(None);
    }
    Ok(Some(doc))
}

fn textbox_stories<'a>(source: &Source, pieces: &Pieces<'a>, doc: &mut Document, context: &Context<'a>, budget: &mut Budget<'_>) -> Result<bool> {
    let Some(spans) = crate::textboxes::Textboxes::load(source) else {
        return Ok(false);
    };
    let references = budget.pictures.textboxes(&spans);
    if references.is_empty() {
        let start = source.lengths[..5].iter().sum::<usize>();
        let len = source.lengths[5] + source.lengths[6];
        if len > 8 {
            return Ok(false);
        }
        // Some files leave a short guard with no enclosing textbox object.
        let mut empty = true;
        if len != 0 {
            pieces.visit(start..start + len, |_, _, unit, _| {
                empty = unit == 0x0d;
                Ok(empty)
            })?;
        }
        return Ok(empty && spans.complete());
    }
    let Some(chains) = spans.chains(&references) else {
        return Ok(false);
    };
    for chain in chains {
        // The full source range lives in the first box. Skaf's layout
        // divides that story between the linked shapes when it repaginates.
        let Some(blocks) = Story::build(pieces, chain.units, context, budget, doc)? else {
            return Ok(false);
        };
        match budget.pictures.attach_object_box(&chain.positions, &blocks) {
            Some(true) => continue,
            Some(false) => (),
            None => return Ok(false),
        }
        let mut blocks = Some(blocks);
        let mut previous = None;
        for position in chain.positions {
            let id = doc.try_add_part(PartKind::TextBox, blocks.take().unwrap_or_default()).map_err(|err| Error::Malformed(err.to_string()))?;
            let Some(body) = budget.pictures.attach_story(position, id) else {
                return Ok(false);
            };
            let Some(part) = doc.parts.get_mut(&id) else {
                return Ok(false);
            };
            part.body = body;
            if let Some(previous) = previous {
                let Some(part) = doc.parts.get_mut(&previous) else {
                    return Ok(false);
                };
                part.body.next = Some(id);
            }
            previous = Some(id);
        }
    }
    Ok(true)
}

fn header_stories<'a>(
    source: &Source,
    pieces: &Pieces<'a>,
    doc: &mut Document,
    section: &mut Sections,
    legacy: Option<crate::legacy_sections::LegacyHeaders>,
    context: &Context<'a>,
    budget: &mut Budget<'_>,
) -> Result<bool> {
    if let Some(legacy) = legacy {
        doc.settings.even_odd_headers = legacy.even_odd;
        for (props, slots) in section.closes.values_mut().chain(std::iter::once(&mut section.last)).zip(legacy.slots) {
            for (slot, span) in slots.into_iter().enumerate() {
                if let Some(span) = span
                    && !attach_header(pieces, doc, props, slot, span, context, budget)?
                {
                    return Ok(false);
                }
            }
        }
        return Ok(true);
    }
    let offsets = source.record(11)?;
    let units = source.lengths[2];
    if offsets.is_empty() {
        return Ok(units == 0);
    }
    if !offsets.len().is_multiple_of(4) || offsets.len() > 4 * (7 + 6 * 1024) {
        return Ok(false);
    }
    let ranges = offsets.as_chunks::<4>().0.iter().copied().map(u32::from_le_bytes).map(|v| v as usize).collect::<Vec<_>>();
    if ranges.windows(2).any(|window| window[0] > window[1]) {
        // Some writers retain unset header slots in an otherwise empty
        // header story. Verify the single guard unit before skipping them.
        if units == 1 && source.record(17)?.is_empty() && ranges.iter().all(|&cp| cp <= 4 || cp == u32::MAX as usize) {
            let base = source.lengths[0] + source.lengths[1];
            let mut guard = None;
            pieces.visit(base..base + 1, |_, _, unit, _| {
                guard = Some(unit);
                Ok(true)
            })?;
            return Ok(guard == Some(0x0d));
        }
        return Ok(false);
    }
    let base = source.lengths[0] + source.lengths[1];
    for (index, props) in section.closes.values_mut().chain(std::iter::once(&mut section.last)).enumerate() {
        for slot in 0..6 {
            let Some(range) = ranges.get(6 + index * 6 + slot..8 + index * 6 + slot) else {
                break;
            };
            let (start, end) = (range[0].min(units), range[1].min(units));
            if start == end {
                continue;
            }
            if !attach_header(pieces, doc, props, slot, base + start..base + end, context, budget)? {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

fn attach_header<'a>(
    pieces: &Pieces<'a>,
    doc: &mut Document,
    props: &mut SectionProps,
    slot: usize,
    span: Range<usize>,
    context: &Context<'a>,
    budget: &mut Budget<'_>,
) -> Result<bool> {
    let Some(mut blocks) = Story::build(pieces, span, context, budget, doc)? else {
        return Ok(false);
    };
    if let [.., previous, last] = blocks.as_slice()
        && previous.as_para().is_some()
        && last.as_para().is_some_and(|p| p.text.is_empty() && p.objects.is_empty())
    {
        blocks.pop();
    } else if let [.., previous, last] = blocks.as_mut_slice()
        && previous.as_para().is_some()
        && last.as_para().is_some_and(|para| {
            para.objects.iter().all(|obj| matches!(obj, InlineObject::BookmarkStart { .. } | InlineObject::BookmarkEnd { .. }))
                && para.text.chars().all(|ch| ch == document::para::OBJ)
        })
    {
        let Some(last) = last.as_para() else {
            return Ok(false);
        };
        let document::Block::Text(previous) = Arc::make_mut(previous) else {
            return Ok(false);
        };
        for obj in &last.objects {
            previous.push_object(obj.clone(), &CharProps::default());
        }
        blocks.pop();
    }
    let kind = if matches!(slot, 0 | 1 | 4) { PartKind::Header } else { PartKind::Footer };
    let id = doc.try_add_part(kind, blocks).map_err(|err| Error::Malformed(err.to_string()))?;
    match slot {
        0 => props.headers.even = Some(id),
        1 => props.headers.default = Some(id),
        2 => props.footers.even = Some(id),
        3 => props.footers.default = Some(id),
        4 => props.headers.first = Some(id),
        5 => props.footers.first = Some(id),
        _ => {}
    }
    Ok(true)
}
