//! A draft and its eventual commit share the same source lines and paragraph grouping.
use super::{
    BlockStyle, Document, EditError, LineEdit, MAX_TYPE3_GLYPHS, TextBlock, TextEditLayout, TextLine, group_blocks, layout_draft, measure_rows,
    rewrite_block_from, text_lines,
};
pub struct TextSession {
    pub(super) original: Document,
    state: craft_pdf::cos::ReadState,
    target: (usize, usize),
    pub(super) rows: Vec<TextLine>,
    pub(super) blocks: Vec<TextBlock>,
}
impl TextSession {
    pub fn open(doc: &Document, page: usize, block: usize) -> Result<Self, EditError> {
        let rows = text_lines(doc, page)?;
        let blocks = group_blocks(&rows);
        if block >= blocks.len() {
            return Err(EditError::Invalid(format!("page {} has no paragraph {}", page.saturating_add(1), block.saturating_add(1))));
        }
        Ok(Self { target: (page, block), rows, blocks, original: doc.clone(), state: doc.read_state() })
    }
    pub fn page(&self) -> usize {
        self.target.0
    }
    pub fn block(&self) -> usize {
        self.target.1
    }
    pub fn source(&self) -> &TextBlock {
        &self.blocks[self.block()]
    }
    pub fn blocks(&self) -> &[TextBlock] {
        &self.blocks
    }
    pub fn is_current(&self, doc: &Document) -> bool {
        self.state.matches(doc)
    }
    pub fn layout(&self, text: &str, style: &BlockStyle) -> Result<TextEditLayout, EditError> {
        layout_draft(self, text, style)
    }
    /// Measure a rewrite of this paragraph and collect the resulting blocks in the same scan.
    pub fn layout_and_blocks_after_rewrite(&self, edited: &Document) -> Result<(TextEditLayout, Vec<TextBlock>), EditError> {
        let rows = text_lines(edited, self.page())?;
        Ok((measure_rows(self, &rows), group_blocks(&rows)))
    }
    pub fn commit(&self, doc: &mut Document, text: Option<&str>, style: &BlockStyle) -> Result<LineEdit, EditError> {
        self.commit_with_limit(doc, text, style, MAX_TYPE3_GLYPHS)
    }
    pub(crate) fn commit_with_limit(
        &self,
        doc: &mut Document,
        text: Option<&str>,
        style: &BlockStyle,
        max_glyphs: usize,
    ) -> Result<LineEdit, EditError> {
        if self.is_current(doc) {
            rewrite_block_from(doc, self, text, style, max_glyphs)
        } else {
            Err(EditError::Invalid("the paragraph changed while it was being edited".into()))
        }
    }
}
