use crate::export::Fit;
use crate::glyphs::{baseline, cluster_ends, glyph_id, glyph_outlines};
use crate::options::{PdfError, PdfOptions};
use crate::paint::{fill, ok, rect_path};
use crate::picture::{Vector, build_vector, load_image};
use crate::tags::{Role, TagEntry, TagSource, build_tag_tree, figure_alt, holds_picture, holds_text};
use crate::{
    Arc, Artifact, ArtifactType, ContentTag, DocLayout, DocPath, Document, Draw, FaceRef, FillRule, Font, HashMap, HashSet, Identifier, Image,
    InlineObject, ItemDisplay, KrillaGlyph, Node, NonZeroU16, Page, Placed, Point, Rect, SpanTag, StoryRef, Surface, Tag, TagGroup, TagKind, TagTree,
    Transform,
};
use skaf_docs_model::picfx::PicFx;
use std::cell::OnceCell;

mod draw;
use draw::TextClip;
mod nav;
mod objects;
use objects::ObjectLookup;
mod text;

/// Where the PDF structure tree refers to a link annotation.
#[derive(Clone, Copy)]
pub(crate) struct LinkTag {
    pub(crate) group: Option<(usize, usize)>,
    pub(crate) at: (usize, usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LinkMerge {
    Separate,
    Horizontal,
    Turned,
}

pub(crate) struct LinkRect {
    bounds: [f32; 4],
    quad: Option<krilla::geom::Quadrilateral>,
    target: String,
    merge: LinkMerge,
    tag: Option<(usize, usize)>,
    at: (usize, usize),
}

#[derive(Default)]
enum FigureHits {
    #[default]
    Empty,
    One(usize),
    Several,
}

impl FigureHits {
    fn found(&mut self, index: usize) {
        *self = match self {
            Self::Empty => Self::One(index),
            _ => Self::Several,
        };
    }
}

#[derive(Default)]
struct MediaCache {
    bitmap: HashMap<(i32, i32), Option<Image>>,
    vector: OnceCell<Option<Arc<Vector>>>,
}

struct PdfFace {
    source: FaceRef,
    embedded: OnceCell<Option<Font>>,
    codepoints: OnceCell<Arc<HashMap<u32, char>>>,
}

impl PdfFace {
    fn new(source: &FaceRef) -> Self {
        Self { source: source.clone(), embedded: OnceCell::new(), codepoints: OnceCell::new() }
    }

    fn reverse_cmap(&self) -> Arc<HashMap<u32, char>> {
        let invert = || {
            let mut codepoints = HashMap::new();
            for (codepoint, glyph) in self.source.chars() {
                codepoints.entry(glyph).or_insert(codepoint);
            }
            Arc::new(codepoints)
        };
        self.codepoints.get_or_init(invert).clone()
    }
}

pub(crate) struct Exporter<'a> {
    pub(crate) doc: &'a Document,
    lay: &'a DocLayout,
    opts: &'a PdfOptions,
    out_index: HashMap<usize, (usize, Fit)>,
    outlined: &'a HashSet<u32>,
    faces: HashMap<u32, PdfFace>,
    pub(crate) font_error: Option<PdfError>,
    media: HashMap<&'a str, MediaCache>,
    shading_patterns: HashMap<skaf_docs_model::props::Shading, krilla::paint::Paint>,
    objects: ObjectLookup<'a>,

    at: (usize, usize),
    tags: Vec<TagEntry>,
    tag_index: HashMap<StoryRef, HashMap<Arc<[u32]>, usize>>,
    pub(crate) links: Vec<LinkRect>,
    last_link: Option<usize>,
    picture_link_at: HashMap<usize, usize>,
    /// Link hits belong to the figure currently being painted, if any.
    figure_hits: Option<FigureHits>,
    pub(crate) bookmarks: OnceCell<nav::BookmarkDirectory>,
}

/// Krilla keeps the layout face alive for subsetting. Graphics and text share
/// the same backing font allocation, including fonts held by older layouts.
struct FontData(FaceRef);

impl AsRef<[u8]> for FontData {
    fn as_ref(&self) -> &[u8] {
        self.0.data()
    }
}

fn font_for_pdf(face: &FaceRef) -> Result<Option<Font>, PdfError> {
    const MAX_EMBEDDED_FONT: usize = 512 << 20;
    const MAX_AXES: usize = 256;
    if face.data().len() > MAX_EMBEDDED_FONT {
        return Err(PdfError::Write("font exceeds the 512 MiB embedding limit".into()));
    }
    let valid_coordinates = face.coords.len() <= MAX_AXES && face.coords.iter().all(|(_, value)| value.is_finite());
    if !valid_coordinates {
        return Err(PdfError::Write("font variation coordinates must be finite and number at most 256".into()));
    }

    let data: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(FontData(face.clone()));
    let font = if face.is_variable() {
        let coordinates: Vec<_> = face.coords.iter().map(|(axis, position)| (krilla::text::Tag::new(axis), *position)).collect();
        Font::new_variable(data.into(), face.index(), &coordinates)
    } else {
        Font::new(data.into(), face.index())
    };
    Ok(font)
}

impl<'a> Exporter<'a> {
    pub(crate) fn new(
        doc: &'a Document,
        lay: &'a DocLayout,
        opts: &'a PdfOptions,
        outlined: &'a HashSet<u32>,
        out_index: HashMap<usize, (usize, Fit)>,
    ) -> Self {
        Self {
            doc,
            lay,
            opts,
            outlined,
            out_index,
            objects: ObjectLookup::new(doc),
            faces: HashMap::default(),
            media: HashMap::default(),
            shading_patterns: HashMap::new(),
            font_error: None,
            tags: Vec::default(),
            tag_index: HashMap::default(),
            at: (0, 0),
            links: Vec::default(),
            last_link: None,
            picture_link_at: HashMap::default(),
            figure_hits: None,
            bookmarks: OnceCell::new(),
        }
    }
}

impl Exporter<'_> {
    fn font(&mut self, face: &FaceRef) -> Option<Font> {
        if self.outlined.contains(&face.id()) {
            return None;
        }
        let entry = self.faces.entry(face.id()).or_insert_with(|| PdfFace::new(face));
        let embed = || match font_for_pdf(&entry.source) {
            Ok(font) => font,
            Err(error) => {
                self.font_error.get_or_insert(error);
                None
            }
        };
        entry.embedded.get_or_init(embed).clone()
    }

    fn cmap(&mut self, face: &FaceRef) -> Arc<HashMap<u32, char>> {
        self.faces.entry(face.id()).or_insert_with(|| PdfFace::new(face)).reverse_cmap()
    }

    pub(crate) fn source_for_font(&self, font: &Font) -> Option<(u32, &FaceRef)> {
        self.faces.iter().find_map(|(&id, entry)| match entry.embedded.get() {
            Some(Some(embedded)) if embedded == font => Some((id, &entry.source)),
            _ => None,
        })
    }

    pub(crate) fn embedded_faces(&self) -> impl Iterator<Item = &FaceRef> + Clone {
        self.faces.values().filter_map(|entry| matches!(entry.embedded.get(), Some(Some(_))).then_some(&entry.source))
    }

    fn vector(&mut self, key: &str) -> Option<Arc<Vector>> {
        if let Some(cached) = self.media.get(key).and_then(|media| media.vector.get()) {
            return cached.clone();
        }
        let (name, bytes) = self.doc.media.get_key_value(key)?;
        self.media
            .entry(name)
            .or_default()
            .vector
            .get_or_init(|| {
                if !skaf_docs_metafile::is_metafile(bytes) {
                    return None;
                }
                let vector = build_vector(bytes).map(Arc::new);
                if vector.is_none() {
                    log::warn!("PDF could not parse metafile {name:?}");
                }
                vector
            })
            .clone()
    }

    fn image(&mut self, key: &str, fx: PicFx) -> Option<Image> {
        let fx = fx.clamped();
        let correction = (fx.bright, fx.contrast);
        if let Some(cached) = self.media.get(key).and_then(|media| media.bitmap.get(&correction)) {
            return cached.clone();
        }
        let (name, bytes) = self.doc.media.get_key_value(key)?;
        self.media
            .entry(name)
            .or_default()
            .bitmap
            .entry(correction)
            .or_insert_with(|| {
                let image = load_image(bytes, fx);
                if image.is_none() {
                    log::warn!("PDF could not decode picture {name:?}");
                }
                image
            })
            .clone()
    }

    /// Run a paint operation and connect its marked content to the correct
    /// structure element. In untagged exports this has no PDF side effects.
    fn tagged(&mut self, canvas: &mut Surface, role: Role, alt: Option<&str>, paint: impl FnOnce(&mut Self, &mut Surface)) {
        if !self.opts.tagged_output() {
            paint(self, canvas);
            return;
        }
        let mut outer = None;
        let marker = match role {
            Role::Artifact(kind) => ContentTag::Artifact(Artifact::new(kind, None)),
            Role::Para(_) => ContentTag::Span(SpanTag::empty()),
            Role::Anchored { .. } | Role::Illustration => {
                outer = self.figure_hits.replace(FigureHits::Empty);
                ContentTag::Other
            }
        };
        let identifier = canvas.start_tagged(marker);
        paint(self, canvas);
        canvas.end_tagged();
        match role {
            Role::Artifact(_) => {}
            Role::Para(index) => {
                if let Some(entry) = self.tags.get_mut(index) {
                    entry.children.push(Node::Leaf(identifier));
                }
            }
            figure => {
                let origin = match figure {
                    Role::Anchored { story, path } => Some((story, path)),
                    _ => None,
                };
                let hits = std::mem::replace(&mut self.figure_hits, outer).unwrap_or_default();
                self.add_figure(identifier, origin, alt, hits);
            }
        }
    }

    fn add_figure(&mut self, content: Identifier, origin: Option<(StoryRef, &DocPath)>, description: Option<&str>, hits: FigureHits) {
        let accessible_name = description.filter(|name| !name.is_empty()).unwrap_or("picture");
        let figure = TagGroup::with_children(Tag::Figure(Some(accessible_name.to_owned())), vec![Node::Leaf(content)]);
        let entry = self.tags.len();
        let link = match hits {
            FigureHits::One(index) => self.links.get_mut(index),
            _ => None,
        };
        let group = if let Some(link) = link {
            link.tag = Some((entry, 0));
            TagGroup::with_children(Tag::Link, vec![Node::Group(figure)])
        } else {
            figure
        };
        let source = origin.filter(|(story, path)| matches!(story, StoryRef(Some(_))) || path.0.len() >= 4).map(|(story, path)| TagSource {
            story,
            indices: self
                .tag_index
                .get(&story)
                .and_then(|paths| paths.get_key_value(path.0.as_slice()))
                .map_or_else(|| Arc::from(path.0.as_slice()), |(indices, _)| Arc::clone(indices)),
        });
        self.tags.push(TagEntry { kind: Tag::Div.into(), children: vec![Node::Group(group)], source, at: self.at });
    }

    fn draw_group(&mut self, canvas: &mut Surface, group: &[Draw], role: Role, label: Option<&str>) {
        self.tagged(canvas, role, label, |writer, canvas| {
            for draw in group {
                writer.draw(canvas, draw);
            }
        });
    }

    fn draw_one(&mut self, canvas: &mut Surface, draw: &Draw, role: Role, label: Option<&str>) {
        self.draw_group(canvas, std::slice::from_ref(draw), role, label);
    }

    /// Walk a rotated or clipped group, putting individual picture records
    /// into separate figures and leaving each ornament as an artifact.
    fn rotated_pictures(&mut self, canvas: &mut Surface, root: &Draw, source: Option<(StoryRef, &DocPath)>) {
        let mut remaining: Vec<std::slice::Iter<'_, Draw>> = Vec::new();
        let mut items = std::slice::from_ref(root).iter();
        loop {
            let Some(item) = items.next() else {
                let Some(parent) = remaining.pop() else { break };
                canvas.pop();
                items = parent;
                continue;
            };
            let children = match item {
                Draw::Rotated { cx, cy, spin, items } if ok(*cx) && ok(*cy) => {
                    let [a, b, c, d, e, f] = spin.matrix(*cx, *cy);
                    canvas.push_transform(&Transform::from_row(a, b, c, d, e, f));
                    items
                }
                Draw::Rotated { .. } => continue,
                Draw::Clip { rect, items } => {
                    let Some(boundary) = rect_path(rect) else { continue };
                    canvas.push_clip_path(&boundary, &FillRule::NonZero);
                    items
                }
                Draw::Image { alt, decorative: false, .. } => {
                    self.draw_one(canvas, item, Role::figure(source), Some(alt));
                    continue;
                }
                Draw::Figure { alt, draws, .. } => {
                    self.draw_group(canvas, draws, Role::figure(source), Some(alt));
                    continue;
                }
                _ => {
                    self.draw_one(canvas, item, Role::Artifact(ArtifactType::Other), None);
                    continue;
                }
            };
            remaining.push(items);
            items = children.iter();
        }
    }

    fn attach_para_link(&mut self, paragraph: usize, mark: Identifier) {
        let matched = self.last_link.take().and_then(|link| self.links.get_mut(link));
        if let Some(link) = matched {
            let prior = link.tag.and_then(|(entry, child)| self.tags.get_mut(entry)?.children.get_mut(child));
            if let Some(Node::Group(group)) = prior {
                group.push(Node::Leaf(mark));
                return;
            }
            if let Some(entry) = self.tags.get_mut(paragraph) {
                link.tag = Some((paragraph, entry.children.len()));
                let group = TagGroup::with_children(Tag::Link, vec![Node::Leaf(mark)]);
                entry.children.push(Node::Group(group));
            }
        } else if let Some(entry) = self.tags.get_mut(paragraph) {
            entry.children.push(Node::Leaf(mark));
        }
    }

    pub(crate) fn attach_link_annotation(&mut self, link: LinkTag, annotation: Identifier) {
        let node = Node::Leaf(annotation);
        if let Some((entry, child)) = link.group
            && let Some(Node::Group(group)) = self.tags.get_mut(entry).and_then(|entry| entry.children.get_mut(child))
        {
            group.children.insert(0, node);
            return;
        }
        let group = TagGroup::with_children(Tag::Link, vec![node]);
        self.tags.push(TagEntry { kind: Tag::Div.into(), children: vec![Node::Group(group)], source: None, at: link.at });
    }

    fn line_item(&mut self, canvas: &mut Surface, draw: &Draw, entry: usize, source: (StoryRef, &DocPath), parent: Option<&TextClip<'_>>) {
        let artifact = Role::Artifact(ArtifactType::Other);
        let figure = Role::figure(Some(source));
        let paragraph = Role::Para(entry);
        match draw {
            Draw::Glyphs { .. } => self.draw_line_glyphs(canvas, draw, entry, None),
            Draw::Image { alt, decorative, .. } => {
                let (role, name) = if *decorative { (artifact, None) } else { (figure, Some(alt.as_str())) };
                self.draw_one(canvas, draw, role, name);
            }
            Draw::Rotated { items, .. } if items.iter().any(holds_picture) => self.rotated_pictures(canvas, draw, Some(source)),
            Draw::Turned { .. } | Draw::Rotated { .. } if self.opts.links && draw::has_turned_link(draw) => {
                self.draw_linked_turn(canvas, draw, entry, parent);
            }
            Draw::Clip { rect, items } => {
                if let Some(boundary) = rect_path(rect) {
                    canvas.push_clip_path(&boundary, &FillRule::NonZero);
                    let current = TextClip::new(rect, kurbo::Affine::IDENTITY, parent);
                    for member in items {
                        self.line_item(canvas, member, entry, source, Some(&current));
                    }
                    canvas.pop();
                }
            }
            Draw::Turned { .. } => self.draw_one(canvas, draw, paragraph, None),
            Draw::Rotated { items, .. } if items.iter().any(holds_text) => self.draw_one(canvas, draw, paragraph, None),
            Draw::Figure { alt, kind, draws: members } => self.draw_group(canvas, members, figure, Some(figure_alt(alt, *kind))),
            _ => self.draw_one(canvas, draw, artifact, None),
        }
    }

    pub(crate) fn page(&mut self, canvas: &mut Surface, page: &Page, width: f32, height: f32) {
        self.at = (self.at.0.saturating_add(1), 0);
        self.tag_index.clear();
        let document = self.doc;
        let settings = &document.settings;
        let artifact = Role::Artifact(ArtifactType::Other);

        if let Some(rgb) = settings.page_color {
            let background = Draw::Fill { rect: Rect::new(0.0, 0.0, width, height), color: rgb, alpha: 1.0, text_bg: false };
            self.draw_one(canvas, &background, artifact, None);
        }
        if let Some(picture) = &settings.page_picture {
            self.tagged(canvas, artifact, None, |writer, canvas| writer.page_picture(canvas, picture, width, height));
        }
        if let Some(mark) = &settings.watermark
            && !mark.typography.text.trim().is_empty()
        {
            self.tagged(canvas, Role::Artifact(ArtifactType::Watermark), None, |writer, canvas| {
                writer.watermark(canvas, mark, width, height, page.body)
            });
        }

        let display = ItemDisplay::new(document, page);
        let options = self.opts.display_options();
        let bounds = kurbo::Rect::from_origin_size((0.0, 0.0), (f64::from(page.w), f64::from(page.h)));
        for (order, band) in [(0, &page.header), (usize::MAX, &page.footer)] {
            self.at.1 = order;
            for item in band {
                let commands = display.draws(item, &options);
                self.picture_links(&commands, bounds);
                self.draw_group(canvas, &commands, artifact, None);
            }
        }
        for (slot, item) in page.items.iter().enumerate() {
            self.at.1 = page.reading.get(slot).copied().unwrap_or(slot).saturating_add(1).min(usize::MAX - 1);
            let commands = display.draws(item, &options);
            self.picture_links(&commands, bounds);
            self.paint_body_item(canvas, item, &commands);
        }
    }

    fn paint_body_item(&mut self, canvas: &mut Surface, item: &Placed, commands: &[Draw]) {
        let artifact = Role::Artifact(ArtifactType::Other);
        match item {
            Placed::Lines { story, path, para, l0, l1, .. } if *story != skaf_docs_layout::DECOR_STORY || !path.0.is_empty() => {
                let entry = self.entry(*story, path, para, *l0..*l1);
                for draw in visual_text_order(commands) {
                    self.line_item(canvas, draw, entry, (*story, path), None);
                }
            }
            Placed::Image { story, path, off, .. } => {
                let object = self.objects.get(*story, path, *off);
                let kind = if *off == usize::MAX || object.is_some_and(InlineObject::is_decorative) {
                    artifact
                } else {
                    Role::Anchored { story: *story, path }
                };
                let label = match object {
                    Some(InlineObject::Image { alt, .. }) => Some(alt.as_str()),
                    _ => None,
                };
                self.draw_group(canvas, commands, kind, label);
            }
            Placed::Shape { alt, .. } if !alt.is_empty() => self.draw_group(canvas, commands, Role::Illustration, Some(alt)),
            Placed::Graphic { story, path, off, graphic, .. } => {
                let authored = match self.objects.get(*story, path, *off) {
                    Some(InlineObject::Graphic { alt, .. }) => alt,
                    _ => "",
                };
                let label = figure_alt(authored, Some(graphic.kind));
                self.draw_group(canvas, commands, Role::Anchored { story: *story, path }, Some(label));
            }
            _ => self.draw_group(canvas, commands, artifact, None),
        }
    }

    fn title_text(&self, paragraph: &skaf_docs_model::Paragraph, laid_out: &skaf_docs_layout::para::ParaLayout) -> String {
        if self.opts.include_markup {
            return paragraph.text_without(&laid_out.left_out);
        }
        let mut hidden = paragraph.deleted_ranges();
        hidden.extend_from_slice(&laid_out.left_out);
        paragraph.text_without(&hidden)
    }

    fn entry(&mut self, story: StoryRef, path: &DocPath, paragraph: &skaf_docs_layout::para::ParaLayout, lines: std::ops::Range<usize>) -> usize {
        let previous = self.tag_index.get(&story).and_then(|story| story.get(path.0.as_slice())).copied();
        let needs_heading = match previous.and_then(|index| self.tags.get(index)) {
            Some(entry) => !matches!(entry.kind, TagKind::Hn(..)),
            None => true,
        };
        let heading = if needs_heading {
            self.doc.para(story, path).and_then(|source| {
                let level = self.doc.styles.resolve_para(&source.props).outline_level?;
                if level >= 6 || !lines.contains(&nav::first_heading_line(paragraph)) {
                    return None;
                }
                let label = self.title_text(source, paragraph).trim().chars().take(200).collect();
                let number = NonZeroU16::new(u16::from(level) + 1).unwrap_or(NonZeroU16::MIN);
                Some(TagKind::from(Tag::Hn(number, Some(label))))
            })
        } else {
            None
        };

        if let Some(index) = previous {
            if let Some(kind) = heading {
                let entry = &mut self.tags[index];
                entry.kind = kind;
                if entry.children.is_empty() {
                    entry.at = self.at;
                }
            }
            return index;
        }
        let index = self.tags.len();
        let indices: Arc<[u32]> = Arc::from(path.0.as_slice());
        self.tag_index.entry(story).or_default().insert(Arc::clone(&indices), index);
        self.tags.push(TagEntry {
            at: self.at,
            source: Some(TagSource { story, indices }),
            children: Vec::new(),
            kind: heading.unwrap_or_else(|| Tag::P.into()),
        });
        index
    }

    pub(crate) fn tag_tree(&mut self) -> TagTree {
        self.tag_index.clear();
        let mut entries = std::mem::take(&mut self.tags);
        entries.sort_by_key(|entry| entry.at);
        build_tag_tree(self.doc, entries)
    }

    /// Fit the glyph run to the watermark box and orient that box on the page.
    fn watermark(&mut self, canvas: &mut Surface, mark: &skaf_docs_model::Watermark, page_w: f32, page_h: f32, area: Rect) {
        let Some((face, source, run)) = skaf_docs_layout::watermark_run(mark, super::WATERMARK_MAX_CHARS) else { return };
        let per_em = face.upem.max(1.0) as f32;
        let advance = run.iter().map(|glyph| glyph.x_advance as f32).sum::<f32>() / per_em;
        let [width, height] = mark.frame(page_w, page_h);
        let size = height.min(2_000.0);
        if ![advance, width, height, size].into_iter().all(|value| value.is_finite() && value > 0.0) {
            return;
        }
        let stretch = width / (size * advance);
        let fraction = (skaf_docs_fonts::word::line_metrics(&face).1 / face.upem.max(1.0)) as f32;
        let (shift_x, shift_y) = (-width / 2.0, height / 2.0 - fraction.clamp(0.0, 1.0) * height);
        let (middle_x, middle_y) =
            if area.w > 0.0 && area.h > 0.0 { (area.x + area.w * 0.5, area.y + area.h * 0.5) } else { (page_w * 0.5, page_h.min(2_000.0) * 0.5) };
        let angle = if mark.placement.diagonal { -std::f32::consts::FRAC_PI_4 } else { 0.0 };
        let (sin, cos) = angle.sin_cos();
        let matrix = [cos * stretch, sin * stretch, -sin, cos, cos * shift_x - sin * shift_y + middle_x, sin * shift_x + cos * shift_y + middle_y];
        if !matrix.into_iter().all(f32::is_finite) {
            return;
        }

        let font = self.font(&face);
        if font.is_none() && !self.outlined.contains(&face.id()) {
            return;
        }
        let [a, b, c, d, e, f] = matrix;
        canvas.push_transform(&Transform::from_row(a, b, c, d, e, f));
        canvas.set_stroke(None);
        let alpha = if mark.ink.semitransparent { 0.5 } else { 1.0 };
        canvas.set_fill(Some(fill(mark.ink.color, alpha)));
        if let Some(font) = font {
            let offsets = run.iter().map(|glyph| glyph.cluster).collect::<Vec<_>>();
            let boundaries = cluster_ends(&offsets, source.len());
            let positioned: Vec<_> = run
                .iter()
                .zip(boundaries)
                .map(|(glyph, until)| {
                    let bytes = glyph.cluster.min(until)..until;
                    KrillaGlyph::new(
                        glyph_id(glyph.gid),
                        glyph.x_advance as f32 / per_em,
                        glyph.offset[0] as f32 / per_em,
                        glyph.offset[1] as f32 / per_em,
                        0.0,
                        bytes,
                        None,
                    )
                })
                .collect();
            canvas.draw_glyphs(Point::from_xy(0.0, 0.0), &positioned, font, &source, size, false);
        } else {
            let unit = size / per_em;
            let glyphs: Vec<_> = run
                .iter()
                .scan(0.0_f32, |pen, glyph| {
                    let placed = (glyph.gid, *pen + glyph.offset[0] as f32 * unit, -(glyph.offset[1] as f32) * unit);
                    *pen += glyph.x_advance as f32 * unit;
                    Some(placed)
                })
                .collect();
            if let Some(outline) = glyph_outlines(&face, size, &glyphs) {
                canvas.draw_path(&outline);
            }
        }
        canvas.set_fill(None);
        canvas.pop();
    }
}

struct TextRunOrder {
    slot: usize,
    baseline: f32,
    size: f32,
    x: f32,
    rtl: bool,
}

/// PDF text extraction expects font runs in visual left-to-right order on
/// mixed-direction lines. Leave decorations in their original slots.
fn visual_text_order(draws: &[Draw]) -> impl Iterator<Item = &Draw> {
    let has_rtl = draws.iter().any(|draw| match draw {
        Draw::Glyphs { glyphs, text, .. } => !glyphs.is_empty() && text.chars().any(skaf_docs_fonts::is_rtl),
        _ => false,
    });
    let mut permutation = None;
    if has_rtl {
        let mut runs = Vec::new();
        for (slot, draw) in draws.iter().enumerate() {
            if let Draw::Glyphs { size, glyphs, text, .. } = draw
                && let Some(baseline) = baseline(glyphs)
            {
                let x = glyphs.iter().map(|&(_, x, _)| x).fold(f32::INFINITY, f32::min);
                runs.push(TextRunOrder { slot, x, baseline, size: *size, rtl: text.chars().any(skaf_docs_fonts::is_rtl) });
            }
        }
        for line in runs.chunk_by(|prior, next| (prior.baseline - next.baseline).abs() < prior.size.max(next.size) / 2.0) {
            if line.len() < 2 || !line.iter().any(|run| run.rtl) {
                continue;
            }
            let sorted = permutation.get_or_insert_with(|| (0..draws.len()).collect::<Vec<usize>>());
            let mut ordered = line.iter().collect::<Vec<_>>();
            ordered.sort_by(|left, right| left.x.total_cmp(&right.x));
            for (before, after) in line.iter().zip(ordered) {
                sorted[before.slot] = after.slot;
            }
        }
    }
    (0..draws.len()).map(move |slot| &draws[permutation.as_ref().map_or(slot, |order| order[slot])])
}
