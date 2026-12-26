//! Convert retained paragraph geometry to draws. The order of the layers
//! keeps marks above text and backgrounds below it.
#[path = "line_annotations.rs"]
mod annotations;
#[path = "line_text.rs"]
mod text;

use super::{
    DeleteMark, DisplayOptions, Draw, InsertMark, MarkFont, Paint, Stroke,
    glyphs::{Authors, StandaloneText, check_box, text_color, upright_in_vertical},
    objects::{graphic_draws, inline_rect, object_draws, spun},
    page::{char_box, stroke_of},
};
use crate::{
    math::MItem,
    para::{ClKind, Cluster, Line, LineEnd, ParaLayout, StyleRun},
};
use skaf_docs_geom::{Rect, Spin};
use skaf_docs_model::{
    Document, InlineObject, Paragraph, Path, StoryRef,
    graphic::PathSeg,
    para::ShapeKind,
    props::{Border, Rgb, TextColor, Underline},
    resolve::ResolvedChar,
    section::SectionStart,
};
use std::ops::Range;

pub(super) struct LineRender<'a, 'authors, 'author_doc> {
    pub doc: &'a Document,
    pub story: StoryRef,
    pub path: &'a Path,
    pub pl: &'a ParaLayout,
    pub range: Range<usize>,
    pub origin: (f32, f32),
    pub opts: &'a DisplayOptions,
    pub authors: &'authors Authors<'author_doc>,
    pub alpha: f32,
    pub down: bool,
}

struct Row<'a, 'settings, 'authors, 'author_doc> {
    pass: &'settings LineRender<'a, 'authors, 'author_doc>,
    paragraph: Option<&'a Paragraph>,
    line: &'a Line,
    number: usize,
    baseline: f32,
    top: f32,
    auto_color: Option<Rgb>,
}

impl<'a> Row<'a, '_, '_, '_> {
    fn layout(&self) -> &'a ParaLayout {
        self.pass.pl
    }

    fn x(&self) -> f32 {
        self.pass.origin.0
    }

    fn rect(&self, (left, right): (f32, f32)) -> Rect {
        Rect::new(left, self.top, right - left, self.line.height)
    }

    fn slots(&self) -> Range<usize> {
        self.line.c0..self.line.c1.min(self.layout().clusters.len())
    }

    fn style(&self, cluster: &Cluster) -> Option<&'a StyleRun> {
        self.layout().styles.get(cluster.style as usize)
    }

    fn left(&self, slot: usize) -> f32 {
        self.x() + self.line.cl_left(slot).unwrap_or_default()
    }

    fn edges(&self, slot: usize) -> (f32, f32) {
        let left = self.left(slot);
        (left, self.x() + self.line.cl_right(slot).unwrap_or(left - self.x()))
    }

    fn ink(&self, color: &TextColor, background: Option<Rgb>) -> Rgb {
        self.auto_color.filter(|_| *color == TextColor::Auto).unwrap_or_else(|| text_color(color, background))
    }

    fn rule(&self, span: (f32, f32), y: f32, width: f32, color: Rgb, stroke: Stroke, background: Option<Rgb>) -> Draw {
        Draw::Line { x0: span.0, y0: y, x1: span.1, y1: y, width, color, stroke, alpha: self.pass.alpha, text_bg: background }
    }

    fn mark_hidden(&self, deletion: Option<u32>) -> bool {
        deletion.is_some() && (!self.pass.opts.markup || self.pass.opts.revisions.hides_deletion(self.pass.doc.move_name(deletion).is_some()))
    }
}

pub(super) fn lines(pass: LineRender<'_, '_, '_>, out: &mut Vec<Draw>) {
    let first = pass.range.start;
    let Some(rows) = pass.pl.lines.get(first..pass.range.end.min(pass.pl.lines.len())) else { return };
    let Some(origin) = rows.first() else { return };
    let paragraph = pass.doc.para(pass.story, pass.path);
    let auto_color = match pass.story {
        StoryRef::Body => None,
        StoryRef(Some(part)) => pass.doc.parts.get(&part).and_then(|part| part.body.auto_color),
    };
    let comments = annotations::comment_intervals(paragraph.filter(|_| pass.opts.markup && pass.opts.revisions.comments));
    let issue_max_end: Vec<_> = pass
        .pl
        .issues
        .iter()
        .scan(0, |max_end, &(_, end, _)| {
            *max_end = (*max_end).max(end);
            Some(*max_end)
        })
        .collect();
    for (index, line) in rows.iter().enumerate() {
        let top = pass.origin.1 + (line.top - origin.top);
        let row = Row { pass: &pass, paragraph, line, number: first + index, baseline: top + (line.baseline - line.top), top, auto_color };
        annotations::comments(&row, &comments, out);
        annotations::backgrounds(&row, out);
        text::marker(&row, out);
        text::glyphs(&row, out);
        annotations::proof(&row, &issue_max_end, out);
        annotations::leaders(&row, out);
        objects(&row, out);
        annotations::enclosures(&row, out);
        text::rubies(&row, out);
        annotations::formatting(&row, out);
    }
}

fn objects(row: &Row<'_, '_, '_, '_>, out: &mut Vec<Draw>) {
    let Some(para) = row.paragraph else { return };
    let pass = row.pass;
    let compat = pass.doc.settings.effective_compat_mode() >= skaf_docs_model::COMPAT_MODE_CURRENT;
    let dragged = pass.opts.hide_object.as_ref().filter(|at| at.story == pass.story && &at.path == pass.path).map(|at| at.off);
    let maths = &row.layout().maths;
    for index in row.slots() {
        let cluster = &row.layout().clusters[index];
        let ClKind::Object(id) = cluster.kind else { continue };
        if Some(cluster.start) == dragged || cluster.obj_h + cluster.obj_d <= 0. {
            continue;
        }
        let Some(object) = para.objects.get(id) else { continue };
        let (x, y) = (row.left(index), row.baseline);
        let link = row.style(cluster).and_then(|style| style.rc.link.as_deref());
        let area = inline_rect(Some(object), x, y, cluster.adv, (cluster.obj_h, cluster.obj_d), row.layout().rule_room(row.line, index), compat);
        let alpha = pass.alpha;
        match object {
            InlineObject::Equation { .. } => {
                if let Ok(i) = maths.binary_search_by_key(&id, |(slot, _)| *slot) {
                    math_draws(&maths[i].1.items, x, y, alpha, pass.opts.placeholders, out);
                }
            }
            InlineObject::Field { .. } => {
                if let Some(toggle) = object.legacy_form_view().and_then(|control| control.checkbox()) {
                    let color = row.style(cluster).map_or(Rgb::BLACK, |style| text_color(&style.rc.color, None));
                    check_box(Rect::new(x, y - cluster.obj_h.max(0.), cluster.adv, cluster.obj_h + cluster.obj_d), toggle.checked, color, alpha, out);
                }
            }
            InlineObject::Graphic { graphic, alt, .. } => {
                let mut draws = Vec::new();
                let rotation = object.frame().map(|(_, _, frame)| frame.spin()).unwrap_or_default();
                spun(rotation, area, graphic_draws(pass.doc, graphic, area, alpha), &mut draws);
                out.push(Draw::Figure { alt: alt.clone(), kind: Some(graphic.kind), draws });
            }
            InlineObject::Image { .. } | InlineObject::Shape { .. } | InlineObject::Group { .. } => {
                let crops = object
                    .frame()
                    .is_some_and(|(w, h, floating)| floating.is_bare_turn() && floating.spin_pad(w, h).1 > floating.line_pad(w, h, compat).1 + 0.01);
                if crops {
                    let mut children = Vec::new();
                    object_draws(object, area, Spin::default(), alpha, pass.opts, link, &mut children);
                    let band = Rect::new(area.x - 4000., row.top, area.w + 8000., ((row.top + row.line.height) - row.top).max(0.));
                    out.push(Draw::Clip { rect: band, items: children });
                } else {
                    object_draws(object, area, Spin::default(), alpha, pass.opts, link, out);
                }
            }
            _ => {}
        }
    }
}

fn math_draws(items: &[MItem], x: f32, baseline: f32, alpha: f32, screen: bool, out: &mut Vec<Draw>) {
    for mut item in items {
        while let MItem::ScreenOnly(child) = item {
            if !screen {
                break;
            }
            item = child;
        }
        let draw = match item {
            MItem::ScreenOnly(_) => continue,
            MItem::Rect { x: left, y, w, h, color } => {
                Draw::Fill { rect: Rect::new(x + left, baseline - y - h, *w, *h), color: *color, alpha, text_bg: false }
            }
            MItem::Line { x0, y0, x1, y1, width, color, dotted } => Draw::Line {
                x0: x + x0,
                y0: baseline - y0,
                x1: x + x1,
                y1: baseline - y1,
                width: *width,
                color: *color,
                stroke: if *dotted { Stroke::Dotted } else { Stroke::Solid },
                alpha,
                text_bg: None,
            },
            MItem::Glyphs { face, size, color, synth_bold, synth_italic, glyphs, text, ranges } => {
                let placed = glyphs.iter().map(|&(glyph, dx, dy)| (glyph, x + dx, baseline - dy)).collect();
                let ink = StandaloneText { face: face.clone(), size: *size, color: *color, simulation: (*synth_bold, *synth_italic) };
                ink.draw(placed, text.clone(), ranges.clone(), alpha)
            }
        };
        out.push(draw);
    }
}

#[cfg(test)]
pub(crate) use annotations::{leader_pitch, leader_xs};
pub use annotations::{mark_text_width, section_break_label};
