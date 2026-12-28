use super::super::{FIELD_SHADING, builder::overstrike, field_code_text, field_text_on, reference_link};
use super::*;
use document::{
    COMPAT_MODE_CURRENT,
    control::{CHECKED, ContentControl, ControlKind, UNCHECKED},
    para::{NoteKind, ShapeKind, Wrap},
    props::VertAlign,
};

impl ParagraphRun<'_> {
    pub(super) fn place_object(&mut self, cx: &Settings, index: usize, slot: ObjectSlot, style: &Arc<ResolvedChar>, direct: &CharProps) {
        let Some(object) = cx.p.objects.get(index) else { return self.silent_marker(slot) };
        if object.is_drawing() {
            self.drawing(cx, object, index, slot, style.position);
            return;
        }
        if let Some(full) = object.as_note_separator() {
            let width = cx.available(1.);
            let width = if full { width } else { width.min(crate::NOTE_SEP_W) };
            self.engine.clusters.push(slot.cluster(ClKind::Object(index), width, 0., 0.));
            return;
        }
        match object {
            InlineObject::ControlEnd => {
                if let Some(InlineObject::ControlStart { control }) = index.checked_sub(1).and_then(|before| cx.p.objects.get(before)) {
                    self.size_ballot(cx.p, control, slot.start);
                }
                self.silent_marker(slot);
            }
            InlineObject::Field { instr, result, code, locked, .. } => {
                if cx.env.field_codes != *code {
                    let mut shaded = style.as_ref().clone();
                    if shaded.highlight.is_none() && shaded.shading.is_none() {
                        shaded.shading = Some(FIELD_SHADING);
                    }
                    self.engine.shape_atomic(&field_code_text(instr), slot.start, slot.end, &Arc::new(shaded));
                    return;
                }
                if cx.env.fields.autofill_fields {
                    let label = crate::fields::autofill_field_name(instr).map(|name| name.replace('_', " ")).or_else(|| {
                        let keyword = crate::fields::keyword(instr);
                        if keyword.eq_ignore_ascii_case("ADDRESSBLOCK") {
                            Some("Address block".to_owned())
                        } else if keyword.eq_ignore_ascii_case("GREETINGLINE") {
                            Some("Greeting line".to_owned())
                        } else {
                            None
                        }
                    });
                    if let Some(label) = label {
                        self.engine.shape_autofill_chip(&label, slot.start, slot.end, &field_style(style, instr));
                        return;
                    }
                }
                if let Some(form) = object.legacy_form_view() {
                    if let Some(toggle) = form.checkbox() {
                        let scale = toggle.size.map_or(1., |size| size / style.size.max(0.5));
                        let (asc, desc) = self
                            .engine
                            .formats
                            .records
                            .get(slot.style as usize)
                            .map_or((style.size * 0.8, style.size * 0.2), |style| (style.ascent, style.descent));
                        let (asc, desc) = (asc * scale, desc * scale);
                        self.engine.clusters.push(slot.cluster(ClKind::Object(index), asc + desc, asc.max(0.01), desc));
                        self.anchors.boxes.push(index);
                        return;
                    }
                    if let Some(chosen) = form.shown_text() {
                        self.engine.shape_atomic(chosen, slot.start, slot.end, style);
                        return;
                    }
                }
                if *locked && crate::fields::field_name(instr) == "PAGEREF" {
                    self.engine.shape_atomic(result, slot.start, slot.end, &field_style(style, instr));
                } else if let Some(spec) = document::eq::parse_overstrike(instr) {
                    overstrike(&mut self.engine, &spec, instr, slot.start, slot.end, style, &mut self.anchors.enclosing);
                } else {
                    let fields = cx.env.fields;
                    let (show, page) = field_text_on(instr, result, fields, fields.page_at(slot.start));
                    self.anchors.page_fields |= page;
                    self.engine.shape_atomic(&show, slot.start, slot.end, &field_style(style, instr));
                }
            }
            InlineObject::NoteRef { kind, id, custom } => {
                let mut raised = style.as_ref().clone();
                raised.vert_align = VertAlign::Superscript;
                let doc = cx.env.doc;
                let fmt = if *kind == NoteKind::Footnote { doc.settings.footnote_format } else { doc.settings.endnote_format };
                let numbered;
                let text = if custom.is_empty() {
                    numbered = cx.env.fields.note_mark(*id, fmt);
                    &numbered
                } else {
                    custom
                };
                self.engine.shape_atomic(text, slot.start, slot.end, &Arc::new(raised));
                self.anchors.notes.push((self.engine.clusters.len().saturating_sub(1), *id));
            }
            InlineObject::Equation { linear, display, math } => {
                let geometry =
                    crate::math::layout_equation(math, linear, style, *display, cx.available(12.), &self.math_props, &mut self.equation_no);
                let (asc, desc) = self.engine.formats.records.get(slot.style as usize).map_or((0., 0.), |style| (style.ascent, style.descent));
                let at = self.engine.clusters.len();
                self.engine.clusters.push(slot.cluster(
                    ClKind::Object(index),
                    geometry.width,
                    geometry.ascent.max(asc).max(0.01),
                    geometry.descent.max(desc),
                ));
                self.anchors.maths.push((index, Arc::new(geometry)));
                if *display {
                    self.anchors.displays.push((at, math.jc));
                }
            }
            InlineObject::PositionalTab { align, relative_to, leader } => {
                self.anchors.tabs.push((self.engine.clusters.len(), *align, *relative_to, *leader));
                self.add(slot, ClKind::Tab);
            }
            InlineObject::Opaque { text, .. } => self.engine.shape_atomic(text, slot.start, slot.end, style),
            InlineObject::Ruby { base, ruby, align, size, raise, props, .. } => {
                let font_size = finite(*size, 1., 1584., style.size * 0.5);
                let above = finite(*raise, 0., 1584., style.size);
                let mut ruby_style = cx.run(&direct.clone().overlaid(props));
                let edits = Arc::make_mut(&mut ruby_style);
                (edits.size, edits.size_cs, edits.position, edits.vert_align) = (font_size, font_size, 0., VertAlign::Baseline);
                if let Some(shaped) = self.engine.ruby(base, ruby, *align, above, (slot.start, slot.end), (style, &ruby_style)) {
                    self.anchors.reading.push(shaped);
                }
            }
            _ => self.silent_marker(slot),
        }
    }

    fn silent_marker(&mut self, slot: ObjectSlot) {
        self.silent.push(slot.start..slot.end);
        self.add(slot, ClKind::Marker);
    }

    fn drawing(&mut self, cx: &Settings, object: &InlineObject, index: usize, slot: ObjectSlot, lift: f32) {
        let kind = ClKind::Object(index);
        let Some((original_w, original_h, float)) = object.frame().filter(|(_, _, f)| f.wrap == Wrap::Inline && !f.hidden) else {
            return self.add(slot, kind);
        };
        let env = cx.env;
        let usable = cx.available(18.);
        let mut width = original_w;
        if let InlineObject::Shape { extra, .. } = object
            && let Some(rule) = extra.hr
        {
            width = if env.width < crate::table::MEASURE_WIDE {
                usable
            } else if rule.pct > 0. {
                1.
            } else {
                original_w
            };
        }
        let expected = env.fitted.iter().find(|&(id, _)| *id == index).map_or(original_h, |&(_, h)| h);
        let doc = env.doc;
        let height = if doc.settings.odf.is_some() {
            expected
        } else {
            let units = (f64::from(expected) * 12_700.).round();
            ((units / 635.).floor() / 20.) as f32
        };
        let (mut w, mut h) = (width.clamp(1., 4000.), height.clamp(1., 4000.));
        if env.fit_objects && w > usable {
            let factor = usable / w;
            w *= factor;
            h *= factor;
        }
        let modern = doc.settings.effective_compat_mode() >= COMPAT_MODE_CURRENT;
        let [advance, total] = crate::para::drawing_extent(float, [w, h], float.effect_extent(), modern);
        let shift = finite(lift, -1584., 1584., 0.);
        self.engine.clusters.push(slot.cluster(kind, advance, total + shift, -shift));
        if matches!(object, InlineObject::Shape { kind: ShapeKind::TextBox, .. } | InlineObject::Shape { story: Some(_), .. }) {
            self.anchors.text_shapes.push(index);
        }
    }

    fn size_ballot(&mut self, para: &Paragraph, control: &ContentControl, end: usize) {
        let ControlKind::CheckBox { checked, checked_char, checked_font, unchecked_char, unchecked_font } = &control.kind else { return };
        let (ch, font) = if *checked { (*checked_char, checked_font) } else { (*unchecked_char, unchecked_font) };
        if !font.is_empty() || !matches!(ch, UNCHECKED | CHECKED | '☑') || control.radio_state().is_some() {
            return;
        }
        let [.., anchor, glyph] = self.engine.clusters.as_mut_slice() else { return };
        if anchor.kind != ClKind::Marker
            || glyph.kind != ClKind::Text
            || glyph.end != end
            || glyph.g1 != glyph.g0 + 1
            || anchor.start + OBJ.len_utf8() != glyph.start
            || glyph.start + ch.len_utf8() != end
            || para.text.get(glyph.start..end).is_none_or(|s| !s.starts_with(ch))
        {
            return;
        }
        let Some(draw) = self.engine.glyphs.get_mut(glyph.g0 as usize) else { return };
        let Some(mut run) = self.engine.formats.records.get(glyph.style as usize).cloned() else { return };
        let Some((left, bottom, right, top)) = font_store::math::glyph_bounds(&run.face, draw.gid) else { return };
        let ratio = (run.requested_face.cap_height / run.requested_face.upem) as f32;
        let current = (top - bottom) / run.face.upem as f32;
        let wanted = (1.1 * ratio).clamp(0.734, 0.8);
        if !(0.4..wanted).contains(&current) || draw.gid == 0 {
            return;
        }
        let em = run.size;
        let stretch = run.rc.scale / 100.;
        run.size *= wanted / current;
        let scale = run.size / run.face.upem as f32;
        glyph.adv = em * stretch + run.rc.spacing;
        draw.offset[0] = (em - (left + right) * scale) * stretch / 2.;
        draw.offset[1] = -bottom * scale;
        glyph.style = self.engine.formats.records.len() as u32;
        self.engine.formats.records.push(run);
    }
}

fn finite(value: f32, min: f32, max: f32, default: f32) -> f32 {
    if value.is_finite() { value.clamp(min, max) } else { default }
}

fn field_style(style: &Arc<ResolvedChar>, instr: &str) -> Arc<ResolvedChar> {
    let mut output = Arc::clone(style);
    if style.link.is_none()
        && let Some(link) = reference_link(instr)
    {
        Arc::make_mut(&mut output).link = Some(link);
    }
    output
}
