//! Move only resources that are actually referenced. A repeated source key
//! always resolves to the same destination media, even inside cell drawings.
use super::*;
use skaf_docs_model::{Table, graphic::GraphicItem};

pub(super) fn adopt_media_key(
    doc: &mut Document,
    source: &mut BTreeMap<String, Arc<Vec<u8>>>,
    names: &mut BTreeMap<String, String>,
    name: &str,
) -> Option<String> {
    if let Some(saved) = names.get(name) {
        return Some(saved.to_owned());
    }
    let blob = source.remove(name)?;
    let kind = name.rsplit_once('.').map_or("bin", |(_, suffix)| suffix);
    let alias = doc.add_media(Arc::unwrap_or_clone(blob), kind);
    names.insert(name.into(), alias.clone());
    Some(alias)
}
type Rename<'a> = dyn FnMut(&str) -> Option<String> + 'a;

fn update(name: &mut String, resolve: &mut Rename) -> bool {
    let Some(dest) = resolve(name).filter(|value| value != name) else { return false };
    *name = dest;
    true
}

pub(in crate::cmd::tools) fn remap_object_media(item: &mut InlineObject, resolve: &mut Rename) -> bool {
    let mut dirty = false;
    let mut pending = vec![item];
    while let Some(next) = pending.pop() {
        match next {
            InlineObject::Group { children, .. } => pending.extend(children.iter_mut().map(|child| &mut child.obj)),
            InlineObject::Image { media, .. } => dirty |= update(media, resolve),
            InlineObject::Graphic { graphic, .. } => {
                // Check each mapping once. A shared drawing remains shared
                // when all keys already refer to their destination.
                for i in 0..graphic.items.len() {
                    let GraphicItem::Image { media, .. } = &graphic.items[i] else { continue };
                    if let Some(alias) = resolve(media).filter(|value| value != media)
                        && let GraphicItem::Image { media, .. } = &mut Arc::make_mut(graphic).items[i]
                    {
                        *media = alias;
                        dirty = true;
                    }
                }
            }
            _ => (),
        }
    }
    dirty
}

fn edit_tree<S: ?Sized>(
    start: &mut Block,
    mut paragraph: impl FnMut(&mut Paragraph, &mut S),
    mut cell: impl FnMut(&mut skaf_docs_model::Cell, &mut S),
    map: &mut S,
) {
    let mut visit = vec![start];
    while let Some(block) = visit.pop() {
        match block {
            Block::Text(p) => paragraph(p, map),
            Block::Grid(grid) => {
                for entry in grid.rows.iter_mut().flat_map(|r| &mut r.cells) {
                    cell(entry, map);
                    visit.extend(entry.blocks.iter_mut().map(Arc::make_mut));
                }
            }
        }
    }
}

pub(super) fn remap_block_media(start: &mut Block, map: &mut Rename) {
    edit_tree::<Rename>(
        start,
        |p, rename| {
            let mut modified = false;
            for obj in &mut p.objects {
                modified |= remap_object_media(obj, rename);
            }
            if modified {
                p.touch();
            }
        },
        |cell, rename| {
            if let Some(pic) = &mut cell.props.picture {
                update(&mut pic.media, rename);
            }
        },
        map,
    );
}

pub(super) fn mark_block_mut(block: &mut Block, apply: &dyn Fn(&mut CharProps)) {
    edit_tree(
        block,
        |p, _| {
            apply(&mut p.mark);
            let _ = p.format(0, p.len(), apply);
            p.touch();
        },
        |_, _| {},
        &mut (),
    );
}
pub(super) fn mark_block(source: &Block, apply: &dyn Fn(&mut CharProps)) -> Block {
    let mut copy = source.clone();
    mark_block_mut(&mut copy, apply);
    copy
}

pub(super) fn table_media_keys(grid: &Table) -> Vec<&str> {
    enum Entry<'a> {
        Grid(&'a Table),
        Block(&'a Block),
        Shape(&'a InlineObject),
        Image(&'a str),
    }
    let mut pending = vec![Entry::Grid(grid)];
    let mut result = Vec::new();
    while let Some(item) = pending.pop() {
        match item {
            Entry::Image(key) => result.push(key),
            Entry::Grid(grid) | Entry::Block(Block::Grid(grid)) => {
                for cell in grid.rows.iter().flat_map(|row| &row.cells).rev() {
                    pending.extend(cell.blocks.iter().rev().map(|b| Entry::Block(b)));
                    if let Some(pic) = &cell.props.picture {
                        pending.push(Entry::Image(&pic.media));
                    }
                }
            }
            Entry::Block(Block::Text(p)) => pending.extend(p.objects.iter().rev().map(Entry::Shape)),
            Entry::Shape(shape) => match shape {
                InlineObject::Group { children, .. } => pending.extend(children.iter().rev().map(|item| Entry::Shape(&item.obj))),
                InlineObject::Image { media, .. } => result.push(media.as_str()),
                InlineObject::Graphic { graphic, .. } => result.extend(graphic.items.iter().filter_map(|obj| match obj {
                    GraphicItem::Image { media, .. } => Some(media.as_str()),
                    _ => None,
                })),
                _ => (),
            },
        }
    }
    result
}

fn append_text(buffer: &mut String, node: &Block, depth: usize) {
    match node {
        Block::Text(para) => buffer.push_str(&para.plain_text()),
        Block::Grid(grid) if depth < skaf_docs_model::table::MAX_TABLE_DEPTH => {
            let blocks = grid.rows.iter().flat_map(|row| &row.cells).flat_map(|cell| &cell.blocks);
            for (index, child) in blocks.enumerate() {
                if index != 0 {
                    buffer.push('\t');
                }
                append_text(buffer, child, depth + 1);
            }
        }
        Block::Grid(_) => (),
    }
}
pub(super) fn block_text(node: &Block, depth: usize) -> String {
    let mut buffer = String::new();
    append_text(&mut buffer, node, depth);
    buffer
}
pub(super) fn part_text(part: &skaf_docs_model::Part) -> String {
    let mut out = String::new();
    for (index, block) in part.blocks.iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        append_text(&mut out, block, 0);
    }
    out
}
