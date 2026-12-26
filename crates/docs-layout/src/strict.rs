//! Validate visible media against the selected exporter's decode limits.
use crate::{
    DocLayout, Placed,
    display::{DisplayOptions, Draw, ItemDisplay},
};
use skaf_docs_geom::picture::{self, DrawFailure};
use skaf_docs_model::{Document, MAX_MISSING_PICTURES, MissingPicture, MissingPictureReason as Reason, PartKind, StoryRef};
use std::{
    collections::{HashMap, HashSet},
    ops::RangeInclusive,
};

pub const MAX_PDF_PICTURE_SIDE: u32 = 30_000;
pub const MAX_PNG_PICTURE_SIDE: u32 = u16::MAX as u32;

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum StrictOutput {
    Pdf,
    Png,
}
impl StrictOutput {
    pub const fn max_picture_side(self) -> u32 {
        if matches!(self, Self::Png) { MAX_PNG_PICTURE_SIDE } else { MAX_PDF_PICTURE_SIDE }
    }
}

pub fn media_check(bytes: &[u8], output: StrictOutput) -> Result<(), DrawFailure> {
    use skaf_docs_metafile as vector;
    if vector::is_metafile(bytes)
        && let Ok(scene) = vector::parse(bytes)
        && scene.has_size()
    {
        return Ok(());
    }
    picture::check_for_drawing(bytes, output.max_picture_side())
}

// Keep only one decoded verdict per asset. The strings used by the report
// usually come straight from the model and only failures need owned labels.
struct Inspection<'a> {
    doc: &'a Document,
    target: StrictOutput,
    results: HashMap<String, Result<(), DrawFailure>>,
    failures: Vec<MissingPicture>,
    seen: HashSet<u64>,
}

impl Inspection<'_> {
    fn inspect(&mut self, key: &str, story: &str, background: bool) {
        let result = if let Some(cached) = self.results.get(key) {
            *cached
        } else {
            let check = self.doc.media.get(key).map_or(Err(DrawFailure::Undecodable), |bytes| media_check(bytes, self.target));
            self.results.insert(key.to_owned(), check);
            check
        };
        let reason = match result {
            Err(DrawFailure::Undecodable) => Reason::Undecodable,
            Err(DrawFailure::UnsupportedFormat) => Reason::UnsupportedFormat,
            // Page rasters require a bitmap even when a vector can be drawn inline.
            Ok(())
                if background && self.target == StrictOutput::Png && self.doc.media.get(key).and_then(|b| picture::background_size(b)).is_none() =>
            {
                Reason::UnsupportedFormat
            }
            Ok(()) => return,
        };
        let part = self.doc.missing_pictures.media_parts.get(key).map_or(key, String::as_str);
        use std::hash::BuildHasher;
        let digest = self.seen.hasher().hash_one((part, story, reason));
        if self.seen.insert(digest) && self.failures.len() < MAX_MISSING_PICTURES {
            self.failures.push(MissingPicture::new(part.to_owned(), story.to_owned(), reason));
        }
    }

    fn scan(&mut self, draws: &[Draw], story: &str) {
        // Suspend only the enclosing iterators. Flat lists allocate no stack,
        // and nested transforms cannot exhaust the program's call stack here.
        let mut parents = Vec::new();
        let mut current = draws.iter();
        loop {
            match current.next() {
                None => match parents.pop() {
                    None => break,
                    Some(previous) => current = previous,
                },
                Some(Draw::Image { media, .. }) => self.inspect(media, story, false),
                Some(
                    Draw::Figure { draws: children, .. }
                    | Draw::Turned { items: children, .. }
                    | Draw::Rotated { items: children, .. }
                    | Draw::Clip { items: children, .. },
                ) => {
                    parents.push(current);
                    current = children.iter();
                }
                _ => {}
            }
        }
    }
}

fn part_label(doc: &Document, id: u32) -> &str {
    if let Some(label) = doc.missing_pictures.part_names.get(&id) {
        return label;
    }
    match doc.parts.get(&id).map(|p| p.kind) {
        Some(PartKind::Header) => "header",
        Some(PartKind::Footer) => "footer",
        Some(PartKind::Comment) => "comment",
        Some(PartKind::Endnote) => "endnote",
        Some(PartKind::Footnote) => "footnote",
        _ => "text box",
    }
}
fn body_label<'a>(doc: &'a Document, item: &Placed) -> &'a str {
    match item {
        Placed::Image { story: StoryRef(Some(id)), .. }
        | Placed::Graphic { story: StoryRef(Some(id)), .. }
        | Placed::Lines { story: StoryRef(Some(id)), .. } => part_label(doc, *id),
        _ if doc.missing_pictures.main.is_empty() => "body",
        _ => &doc.missing_pictures.main,
    }
}

/// List unique failures in draw order, whether the list was capped, and
/// the total across the selected zero-based pages including their background.
pub fn undecodable_pictures(
    doc: &Document,
    layout: &DocLayout,
    pages: Option<RangeInclusive<usize>>,
    opts: &DisplayOptions,
    output: StrictOutput,
) -> (Vec<MissingPicture>, bool, u64) {
    let page_count = layout.pages.len();
    let (start, end) = pages.map_or((0, page_count), |range| (*range.start(), range.end().saturating_add(1).min(page_count)));
    if start >= end {
        return (vec![], false, 0);
    }
    let mut check = Inspection { doc, target: output, results: HashMap::new(), failures: vec![], seen: HashSet::new() };
    let name = |id: Option<u32>, fallback: &'static str| id.and_then(|id| doc.missing_pictures.part_names.get(&id)).map_or(fallback, |s| s.as_ref());
    for page in &layout.pages[start..end] {
        let display = ItemDisplay::new(doc, page);
        let heads = [(&page.header, name(page.header_story, "header")), (&page.footer, name(page.footer_story, "footer"))];
        for (items, story) in heads {
            for item in items {
                check.scan(&display.draws(item, opts), story)
            }
        }
        for item in &page.items {
            check.scan(&display.draws(item, opts), body_label(doc, item));
        }
    }
    if let Some(bg) = &doc.settings.page_picture {
        check.inspect(&bg.image.media, "background", true)
    }
    let count = check.seen.len();
    (check.failures, count > MAX_MISSING_PICTURES, count as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repeated_missing_assets_are_counted_once_per_story_even_after_the_cap() {
        let doc = Document::new();
        let mut check = Inspection { doc: &doc, target: StrictOutput::Pdf, results: HashMap::new(), failures: vec![], seen: HashSet::new() };
        for i in 0..MAX_MISSING_PICTURES + 2 {
            for _ in 0..2 {
                check.inspect("missing", &i.to_string(), false)
            }
        }
        assert_eq!(check.results.len(), 1);
        assert_eq!(check.seen.len(), MAX_MISSING_PICTURES + 2);
        assert_eq!(check.failures.len(), MAX_MISSING_PICTURES);
        assert_eq!(check.failures[0].story(), "0");
        assert_eq!(check.failures[1].reason, Reason::Undecodable);
    }
}
