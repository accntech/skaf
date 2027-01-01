//! Apply paper geometry to the content on one rendered page.

use document::{Block, Document, Path, Pos, StoryRef};
use layout::{DocLayout, Placed};

use super::{CmdError, CmdResult, SectionProps, SectionStart, Selection, Session, Value, after_split, body_index};

pub(super) fn update_page(session: &mut Session, args: &Value, update: impl Fn(&mut SectionProps) -> Result<(), CmdError>) -> CmdResult {
    let layout = session.layout();
    let index = if let Some(value) = args.get("page") {
        value.as_u64().and_then(|value| usize::try_from(value).ok())
    } else {
        layout.caret_on(&session.sel.drag.end, session.page_hint).map(|caret| caret.page).or(Some(session.page_hint))
    };
    let index = index.filter(|&index| index < layout.pages.len()).ok_or_else(|| CmdError::Params("Choose a page in the document.".into()))?;
    let first = (index > 0).then(|| boundary(&layout, index)).transpose()?;
    let last = (index + 1 < layout.pages.len()).then(|| boundary(&layout, index + 1)).transpose()?;
    let start = first.as_ref().map_or(0, body_index);
    let stop = last.as_ref().map_or(session.doc.body.len(), |at| body_index(at) + usize::from(at.off != 0));
    if stop <= start || first.as_ref().zip(last.as_ref()).is_some_and(|(first, last)| first >= last) {
        return Err(CmdError::Failed("This page has no separate body content to format.".into()));
    }

    let first_section = session.doc.section_index_of(start);
    let last_section = session.doc.section_index_of(stop - 1);
    let mut changed = false;
    for &(_, section) in &session.doc.sections()[first_section..=last_section] {
        let mut next = section.clone();
        update(&mut next)?;
        changed |= next != *section;
    }
    if changed {
        // Read both boundaries before editing and split the later one first so
        // the earlier position stays valid even within the same paragraph.
        let end = last.map(|at| cut_before(session, &at)).transpose()?;
        let old_len = session.doc.body.len();
        let start = first.map_or(Ok(0), |at| cut_before(session, &at))?;
        let stop = end.map_or(session.doc.body.len(), |end| end + session.doc.body.len() - old_len);
        let sections = session.doc.sections();
        let range = session.doc.section_index_of(start)..=session.doc.section_index_of(stop - 1);
        let ends: Vec<_> = range.map(|index| if index + 1 == sections.len() { session.doc.body.len() } else { sections[index].0 }).collect();
        for end in ends {
            update(session.doc.section_mut(end))?;
        }
        return section_result(&session.doc, start);
    }
    section_result(&session.doc, start)
}

fn section_result(doc: &Document, block: usize) -> CmdResult {
    let sections = doc.sections();
    Ok(serde_json::to_value(sections[doc.section_index_of(block)].1).unwrap_or_default())
}

fn boundary(layout: &DocLayout, page: usize) -> Result<Pos, CmdError> {
    let start = layout.page_body_start(page).ok_or_else(|| CmdError::Failed("This page has no body text at its boundary.".into()))?;
    if start.path.depth() == 0 {
        return Ok(start);
    }
    let block = body_index(&start);
    let continues_table = layout.pages[page - 1]
        .items
        .iter()
        .any(|item| matches!(item, Placed::Cell { story: StoryRef::Body, table, .. } if table.0.first() == start.path.0.first()));
    if continues_table {
        return Err(CmdError::Failed("Page Setup cannot split a table that continues across this page boundary.".into()));
    }
    Ok(Pos::body(block, 0))
}

fn cut_before(session: &mut Session, at: &Pos) -> Result<usize, CmdError> {
    let block = body_index(at);
    let mut continuation = session.doc.section_mut(block).clone();
    if let Some(previous) = block.checked_sub(1).filter(|_| at.off == 0) {
        let path = Path::top(previous);
        if let Some(para) = session.doc.para(StoryRef::Body, &path) {
            if para.section.is_some() {
                if continuation.start == SectionStart::Continuous {
                    session.doc.section_mut(block).start = SectionStart::NextPage;
                }
            } else {
                session.doc.para_mut(StoryRef::Body, &path)?.section = Some(Box::new(continuation.clone()));
                continue_section(&mut continuation);
                *session.doc.section_mut(block) = continuation;
            }
            return Ok(block);
        }
    }

    let splits_table_boundary = session.doc.para_at(at).is_none();
    let next = if !splits_table_boundary {
        session.doc.split_paragraph(at)?
    } else {
        // A section mark belongs to a paragraph, so insert one between tables.
        session.doc.insert_block(StoryRef::Body, &at.path, Block::Text(document::Paragraph::new()))?;
        Pos::body(block + 1, 0)
    };
    session.doc.para_mut(StoryRef::Body, &at.path)?.section = Some(Box::new(continuation.clone()));
    continue_section(&mut continuation);
    *session.doc.section_mut(body_index(&next)) = continuation;
    let remap_pos = |pos: &Pos| {
        let mut mapped = after_split(pos, at, &next);
        if splits_table_boundary && pos.story == StoryRef::Body && body_index(pos) == block && pos.path.depth() > 0 {
            mapped.path.0[0] = next.path.0[0];
        }
        mapped
    };
    let remap = |selection: &Selection| Selection::new(remap_pos(&selection.drag.start), remap_pos(&selection.drag.end));
    session.set_selection(remap(&session.sel));
    let return_to = session.header_footer.position.return_to().map(remap);
    session.header_footer.position.set_return(return_to);
    Ok(body_index(&next))
}

fn continue_section(section: &mut SectionProps) {
    section.start = SectionStart::NextPage;
    section.page_num_start = None;
    section.title_page = false;
}
