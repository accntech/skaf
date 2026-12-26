//! Insert linked note marks and apply document or section numbering overrides.
use super::{
    CharProps, CmdError, CmdResult, InlineObject, NoteKind, Paragraph, PartKind, Pos, Selection, Session, StoryRef, Value, json, p, para_block,
};
use skaf_docs_model::{
    Block, Document, SectionProps,
    section::{MAX_NOTE_START, NotePos, NoteProps, NoteRestart, NumFormat},
};
use std::sync::Arc;

pub(super) fn note(session: &mut Session, request: &Value, kind: NoteKind) -> CmdResult {
    let (part, prefix) = match kind {
        NoteKind::Footnote => (PartKind::Footnote, "Footnote"),
        NoteKind::Endnote => (PartKind::Endnote, "Endnote"),
    };
    let mark = p::str(request, "mark").unwrap_or_default().trim().chars().filter(|ch| !ch.is_control()).take(10).collect();
    let style = CharProps { style: Some(format!("{prefix}Reference")), ..CharProps::default() };
    let id = session.doc.try_add_part(part, Vec::new())?;
    let destination = StoryRef::part(id);
    let marker = InlineObject::NoteRef { kind, id, custom: mark };
    let mut content = Paragraph::new().styled(&format!("{prefix}Text"));
    content.push_object(marker.clone(), &style);
    let plain = CharProps::default();
    content.push_text(" ", &plain);
    if let Some(text) = p::str(request, "text") {
        content.push_text(text, &plain);
    }
    session.doc.set_story(destination, vec![para_block(content)])?;
    session.doc.insert_object(&session.sel.ordered().1, marker, &style)?;
    session.sel = Selection::caret(session.doc.end_of(destination));
    Ok(json!({"id":id}))
}

fn number(request: &Value, key: &str) -> Result<Option<NumFormat>, CmdError> {
    let Some(raw) = p::str(request, key) else { return Ok(None) };
    let value = NumFormat::from_ooxml(raw);
    if value.ooxml() != raw {
        return Err(CmdError::Params(format!("unknown number format {raw:?}")));
    }
    Ok(Some(value))
}

struct Update {
    kind: NoteKind,
    fields: NoteProps,
}

impl Update {
    fn read(request: &Value) -> Result<Self, CmdError> {
        let kind = match p::str(request, "kind").unwrap_or("footnote") {
            "footnote" => NoteKind::Footnote,
            "endnote" => NoteKind::Endnote,
            name => return Err(CmdError::Params(format!("unknown `kind` {name:?}, use footnote or endnote"))),
        };
        let mut fields = NoteProps::default();
        if let Some(token) = p::str(request, "pos") {
            let candidates = match kind {
                NoteKind::Footnote => [NotePos::PageBottom, NotePos::BeneathText],
                NoteKind::Endnote => [NotePos::SectEnd, NotePos::DocEnd],
            };
            fields.pos = candidates.into_iter().find(|pos| pos.ooxml() == token);
            if fields.pos.is_none() {
                return Err(CmdError::Params(format!("invalid `pos` {token:?}, use {} or {}", candidates[0].ooxml(), candidates[1].ooxml())));
            }
        }
        if let Some(token) = p::str(request, "numRestart") {
            let restart = NoteRestart::from_ooxml(token)
                .ok_or_else(|| CmdError::Params(format!("unknown `numRestart` {token:?}, use continuous, eachSect or eachPage")))?;
            if restart == NoteRestart::EachPage && kind == NoteKind::Endnote {
                return Err(CmdError::Params("Choose a numbering mode for endnotes that continues across pages.".into()));
            }
            fields.num_restart = Some(restart);
        }
        fields.num_start = p::f32(request, "numStart").map(|value| (value.round() as u32).clamp(1, MAX_NOTE_START));
        fields.num_fmt = number(request, "numFmt")?;
        Ok(Self { kind, fields })
    }
    fn apply(&self, section: &mut SectionProps, clear: bool) {
        let target = match self.kind {
            NoteKind::Footnote => &mut section.footnote_pr,
            NoteKind::Endnote => &mut section.endnote_pr,
        };
        merge(target, self.fields, clear);
    }
    fn document(&self, doc: &mut Document) {
        let settings = &mut doc.settings;
        let (defaults, numbering) = match self.kind {
            NoteKind::Footnote => (&mut settings.footnote_pr, &mut settings.footnote_format),
            NoteKind::Endnote => (&mut settings.endnote_pr, &mut settings.endnote_format),
        };
        let mut change = self.fields;
        if let Some(fmt) = change.num_fmt.take() {
            *numbering = fmt;
        }
        merge(defaults, change, false);
        // Visit each section exactly once. Only copy a shared block when
        // one of its overrides will actually change.
        for block in &mut doc.body {
            let Some(section) = block.as_para().and_then(|p| p.section.as_deref()) else { continue };
            let existing = match self.kind {
                NoteKind::Footnote => section.footnote_pr,
                NoteKind::Endnote => section.endnote_pr,
            };
            let mut after = existing;
            merge(&mut after, self.fields, true);
            if existing != after
                && let Block::Text(p) = Arc::make_mut(block)
                && let Some(s) = p.section.as_deref_mut()
            {
                self.apply(s, true);
            }
        }
        self.apply(&mut doc.last_section, true);
    }
}

fn merge(target: &mut NoteProps, fields: NoteProps, inherit: bool) {
    fn assign<T>(value: &mut Option<T>, provided: Option<T>, inherit: bool) {
        if provided.is_some() {
            *value = provided.filter(|_| !inherit);
        }
    }
    assign(&mut target.num_start, fields.num_start, inherit);
    assign(&mut target.num_restart, fields.num_restart, inherit);
    assign(&mut target.pos, fields.pos, inherit);
    assign(&mut target.num_fmt, fields.num_fmt, inherit);
}

pub(in crate::cmd) fn note_options(session: &mut Session, request: &Value) -> CmdResult {
    let foot = number(request, "footnoteFormat")?;
    let end = number(request, "endnoteFormat")?;
    let update = Update::read(request)?;
    match p::str(request, "scope").unwrap_or("document") {
        "document" if !update.fields.is_empty() => update.document(&mut session.doc),
        "section" if !update.fields.is_empty() => {
            crate::cmd::page::with_sect(session, |section| update.apply(section, false))?;
        }
        "section" | "document" => {}
        unknown => return Err(CmdError::Params(format!("unknown `scope` {unknown:?}, use document or section"))),
    }
    let doc = &mut session.doc;
    doc.settings.endnote_format = end.unwrap_or(doc.settings.endnote_format);
    doc.settings.footnote_format = foot.unwrap_or(doc.settings.footnote_format);
    let section = crate::cmd::page::sect(session);
    let doc = &session.doc;
    Ok(json!({
        "endnote":doc.note_options(&section,true),
        "footnote":doc.note_options(&section,false),
        "endnoteFormat":doc.settings.endnote_format,
        "footnoteFormat":doc.settings.footnote_format
    }))
}

pub(super) fn note_refs(session: &Session, kind: Option<NoteKind>) -> Vec<Pos> {
    let story = StoryRef::Body;
    let mut found = Vec::new();
    for path in session.doc.para_paths(story) {
        let Some(para) = session.doc.para(story, &path) else { continue };
        for (off, obj) in para.objects_with_offsets() {
            if let InlineObject::NoteRef { kind: actual, .. } = obj
                && kind.is_none_or(|wanted| wanted == *actual)
            {
                found.push(Pos::new(story, path.clone(), off));
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn document_defaults_leave_unrelated_overrides_and_shared_blocks_intact() {
        let mut doc = Document::new();
        let mut para = Paragraph::new();
        let mut section = SectionProps::default();
        section.endnote_pr.num_start = Some(7);
        section.footnote_pr.pos = Some(NotePos::BeneathText);
        para.section = Some(Box::new(section));
        doc.body = vec![para_block(para)];
        let original = doc.body[0].clone();
        doc.last_section.footnote_pr.num_start = Some(99);
        let update = Update::read(&json!({"numStart":3})).unwrap();
        update.document(&mut doc);
        assert!(Arc::ptr_eq(&original, &doc.body[0]));
        assert_eq!(doc.last_section.footnote_pr.num_start, None);
        assert_eq!(doc.settings.footnote_pr.num_start, Some(3));
        Update::read(&json!({"pos":"pageBottom"})).unwrap().document(&mut doc);
        let sect = doc.body[0].as_para().unwrap().section.as_ref().unwrap();
        assert_eq!(sect.endnote_pr.num_start, Some(7));
        assert!(sect.footnote_pr.is_empty());
        assert!(!Arc::ptr_eq(&original, &doc.body[0]));
    }
}
