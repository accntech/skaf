// Compiled in both directions with the schema aliases in transfer.rs.
#[derive(Default)]
pub(super) struct Transfer {
    buf: Scratch,
    inherits_kashida: bool,
    graphics: HashMap<*const src::graphic::Graphic, Arc<dst::graphic::Graphic>>,
}

impl Transfer {
    fn item(&mut self, item: &src::InlineObject) -> Result<dst::InlineObject> {
        use dst::InlineObject as Out;
        use src::InlineObject as In;
        let buf = &mut self.buf;
        match item {
            In::Graphic { w, h, alt, float, graphic } => {
                // All source drawings exist before the walk. A previous paragraph
                // can drop the penultimate reference, so always check the cache first.
                let id = Arc::as_ptr(graphic);
                let graphic = if let Some(converted) = self.graphics.get(&id) {
                    converted.clone()
                } else {
                    let converted = Arc::new(buf.map::<dst::graphic::Graphic>(graphic.as_ref())?);
                    if Arc::strong_count(graphic) > 1 {
                        self.graphics.insert(id, converted.clone());
                    }
                    converted
                };
                Ok(Out::Graphic { graphic, w: point(*w), h: point(*h), alt: alt.clone(), float: buf.map(float)? })
            }
            In::Image { w, h, media, alt, float, crop, fx, ole } => Ok(Out::Image {
                w: point(*w),
                h: point(*h),
                media: media.clone(),
                alt: alt.clone(),
                crop: crop.map(point),
                fx: buf.map(fx)?,
                float: buf.map(float)?,
                ole: buf.map(ole)?,
            }),
            In::Group { w, h, ch_w, ch_h, float, children, canvas } => {
                let mut flat = Vec::new();
                self.members(children, (0., 0.), (1., 1.), 0, &mut flat)?;
                Ok(Out::Group {
                    w: point(*w),
                    h: point(*h),
                    ch_w: point(*ch_w),
                    ch_h: point(*ch_h),
                    float: self.buf.map(float)?,
                    children: flat,
                    canvas: self.buf.map(canvas)?,
                })
            }
            _ => buf.map(item),
        }
    }

    fn members(
        &mut self,
        members: &[src::para::GroupChild],
        origin: (f32, f32),
        scale: (f32, f32),
        level: usize,
        out: &mut Vec<dst::para::GroupChild>,
    ) -> Result<()> {
        if level > 32 {
            return Err(DocxError::Limit("Drawing groups are nested too deeply".into()));
        }
        for member in members {
            let x = point(origin.0 + member.x * scale.0);
            let y = point(origin.1 + member.y * scale.1);
            if let src::InlineObject::Group { w, h, children, .. } = &member.obj {
                let size = (point(*w * scale.0), point(*h * scale.1));
                let next = member.obj.group_scale(size.0, size.1);
                self.members(children, (x, y), next, level + 1, out)?;
                continue;
            }
            if out.len() >= dst::para::MAX_GROUP_CHILDREN {
                return Err(DocxError::Limit("Too many objects in one drawing group".into()));
            }
            let mut obj = self.item(&member.obj)?;
            if level > 0
                && let Some((w, h, _)) = obj.frame()
            {
                obj.set_size(point(w * scale.0), point(h * scale.1));
            }
            out.push(group_child(x, y, obj));
        }
        Ok(())
    }

    fn para(&mut self, p: &src::Paragraph, (text, mut runs): (String, Vec<src::Run>)) -> Result<dst::Paragraph> {
        use src::props::LineSpacing::*;
        let mut props = p.props.clone();
        finite_only([
            &mut props.indent_left,
            &mut props.indent_right,
            &mut props.indent_first,
            &mut props.indent_left_chars,
            &mut props.indent_right_chars,
            &mut props.indent_first_chars,
            &mut props.space_before,
            &mut props.space_after,
            &mut props.space_before_lines,
            &mut props.space_after_lines,
            &mut props.drop_cap_distance,
        ]);
        for run in &mut runs {
            clean_run(&mut run.props);
        }
        // Word uses the same token for ordinary justification and explicitly
        // cancelling a style's Kashida setting. Keep overrides when they matter.
        if !self.inherits_kashida && props.kashida == Some(src::props::Kashida::None) {
            props.kashida = None;
        }
        if let Some(Multiple(value) | Physical { length: value, .. }) = &mut props.line_spacing
            && !value.is_finite()
        {
            *value = 0.;
        }
        let mut objects = Vec::with_capacity(p.objects.len());
        for item in &p.objects {
            objects.push(self.item(item)?);
        }
        Ok(dst::Paragraph {
            text,
            props,
            runs,
            objects,
            mark: copy_mark(&p.mark),
            section: p.section.as_ref().map(|s| self.buf.map(s)).transpose()?,
            rev: p.rev,
        })
    }

    fn blocks(&mut self, items: src::Blocks, depth: usize) -> Result<dst::Blocks> {
        let mut blocks = Vec::with_capacity(items.len());
        for mut block in items {
            // An imported block normally has a single owner. Transfer its text and runs
            // without cloning. The export path only borrows editor state.
            let moved = match Arc::get_mut(&mut block) {
                Some(src::Block::Text(p)) => Some((std::mem::take(&mut p.text), std::mem::take(&mut p.runs))),
                _ => None,
            };
            let next = match block.as_ref() {
                src::Block::Text(p) => dst::Block::Text(self.para(p, moved.unwrap_or_else(|| (p.text.clone(), p.runs.clone())))?),
                src::Block::Grid(t) => {
                    // Each nested table consumes at least three XML levels (table, row, cell).
                    // Accept the full input range allowed by the reader.
                    if depth >= skaf_docs_xml::Limits::default().max_depth / 3 {
                        return Err(DocxError::Limit("Tables are nested too deeply".into()));
                    }
                    let mut rows = Vec::with_capacity(t.rows.len());
                    for r in &t.rows {
                        let mut cells = Vec::with_capacity(r.cells.len());
                        for c in &r.cells {
                            cells.push(dst::Cell {
                                props: self.buf.map(&c.props)?,
                                blocks: self.blocks(c.blocks.clone(), depth + 1)?,
                                boundary: (self.buf.map::<dst::control::ControlWrap>(c.boundary.markers())?).into(),
                            });
                        }
                        rows.push(dst::Row {
                            props: self.buf.map(&r.props)?,
                            cells,
                            boundary: (self.buf.map::<dst::control::ControlWrap>(r.boundary.markers())?).into(),
                        });
                    }
                    dst::Block::Grid(dst::Table {
                        props: self.buf.map(&t.props)?,
                        grid: t.grid.clone(),
                        rows,
                        boundary: (self.buf.map::<dst::control::ControlWrap>(t.boundary.markers())?).into(),
                    })
                }
            };
            blocks.push(Arc::new(next));
        }
        Ok(blocks)
    }

    fn separators(&mut self, data: &src::NoteSeparators) -> Result<dst::NoteSeparators> {
        let mut optional = |story: &Option<src::Blocks>| story.as_ref().map(|b| self.blocks(b.clone(), 0)).transpose();
        Ok(dst::NoteSeparators {
            separator: optional(&data.separator)?,
            continuation_separator: optional(&data.continuation_separator)?,
            continuation_notice: optional(&data.continuation_notice)?,
        })
    }

    pub(super) fn document(&mut self, source: &src::Document, body: src::Blocks) -> Result<dst::Document> {
        let mut doc = dst::Document::new();
        self.inherits_kashida = source.styles.default_para.kashida.is_some() || source.styles.styles.iter().any(|s| s.para.kashida.is_some());
        doc.body = self.blocks(body, 0)?;
        for (id, part) in &source.parts {
            let kind = self.buf.map(&part.kind)?;
            let placement = self.buf.map(&part.body)?;
            let blocks = self.blocks(part.blocks.clone(), 0)?;
            doc.parts.insert(*id, dst::Part::new(kind, blocks, placement));
        }
        doc.footnote_separators = self.separators(&source.footnote_separators)?;
        doc.endnote_separators = self.separators(&source.endnote_separators)?;
        for entry in &source.glossary {
            doc.glossary.push(dst::BuildingBlock {
                name: entry.name.clone(),
                category: entry.category.clone(),
                gallery: entry.gallery.clone(),
                style: entry.style.clone(),
                description: entry.description.clone(),
                guid: entry.guid.clone(),
                types: entry.types.clone(),
                behaviors: entry.behaviors.clone(),
                blocks: self.blocks(entry.blocks.clone(), 0)?,
            });
        }
        let mut styles: dst::StyleSheet = self.buf.map(&source.styles)?;
        for style in &mut styles.styles {
            let para = style.para.fmt_change.take();
            let chr = style.chr.fmt_change.take();
            style.para_change = style.para_change.take().or(para);
            style.chr_change = style.chr_change.take().or(chr);
        }
        doc.styles = Arc::new(styles);
        doc.numbering = self.buf.map(&source.numbering)?;
        // A complete mask and an absent mask both mean every level is present.
        for list in &mut Arc::make_mut(&mut doc.numbering).abstracts {
            if list.explicit_levels == Some([true; 9]) && list.levels.len() == 9 {
                list.explicit_levels = None;
            }
        }
        doc.skipped_parts.clone_from(&source.skipped_parts);
        doc.last_section = self.buf.map(&source.last_section)?;
        doc.settings = self.buf.map(&source.settings)?;
        // Omission selects legacy layout. Serde's default for a new document is different.
        doc.settings.compat_mode = source.settings.compat_mode;
        doc.core = self.buf.map(&source.core)?;
        doc.sources = self.buf.map(&source.sources)?;
        doc.custom_props = self.buf.map(&source.custom_props)?;
        doc.comments = self.buf.map(&source.comments)?;
        doc.revisions = self.buf.map(&source.revisions)?;
        let pictures = &source.missing_pictures;
        for report in &pictures.list {
            doc.missing_pictures.push(self.buf.map(report)?);
        }
        doc.missing_pictures.total = pictures.total;
        doc.missing_pictures.truncated = pictures.truncated;
        doc.missing_pictures.main.clone_from(&pictures.main);
        doc.missing_pictures.part_names.clone_from(&pictures.part_names);
        doc.missing_pictures.media_parts.clone_from(&pictures.media_parts);
        Ok(doc)
    }
}
