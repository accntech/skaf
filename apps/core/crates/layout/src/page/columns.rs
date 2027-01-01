//! Tracks through the current section and rules between neighboring columns.

use std::sync::Arc;

use document::{SectionProps, StoryRef, props::Border};

use super::{EPSILON, FrameColumn, PageBuilder, Placed, item_bottom};

#[derive(Clone, Default)]
pub(crate) struct ColumnFlow<'a> {
    position: Position<'a>,
}

#[derive(Clone, Default)]
enum Position<'a> {
    #[default]
    BeforeFirstPage,
    Section(SectionColumns<'a>),
}

#[derive(Clone)]
struct SectionColumns<'a> {
    source: &'a SectionProps,
    // Balance checkpoints share geometry. Only the active index changes during a trial.
    tracks: Arc<[(f32, f32)]>,
    active: usize,
    rules: Option<Rules>,
}

enum Advance {
    NextColumn,
    NextPage,
}

#[derive(Clone, Copy)]
struct Rules {
    sheet_count: usize,
    block: usize,
    top: f32,
    origin: f32,
}

impl<'a> ColumnFlow<'a> {
    pub(super) fn start(&mut self, section: &'a SectionProps, sheets: usize, block: usize, top: f32, web: bool) {
        match &mut self.position {
            Position::Section(columns) if std::ptr::eq(columns.source, section) => columns.active = 0,
            Position::BeforeFirstPage | Position::Section(_) => {
                self.position = Position::Section(SectionColumns { source: section, tracks: section.column_boxes().into(), active: 0, rules: None });
            }
        }
        self.set_rules(section, sheets, block, top, web);
    }

    fn set_rules(&mut self, section: &SectionProps, sheets: usize, block: usize, top: f32, web: bool) {
        if let Position::Section(columns) = &mut self.position {
            columns.rules = (section.columns.separator && columns.tracks.len() > 1 && !web && sheets != 0).then_some(Rules {
                sheet_count: sheets,
                block,
                top,
                origin: section.margin_left + section.gutter,
            });
        }
    }

    fn take_rules(&mut self) -> Option<Rules> {
        match &mut self.position {
            Position::BeforeFirstPage => None,
            Position::Section(columns) => columns.rules.take(),
        }
    }

    pub(super) fn next(&self) -> Option<usize> {
        let next = self.active() + 1;
        (next < self.tracks().len()).then_some(next)
    }

    fn advance(&mut self) -> Advance {
        match &mut self.position {
            Position::Section(columns) if columns.active + 1 < columns.tracks.len() => {
                columns.active += 1;
                Advance::NextColumn
            }
            Position::BeforeFirstPage | Position::Section(_) => Advance::NextPage,
        }
    }

    fn active(&self) -> usize {
        match &self.position {
            Position::BeforeFirstPage => 0,
            Position::Section(columns) => columns.active,
        }
    }

    fn tracks(&self) -> &[(f32, f32)] {
        match &self.position {
            Position::BeforeFirstPage => &[],
            Position::Section(columns) => &columns.tracks,
        }
    }

    fn track(&self, section: &SectionProps) -> (f32, f32) {
        self.tracks().get(self.active()).copied().unwrap_or_else(|| (0.0, section.text_width()))
    }
}

impl PageBuilder<'_> {
    pub(crate) fn continue_section(&mut self, block: usize, after_endnotes: bool) {
        self.close_column_lines();
        if let Some(sheet) = self.pages.last_mut() {
            sheet.sect_frames.push((self.sect_idx, Arc::new(self.sect.clone())));
        }
        let last_after = self.prev.as_ref().map_or(0., |props| props.2.max(0.));
        self.prev_at_top = !after_endnotes && self.y - last_after + EPSILON >= self.max_y;
        let top = self.text_bottom();
        (self.y, self.top, self.max_y) = (top, top, top);
        self.columns.start(self.sect, self.pages.len(), block, top, self.web);
    }

    pub(crate) fn restart_column_rules(&mut self, first_block: usize) {
        self.columns.set_rules(self.sect, self.pages.len(), first_block, self.top, self.web);
    }

    pub(super) fn close_column_lines(&mut self) {
        let Some(rules) = self.columns.take_rules() else { return };
        if rules.sheet_count != self.pages.len() {
            return;
        }
        let limit = self.text_bottom();
        let Some(sheet) = self.pages.last_mut() else { return };
        let mut band = None::<[f32; 2]>;
        for item in &sheet.items {
            let (path, top, bottom) = match item {
                Placed::Lines { story: StoryRef::Body, path, para, l0, l1, y, .. } if path.depth() == 0 => {
                    let Some(bottom) = item_bottom(*y, para, *l0, *l1) else { continue };
                    (path, *y, bottom)
                }
                Placed::Cell { story: StoryRef::Body, table, rect, .. } => (table, rect.y, rect.bottom()),
                _ => continue,
            };
            if path.0.first().is_some_and(|&index| index as usize >= rules.block) && top.is_finite() && bottom.is_finite() {
                let extent = band.get_or_insert([top, bottom]);
                *extent = [extent[0].min(top), extent[1].max(bottom)];
            }
        }
        let Some([top, bottom]) = band else { return };
        let (y0, y1) = (top.max(rules.top), bottom.min(limit));
        if y1 <= y0 + 0.5 {
            return;
        }
        sheet.items.extend(self.columns.tracks().windows(2).map(|pair| {
            let [(a, wa), (b, wb)] = [pair[0], pair[1]];
            let (end, beginning) = if a <= b { (a + wa, b) } else { (b + wb, a) };
            let x = rules.origin + (end + beginning) * 0.5;
            Placed::Rule { x0: x, x1: x, y0, y1, border: Border::single(0.5) }
        }));
    }

    pub(crate) fn column_index(&self) -> usize {
        self.columns.active()
    }

    pub(crate) fn column_count(&self) -> usize {
        self.columns.tracks().len()
    }

    pub(crate) fn last_column(&self) -> bool {
        self.columns.next().is_none()
    }

    pub(crate) fn col_x(&self) -> f32 {
        if let Some(FrameColumn::Positioned { origins, .. }) = self.frame_column {
            origins[usize::from(self.number.is_multiple_of(2))]
        } else {
            self.column_x()
        }
    }

    pub(crate) fn column_x(&self) -> f32 {
        self.sect.margin_left + self.sect.gutter + self.columns.track(self.sect).0
    }

    pub(crate) fn col_w(&self) -> f32 {
        match self.frame_column {
            Some(FrameColumn::FixedWidth(w) | FrameColumn::Positioned { width: Some(w), .. }) => w,
            _ => self.columns.track(self.sect).1,
        }
    }

    pub(crate) fn at_top(&self) -> bool {
        self.top + EPSILON >= self.y
    }

    pub(crate) fn at_page_top(&self) -> bool {
        self.at_top() && self.page_top + EPSILON >= self.top
    }

    pub(crate) fn fresh(&self, (left_reach, right_reach): (f32, f32)) -> bool {
        if !self.at_page_top() {
            return false;
        }
        let x = self.col_x();
        let left = x - left_reach;
        let right = x + self.col_w() + right_reach;
        !self.framed.iter().any(|frame| frame.x < right && frame.right() > left && frame.y < self.bottom && frame.bottom() > self.y)
    }

    pub(crate) fn advance(&mut self, block: usize, body_top: f32) {
        match self.columns.advance() {
            Advance::NextPage => self.new_page(block, body_top),
            Advance::NextColumn => {
                self.max_y = self.text_bottom();
                self.y = self.top;
            }
        }
    }
}
