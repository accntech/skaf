use crate::records::RUN_TEXT_BUDGET;
use crate::{
    CODE_STYLE, Cell, Dropped, FBlock, FComment, FTable, Flow, Fmt, Inline, Kind, ListInfo, MAX_DEPTH, MAX_FONT_NAME, MAX_GROUP_DEPTH, MAX_LINK,
    MAX_TABLE_CELLS, MONO_FONT, Para, RUBY_BASE_SIZE, RevMark, TableExtra, clean_text, continues_list, dropped, flatten_tables, odf_object,
    ranged_anchors, ruby_object,
};
use document_reader::{
    Block, Blocks, CharProps, Document, ParaProps, Paragraph, PartKind, Revision, RevisionKind, Rgb, SectionProps, Table,
    connector::{MAX_SITE, ShapeExtra},
    free_id,
    graphic::{Graphic, GraphicKind},
    numbering::{AbstractNum, Level, ListKind, Num, levels_for},
    para::{Float, GroupChild, InlineObject, MAX_GROUP_CHILDREN, NoteKind, OBJ, ShapeKind, Wrap},
    para_block,
    props::{Border, BorderStyle, Borders, CellPicture, CellProps, HeightRule, NumRef, PropChange, TextColor, Underline, VMerge, VertAlign},
    section::NumFormat,
    styles::{Style, StyleKind},
    table::{MAX_COLS, MAX_ROWS},
};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

fn name(value: Option<&str>, limit: usize) -> Option<String> {
    let value = value?;
    if value.is_empty() || value.len() > limit {
        return None;
    }
    let cleaned = clean_text(value);
    (!cleaned.is_empty()).then_some(cleaned)
}

fn within(value: Option<f32>, low: f32, high: f32) -> Option<f32> {
    value.filter(|v| v.is_finite()).map(|v| v.clamp(low, high))
}

fn positive(value: Option<f32>, max: f32) -> Option<f32> {
    value.filter(|v| v.is_finite() && *v > 0.).map(|v| v.min(max))
}

pub fn char_props(format: &Fmt) -> CharProps {
    let mut props = CharProps {
        font: if format.code { Some(MONO_FONT.into()) } else { name(format.font.as_deref(), MAX_FONT_NAME) },
        link: format.link.as_deref().filter(|link| !link.is_empty() && link.len() <= MAX_LINK).map(str::to_owned),
        size: format.size.filter(|value| (1. ..=1638.).contains(value)),
        color: format.color.map(TextColor::explicit),
        shading: format.background,
        highlight: format.highlight,
        bold: format.bold.then_some(true),
        italic: format.italic.then_some(true),
        strike: format.strike.then_some(true),
        underline: format.underline.then_some(Underline::Single),
        vert_align: match (format.sup, format.sub) {
            (true, _) => Some(VertAlign::Superscript),
            (false, true) => Some(VertAlign::Subscript),
            _ => None,
        },
        ..CharProps::default()
    };
    let Some(extra) = format.extra.as_deref() else { return props };
    props.bold = props.bold.or(extra.bold.filter(|value| !value));
    props.italic = props.italic.or(extra.italic.filter(|value| !value));
    props.strike = props.strike.or(extra.strike.filter(|value| !value));
    props.double_strike = if extra.double_strike == Some(true) {
        props.strike = None;
        Some(true)
    } else if props.strike == Some(false) {
        Some(false)
    } else {
        None
    };
    props.underline = if format.underline {
        props.underline_color = extra.underline_color;
        extra.underline.or(props.underline)
    } else {
        extra.underline.filter(|underline| *underline == Underline::None)
    };
    props.style = name(extra.style.as_deref(), MAX_FONT_NAME);
    props.caps = extra.caps;
    props.small_caps = extra.small_caps;
    props.hidden = extra.hidden;
    props.spacing = within(extra.spacing, -1584., 1584.);
    props.position = within(extra.position, -1584., 1584.);
    props.kern = within(extra.kern, 0., 1638.);
    props.scale = within(extra.scale, 1., 600.);
    props.emphasis = extra.emphasis;
    props.outline = extra.outline;
    props.shadow = extra.shadow;
    props.emboss = extra.emboss;
    props.engrave = extra.engrave;
    props.border = extra.border.filter(Border::is_visible).map(|mut border| {
        border.metrics.width = border.metrics.width.clamp(0., 12.);
        border.metrics.space = within(Some(border.metrics.space), 0., 31.).unwrap_or_default();
        border
    });
    props.font_cs = name(extra.font_cs.as_deref(), MAX_FONT_NAME);
    props.font_ea = name(extra.font_ea.as_deref(), MAX_FONT_NAME);
    props.lang = name(extra.lang.as_deref(), 64);
    props.lang_bidi = name(extra.lang_bidi.as_deref(), 64);
    props.lang_ea = name(extra.lang_ea.as_deref(), 64);
    props.size_cs = within(extra.size_cs, 1., 1638.);
    props.bold_cs = extra.bold_cs;
    props.italic_cs = extra.italic_cs;
    props
}

fn paragraph_props(input: &Para, num: Option<u32>) -> ParaProps {
    let style = match input.kind {
        Kind::Heading(level) => Some(format!("Heading{}", level.clamp(1, 6))),
        Kind::Title => Some("Title".into()),
        Kind::Quote => Some("Quote".into()),
        Kind::Code => Some(CODE_STYLE.into()),
        _ if num.is_some() && input.list.is_some() => Some("ListParagraph".into()),
        _ => None,
    };
    let space = input.spacing;
    let mut props = ParaProps {
        style,
        numbering: input.list.zip(num).map(|(list, num)| NumRef::new(num, list.level.min(8))),
        list_item: input.item.filter(|_| input.list.is_none()).map(|level| level.min(8)),
        align: input.align,
        borders: if input.kind == Kind::Rule {
            Some(Borders {
                outer: [
                    None,
                    None,
                    Some(Border { style: BorderStyle::Single, color: Some(Rgb(160, 160, 160)), metrics: From::from((0.75, 1.)) }),
                    None,
                ],
                ..Default::default()
            })
        } else {
            input.borders
        },
        page_break_before: input.page_break.then_some(true),
        keep_next: input.keep_next.then_some(true),
        bidi: input.rtl.then_some(true),
        space_before: space.before,
        space_after: space.after,
        space_before_auto: space.before_auto.then_some(true),
        space_after_auto: space.after_auto.then_some(true),
        line_spacing: space.line,
        indent_left: space.left,
        indent_right: space.right,
        indent_first: space.first,
        ..ParaProps::default()
    };
    if let Some(extra) = input.extra.as_deref() {
        if extra.style.is_some() {
            props.style.clone_from(&extra.style);
        }
        props.contextual_spacing = extra.contextual_spacing;
        props.bidi = props.bidi.or(extra.bidi.filter(|flag| *flag));
        props.shading = extra.shading;
        props.keep_lines = extra.keep_lines;
        props.widow_control = extra.widow_control;
        props.suppress_hyphens = extra.suppress_hyphens;
        props.outline_level = extra.outline_level.map(|level| level.min(8));
        if let Some(lines) = extra.drop_cap.filter(|lines| *lines > 1) {
            props.drop_cap = Some(lines.min(10));
            props.drop_cap_distance = within(extra.drop_cap_distance, 0., 1584.);
        }
        props.tabs = extra.tabs.as_ref().map(|tabs| {
            tabs.iter()
                .filter_map(|tab| {
                    let pos = within(Some(tab.pos), -1584., 1584.)?;
                    Some(document_reader::props::TabStop { pos, ..*tab })
                })
                .take(64)
                .collect()
        });
    }
    props
}

pub fn to_doc(flow: &Flow) -> Document {
    to_doc_in(flow, SectionProps::default())
}

pub fn to_doc_in(flow: &Flow, section: SectionProps) -> Document {
    let mut document = Document::new();
    document.last_section = section;
    document.body = part_blocks(&mut document, &flow.blocks);
    document.core.title.clone_from(&flow.meta.title);
    document.core.creator.clone_from(&flow.meta.author);
    document.core.subject.clone_from(&flow.meta.subject);
    document.core.keywords.clone_from(&flow.meta.keywords);
    document.core.description.clone_from(&flow.meta.description);
    document.core.created.clone_from(&flow.meta.created);
    document.ensure_nonempty();
    document
}

pub fn part_blocks(doc: &mut Document, blocks: &[FBlock]) -> Blocks {
    let mut builder = DocumentBuilder::new(doc, blocks);
    let mut output = builder.convert(blocks, 0);
    builder.connect_text_boxes();
    if output.is_empty() {
        output.push(para_block(Paragraph::new()));
    }
    output
}

struct DocumentBuilder<'a> {
    doc: &'a mut Document,
    revisions: HashMap<(RevisionKind, RevMark), u32>,
    comments: HashMap<u32, u32>,
    list_ids: HashMap<u32, u32>,
    range_names: HashSet<String>,
    anchors: HashSet<String>,
    closed: HashSet<String>,
    box_names: HashMap<String, u32>,
    box_edges: Vec<(u32, String)>,
    media_keys: HashMap<(usize, String), String>,
    top_tables: usize,
    cell_count: usize,
    run_bytes: usize,
}

impl<'a> DocumentBuilder<'a> {
    fn new(doc: &'a mut Document, blocks: &[FBlock]) -> Self {
        let mut revisions = HashMap::new();
        for (index, r) in doc.revisions.iter().enumerate().filter(|(_, r)| r.move_name.is_none()) {
            let mark = RevMark { id: None, author: r.author.clone(), date: r.timing.local.clone() };
            revisions.entry((r.kind, mark)).or_insert(index as u32);
        }
        Self {
            doc,
            revisions,
            comments: HashMap::new(),
            list_ids: HashMap::new(),
            range_names: ranged_anchors(blocks),
            anchors: HashSet::new(),
            closed: HashSet::new(),
            box_names: HashMap::new(),
            box_edges: Vec::new(),
            media_keys: HashMap::new(),
            top_tables: 0,
            cell_count: 0,
            run_bytes: 0,
        }
    }

    fn rev_id(&mut self, kind: RevisionKind, mark: &RevMark) -> u32 {
        *self.revisions.entry((kind, mark.clone())).or_insert_with(|| {
            let id = self.doc.revisions.len().min(u32::MAX as usize) as u32;
            self.doc.revisions.push(Revision::new(kind, &mark.author, &mark.date));
            id
        })
    }

    fn limited(&mut self, mut props: CharProps) -> CharProps {
        let bytes: usize = [&props.link, &props.font].into_iter().flatten().map(String::len).sum();
        let total = self.run_bytes.saturating_add(bytes);
        if total > RUN_TEXT_BUDGET {
            dropped(Dropped::RunStrings);
            props.link = None;
            props.font = None;
        } else {
            self.run_bytes = total;
        }
        props
    }

    fn formatted(&mut self, format: &Fmt) -> CharProps {
        let mut props = self.limited(char_props(format));
        props.ins = format.ins.as_ref().map(|mark| self.rev_id(RevisionKind::Insert, mark));
        props.del = format.del.as_ref().map(|mark| self.rev_id(RevisionKind::Delete, mark));
        if let Some(change) = format.fmt_change.as_deref() {
            let old = self.limited(char_props(&change.old));
            props.fmt_change = PropChange::boxed(self.rev_id(RevisionKind::Format, &change.mark), old);
        }
        props
    }

    fn revision_comment(&mut self, id: u32, comment: &FComment, depth: usize) -> Option<u32> {
        if depth > MAX_DEPTH || self.comments.contains_key(&id) {
            return None;
        }
        let part = self.doc.try_add_part(PartKind::Comment, Vec::new()).ok()?;
        let ids = &self.doc.comments;
        let Some(doc_id) = free_id(ids.keys().next_back().copied(), ids.keys().copied(), 0) else {
            self.doc.parts.remove(&part);
            return None;
        };
        let parent = comment.parent.and_then(|id| self.comments.get(&id).copied());
        self.comments.insert(id, doc_id);
        self.doc.comments.insert(
            doc_id,
            document_reader::Comment {
                author: clean_text(&comment.author),
                initials: clean_text(&comment.initials),
                date: clean_text(&comment.date),
                parent,
                part,
                resolved: comment.resolved,
                ..Default::default()
            },
        );
        let contents = self.convert(&comment.blocks, depth);
        if let Some(record) = self.doc.parts.get_mut(&part) {
            record.blocks = contents;
        }
        Some(doc_id)
    }

    fn note(&mut self, endnote: bool, custom: &str, content: &[FBlock], depth: usize) -> Option<(InlineObject, &'static str)> {
        if depth > MAX_DEPTH {
            return None;
        }
        let (kind, part, body_style, marker_style) = if endnote {
            (NoteKind::Endnote, PartKind::Endnote, "EndnoteText", "EndnoteReference")
        } else {
            (NoteKind::Footnote, PartKind::Footnote, "FootnoteText", "FootnoteReference")
        };
        let id = self.doc.try_add_part(part, Vec::new()).ok()?;
        let custom: String = custom.chars().filter(|c| !c.is_control() && *c != OBJ).take(10).collect();
        let reference = InlineObject::NoteRef { kind, id, custom };
        let mut blocks = self.convert(content, depth);
        if blocks.is_empty() {
            blocks.push(para_block(Paragraph::new()));
        }
        for (index, block) in blocks.iter_mut().enumerate() {
            let Block::Text(p) = Arc::make_mut(block) else { continue };
            p.props.style.get_or_insert_with(|| body_style.into());
            if index == 0 {
                let props = CharProps { style: Some(marker_style.into()), ..CharProps::default() };
                let space = !p.text.starts_with([' ', '\t']);
                if p.insert_object(0, reference.clone(), &props).is_ok() && space {
                    let _ = p.insert_text(OBJ.len_utf8(), " ", &CharProps::default());
                }
            }
        }
        if let Some(part) = self.doc.parts.get_mut(&id) {
            part.blocks = blocks;
        }
        Some((reference, marker_style))
    }

    fn media(&mut self, img: &crate::Img) -> String {
        let token = (Arc::as_ptr(&img.data) as usize, img.ext.clone());
        self.media_keys.entry(token).or_insert_with(|| self.doc.add_media(img.data.as_ref().clone(), &img.ext)).clone()
    }

    fn drawing(&mut self, inline: &Inline, group_depth: usize, story_depth: usize) -> Option<InlineObject> {
        match inline {
            Inline::Image(img) => {
                let media = self.media(img);
                let mut crop = img.crop.map(|value| bounded(value, 0., 0.99, 0.));
                if crop[0] + crop[2] >= 0.99 || crop[1] + crop[3] >= 0.99 {
                    crop.fill(0.);
                }
                Some(InlineObject::Image {
                    media,
                    crop,
                    w: bounded(img.w, 1., 1584., 72.),
                    h: bounded(img.h, 1., 1584., 72.),
                    alt: img.alt.clone(),
                    float: fitted_float(img.float.as_deref()),
                    fx: Default::default(),
                    ole: img.object.as_deref().and_then(|object| odf_object::store(self.doc, object)),
                })
            }
            Inline::Chart(chart) => {
                let (w, h) = (bounded(chart.w, 1., 1584., 360.), bounded(chart.h, 1., 1584., 216.));
                let mut data = chart.spec.as_ref().clone();
                data.sanitize();
                let source = chart.source.as_deref().and_then(|object| odf_object::store(self.doc, object));
                let graphic = Graphic { kind: GraphicKind::Chart, w, h, chart: Some(Arc::new(data)), source, ..Graphic::default() };
                Some(InlineObject::Graphic {
                    w,
                    h,
                    alt: clean_text(&chart.alt),
                    float: fitted_float(chart.float.as_deref()),
                    graphic: Arc::new(graphic),
                })
            }
            Inline::Shape { kind, w, h, float, blocks, look, path, .. } => {
                let story = if story_depth <= MAX_DEPTH && (*kind == ShapeKind::TextBox || !blocks.is_empty()) {
                    let content = self.convert(blocks, story_depth);
                    self.doc.try_add_part(PartKind::TextBox, content).ok()
                } else {
                    None
                };
                if let (Some(id), Some(chain)) = (story, look.chain.as_deref())
                    && self.box_names.len() < 10_000
                {
                    let (source, target) = chain.links();
                    if !source.is_empty() && !self.box_names.contains_key(source) {
                        self.box_names.insert(source.to_owned(), id);
                    }
                    if let Some(to) = target {
                        self.box_edges.push((id, to.to_owned()));
                    }
                }
                if let Some(part) = story.and_then(|id| self.doc.parts.get_mut(&id)) {
                    part.body.auto_fit = look.auto_fit;
                    part.body.vert = look.vert;
                    part.body.inset = look.inset.map(|inset| inset.map(|v| (bounded(v, 0., 1584., 0.) * 12_700.).round() as u32));
                }
                let line = look.line.filter(|(_, width)| width.is_finite() && *width > 0.);
                let minimum = if *kind == ShapeKind::Line { 0. } else { 1. };
                let site = |end: &Option<document_reader::connector::ConnEnd>| end.filter(|site| site.site() <= MAX_SITE);
                Some(InlineObject::Shape {
                    kind: *kind,
                    w: bounded(*w, minimum, 1584., 72.),
                    h: bounded(*h, minimum, 1584., 72.),
                    story,
                    freeform: path.as_ref().filter(|_| *kind == ShapeKind::Freeform).map(|path| Arc::new(path.as_ref().clone().sanitized())),
                    fill: look.fill.clone().and_then(|fill| fill.sanitized()),
                    stroke: line.map(|(color, _)| color),
                    stroke_width: line.map_or(0., |(_, width)| width.min(12.)),
                    float: fitted_float(float.as_deref()),
                    effects: Default::default(),
                    extra: ShapeExtra {
                        id: look.conn.as_ref().map_or(0, |c| c.id),
                        start: look.conn.as_ref().and_then(|c| site(&c.start)),
                        end: look.conn.as_ref().and_then(|c| site(&c.end)),
                        dash: look.dash.clone(),
                        arrow_start: look.arrows.0,
                        arrow_end: look.arrows.1,
                        odf_geometry: look
                            .geometry
                            .clone()
                            .filter(|_| *kind == ShapeKind::Rectangle || *kind == ShapeKind::Freeform && path.is_some()),
                        ..ShapeExtra::default()
                    },
                })
            }
            Inline::Group { w, h, float, members, .. } if group_depth <= MAX_GROUP_DEPTH => {
                let (w, h) = (bounded(*w, 1., 1584., 72.), bounded(*h, 1., 1584., 72.));
                let mut children = Vec::new();
                for entry in members.iter().take(MAX_GROUP_CHILDREN) {
                    let Some(obj) = self.drawing(&entry.inline, group_depth + 1, story_depth) else { continue };
                    let link = drawing_target(entry.link.as_deref().or_else(|| drawing_link(&entry.inline)));
                    let link = self.limited(CharProps { link, ..CharProps::default() }).link;
                    children.push(GroupChild {
                        obj,
                        link: link.map(Arc::from),
                        x: bounded(entry.x, -1584., 1584., 0.),
                        y: bounded(entry.y, -1584., 1584., 0.),
                    });
                }
                (!children.is_empty()).then(|| InlineObject::Group {
                    w,
                    h,
                    ch_w: w,
                    ch_h: h,
                    children,
                    canvas: None,
                    float: fitted_float(float.as_deref()),
                })
            }
            _ => None,
        }
    }

    fn connect_text_boxes(&mut self) {
        let mut next_ids = HashSet::new();
        for (from, name) in self.box_edges.drain(..) {
            let Some(&to) = self.box_names.get(&name) else { continue };
            if from == to || !next_ids.insert(to) {
                continue;
            }
            if let Some(part) = self.doc.parts.get_mut(&from) {
                part.body.next = Some(to);
            }
        }
        let mut scanned = HashSet::new();
        for &root in self.box_names.values() {
            let mut chain = HashSet::new();
            let mut at = root;
            while let Some(next) = self.doc.parts.get(&at).and_then(|part| part.body.next) {
                if scanned.contains(&at) {
                    break;
                }
                chain.insert(at);
                if chain.contains(&next) {
                    if let Some(part) = self.doc.parts.get_mut(&at) {
                        part.body.next = None;
                    }
                    break;
                }
                at = next;
            }
            scanned.extend(chain);
        }
    }

    fn paragraph(&mut self, input: &Para, num: Option<u32>, depth: usize) -> Paragraph {
        let mut para = Paragraph::new();
        para.props = paragraph_props(input, num);
        para.section.clone_from(&input.section);
        if input.kind == Kind::Code && self.doc.styles.get(CODE_STYLE).is_none() {
            Arc::make_mut(&mut self.doc.styles).upsert(Style {
                id: CODE_STYLE.into(),
                name: CODE_STYLE.into(),
                kind: StyleKind::Paragraph,
                based_on: Some("Normal".into()),
                para: ParaProps { space_after: Some(0.), space_before: Some(0.), line_spacing: Some(Default::default()), ..Default::default() },
                chr: CharProps { font: Some(MONO_FONT.into()), size: Some(10.), ..CharProps::default() },
                quick: false,
                ..Style::default()
            });
        }
        if let Some(change) = input.fmt_change.as_deref() {
            let previous = change.old.list.map(|score| {
                input.list.zip(num).filter(|(now, _)| now.ordered == score.ordered).map(|(_, num)| num).unwrap_or_else(|| self.create_list(&[score]))
            });
            para.props.fmt_change = PropChange::boxed(self.rev_id(RevisionKind::Format, &change.mark), paragraph_props(&change.old, previous));
        }
        let plain = CharProps::default();
        let mark =
            input.mark.as_deref().filter(|_| input.textless()).map(|mark| CharProps { ins: None, del: None, fmt_change: None, ..mark.clone() });
        let only_drawing =
            mark.is_some() && input.inlines.iter().filter(|inline| is_drawing(inline) || matches!(inline, Inline::Figure(_))).take(2).count() == 1;
        for inline in &input.inlines {
            match inline {
                Inline::Text(text, format) => {
                    let mut props = self.formatted(format);
                    if input.kind == Kind::Code {
                        if props.font.as_deref() == Some(MONO_FONT) {
                            props.font = None;
                        }
                        if let Some(change) = props.fmt_change.as_deref_mut()
                            && change.edit.previous.font.as_deref() == Some(MONO_FONT)
                        {
                            change.edit.previous.font = None;
                        }
                    }
                    para.push_text(&clean_text(text), &props);
                }
                Inline::Anchor(name) if self.anchors.insert(name.clone()) => {
                    para.push_object(InlineObject::BookmarkStart { name: name.clone() }, &plain);
                    if !self.range_names.contains(name) {
                        para.push_object(InlineObject::BookmarkEnd { name: name.clone() }, &plain);
                    }
                }
                Inline::AnchorEnd(name) if self.range_names.contains(name) && self.anchors.contains(name) && self.closed.insert(name.clone()) => {
                    para.push_object(InlineObject::BookmarkEnd { name: name.clone() }, &plain);
                }
                Inline::Comment { id, comment } => {
                    if let Some(id) = self.revision_comment(*id, comment, depth + 1)
                        && comment.parent.is_none()
                    {
                        para.push_object(InlineObject::CommentStart { id }, &plain);
                    }
                }
                Inline::CommentEnd(id) => {
                    if let Some(&id) = self.comments.get(id) {
                        para.push_object(InlineObject::CommentEnd { id }, &plain);
                    }
                }
                Inline::Note { endnote, custom, blocks, fmt } => {
                    if let Some((obj, style)) = self.note(*endnote, custom, blocks, depth + 1) {
                        let props = CharProps { style: Some(style.into()), ..self.limited(char_props(fmt)) };
                        para.push_object(obj, &props);
                    }
                }
                Inline::Field { instr, result, fmt, locked } => {
                    let props = self.formatted(fmt);
                    let (instr, result) = (clean_text(instr), clean_text(result));
                    if instr.trim().is_empty() {
                        para.push_text(&result, &props);
                    } else {
                        para.push_object(
                            InlineObject::Field { instr, result, locked: *locked, dirty: false, code: false, form: String::new() },
                            &props,
                        );
                    }
                }
                Inline::FieldStart(name) => {
                    para.push_object(InlineObject::FieldStart { instr: clean_text(name), locked: false, dirty: false, form: String::new() }, &plain)
                }
                Inline::FieldEnd => para.push_object(InlineObject::FieldEnd, &plain),
                Inline::Control { control, text, fmt } => {
                    let props = self.limited(char_props(fmt));
                    let mut control = control.clone();
                    control.block = false;
                    para.push_object(InlineObject::ControlStart { control }, &props);
                    para.push_text(&clean_text(text), &props);
                    para.push_object(InlineObject::ControlEnd, &props);
                }
                Inline::Equation { linear, display } => {
                    let equation = clean_text(linear);
                    if !equation.is_empty() {
                        para.push_object(InlineObject::Equation { linear: equation, display: *display, math: Default::default() }, &plain);
                    }
                }
                Inline::Ruby { base, ruby, fmt } => {
                    let props = self.limited(char_props(fmt));
                    let (base, ruby) = (clean_text(base), clean_text(ruby));
                    if base.is_empty() || ruby.is_empty() {
                        para.push_text(if base.is_empty() { &ruby } else { &base }, &props);
                    } else {
                        para.push_object(ruby_object(base, ruby, props.size.unwrap_or(RUBY_BASE_SIZE)), &props);
                    }
                }
                item if is_drawing(item) => {
                    if let Some(mut obj) = self.drawing(item, 0, depth + 1) {
                        let mut props = mark.clone().unwrap_or_default();
                        if !matches!(item, Inline::Chart(_)) {
                            let target = drawing_link(item).or_else(|| only_drawing.then_some(props.link.as_deref()).flatten());
                            props.link = drawing_target(target);
                        }
                        if let Some(float) = obj.float_mut()
                            && float.wrap == Wrap::Inline
                            && float.y != 0.
                        {
                            props.position = within(Some(float.y), -1584., 1584.);
                            float.y = 0.;
                        }
                        para.push_object(obj, &self.limited(props));
                    }
                }
                _ => {}
            }
        }
        para.mark = mark.map(|mark| self.limited(mark)).unwrap_or_default();
        para.mark.ins = input.mark_ins.as_deref().map(|mark| self.rev_id(RevisionKind::Insert, mark));
        para.mark.del = input.mark_del.as_deref().map(|mark| self.rev_id(RevisionKind::Delete, mark));
        self.keep_paragraph(input, para.rev);
        para
    }

    fn keep_paragraph(&mut self, source: &Para, rev: u64) {
        if source.kept.is_none() && source.wrap.is_none() && source.index.is_none() {
            return;
        }
        if self.doc.kept.get().is_none() {
            self.doc.kept = document_reader::kept::Kept::new(Default::default());
        }
        if let Some(kept) = self.doc.kept.get_mut() {
            if let Some(xml) = &source.kept {
                kept.keep_pending(rev, Arc::clone(xml));
                if let Some(id) = source.group.as_ref().and_then(|group| group.id) {
                    kept.keep_pending_group(rev, id);
                }
            }
            if let Some(wrap) = source.wrap.as_deref() {
                kept.keep_pending_wrap(rev, wrap.clone());
            }
            if let Some((xml, index)) = source.index.as_deref() {
                kept.keep_pending_index(rev, *index, Arc::clone(xml));
            }
        }
    }

    fn create_list(&mut self, items: &[ListInfo]) -> u32 {
        let mut ordered = levels_for(ListKind::Numbered).into_iter();
        let mut bullets = levels_for(ListKind::Bullet).into_iter();
        let mut seen = [None; 9];
        for &item in items {
            let slot = &mut seen[usize::from(item.level.min(8))];
            if let Some(first) = slot {
                let first: &mut ListInfo = first;
                first.label = first.label.or(item.label);
            } else {
                *slot = Some(item);
            }
        }
        let default = items.first().copied().unwrap_or_default();
        let mut levels = Vec::with_capacity(9);
        for (index, own) in seen.into_iter().enumerate() {
            let item = own.unwrap_or(default);
            let (number, bullet) = (ordered.next(), bullets.next());
            let mut level: Level = if item.ordered { number } else { bullet }.unwrap_or_default();
            if let Some(own) = own {
                if own.ordered {
                    level.start = own.start;
                }
                if let Some(label) = own.label {
                    match (own.ordered, label.format) {
                        (true, format) if format != NumFormat::Bullet => {
                            level.format = format;
                            level.text = label.text(index as u8);
                        }
                        (false, _) => {
                            if let Some(ch) = label.bullet().filter(|ch| !ch.is_control() && !level.text.starts_with(*ch)) {
                                level.text = ch.to_string();
                                level.chr.font = levels_for(ListKind::marker(ch)).into_iter().next().and_then(|level| level.chr.font);
                            }
                        }
                        _ => {}
                    }
                    if let Some((indent, hanging)) = label.position() {
                        level.indent = indent;
                        level.hanging = hanging;
                    }
                    level.align = label.align.unwrap_or(level.align);
                }
            }
            levels.push(level);
        }
        let numbering = Arc::make_mut(&mut self.doc.numbering);
        let abstract_id = free_id(numbering.abstracts.iter().map(|n| n.id).max(), numbering.abstracts.iter().map(|n| n.id), 0);
        let id = free_id(numbering.nums.iter().map(|n| n.id).max(), numbering.nums.iter().map(|n| n.id), 1);
        if let (Some(abstract_id), Some(id)) = (abstract_id, id) {
            numbering.abstracts.push(AbstractNum { id: abstract_id, levels, ..Default::default() });
            numbering.nums.push(Num { id, abstract_id, ..Default::default() });
            id
        } else {
            0
        }
    }

    fn convert(&mut self, input: &[FBlock], depth: usize) -> Blocks {
        let mut by_list: HashMap<u32, Vec<ListInfo>> = HashMap::new();
        for item in input.iter().filter_map(list_item).filter(|item| item.list != 0) {
            by_list.entry(item.list).or_default().push(item);
        }
        let mut output = Vec::new();
        let mut cursor = 0;
        while let Some(block) = input.get(cursor) {
            match block {
                FBlock::Paragraph(p) => {
                    if let Some(item) = p.list {
                        let (items, count) = consecutive_list(&input[cursor..], item);
                        let number = if item.list == 0 {
                            self.create_list(&items)
                        } else if let Some(&existing) = self.list_ids.get(&item.list) {
                            existing
                        } else {
                            let number = self.create_list(&by_list.remove(&item.list).unwrap_or(items));
                            self.list_ids.insert(item.list, number);
                            number
                        };
                        for item in &input[cursor..cursor + count] {
                            if let FBlock::Paragraph(para) = item {
                                output.push(para_block(self.paragraph(para, Some(number), depth)));
                            }
                        }
                        cursor += count;
                        continue;
                    }
                    output.push(para_block(self.paragraph(p, None, depth)));
                }
                FBlock::Grid(_) if depth >= MAX_DEPTH => {
                    for item in flatten_tables(std::slice::from_ref(block)) {
                        if let FBlock::Paragraph(para) = item {
                            output.push(para_block(self.paragraph(&para, None, depth)));
                        }
                    }
                }
                FBlock::Grid(table) => {
                    if let Some(table) = self.table(table, depth) {
                        output.push(Arc::new(Block::Grid(table)));
                    }
                }
            }
            cursor += 1;
        }
        output
    }

    fn table(&mut self, source: &FTable, depth: usize) -> Option<Table> {
        let max_columns = source.cols().clamp(1, MAX_COLS);
        let mut table = Table::new(1, max_columns, self.doc.last_section.text_width().max(72.));
        table.rows.clear();
        let rtl_only = TableExtra { rtl: true, ..TableExtra::default() };
        if source.borderless || source.extra.as_deref().is_some_and(|extra| *extra != rtl_only) {
            table.props.style = None;
        }
        if source.widths.len() == max_columns && source.widths.iter().all(|&w| w.is_finite() && w > 1.) {
            table.grid = source.widths.iter().map(|width| width.min(1584.)).collect();
        }
        if let Some(extra) = source.extra.as_deref() {
            table.props.align = extra.align;
            table.props.width = positive(extra.width, 1584.);
            table.props.width_pct = positive(extra.width_pct, 100.);
            table.props.fixed = extra.fixed;
            table.props.bidi_visual = extra.rtl;
            table.props.space_before = positive(extra.space[0], 1584.);
            table.props.space_after = positive(extra.space[1], 1584.);
        }
        for (row_index, cells) in source.rows.iter().enumerate().filter(|(_, row)| !row.is_empty()).take(MAX_ROWS) {
            let mut row = document_reader::Row::default();
            row.props.header = cells.iter().all(|cell| cell.header);
            if let Some(extra) = source.extra.as_ref() {
                row.props.cant_split = extra.keep_rows.get(row_index) == Some(&true);
                if let Some((value, exact)) = extra.heights.get(row_index).copied().flatten() {
                    row.props.height = positive(Some(value), 1584.);
                    if row.props.height.is_some() {
                        row.props.height_rule = if exact { HeightRule::Exact } else { HeightRule::AtLeast };
                    }
                }
            }
            let mut column = 0;
            for cell in cells.iter().take(MAX_COLS) {
                if self.cell_count >= MAX_TABLE_CELLS {
                    dropped(Dropped::TableCells);
                    break;
                }
                self.cell_count += 1;
                let span = (cell.colspan.clamp(1, 63) as usize).min(max_columns.saturating_sub(column).max(1));
                let end = (column + span).min(table.grid.len());
                let width = table.grid.get(column..end).map_or(72., |grid| grid.iter().sum());
                column += span;
                row.cells.push(self.cell(cell, depth + 1, span as u32, width));
            }
            if row.cells.is_empty() {
                break;
            }
            table.rows.push(row);
        }
        if table.rows.is_empty() {
            return None;
        }
        repair_merges(&mut table);
        if depth == 0 {
            self.keep_table(source);
            self.top_tables += 1;
        }
        Some(table)
    }

    fn cell(&mut self, cell: &Cell, depth: usize, span: u32, width: f32) -> document_reader::Cell {
        let mut blocks = self.convert(&cell.blocks, depth);
        if blocks.last().is_none_or(|block| matches!(block.as_ref(), Block::Grid(_))) {
            blocks.push(para_block(Paragraph::new()));
        }
        let picture = cell.picture.as_ref().map(|picture| {
            Box::new(CellPicture {
                media: self.media(&picture.img),
                size: [picture.img.w, picture.img.h],
                align: picture.align,
                repeat: picture.repeat,
            })
        });
        document_reader::Cell {
            props: CellProps {
                width: Some(width),
                span,
                vmerge: if cell.covered {
                    VMerge::Continue
                } else if cell.rowspan > 1 {
                    VMerge::Restart
                } else {
                    VMerge::None
                },
                borders: cell.borders,
                shading: cell.shading,
                valign: cell.valign,
                text_direction: cell.direction,
                margins: cell.margins.filter(|m| m.iter().all(|v| v.is_finite())).map(|m| m.map(|v| v.clamp(0., 1584.))),
                picture,
                ..CellProps::default()
            },
            blocks,
            boundary: Default::default(),
        }
    }

    fn keep_table(&mut self, table: &FTable) {
        if table.kept.is_none() && table.wrap.is_none() {
            return;
        }
        if self.doc.kept.get().is_none() {
            self.doc.kept = document_reader::kept::Kept::new(Default::default());
        }
        if let Some(data) = self.doc.kept.get_mut() {
            if let Some(xml) = &table.kept {
                data.keep_pending_table(self.top_tables, Arc::clone(xml));
            }
            if let Some(wrap) = table.wrap.as_deref() {
                data.keep_pending_table_wrap(self.top_tables, wrap.clone());
            }
        }
    }
}

fn list_item(block: &FBlock) -> Option<ListInfo> {
    match block {
        FBlock::Paragraph(para) => para.list,
        FBlock::Grid(_) => None,
    }
}

fn consecutive_list(blocks: &[FBlock], first: ListInfo) -> (Vec<ListInfo>, usize) {
    let mut items = Vec::new();
    let mut top = None;
    for (index, block) in blocks.iter().enumerate() {
        if let Some(item) = list_item(block) {
            if item.list != first.list {
                return (items, index);
            }
            if first.list == 0 && item.level == 0 {
                if top.is_some_and(|kind| kind != item.ordered) {
                    return (items, index);
                }
                top = Some(item.ordered);
            }
            items.push(item);
        } else if continues_list(blocks, index).is_none() {
            return (items, index);
        }
    }
    (items, blocks.len())
}

fn repair_merges(table: &mut Table) {
    // Index starts of cells by column. A continuation must match its preceding cell.
    let columns = table.cols().max(1);
    let mut previous: Vec<Option<usize>> = vec![None; columns];
    for row_number in 0..table.rows.len() {
        let (before, current) = table.rows.split_at_mut(row_number);
        let Some(row) = current.first_mut() else { break };
        let mut current = vec![None; columns];
        let mut grid = 0;
        for (index, cell) in row.cells.iter_mut().enumerate() {
            let Some(location) = current.get_mut(grid) else { break };
            *location = Some(index);
            if cell.props.vmerge == VMerge::Continue && row_number > 0 {
                let above = previous[grid].and_then(|index| before.last_mut()?.cells.get_mut(index));
                if let Some(above) = above.filter(|above| above.props.span == cell.props.span) {
                    if above.props.vmerge == VMerge::None {
                        above.props.vmerge = VMerge::Restart;
                    }
                } else {
                    cell.props.vmerge = VMerge::None;
                }
            }
            grid += cell.span();
        }
        previous = current;
    }
    if let Some((first, below)) = table.rows.split_first_mut() {
        let mut columns = HashMap::new();
        if let Some(second) = below.first() {
            let mut grid = 0;
            for cell in &second.cells {
                if cell.props.vmerge == VMerge::Continue {
                    columns.insert(grid, cell.props.span);
                }
                grid += cell.span();
            }
        }
        let mut grid = 0;
        for cell in &mut first.cells {
            if cell.props.vmerge == VMerge::Continue {
                cell.props.vmerge = if columns.get(&grid) == Some(&cell.props.span) { VMerge::Restart } else { VMerge::None };
            }
            grid += cell.span();
        }
    }
}

fn bounded(value: f32, lower: f32, upper: f32, fallback: f32) -> f32 {
    within(Some(value), lower, upper).unwrap_or(fallback)
}

fn fitted_float(value: Option<&Float>) -> Float {
    let mut float = value.cloned().unwrap_or_default();
    float.x = bounded(float.x, -1584., 1584., 0.);
    float.y = bounded(float.y, -1584., 1584., 0.);
    float.dist = bounded(float.dist, 0., 1584., 0.);
    float.dist_top = bounded(float.dist_top, 0., 1584., 0.);
    float.dist_bottom = bounded(float.dist_bottom, 0., 1584., 0.);
    float
}

fn is_drawing(inline: &Inline) -> bool {
    matches!(inline, Inline::Image(_) | Inline::Chart(_) | Inline::Shape { .. } | Inline::Group { .. })
}

fn drawing_link(inline: &Inline) -> Option<&str> {
    match inline {
        Inline::Image(image) => image.link.as_deref(),
        Inline::Shape { link, .. } | Inline::Group { link, .. } => link.as_deref(),
        _ => None,
    }
}

fn drawing_target(target: Option<&str>) -> Option<String> {
    let target = target?.trim();
    if target.len() > MAX_LINK {
        dropped(Dropped::Link);
        return None;
    }
    (!target.is_empty()).then(|| target.into())
}
