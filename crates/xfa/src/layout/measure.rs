use super::common::clamp_opt;
use super::field::auto_check_reserve;
use super::{
    Access, Ctx, ExclGroup, Face, Field, Font, Layout, Layouter, MAX_DEPTH, MAX_MEASURES, Measured, Node, Para, Placement, Rect, SomIndices, Subform,
    Ui, Value, data_path, text,
};

/// Where [`Layouter::pack_instances`] puts one object: the (child index, instance) steps to it, and
/// its place in the packed container's box.
pub(super) type Packed = (Vec<(usize, usize)>, Rect);

fn text_value(value: &Value) -> Option<std::borrow::Cow<'_, crate::model::RichText>> {
    match value {
        Value::Text(t) => Some(std::borrow::Cow::Owned(text::plain(t))),
        Value::Rich(r) => Some(std::borrow::Cow::Borrowed(r)),
        _ => None,
    }
}

impl Layouter<'_> {
    /// The width and height instance `index` of `node` under `ctx` takes in `avail_w`: its own
    /// size, else what its content needs (containers are measured once per width, depth and
    /// instance, and measuring stops at its caps). Instances differ when the data gives each its
    /// own rows (XFA 3.3, "Tables", p. 327; Chapter 9, p. 336), so with data each is measured
    /// under its own SOM path.
    pub(super) fn size_at(&self, node: &Node, avail_w: f64, ctx: &Ctx, depth: usize, index: usize) -> (f64, f64) {
        let props = node.common();
        let work = self.measures.get().saturating_add(1);
        self.measures.set(work);
        if depth > MAX_DEPTH || work > MAX_MEASURES {
            return (props.w.unwrap_or(avail_w), props.h.unwrap_or_default());
        }
        let own = ctx.with_som(props, index);
        let id = match node {
            Node::Subform(sf) => std::ptr::from_ref(sf.as_ref()) as usize,
            Node::Area(area) => std::ptr::from_ref(area.as_ref()) as usize,
            _ => return self.measure(node, avail_w, &own, &ctx.para, depth),
        };
        let path = if self.data.is_some() { own.som.clone() } else { String::new() };
        let key = (id, avail_w.to_bits(), depth, path);
        let hit = self
            .measured
            .try_borrow()
            .ok()
            .and_then(|entries| entries.get(&key).filter(|m| m.font == ctx.font && m.para == ctx.para).map(|m| m.size));
        if let Some(size) = hit {
            return size;
        }
        let size = self.measure(node, avail_w, &own, &ctx.para, depth);
        if let Ok(mut entries) = self.measured.try_borrow_mut() {
            entries.insert(key, Measured { size, font: ctx.font.clone(), para: ctx.para.clone() });
        }
        size
    }

    /// The size (width, height) of `node` within `avail_w`, uncached ([`Self::size_at`] caches it).
    /// Without a width, a container or a text draw is as wide as its content (at most `avail_w`),
    /// a button as wide as its caption and anything else takes `avail_w`; without a height, it is
    /// as tall as its content.
    /// `ctx` holds the SOM path of the instance measured: its repeating children count their
    /// instances under it, and a growing text field finds its value at it. `outer_para` is the
    /// paragraph around the node, which a field's caption takes.
    fn measure(&self, node: &Node, avail_w: f64, ctx: &Ctx, outer_para: &Para, depth: usize) -> (f64, f64) {
        let c = node.common();
        let som = &ctx.som;
        // A container without a width is as wide as its content (a radio group beside its
        // question, say), and so is a text label, within what is available, and so is a check
        // box (its box and caption); a button is as wide as its caption; any other field without
        // one takes what is available.
        let w = match c.w {
            Some(w) => w,
            None => match node {
                Node::Subform(_) | Node::ExclGroup(_) | Node::Area(_) => {
                    let inner = (avail_w - c.margin.horizontal()).max(1.0);
                    (self.content_width(node, inner, ctx, depth) + c.margin.horizontal()).min(avail_w)
                }
                Node::Draw(d) => match &d.value {
                    Value::Line { edge, .. } => (edge.thickness.clamp(0.1, 20.0) + c.margin.horizontal()).min(avail_w),
                    _ => self.natural_width(&d.value, &ctx.font, &ctx.para).map_or(avail_w, |t| (t + c.margin.horizontal()).min(avail_w)),
                },
                Node::Field(field) => return self.field_size(field, avail_w, ctx, outer_para),
            },
        };
        let w = clamp_opt(w, c.min_w, c.max_w);
        let h = match c.h {
            Some(h) => h,
            None => self.content_height(node, (w - c.margin.horizontal()).max(1.0), ctx, som, outer_para, depth) + c.margin.vertical(),
        };
        // A subform without a height is as tall as what it holds, flowed or positioned. XFA 3.3
        // p. 847 makes `minH` its minimum; Adobe Acrobat doesn't stretch one to it (IRCC's
        // IMM 5257: section 10 at `minH="58.274mm"`), and this follows Acrobat. A row, in a table
        // or not, keeps its `minH`: [`Self::cells`] has already raised its height to it.
        let min_h = match node {
            Node::Subform(_) if c.h.is_none() => None,
            _ => c.min_h,
        };
        (w, clamp_opt(h, min_h, c.max_h))
    }

    /// The height `k` takes with all its instances under the container at `som`, one under
    /// another, the first at SOM index `sib` among its siblings: each instance takes its own.
    fn instances_height(&self, k: &Node, inner_w: f64, ctx: &Ctx, depth: usize, som: &str, sib: usize) -> f64 {
        (0..self.instances(k, som)).map(|i| self.size_at(k, inner_w, ctx, depth, sib.saturating_add(i)).1).sum()
    }

    /// The height of `node`'s content within `inner_w` (inside its margins), whatever height it
    /// gives itself. `ctx` is the node's own context ([`Ctx::with_som`]), `som` its SOM path and
    /// `outer_para` the paragraph around it, which a field's caption takes.
    fn content_height(&self, node: &Node, width: f64, ctx: &Ctx, som: &str, outer: &Para, depth: usize) -> f64 {
        let sf = match node {
            Node::Subform(sf) => sf,
            Node::Area(area) => return self.positioned_height(&area.children, width, ctx, depth),
            Node::Field(field) => return self.field_height(field, width, ctx, outer),
            Node::Draw(draw) => return self.value_height(&draw.value, width, ctx),
            Node::ExclGroup(group) => return self.group_positions(group, width, ctx, depth, |_, _, _| {}),
        };
        let table = match sf.layout {
            Layout::Positioned => return self.positioned_height(&sf.children, width, ctx, depth),
            Layout::LrTb | Layout::RlTb => return self.pack_instances(&sf.children, width, ctx, depth, som).1,
            Layout::Row => return self.cells(sf, &self.columns(sf, width), width, ctx, depth + 1).1,
            Layout::Tb => None,
            Layout::Table => Some(self.columns(sf, width)),
        };
        let siblings = SomIndices::of(&sf.children);
        let mut height = 0.;
        for (at, child) in sf.children.iter().enumerate().filter(|(_, child)| child.common().presence.occupies()) {
            let index = siblings.at(at);
            match (&table, child) {
                (None, _) => height += self.instances_height(child, width, ctx, depth + 1, som, index),
                (Some(cols), Node::Subform(row)) if row.layout == Layout::Row => {
                    for i in 0..self.instances(child, som) {
                        height += self.row_height(row, cols, width, ctx, depth + 1, index.saturating_add(i));
                    }
                }
                _ => height += self.size_at(child, width, ctx, depth + 1, index).1,
            }
        }
        height
    }

    /// The natural width of a container's content within `avail_w`.
    fn content_width(&self, node: &Node, avail: f64, ctx: &Ctx, depth: usize) -> f64 {
        fn width(layout: Layout, avail: f64, children: impl Iterator<Item = (f64, f64)>) -> f64 {
            match layout {
                Layout::Row | Layout::LrTb | Layout::RlTb => {
                    let sum = children.map(|p| p.0).sum::<f64>();
                    if sum > avail + 0.05 { avail } else { sum }
                }
                Layout::Positioned => children.map(|p| p.1).fold(0., f64::max).min(avail),
                _ => children.map(|p| p.0).fold(0., f64::max).min(avail),
            }
        }
        let (layout, children) = match node {
            Node::ExclGroup(group) => {
                let indices = SomIndices::from_names(group.fields.iter().map(|f| f.common.name.as_deref()));
                return width(
                    group.layout,
                    avail,
                    group.fields.iter().enumerate().filter(|(_, f)| f.common.presence.occupies()).map(|(i, f)| {
                        let (w, h) = self.group_field_size(f, avail, ctx, depth + 1, indices.at(i));
                        (w, f.common.top_left(w, h).0 + w)
                    }),
                );
            }
            Node::Subform(sf) if sf.layout == Layout::Table && !sf.column_widths.is_empty() => {
                return sf.column_widths.iter().sum::<f64>().min(avail);
            }
            Node::Subform(sf) => (sf.layout, &sf.children),
            Node::Area(area) => (Layout::Positioned, &area.children),
            _ => return avail,
        };
        let siblings = SomIndices::of(children);
        width(
            layout,
            avail,
            children.iter().enumerate().filter(|(_, c)| c.common().presence.occupies()).map(|(i, child)| {
                let (w, h) = self.size_at(child, avail, ctx, depth + 1, siblings.at(i));
                (w, child.standing_box(w, h).right())
            }),
        )
    }

    /// How wide check box `f` is without a width of its own (XFA 3.3 Ch.8, growable fields): its
    /// box and widget margins, plus its caption beside it (its reserve, else its text), or the
    /// wider of the two when the caption is above or below.
    fn check_width(&self, f: &Field, ctx: &Ctx) -> f64 {
        let widget = f.check_size.unwrap_or(10.) + f.ui_margin.horizontal();
        let Some(cap) = &f.caption else { return widget };
        if !cap.presence.occupies() || cap.placement == Placement::Inline {
            return widget;
        }
        let stacked = matches!(cap.placement, Placement::Top | Placement::Bottom);
        if !stacked && let Some(reserve) = cap.reserve {
            return widget + reserve;
        }
        let font = ctx.font.apply(&cap.font);
        let minimum = self.natural_width(&cap.value, &font, &ctx.para.apply(&cap.para)).map_or(0., |w| w + 2.);
        if stacked { widget.max(minimum) } else { widget + minimum }
    }

    /// How wide text `v` is unwrapped, in `font` and `para`, with a hair to spare so that laying
    /// it out at that width keeps it on its lines; `None` for what isn't text, or text that draws
    /// nothing.
    fn natural_width(&self, v: &Value, font: &Font, para: &Para) -> Option<f64> {
        let rich = text_value(v)?;
        let width = text::natural_width(&rich, para, &Face::of(font), &|id, limit| self.embed(id, limit));
        (width > 0.).then_some(width + 0.01)
    }

    /// How tall value `v` is laid out `w` wide: text wrapped in the context's font and paragraph,
    /// an image at its aspect ratio, and nothing for lines, rectangles and empty values.
    fn value_height(&self, v: &Value, w: f64, ctx: &Ctx) -> f64 {
        if let Some(value) = text_value(v) {
            return text::measure_height(&value, w, &ctx.para, &Face::of(&ctx.font), &|id, limit| self.embed(id, limit));
        }
        if let Value::Image { data, .. } = v {
            return crate::image::size(data).filter(|&(iw, _)| iw != 0).map_or(w, |(iw, ih)| w * ih as f64 / iw as f64);
        }
        0.
    }

    /// Where field `f`'s caption goes and how much room it takes from the field's box, or `None`
    /// when it has no caption that takes room (a button's is drawn inside its box). `ctx` is the
    /// field's own and `outer_para` the paragraph around the field: the caption is measured in
    /// the field's font (XFA 3.3, "Formatting Text That Appears as Fixed or Variable Content",
    /// p. 43) and the outer paragraph, each with the caption's own properties on top, as it is
    /// drawn.
    pub(super) fn caption_reserve(&self, f: &Field, inner_w: f64, ctx: &Ctx, outer_para: &Para) -> Option<(Placement, f64)> {
        let cap =
            f.caption.as_ref().filter(|cap| cap.presence.occupies() && f.ui != Ui::Button && (cap.reserve.is_some() || !cap.value.is_empty()))?;
        let side = match cap.placement {
            Placement::Inline if f.ui == Ui::CheckButton => return None,
            Placement::Inline => Placement::Left,
            other => other,
        };
        let width = cap.reserve.unwrap_or_else(|| {
            let face = Face::of(&ctx.font.apply(&cap.font));
            if matches!(side, Placement::Top | Placement::Bottom) {
                let text = text_value(&cap.value).unwrap_or_else(|| std::borrow::Cow::Owned(text::plain(&cap.value.plain().unwrap_or_default())));
                text::measure_height(&text, inner_w, &outer_para.apply(&cap.para), &face, &|id, limit| self.embed(id, limit))
            } else {
                (face.width(&cap.value.plain().unwrap_or_default()) + 2.).min(inner_w * 0.6)
            }
        });
        Some((side, width))
    }

    /// The height of field `f`'s content within `inner_w` (inside its margins): its widget (a check
    /// box, a button's caption, or one line of text or three when multi-line, more for a text field
    /// that grows) plus a caption above or below it, or the taller of the two for one beside it.
    /// `ctx` is the field's own and `outer_para` the paragraph around it, which its caption takes.
    fn field_height(&self, f: &Field, inner_w: f64, ctx: &Ctx, outer: &Para) -> f64 {
        let caption_height = |width: f64| {
            f.caption.as_ref().map_or(0., |caption| {
                let temp;
                let rich = match &caption.value {
                    Value::Rich(r) => r,
                    value => {
                        temp = text::plain(&value.plain().unwrap_or_default());
                        &temp
                    }
                };
                let font = Face::of(&ctx.font.apply(&caption.font));
                text::measure_height(rich, width.max(1.), &outer.apply(&caption.para), &font, &|id, max| self.embed(id, max))
            })
        };
        let line = text::line_height(ctx.font.apply(&f.common.font).size);
        let control = match f.ui {
            Ui::CheckButton => line.max(f.check_size.unwrap_or(10.)),
            Ui::Button if f.caption.as_ref().is_some_and(|c| !c.value.is_empty()) => {
                caption_height(inner_w - f.ui_margin.horizontal()) + f.ui_margin.vertical()
            }
            _ => {
                let placeholder = if f.multiline && f.common.min_h.is_none() { 3. * line } else { line };
                let content = self.grown_text_height(f, inner_w, ctx, outer);
                content.max(placeholder) + 4. + f.ui_margin.vertical()
            }
        };
        let Some((side, reserve)) = self.caption_reserve(f, inner_w, ctx, outer) else { return control };
        if matches!(side, Placement::Top | Placement::Bottom) {
            return control + reserve;
        }
        let width = auto_check_reserve(f, side, inner_w, None).unwrap_or_else(|| reserve.min(inner_w));
        control.max(caption_height(width))
    }

    /// The face a field's text is laid out in: at its horizontal scale when the layout draws
    /// the text itself (a non-interactive field), as designed when the forms layer draws it in
    /// a widget, whose appearances have no horizontal scaling.
    pub(super) fn field_text_face(f: &Field, font: &Font) -> Face {
        let face = Face::of(font);
        if f.access == Access::NonInteractive { face } else { face.unscaled() }
    }

    /// The height the text of a multi-line text field takes (its value in the data, else the
    /// template's), for a field without a fixed height, which grows to hold its text. `ctx`
    /// is the field's own (its SOM ends in the field) and `outer_para` the paragraph around it.
    /// Zero for anything else. A nameless field takes no part in data binding (XFA 3.3 p. 194),
    /// and its `ctx` ends in its parent: its text is the template's.
    fn grown_text_height(&self, f: &Field, inner_w: f64, ctx: &Ctx, outer_para: &Para) -> f64 {
        if !f.grows_with_text() {
            return 0.;
        }
        let stored = self.data.filter(|_| f.common.name.is_some()).and_then(|data| data.value_at(&data_path(self.tpl, &ctx.som)));
        let value = stored.filter(|v| !v.trim().is_empty()).or_else(|| f.value.plain());
        let Some(value) = value.as_deref().filter(|v| !v.trim().is_empty()) else { return 0. };
        let beside = self
            .caption_reserve(f, inner_w, ctx, outer_para)
            .filter(|(placement, _)| !matches!(placement, Placement::Top | Placement::Bottom))
            .map_or(0., |(_, r)| r);
        let padding = if f.access == Access::NonInteractive { 0. } else { 4. };
        let width = (inner_w - beside - f.ui_margin.horizontal() - padding).max(1.);
        let face = Self::field_text_face(f, &ctx.font.apply(&f.common.font));
        text::measure_height(&text::plain(value.trim_end()), width, &ctx.para, &face, &|_, _| String::new())
    }

    /// The height of an exclusion group's fields at `inner_w`, by the group's layout: stacked
    /// top to bottom, at their own positions, or packed in rows.
    fn field_size(&self, f: &Field, avail: f64, ctx: &Ctx, outer: &Para) -> (f64, f64) {
        let c = &f.common;
        let margin = c.margin;
        let w = c.w.unwrap_or_else(|| match f.ui {
            Ui::Button => f
                .caption
                .as_ref()
                .and_then(|cap| self.natural_width(&cap.value, &ctx.font.apply(&cap.font), &outer.apply(&cap.para)))
                .map_or(avail, |t| t + margin.horizontal() + f.ui_margin.horizontal()),
            Ui::CheckButton => (self.check_width(f, ctx) + margin.horizontal()).min(avail),
            _ => avail,
        });
        let w = clamp_opt(w, c.min_w, c.max_w);
        let h = c.h.unwrap_or_else(|| self.field_height(f, (w - margin.horizontal()).max(1.), ctx, outer) + margin.vertical());
        (w, clamp_opt(h, c.min_h, c.max_h))
    }

    fn group_field_size(&self, f: &Field, avail: f64, parent: &Ctx, depth: usize, idx: usize) -> (f64, f64) {
        self.measures.set(self.measures.get().saturating_add(1));
        if depth > MAX_DEPTH || self.measures.get() > MAX_MEASURES {
            return (f.common.w.unwrap_or(avail), f.common.h.unwrap_or_default());
        }
        self.field_size(f, avail, &parent.with_som(&f.common, idx), &parent.para)
    }

    pub(super) fn group_positions(&self, g: &ExclGroup, width: f64, ctx: &Ctx, depth: usize, mut emit: impl FnMut(usize, usize, Rect)) -> f64 {
        let mut x = 0.;
        let mut y = 0.;
        let mut line = 0_f64;
        let mut bottom = 0_f64;
        let ids = SomIndices::from_names(g.fields.iter().map(|f| f.common.name.as_deref()));
        for (i, field) in g.fields.iter().enumerate().filter(|(_, f)| f.common.presence.occupies()) {
            let c = &field.common;
            let avail = if g.layout == Layout::Positioned { (width - c.x.unwrap_or_default()).max(1.) } else { width };
            let idx = ids.at(i);
            let (w, h) = self.group_field_size(field, avail, ctx, depth + 1, idx);
            let (left, top) = match g.layout {
                Layout::Positioned => c.top_left(w, h),
                Layout::Tb => {
                    let top = y;
                    y += h;
                    (0., top)
                }
                _ => {
                    if x > 0. && x + w > width + 0.05 {
                        x = 0.;
                        y += line;
                        line = 0.;
                    }
                    let left = x;
                    x += w;
                    line = line.max(h);
                    (left, y)
                }
            };
            let rect = Rect::new(left, top, w, h);
            bottom = bottom.max(rect.bottom());
            emit(i, idx, rect);
        }
        bottom
    }

    pub(super) fn positioned_size(&self, node: &Node, width: f64, ctx: &Ctx, depth: usize, index: usize) -> (f64, f64) {
        let available = (width - node.common().x.unwrap_or_default()).max(1.);
        self.size_at(node, available, ctx, depth + 1, index)
    }

    fn positioned_height(&self, children: &[Node], inner_w: f64, ctx: &Ctx, depth: usize) -> f64 {
        let ordinals = SomIndices::of(children);
        let mut extent = 0_f64;
        for (i, child) in children.iter().enumerate() {
            if child.common().presence.occupies() {
                let (w, h) = self.positioned_size(child, inner_w, ctx, depth, ordinals.at(i));
                extent = extent.max(child.standing_box(w, h).bottom());
            }
        }
        extent
    }

    /// Left-to-right packing: rows of children, wrapped at the available width, as (steps, place).
    /// The steps are (child index, instance) from the packed container down to the object: one
    /// step for a child, more for a member of a `subformSet`, which is transparent to layout (XFA
    /// 3.3 p. 357), so its members go on among the container's other children. A repeating
    /// subform is packed once per instance it has under the container at `som`.
    pub(super) fn pack_instances(&self, children: &[Node], inner_w: f64, ctx: &Ctx, depth: usize, som: &str) -> (Vec<Packed>, f64) {
        let mut out = Vec::new();
        let mut line = (0.0, 0.0, 0.0);
        self.pack_into(children, inner_w, ctx, depth, som, &mut Vec::new(), &mut line, &mut out);
        (out, line.1 + line.2)
    }

    /// [`Self::pack_instances`] from `line` (x, y, the line's height so far), the steps to
    /// `children` being `path`.
    #[allow(clippy::too_many_arguments)]
    fn pack_into(
        &self,
        children: &[Node],
        inner_w: f64,
        ctx: &Ctx,
        depth: usize,
        som: &str,
        path: &mut Vec<(usize, usize)>,
        line: &mut (f64, f64, f64),
        out: &mut Vec<Packed>,
    ) {
        if depth > MAX_DEPTH {
            return;
        }
        let siblings = SomIndices::of(children);
        for (slot, node) in children.iter().enumerate().filter(|(_, n)| n.common().presence.occupies()) {
            for copy in 0..self.instances(node, som) {
                if self.measures.get() > MAX_MEASURES {
                    return;
                }
                let index = siblings.at(slot).saturating_add(copy);
                path.push((slot, copy));
                if let Node::Subform(sf) = node
                    && sf.set
                {
                    self.measures.set(self.measures.get().saturating_add(1));
                    let context = ctx.with_som(&sf.common, index);
                    self.pack_into(&sf.children, inner_w, &context, depth + 1, &context.som, path, line, out);
                } else {
                    let (w, h) = self.size_at(node, inner_w, ctx, depth + 1, index);
                    if line.0 > 0.0 && line.0 + w > inner_w + 0.05 {
                        line.1 += line.2;
                        line.0 = 0.0;
                        line.2 = 0.0;
                    }
                    out.push((path.clone(), Rect::new(line.0, line.1, w, h)));
                    line.0 += w;
                    line.2 = line.2.max(h);
                }
                path.pop();
            }
        }
    }

    /// Cell rectangles of a row (relative to the row's inner box) and the row height. Each cell
    /// is measured under its own SOM index among its same-named siblings (`qty[1]`, not
    /// `qty[0]`), the index [`Self::draw_row`] draws it at, so a cell that grows with its value
    /// takes its own value's height.
    pub(super) fn cells(&self, row: &Subform, cols: &[f64], inner_w: f64, parent: &Ctx, depth: usize) -> (Vec<(usize, Rect)>, f64) {
        let scope = parent.child(&row.common);
        let siblings = SomIndices::of(&row.children);
        let mut column = 0usize;
        let mut x = 0.;
        let mut tallest = 0_f64;
        let mut positions = Vec::new();
        for (i, node) in row.children.iter().enumerate().filter(|(_, node)| node.common().presence.occupies()) {
            let common = node.common();
            let next = column.saturating_add(common.col_span.max(1));
            let width = cols
                .get(column..next.min(cols.len()))
                .filter(|s| !s.is_empty())
                .map_or_else(|| common.w.unwrap_or((inner_w - x).max(1.)), |s| s.iter().sum());
            let index = siblings.at(i);
            let height_limits = match node {
                Node::Subform(sf) if common.h.is_some() && matches!(sf.layout, Layout::Table | Layout::Tb | Layout::LrTb | Layout::RlTb) => {
                    Some(None)
                }
                Node::Field(f) if f.ui == Ui::Button && common.w.is_none() && common.h.is_none() => Some(common.min_h),
                _ => None,
            };
            let height = if let Some(minimum) = height_limits {
                self.measures.set(self.measures.get().saturating_add(1));
                let child = scope.with_som(common, index);
                let inner = (width - common.margin.horizontal()).max(1.);
                let content = self.content_height(node, inner, &child, &child.som, &scope.para, depth + 1);
                clamp_opt(content + common.margin.vertical(), minimum, common.max_h)
            } else {
                self.size_at(node, width, &scope, depth + 1, index).1
            };
            positions.push((i, Rect::new(x, 0., width, height)));
            x += width;
            column = next;
            tallest = tallest.max(height);
        }
        let height = row.common.h.unwrap_or(tallest + row.common.margin.vertical());
        (positions, clamp_opt(height, row.common.min_h, row.common.max_h))
    }

    /// The height of instance `sib` of `row` in the table at `ctx`, measured as [`Self::draw_row`]
    /// draws it: under the instance's own SOM path, so a cell that grows with its text takes
    /// that instance's value (XFA 3.3, "Tables", p. 327; "Growable Containers", p. 275).
    pub(super) fn row_height(&self, row: &Subform, cols: &[f64], inner_w: f64, ctx: &Ctx, depth: usize, sib: usize) -> f64 {
        self.cells(row, cols, inner_w, &ctx.with_som(&row.common, sib), depth).1
    }
}
