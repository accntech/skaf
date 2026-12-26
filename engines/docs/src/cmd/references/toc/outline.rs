use super::super::{Counters, LevelSuffix, NumFormat};
use super::{FieldCode, Paragraph, Path, Session, StoryRef, heading_style_level, level_range};
use skaf_docs_model::{Document, InlineObject, ParaProps};

pub(super) struct Entry {
    pub path: Path,
    pub rank: u8,
    pub title: String,
    pub byte: usize,
}

struct Filter<'a> {
    headings: Option<(u8, u8)>,
    outline: bool,
    custom: Vec<(&'a str, u8)>,
    category: Option<&'a str>,
    include: (u8, u8),
}

impl<'a> Filter<'a> {
    fn parse(field: &'a FieldCode) -> Self {
        let limits = |key| field.arg(key).and_then(level_range).unwrap_or((1, 9));
        let mut custom = Vec::new();
        if let Some(mapping) = field.arg('t') {
            let mut tokens = mapping.split([';', ',']).map(str::trim);
            while let (Some(name), Some(level)) = (tokens.next(), tokens.next()) {
                if let Ok(rank) = level.parse::<u8>() {
                    custom.push((name, rank.clamp(1, 9)));
                }
            }
        }
        Self {
            custom,
            include: limits('l'),
            category: field.has('f').then(|| field.arg('f').unwrap_or_default()),
            outline: field.has('u'),
            headings: field.has('o').then(|| limits('o')),
        }
    }

    fn level(&self, doc: &Document, para: &Paragraph, style: &str) -> Option<u8> {
        if !self.custom.is_empty() {
            let human = doc.styles.get(style).map(|s| s.name.as_str());
            if let Some((_, level)) =
                self.custom.iter().find(|(name, _)| *name == style || human.is_some_and(|label| label.eq_ignore_ascii_case(name)))
            {
                return Some(*level);
            }
        }
        if self.outline
            && let Some(explicit) = para.props.outline_level
        {
            if explicit == 9 {
                return None;
            }
            if explicit < self.headings.map_or(9, |(_, max)| max) {
                return Some(explicit + 1);
            }
        }
        let (first, last) = self.headings?;
        let rank = heading_style_level(para).or_else(|| {
            let request = ParaProps { style: para.props.style.clone(), ..ParaProps::default() };
            doc.styles.resolve_para(&request).outline_level?.checked_add(1)
        })?;
        (first..=last).contains(&rank).then_some(rank)
    }

    fn markers(&self, para: &Paragraph, route: &[u32], selected: std::ops::Range<usize>, list: &mut Vec<Entry>) {
        let Some(group) = self.category else { return };
        if para.objects.is_empty() {
            return;
        }
        for (byte, item) in para.objects_with_offsets() {
            if !selected.contains(&byte) {
                continue;
            }
            let InlineObject::Field { instr, .. } = item else { continue };
            let field = FieldCode::parse(instr);
            if field.name != "TC" || (!group.is_empty() && !field.arg('f').unwrap_or("C").eq_ignore_ascii_case(group)) {
                continue;
            }
            let rank = field.arg('l').and_then(|s| s.trim().parse::<u8>().ok()).unwrap_or(1).clamp(1, 9);
            let Some(title) = field.args.first().map(|s| s.trim()).filter(|s| !s.is_empty()) else { continue };
            if rank >= self.include.0 && rank <= self.include.1 {
                list.push(Entry { byte, title: title.into(), rank, path: Path(route.to_vec()) });
            }
        }
    }
}

struct Bounds {
    first: Vec<u32>,
    begin: usize,
    last: Vec<u32>,
    end: usize,
}
impl Bounds {
    fn find(doc: &Document, key: &str) -> Option<Self> {
        let mut start = None;
        let mut bounds = None;
        doc.visit_paragraphs(StoryRef::Body, |route, para| {
            if bounds.is_some() || para.objects.is_empty() {
                return;
            }
            for (at, object) in para.objects_with_offsets() {
                match object {
                    InlineObject::BookmarkStart { name } if key == name && start.is_none() => {
                        start = Some((route.to_vec(), at + super::OBJ.len_utf8()));
                    }
                    InlineObject::BookmarkEnd { name } if key == name => {
                        if let Some((first, begin)) = start.take() {
                            bounds = Some(Self { first, begin, last: route.to_vec(), end: at });
                            break;
                        }
                    }
                    _ => {}
                }
            }
        });
        bounds
    }
    fn intersection(&self, route: &[u32], length: usize) -> std::ops::Range<usize> {
        if route < self.first.as_slice() || route > self.last.as_slice() {
            return 0..0;
        }
        let start = if route == self.first { self.begin } else { 0 };
        let end = if route == self.last { self.end } else { length };
        start..end
    }
}

pub(super) fn scan(editor: &Session, field: &FieldCode, top_only: bool) -> Vec<Entry> {
    let doc = &editor.doc;
    let scope = if field.has('b') {
        let Some(bounds) = field.arg('b').and_then(|name| Bounds::find(doc, name)) else { return Vec::new() };
        Some(bounds)
    } else {
        None
    };
    let keep_tabs = field.has('w');
    let keep_breaks = field.has('x');
    let filter = Filter::parse(field);
    let mut numbering = Counters::default();
    let mut index = None;
    let mut entries = Vec::new();
    let mut reset = false;
    doc.visit_paragraphs(StoryRef::Body, |route, para| {
        if reset {
            numbering.section_break(&doc.numbering);
        }
        reset = para.section.is_some();
        // Every list item participates, even if the active table omits it.
        let token = para.props.numbering.or_else(|| doc.styles.resolve_para(&para.props).numbering);
        let prefix = token.filter(|id| id.num() != 0).and_then(|id| {
            numbering.next_label_indexed(
                index.get_or_insert_with(|| skaf_docs_model::numbering::NumberingIndex::new(&doc.numbering)),
                id.num(),
                id.level(),
            )
        });
        let selected = scope.as_ref().map_or(0..para.len(), |scope| scope.intersection(route, para.len()));
        if selected.is_empty() {
            return;
        }
        let id = para.props.style.as_deref().unwrap_or("Normal");
        if id.starts_with("TOC") || top_only && route.len() != 1 {
            return;
        }
        if let Some(rank) = filter.level(doc, para, id) {
            let raw = para.plain_text_in(selected.clone()).unwrap_or_default().replace(
                |ch| match ch {
                    '\t' => !keep_tabs,
                    '\n' | '\x0b' => !keep_breaks,
                    '\x0c' => true,
                    _ => false,
                },
                " ",
            );
            let label = raw.trim();
            if !label.is_empty() {
                let mut title = String::new();
                if let Some((value, definition)) = prefix
                    && !value.is_empty()
                    && !matches!(definition.format, NumFormat::None | NumFormat::Bullet)
                {
                    title = value;
                    match definition.suffix {
                        LevelSuffix::Space => title.push(' '),
                        LevelSuffix::Tab => title.push('\t'),
                        LevelSuffix::Nothing => {}
                    }
                }
                title.push_str(label);
                let byte = para.text.len() - para.text.trim_start_matches('\x0c').len();
                entries.push(Entry { rank, title, byte: byte.max(selected.start), path: Path(route.to_vec()) });
            }
        }
        filter.markers(para, route, selected, &mut entries);
    });
    entries
}
