use super::{Arc, Block, Blocks, DocError, Document, Paragraph, Path, Pos, Result, StoryRef, Table, para, visit_blocks};

impl Document {
    pub fn container(&self, story: StoryRef, path: &Path) -> Option<&Blocks> {
        let mut blocks = self.story(story)?;
        let (layers, leftover) = path.parent().as_chunks::<3>();
        if !leftover.is_empty() {
            return None;
        }
        crate::work::steps(1);
        for &[table, row, cell] in layers {
            crate::work::steps(1);
            let table = blocks.get(table as usize)?.as_table()?;
            blocks = &table.rows.get(row as usize)?.cells.get(cell as usize)?.blocks;
        }
        Some(blocks)
    }

    pub fn container_mut(&mut self, story: StoryRef, path: &Path) -> Result<&mut Blocks> {
        let (layers, leftover) = path.parent().as_chunks::<3>();
        let bad = || DocError::BadPath(path.to_string());
        if !leftover.is_empty() {
            return Err(bad());
        }
        if self.story(story).is_none() {
            return Err(DocError::BadStory(story));
        }
        // Check all indexes before copying any table on a rejected mutation.
        self.container(story, path).ok_or_else(bad)?;
        let mut blocks = self.story_mut(story)?;
        for &[tables, rows, cells] in layers {
            let table = &mut blocks[tables as usize];
            let Block::Grid(content) = Arc::make_mut(table) else { return Err(bad()) };
            blocks = &mut content.rows[rows as usize].cells[cells as usize].blocks;
        }
        Ok(blocks)
    }

    pub fn block(&self, story: StoryRef, path: &Path) -> Option<&Block> {
        let slot = self.container(story, path)?.get(path.last())?;
        Some(slot)
    }

    pub fn para(&self, story: StoryRef, path: &Path) -> Option<&Paragraph> {
        match self.block(story, path)? {
            Block::Text(paragraph) => Some(paragraph),
            Block::Grid(_) => None,
        }
    }

    pub fn para_at(&self, position: &Pos) -> Option<&Paragraph> {
        let crate::position::ParagraphAddress { story, path } = &position.paragraph;
        self.para(*story, path)
    }

    pub fn para_mut(&mut self, story: StoryRef, path: &Path) -> Result<&mut Paragraph> {
        let block = self.container_mut(story, path)?.get_mut(path.last()).ok_or_else(|| DocError::BadPath(path.to_string()))?;
        if block.as_para().is_none() {
            return Err(DocError::BadPath(path.to_string()));
        }
        match Arc::make_mut(block) {
            Block::Text(para) => Ok(para),
            _ => Err(DocError::BadPath(path.to_string())),
        }
    }

    pub fn table(&self, story: StoryRef, path: &Path) -> Option<&Table> {
        if let Some(Block::Grid(table)) = self.block(story, path) { Some(table) } else { None }
    }

    pub fn table_mut(&mut self, story: StoryRef, path: &Path) -> Result<&mut Table> {
        let block = self.container_mut(story, path)?.get_mut(path.last()).ok_or_else(|| DocError::BadPath(path.to_string()))?;
        if block.as_table().is_none() {
            return Err(DocError::BadPath(path.to_string()));
        }
        match Arc::make_mut(block) {
            Block::Grid(table) => Ok(table),
            _ => Err(DocError::BadPath(path.to_string())),
        }
    }

    pub(super) fn scan_story<'doc, R>(
        &'doc self,
        story: StoryRef,
        reverse: bool,
        bound: Option<&[u32]>,
        mut visit: impl FnMut(&[u32], &'doc Paragraph) -> Option<R>,
    ) -> Option<R> {
        let mut route = Vec::new();
        visit_blocks(self.story(story)?, &mut route, 0, reverse, bound, &mut visit)
    }

    /// Stop at the first matching paragraph, including those inside tables.
    pub fn any_paragraph(&self, story: StoryRef, mut test: impl FnMut(&Paragraph) -> bool) -> bool {
        self.scan_story(story, false, None, |_, para| test(para).then_some(())).is_some()
    }

    /// Find an editable paragraph at or after a top-level block, descending
    /// into tables without allocating paths for the rest of the story.
    pub fn first_paragraph_from(&self, story: StoryRef, block: u32) -> Option<Path> {
        self.scan_story(story, false, Some(&[block]), |route, _| Some(Path(route.to_vec())))
    }

    /// Walk one story in reading order. The path is borrowed only for the
    /// callback so callers can retain just the positions they need.
    pub fn visit_paragraphs(&self, story: StoryRef, mut visit: impl FnMut(&[u32], &Paragraph)) {
        self.scan_story(story, false, None, |route, p| {
            visit(route, p);
            None::<()>
        });
    }

    pub fn para_paths(&self, story: StoryRef) -> Vec<Path> {
        let mut paths = Vec::new();
        self.visit_paragraphs(story, |route, _| paths.push(Path(route.to_vec())));
        paths
    }

    pub fn start_of(&self, story: StoryRef) -> Pos {
        self.scan_story(story, false, None, |path, _| Some(Pos::new(story, Path(path.to_vec()), 0)))
            .unwrap_or_else(|| Pos::new(story, Path::top(0), 0))
    }

    pub fn end_of(&self, story: StoryRef) -> Pos {
        self.scan_story(story, true, None, |path, paragraph| Some(Pos::new(story, Path(path.to_vec()), paragraph.len())))
            .unwrap_or_else(|| Pos::new(story, Path::top(0), 0))
    }

    /// Last paragraph in the requested cell, including descendants of nested tables.
    pub fn last_in_cell(&self, story: StoryRef, table: &Path, row: usize, column: usize) -> Option<Pos> {
        let blocks = &self.table(story, table)?.rows.get(row)?.cells.get(column)?.blocks;
        let mut route = table.0.clone();
        route.extend([u32::try_from(row).ok()?, u32::try_from(column).ok()?]);
        visit_blocks(blocks, &mut route, table.depth() + 1, true, None, &mut |path, paragraph| {
            Some(Pos::new(story, Path(path.to_vec()), paragraph.len()))
        })
    }

    pub fn text_box_anchor(&self, id: u32) -> Option<Pos> {
        let parts = self.parts.keys().copied().filter(|&part| part != id);
        for story in std::iter::once(StoryRef::Body).chain(parts.map(StoryRef::part)) {
            let anchor = self.scan_story(story, false, None, |path, paragraph| {
                #[cfg(any(test, feature = "test-support"))]
                crate::work::text_box_anchor_visit();
                let (offset, _) = paragraph.objects_with_offsets().find(|(_, object)| object.text_boxes().contains(&id))?;
                Some(Pos::new(story, Path(path.to_vec()), offset + para::OBJ.len_utf8()))
            });
            if anchor.is_some() {
                return anchor;
            }
        }
        None
    }

    fn neighbor(&self, story: StoryRef, path: &Path, reverse: bool) -> Option<Path> {
        if path.0.is_empty() || path.depth() > crate::PARA_WALK_DEPTH {
            return None;
        }
        self.para(story, path)?;
        self.scan_story(story, reverse, Some(&path.0), |candidate, _| (candidate != path.0).then(|| Path(candidate.to_vec())))
    }

    pub fn next_para(&self, story: StoryRef, path: &Path) -> Option<Path> {
        self.neighbor(story, path, false)
    }

    pub fn prev_para(&self, story: StoryRef, path: &Path) -> Option<Path> {
        self.neighbor(story, path, true)
    }

    pub fn clamp(&self, requested: &Pos) -> Pos {
        if let Some(paragraph) = self.para_at(requested) {
            return Pos::new(requested.story, requested.path.clone(), paragraph.clamp(requested.off));
        }
        let story = if self.story(requested.story).is_some() { requested.story } else { StoryRef::Body };
        let visit = |path: &[u32], paragraph: &Paragraph| Some(Pos::new(story, Path(path.to_vec()), paragraph.clamp(requested.off)));
        self.scan_story(story, true, Some(&requested.path.0), visit)
            .or_else(|| self.scan_story(story, false, None, visit))
            .unwrap_or_else(|| Pos::new(story, Path::top(0), 0))
    }
}
