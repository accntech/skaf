//! One style resolution per text run. Only the pre-fit snapshot needs path keys.
use document::{
    Block, CharProps, Document, FitState, ParaProps, Paragraph, PartKind, StoryRef,
    para::PAGE_BREAK,
    props::{DEFAULT_FONT_SIZE, VertAlign},
    section::SectionStart,
    shrink::header_footer_text_boxes,
    styles::PartSet,
};
use layout::LayoutOptions;
use std::{fmt::Write, sync::Arc};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Mode {
    Baseline,
    Adjusted,
    SizeOnly,
}

pub(super) struct Profile {
    pub state: FitState,
    pub min_size: f32,
    pub forced_break: bool,
}

struct Context<'a> {
    blocks: &'a [Arc<Block>],
    prefix: String,
    text: Option<CharProps>,
    para: Option<Arc<ParaProps>>,
}

struct BlockCursor<'a> {
    context: Context<'a>,
    next: usize,
}

impl<'a> BlockCursor<'a> {
    fn start(context: Context<'a>) -> Self {
        Self { context, next: 0 }
    }
}

enum TraversalFrame<'a> {
    Blocks(BlockCursor<'a>),
    Table { cells: Box<dyn Iterator<Item = Context<'a>> + 'a>, resume: BlockCursor<'a> },
}

impl Profile {
    pub fn read(doc: &Document, opts: &LayoutOptions, mode: Mode) -> Self {
        let forced_break = mode == Mode::Baseline
            && doc
                .sections()
                .iter()
                .skip(1)
                .any(|(_, settings)| matches!(settings.start, SectionStart::OddPage | SectionStart::EvenPage | SectionStart::NextPage));
        let mut profile = Self { state: FitState::default(), min_size: f32::INFINITY, forced_break };
        let excluded = header_footer_text_boxes(doc);
        let mut scan = |story, blocks| {
            let prefix = match (mode, story) {
                (Mode::Baseline, StoryRef::Body) => String::from("body"),
                (Mode::Baseline, StoryRef(Some(id))) => format!("part:{id}"),
                _ => String::new(),
            };
            profile.story(doc, opts, mode, story, Context { prefix, blocks, text: None, para: None });
        };
        scan(StoryRef::Body, &doc.body);
        for (&id, part) in &doc.parts {
            if excluded.contains(&id) || matches!(part.kind, PartKind::Header | PartKind::Footer | PartKind::Comment) {
                continue;
            }
            scan(StoryRef::part(id), &part.blocks);
        }
        if !profile.min_size.is_finite() {
            profile.min_size = DEFAULT_FONT_SIZE;
        }
        profile
    }

    // Keep only the parent iterator at each nesting level, even for very wide tables.
    fn story<'a>(&mut self, doc: &Document, opts: &LayoutOptions, mode: Mode, story: StoryRef, root: Context<'a>) {
        let keyed = mode == Mode::Baseline;
        let mut stack = vec![TraversalFrame::Blocks(BlockCursor::start(root))];
        while let Some(frame) = stack.pop() {
            let BlockCursor { context: mut ctx, next } = match frame {
                TraversalFrame::Blocks(cursor) => cursor,
                TraversalFrame::Table { mut cells, resume } => match cells.next() {
                    Some(cell) => {
                        stack.push(TraversalFrame::Table { cells, resume });
                        BlockCursor::start(cell)
                    }
                    None => resume,
                },
            };
            let length = ctx.prefix.len();
            let blocks = ctx.blocks;
            for (index, item) in blocks.iter().enumerate().skip(next) {
                if keyed {
                    ctx.prefix.truncate(length);
                    let _ = write!(ctx.prefix, "/{index}");
                }
                if let Some(para) = item.as_para() {
                    self.paragraph(doc, opts, mode, story, &ctx, para);
                    continue;
                }
                let Some(grid) = item.as_table() else { continue };
                let style = grid.props.style.as_deref().and_then(|key| doc.styles.table_style(key));
                let paragraph = style.as_ref().map(|s| Arc::new(s.text.paragraph.clone()));
                let width = grid.cols();
                let path = ctx.prefix.clone();
                ctx.prefix.truncate(length);
                let resume = BlockCursor { context: ctx, next: index + 1 };
                let positions = grid.rows.iter().enumerate().flat_map(|(row, line)| {
                    line.cells.iter().enumerate().scan(line.first_grid(), move |column, (c, cell)| {
                        let left = *column;
                        *column = left.saturating_add(cell.span());
                        Some((row, c, left, cell))
                    })
                });
                let cells = Box::new(positions.map(move |(row, c, left, cell)| {
                    let mut text = CharProps::default();
                    if let Some(theme) = &style {
                        let band = (theme.parts.band_size.unwrap_or_default(), theme.parts.col_band_size.unwrap_or_default());
                        text.overlay(&theme.text.run);
                        let regions = PartSet::of_cell(&grid.props.look, band, (row, grid.rows.len()), (left, cell.span(), width));
                        for region in regions.iter() {
                            text.overlay(&theme.part(region).chr);
                        }
                    }
                    let prefix = if keyed { format!("{path}/tbl/r{row}/c{c}") } else { String::new() };
                    Context { blocks: &cell.blocks, prefix, text: Some(text), para: paragraph.clone() }
                }));
                stack.push(TraversalFrame::Table { cells, resume });
                break;
            }
        }
    }

    fn paragraph(&mut self, doc: &Document, opts: &LayoutOptions, mode: Mode, story: StoryRef, ctx: &Context<'_>, p: &Paragraph) {
        let key = &ctx.prefix;
        let data = &mut self.state;
        if mode != Mode::SizeOnly {
            let fmt = doc.styles.resolve_para_in(&p.props, ctx.para.as_deref());
            self.forced_break |= story == StoryRef::Body && fmt.page_break_before;
            data.original_line_spacings.push(fmt.line_spacing);
            data.original_paragraph_spacings.extend([fmt.space_before, fmt.space_after]);
            if mode == Mode::Baseline {
                data.original_line_spacing_locations.insert(format!("{key}/line_spacing"), fmt.line_spacing);
                for (which, distance) in [("before", fmt.space_before), ("after", fmt.space_after)] {
                    data.original_paragraph_spacing_locations.insert(format!("{key}/space_{which}"), distance);
                }
            }
        }
        let deleted = opts.hides_deleted(story);
        let empty = p.runs.is_empty();
        let mark = empty.then_some((0..p.text.len(), &p.mark));
        for (i, (span, props)) in p.run_ranges().chain(mark).enumerate() {
            let resolved = doc.styles.resolve_char_in(p.props.style.as_deref(), ctx.text.as_ref(), props);
            let visible = (!resolved.hidden || opts.show_hidden) && !deleted.hides(doc, props.del);
            let text = p.text.get(span).unwrap_or_default();
            if visible && story == StoryRef::Body && text.contains(PAGE_BREAK) {
                self.forced_break = true;
            }
            if !empty && matches!(resolved.vert_align, VertAlign::Subscript | VertAlign::Superscript) {
                continue;
            }
            if mode != Mode::SizeOnly {
                data.original_font_sizes.extend([resolved.size, resolved.size_cs]);
                if mode == Mode::Baseline {
                    let run = if empty { format!("{key}/mark") } else { format!("{key}/r{i}") };
                    data.original_font_locations.insert(format!("{run}/size"), resolved.size);
                    data.original_font_locations.insert(format!("{run}/size_cs"), resolved.size_cs);
                }
            }
            if !visible {
                continue;
            }
            let mut normal = empty || text.is_empty();
            let mut complex = !empty && (resolved.rtl || resolved.cs);
            if !empty && resolved.size != resolved.size_cs {
                for c in text.chars() {
                    if resolved.uses_complex(c) {
                        complex = true
                    } else {
                        normal = true
                    }
                    if normal && complex {
                        break;
                    }
                }
            } else {
                normal = true;
            }
            if complex {
                self.min_size = self.min_size.min(resolved.size_cs);
            }
            if normal {
                self.min_size = self.min_size.min(resolved.size);
            }
        }
    }
}
