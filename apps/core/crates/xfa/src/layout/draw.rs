use super::common::clean_name;
use super::items::{Item, Rounded, Turned};
use super::{
    Arc, Border, Ctx, Draw, ExclGroup, Face, Font, Layout, Layouter, MAX_DEPTH, MAX_IMAGE_BYTES, Node, Para, Rect, SomIndices, Stroke, Subform,
    Value, XfaError, data_path, text,
};

impl Layouter<'_> {
    // ───────────────────────────────────────────────────────────────────────── drawing

    fn with_views(
        &mut self,
        common: &crate::model::Common,
        depth: usize,
        paint: impl FnOnce(&mut Self) -> Result<(), XfaError>,
    ) -> Result<(), XfaError> {
        if depth > MAX_DEPTH {
            return Ok(());
        }
        self.warn_other_views(common);
        let active = self.views.and(common.views());
        if !active.any() {
            return Ok(());
        }
        self.in_views(active, paint)
    }

    pub(super) fn in_views(&mut self, active: crate::model::Views, paint: impl FnOnce(&mut Self) -> Result<(), XfaError>) -> Result<(), XfaError> {
        let previous = std::mem::replace(&mut self.views, active);
        let result = paint(self);
        self.views = previous;
        result
    }

    /// Draw table row `row` at `rect` in columns `cols`, shown where it and what it is inside say
    /// ([`Common::views`]).
    pub(super) fn draw_row(&mut self, row: &Subform, cols: &[f64], rect: Rect, ctx: &Ctx, depth: usize, sib: usize) -> Result<(), XfaError> {
        self.with_views(&row.common, depth, |layout| layout.draw_row_cells(row, cols, rect, ctx, depth, sib))
    }

    /// [`Self::draw_row`]'s border and cells, once where the row shows is set.
    pub(super) fn draw_row_cells(&mut self, row: &Subform, cols: &[f64], rect: Rect, ctx: &Ctx, depth: usize, sib: usize) -> Result<(), XfaError> {
        let props = &row.common;
        if let Some(border) = props.border.as_ref() {
            self.draw_border(border, rect)?;
        }
        let scope = ctx.with_som(props, sib);
        let box_ = rect.inset(&props.margin);
        let siblings = SomIndices::of(&row.children);
        self.cells(row, cols, box_.w, &scope, depth).0.into_iter().try_for_each(|(index, position)| {
            let area = Rect::new(box_.x + position.x, box_.y, position.w, box_.h);
            self.draw_node(&row.children[index], area, &scope, depth + 1, siblings.at(index))
        })
    }

    pub(super) fn draw_positioned_child(&mut self, k: &Node, inner: Rect, ctx: &Ctx, depth: usize, sib: usize) -> Result<(), XfaError> {
        let common = k.common();
        if common.presence.occupies() {
            let (w, h) = self.positioned_size(k, inner.w, ctx, depth, sib);
            let (left, top) = common.top_left(w, h);
            let start = self.item_count();
            self.draw_node(k, Rect::new(inner.x + left, inner.y + top, w, h), ctx, depth + 1, sib)?;
            if let Node::Draw(draw) = k
                && draw.common.rotate != 0
            {
                let upright = k.standing_box(w, h);
                let center = (inner.x + common.x.unwrap_or_default(), inner.y + common.y.unwrap_or_default());
                self.turn(start, center, common.rotate, (inner.y + upright.y, inner.y + upright.bottom()));
            }
        }
        Ok(())
    }

    /// Turn the items the last page got since `start`, a draw, about `about`.
    fn turn(&mut self, start: usize, about: (f64, f64), quarters: u8, extent: (f64, f64)) {
        let Some(page) = self.pages.last_mut() else { return };
        if start >= page.items.len() {
            return;
        }
        let group = Turned { items: page.items.drain(start..).collect(), about, extent, quarters };
        page.items.push(Item::Turned(Box::new(group)));
        self.leaves.pop_if(|last| last.0 == start);
    }

    /// Draw `node` at `rect`, shown where it and what it is inside say ([`Common::views`]): an
    /// invisible object that `relevant` prints is drawn for print only, and one shown nowhere
    /// draws nothing.
    pub(super) fn draw_node(&mut self, node: &Node, rect: Rect, ctx: &Ctx, depth: usize, sib: usize) -> Result<(), XfaError> {
        self.with_views(node.common(), depth, |layout| layout.draw_node_in(node, rect, ctx, depth, sib))
    }

    /// [`Self::draw_node`] once where the node shows is set.
    pub(super) fn draw_node_in(&mut self, node: &Node, rect: Rect, ctx: &Ctx, depth: usize, sib: usize) -> Result<(), XfaError> {
        let start = self.item_count();
        let (children, inner, scope) = match node {
            Node::Field(field) => {
                self.draw_field(field, rect, ctx, None, sib)?;
                self.keep_whole(start, rect);
                return Ok(());
            }
            Node::Draw(draw) => {
                self.draw_draw(draw, rect, ctx)?;
                if matches!(draw.value, Value::Text(_) | Value::Rich(_) | Value::Image { .. }) {
                    self.keep_whole(start, rect);
                }
                return Ok(());
            }
            Node::ExclGroup(group) => return self.draw_group(group, rect, ctx, depth, sib),
            Node::Area(area) => (area.children.as_slice(), rect, ctx.with_som(&area.common, sib)),
            Node::Subform(sf) => {
                self.measures.set(self.measures.get().saturating_add(1));
                self.check_measures()?;
                if let Some(border) = &sf.common.border {
                    self.draw_border(border, rect)?;
                }
                let inner = rect.inset(&sf.common.margin);
                let scope = ctx.with_som(&sf.common, sib);
                match sf.layout {
                    Layout::LrTb | Layout::RlTb => return self.draw_wrapped(sf, inner, &scope, depth),
                    Layout::Table | Layout::Tb => return self.draw_stack(sf, inner, &scope, depth + 1),
                    Layout::Row => return self.draw_row(sf, &self.columns(sf, inner.w), rect, ctx, depth, sib),
                    Layout::Positioned => (sf.children.as_slice(), inner, scope),
                }
            }
        };
        let indices = SomIndices::of(children);
        for (at, child) in children.iter().enumerate() {
            self.draw_positioned_child(child, inner, &scope, depth + 1, indices.at(at))?;
        }
        Ok(())
    }

    fn draw_stack(&mut self, sf: &Subform, inner: Rect, ctx: &Ctx, depth: usize) -> Result<(), XfaError> {
        let columns = (sf.layout == Layout::Table).then(|| self.columns(sf, inner.w));
        let indices = SomIndices::of(&sf.children);
        let mut y = inner.y;
        for (at, child) in sf.children.iter().enumerate().filter(|(_, n)| n.common().presence.occupies()) {
            let row = match (child, &columns) {
                (Node::Subform(row), Some(cols)) if row.layout == Layout::Row => Some((row, cols)),
                _ => None,
            };
            let count = if columns.is_none() || row.is_some() { self.laid_out_instances(child, &ctx.som) } else { 1 };
            for offset in 0..count {
                let sib = indices.at(at).saturating_add(offset);
                if let Some((row, cols)) = row {
                    let height = self.row_height(row, cols, inner.w, ctx, depth, sib);
                    self.draw_row(row, cols, Rect::new(inner.x, y, inner.w, height), ctx, depth, sib)?;
                    y += height;
                } else {
                    let (w, h) = self.size_at(child, inner.w, ctx, depth, sib);
                    self.draw_node(child, Rect::new(inner.x, y, w, h), ctx, depth, sib)?;
                    y += h;
                }
            }
        }
        Ok(())
    }

    fn draw_wrapped(&mut self, sf: &Subform, inner: Rect, parent: &Ctx, depth: usize) -> Result<(), XfaError> {
        for child in sf.children.iter().filter(|c| c.common().presence.occupies()) {
            self.laid_out_instances(child, &parent.som);
        }
        let (packed, _) = self.pack_instances(&sf.children, inner.w, parent, depth, &parent.som);
        let mut siblings = std::collections::HashMap::new();
        for (path, cell) in packed {
            let mut scope = std::borrow::Cow::Borrowed(parent);
            let mut children = sf.children.as_slice();
            for (level, &(at, offset)) in path.iter().enumerate() {
                let Some(child) = children.get(at) else { break };
                let indices = siblings.entry(children.as_ptr()).or_insert_with(|| SomIndices::of(children));
                let index = indices.at(at).saturating_add(offset);
                if level + 1 == path.len() {
                    let x = match sf.layout {
                        Layout::RlTb => inner.right() - cell.x - cell.w,
                        _ => inner.x + cell.x,
                    };
                    self.draw_node(child, Rect::new(x, inner.y + cell.y, cell.w, cell.h), &scope, depth + level + 1, index)?;
                    break;
                }
                let Node::Subform(set) = child else { break };
                if !set.set {
                    break;
                }
                scope = std::borrow::Cow::Owned(scope.with_som(&set.common, index));
                children = &set.children;
            }
        }
        Ok(())
    }

    /// Draw border `b` around `rect`: its fill, then each shown edge as a line inside the box, or
    /// the whole box as one rounded shape when its corners are rounded.
    pub(super) fn draw_border(&mut self, b: &Border, rect: Rect) -> Result<(), XfaError> {
        let visible = b.visible_edges();
        let fill = b.fill().map(|c| c.0);
        let radii = b.radii(rect.w, rect.h);
        let stroke = |edge: crate::model::Edge| {
            (
                edge.thickness.clamp(0.1, 20.0),
                if edge.stroke == Stroke::Relief { [0.55; 3] } else { edge.color.0 },
                matches!(edge.stroke, Stroke::Dashed | Stroke::Dotted),
            )
        };
        let uniform = !visible.contains(&true) || !visible.contains(&false) && b.edges.iter().all(|e| e == &b.edges[0]);
        if uniform && radii.iter().any(|&r| r > 0.0) {
            let shape = Rounded {
                rect,
                radii,
                inverted: b.corners.map(|c| c.inverted),
                fill,
                edge: visible[0].then(|| stroke(b.edges[0])),
                open_top: false,
                open_bottom: false,
            };
            return self.push(Item::Rounded(Box::new(shape)));
        }
        if let Some(color) = fill {
            self.push(Item::Fill { rect, color })?;
        }
        for (side, (edge, show)) in b.edges.iter().zip(visible).enumerate() {
            if !show {
                continue;
            }
            let (width, color, dashed) = stroke(*edge);
            let half = width * 0.5;
            let (from, to) = match side {
                0 => ((rect.x, rect.y + half), (rect.right(), rect.y + half)),
                1 => ((rect.right() - half, rect.y), (rect.right() - half, rect.bottom())),
                2 => ((rect.x, rect.bottom() - half), (rect.right(), rect.bottom() - half)),
                _ => ((rect.x + half, rect.y), (rect.x + half, rect.bottom())),
            };
            self.push(Item::Line { from, to, width, color, dashed })?;
        }
        Ok(())
    }

    /// Draw `v` in `rect`; `scope` is the SOM of what holds it, for the fields it embeds.
    pub(super) fn draw_value_text(&mut self, v: &Value, rect: Rect, font: &Font, para: &Para, scope: &str) -> Result<(), XfaError> {
        let plain;
        let rich = match v {
            Value::Text(s) => {
                plain = text::plain(s);
                &plain
            }
            Value::Rich(r) => r,
            _ => return Ok(()),
        };
        let cost = rich
            .paragraphs
            .iter()
            .flat_map(|p| &p.runs)
            .map(|r| r.text.chars().count())
            .fold(rich.paragraphs.len().saturating_sub(1), usize::saturating_add)
            .max(1);
        let charge = |amount| self.drawn_chars.set(self.drawn_chars.get().saturating_add(amount));
        let embed = |id: &str, max: usize| {
            let value = self.embed_in(id, max, scope);
            charge(value.chars().count());
            value
        };
        let face = Face::of(font);
        let mut scale = 1.0;
        if rect.h >= 4.0 {
            scale = 0.7;
            for candidate in [1.0, 0.95, 0.90, 0.85, 0.80, 0.75] {
                charge(cost);
                self.check_drawn_chars()?;
                let height = text::measure_height(rich, rect.w / candidate, para, &face, &embed);
                self.check_drawn_chars()?;
                if height <= rect.h / candidate + 1.0 {
                    scale = candidate;
                    break;
                }
            }
        }
        charge(cost);
        self.check_drawn_chars()?;
        let mut block = text::layout(rich, Rect { w: rect.w / scale, h: rect.h / scale, ..rect }, para, &face, &embed);
        self.check_drawn_chars()?;
        if scale != 1.0 {
            for span in &mut block.spans {
                span.x = rect.x + scale * (span.x - rect.x);
                span.baseline = rect.y + scale * (span.baseline - rect.y);
                span.face.size *= scale;
            }
        }
        self.push_block(block)
    }

    /// Draw a `draw` element (static text, an image, a line, a rectangle or an arc) in `rect`,
    /// inside its border and margin.
    fn draw_draw(&mut self, d: &Draw, rect: Rect, ctx: &Ctx) -> Result<(), XfaError> {
        if let Some(border) = d.common.border.as_ref() {
            self.draw_border(border, rect)?;
        }
        let box_ = rect.inset(&d.common.margin);
        match &d.value {
            Value::Empty => Ok(()),
            Value::Text(_) | Value::Rich(_) => {
                let style = ctx.child(&d.common);
                self.draw_value_text(&d.value, box_, &style.font, &style.para, &style.som)
            }
            Value::Image { content_type, data, .. } => self.draw_image(data, content_type, box_),
            Value::Rectangle(border) => self.draw_border(border, box_),
            Value::Line { slope_up, edge } => {
                if !edge.visible() {
                    return Ok(());
                }
                let width = edge.thickness.clamp(0.1, 20.);
                let narrow = box_.w <= 2. * width || box_.h <= 2. * width;
                let endpoints = if d.common.w.is_none() || narrow && d.common.h.is_some() && box_.h > box_.w {
                    [(0.5, 0.), (0.5, 1.)]
                } else if d.common.h.is_none() || narrow {
                    [(0., 0.5), (1., 0.5)]
                } else if *slope_up {
                    [(0., 1.), (1., 0.)]
                } else {
                    [(0., 0.), (1., 1.)]
                };
                let [from, to] = endpoints.map(|(x, y)| (box_.x + box_.w * x, box_.y + box_.h * y));
                self.push(Item::Line { from, to, width, color: edge.color.0, dashed: edge.stroke == Stroke::Dashed })
            }
        }
    }

    /// Draw exclusion group `g` at `rect`: its border, then each of its buttons where its layout
    /// puts it, as one radio group, the one its data selects turned on. A group that must be
    /// answered makes each button required. `sib` is the group's index among same-named
    /// siblings, for its SOM path.
    fn draw_group(&mut self, g: &ExclGroup, rect: Rect, parent: &Ctx, depth: usize, sib: usize) -> Result<(), XfaError> {
        if let Some(border) = g.common.border.as_ref() {
            self.draw_border(border, rect)?;
        }
        let scope = parent.with_som(&g.common, sib);
        let selected = self.data.and_then(|data| data.text_at(&data_path(self.tpl, &scope.som))).unwrap_or_default();
        let group = self.unique_name(g.common.name.as_deref().unwrap_or("group"), g.common.name.is_none());
        let inside = rect.inset(&g.common.margin);
        let mut positions = Vec::new();
        self.group_positions(g, inside.w, &scope, depth, |at, idx, rect| positions.push((at, idx, rect)));
        for (at, index, relative) in positions {
            let field = &g.fields[at];
            self.warn_other_views(&field.common);
            let visible = self.views.and(field.common.views());
            if !visible.any() {
                continue;
            }
            let fallback;
            let key = match field.items.first().filter(|s| !s.trim().is_empty()) {
                Some(key) => key.as_str(),
                None => {
                    fallback = (at + 1).to_string();
                    &fallback
                }
            };
            let radio = (&*group, key, field.tooltip.as_ref().or(g.tooltip.as_ref()).cloned(), selected.trim() == key, g.required);
            let area = Rect::new(inside.x + relative.x, inside.y + relative.y, relative.w, relative.h);
            let saved = std::mem::replace(&mut self.views, visible);
            let outcome = self.draw_field(field, area, &scope, Some(radio), index);
            self.views = saved;
            outcome?;
        }
        Ok(())
    }

    /// A picture scaled to fit `inner`, keeping its shape, from its top left.
    pub(super) fn draw_image(&mut self, data: &[u8], content_type: &str, inner: Rect) -> Result<(), XfaError> {
        self.image_bytes = self
            .image_bytes
            .checked_add(data.len())
            .filter(|&n| n <= MAX_IMAGE_BYTES)
            .ok_or_else(|| XfaError::TooLarge("the form's pictures are too large together to lay out".into()))?;
        let target = crate::image::size(data).filter(|&(w, h)| w > 0 && h > 0 && inner.w > 0. && inner.h > 0.).map_or(inner, |(w, h)| {
            let (w, h) = (w as f64, h as f64);
            let scale = (inner.w / w).min(inner.h / h);
            Rect::new(inner.x, inner.y, scale * w, scale * h)
        });
        self.push(Item::Image { rect: target, content_type: content_type.into(), data: Arc::new(data.into()) })
    }

    /// A field name made from `base` that no other field of the form has: the first keeps it,
    /// later ones get `_2`, `_3`, …, skipping a name another field already has or that the
    /// template gives another field (a template field named `Cell4_2` keeps it, and the second
    /// `Cell4` becomes `Cell4_3`). A `fallback` base, the name an unnamed field or group gets
    /// (`field`, `group`), is made up too: it doesn't take a name the template gives another
    /// field either, and a template field named `field` still gets it.
    pub(super) fn unique_name(&mut self, base: &str, fallback: bool) -> String {
        let name = clean_name(base);
        let mut candidate = name.clone();
        if fallback || self.taken.contains(&candidate) {
            self.page_names.entry(name.clone()).or_insert_with(|| self.names.get(&name).copied());
            let counter = self.names.entry(name.clone()).or_default();
            loop {
                *counter = counter.saturating_add(1);
                if *counter > 1 {
                    candidate = format!("{name}_{counter}");
                }
                if !(self.taken.contains(&candidate) || (fallback || *counter > 1) && self.template_names.contains(&candidate)) {
                    break;
                }
            }
        }
        self.taken.insert(candidate.clone());
        self.page_taken.push(candidate.clone());
        candidate
    }
}
