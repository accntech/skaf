//! Paragraph iteration at arbitrary table depth. Retain a cursor for each
//! open table, so a wide row does not require a stack entry for each cell.
use crate::{Block, Paragraph};
use std::sync::Arc;

pub fn each_para<'doc>(root: &'doc Block, _: usize, visit: &mut dyn FnMut(&'doc Paragraph)) {
    let mut cursors = Vec::new();
    let mut next = Some(root);
    while let Some(block) = next {
        match block {
            Block::Text(p) => visit(p),
            Block::Grid(t) => cursors.push(t.rows.iter().flat_map(|row| &row.cells).flat_map(|cell| &cell.blocks)),
        }
        next = advance(&mut cursors).map(Arc::as_ref);
    }
}

pub fn each_para_mut(root: &mut Block, _: usize, visit: &mut dyn FnMut(&mut Paragraph)) {
    let mut cursors = Vec::new();
    let mut next = Some(root);
    while let Some(block) = next {
        match block {
            Block::Text(p) => visit(p),
            Block::Grid(t) => cursors.push(t.rows.iter_mut().flat_map(|row| &mut row.cells).flat_map(|cell| &mut cell.blocks)),
        }
        next = advance(&mut cursors).map(Arc::make_mut);
    }
}

fn advance<I: Iterator>(active: &mut Vec<I>) -> Option<I::Item> {
    loop {
        if let Some(item) = active.last_mut()?.next() {
            return Some(item);
        }
        active.pop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Table, para_block};

    fn labels(node: &Block) -> Vec<String> {
        let mut labels = Vec::new();
        each_para(node, 0, &mut |p| labels.push(p.text.clone()));
        labels
    }

    #[test]
    fn nested_edits_keep_snapshot_and_document_order() {
        let paragraph = |text| para_block(Paragraph::with_text(text, Default::default()));
        let mut table = Table::new(1, 2, 200.);
        let mut nested = Table::new(2, 1, 100.);
        nested.rows[0].cells[0].blocks = vec![paragraph("b")];
        nested.rows[1].cells[0].blocks = vec![paragraph("c")];
        table.rows[0].cells[0].blocks = vec![paragraph("a"), Arc::new(Block::Grid(nested)), paragraph("d")];
        table.rows[0].cells[1].blocks = vec![paragraph("e")];
        let before = Block::Grid(table);
        let mut edited = before.clone();
        each_para_mut(&mut edited, 0, &mut |p| p.push_object(crate::InlineObject::BookmarkEnd { name: p.text.clone() }, &Default::default()));
        assert_eq!(labels(&before), ["a", "b", "c", "d", "e"]);
        assert_eq!(labels(&edited), ["a", "b", "c", "d", "e"].map(|s| format!("{s}{}", crate::para::OBJ)));
    }
}
