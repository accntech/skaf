use super::*;

impl Document {
    /// Snapshot the selected blocks along with any objects they refer to.
    pub fn copy_range(&self, a: &Pos, b: &Pos) -> Fragment {
        self.fragment_of(self.copy_blocks(a, b))
    }

    pub fn with_link_marks(&self, mut fragment: Fragment) -> Fragment {
        let mut visited = BTreeSet::new();
        for (&id, part) in &fragment.parts {
            for target in Some(id).into_iter().chain(part.body.next) {
                if visited.insert(target)
                    && let Some(stamp) = link_mark(self, target)
                {
                    fragment.link_marks.insert(target, stamp);
                }
            }
        }
        for (&owner, source) in &self.parts {
            let Some(next) = source.body.next else { continue };
            if source.kind != PartKind::TextBox || fragment.parts.contains_key(&owner) || !fragment.parts.contains_key(&next) {
                continue;
            }
            if let std::collections::btree_map::Entry::Vacant(entry) = fragment.link_in.entry(next)
                && let Some(stamp) = link_mark(self, owner)
            {
                entry.insert((owner, stamp));
            }
        }
        fragment
    }

    pub fn copy_block(&self, story: crate::StoryRef, path: &Path) -> Option<Fragment> {
        let block = self.block(story, path)?.clone();
        Some(self.fragment_of(vec![block]))
    }

    pub fn copy_table_cells(&self, story: crate::StoryRef, path: &Path, rows: (usize, usize), cols: (usize, usize)) -> Option<Fragment> {
        self.table(story, path)?.copy_nonempty(rows, cols).map(|selected| self.fragment_of(vec![Block::Grid(selected)]))
    }

    fn fragment_of(&self, mut blocks: Vec<Block>) -> Fragment {
        crate::control::balance_blocks(&mut blocks);
        let fragment = self.fragment_from_blocks(blocks);
        self.with_link_marks(fragment)
    }

    /// Outermost table completely covered by a selection across its cells.
    pub fn whole_table(&self, a: &Pos, b: &Pos) -> Option<Path> {
        let Selected { start, end } = Selected::sorted(a, b);
        if start.story != end.story || start.off != 0 || start.path.parent() == end.path.parent() {
            return None;
        }
        if end.off < self.para_at(end)?.len() {
            return None;
        }
        let common = shared_container(&start.path, &end.path);
        for length in (1..=common + 1).step_by(3) {
            let prefix = start.path.0.get(..length)?;
            if !end.path.0.starts_with(prefix) {
                return None;
            }
            let table = Path(prefix.to_vec());
            let block = self.block(start.story, &table)?;
            block.as_table()?;
            let mut address = table.0.clone();
            let first = edge_para_in_block(block, &mut address, table.depth(), false);
            address.truncate(prefix.len());
            if first.as_ref() == Some(&start.path) && edge_para_in_block(block, &mut address, table.depth(), true).as_ref() == Some(&end.path) {
                return Some(table);
            }
        }
        None
    }

    pub fn body_fragment(&self) -> Fragment {
        self.fragment_from_blocks(self.body.iter().map(|b| b.as_ref().clone()).collect())
    }

    pub(super) fn fragment_from_blocks(&self, blocks: Vec<Block>) -> Fragment {
        let stories = self.text_box_parts(&blocks);
        let media = self.media_for_fragment(&blocks, &stories);
        Fragment::new(blocks, stories, media)
    }
}
