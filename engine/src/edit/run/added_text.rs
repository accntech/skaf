use std::collections::HashSet;

use craft_pdf::cos::{Document, ObjRef, Object};

use crate::{BlockStyle, EditError};

fn content_refs(doc: &Document, page: ObjRef) -> Vec<ObjRef> {
    let page = doc.get(page);
    let Some(contents) = page.as_dict().and_then(|dict| dict.get(b"Contents")) else {
        return Vec::new();
    };
    match doc.resolve(contents).as_ref() {
        Object::Array(entries) => entries.iter().filter_map(Object::as_ref).collect(),
        _ => contents.as_ref().into_iter().collect(),
    }
}

fn is_added_text(doc: &Document, stream: &craft_pdf::cos::Stream) -> bool {
    let dict = &stream.dict;
    dict.name(b"PCMark") == Some(b"Added")
        && dict.get(b"PCAdded").is_some_and(|params| doc.resolve(params).as_dict().and_then(|params| params.name(b"Kind")) == Some(b"Text"))
}

pub(super) fn rewrite(doc: &mut Document, page: usize, block: usize, text: &str, style: &BlockStyle) -> Result<(), EditError> {
    let page_reference = baya_pdf_model::pages(doc).get(page).map(|page| page.obj);
    let original = page_reference.map(|page| content_refs(doc, page)).unwrap_or_default();
    let has_added_text =
        original.iter().any(|&reference| matches!(doc.get(reference).as_ref(), Object::Stream(stream) if is_added_text(doc, stream)));
    baya_pdf_edit::rewrite_block(doc, page, block, Some(text), style)?;
    if let Some(page_reference) = page_reference.filter(|_| has_added_text) {
        let original: HashSet<_> = original.into_iter().collect();
        // AddedText describes one face and color, so it cannot describe a rich paragraph. When
        // the rewriter changes an added text stream, its copied marker still describes the old
        // paint and placement. Promote only the new stream to ordinary editable page text.
        // The source stream can still be live on another page.
        for reference in content_refs(doc, page_reference).into_iter().filter(|reference| !original.contains(reference)) {
            let current = doc.get(reference);
            if let Object::Stream(stream) = current.as_ref()
                && is_added_text(doc, stream)
            {
                let mut stream = stream.clone();
                stream.dict.remove(b"PCMark");
                stream.dict.remove(b"PCAdded");
                doc.set(reference, Object::Stream(stream));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use craft_pdf::cos::{Document, SaveOptions, write_incremental};

    use crate::{AddedContent, AddedText, BlockStyle, DocId, Edit, FontFamily, RangeStyle, Session};

    #[test]
    fn added_text_markers_follow_rewrites_without_touching_shared_streams() {
        let mut session = Session::new();
        let blank = session.create_blank(300., 400., 2).unwrap();
        let mut cos = Document::open(blank).unwrap();
        for (text, y) in [("Original text", 350.), ("Untouched item", 145.)] {
            let text = AddedText { text: text.into(), rect: [30., y - 20., 250., y], ..Default::default() };
            baya_pdf_edit::add_content(&mut cos, 0, &AddedContent::Text(text)).unwrap();
        }
        let pages = baya_pdf_model::pages(&cos);
        let contents = pages[0].dict.get(b"Contents").unwrap().clone();
        let resources = pages[0].dict.get(b"Resources").unwrap().clone();
        cos.update_dict(pages[1].obj, |page| {
            page.set(b"Contents".to_vec(), contents);
            page.set(b"Resources".to_vec(), resources);
        })
        .unwrap();

        let start = write_incremental(&cos, &SaveOptions::default()).unwrap().into();
        let id = session.open("shared.pdf", None, start, None).unwrap();
        let added_texts = |session: &Session, id: DocId| {
            session
                .get(id)
                .unwrap()
                .added()
                .iter()
                .filter_map(|item| match &item.content {
                    AddedContent::Text(text) => Some((item.page, text.text.clone())),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let original_items = added_texts(&session, id);
        assert_eq!(original_items.len(), 4);
        let block = session.get(id).unwrap().text_blocks(0).iter().position(|block| block.text == "Original text").unwrap();
        let style = BlockStyle {
            ranges: vec![RangeStyle {
                range: 0..6,
                family: Some((FontFamily::Times, true, false)),
                color: Some([0.5, 0.1, 0.4]),
                resource: None,
                size: None,
                underline: None,
                char_spacing: None,
                scale: None,
            }],
            ..Default::default()
        };
        session.apply(id, Edit::EditTextBlock { page: 0, block, text: "Edited text".into(), style }).unwrap();
        let expected = original_items.iter().filter(|(page, text)| *page != 0 || text != "Original text").cloned().collect::<Vec<_>>();
        assert_eq!(added_texts(&session, id), expected);

        let reopened = session.open("saved.pdf", None, session.save_bytes(id).unwrap(), None).unwrap();
        let saved = session.get(reopened).unwrap();
        assert_eq!(added_texts(&session, reopened), expected);
        assert!(saved.text_blocks(0).iter().any(|block| block.text == "Edited text"));
        assert!(saved.text_blocks(1).iter().any(|block| block.text == "Original text"));
        assert!(saved.text_lines(0).iter().any(|line| line.text == "Edited" && line.bold));
        session.undo(id).unwrap();
        assert_eq!(added_texts(&session, id), original_items);
    }
}
