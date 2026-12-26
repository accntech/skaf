#![allow(clippy::expect_used, clippy::panic)]

use super::{PAGE_FONT, decode, decode_as, export, import, import_page, parse, unescape};
use crate::model::{FBlock, FTable, Flow, Fmt, Inline, Kind, Para, Spacing};
use skaf_docs_model::{Block, Document};
use skaf_docs_reader_model::props::LineSpacing;
use skaf_docs_reader_model::{Align, Rgb};

mod guides;
mod markup;
mod styles;
mod tables;

fn paragraph(block: &FBlock) -> &Para {
    match block {
        FBlock::Paragraph(p) => p,
        other => panic!("expected a paragraph, found {other:?}"),
    }
}

fn grid(blocks: &[FBlock]) -> &FTable {
    blocks
        .iter()
        .find_map(|b| match b {
            FBlock::Grid(t) => Some(t),
            _ => None,
        })
        .expect("expected a table")
}

fn lines(flow: &Flow) -> Vec<String> {
    flow.blocks.iter().map(|b| paragraph(b).text()).collect()
}

fn run(p: &Para, index: usize) -> (&str, &Fmt) {
    match &p.inlines[index] {
        Inline::Text(s, fmt) => (s, fmt),
        other => panic!("expected a text run, found {other:?}"),
    }
}

fn editor_para(doc: &Document, index: usize) -> &skaf_docs_model::Paragraph {
    match doc.body[index].as_ref() {
        Block::Text(p) => p,
        other => panic!("expected an editor paragraph, found {other:?}"),
    }
}
