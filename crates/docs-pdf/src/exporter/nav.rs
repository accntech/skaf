use std::cell::OnceCell;

use kurbo::Affine;
use skaf_docs_layout::para::ParaLayout;
use skaf_docs_model::Pos;
use skaf_docs_model::numbering::NumberingIndex;
use skaf_docs_model::section::NumFormat;

use super::{Exporter, Fit, LinkMerge, LinkRect, LinkTag};
use crate::{Annotation, ClKind, Draw, HashMap, LineEnd, LinkAnnotation, Outline, OutlineNode, Placed, Point, StoryRef, Target, XyzDestination};

const MAX_LINKS_PER_PAGE: usize = 10_000;
const MAX_HEADING_CHARS: usize = 200;

pub(super) fn first_heading_line(para: &ParaLayout) -> usize {
    let is_break = |line: &skaf_docs_layout::para::Line| {
        matches!(line.end, LineEnd::PageBreak | LineEnd::ColumnBreak)
            && para
                .clusters
                .get(line.c0..line.c1)
                .is_some_and(|cells| cells.iter().all(|c| matches!(c.kind, ClKind::Marker | ClKind::PageBreak | ClKind::ColumnBreak)))
    };
    para.lines.iter().position(|line| !is_break(line)).unwrap_or(para.lines.len())
}

fn external_url(address: &str) -> Option<&str> {
    let address = address.trim();
    let (scheme, destination) = address.split_once(':')?;
    if !skaf_docs_model::link::is_web_or_mail_link(address) {
        return None;
    }
    let recognized = if scheme.eq_ignore_ascii_case("mailto") {
        let (recipients, query) = destination.split_once('?').unwrap_or((destination, ""));
        !recipients.trim().is_empty()
            || query
                .split('&')
                .filter_map(|field| field.split_once('='))
                .any(|(key, value)| key.eq_ignore_ascii_case("to") && !value.trim().is_empty())
    } else {
        destination.strip_prefix("//").and_then(|path| path.split(['/', '?', '#', '\\']).next()).is_some_and(|authority| {
            let host_and_port = authority.rsplit('@').next().unwrap_or_default();
            if let Some(ipv6) = host_and_port.strip_prefix('[') {
                ipv6.find(']').is_some_and(|end| end != 0)
            } else {
                host_and_port.split(':').next().is_some_and(|host| !host.is_empty() && !host.chars().any(char::is_whitespace))
            }
        })
    };
    recognized.then_some(address)
}

type Location = (usize, f32, f32);

#[derive(Default)]
pub(crate) struct BookmarkDirectory {
    names: HashMap<String, usize>,
    insensitive: HashMap<String, usize>,
    records: Vec<Bookmark>,
}

struct Bookmark {
    position: Pos,
    destination: OnceCell<Option<Location>>,
}

impl BookmarkDirectory {
    fn from_doc(doc: &skaf_docs_model::Document) -> Self {
        let mut result = Self::default();
        for (name, position) in doc.bookmarks() {
            let id = result.records.len();
            let insensitive = result.insensitive.entry(name.to_ascii_lowercase()).or_insert(id);
            let exact = result.names.entry(name).or_insert(id);
            if *insensitive == id || *exact == id {
                result.records.push(Bookmark { position, destination: OnceCell::new() });
            }
        }
        result
    }

    #[cfg(test)]
    pub(crate) fn index_sizes(&self) -> (usize, usize) {
        (self.names.len(), self.insensitive.len())
    }

    fn find(&self, name: &str) -> Option<&Bookmark> {
        let index = self.names.get(name).or_else(|| self.insensitive.get(&name.to_ascii_lowercase()))?;
        self.records.get(*index)
    }
}

impl Exporter<'_> {
    pub(crate) fn bookmark(&self, name: &str) -> Option<Location> {
        let directory = self.bookmarks.get_or_init(|| BookmarkDirectory::from_doc(self.doc));
        let mark = directory.find(name)?;
        *mark.destination.get_or_init(|| self.resolve_bookmark(&mark.position))
    }

    fn resolve_bookmark(&self, pos: &Pos) -> Option<Location> {
        let location = (pos.story, pos.path.clone());
        let placed = self.lay.index.get(&location);
        if let Some(caret) = self.lay.caret(pos)
            && let Some(&(sheet, fit)) = self.out_index.get(&caret.page)
        {
            let left = placed.into_iter().flatten().filter(|&&(page, _)| page == caret.page).find_map(|&(page, item)| {
                match self.lay.pages.get(page)?.items.get(item)? {
                    Placed::Lines { x, .. } => Some(*x),
                    _ => None,
                }
            });
            let (x, y) = fit.point(left.unwrap_or(caret.x), caret.top);
            return Some((sheet, x, y));
        }

        placed?.iter().find_map(|&(page, item)| {
            let &(sheet, fit) = self.out_index.get(&page)?;
            let page = self.lay.pages.get(page)?;
            let (x, y) = match page.items.get(item) {
                Some(Placed::Lines { x, y, .. }) => fit.point(*x, *y),
                _ => (0.0, 0.0),
            };
            Some((sheet, x, y))
        })
    }

    pub(super) fn link_target(&self, target: &str) -> Option<Target> {
        match target.strip_prefix('#') {
            Some(name) => self.bookmark(name).map(|point| Target::Destination(destination(point).into())),
            None => external_url(target).map(|url| Target::Action(krilla::action::LinkAction::new(url.to_owned()).into())),
        }
    }

    pub(super) fn can_link(&self, target: &str) -> bool {
        if let Some(name) = target.strip_prefix('#') { self.bookmark(name).is_some() } else { external_url(target).is_some() }
    }

    pub(super) fn picture_links(&mut self, draws: &[Draw], page_bounds: kurbo::Rect) {
        self.picture_link_at.clear();
        if !self.opts.links {
            return;
        }
        let mut stack = vec![(draws.iter(), Affine::IDENTITY, page_bounds)];
        while self.links.len() < MAX_LINKS_PER_PAGE {
            let Some((items, transform, clip)) = stack.last_mut() else { break };
            let Some(draw) = items.next() else {
                stack.pop();
                continue;
            };
            let transform = *transform;
            let clip = *clip;
            match draw {
                Draw::Image { rect, link: Some(target), .. } => {
                    let visible = position_rect(transform, rect).intersect(clip);
                    if self.can_link(target)
                        && let Some(link) = image_link(visible, target, self.at)
                    {
                        self.picture_link_at.insert(std::ptr::from_ref(draw).addr(), self.links.len());
                        self.links.push(link);
                    }
                }
                Draw::Clip { rect, items } => {
                    let clip = clip.intersect(position_rect(transform, rect));
                    if clip.width() > 0.0 && clip.height() > 0.0 {
                        stack.push((items.iter(), transform, clip));
                    }
                }
                Draw::Rotated { cx, cy, spin, items } => {
                    let own = Affine::new(spin.matrix(*cx, *cy).map(f64::from));
                    stack.push((items.iter(), transform * own, clip));
                }
                Draw::Turned { x, y, turn, items } => {
                    let own = Affine::new(Draw::turn_matrix(*turn, *x, *y).map(f64::from));
                    stack.push((items.iter(), transform * own, clip));
                }
                _ => {}
            }
        }
    }

    pub(crate) fn annotations(&self, fit: Fit) -> impl Iterator<Item = (Annotation, LinkTag)> + '_ {
        self.links.iter().filter_map(move |link| {
            let [left, top, right, bottom] = link.bounds;
            let (x0, y0) = fit.point(left, top);
            let (x1, y1) = fit.point(right, bottom);
            let rect = krilla::geom::Rect::from_ltrb(x0, y0, x1, y1)?;
            let target = self.link_target(&link.target)?;
            let annotation = match link.quad {
                Some(quad) => {
                    let points = quad.0.map(|p| {
                        let (x, y) = fit.point(p.x, p.y);
                        Point::from_xy(x, y)
                    });
                    LinkAnnotation::new_with_quad_points(vec![krilla::geom::Quadrilateral(points)], target)
                }
                None => LinkAnnotation::new(rect, target),
            };
            let tag = LinkTag { group: link.tag, at: link.at };
            Some((Annotation::new_link(annotation, Some(link.target.clone())), tag))
        })
    }

    pub(crate) fn outline(&self, selected: &[usize]) -> Option<Outline> {
        let mut tree = Outline::new();
        let mut ancestors = Vec::<(u8, OutlineNode)>::new();
        let numbering = NumberingIndex::new(&self.doc.numbering);
        for &page in selected {
            let Some(&(sheet, fit)) = self.out_index.get(&page) else { continue };
            let Some(page) = self.lay.pages.get(page) else { continue };
            for item in &page.items {
                let Placed::Lines { story: StoryRef::Body, path, para, l0, l1, x, y, .. } = item else { continue };
                let heading_line = first_heading_line(para);
                if !(*l0..*l1).contains(&heading_line) {
                    continue;
                }
                let Some(heading) = self.doc.para(StoryRef::Body, path) else { continue };
                let Some(level) = self.doc.styles.resolve_para(&heading.props).outline_level else { continue };
                let Some((start, first)) = para.lines.get(*l0).zip(para.lines.get(heading_line)) else { continue };
                let text = self.title_text(heading, para);
                if text.trim().is_empty() {
                    continue;
                }
                let label = para.label.as_ref().filter(|_| {
                    heading
                        .props
                        .numbering
                        .or(para.rp.numbering)
                        .and_then(|n| numbering.level(n.num(), n.level().min(8)))
                        .is_some_and(|level| !matches!(level.format, NumFormat::Bullet | NumFormat::None))
                });
                let title = heading_title(label.map_or("", |label| label.text.as_str()), &text);
                while ancestors.last().is_some_and(|(parent, _)| *parent >= level) {
                    close_outline_node(&mut ancestors, &mut tree);
                }
                let (x, y) = fit.point(*x, *y + first.top - start.top);
                ancestors.push((level, OutlineNode::new(title, destination((sheet, x, y)))));
            }
        }
        if ancestors.is_empty() {
            return None;
        }
        while !ancestors.is_empty() {
            close_outline_node(&mut ancestors, &mut tree);
        }
        Some(tree)
    }
}

fn position_rect(transform: Affine, r: &skaf_docs_geom::Rect) -> kurbo::Rect {
    let [x, y, right, bottom] = [r.x, r.y, r.right(), r.bottom()].map(f64::from);
    transform.transform_rect_bbox(kurbo::Rect::new(x, y, right, bottom))
}

fn image_link(rect: kurbo::Rect, target: &str, at: (usize, usize)) -> Option<LinkRect> {
    let [x0, y0, x1, y1] = [rect.x0, rect.y0, rect.x1, rect.y1].map(|p| p as f32);
    if x0 >= x1 || y0 >= y1 || ![x0, y0, x1, y1].into_iter().all(super::ok) {
        return None;
    }
    Some(LinkRect { bounds: [x0, y0, x1, y1], quad: None, target: target.to_owned(), merge: LinkMerge::Separate, tag: None, at })
}

fn destination((page, x, y): Location) -> XyzDestination {
    XyzDestination::new(page, Point::from_xy(x, y))
}

fn close_outline_node(ancestors: &mut Vec<(u8, OutlineNode)>, outline: &mut Outline) {
    if let Some((_, node)) = ancestors.pop() {
        if let Some((_, parent)) = ancestors.last_mut() {
            parent.push_child(node);
        } else {
            outline.push_child(node);
        }
    }
}

fn heading_title(label: &str, heading: &str) -> String {
    let mut words = label.split_whitespace().chain(heading.split_whitespace());
    let first = words.next().into_iter().flat_map(str::chars);
    let rest = words.flat_map(|word| std::iter::once(' ').chain(word.chars()));
    first.chain(rest).take(MAX_HEADING_CHARS).collect()
}
