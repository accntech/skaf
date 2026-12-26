//! Match nested fields within a story. Cells have separate stacks even when a
//! surrounding field starts before a table and finishes after it.
use std::ops::ControlFlow;

use crate::{Block, Blocks, Document, InlineObject, Path, Pos, StoryRef, para::OBJ};

pub type FieldRange = FieldMatch<String>;

#[derive(Clone, Debug, PartialEq)]
pub struct FieldMatch<Instruction> {
    pub instr: Instruction,
    pub locked: bool,
    pub markers: crate::position::MarkerPositions,
    pub depth: usize,
}

impl<Instruction> std::ops::Deref for FieldMatch<Instruction> {
    type Target = crate::position::MarkerPositions;

    fn deref(&self) -> &Self::Target {
        &self.markers
    }
}

const FIELD_DEPTH_LIMIT: usize = 16;

#[derive(Clone, Copy)]
struct Mark {
    block: u32,
    offset: usize,
}

impl Mark {
    fn resolve(self, story: StoryRef, container: &[u32]) -> Pos {
        Pos::new(story, Path::at(container, self.block), self.offset)
    }
}

struct Opening<'a> {
    at: Mark,
    instruction: &'a str,
    locked: bool,
}

enum Field<'a> {
    Pair { open: Opening<'a>, close: Mark, depth: usize },
    Orphan(Mark),
}

fn visit_fields<'doc>(blocks: &'doc Blocks, route: &mut Vec<u32>, visit: &mut impl FnMut(&[u32], Field<'doc>) -> ControlFlow<()>) -> ControlFlow<()> {
    let mut openings = Vec::<Opening<'_>>::new();
    for (index, block) in blocks.iter().enumerate() {
        match block.as_ref() {
            Block::Text(para) => {
                if !para.objects.iter().any(|obj| matches!(obj, InlineObject::FieldStart { .. } | InlineObject::FieldEnd)) {
                    continue;
                }
                for (offset, object) in para.objects_with_offsets() {
                    let at = Mark { block: index as u32, offset };
                    match object {
                        InlineObject::FieldStart { instr, locked, .. } => openings.push(Opening { at, instruction: instr, locked: *locked }),
                        InlineObject::FieldEnd => {
                            let field = openings.pop().map_or(Field::Orphan(at), |open| Field::Pair { open, close: at, depth: openings.len() });
                            visit(route, field)?;
                        }
                        _ => {}
                    }
                }
            }
            Block::Grid(table) if route.len() / 3 < FIELD_DEPTH_LIMIT => {
                let parent = route.len();
                for (r, row) in table.rows.iter().enumerate() {
                    for (c, cell) in row.cells.iter().enumerate() {
                        route.extend([index as u32, r as u32, c as u32]);
                        let result = visit_fields(&cell.blocks, route, visit);
                        route.truncate(parent);
                        result?;
                    }
                }
            }
            Block::Grid(_) => {}
        }
    }
    for open in openings {
        visit(route, Field::Orphan(open.at))?;
    }
    ControlFlow::Continue(())
}

impl Document {
    fn field_stories(&self) -> impl Iterator<Item = StoryRef> + '_ {
        std::iter::once(StoryRef::Body).chain(self.parts.keys().copied().map(StoryRef::part))
    }

    pub fn field_ranges(&self, story: StoryRef) -> Vec<FieldRange> {
        self.collect_fields(story, str::to_owned)
    }

    pub fn borrowed_field_ranges(&self, story: StoryRef) -> Vec<FieldMatch<&str>> {
        self.collect_fields(story, std::convert::identity)
    }

    fn collect_fields<'doc, Instruction>(
        &'doc self,
        story: StoryRef,
        mut project: impl FnMut(&'doc str) -> Instruction,
    ) -> Vec<FieldMatch<Instruction>> {
        let mut completed = Vec::new();
        if let Some(blocks) = self.story(story) {
            let _ = visit_fields(blocks, &mut Vec::new(), &mut |container, field| {
                if let Field::Pair { open, close, depth } = field {
                    completed.push(FieldMatch {
                        instr: project(open.instruction),
                        locked: open.locked,
                        markers: crate::position::MarkerPositions { start: open.at.resolve(story, container), end: close.resolve(story, container) },
                        depth,
                    });
                }
                ControlFlow::Continue(())
            });
        }
        completed.sort_unstable_by(|a, b| a.start.cmp(&b.start));
        completed
    }

    pub fn past_field_ends(&self, p: &Pos) -> Pos {
        let mut result = p.clone();
        if let Some(para) = self.para_at(p) {
            for (off, obj) in para.objects_with_offsets() {
                if off < result.off {
                    continue;
                }
                if off != result.off || !matches!(obj, InlineObject::FieldEnd) {
                    break;
                }
                result.off += OBJ.len_utf8();
            }
        }
        result
    }

    pub fn has_unbalanced_field_ranges(&self) -> bool {
        self.field_stories().filter_map(|story| self.story(story)).any(|blocks| {
            visit_fields(blocks, &mut Vec::new(), &mut |_, field| match field {
                Field::Pair { .. } => ControlFlow::Continue(()),
                Field::Orphan(_) => ControlFlow::Break(()),
            })
            .is_break()
        })
    }

    pub fn balance_field_ranges(&mut self) -> usize {
        let mut count = 0;
        for story in self.field_stories().collect::<Vec<_>>() {
            let Some(blocks) = self.story(story) else { continue };
            let mut markers = Vec::new();
            let _ = visit_fields(blocks, &mut Vec::new(), &mut |container, field| {
                if let Field::Orphan(mark) = field {
                    markers.push(mark.resolve(story, container));
                }
                ControlFlow::Continue(())
            });
            markers.sort_unstable_by(|a, b| a.path.cmp(&b.path).then_with(|| a.off.cmp(&b.off)));
            for group in markers.chunk_by(|a, b| a.path == b.path) {
                if let Ok(para) = self.para_mut(story, &group[0].path) {
                    count += para.remove_object_markers(group.iter().map(|marker| marker.off));
                }
            }
        }
        count
    }
}
