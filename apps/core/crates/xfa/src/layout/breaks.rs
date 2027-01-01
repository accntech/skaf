//! A subform instance's `breakBefore` and `breakAfter` (XFA 3.3, "Break Conditions", pp. 269-270;
//! "Break to Empty pageArea or contentArea", pp. 361-362; "Break on Exit", p. 365).

use super::pages::{Dest, TargetKeys};
use super::{Layouter, Subform, XfaError};
use crate::model::BreakMode;

impl Layouter<'_> {
    /// Move on as the `breakBefore` of an instance of `sf` says, before it is laid out. The root
    /// subform (`root`) always starts a new page and content area, so its `startNew` has no
    /// effect (p. 362).
    pub(super) fn break_before(&mut self, sf: &Subform, root: bool) -> Result<(), XfaError> {
        self.conditional_break(sf.break_before_page, sf.break_before_target.as_deref(), sf.break_before_mode, root, false)
    }

    /// Move on as the `breakAfter` of an instance of `sf` says, once it is laid out.
    pub(super) fn break_after(&mut self, sf: &Subform) -> Result<(), XfaError> {
        self.conditional_break(sf.break_after_page, sf.break_after_target.as_deref(), sf.break_after_mode, false, true)
    }

    fn conditional_break(&mut self, enabled: bool, target: Option<&str>, mut mode: BreakMode, root: bool, after: bool) -> Result<(), XfaError> {
        if enabled {
            mode.start_new &= !root;
            self.apply_break(target, mode, after)
        } else {
            Ok(())
        }
    }

    /// One break. A page or content area the flow has placed nothing in yet is the new one
    /// already, so the flow stays there, unless `startNew` asks for a fresh one, on the first page
    /// too (p. 362). A target the flow is already in is kept unless `startNew` is set. `after`: a
    /// `breakAfter`, which leaves what was just laid out behind whether or not it placed anything.
    fn apply_break(&mut self, target: Option<&str>, mode: BreakMode, after: bool) -> Result<(), XfaError> {
        if mode.content_area {
            return self.break_to_content(target, mode.start_new, after);
        }
        let mut destination = None;
        if let Some(label) = target {
            destination = self.find_page_area(label);
            let current = self.on_page_area(label);
            match destination {
                Some(index) => self.select_break_area(index),
                None if !current => self.warn_once(format!("a break names {label}, which names no page area left to use; it moves to the next page")),
                _ => {}
            }
            if current && !mode.start_new {
                return Ok(());
            }
        }
        match (after || mode.start_new || self.page_has_flow(), destination) {
            (true, area) => self.break_frames_to(0.0, true, area),
            (false, Some(area)) if self.cur.as_ref().is_some_and(|p| p.area != area) => self.switch_empty_page(area, 0),
            _ => Ok(()),
        }
    }

    /// A `targetType="contentArea"` break: to the content area `target` names, or the next one.
    /// A named target counts as an explicit page-area choice for later pages. When reaching it
    /// needs a new page and its page area has none left, another page area with a content area
    /// of that name takes it, or else the flow moves to the next page, as for a page-area target.
    fn break_to_content(&mut self, target: Option<&str>, start_new: bool, after: bool) -> Result<(), XfaError> {
        let requested = target.and_then(TargetKeys::of).and_then(|keys| self.find_content_area(keys).map(|found| (keys, found)));
        let Some((keys, original)) = requested else {
            if let Some(label) = target {
                self.warn_once(format!("a break names {label}, which is no content area; it moves to the next one"));
            }
            return if after || start_new || self.cur.as_ref().is_some_and(|cursor| cursor.occupied()) {
                self.break_frames(0.0, false)
            } else {
                Ok(())
            };
        };
        let current = self.cur.as_ref().map(|c| (c.area, c.content));
        if !start_new && current == Some(original) {
            self.select_break_area(original.0);
            return Ok(());
        }
        let dest = if self.area_left(original.0) || current.is_some_and(|(page, slot)| page == original.0 && slot < original.1) {
            Some(original)
        } else {
            self.content_area_left(keys)
        };
        let Some((page, slot)) = dest else {
            self.warn_once(format!("a break names {}, whose page area has no page left; it moves to the next page", target.unwrap_or_default()));
            return self.break_frames(0.0, true);
        };
        self.select_break_area(page);
        let replace = !after && !start_new && !self.page_has_flow() && current.is_some_and(|(id, _)| id != page);
        if replace { self.switch_empty_page(page, slot) } else { self.break_frames_into(0.0, Dest::Content(page, slot)) }
    }

    /// The page area and content area `keys` names: on the current page if it has one, else on
    /// the first page area that may start another page.
    fn find_content_area(&self, keys: TargetKeys<'_>) -> Option<(usize, usize)> {
        let mut current = self.cur.iter().map(|c| c.area);
        current.find_map(|id| self.content_in(id, keys)).or_else(|| self.content_area_left(keys))
    }

    /// The first page area that may start another page and has a content area `keys` names.
    fn content_area_left(&self, keys: TargetKeys<'_>) -> Option<(usize, usize)> {
        (0..self.areas.len()).filter(|&i| self.area_left(i)).find_map(|idx| self.content_in(idx, keys))
    }

    /// The content area of page area `idx` that `keys` names.
    fn content_in(&self, idx: usize, keys: TargetKeys<'_>) -> Option<(usize, usize)> {
        self.areas.get(idx)?.content_names.iter().position(|(name, id)| keys.names(name.as_deref(), id.as_deref())).map(|i| (idx, i))
    }

    /// Whether the current page is of the page area `target` names.
    fn on_page_area(&self, target: &str) -> bool {
        self.cur
            .as_ref()
            .and_then(|c| self.areas.get(c.area))
            .zip(TargetKeys::of(target))
            .is_some_and(|(area, keys)| keys.names(area.name.as_deref(), area.id.as_deref()))
    }
}
