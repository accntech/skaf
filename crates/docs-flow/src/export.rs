use crate::{
    BoxLook, CODE_STYLE, Cell, CellPic, Chain, Chart, Conn, Dropped, FBlock, FComment, FTable, Flow, FlowOpts, Fmt, FmtChange, Group, Img, Inline,
    Kind, Label, ListInfo, MAX_DEPTH, MAX_GROUP_DEPTH, MAX_LINK, Member, Meta, Para, RevMark, Spacing, TableExtra, dropped, odf_object,
    records::RUN_TEXT_BUDGET, shows_nothing, sniff_image,
};
pub use skaf_docs_reader_model::font_kind::is_mono;
use skaf_docs_reader_model::{
    Align, Block, Blocks, CharProps, Comment, Document, ParaProps, Paragraph, Table,
    control::{ContentControl, ControlKind},
    geom::finite,
    graphic::{Graphic, GraphicItem, TextAlign},
    numbering::{Counters, Numbering, NumberingIndex},
    para::{Float, InlineObject, NoteKind, OBJ, PAGE_BREAK, ShapeKind, Wrap},
    props::{Border, BorderStyle, Borders, EmphasisMark, HeightRule, Highlight, NumRef, TextColor, Underline, VAlign, VMerge, VertAlign},
    section::NumFormat,
    styles::{PartSet, StyleKind, StyleSheet, TablePart, TableStyleProps, part_borders},
};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::Arc,
};

fn char_style(styles: &StyleSheet, id: Option<&str>) -> CharProps {
    let mut properties = CharProps::default();
    if let Some(id) = id {
        for style in styles.chain(id) {
            if style.kind == StyleKind::Character {
                properties.overlay(&style.chr);
            }
        }
    }
    properties
}

pub fn is_hidden(styles: &StyleSheet, properties: &CharProps) -> bool {
    properties.hidden.or_else(|| char_style(styles, properties.style.as_deref()).hidden) == Some(true)
}

pub fn is_custom_char_style(doc: &Document, id: &str) -> bool {
    !matches!(
        id,
        "DefaultParagraphFont"
            | "Hyperlink"
            | "FollowedHyperlink"
            | "FootnoteReference"
            | "EndnoteReference"
            | "CommentReference"
            | "PlaceholderText"
    ) && doc.styles.get(id).is_some_and(|style| style.kind == StyleKind::Character)
}

pub fn is_custom_style(doc: &Document, id: &str) -> bool {
    let fixed =
        matches!(id, "Normal" | "Title" | "Quote" | CODE_STYLE | "FootnoteText" | "EndnoteText" | "Standard" | "Footnote" | "Endnote" | "Quotations");
    let heading = matches!(id.strip_prefix("Heading").map(str::as_bytes), Some([b'0'..=b'9']));
    !fixed && !heading && doc.styles.get(id).is_some_and(|style| style.kind == StyleKind::Paragraph)
}

pub fn tabs_from_indent(doc: &Document) -> bool {
    doc.settings.odf.is_some_and(|option| option.tabs_from_indent)
}

fn portable_format(props: &CharProps, code_paragraph: bool, separate_highlight: bool) -> Fmt {
    let code = !code_paragraph && props.font.as_deref().is_some_and(is_mono);
    let underline = props.link.is_none() && props.underline.is_some_and(|value| value != Underline::None);
    Fmt {
        code,
        underline,
        bold: props.bold == Some(true),
        italic: props.italic == Some(true),
        strike: props.strike == Some(true) || props.double_strike == Some(true),
        sup: props.vert_align == Some(VertAlign::Superscript),
        sub: props.vert_align == Some(VertAlign::Subscript),
        link: props.link.as_deref().map(Arc::from),
        font: (!code && !code_paragraph).then(|| props.shown_font().map(Arc::from)).flatten(),
        size: props.size,
        color: match props.color {
            Some(TextColor(Some(rgb))) => Some(rgb),
            _ => None,
        },
        background: if separate_highlight { props.shading } else { props.highlight.and_then(Highlight::rgb).or(props.shading) },
        highlight: if separate_highlight { props.highlight } else { None },
        ..Fmt::default()
    }
}

fn transfer_extra(props: &CharProps) -> CharProps {
    let off = |value: Option<bool>| value.filter(|v| !*v);
    let on = |value: Option<bool>| value.filter(|v| *v);
    let changed = |value: Option<f32>, default| value.filter(|n| n.is_finite() && *n != default);
    let named = |value: &Option<String>| value.as_ref().filter(|s| !s.is_empty()).cloned();
    CharProps {
        bold: off(props.bold),
        italic: off(props.italic),
        strike: off(props.strike),
        double_strike: on(props.double_strike),
        underline: props.underline.filter(|v| *v != Underline::Single),
        underline_color: props.underline_color,
        caps: props.caps,
        small_caps: props.small_caps,
        hidden: on(props.hidden),
        outline: on(props.outline),
        shadow: on(props.shadow),
        emboss: on(props.emboss),
        engrave: on(props.engrave),
        spacing: changed(props.spacing, 0.),
        position: changed(props.position, 0.),
        scale: changed(props.scale, 100.),
        emphasis: props.emphasis.filter(|value| *value != EmphasisMark::None),
        border: props.border.map(|border| border.as_drawn()).filter(Border::is_visible),
        lang: named(&props.lang),
        lang_ea: named(&props.lang_ea),
        lang_bidi: named(&props.lang_bidi),
        font_ea: named(&props.font_ea),
        font_cs: named(&props.font_cs),
        size_cs: props.size_cs.filter(|size| size.is_finite()),
        bold_cs: props.bold_cs,
        italic_cs: props.italic_cs,
        ..CharProps::default()
    }
}

pub fn with_char_style(styles: &StyleSheet, format: &Fmt) -> Option<Fmt> {
    let direct = format.extra.as_deref()?;
    let base = char_style(styles, Some(direct.style.as_deref()?));
    let fallback = portable_format(&base, false, false);
    let mut output = format.clone();
    output.bold |= direct.bold != Some(false) && fallback.bold;
    output.italic |= direct.italic != Some(false) && fallback.italic;
    output.strike |= direct.strike != Some(false) && (direct.double_strike != Some(false) || base.strike == Some(true)) && fallback.strike;
    output.underline = direct.underline != Some(Underline::None) && (format.underline || fallback.underline);
    if !output.sub && !output.sup && direct.vert_align != Some(VertAlign::Baseline) {
        output.sup = fallback.sup;
        output.sub = fallback.sub;
    }
    if direct.color != Some(TextColor::Auto) {
        output.color = output.color.or(fallback.color);
    }
    output.size = output.size.or(fallback.size);
    output.code |= output.font.is_none() && fallback.code;
    output.font = output.font.or(fallback.font);
    output.link = output.link.or(fallback.link);
    output.background = output.background.or(if direct.highlight == Some(Highlight::None) { base.shading } else { fallback.background });
    Some(output)
}

pub fn para_kind(doc: &Document, para: &Paragraph) -> (Kind, Option<ListInfo>) {
    Converter::new(doc).classify(&para.props, para.plain_text().trim().is_empty() && para.objects.iter().all(InlineObject::is_marker))
}

pub fn flow_paras(doc: &Document, para: &Paragraph) -> Vec<Para> {
    Converter::new(doc).paragraph(para, FlowOpts::default(), 0)
}

pub fn part_flow(doc: &Document, blocks: &Blocks, opts: FlowOpts) -> Vec<FBlock> {
    Converter::new(doc).blocks(blocks, opts, 0, 0)
}

pub fn from_doc(doc: &Document) -> Flow {
    from_doc_with(doc, FlowOpts::default())
}

pub fn from_doc_tracked(doc: &Document) -> Flow {
    from_doc_with(doc, FlowOpts { tracked: true, ..FlowOpts::default() })
}

pub fn from_doc_with(doc: &Document, opts: FlowOpts) -> Flow {
    project(doc, opts)
}

/// The metadata lifetime follows the reader document. The content blocks
/// remain editable independently of the source in both representations.
pub fn borrowed_flow(doc: &Document, opts: FlowOpts) -> Flow<&str> {
    project(doc, opts)
}

fn project<'a, S: From<&'a str>>(doc: &'a Document, opts: FlowOpts) -> Flow<S> {
    let build = || part_flow(doc, &doc.body, opts);
    let blocks = if opts.paras { skaf_docs_reader_model::kept::while_writing(doc, build) } else { build() };
    let core = &doc.core;
    Flow {
        blocks,
        meta: Meta {
            title: S::from(&core.title),
            author: S::from(&core.creator),
            subject: S::from(&core.subject),
            keywords: S::from(&core.keywords),
            description: S::from(&core.description),
            created: S::from(&core.created),
        },
    }
}

pub struct ListLabels<'a> {
    index: NumberingIndex<'a>,
    counters: Counters,
}

impl std::fmt::Debug for ListLabels<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ListLabels").field("counters", &self.counters).finish_non_exhaustive()
    }
}

impl<'a> ListLabels<'a> {
    pub fn new(numbering: &'a Numbering) -> Self {
        Self { index: NumberingIndex::new(numbering), counters: Counters::default() }
    }
    pub fn label(&mut self, item: &ListInfo) -> Option<String> {
        if item.num == 0 {
            return None;
        }
        let (value, level) = self.counters.next_label_indexed(&self.index, item.num, item.level)?;
        Some(if let Some(font) = level.chr.font.as_deref() { skaf_docs_reader_model::symbol_fonts::map_text(font, &value) } else { value })
    }
}

struct Converter<'a> {
    doc: &'a Document,
    numbering: NumberingIndex<'a>,
    list_identity: HashMap<u32, u32>,
    drawing_link_bytes: usize,
    replies: Option<HashMap<u32, Vec<u32>>>,
}

impl<'a> Converter<'a> {
    fn new(doc: &'a Document) -> Self {
        let mut first = HashMap::new();
        let list_identity = doc
            .numbering
            .nums
            .iter()
            .map(|num| {
                let id = if num.start_overrides.is_empty() { *first.entry(num.abstract_id).or_insert(num.id) } else { num.id };
                (num.id, id)
            })
            .collect();
        Self { doc, numbering: NumberingIndex::new(&doc.numbering), list_identity, drawing_link_bytes: 0, replies: None }
    }

    fn drawing_link(&mut self, target: Option<&str>) -> Option<String> {
        let target = target?;
        if target.len() > MAX_LINK {
            dropped(Dropped::Link);
            return None;
        }
        let bytes = self.drawing_link_bytes.saturating_add(target.len());
        if bytes > RUN_TEXT_BUDGET {
            dropped(Dropped::RunStrings);
            return None;
        }
        self.drawing_link_bytes = bytes;
        Some(target.to_owned())
    }

    fn classify(&self, props: &ParaProps, blank: bool) -> (Kind, Option<ListInfo>) {
        let style = props.style.as_deref().unwrap_or("Normal");
        let chain = self.doc.styles.chain(style);
        let resolved = self.doc.styles.resolve_para(props);
        let code_name = |name: &str| {
            let name: String = name.chars().filter(|c| !matches!(c, ' ' | '-' | '_')).map(|c| c.to_ascii_lowercase()).collect();
            matches!(name.as_str(), "code" | "plaintext" | "codeblock" | "sourcecode") || name.contains("preformatted")
        };
        let kind = if let Some(outline) = resolved.outline_level {
            let heading = chain.iter().find_map(|style| style.id.strip_prefix("Heading")?.parse::<u8>().ok().filter(|n| (1..=9).contains(n)));
            Kind::Heading(heading.unwrap_or_else(|| outline.saturating_add(1)).min(6))
        } else if chain.iter().any(|style| style.id == "Title") {
            Kind::Title
        } else if chain.iter().any(|style| matches!(style.id.as_str(), "Quote" | "IntenseQuote")) {
            Kind::Quote
        } else if code_name(style) || chain.iter().any(|style| code_name(&style.name) || code_name(&style.id)) {
            Kind::Code
        } else if blank && resolved.borders.and_then(|b| b.outer[2]).is_some_and(|b| b.is_drawn()) {
            Kind::Rule
        } else {
            Kind::Normal
        };
        let list = resolved.numbering.and_then(|n| {
            let level = self.numbering.level(n.num(), n.level())?;
            let start = self
                .numbering
                .num(n.num())
                .and_then(|num| num.start_overrides.iter().find_map(|&(l, value)| (l.min(8) == n.level().min(8)).then_some(value)));
            Some(ListInfo {
                num: n.num(),
                list: n.num(),
                level: n.level().min(8),
                start: start.unwrap_or(level.start),
                ordered: !matches!(level.format, NumFormat::Bullet | NumFormat::None),
                label: Some(Label::of_level(level.format, &level.text).placed(level.indent, level.hanging, level.align)),
            })
        });
        (kind, list)
    }

    fn revision(&self, index: u32) -> RevMark {
        self.doc
            .revisions
            .get(index as usize)
            .map(|revision| RevMark { id: Some(index), author: revision.author.clone(), date: revision.timing.local.clone() })
            .unwrap_or_default()
    }

    fn formatting(&self, props: &CharProps, paragraph_style: Option<&str>, in_code: bool, options: FlowOpts) -> Fmt {
        let styles = &self.doc.styles;
        let custom = options.chars && props.style.as_deref().is_some_and(|id| is_custom_char_style(self.doc, id));
        let style_props = char_style(styles, props.style.as_deref());
        let mut combined = if custom { CharProps::default() } else { style_props.clone() };
        combined.overlay(props);
        let mut format = portable_format(&combined, in_code, options.highlights);
        if options.chars {
            let mut extra = transfer_extra(&combined);
            let default_kern = styles.default_chr.kern;
            let kerns = |setting: Option<f32>| setting.is_some_and(|n| n.is_finite() && n > 0.);
            if kerns(combined.kern.or(default_kern)) != kerns(default_kern) {
                extra.kern = Some(if kerns(combined.kern.or(default_kern)) { 1. } else { 0. });
            }
            if custom {
                extra.style.clone_from(&props.style);
                extra.color = props.color.filter(|c| *c == TextColor::Auto);
                extra.vert_align = props.vert_align.filter(|val| *val == VertAlign::Baseline);
                extra.highlight = props.highlight.filter(|val| *val == Highlight::None);
                if props.double_strike == Some(false) {
                    extra.double_strike = Some(false);
                }
                let hidden = props.hidden.or(style_props.hidden);
                if hidden != extra.hidden {
                    extra.hidden = hidden;
                }
            }
            if props.size_cs.is_none() && extra.size_cs.is_none() && (props.size.is_some() || custom && style_props.size.is_some()) {
                let size = styles.resolve_char(paragraph_style, props).size_cs;
                if Some(size) != format.size {
                    extra.size_cs = Some(size);
                }
            }
            if !extra.is_empty() {
                format.extra = Some(Box::new(extra));
            }
            if format.code {
                format.code = false;
                format.font = combined.shown_font().map(Arc::from);
            }
        }
        if options.tracked {
            format.ins = props.ins.map(|index| self.revision(index));
            format.del = props.del.map(|index| self.revision(index));
            if let Some(change) = props.fmt_change.as_deref() {
                let mut old = char_style(styles, change.edit.previous.style.as_deref());
                old.overlay(&change.edit.previous);
                let mut old_fmt = portable_format(&old, in_code, options.highlights);
                if options.chars {
                    if old_fmt.code {
                        old_fmt.code = false;
                        old_fmt.font = old.shown_font().map(Arc::from);
                    }
                    if old.hidden == Some(true) {
                        old_fmt.extra = Some(Box::new(CharProps { hidden: Some(true), ..CharProps::default() }));
                    }
                }
                format.fmt_change = Some(Box::new(FmtChange { old: old_fmt, mark: self.revision(change.edit.revision) }));
            }
        }
        format
    }

    fn template(&self, props: &ParaProps, blank: bool, options: FlowOpts) -> Para {
        let (kind, mut list) = self.classify(props, blank);
        if let Some(item) = list.as_mut() {
            let outline_num = item.level < 6
                && props.outline_level == Some(item.level)
                && self.doc.styles.para_style_props(&format!("Heading{}", item.level + 1)).0.numbering == Some(NumRef::new(item.num, item.level));
            if options.lists
                && !options.numbered_headings
                && matches!(kind, Kind::Heading(_))
                && item.level < 6
                && (props.numbering.is_none() || outline_num)
            {
                list = None;
            } else {
                if !options.numbering {
                    item.num = 0;
                }
                if options.lists {
                    item.list = self.list_identity.get(&item.list).copied().unwrap_or(item.list);
                } else {
                    item.list = 0;
                    item.label = None;
                }
            }
        }
        let resolved = self.doc.styles.resolve_para(props);
        let extra = if options.paras {
            let style = props.style.clone().filter(|id| is_custom_style(self.doc, id));
            let extra = ParaProps {
                tabs: props.tabs.clone().filter(|tabs| !tabs.is_empty()).map(|mut tabs| {
                    if tabs_from_indent(self.doc) {
                        for stop in &mut tabs {
                            stop.pos = (stop.pos - resolved.indent_left).clamp(-1584., 1584.);
                        }
                    }
                    tabs
                }),
                shading: resolved.shading,
                outline_level: props.outline_level.or_else(|| if style.is_some() { resolved.outline_level } else { None }),
                style,
                contextual_spacing: props.contextual_spacing,
                bidi: props.bidi.filter(|v| *v),
                drop_cap: props.drop_cap.filter(|lines| *lines > 1),
                drop_cap_distance: props.drop_cap_distance.filter(|_| props.drop_cap.is_some_and(|lines| lines > 1)),
                keep_lines: props.keep_lines.filter(|v| *v),
                widow_control: props.widow_control.filter(|v| !*v),
                suppress_hyphens: (self.doc.settings.auto_hyphenation && props.suppress_hyphens != Some(true)).then_some(false),
                ..ParaProps::default()
            };
            (!extra.is_empty()).then(|| Box::new(extra))
        } else if options.tracked && !resolved.widow_control {
            Some(Box::new(ParaProps { widow_control: Some(false), ..ParaProps::default() }))
        } else {
            None
        };
        Para {
            kind,
            list,
            align: props.align,
            rtl: resolved.bidi,
            page_break: props.page_break_before == Some(true),
            keep_next: props.keep_next == Some(true),
            spacing: Spacing {
                before: props.space_before,
                after: props.space_after,
                line: props.line_spacing,
                left: props.indent_left,
                right: props.indent_right,
                first: props.indent_first,
                ..Spacing::default()
            },
            borders: props.borders.map(|b| b.as_drawn()).filter(|b| kind != Kind::Rule && b.takes_room()),
            extra,
            item: props.list_item.filter(|_| list.is_none()).map(|level| level.min(8)),
            ..Para::default()
        }
    }

    fn paragraph(&mut self, source: &Paragraph, options: FlowOpts, story_depth: usize) -> Vec<Para> {
        let blank = source.plain_text().trim().is_empty() && source.objects.iter().all(InlineObject::is_marker);
        let mut output = self.template(&source.props, blank, options);
        let mut control = None;
        let mut pieces = Vec::new();
        let mut objects = source.objects.iter();
        for (range, props) in source.run_ranges() {
            let Some(text) = source.text.get(range) else { continue };
            let explicitly_hidden = props.hidden == Some(true);
            let deleted = props.del.is_some();
            let format = self.formatting(props, source.props.style.as_deref(), output.kind == Kind::Code, options);
            let omit_text = explicitly_hidden && !options.chars || deleted && !options.tracked;
            let mut start = 0;
            let mut pending = String::new();
            for (index, ch) in text.match_indices([OBJ, PAGE_BREAK]) {
                if !omit_text {
                    pending.push_str(&text[start..index]);
                }
                start = index + ch.len();
                if ch.starts_with(PAGE_BREAK) {
                    if explicitly_hidden || deleted {
                        continue;
                    }
                    flush_text(&mut control, &mut output, &mut pending, &format);
                    finish_control(&mut control, &mut output, &format, false);
                    let extra = output.extra.as_deref().and_then(|properties| {
                        let mut props = properties.clone();
                        props.drop_cap = None;
                        props.drop_cap_distance = None;
                        (!props.is_empty()).then(|| Box::new(props))
                    });
                    let following = Para {
                        kind: output.kind,
                        align: output.align,
                        rtl: output.rtl,
                        keep_next: output.keep_next,
                        page_break: true,
                        borders: output.borders,
                        spacing: output.spacing,
                        item: output.item,
                        extra,
                        ..Para::default()
                    };
                    let previous = std::mem::replace(&mut output, following);
                    if previous.inlines.is_empty() {
                        output.list = previous.list;
                    } else {
                        pieces.push(previous);
                    }
                    continue;
                }
                let object = objects.next();
                if !matches!(object, Some(InlineObject::ControlEnd)) {
                    finish_control(&mut control, &mut output, &format, false);
                }
                if explicitly_hidden && !options.chars || deleted || object.and_then(InlineObject::frame).is_some_and(|(_, _, float)| float.hidden) {
                    continue;
                }
                let Some(object) = object else { continue };
                match object {
                    InlineObject::ControlStart { control: start } if options.boxes && !start.block && simple_control(&start.kind) => {
                        flush_text(&mut control, &mut output, &mut pending, &format);
                        control = Some(ActiveControl { control: start.clone(), text: String::new(), format: None });
                    }
                    InlineObject::ControlEnd if control.is_some() => {
                        flush_text(&mut control, &mut output, &mut pending, &format);
                        finish_control(&mut control, &mut output, &format, true);
                    }
                    other => {
                        if let Some(mut inlines) = self.object(other, &format, options, story_depth) {
                            flush_text(&mut control, &mut output, &mut pending, &format);
                            if options.paras
                                && let Some(y) = props.position.filter(|v| v.is_finite() && *v != 0.)
                            {
                                for item in &mut inlines {
                                    if let Some(placement) = placement_mut(item) {
                                        let placement = placement.get_or_insert_with(Default::default);
                                        if placement.wrap == Wrap::Inline {
                                            placement.y = y;
                                        }
                                    }
                                }
                            }
                            output.inlines.extend(inlines);
                        } else if !omit_text && !matches!(other, InlineObject::Field { instr, .. } if shows_nothing(instr)) {
                            pending.push_str(other.plain_text());
                        }
                    }
                }
            }
            if !omit_text {
                pending.push_str(&text[start..]);
                flush_text(&mut control, &mut output, &mut pending, &format);
            }
        }
        finish_control(&mut control, &mut output, &Fmt::default(), false);
        if options.tracked {
            output.mark_ins = source.mark.ins.map(|index| Box::new(self.revision(index)));
            output.mark_del = source.mark.del.map(|index| Box::new(self.revision(index)));
            output.fmt_change = source.props.fmt_change.as_deref().map(|change| {
                Box::new(FmtChange {
                    old: self.template(&change.edit.previous, output.inlines.is_empty(), options),
                    mark: self.revision(change.edit.revision),
                })
            });
        }
        output.section.clone_from(&source.section);
        if options.paras {
            let mark = CharProps { ins: None, del: None, fmt_change: None, ..source.mark.clone() };
            if output.textless() && !mark.is_empty() {
                output.mark = Some(Box::new(mark));
            }
            if let Some(kept) = self.doc.kept.of("odt") {
                if pieces.is_empty() && source.props.page_break_before != Some(true) {
                    output.kept = kept
                        .para(source)
                        .filter(|xml| {
                            kept.stories_as_read(self.doc, source)
                                && (!xml.contains("<office:annotation") || kept.comments_as_read(self.doc, source, xml))
                        })
                        .cloned();
                    if output.kept.is_some() {
                        output.group = kept.group(source).map(|id| Box::new(Group { links: Vec::new(), id: Some(id) }));
                    }
                }
                output.wrap = kept.wrap(source).cloned().map(Box::new);
            }
        }
        pieces.push(output);
        pieces
    }

    fn object(&mut self, object: &InlineObject, fmt: &Fmt, options: FlowOpts, story_depth: usize) -> Option<Vec<Inline>> {
        let mut list = Vec::new();
        let item = match object {
            InlineObject::NoteRef { kind, id, custom } if options.notes && story_depth < MAX_DEPTH => {
                let story = self.doc.parts.get(id).map(|part| &part.blocks);
                let mut content = story.map(|story| self.blocks(story, FlowOpts { notes: false, ..options }, 0, story_depth + 1)).unwrap_or_default();
                if let Some(FBlock::Paragraph(first)) = content.first_mut() {
                    let skip = first.inlines.iter().take_while(|i| matches!(i, Inline::Text(t, _) if t.is_empty())).count();
                    first.inlines.drain(..skip);
                    if let Some(Inline::Text(text, _)) = first.inlines.first_mut()
                        && text.starts_with(' ')
                    {
                        text.remove(0);
                    }
                    if !custom.is_empty()
                        && self.is_custom_note_mark(story, custom)
                        && matches!(first.inlines.first(), Some(Inline::Text(text, _)) if text == custom)
                    {
                        first.inlines.remove(0);
                    }
                }
                Inline::Note { endnote: *kind == NoteKind::Endnote, custom: custom.clone(), blocks: content, fmt: fmt.clone() }
            }
            InlineObject::CommentStart { id } if options.comments && story_depth < MAX_DEPTH => {
                return Some(self.comment_thread(*id, options, story_depth + 1));
            }
            InlineObject::CommentEnd { id } if options.comments && self.doc.comments.contains_key(id) => Inline::CommentEnd(*id),
            InlineObject::BookmarkStart { name } if name != "_GoBack" => Inline::Anchor(name.clone()),
            InlineObject::BookmarkEnd { name } if options.fields && name != "_GoBack" => Inline::AnchorEnd(name.clone()),
            InlineObject::FieldStart { instr, .. } if options.fields => Inline::FieldStart(instr.clone()),
            InlineObject::FieldEnd if options.fields => Inline::FieldEnd,
            InlineObject::Field { instr, result, locked, .. } if options.fields => {
                Inline::Field { instr: instr.clone(), result: result.clone(), fmt: fmt.clone(), locked: *locked }
            }
            InlineObject::Equation { linear, display, math } => {
                let linear = if linear.is_empty() { skaf_docs_reader_model::math::to_linear(&math.nodes) } else { linear.clone() };
                Inline::Equation { linear, display: *display }
            }
            InlineObject::Ruby { base, ruby, .. } => Inline::Ruby { base: base.clone(), ruby: ruby.clone(), fmt: fmt.clone() },
            InlineObject::Image { media, alt, .. } if !self.doc.media.contains_key(media) => {
                Inline::Text(if object.is_decorative() { String::new() } else { alt.clone() }, fmt.clone())
            }
            InlineObject::Graphic { w, h, alt, float, graphic } => self.graphic(alt, *w, *h, float, graphic, options)?,
            InlineObject::Image { .. } | InlineObject::Shape { .. } | InlineObject::Group { .. }
                if options.boxes || matches!(object, InlineObject::Image { .. }) =>
            {
                let mut drawing = self.drawing(object, (1., 1.), options, 0, story_depth)?;
                let link = self.drawing_link(fmt.link.as_deref());
                match &mut drawing {
                    Inline::Image(image) => image.link = link,
                    Inline::Shape { link: target, .. } | Inline::Group { link: target, .. } => *target = link,
                    _ => {}
                }
                if !options.paras
                    && let Inline::Image(image) = &mut drawing
                {
                    image.float = None;
                }
                drawing
            }
            _ => return None,
        };
        list.push(item);
        Some(list)
    }

    fn is_custom_note_mark(&self, story: Option<&Blocks>, custom: &str) -> bool {
        let Some(blocks) = story else { return false };
        if blocks.iter().filter_map(|block| block.as_para()).any(|p| p.objects.iter().any(|object| matches!(object, InlineObject::NoteRef { .. }))) {
            return false;
        }
        let Some(para) = blocks.first().and_then(|block| block.as_para()) else { return false };
        para.run_ranges().next().is_some_and(|(range, props)| {
            let is_reference = |name: &str| {
                let reference = name.replace([' ', '-', '_'], "").to_ascii_lowercase();
                matches!(reference.as_str(), "footnotereference" | "endnotereference")
            };
            para.text.get(range) == Some(custom)
                && props.style.as_deref().is_some_and(|id| is_reference(id) || self.doc.styles.get(id).is_some_and(|style| is_reference(&style.name)))
        })
    }

    fn comment_thread(&mut self, root: u32, options: FlowOpts, story_depth: usize) -> Vec<Inline> {
        let doc = self.doc;
        if self.replies.is_none() {
            let mut replies: HashMap<u32, Vec<u32>> = HashMap::new();
            for (&id, comment) in &doc.comments {
                if let Some(parent) = comment.parent {
                    replies.entry(parent).or_default().push(id);
                }
            }
            self.replies = Some(replies);
        }
        let mut items = Vec::new();
        let mut seen = HashSet::new();
        let mut queue = VecDeque::from([root]);
        while let Some(id) = queue.pop_front()
            && let Some(comment) = doc.comments.get(&id)
        {
            if !seen.insert(id) {
                continue;
            }
            let parent = (id != root).then_some(root);
            let record = self.comment(comment, parent, options, story_depth);
            items.push(Inline::Comment { id, comment: Box::new(record) });
            if let Some(children) = self.replies.as_ref().and_then(|replies| replies.get(&id)) {
                queue.extend(children);
            }
        }
        items
    }

    fn comment(&mut self, comment: &Comment, parent: Option<u32>, options: FlowOpts, story_depth: usize) -> FComment {
        let options = FlowOpts { notes: false, comments: false, ..options };
        FComment {
            author: comment.author.clone(),
            initials: comment.initials.clone(),
            date: comment.date.clone(),
            resolved: comment.resolved,
            parent,
            blocks: self.doc.parts.get(&comment.part).map(|part| self.blocks(&part.blocks, options, 0, story_depth)).unwrap_or_default(),
        }
    }

    fn drawing(&mut self, object: &InlineObject, scale: (f32, f32), options: FlowOpts, group_depth: usize, story_depth: usize) -> Option<Inline> {
        let (x, y) = scale;
        match object {
            InlineObject::Image { media, w, h, alt, float, crop, ole, .. } => {
                let mut image = self.image(media, *w * x, *h * y)?;
                if !object.is_decorative() {
                    image.alt.clone_from(alt);
                }
                image.float = placement(float);
                image.crop = if options.paras { *crop } else { [0.; 4] };
                if options.boxes {
                    image.object = ole.as_deref().and_then(|embedded| odf_object::load(self.doc, embedded));
                }
                Some(Inline::Image(image))
            }
            InlineObject::Group { w, h, float, ch_w, ch_h, children, .. } if group_depth <= MAX_GROUP_DEPTH => {
                let scale = (x * ratio(*w, *ch_w), y * ratio(*h, *ch_h));
                let members: Vec<_> = children
                    .iter()
                    .filter_map(|child| {
                        let inline = self.drawing(&child.obj, scale, options, group_depth + 1, story_depth)?;
                        Some(Member { inline, link: self.drawing_link(child.link.as_deref()), x: child.x * scale.0, y: child.y * scale.1 })
                    })
                    .collect();
                (!members.is_empty()).then(|| Inline::Group { w: w * x, h: h * y, float: placement(float), members, link: None })
            }
            InlineObject::Shape { kind, w, h, float, story, fill, stroke, stroke_width, extra, freeform, .. } => {
                let (kind, path) = match kind {
                    ShapeKind::Frame => (ShapeKind::Freeform, Some(Arc::new(frame_path(*w, *h, extra.corner)))),
                    ShapeKind::Freeform => (ShapeKind::Freeform, Some(freeform.clone()?)),
                    other => (*other, None),
                };
                let part = story.and_then(|id| self.doc.parts.get(&id));
                let blocks = if story_depth < MAX_DEPTH {
                    let inner = FlowOpts { notes: false, comments: false, boxes: false, ..options };
                    part.map(|part| self.blocks(&part.blocks, inner, 0, story_depth + 1)).unwrap_or_default()
                } else {
                    Vec::new()
                };
                let look = BoxLook {
                    fill: fill.clone().filter(|_| kind != ShapeKind::Line),
                    line: valid_line(*stroke, *stroke_width),
                    dash: extra.dash.clone(),
                    arrows: (extra.arrow_start, extra.arrow_end),
                    conn: (options.boxes && (extra.id != 0 || extra.start.is_some() || extra.end.is_some()))
                        .then(|| Box::new(Conn { id: extra.id, start: extra.start, end: extra.end })),
                    chain: story
                        .filter(|_| options.boxes)
                        .map(|id| Box::new(Chain::new(format!("Frame{id}"), part.and_then(|part| part.body.next).map(|id| format!("Frame{id}"))))),
                    inset: part.filter(|part| part.body.inset.is_some()).map(|part| part.body.insets_pt()),
                    auto_fit: part.is_some_and(|part| part.body.auto_fit),
                    vert: part.map(|part| part.body.vert).unwrap_or_default(),
                    geometry: extra
                        .odf_geometry
                        .clone()
                        .filter(|_| kind == ShapeKind::Rectangle || kind == ShapeKind::Freeform && freeform.is_some()),
                };
                Some(Inline::Shape { kind, w: w * x, h: h * y, float: placement(float), look, blocks, path, link: None })
            }
            _ => None,
        }
    }

    fn image(&self, key: &str, w: f32, h: f32) -> Option<Img> {
        let data = self.doc.media.get(key)?;
        let extension = sniff_image(data).or_else(|| key.rsplit_once('.').map(|(_, end)| end).filter(|ext| ext.len() <= 5));
        Some(Img {
            w,
            h,
            ext: extension.unwrap_or("png").to_ascii_lowercase(),
            data: Arc::clone(data),
            alt: String::new(),
            float: None,
            object: None,
            crop: [0.; 4],
            link: None,
        })
    }

    fn graphic(&self, alt: &str, w: f32, h: f32, float: &Float, graphic: &Graphic, options: FlowOpts) -> Option<Inline> {
        if options.boxes {
            if let Some(spec) = &graphic.chart {
                return Some(Inline::Chart(Chart {
                    spec: Arc::clone(spec),
                    w,
                    h,
                    alt: alt.into(),
                    float: if options.paras { placement(float) } else { None },
                    source: graphic.source.as_deref().and_then(|embedded| odf_object::load(self.doc, embedded)),
                }));
            }
            let plain = BoxLook { fill: None, line: None, inset: Some([0.; 4]), ..BoxLook::default() };
            let (sx, sy) = (ratio(w, graphic.w), ratio(h, graphic.h));
            let mut members = vec![Member {
                x: 0.,
                y: 0.,
                link: None,
                inline: Inline::Shape {
                    kind: ShapeKind::Rectangle,
                    w,
                    h,
                    float: None,
                    path: None,
                    blocks: Vec::new(),
                    look: plain.clone(),
                    link: None,
                },
            }];
            for item in graphic.items.iter().take(10_000) {
                let (rect, inline, offset) = match item {
                    GraphicItem::Shape { rect, kind, fill, stroke, stroke_width, alpha } if valid_rect(rect) => {
                        let transparency = if alpha.is_finite() { (1. - alpha.clamp(0., 1.)) * 100. } else { 0. };
                        let look = BoxLook {
                            fill: fill.filter(|_| *kind != ShapeKind::Line).map(|color| {
                                skaf_docs_reader_model::fill::Fill::Flat(skaf_docs_reader_model::wordart::ColorOpacity { color, transparency })
                            }),
                            line: valid_line(*stroke, *stroke_width),
                            ..plain.clone()
                        };
                        (
                            rect,
                            Inline::Shape {
                                kind: *kind,
                                w: rect[2] * sx,
                                h: rect[3] * sy,
                                float: None,
                                blocks: Vec::new(),
                                look,
                                path: None,
                                link: None,
                            },
                            0.,
                        )
                    }
                    GraphicItem::Text { rect, text, size, color, bold, align, font, .. } if valid_rect(rect) && !text.trim().is_empty() => {
                        let size = if size.is_finite() { size.clamp(1., 400.) } else { 11. };
                        let height = size * 1.2;
                        let alignment = match align {
                            TextAlign::Left => Align::Left,
                            TextAlign::Right => Align::Right,
                            TextAlign::Center => Align::Center,
                        };
                        let properties =
                            Fmt { bold: *bold, color: Some(*color), size: Some(size), font: font.as_deref().map(Arc::from), ..Fmt::default() };
                        let para = Para {
                            align: Some(alignment),
                            spacing: Spacing { before: Some(0.), after: Some(0.), ..Spacing::default() },
                            inlines: vec![Inline::Text(text.clone(), properties)],
                            ..Para::default()
                        };
                        let shape = Inline::Shape {
                            kind: ShapeKind::Rectangle,
                            w: rect[2] * sx,
                            h: height,
                            float: None,
                            blocks: vec![FBlock::paragraph(para)],
                            look: plain.clone(),
                            path: None,
                            link: None,
                        };
                        (rect, shape, (rect[3] * sy - height) / 2.)
                    }
                    GraphicItem::Image { rect, media } if valid_rect(rect) => {
                        let Some(image) = self.image(media, rect[2] * sx, rect[3] * sy) else { continue };
                        (rect, Inline::Image(image), 0.)
                    }
                    _ => continue,
                };
                members.push(Member { inline, link: None, x: rect[0] * sx, y: rect[1] * sy + offset });
            }
            if members.len() > 1 {
                return Some(Inline::Group { w, h, float: placement(float), members, link: None });
            }
        }
        (!alt.trim().is_empty()).then(|| Inline::Figure(alt.into()))
    }

    fn blocks(&mut self, blocks: &Blocks, options: FlowOpts, depth: usize, story_depth: usize) -> Vec<FBlock> {
        let mut output = Vec::new();
        let mut list_indents = [None; 9];
        let mut skip = 0;
        for (index, block) in blocks.iter().enumerate() {
            if skip != 0 {
                skip -= 1;
                continue;
            }
            match block.as_ref() {
                Block::Text(para) => {
                    if options.paras
                        && depth == 0
                        && let Some((count, xml)) = kept_index(self.doc, blocks, index)
                    {
                        let start = output.len();
                        for para in blocks[index..index + count].iter().filter_map(|block| block.as_para()) {
                            self.add_paragraph(para, options, story_depth, &mut list_indents, &mut output);
                        }
                        let total = output.len() - start;
                        if let Some(FBlock::Paragraph(first)) = output.get_mut(start) {
                            first.index = Some(Box::new((xml, total)));
                        }
                        skip = count.saturating_sub(1);
                    } else {
                        self.add_paragraph(para, options, story_depth, &mut list_indents, &mut output);
                    }
                }
                Block::Grid(table) if depth < MAX_DEPTH => output.push(FBlock::table(self.table(table, options, depth, story_depth))),
                Block::Grid(table) => self.flatten_table(table, options, story_depth, &mut output),
            }
        }
        output
    }

    fn add_paragraph(&mut self, para: &Paragraph, options: FlowOpts, story_depth: usize, indents: &mut [Option<f32>; 9], output: &mut Vec<FBlock>) {
        let resolved = self.doc.styles.resolve_para(&para.props);
        let mut pieces = self.paragraph(para, options, story_depth);
        if let Some(reference) = resolved.numbering.filter(|n| n.num() != 0) {
            let level_indent = self.numbering.level(reference.num(), reference.level()).map(|l| l.indent);
            let left = if resolved.indent_chars[0] != 0. {
                resolved.indent_left
            } else {
                para.props.indent_left.or(level_indent).unwrap_or(resolved.indent_left)
            };
            if let Some(slot) = indents.get_mut(usize::from(reference.level())) {
                *slot = Some(left);
            }
        } else if let Some(level) = para.props.list_item {
            if indents.get(usize::from(level)).copied().flatten().is_some_and(|start| resolved.indent_left < start - 0.5) {
                indents.fill(None);
                for piece in &mut pieces {
                    piece.item = None;
                }
            }
        } else {
            indents.fill(None);
        }
        output.extend(pieces.into_iter().map(FBlock::paragraph));
    }

    fn flatten_table(&mut self, root: &Table, options: FlowOpts, story_depth: usize, out: &mut Vec<FBlock>) {
        fn cells(t: &Table) -> impl Iterator<Item = &Arc<Block>> {
            t.rows.iter().flat_map(|row| &row.cells).flat_map(|cell| &cell.blocks)
        }
        // Traversal state is one iterator per open table, even when the table is wide.
        let mut stack = vec![cells(root)];
        while let Some(level) = stack.last_mut() {
            match level.next().map(Arc::as_ref) {
                Some(Block::Text(para)) => out.extend(self.paragraph(para, options, story_depth).into_iter().map(FBlock::paragraph)),
                Some(Block::Grid(table)) => stack.push(cells(table)),
                None => {
                    stack.pop();
                }
            }
        }
    }

    fn table(&mut self, table: &Table, options: FlowOpts, depth: usize, story_depth: usize) -> FTable {
        let style = table.props.style.as_deref().and_then(|id| self.doc.styles.table_style(id));
        let bake = options.paras || options.cell_paragraph_margins;
        let grid = table.cols();
        let mut spans = HashMap::new();
        let mut active = HashMap::new();
        // Count vertical merge spans in reverse. A malformed merge cannot trigger repeated scans.
        for (index, row) in table.rows.iter().enumerate().rev() {
            let mut column = row.first_grid();
            let mut above = HashMap::new();
            for cell in &row.cells {
                let count = active.get(&column).copied().unwrap_or(0u32);
                match cell.props.vmerge {
                    VMerge::Continue => {
                        above.insert(column, count.saturating_add(1));
                    }
                    VMerge::Restart => {
                        spans.insert((index, column), count.saturating_add(1));
                    }
                    _ => {}
                }
                column += cell.span();
            }
            active = above;
        }
        let rows = table
            .rows
            .iter()
            .enumerate()
            .map(|(row_idx, row)| {
                let header = row.props.header
                    || row_idx == 0
                        && table.rows.len() > 1
                        && style.is_some()
                        && table.props.look.includes(skaf_docs_reader_model::props::TableLookOption::HeaderRow);
                let mut result = vec![Cell::default(); row.first_grid().min(skaf_docs_reader_model::table::MAX_COLS)];
                let mut column = row.first_grid();
                for model in &row.cells {
                    let span = model.span();
                    let patch = bake.then(|| CellPatch::at(table, style.as_ref(), row_idx, column, span, grid, model));
                    let modified = patch.as_ref().and_then(|style| style.cell_text(self.doc, &model.blocks, options.cell_paragraph_margins));
                    let blocks = self.blocks(modified.as_ref().unwrap_or(&model.blocks), options, depth + 1, story_depth);
                    let picture = if options.paras {
                        model.props.picture.as_deref().and_then(|picture| {
                            Some(Box::new(CellPic {
                                img: self.image(&picture.media, picture.size[0], picture.size[1])?,
                                repeat: picture.repeat,
                                align: picture.align,
                            }))
                        })
                    } else {
                        None
                    };
                    result.push(Cell {
                        blocks,
                        header,
                        colspan: span as u32,
                        rowspan: spans.get(&(row_idx, column)).copied().unwrap_or(1),
                        covered: model.props.vmerge == VMerge::Continue,
                        vmerge_restart: model.props.vmerge == VMerge::Restart,
                        shading: model.props.shading.or_else(|| patch.as_ref()?.shading),
                        borders: patch.as_ref().map(|style| style.borders).or(model.props.borders),
                        valign: model.props.valign.or_else(|| patch.as_ref()?.valign),
                        margins: options.paras.then(|| model.props.resolved_margins(table.props.cell_margins.unwrap_or([0., 5.4, 0., 5.4]))),
                        direction: model.props.text_direction,
                        picture,
                        ..Cell::default()
                    });
                    column += span;
                }
                result
            })
            .collect();
        let extra = if options.paras {
            Some(Box::new(TableExtra {
                align: table.props.align,
                width: table.props.width,
                width_pct: table.props.width_pct,
                heights: table
                    .rows
                    .iter()
                    .map(|row| match (row.props.height, row.props.height_rule) {
                        (Some(height), HeightRule::Exact) => Some((height, true)),
                        (Some(height), HeightRule::AtLeast) => Some((height, false)),
                        _ => None,
                    })
                    .collect(),
                keep_rows: table.rows.iter().map(|row| row.props.cant_split).collect(),
                fixed: table.props.fixed,
                rtl: table.props.bidi_visual,
                space: [table.props.space_before, table.props.space_after],
                header_rows: table.rows.iter().take_while(|row| row.props.header).count(),
            }))
        } else {
            table.props.bidi_visual.then(|| Box::new(TableExtra { rtl: true, ..TableExtra::default() }))
        };
        let styled = table.props.style.is_some();
        let borderless = !styled
            && !table.props.borders.is_some_and(|b| b.any_visible())
            && table.rows.iter().flat_map(|r| &r.cells).all(|cell| cell.props.borders.is_none_or(|b| !b.any_visible()));
        let kept = (options.paras && depth == 0).then(|| self.doc.kept.of("odt")).flatten();
        FTable {
            rows,
            widths: table.grid.clone(),
            extra,
            borderless,
            kept: kept.and_then(|data| data.table(table)).cloned(),
            wrap: kept.and_then(|data| data.table_wrap(table)).cloned().map(Box::new),
        }
    }
}

struct CellPatch {
    shading: Option<skaf_docs_reader_model::Rgb>,
    valign: Option<VAlign>,
    borders: Borders,
    chr: CharProps,
    para: ParaProps,
}

impl CellPatch {
    fn at(
        table: &Table,
        style: Option<&TableStyleProps>,
        row_index: usize,
        column: usize,
        span: usize,
        columns: usize,
        cell: &skaf_docs_reader_model::Cell,
    ) -> Self {
        let row = &table.rows[row_index];
        let mut patch = Self {
            shading: None,
            valign: None,
            borders: Borders::default(),
            chr: CharProps::default(),
            para: style.map(|style| style.text.paragraph.clone()).unwrap_or_default(),
        };
        let mut outlines = Vec::new();
        let mut edges = Borders::default();
        if let Some(style) = style {
            edges = style.parts.borders.unwrap_or_default();
            let bands = (style.parts.band_size.unwrap_or(0), style.parts.col_band_size.unwrap_or(0));
            let parts = PartSet::of_cell(&table.props.look, bands, (row_index, table.rows.len()), (column, span, columns));
            for part in parts.iter() {
                let format = style.part(part);
                patch.shading = format.fill.or(patch.shading);
                patch.valign = format.v_align.or(patch.valign);
                patch.chr.overlay(&format.chr);
                patch.para.align = format.align.or(patch.para.align);
                if part != TablePart::WholeTable
                    && let Some(borders) = format.borders
                {
                    outlines.push((part, borders));
                }
            }
        }
        if let Some(override_edges) = &table.props.borders {
            edges.overlay(override_edges);
        }
        let left = column == row.first_grid();
        let right = column.saturating_add(span) >= columns.saturating_sub(row.grid_after());
        let top = row_index == 0;
        let bottom = row_index + 1 == table.rows.len();
        let conditional = part_borders(&outlines, (row_index, table.rows.len()), (left, right));
        let row = row.props.exceptions.as_ref().and_then(|props| props.borders).unwrap_or_default();
        let direct = cell.props.borders.unwrap_or_default();
        let none = Border { style: BorderStyle::None, color: None, metrics: From::from((0., 0.)) };
        let edge =
            |direct: Option<_>, row: Option<_>, conditional: Option<_>, table: Option<_>| direct.or(row).or(conditional).or(table).or(Some(none));
        patch.borders = Borders {
            outer: [
                edge(
                    direct.outer[0],
                    if top { row.outer[0] } else { row.seams[0] },
                    conditional.outer[0],
                    if top { edges.outer[0] } else { edges.seams[0] },
                ),
                edge(
                    direct.outer[1],
                    if right { row.outer[1] } else { row.seams[1] },
                    if right { conditional.outer[1] } else { conditional.seams[1] },
                    if right { edges.outer[1] } else { edges.seams[1] },
                ),
                edge(
                    direct.outer[2],
                    if bottom { row.outer[2] } else { row.seams[0] },
                    conditional.outer[2],
                    if bottom { edges.outer[2] } else { edges.seams[0] },
                ),
                edge(
                    direct.outer[3],
                    if left { row.outer[3] } else { row.seams[1] },
                    if left { conditional.outer[3] } else { conditional.seams[1] },
                    if left { edges.outer[3] } else { edges.seams[1] },
                ),
            ],
            seams: [None, None],
        };
        patch
    }

    fn cell_text(&self, doc: &Document, blocks: &Blocks, margins: bool) -> Option<Blocks> {
        if self.chr.is_empty() && self.para.is_empty() && !margins {
            return None;
        }
        Some(
            blocks
                .iter()
                .enumerate()
                .map(|(index, block)| {
                    let Some(original) = block.as_para() else {
                        return Arc::clone(block);
                    };
                    let mut para = original.clone();
                    if !self.chr.is_empty() {
                        let style = para.props.style.as_deref();
                        let patch = |props: &CharProps| doc.styles.table_char_patch(style, props.style.as_deref(), &self.chr).overlaid(props);
                        for run in &mut para.runs {
                            run.props = patch(&run.props);
                        }
                        para.mark = patch(&para.mark);
                    }
                    if !self.para.is_empty() {
                        let mut props = doc.styles.table_para_patch(&para.props, &self.para).overlaid(&para.props);
                        props.list_item = para.props.list_item;
                        para.props = props;
                    }
                    if margins {
                        let resolved = doc.styles.resolve_para(&para.props);
                        para.props.space_before = Some(if resolved.before_auto && index == 0 { 0. } else { resolved.space_before });
                        para.props.space_after = Some(if resolved.after_auto && index + 1 == blocks.len() { 0. } else { resolved.space_after });
                        para.props.line_spacing = Some(resolved.line_spacing);
                    }
                    skaf_docs_reader_model::para_block(para)
                })
                .collect(),
        )
    }
}

fn kept_index(doc: &Document, blocks: &Blocks, at: usize) -> Option<(usize, Arc<str>)> {
    let (length, hash, xml) = doc.kept.of("odt")?.index(blocks.get(at)?.as_para()?)?;
    if *length == 0 {
        return None;
    }
    let slice = blocks.get(at..at.checked_add(*length)?)?;
    if slice.iter().any(|block| block.as_para().is_none()) {
        return None;
    }
    let seen_hash = skaf_docs_reader_model::kept::run_fingerprint(slice.iter().filter_map(|block| block.as_para()));
    (seen_hash == *hash).then(|| (*length, xml.clone()))
}

struct ActiveControl {
    control: Box<ContentControl>,
    text: String,
    format: Option<Fmt>,
}

fn simple_control(kind: &ControlKind) -> bool {
    matches!(
        kind,
        ControlKind::Text { .. }
            | ControlKind::CheckBox { .. }
            | ControlKind::DropDown { .. }
            | ControlKind::ComboBox { .. }
            | ControlKind::Date { .. }
    )
}

fn flush_text(control: &mut Option<ActiveControl>, para: &mut Para, pending: &mut String, format: &Fmt) {
    if let Some(control) = control {
        control.text.push_str(pending);
        control.format.get_or_insert_with(|| format.clone());
    } else {
        para.push_text(pending, format);
    }
    pending.clear();
}

fn finish_control(control: &mut Option<ActiveControl>, para: &mut Para, format: &Fmt, closed: bool) {
    if let Some(control) = control.take() {
        let format = control.format.unwrap_or_else(|| format.clone());
        if closed {
            para.inlines.push(Inline::Control { control: control.control, text: control.text, fmt: format });
        } else {
            para.push_text(&control.text, &format);
        }
    }
}

fn placement(value: &Float) -> Option<Box<Float>> {
    let angle = value.rot.rem_euclid(360.);
    (value.wrap != Wrap::Inline || (0.001..359.999).contains(&angle) || value.flip_h || value.flip_v || value.z != 0).then(|| Box::new(value.clone()))
}

fn placement_mut(item: &mut Inline) -> Option<&mut Option<Box<Float>>> {
    Some(match item {
        Inline::Image(image) => &mut image.float,
        Inline::Chart(chart) => &mut chart.float,
        Inline::Shape { float, .. } | Inline::Group { float, .. } => float,
        _ => return None,
    })
}

fn valid_line(color: Option<skaf_docs_reader_model::Rgb>, width: f32) -> Option<(skaf_docs_reader_model::Rgb, f32)> {
    color.filter(|_| width.is_finite() && width > 0.).map(|color| (color, width.min(12.)))
}

fn valid_rect(rect: &[f32; 4]) -> bool {
    rect.iter().all(|coord| coord.is_finite()) && rect[2] >= 0. && rect[3] >= 0.
}

fn ratio(outer: f32, inner: f32) -> f32 {
    let ratio = outer / inner;
    if ratio.is_finite() && ratio > 0. { ratio } else { 1. }
}

fn frame_path(w: f32, h: f32, corner: Option<u32>) -> skaf_docs_reader_model::freeform::Freeform {
    use skaf_docs_reader_model::freeform::{FreePath, Freeform};
    let (w, h) = (finite(w).max(0.), finite(h).max(0.));
    let edge = skaf_docs_reader_model::connector::frame_width(corner, w, h);
    let mut paths = vec![FreePath { pts: vec![[0., 0.], [w, 0.], [w, h], [0., h]], closed: true }];
    let (right, bottom) = (w - edge, h - edge);
    if right > edge && bottom > edge {
        paths.push(FreePath { pts: vec![[edge, edge], [edge, bottom], [right, bottom], [right, edge]], closed: true });
    }
    Freeform { w, h, paths, ..Freeform::default() }
}
