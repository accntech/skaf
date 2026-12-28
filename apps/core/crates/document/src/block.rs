//! Story storage and recursion limits shared by readers, writers and layout.

use super::{Arc, Paragraph, Table};

pub type Blocks = Vec<Arc<Block>>;

/// Borrowed and owned stories share the same dispatch. Walking a table
/// never requires an intermediate clone of the cell or paragraph.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename = "Block")]
pub enum Content<P, T> {
    #[serde(rename = "para")]
    Text(P),
    #[serde(rename = "table")]
    Grid(T),
}
pub type Block = Content<Paragraph, Table>;

impl<P, T> Content<P, T> {
    pub const fn borrowed(&self) -> Content<&P, &T> {
        match self {
            Self::Text(content) => Content::Text(content),
            Self::Grid(rows) => Content::Grid(rows),
        }
    }
    pub const fn native_name(&self) -> &'static str {
        match self {
            Self::Text(_) => "para",
            Self::Grid(_) => "table",
        }
    }
    pub const fn as_para(&self) -> Option<&P> {
        match self.borrowed() {
            Content::Text(text) => Some(text),
            _ => None,
        }
    }
    pub const fn as_table(&self) -> Option<&T> {
        match self.borrowed() {
            Content::Grid(rows) => Some(rows),
            _ => None,
        }
    }
}

pub const MAX_TEXT_BOX_DEPTH: usize = 4;

/// Track the current path inline. Only descendants consume a root's expansion allowance.
#[derive(Default, Debug)]
pub struct BoxBudget {
    path: [u32; MAX_TEXT_BOX_DEPTH],
    depth: u8,
    descendants: u8,
    accepted: usize,
}

impl BoxBudget {
    pub const MAX_NESTED: usize = 64;

    /// Pair each successful entry with one call to `leave`.
    pub fn enter(&mut self, id: u32) -> bool {
        let depth = usize::from(self.depth);
        if depth == MAX_TEXT_BOX_DEPTH || (depth != 0 && usize::from(self.descendants) == Self::MAX_NESTED) || self.path[..depth].contains(&id) {
            return false;
        }
        self.path[depth] = id;
        self.depth += 1;
        self.descendants += u8::from(depth != 0);
        self.accepted = self.accepted.saturating_add(1);
        true
    }

    pub fn leave(&mut self) {
        match self.depth {
            0 => {}
            1 => {
                self.depth = 0;
                self.descendants = 0;
            }
            _ => self.depth -= 1,
        }
    }

    /// Walk one admitted text box and restore the active path afterward.
    pub(crate) fn visit(&mut self, id: u32, walk: impl FnOnce(&mut Self)) {
        if self.enter(id) {
            walk(self);
            self.leave();
        }
    }

    pub const fn inside(&self) -> bool {
        self.depth != 0
    }
    pub const fn total(&self) -> usize {
        self.accepted
    }
}

#[test]
fn budget_charges_successes_only_and_renews_per_root() {
    let mut budget = BoxBudget::default();
    for root in [0, u32::MAX] {
        assert!(budget.enter(root));
        for _ in 0..BoxBudget::MAX_NESTED {
            assert!(!budget.enter(root));
            assert!(budget.enter(1));
            budget.leave();
        }
        assert!(!budget.enter(2));
        budget.leave();
    }
    assert_eq!(budget.total(), 2 * (BoxBudget::MAX_NESTED + 1));
}

#[test]
fn depth_refusals_allow_other_siblings() {
    let mut budget = BoxBudget::default();
    budget.leave();
    for id in 0..MAX_TEXT_BOX_DEPTH as u32 {
        assert!(budget.enter(id));
    }
    assert!(!budget.enter(u32::MAX));
    budget.leave();
    budget.visit(u32::MAX, |budget| {
        assert!(!budget.enter(u32::MAX));
    });
    assert!(budget.enter(3));
    assert_eq!(budget.total(), MAX_TEXT_BOX_DEPTH + 2);
}

impl From<Paragraph> for Block {
    fn from(paragraph: Paragraph) -> Self {
        Block::Text(paragraph)
    }
}

/// Store an editable paragraph in a shared block.
pub fn para_block(paragraph: Paragraph) -> Arc<Block> {
    let block = Block::from(paragraph);
    Arc::new(block)
}
