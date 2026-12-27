//! Review data uses independent identities for the annotation, the last
//! paragraph of its story, and the durable identifier stored across saves.
use super::*;
use document::{PartKind, RevisionKind};

const W14: &str = "http://schemas.microsoft.com/office/word/2010/wordml";
const W15: &str = "http://schemas.microsoft.com/office/word/2012/wordml";
const CID: &str = "http://schemas.microsoft.com/office/word/2016/wordml/cid";
const CEX: &str = "http://schemas.microsoft.com/office/word/2018/wordml/cex";
pub(super) const MAX_COMMENTS: usize = 32_768;
const FIRST_ID: u32 = 0x1000_0001;

impl<'a> Body<'a> {
    pub(super) fn change(&mut self, xml: &mut Xml, index: u32, kind: RevisionKind) -> bool {
        let moving = self.document.revisions.get(index as usize).is_some_and(|revision| revision.move_name.is_some());
        let name = match (kind, moving) {
            (RevisionKind::Insert, false) => "w:ins",
            (RevisionKind::Delete, false) => "w:del",
            (RevisionKind::Insert, true) => "w:moveTo",
            (RevisionKind::Delete, true) => "w:moveFrom",
            (RevisionKind::Format, false) => "w:rPrChange",
            _ => return false,
        };
        self.open_revision(xml, index, kind, name)
    }

    pub(super) fn number_history(&mut self, xml: &mut Xml, change: &document::props::NumChange) -> bool {
        let Some(revision) = self.document.revisions.get(change.edit.revision as usize) else { return false };
        if revision.kind != RevisionKind::Format || revision.move_name.is_some() || change.edit.previous.len() > 8192 {
            return false;
        }
        let Some(sequence) = self.edit_count.checked_add(1) else { return false };
        self.edit_count = sequence;
        let settings = &self.document.settings;
        xml.tag("w:numberingChange")
            .attr("w:id", sequence)
            .attr("w:author", if settings.remove_personal_info { "Author" } else { &revision.author })
            .attr_opt("w:date", (!settings.remove_date_time && !revision.timing.local.is_empty()).then_some(&revision.timing.local))
            .attr("w:original", &change.edit.previous)
            .empty();
        true
    }

    pub(super) fn move_range(&mut self, xml: &mut Xml, index: u32, kind: RevisionKind) -> Option<u32> {
        let revision = self.document.revisions.get(index as usize)?;
        let name = revision.move_name.as_deref()?;
        if revision.kind != kind || name.is_empty() || name.len() > 255 || name.chars().any(char::is_control) {
            return None;
        }
        let tag = match kind {
            RevisionKind::Insert => "w:moveToRangeStart",
            RevisionKind::Delete => "w:moveFromRangeStart",
            _ => return None,
        };
        let sequence = self.edit_count.checked_add(1)?;
        self.edit_count = sequence;
        let settings = &self.document.settings;
        xml.tag(tag)
            .attr("w:id", sequence)
            .attr("w:name", name)
            .attr("w:author", if settings.remove_personal_info { "Author" } else { &revision.author })
            .attr_opt("w:date", (!settings.remove_date_time && !revision.timing.local.is_empty()).then_some(&revision.timing.local))
            .empty();
        Some(sequence)
    }

    pub(super) fn open_revision(&mut self, xml: &mut Xml, index: u32, kind: RevisionKind, name: &str) -> bool {
        let Some(revision) = self.document.revisions.get(index as usize) else { return false };
        if revision.kind != kind || revision.move_name.is_some() != matches!(name, "w:moveTo" | "w:moveFrom") {
            return false;
        }
        let Some(sequence) = self.edit_count.checked_add(1) else { return false };
        self.edit_count = sequence;
        let settings = &self.document.settings;
        let node = xml
            .tag(name)
            .attr("w:id", sequence)
            .attr("w:author", if settings.remove_personal_info { "Author" } else { &revision.author })
            .attr_opt("w:date", (!settings.remove_date_time && !revision.timing.local.is_empty()).then_some(&revision.timing.local));
        if !settings.remove_date_time
            && let Some(utc) = revision.timing.utc.as_deref()
        {
            node.attr("xmlns:w16du", "http://schemas.microsoft.com/office/word/2023/wordml/word16du")
                .attr("xmlns:mc", "http://schemas.openxmlformats.org/markup-compatibility/2006")
                .attr("mc:Ignorable", "w16du")
                .attr("w16du:dateUtc", utc)
                .open();
        } else {
            node.open();
        }
        true
    }

    pub(super) fn reviewed_run(&mut self, xml: &mut Xml, source: &CharProps, link: bool) -> bool {
        formatting::character_with(xml, source, link, Some(self))
    }

    pub(super) fn character_history(&mut self, xml: &mut Xml, history: &document::props::PropChange<CharProps>) -> bool {
        if !self.change(xml, history.edit.revision, RevisionKind::Format) {
            return false;
        }
        if history.edit.previous.is_empty() {
            xml.empty("w:rPr", &[]);
        } else if history.edit.previous.fmt_change.is_some() {
            return false;
        } else if history.edit.previous.ins.is_some() || history.edit.previous.del.is_some() {
            if !self.reviewed_run(xml, &history.edit.previous, false) {
                return false;
            }
        } else if !formatting::character(xml, &history.edit.previous, true) {
            return false;
        }
        xml.close();
        true
    }

    pub(super) fn paragraph_history(
        &mut self,
        xml: &mut Xml,
        history: Option<&document::props::PropChange<document::ParaProps>>,
        inherited: bool,
    ) -> bool {
        let Some(history) = history else { return true };
        if history.edit.previous.fmt_change.is_some() || !self.open_revision(xml, history.edit.revision, RevisionKind::Format, "w:pPrChange") {
            return false;
        }
        xml.open("w:pPr", &[]);
        if !formatting::para_record(xml, &history.edit.previous, inherited) {
            return false;
        }
        xml.close();
        xml.close();
        true
    }

    pub(super) fn anchor(&mut self, xml: &mut Xml, id: u32, start: bool) -> bool {
        let Some(comment) = self.document.comments.get(&id) else { return false };
        if !self.document.parts.contains_key(&comment.part) {
            return false;
        }
        if start {
            if self.ranges.insert(id, true).is_some() {
                return false;
            }
            xml.tag("w:commentRangeStart").attr("w:id", id).empty();
        } else {
            match self.ranges.insert(id, false) {
                Some(true) => xml.tag("w:commentRangeEnd").attr("w:id", id).empty(),
                Some(false) => return false,
                None => (),
            }
            let style = self.annotation_style.get_or_insert_with(|| {
                self.document
                    .styles
                    .styles
                    .iter()
                    .find(|style| style.kind == StyleKind::Character && style.name.eq_ignore_ascii_case("annotation reference"))
                    .map_or("CommentReference", |style| style.id.as_str())
            });
            xml.open("w:r", &[]);
            xml.open("w:rPr", &[]);
            formatting::val(xml, "w:rStyle", *style);
            xml.close();
            xml.tag("w:commentReference").attr("w:id", id).empty();
            xml.close();
        }
        true
    }
}

fn durable(value: Option<&str>) -> Option<u32> {
    let text = value.filter(|s| s.len() == 8 && s.bytes().all(|b| b.is_ascii_hexdigit()))?;
    let id = u32::from_str_radix(text, 16).ok()?;
    (1..0x7fff_ffff).contains(&id).then_some(id)
}

pub(super) fn comments(render: &mut Body<'_>, package: &mut PackageOut) -> Option<()> {
    let doc = render.document;
    let mut stories = doc.parts.values().filter(|p| p.kind == PartKind::Comment).count();
    if doc.comments.is_empty() {
        return (stories == 0).then_some(());
    }
    if doc.comments.len() > MAX_COMMENTS {
        return None;
    }
    let mut available = HashSet::new();
    let mut paragraphs = BTreeMap::new();
    let mut taken = HashSet::new();
    for (i, (&key, item)) in doc.comments.iter().enumerate() {
        if let Some(id) = durable(item.durable_id.as_deref()) {
            taken.insert(id);
        }
        if let Some(story) = doc.parts.get(&item.part) {
            if story.kind != PartKind::Comment || !available.insert(item.part) {
                return None;
            }
            stories = stories.checked_sub(1)?;
            paragraphs.insert(key, FIRST_ID + i as u32);
        }
    }
    if stories != 0 {
        return None;
    }
    let mut body = Xml::document();
    body.open(
        "w:comments",
        &[
            ("xmlns:w", WORD),
            ("xmlns:r", RELS),
            ("xmlns:m", MATH),
            ("xmlns:wp", PLACEMENT),
            ("xmlns:a", DRAWING),
            ("xmlns:pic", PICTURE),
            ("xmlns:w14", W14),
            ("xmlns:w15", W15),
            ("xmlns:mc", "http://schemas.openxmlformats.org/markup-compatibility/2006"),
            ("mc:Ignorable", "w14 w15"),
        ],
    );
    let mut threads = Xml::document();
    threads.open("w15:commentsEx", &[("xmlns:w15", W15)]);
    let mut ids = Xml::document();
    ids.open("w16cid:commentsIds", &[("xmlns:w16cid", CID)]);
    let personal = !render.document.settings.remove_personal_info;
    let include_date = !render.document.settings.remove_date_time;
    let mut dates = Xml::document();
    dates.open("w16cex:commentsExtensible", &[("xmlns:w16cex", CEX)]);
    let main = std::mem::take(&mut render.links);
    let mut assigned = HashSet::new();
    let mut fresh = (FIRST_ID..0x7fff_ffff).filter(|value| !taken.contains(value));
    for (id, para) in &paragraphs {
        let item = doc.comments.get(id)?;
        let part = doc.parts.get(&item.part)?;
        let thread = format!("{para:08X}");
        let stable = match durable(item.durable_id.as_deref()).filter(|value| assigned.insert(*value)) {
            Some(old) => old,
            None => fresh.next()?,
        };
        body.tag("w:comment")
            .attr("w:id", id)
            .attr("w:author", if personal { &item.author } else { "Author" })
            .attr_opt("w:initials", if personal { (!item.initials.is_empty()).then_some(item.initials.as_str()) } else { Some("A") })
            .attr_opt("w:date", (include_date && !item.date.is_empty()).then_some(&item.date))
            .open();
        let (last, preceding) = part.blocks.split_last()?;
        if !render.blocks(&mut body, preceding, 1) || !render.paragraph_with_id(&mut body, last.as_para()?, 1, Some(&thread)) {
            return None;
        }
        body.close();
        let parent = item.parent.and_then(|key| paragraphs.get(&key)).map(|key| format!("{key:08X}"));
        threads
            .tag("w15:commentEx")
            .attr("w15:paraId", &thread)
            .attr_opt("w15:paraIdParent", parent)
            .attr("w15:done", u8::from(item.resolved))
            .empty();
        ids.tag("w16cid:commentId").attr("w16cid:paraId", &thread).attr("w16cid:durableId", format_args!("{stable:08X}")).empty();
        let record = dates
            .tag("w16cex:commentExtensible")
            .attr("w16cex:durableId", format_args!("{stable:08X}"))
            .attr_opt("w16cex:dateUtc", item.date_utc.as_deref().filter(|_| include_date));
        if let Some(kind) = doc
            .passthrough
            .get(&format!("{}{stable:08X}", crate::ENTITY))
            .and_then(|data| data.first())
            .filter(|_| personal && item.durable_id.is_some())
        {
            record.open();
            dates.open("w16cex:extLst", &[]);
            dates.tag("w16:ext").attr("xmlns:w16", "http://schemas.microsoft.com/office/word/2018/wordml").attr("w16:uri", crate::ENTITY_URI).open();
            dates
                .tag("cei:commentEntityInfo")
                .attr("xmlns:cei", "http://schemas.microsoft.com/office/word/2026/wordml/cei")
                .attr("cei:entityType", kind)
                .empty();
            dates.close();
            dates.close();
            dates.close();
        } else {
            record.empty();
        }
    }
    package.rels("word/comments.xml", &render.links);
    render.links = main;
    for (file, relation, mime, mut xml) in [
        ("comments.xml", "comments", "application/vnd.openxmlformats-officedocument.wordprocessingml.comments+xml", body),
        (
            "commentsExtended.xml",
            "http://schemas.microsoft.com/office/2011/relationships/commentsExtended",
            "application/vnd.openxmlformats-officedocument.wordprocessingml.commentsExtended+xml",
            threads,
        ),
        (
            "commentsIds.xml",
            "http://schemas.microsoft.com/office/2016/09/relationships/commentsIds",
            "application/vnd.openxmlformats-officedocument.wordprocessingml.commentsIds+xml",
            ids,
        ),
        (
            "commentsExtensible.xml",
            "http://schemas.microsoft.com/office/2018/08/relationships/commentsExtensible",
            "application/vnd.openxmlformats-officedocument.wordprocessingml.commentsExtensible+xml",
            dates,
        ),
    ] {
        xml.close();
        package.xml_part(&format!("word/{file}"), mime, xml.into_bytes());
        render.links.add(relation, file, false);
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use document::{Comment, CustomProp, Revision, para_block};

    #[test]
    fn review_and_metadata_are_written_without_model_conversion() -> std::result::Result<(), Box<dyn std::error::Error>> {
        let mut doc = Document::new();
        doc.settings.track_changes = true;
        doc.revisions.push(Revision::made_at(RevisionKind::Delete, "B", "2026-02-04T02:00:00", "2026-02-04T09:00:00Z"));
        doc.custom_props.push(CustomProp {
            name: "A & B".into(),
            kind: "lpwstr".into(),
            value: "A < B".into(),
            link_target: Some("Mark".into()),
            ..Default::default()
        });
        let mut paragraph = Paragraph::default();
        paragraph.push_object(InlineObject::CommentStart { id: 7 }, &CharProps::default());
        paragraph.push_text("obsolete", &CharProps { del: Some(0), ..Default::default() });
        paragraph.push_object(InlineObject::CommentEnd { id: 7 }, &CharProps::default());
        doc.body = vec![para_block(paragraph)];
        for (id, parent, text) in [(7, None, "Old?"), (12, Some(7), "Agreed.")] {
            let part = doc.add_part(PartKind::Comment, vec![para_block(Paragraph::with_text(text, CharProps::default()))]);
            doc.comments.insert(
                id,
                Comment {
                    part,
                    parent,
                    author: "β".into(),
                    resolved: parent.is_none(),
                    date_utc: Some("2026-02-04T09:00:00Z".into()),
                    ..Default::default()
                },
            );
        }
        let bytes = write_as(&doc, Flavor::Document)?.ok_or("unexpected fallback")?;
        let saved = crate::read(&bytes)?;
        assert_eq!(doc.custom_props, saved.custom_props);
        assert_eq!(doc.revisions, saved.revisions);
        assert_eq!(saved.comments.len(), 2);
        let reply = saved.comments.values().find(|x| x.parent.is_some()).ok_or("lost reply")?;
        let parent = saved.comments.get(&reply.parent.ok_or("lost parent")?).ok_or("missing thread")?;
        assert!(parent.resolved);
        assert_eq!(parent.date_utc, reply.date_utc);
        assert_eq!(parent.date_utc.as_deref(), Some("2026-02-04T09:00:00Z"));
        Ok(())
    }

    #[test]
    fn property_type_cannot_create_xml_elements() {
        let mut doc = Document::new();
        doc.custom_props.push(CustomProp { name: "title".into(), kind: "lpwstr/><other".into(), ..Default::default() });
        assert!(custom_properties(&doc).is_none());
    }
}
