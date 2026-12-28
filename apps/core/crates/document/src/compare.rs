//! Compare snapshots without walking shared subtrees. A heap stack follows
//! nested tables so comparison does not recurse on document-controlled depth.
use super::{
    Arc, BTreeMap, BuildingBlock,
    block::{Block, Blocks},
    parts::Part,
    table::{Cell, Row},
};

type Paired<'a, T> = std::iter::Zip<std::slice::Iter<'a, T>, std::slice::Iter<'a, T>>;

enum Compare<'a> {
    Blocks(Paired<'a, Arc<Block>>),
    Rows(Paired<'a, Row>),
    Cells(Paired<'a, Cell>),
}

impl<'a> Compare<'a> {
    fn blocks(left: &'a Blocks, right: &'a Blocks) -> Option<Self> {
        (left.len() == right.len()).then(|| Self::Blocks(left.iter().zip(right)))
    }

    fn advance(&mut self) -> Result<Advance<'a>, ()> {
        match self {
            Self::Blocks(blocks) => match blocks.next() {
                None => Ok(Advance::Done),
                Some((left, right)) if Arc::ptr_eq(left, right) => Ok(Advance::Next),
                Some((left, right)) => match (left.as_ref(), right.as_ref()) {
                    (Block::Text(left), Block::Text(right)) if left == right => Ok(Advance::Next),
                    (Block::Grid(left), Block::Grid(right))
                        if left.props == right.props
                            && left.grid == right.grid
                            && left.boundary.markers() == right.boundary.markers()
                            && left.rows.len() == right.rows.len() =>
                    {
                        Ok(Advance::Descend(Self::Rows(left.rows.iter().zip(&right.rows))))
                    }
                    _ => Err(()),
                },
            },
            Self::Rows(rows) => match rows.next() {
                None => Ok(Advance::Done),
                Some((left, right))
                    if left.props == right.props && left.boundary.markers() == right.boundary.markers() && left.cells.len() == right.cells.len() =>
                {
                    Ok(Advance::Descend(Self::Cells(left.cells.iter().zip(&right.cells))))
                }
                _ => Err(()),
            },
            Self::Cells(cells) => match cells.next() {
                None => Ok(Advance::Done),
                Some((left, right)) if left.props == right.props && left.boundary.markers() == right.boundary.markers() => {
                    let child = Self::blocks(&left.blocks, &right.blocks).ok_or(())?;
                    Ok(Advance::Descend(child))
                }
                _ => Err(()),
            },
        }
    }
}

enum Advance<'a> {
    Next,
    Descend(Compare<'a>),
    Done,
}

pub(crate) fn same_blocks(left: &Blocks, right: &Blocks) -> bool {
    let Some(mut current) = Compare::blocks(left, right) else { return false };
    // Suspend only an active ancestor, even when every cell has its own
    // version of a paragraph. Shared blocks complete without visiting children.
    let mut parents = Vec::new();
    loop {
        match current.advance() {
            Ok(Advance::Next) => {}
            Ok(Advance::Descend(child)) => parents.push(std::mem::replace(&mut current, child)),
            Ok(Advance::Done) => {
                let Some(parent) = parents.pop() else { return true };
                current = parent;
            }
            Err(()) => return false,
        }
    }
}

pub(crate) fn same_glossary(left: &[BuildingBlock], right: &[BuildingBlock]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    for (old, new) in left.iter().zip(right) {
        // Exhaustive destructuring flags newly added metadata at compile time.
        let BuildingBlock { name, gallery, category, description, guid, style, types, behaviors, blocks } = old;
        if (name, gallery, category, description, guid, style, types, behaviors)
            != (&new.name, &new.gallery, &new.category, &new.description, &new.guid, &new.style, &new.types, &new.behaviors)
            || !same_blocks(blocks, &new.blocks)
        {
            return false;
        }
    }
    true
}

fn same_map<K: Ord, V>(left: &BTreeMap<K, V>, right: &BTreeMap<K, V>, equal: impl Fn(&V, &V) -> bool) -> bool {
    std::ptr::eq(left, right) || (left.len() == right.len() && left.iter().zip(right).all(|((a, x), (b, y))| a == b && equal(x, y)))
}

pub(crate) fn same_parts(left: &BTreeMap<u32, Part>, right: &BTreeMap<u32, Part>) -> bool {
    same_map(left, right, |left, right| left.placement == right.placement && same_blocks(&left.blocks, &right.blocks))
}

pub(crate) fn same_shared<T: PartialEq>(left: &Arc<T>, right: &Arc<T>) -> bool {
    Arc::ptr_eq(left, right) || left.as_ref() == right.as_ref()
}

pub(crate) fn same_bytes(left: &BTreeMap<String, Arc<Vec<u8>>>, right: &BTreeMap<String, Arc<Vec<u8>>>) -> bool {
    same_map(left, right, |a, b| Arc::ptr_eq(a, b) || a.as_slice() == b.as_slice())
}
