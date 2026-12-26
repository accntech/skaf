//! Cache figure markers by paragraph during one PDF export.

use std::collections::HashMap;

use skaf_docs_model::para::OBJ;
use skaf_docs_model::{Document, InlineObject, Paragraph, Path, StoryRef};

struct Markers<'a> {
    paragraph: &'a Paragraph,
    /// Byte offset following the last inspected marker.
    frontier: usize,
    bytes: Vec<usize>,
}

impl<'a> Markers<'a> {
    /// Scan each intervening text region once. The ordinal in `bytes` is the
    /// parallel object index. Invalid and out-of-bounds positions do no work.
    fn object(&mut self, target: usize) -> Option<&'a InlineObject> {
        let width = OBJ.len_utf8();
        let next = target.checked_add(width)?;
        let content = &self.paragraph.text;
        if !content.get(target..next)?.starts_with(OBJ) {
            return None;
        }
        if self.frontier <= target {
            let available = self.paragraph.objects.len().saturating_sub(self.bytes.len());
            let incoming = content.get(self.frontier..next)?;
            let mut relative = self.frontier;
            for part in incoming.split(OBJ).take(available) {
                relative += part.len();
                if relative >= next {
                    break;
                }
                self.bytes.push(relative);
                relative += width;
            }
            self.frontier = next;
        }
        let ordinal = self.bytes.binary_search(&target).ok()?;
        self.paragraph.objects.get(ordinal)
    }
}

pub(crate) struct ObjectLookup<'a> {
    document: &'a Document,
    by_story: HashMap<StoryRef, HashMap<Vec<u32>, Markers<'a>>>,
}

impl<'a> ObjectLookup<'a> {
    pub(crate) fn new(document: &'a Document) -> Self {
        let by_story = HashMap::default();
        Self { by_story, document }
    }

    pub(crate) fn get(&mut self, story: StoryRef, path: &Path, byte: usize) -> Option<&'a InlineObject> {
        let paragraphs = self.by_story.entry(story).or_default();
        if let Some(markers) = paragraphs.get_mut(&path.0[..]) {
            return markers.object(byte);
        }
        let paragraph = self.document.para(story, path)?;
        let mut markers = Markers { paragraph, frontier: 0, bytes: Vec::new() };
        let object = markers.object(byte);
        if markers.frontier > 0 {
            paragraphs.insert(path.0.clone(), markers);
        }
        object
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use skaf_docs_model::{Block, CharProps, Part, PartKind, Table, para_block};

    fn marked(label: &str) -> Paragraph {
        let mut paragraph = Paragraph::with_text("🐈月", CharProps::default());
        for (offset, mark) in
            [(4, InlineObject::BookmarkStart { name: label.to_owned() }), (10, InlineObject::BookmarkEnd { name: label.to_owned() })]
        {
            paragraph.insert_object(offset, mark, &CharProps::default()).unwrap();
        }
        paragraph
    }

    #[test]
    fn separate_story_paths_find_identical_marker_offsets() {
        let table_path = Path(vec![1, 0, 0, 0]);
        let first = Path::top(0);
        let mut doc = Document::new();
        let mut grid = Table::new(1, 1, 100.0);
        grid.rows[0].cells[0].blocks = vec![para_block(marked("table"))];
        doc.body = vec![para_block(marked("text")), Block::Grid(grid).into()];
        doc.parts.insert(42, Part::new(PartKind::Header, vec![para_block(marked("header"))], Default::default()));
        let mut cache = ObjectLookup::new(&doc);
        for (story, path, label) in [(StoryRef::Body, &first, "text"), (StoryRef::Body, &table_path, "table"), (StoryRef::part(42), &first, "header")]
        {
            for byte in [10, 4, 10, 4] {
                let result = cache.get(story, path, byte);
                if byte == 4 {
                    assert!(matches!(result, Some(InlineObject::BookmarkStart { name }) if name == label));
                } else {
                    assert!(matches!(result, Some(InlineObject::BookmarkEnd { name }) if name == label));
                }
            }
            for byte in [0, 1, 2, 3, 5, 6, 7, 8, 9, 11, 12, 13, usize::MAX] {
                assert!(cache.get(story, path, byte).is_none());
            }
        }
        assert!(cache.get(StoryRef::part(77), &first, 4).is_none());
        assert!(cache.get(StoryRef::Body, &Path::top(2), 4).is_none());
    }

    #[test]
    fn an_unpaired_marker_is_ignored_and_the_unvisited_suffix_stays_cold() {
        let mut paragraph = marked("body");
        paragraph.objects.pop();
        paragraph.text.push_str(&"more text".repeat(20_000));
        let mut doc = Document::new();
        doc.body = vec![para_block(paragraph)];
        let mut cache = ObjectLookup::new(&doc);
        let first_para = Path::top(0);
        assert!(cache.get(StoryRef::Body, &first_para, 4).is_some());
        let index = &cache.by_story[&StoryRef::Body][&first_para.0];
        assert_eq!(index.frontier, 7);
        assert_eq!(index.bytes, [4]);
        assert!(cache.get(StoryRef::Body, &first_para, 10).is_none());
        assert!(cache.get(StoryRef::Body, &first_para, 4).is_some());
    }
}
