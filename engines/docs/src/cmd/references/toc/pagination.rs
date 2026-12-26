use super::super::{page_at, page_formats, page_text};
use super::{
    CharProps, CmdError, FieldCode, Paragraph, Path, Pos, Session, StoryRef, TabAlign, TabLeader, TabStop, clear_field, field, level_range, outline,
    top,
};
use skaf_docs_model::{Document, InlineObject, ParaProps, SectionProps, para::OBJ, para_block};
use std::collections::HashSet;

#[derive(Default)]
pub(super) struct Anchors {
    taken: Option<HashSet<u64>>,
    cursor: u64,
}
impl Anchors {
    fn fresh(&mut self, doc: &Document) -> String {
        if self.taken.is_none() {
            let mut ids = HashSet::new();
            doc.visit_paragraphs(StoryRef::Body, |_, p| {
                for obj in &p.objects {
                    if let InlineObject::BookmarkStart { name } = obj
                        && let Some(id) = name.strip_prefix("_Toc").and_then(|n| n.parse::<u64>().ok())
                    {
                        ids.insert(id);
                    }
                }
            });
            self.cursor = ids.iter().copied().max().unwrap_or_default();
            self.taken = Some(ids);
        }
        loop {
            self.cursor = self.cursor.checked_add(1).unwrap_or(1);
            if self.taken.as_mut().is_some_and(|set| set.insert(self.cursor)) {
                return format!("_Toc{:09}", self.cursor);
            }
        }
    }

    pub(super) fn link(&mut self, editor: &mut Session, path: &Path, offset: usize) -> Result<String, CmdError> {
        let story = StoryRef::Body;
        let target = editor.doc.para(story, path).ok_or_else(|| CmdError::Failed("The requested heading has been removed.".into()))?;
        if let Some(InlineObject::BookmarkStart { name }) = target.object_at(offset)
            && name.starts_with("_Toc")
        {
            return Ok(name.clone());
        }
        let limit = target.len();
        let key = self.fresh(&editor.doc);
        let close = InlineObject::BookmarkEnd { name: key.clone() };
        let open = InlineObject::BookmarkStart { name: key.clone() };
        for (off, marker) in [(limit, close), (offset, open)] {
            editor.doc.insert_object(&Pos::new(story, path.clone(), off), marker, &CharProps::default())?;
        }
        for boundary in [&mut editor.sel.drag.start, &mut editor.sel.drag.end] {
            if boundary.story == story && boundary.path == *path && boundary.off != 0 && boundary.off >= offset {
                let markers = 1 + usize::from(boundary.off > limit);
                boundary.off = boundary.off.saturating_add(markers * OBJ.len_utf8());
            }
        }
        Ok(key)
    }
}

pub(super) fn usable(tab: &TabStop) -> bool {
    matches!(tab.appearance.align, TabAlign::Decimal | TabAlign::Center | TabAlign::Left)
}

fn after_number(doc: &Document, props: &ParaProps, number: &str, limit: f32) -> Option<TabStop> {
    let resolved = doc.styles.resolve_para(props);
    let font = doc.styles.resolve_char(props.style.as_deref(), &CharProps::default());
    let face = skaf_docs_fonts::word::resolve(&font.font, font.bold, font.italic).face;
    let no_kern = [skaf_docs_fonts::feature_value(b"kern", 0)];
    let shaping = if font.kerned() { &[][..] } else { &no_kern[..] };
    let units = font.size / face.upem.max(1.) as f32 * font.scale / 100.;
    let glyphs = skaf_docs_fonts::shape(&face, number, shaping, |ch| ch);
    let advance = glyphs.iter().map(|g| g.x_advance as f32 * units).sum::<f32>();
    let gap = font.spacing * skaf_docs_model::cluster::cluster_starts(number).len() as f32;
    let x = resolved.indent_left + resolved.indent_first + advance + gap;
    let between = |v: f32| v > x && v < limit;
    if resolved.indent_first < 0. && between(resolved.indent_left) || resolved.tabs.iter().any(|tab| usable(tab) && between(tab.pos)) {
        return None;
    }
    Some(TabStop { pos: x + 11., appearance: From::from((TabAlign::Left, TabLeader::None)) })
}

struct RowFormat<'a> {
    tabs: &'a [(String, Vec<TabStop>)],
    leader: TabLeader,
    edge: f32,
    separator: &'a str,
}

impl RowFormat<'_> {
    fn make(&self, doc: &Document, item: &outline::Entry, link: Option<&str>, page: Option<&str>) -> Result<Paragraph, CmdError> {
        let id = format!("TOC{}", item.rank);
        let font = CharProps { link: link.map(|s| format!("#{s}")), ..CharProps::default() };
        let mut content = item.title.clone();
        if let Some(label) = page {
            content.push_str(self.separator);
            if link.is_none() {
                content.push_str(label);
            }
        }
        let mut row = Paragraph::with_text(&content, font.clone()).styled(&id);
        if let (Some(key), Some(label)) = (link, page) {
            row.insert_object(row.len(), field(format!("PAGEREF {key} \\h"), label.into()), &font)?;
        }
        row.mark = CharProps::default();
        let numbered = item.title.split_once('\t');
        if let Some((prefix, _)) = numbered {
            let prior = self.tabs.iter().find(|(style, _)| style == &id).map(|(_, list)| list);
            let mut setup = ParaProps { style: Some(id), tabs: Some(prior.cloned().unwrap_or_default()), ..Default::default() };
            if let Some(tab) = after_number(doc, &setup, prefix, self.edge) {
                setup.tabs.get_or_insert_default().push(tab);
                row.props.tabs = setup.tabs;
            } else if prior.is_some() {
                row.props.tabs = setup.tabs;
            }
        }
        if page.is_some() && self.separator.contains('\t') {
            let keep = |tab: &TabStop| tab.pos < self.edge - 0.5 && !matches!(tab.appearance.align, TabAlign::Right | TabAlign::Bar);
            let mut stops = row.props.tabs.take().unwrap_or_default();
            stops.retain(keep);
            if numbered.is_none() {
                let style = doc.styles.resolve_para(&ParaProps { style: row.props.style.clone(), ..Default::default() });
                stops.extend(
                    style.tabs.iter().filter(|t| keep(t)).map(|t| TabStop { pos: t.pos, appearance: From::from((TabAlign::Clear, TabLeader::None)) }),
                );
            }
            stops.push(TabStop { pos: self.edge, appearance: From::from((TabAlign::Right, self.leader)) });
            row.props.tabs = Some(stops);
        }
        Ok(row)
    }
}

fn text_width(section: &SectionProps) -> f32 {
    section.column_boxes().first().map_or_else(|| section.text_width(), |pair| pair.1)
}

pub(super) fn rebuild(
    editor: &mut Session,
    span: (usize, usize),
    leader: Option<TabLeader>,
    tabs: &[(String, Vec<TabStop>)],
) -> Result<(), CmdError> {
    let (head, end) = span;
    let Some(instr) = top(editor, head).and_then(super::instruction) else { return Ok(()) };
    let code = FieldCode::parse(instr);
    let explicit = leader.or_else(|| {
        (head + 1..=end).find_map(|i| {
            let stops = top(editor, i)?.props.tabs.as_ref()?;
            stops.iter().rev().find(|tab| tab.appearance.align == TabAlign::Right).map(|tab| tab.appearance.leader)
        })
    });
    clear_field(editor, head, None)?;
    let first = head + 1;
    editor.doc.body.drain(first..end + 1);
    let section = editor.doc.section_index_of(head + usize::from(top(editor, head).is_some_and(|p| p.section.is_some())));
    let width = editor.doc.sections().get(section).map_or_else(|| text_width(&crate::cmd::page::sect(editor)), |(_, s)| text_width(s));
    let format = RowFormat { separator: code.arg('p').unwrap_or("\t"), leader: explicit.unwrap_or(TabLeader::Dot), edge: width - 0.5, tabs };
    let entries = outline::scan(editor, &code, false);
    let mut needed = [false; 10];
    for item in &entries {
        needed[usize::from(item.rank)] = true;
    }
    for (rank, _) in needed.iter().enumerate().filter(|(_, yes)| **yes) {
        crate::cmd::para::ensure_builtin_style(editor, &format!("TOC{rank}"));
    }
    let mut names = Anchors::default();
    let mut links = Vec::new();
    if code.has('h') {
        for item in &entries {
            let lead = editor.doc.para(StoryRef::Body, &item.path).map_or(0, |line| line.text.len() - line.text.trim_start_matches('\x0c').len());
            links.push(names.link(editor, &item.path, lead)?);
        }
    }
    let hidden = code.has('n').then(|| code.arg('n').and_then(level_range).unwrap_or((1, 9)));
    let formats = page_formats(editor);
    let mut labels = vec![None; entries.len()];
    // Lay out the source, then correct labels that moved because the inserted
    // contents took space. Unchanged rows retain their text and tab vectors.
    for pass in 0..2 {
        editor.touch();
        let layout = editor.page_layout();
        let mut fresh = Vec::new();
        for (index, item) in entries.iter().enumerate() {
            let show = !hidden.is_some_and(|(a, b)| (a..=b).contains(&item.rank));
            let page = show.then(|| {
                let mut path = item.path.clone();
                if pass != 0
                    && let Some(block) = path.0.first_mut()
                    && *block as usize >= first
                {
                    *block = block.saturating_add(u32::try_from(entries.len()).unwrap_or(u32::MAX));
                }
                let point = Pos::new(StoryRef::Body, path, item.byte);
                page_at(&layout, &formats, &point).map_or_else(|| "1".into(), |(_, n, style)| page_text(n, style))
            });
            if pass != 0 && labels[index] == page {
                continue;
            }
            let row = format.make(&editor.doc, item, links.get(index).map(String::as_str), page.as_deref())?;
            labels[index] = page;
            if pass == 0 {
                fresh.push(para_block(row));
            } else {
                editor.doc.body[first + index] = para_block(row);
            }
        }
        if pass == 0 {
            editor.doc.body.splice(first..first, fresh);
            if labels.iter().all(Option::is_none) {
                break;
            }
        }
    }
    editor.touch();
    Ok(())
}
