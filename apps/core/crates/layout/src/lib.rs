//! Paginate Skaf Docs content, produce drawing commands and map page
//! coordinates back to source positions. All page measurements use points.
#![deny(clippy::panic, clippy::unreachable, clippy::unimplemented, clippy::todo, clippy::expect_used, clippy::unwrap_used)]
#![allow(clippy::type_complexity, reason = "The public geometry API exposes position tuples and borrowed layout records")]

use document::{
    Block, Blocks, Document, Paragraph, Path, StoryRef,
    numbering::{Counters, Level},
    para::{Anchor, Float, FloatAlign, InlineObject, Wrap, WrapText},
    props::{Border, CharProps, HeightRule, Rgb, TableFloat, TextDirection},
    section::{SectionProps, SectionStart},
};
use std::{
    collections::HashMap,
    hash::{Hash, Hasher},
    sync::Arc,
};
use units::{Point, Rect, Spin};

// Page layout and shared state.
mod cache;
mod ctx;
pub mod fields;
mod flow;
mod headers;
mod notes;
pub mod outline;
mod page;
pub mod page_art;
pub mod page_border;
mod pass;
mod placed;
mod settings;
pub mod styleref;
mod work;

// Text, objects and wrapping.
mod boxes;
mod contour;
mod floats;
pub mod kinsoku;
pub mod math;
pub mod para;
mod table;
mod table_flow;
mod textbox;
mod vertical;
pub mod wordart;

// Output, diagnostics and editor navigation.
pub mod balloons;
mod comment_ranges;
pub mod display;
pub mod hit;
mod metafile;
mod missing;
mod strict;
mod substituted;

pub use self::{
    cache::LayoutCache,
    comment_ranges::CommentRanges,
    fields::FieldCtx,
    floats::{is_floating, shape_figure_alt},
    hit::VisualStep,
    notes::DECOR_STORY,
    para::{LineEnd, ParaLayout},
    pass::{now_ms, refresh_body_paragraph, share_base_on},
    placed::{HfSlot, Placed, turn_point, turn_rect, unturn_point},
    settings::{HideDeleted, LayoutOptions, NumeralMode, ProofOptions, TypingWord, ViewMode},
    table::{CellBorders, autofit_widths, cell_borders, cell_margins, cell_spacing, measure_table_columns},
};
pub use self::{
    metafile::{MAX_METAFILE_DASHES, crop_sides, crop_window, metafile_average_color, metafile_dashes, metafile_miter_limit},
    missing::{
        MAX_MISSING_GLYPHS, MetafileTextLayout, MetafileTextRun, MetafileTextSpan, MissingGlyphs, layout_metafile_text, metafile_text_run,
        missing_watermark_glyphs, watermark_run,
    },
    strict::{MAX_PDF_PICTURE_SIDE, MAX_PNG_PICTURE_SIDE, StrictOutput, media_check, undecodable_pictures},
    substituted::MAX_SUBSTITUTED,
};

use self::{
    boxes::{BoxInput, BoxLayout, Edges, fit_box, layout_box, push_para},
    cache::{MAX_PAGE_REF_PASSES, MAX_TOTAL_PASSES, Totals},
    ctx::{Ctx, Pass, Retry},
    floats::{EarlyFloats, MAX_REWRAP_PASSES, merge_early},
    notes::{MAX_NOTE_PASSES, footnote_pages},
    page::item_bottom,
    pass::layout_pass,
};
pub(crate) use notes::NOTE_SEP_W;

/// One physical page. The displayed page number may restart at a section.
#[derive(Default, Debug, Clone)]
pub struct Page {
    pub number: u32,
    pub section: usize,
    pub first_block: usize,
    pub w: f32,
    pub h: f32,
    pub body: Rect,
    /// Horizontal space reserved for the review margin.
    pub markup: f32,
    pub header_story: Option<u32>,
    pub footer_story: Option<u32>,
    /// Determines the story to create when editing an empty header.
    pub hf_slot: HfSlot,
    pub header: Vec<Placed>,
    pub footer: Vec<Placed>,
    pub items: Vec<Placed>,
    /// Maps painted items to reading positions. Unlisted indices map to themselves.
    pub reading: Vec<usize>,
    pub float_tables: Vec<Path>,
    pub sect_frames: Vec<(usize, Arc<SectionProps>)>,
    /// Document-wide comment ranges shared by all pages in the layout.
    pub comment_ranges: Option<Arc<CommentRanges>>,
}

#[derive(Default, Debug, Clone)]
pub struct DocLayout {
    pub pages: Vec<Page>,
    /// A single paragraph may occupy several page and item pairs.
    pub index: HashMap<(StoryRef, Path), Vec<(usize, usize)>>,
    pub text_boxes: usize,
    pub ms: f64,
}

/// Budgets are independent. A reference can change the number of pages or
/// the page on which a note starts, so those two calculations can restart.
struct Attempts {
    totals: usize,
    wrap: usize,
    notes: usize,
    bookmarks: usize,
    chains: usize,
}
impl Attempts {
    fn retry(&mut self, reason: Retry, totals: &mut Totals, wrapping: &mut EarlyFloats) {
        match reason {
            Retry::PageCounts(next) => {
                self.totals = self.totals.saturating_sub(1);
                *totals = next;
            }
            Retry::FloatPositions(mut update) => {
                if let Some(left) = self.wrap.checked_sub(1) {
                    self.wrap = left;
                } else {
                    // Retain anchor decisions only when contours fail to settle.
                    wrapping.areas.clear();
                    update.areas.clear();
                }
                merge_early(wrapping, update);
            }
        }
    }

    fn restart_numbers(&mut self) {
        self.totals = MAX_TOTAL_PASSES;
        self.notes = MAX_NOTE_PASSES.saturating_sub(1);
    }
}

pub fn layout(doc: &Document, cache: &mut LayoutCache, options: &LayoutOptions) -> DocLayout {
    #[cfg(test)]
    test_fonts();
    let started = now_ms();
    let sections = doc.sections();
    let restart_notes = options.view.uses_pages()
        && sections.iter().any(|(_, section)| matches!(doc.note_options(section, false).num_restart, document::section::NoteRestart::EachPage));
    let resolve_references = options.output_page_refs && headers::flow_refers_to_pages(doc);
    let mut remaining = Attempts {
        wrap: MAX_REWRAP_PASSES,
        bookmarks: if resolve_references { MAX_PAGE_REF_PASSES } else { 0 },
        chains: textbox::MAX_CHAIN_PASSES,
        totals: 0,
        notes: 0,
    };
    remaining.restart_numbers();
    let mut totals = Totals::first_guess(sections.len());
    let mut notes = HashMap::new();
    let mut anchors = None;
    let mut chains = Arc::<textbox::ChainPages>::default();
    let mut wrapping = EarlyFloats::new();
    loop {
        let step =
            layout_pass(doc, cache, options, (&notes, anchors.as_ref(), &chains), &totals, remaining.totals > 0, (&wrapping, remaining.wrap > 0));
        let mut candidate = match step {
            Pass::Break(layout) => layout,
            Pass::Continue(reason) => {
                remaining.retry(reason, &mut totals, &mut wrapping);
                continue;
            }
        };
        if restart_notes && remaining.notes > 0 {
            let positions = footnote_pages(doc, &candidate.pages);
            if notes != positions {
                notes = positions;
                remaining.notes -= 1;
                continue;
            }
        }
        if remaining.bookmarks > 0 {
            let mapped = headers::bookmark_pages(doc, &candidate.pages, &sections);
            if anchors.as_deref() != Some(&mapped) {
                anchors = Some(Arc::new(mapped));
                remaining.bookmarks -= 1;
                remaining.restart_numbers();
                continue;
            }
        }
        if remaining.chains > 0 {
            let locations = textbox::chain_pages(doc, &candidate.pages);
            if locations != *chains {
                chains = Arc::new(locations);
                remaining.chains -= 1;
                remaining.restart_numbers();
                continue;
            }
        }
        if !doc.comments.is_empty() {
            let ranges = Arc::new(CommentRanges::new(doc));
            for page in &mut candidate.pages {
                page.comment_ranges = Some(Arc::clone(&ranges));
            }
        }
        candidate.ms = now_ms() - started;
        return candidate;
    }
}

#[cfg(test)]
use self::{
    boxes::{BOX_INSET_X, BOX_INSET_Y},
    ctx::picture_outline,
    floats::{left_out_objects, wrap_area},
    headers::{MAX_HEADER_ITEMS, placed_cost},
    notes::{NOTE_SEP, note_info},
};
#[cfg(test)]
fn test_fonts() -> &'static font_store::FontDb {
    use font_store::FontDb;
    static FONTS: std::sync::LazyLock<&FontDb> = std::sync::LazyLock::new(|| {
        assert!(FontDb::init_test_fonts(), "layout tests require the bundled typefaces");
        FontDb::global()
    });
    *FONTS
}
#[cfg(test)]
thread_local! {
    static WRAP_RELAYS:std::cell::Cell<usize>=const {std::cell::Cell::new(0)};
}
#[cfg(test)]
mod tests;
