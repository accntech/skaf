//! Batch paragraph cleanup with protection checks and revision tracking.

use std::ops::Range;

use document::{Paragraph, Path, Pos, RevisionKind, StoryRef, para::LINE_BREAK};
use serde_json::{Value, json};

use crate::{
    CmdError, CmdResult, Session,
    cmd::{controls, fmt_revisions::ParaPropTracker, has_next_para, new_revision, sel_result, split_para, track_delete},
    p,
};

const PARAGRAPH_LIMIT: usize = 10_000;
const SPACE_LIMIT: usize = 1_000;
const POINTS_PER_SPACE: f32 = 72.;

fn prepare(session: &mut Session, request: &Value) -> Result<(StoryRef, Vec<Path>), CmdError> {
    match p::str(request, "scope").unwrap_or("selection") {
        "selection" => {}
        "all" => {
            session.run("select.all", &json!({"whole": true}))?;
        }
        unknown => return Err(CmdError::Params(format!("unknown scope `{unknown}` (selection|all)"))),
    }
    let (start, end) = session.sel.ordered();
    let targets = session.doc.para_paths_in(&start, &end);
    if targets.is_empty() {
        return Err(CmdError::Failed("Select one or more paragraphs.".into()));
    }
    if targets.len() > PARAGRAPH_LIMIT {
        return Err(CmdError::Params(format!("select at most {PARAGRAPH_LIMIT} paragraphs to process them in one command")));
    }
    for path in &targets {
        let Some(len) = session.doc.para(start.story, path).map(Paragraph::len) else { continue };
        let a = Pos::new(start.story, path.clone(), 0);
        let b = Pos { off: len, ..a.clone() };
        controls::check_edit(session, &a, &b)?;
    }
    Ok((start.story, targets))
}

fn remove(session: &mut Session, start: &Pos, end: &Pos) -> Result<(), CmdError> {
    controls::check_delete(session, start, end)?;
    if session.doc.settings.track_changes {
        track_delete(session, start, end)?;
    } else {
        session.doc.delete_range(start, end)?;
    }
    Ok(())
}

fn delete_text(session: &mut Session, story: StoryRef, path: &Path, range: Range<usize>) -> Result<(), CmdError> {
    let len = session.doc.para(story, path).ok_or_else(|| CmdError::Failed("Choose a paragraph as the command target.".into()))?.len();
    let (start, end) = (range.start.min(len), range.end.min(len));
    if start < end {
        let a = Pos::new(story, path.clone(), start);
        let b = Pos { off: end, ..a.clone() };
        remove(session, &a, &b)?;
    }
    Ok(())
}

fn delete_many(session: &mut Session, story: StoryRef, path: &Path, ordered: impl IntoIterator<Item = Range<usize>>) -> Result<(), CmdError> {
    let mut groups = Vec::<Range<usize>>::new();
    for range in ordered {
        if let Some(last) = groups.last_mut()
            && last.end >= range.start
        {
            last.end = last.end.max(range.end);
        } else {
            groups.push(range);
        }
    }
    for group in groups.into_iter().rev() {
        delete_text(session, story, path, group)?;
    }
    Ok(())
}

fn live(para: &Paragraph) -> impl Iterator<Item = (usize, char)> {
    para.run_ranges().flat_map(|(range, props)| {
        let begin = range.start;
        let text = props.del.is_none().then(|| para.text.get(range)).flatten().unwrap_or_default();
        text.char_indices().map(move |(byte, ch)| (begin + byte, ch))
    })
}

fn manual_breaks(para: &Paragraph) -> impl Iterator<Item = usize> {
    live(para).filter_map(|(byte, ch)| (ch == LINE_BREAK).then_some(byte))
}

pub(super) fn convert_breaks(session: &mut Session, request: &Value) -> CmdResult {
    let (story, paths) = prepare(session, request)?;
    let staged = paths.iter().filter_map(|path| session.doc.para(story, path)).flat_map(manual_breaks);
    if staged.take(PARAGRAPH_LIMIT + 1).count() > PARAGRAPH_LIMIT {
        return Err(CmdError::Params(format!("convert at most {PARAGRAPH_LIMIT} line breaks at once")));
    }
    for path in paths.into_iter().rev() {
        let offsets = session.doc.para(story, &path).into_iter().flat_map(manual_breaks).collect::<Vec<_>>();
        for off in offsets.into_iter().rev() {
            let next = split_para(session, &Pos::new(story, path.clone(), off))?;
            delete_text(session, story, &next.path, 0..LINE_BREAK.len_utf8())?;
        }
    }
    sel_result(session)
}

fn add_blanks(session: &mut Session, request: &Value, trailing: bool) -> CmdResult {
    let (story, paths) = prepare(session, request)?;
    let count = if trailing { paths.len() } else { paths.len() - 1 };
    for path in paths.into_iter().take(count).rev() {
        let off = session.doc.para(story, &path).map_or(0, Paragraph::len);
        split_para(session, &Pos::new(story, path, off))?;
    }
    sel_result(session)
}

pub(super) fn blank_between(session: &mut Session, request: &Value) -> CmdResult {
    add_blanks(session, request, p::bool(request, "after").unwrap_or(false))
}

pub(super) fn separate_paragraphs(session: &mut Session, request: &Value) -> CmdResult {
    add_blanks(session, request, true)
}

pub(super) fn remove_blank(session: &mut Session, request: &Value) -> CmdResult {
    let (story, paths) = prepare(session, request)?;
    for path in paths.into_iter().rev() {
        let blank = session.doc.para(story, &path).is_some_and(|para| para.is_empty() && para.section.is_none());
        if blank && has_next_para(session, story, &path) {
            let next = path.with_last(path.last() + 1);
            let start = Pos::new(story, path, 0);
            let end = Pos::new(story, next, 0);
            if session.doc.settings.track_changes {
                remove(session, &start, &end)?;
            } else {
                controls::check_delete(session, &start, &end)?;
                session.doc.remove_block(story, &start.path)?;
            }
        }
    }
    sel_result(session)
}

pub(super) fn trim_leading(session: &mut Session, request: &Value) -> CmdResult {
    let (story, paths) = prepare(session, request)?;
    for path in paths {
        if let Some(para) = session.doc.para(story, &path) {
            let end = para.text.bytes().take_while(|byte| *byte == b' ').count();
            delete_text(session, story, &path, 0..end)?;
        }
    }
    sel_result(session)
}

enum SpaceScan {
    Leading,
    AfterText,
    InRun { last: usize },
}

fn redundant_spaces(para: &Paragraph) -> Vec<Range<usize>> {
    let mut deletion = Vec::new();
    let mut pending_ranges = Vec::<Range<usize>>::new();
    let mut scan = SpaceScan::Leading;
    let add = |queued: &mut Vec<Range<usize>>, offset: usize| {
        if let Some(last) = queued.last_mut().filter(|last| last.end == offset) {
            last.end += 1;
        } else {
            queued.push(offset..offset + 1);
        }
    };
    for (byte, character) in live(para) {
        scan = match (scan, character) {
            (SpaceScan::Leading, ' ') => SpaceScan::Leading,
            (SpaceScan::AfterText, ' ') => SpaceScan::InRun { last: byte },
            (SpaceScan::InRun { last }, ' ') => {
                add(&mut pending_ranges, last);
                SpaceScan::InRun { last: byte }
            }
            (_, _) => {
                deletion.append(&mut pending_ranges);
                SpaceScan::AfterText
            }
        };
    }
    // Inside the text the last space survives. At the paragraph's end
    // the first space of that final run survives instead.
    if let SpaceScan::InRun { last } = scan
        && let Some(first) = pending_ranges.first_mut()
    {
        first.start += 1;
        if first.start == first.end {
            pending_ranges.remove(0);
        }
        add(&mut pending_ranges, last);
        deletion.append(&mut pending_ranges);
    }
    deletion
}

pub(super) fn remove_extra_spaces(session: &mut Session, request: &Value) -> CmdResult {
    let (story, paths) = prepare(session, request)?;
    for path in paths {
        if let Some(para) = session.doc.para(story, &path) {
            let ranges = redundant_spaces(para);
            delete_many(session, story, &path, ranges)?;
        }
    }
    sel_result(session)
}

pub(super) fn spaces_to_indent(session: &mut Session, request: &Value) -> CmdResult {
    let (story, paths) = prepare(session, request)?;
    let tracking = ParaPropTracker::new(session);
    for path in paths {
        let Some(para) = session.doc.para(story, &path) else { continue };
        let previous = para.props.indent_first.unwrap_or(0.).clamp(-1584., 1584.);
        let budget = ((1584. - previous).max(0.) / POINTS_PER_SPACE).floor() as usize;
        let spaces: Vec<_> = live(para).take_while(|&(_, ch)| ch == ' ').take(budget).map(|(i, _)| i..i + 1).collect();
        if spaces.is_empty() {
            continue;
        }
        let mut style = para.props.clone();
        style.indent_first = Some(previous + spaces.len() as f32 * POINTS_PER_SPACE);
        style.cancel_char_indents(false, false, true);
        let before = para.props.clone();
        style.fmt_change = tracking.changed(session, &before, &style);
        let para = session.doc.para_mut(story, &path)?;
        para.props = style;
        para.touch();
        delete_many(session, story, &path, spaces)?;
    }
    sel_result(session)
}

pub(super) fn indent_to_spaces(session: &mut Session, request: &Value) -> CmdResult {
    const PADDING: &str = match std::str::from_utf8(&[b' '; SPACE_LIMIT]) {
        Ok(spaces) => spaces,
        Err(_) => panic!("ASCII space must be valid UTF-8"),
    };

    let (story, paths) = prepare(session, request)?;
    let tracking = ParaPropTracker::new(session);
    for path in paths {
        let Some(original) = session.doc.para(story, &path) else { continue };
        let [left, first] = [original.props.indent_left, original.props.indent_first].map(Option::unwrap_or_default);
        if left == 0. && first == 0. {
            continue;
        }

        let rounded_spaces = ((left + first) / POINTS_PER_SPACE).round() as usize;
        let prefix = &PADDING[..rounded_spaces.min(PADDING.len())];
        let old_props = original.props.clone();
        let mut props = old_props.clone();
        props.indent_left = Some(0.);
        props.indent_first = Some(0.);
        props.cancel_char_indents(true, false, true);

        let prefix_style = (!prefix.is_empty()).then(|| original.props_at(0).clone()).map(|mut inline| {
            inline.del = None;
            inline.fmt_change = None;
            inline.ins = session.doc.settings.track_changes.then(|| new_revision(session, RevisionKind::Insert));
            inline
        });
        props.fmt_change = tracking.changed(session, &old_props, &props);

        let paragraph = session.doc.para_mut(story, &path)?;
        if let Some(inline) = prefix_style {
            paragraph.insert_text(0, prefix, &inline)?;
        }
        paragraph.props = props;
        paragraph.touch();
    }
    sel_result(session)
}

pub(super) fn remove_line_breaks(session: &mut Session, request: &Value) -> CmdResult {
    let (story, paths) = prepare(session, request)?;
    for path in paths {
        let ranges: Vec<_> =
            session.doc.para(story, &path).into_iter().flat_map(manual_breaks).map(|byte| byte..byte + LINE_BREAK.len_utf8()).collect();
        delete_many(session, story, &path, ranges)?;
    }
    sel_result(session)
}
