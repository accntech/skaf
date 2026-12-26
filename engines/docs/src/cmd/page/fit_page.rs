//! Try reversible print-layout changes, committing only the first that removes a page.
mod budget;
mod profile;

use crate::{CmdError, CmdResult, Session, cmd::sel_result, p};
use budget::{Budget, EPS};
use profile::{Mode, Profile};
use serde_json::Value;
use skaf_docs_layout::{DECOR_STORY, LayoutCache, LayoutOptions, Page, Placed, ViewMode, layout};
use skaf_docs_model::{Document, PartKind, StoryRef, shrink::fit_document_typography};

pub const MAX_FINE_STEPS: usize = 20;
pub const MIN_COMFORTABLE_BODY_FONT_SIZE: f32 = 8.5;
const READABILITY: &str = "The document cannot be reduced further within the readability limits.";

fn print_settings(session: &Session) -> LayoutOptions {
    let (name, path) = session.resolved_filenames();
    let display = &session.view;
    let prefs = &session.prefs;
    let mut print = LayoutOptions {
        view: ViewMode::Print,
        filename: Some(name.into()),
        filepath: Some(path.into()),
        numeral: display.numeral.resolve(crate::locale::system_locale()),
        show_hidden: prefs.marks.hidden() || display.marks,
        field_codes: display.field_codes,
        hide_marked: prefs.markup.hidden_deletions(),
        hide_deleted: !display.show_markup,
        deletions_in_balloons: session.revisions_in_balloons(),
        proofing: false,
        ..Default::default()
    };
    print.proof.grammar = false;
    print.proof.spelling = Default::default();
    print
}

fn height(mut intervals: Vec<(f32, f32)>) -> f32 {
    intervals.retain(|(a, b)| a.is_finite() && b.is_finite() && a < b);
    intervals.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    let mut active = None;
    let mut covered = 0.;
    for (top, bottom) in intervals {
        if let Some((start, end)) = active {
            if top <= end + 0.01 {
                active = Some((start, bottom.max(end)));
                continue;
            }
            covered += end - start;
        }
        active = Some((top, bottom));
    }
    covered + active.map_or(0., |(start, end)| end - start)
}

fn spill(doc: &Document, page: &Page) -> (usize, f32) {
    let mut notes = Vec::new();
    let mut content = Vec::new();
    let mut count = 0usize;
    for entry in &page.items {
        let (source, lines) = match entry {
            Placed::Lines { story, path, .. } if *story == DECOR_STORY => {
                if !path.0.is_empty() {
                    notes.push(entry.vertical_span());
                }
                continue;
            }
            Placed::Lines { story, l0, l1, .. } => (Some(story), l1.saturating_sub(*l0)),
            Placed::Shape { object, .. } => (object.as_ref().map(|pos| &pos.story), 0),
            Placed::Image { story, .. } | Placed::Graphic { story, .. } | Placed::Object { story, .. } | Placed::Cell { story, .. } => {
                (Some(story), 0)
            }
            Placed::Rule { .. } | Placed::PageRule { .. } | Placed::PageArt { .. } | Placed::Fill { .. } | Placed::Clip { .. } => continue,
        };
        if let Some(StoryRef(Some(key))) = source
            && doc.parts.get(key).is_some_and(|part| part.kind == PartKind::Footnote)
        {
            notes.push(entry.vertical_span());
        } else {
            count = count.saturating_add(lines);
            content.push(entry.vertical_span());
        }
    }
    let available = page.body.h - height(notes);
    let used = height(content);
    let fraction = if available > 0. {
        used / available
    } else if used > 0. {
        1.
    } else {
        0.
    };
    (count, fraction)
}

fn schedule(limit: f32, step: Option<f32>, compress: bool) -> Vec<(f32, f32)> {
    let mut options = Vec::new();
    let mut offer = |points, percent: u8| {
        let factor = if compress { f32::from(percent) / 100. } else { 1. };
        let candidate = (points, factor);
        if points <= limit && (points > 0. || factor < 1.) && options.last() != Some(&candidate) {
            options.push(candidate);
        }
    };
    let mut last = 0.0;
    if let Some(step) = step {
        offer(0., 94);
        let n = ((limit / step) as usize).min(MAX_FINE_STEPS);
        for i in 1..=n {
            let delta = i as f32 * step;
            if delta <= limit && delta - last >= EPS {
                offer(delta, 95);
                offer(delta, 94);
                last = delta;
            }
        }
    } else {
        for percent in [94, 92, 90, 88] {
            offer(0., percent);
        }
        for half in [1, 2] {
            for pct in [96, 90] {
                offer(half as f32 / 2., pct);
            }
        }
        offer(1., 85);
        offer(2., 88);
        last = 2.;
    }
    for half in (last * 2.) as usize + 1..=(limit * 2.) as usize {
        let points = half as f32 / 2.;
        offer(points, 95);
        offer(points, 94);
    }
    options
}

fn initial_spill(doc: &Document, settings: &LayoutOptions) -> Result<(usize, usize, f32), CmdError> {
    let initial = layout(doc, &mut LayoutCache::new(), settings);
    let pages = initial.pages.len();
    if pages < 2 {
        return Err(CmdError::Failed("This document already fits on one page as formatted.".into()));
    }
    let (lines, fraction) = spill(doc, &initial.pages[pages - 1]);
    Ok((pages, lines, fraction))
}

pub fn fit_one_page(session: &mut Session, args: &Value) -> CmdResult {
    let step = p::f32(args, "stepPt");
    if step.is_some_and(|n| !n.is_finite() || n <= 0.) {
        return Err(CmdError::Params("Give `stepPt` as a number of points greater than zero.".into()));
    }
    if session.prefs.markup.track_formatting && session.doc.settings.track_changes {
        return Err(CmdError::Disabled("Fit One Page is unavailable while the document tracks formatting changes.".into()));
    }
    let print = print_settings(session);
    let doc = &session.doc;
    let (pages, lines, fill) = initial_spill(doc, &print)?;
    let before = Profile::read(doc, &print, Mode::Baseline);
    let budget = Budget::remaining(&before.state, doc.fit_state.as_ref());
    if budget.font >= 1. - EPS && budget.spacing <= 0.94 + EPS {
        return Err(CmdError::Failed(READABILITY.into()));
    }
    if before.forced_break {
        return Err(CmdError::Failed("Remove explicit page or section breaks before fitting to one page.".into()));
    }
    if fill > 0.30 || lines > 12 {
        return Err(CmdError::Failed("The amount of content on the last page exceeds limits for aesthetic page reduction.".into()));
    }
    let limit = p::f32(args, "maxDeltaPt").unwrap_or(2.).clamp(0., 10.);
    let compress = p::bool(args, "adjustSpacing").unwrap_or(true);
    let mut tried = None;
    for (delta, spacing) in schedule(limit, step, compress).into_iter().filter_map(|(d, a)| budget.limit(d, a)) {
        if tried == Some((delta, spacing)) || delta > 0. && before.min_size < MIN_COMFORTABLE_BODY_FONT_SIZE {
            continue;
        }
        tried = Some((delta, spacing));
        let mut trial = doc.clone();
        fit_document_typography(&mut trial, delta, spacing);
        if delta > 0. && Profile::read(&trial, &print, Mode::SizeOnly).min_size < MIN_COMFORTABLE_BODY_FONT_SIZE {
            continue;
        }
        let count = layout(&trial, &mut LayoutCache::new(), &print).pages.len();
        if count >= pages {
            continue;
        }
        let after = Profile::read(&trial, &print, Mode::Adjusted);
        trial.fit_state = Some(budget.record(before.state, trial.fit_state.take(), after.state, delta, spacing));
        session.doc = trial;
        session.clamp_selection();
        let unit = if count == 1 { "page" } else { "pages" };
        let font = if delta > 0. { format!("font: -{delta:.1} pt, ") } else { String::new() };
        session.status = format!("Document fitted to {count} {unit} ({font}spacing: {:.0}%).", spacing * 100.);
        return sel_result(session);
    }
    let message = if before.min_size <= MIN_COMFORTABLE_BODY_FONT_SIZE {
        READABILITY
    } else {
        "There is no permitted typography adjustment that brings the document to one page."
    };
    Err(CmdError::Failed(message.into()))
}

#[cfg(test)]
mod tests;
