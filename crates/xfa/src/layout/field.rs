use super::common::{button_action, date_pattern};
use super::items::{BorderShape, Item, Widget, WidgetBorder, WidgetKind};
use super::{
    Access, Border, Ctx, Engine, Face, Field, HAlign, Layouter, MAX_DATA_IMAGE, Margin, Para, Placement, Presence, Rect, Ui, VAlign, Value, Views,
    XfaError, data_date_letters, data_path, data_to_iso, is_on, iso_to_pattern, pattern_to_iso, text,
};

type Radio<'a> = (&'a str, &'a str, Option<String>, bool, bool);

fn caption_boxes(inner: Rect, side: Placement, reserve: f64) -> (Rect, Rect) {
    let vertical = matches!(side, Placement::Top | Placement::Bottom);
    let end = matches!(side, Placement::Bottom | Placement::Right);
    let extent = if vertical { inner.h } else { inner.w };
    let reserve = reserve.max(0.0);
    let taken = reserve.min(extent);
    let start = if end { extent - taken } else { 0.0 };
    let offset = if end { 0.0 } else { reserve };
    if vertical {
        (Rect::new(inner.x, inner.y + start, inner.w, taken), Rect::new(inner.x, inner.y + offset, inner.w, extent - reserve))
    } else {
        (Rect::new(inner.x + start, inner.y, taken, inner.h), Rect::new(inner.x + offset, inner.y, extent - reserve, inner.h))
    }
}

fn field_image(text: &str) -> Result<Option<Vec<u8>>, &'static str> {
    let limit = MAX_DATA_IMAGE / 3 * 4 + 4;
    let encoded = text.bytes().filter(|b| !b.is_ascii_whitespace()).take(limit + 1).collect::<Vec<_>>();
    if encoded.is_empty() {
        return Ok(None);
    }
    if encoded.len() > limit {
        return Err("the picture in the data is larger than 32 MB and is left out");
    }
    let bytes =
        base64::engine::general_purpose::STANDARD.decode(encoded).map_err(|_| "the data holds no readable picture (not base64) and is left out")?;
    if crate::image::kind(&bytes).is_none() {
        return Err("the picture in the data is not a JPEG, PNG, GIF, BMP or TIFF and is left out");
    }
    Ok(Some(bytes))
}

impl Layouter<'_> {
    pub(super) fn draw_field(&mut self, f: &Field, rect: Rect, ctx: &Ctx, radio: Option<Radio<'_>>, sib: usize) -> Result<(), XfaError> {
        if let Some(border) = f.common.border.as_ref().filter(|_| f.ui != Ui::Button) {
            let first = self.item_count();
            self.draw_border(border, rect)?;
            self.field_border = Some((first, self.item_count()));
        }
        let style = ctx.child(&f.common);
        let inner = rect.inset(&f.common.margin);
        let boxes = self
            .caption_reserve(f, inner.w, &style, &ctx.para)
            .map(|(side, r)| caption_boxes(inner, side, auto_check_reserve(f, side, inner.w, Some(inner.h)).unwrap_or(r)));
        let ui = boxes.map_or(inner, |(_, widget)| widget);
        if let Some(((caption_box, _), caption)) = boxes.zip(f.caption.as_ref()).filter(|(_, c)| c.presence == Presence::Visible) {
            self.draw_value_text(&caption.value, caption_box, &style.font.apply(&caption.font), &ctx.para.apply(&caption.para), &ctx.som)?;
        }
        if f.ui == Ui::Unknown {
            self.warn_once("a field of an unknown kind is left blank");
            return Ok(());
        }
        let label = f.common.name.as_deref().unwrap_or("field");
        let som = if style.som.is_empty() { format!("{label}[{sib}]") } else { format!("{}.{label}[{sib}]", style.som) };
        let data = self.data.and_then(|d| d.get(&data_path(self.tpl, &som)));
        let content = ui.inset(&f.ui_margin);
        match f.ui {
            Ui::ImageEdit => {
                let bytes = match data.map_or(Ok(None), |n| field_image(&n.text)) {
                    Ok(bytes) => bytes,
                    Err(reason) => {
                        self.warn_once(format!("{}: {reason}", f.common.name.as_deref().unwrap_or("an image field")));
                        None
                    }
                };
                if let Some(bytes) = bytes {
                    self.draw_image(&bytes, "", content)?;
                } else if let Value::Image { data, content_type, .. } = &f.value {
                    self.draw_image(data, content_type, content)?;
                }
            }
            Ui::Barcode => {
                self.warn_once("barcode fields show their value as text, not as bars");
                if let Some(value) = data.map(|n| n.text.clone()).or_else(|| f.value.plain()).filter(|v| !v.trim().is_empty()) {
                    let para = Para { h_align: HAlign::Center, ..style.para.clone() };
                    self.draw_value_text(&Value::Text(value), content, &style.font, &para, &style.som)?;
                }
                return Ok(());
            }
            _ => {}
        }
        if f.access == Access::NonInteractive && f.ui != Ui::Button {
            return self.draw_value_text(&f.value, content, &style.font, &style.para, &style.som);
        }
        let raw = data.and_then(|n| n.value_at(&[]));
        if f.grows_with_text() && rect.h > self.cursor().0.h + 0.01 {
            let value = raw.as_ref().filter(|s| !s.trim().is_empty()).cloned().or_else(|| f.value.plain());
            if let Some(value) = value.filter(|s| !s.trim().is_empty()) {
                self.warn_once(format!(
                    "{}: its text is longer than a page; it is shown across pages and can't be edited here",
                    f.common.name.as_deref().unwrap_or("a text field")
                ));
                let margin = &f.ui_margin;
                let inset = Margin { top: margin.top + 2.0, right: margin.right + 2.0, bottom: margin.bottom + 2.0, left: margin.left + 2.0 };
                let para = Para { v_align: VAlign::Top, ..style.para.clone() };
                let face = Self::field_text_face(f, &style.font);
                return self.push_block(text::layout(&text::plain(value.trim_end()), ui.inset(&inset), &para, &face, &|_, _| String::new()));
            }
        }
        let (face, h_align) = match f.caption.as_ref().filter(|_| f.ui == Ui::Button) {
            Some(c) => (Face::of(&style.font.apply(&c.font)), ctx.para.apply(&c.para).h_align),
            None => (Face::of(&style.font), style.para.h_align),
        };
        let default = f.value.plain().map(|s| f.saved_value(s.trim())).filter(|s| !s.is_empty());
        let saved = raw.as_deref().map(str::trim).filter(|s| !s.is_empty());
        let current = saved.or(default.as_deref());
        let name = self.unique_name(label, f.common.name.is_none());
        let mut widget = Widget {
            rect: ui,
            kind: WidgetKind::Text,
            name,
            som,
            tooltip: f.tooltip.clone(),
            face: face.unscaled(),
            h_align,
            multiline: f.multiline,
            max_chars: f.max_chars,
            read_only: matches!(f.access, Access::ReadOnly | Access::Protected),
            border: widget_border(f.ui_border.as_ref(), f.ui == Ui::CheckButton),
            value: current.map(str::to_owned),
            default: default.clone(),
            action: None,
            items: Vec::new(),
            no_scroll: f.no_scroll,
            display_date: None,
            views: Views::ALL,
            required: f.required || radio.as_ref().is_some_and(|r| r.4),
        };
        match f.ui {
            Ui::CheckButton => {
                let s = f.check_size.unwrap_or(10.0).min(ui.w.max(1.0)).min(ui.h.max(1.0));
                let dx = match (boxes.is_some(), style.para.h_align) {
                    (false, _) | (_, HAlign::Right) => 1.0,
                    (_, HAlign::Center) => 0.5,
                    _ => 0.0,
                };
                let dy = match style.para.v_align {
                    VAlign::Top => 0.0,
                    VAlign::Middle => 0.5,
                    VAlign::Bottom => 1.0,
                };
                widget.rect = Rect::new(ui.x + dx * (ui.w - s), ui.y + dy * (ui.h - s), s, s);
                let on = f.items.first().map(String::as_str).filter(|s| !s.trim().is_empty()).unwrap_or("1");
                let checked = if let Some((group, key, tip, chosen, _)) = radio {
                    widget.kind = WidgetKind::Radio { group: group.into(), on: key.into(), round: f.check_round };
                    widget.items.push(key.into());
                    widget.tooltip = tip.or(widget.tooltip);
                    chosen
                } else {
                    widget.kind = WidgetKind::CheckBox { on: on.into(), round: f.check_round };
                    widget.items = vec![on.into(), f.items.get(1).cloned().unwrap_or_default()];
                    current.is_some_and(|v| is_on(v, on))
                };
                widget.value = checked.then(|| on.into());
            }
            Ui::Button => {
                let caption = f.caption.as_ref().and_then(|c| c.value.plain()).unwrap_or_default();
                widget.kind = WidgetKind::Button { caption: caption.trim().into() };
                widget.rect = rect;
                widget.border = widget_border(f.common.border.as_ref(), false);
                widget.value = None;
                widget.action = button_action(&f.scripts);
            }
            Ui::DateTimeEdit if crate::data::is_time_field(f) => {
                let pattern = crate::data::time_pattern(f);
                widget.value = current.map(|v| crate::data::canonical_to_pattern(v, &pattern));
                widget.default = default.as_deref().map(|v| crate::data::canonical_to_pattern(v, &pattern));
                widget.display_date = f.display_picture.as_deref().and_then(crate::data::time_letters);
                widget.kind = WidgetKind::Time(pattern);
            }
            Ui::DateTimeEdit => {
                let pattern = date_pattern(f.picture.as_deref());
                widget.default = default.as_deref().map(|v| canonical_date_in(v, &pattern));
                widget.value =
                    saved.map(|v| iso_to_pattern(&data_to_iso(v, data_date_letters(f).as_deref()), &pattern)).or_else(|| widget.default.clone());
                widget.display_date = f.display_picture.as_deref().and_then(crate::data::date_letters);
                widget.kind = WidgetKind::Date(pattern);
            }
            Ui::ChoiceList => {
                let options = f.items.iter().enumerate().map(|(i, label)| (f.item_values.get(i).unwrap_or(label).clone(), label.clone())).collect();
                widget.kind = WidgetKind::Choice { options, list_box: f.choice.list_box, multi: f.choice.multi, editable: f.choice.editable };
                widget.value = current.map(|v| f.saved_value(v));
            }
            Ui::Signature => {
                widget.kind = WidgetKind::Signature;
                widget.value = None;
            }
            Ui::ImageEdit => {
                widget.kind = WidgetKind::Image;
                widget.value = None;
                widget.border = widget_border(None, false);
            }
            Ui::PasswordEdit => widget.kind = WidgetKind::Password,
            _ => {}
        }
        if widget.rect.w >= 1.0 && widget.rect.h >= 1.0 {
            self.fields += 1;
            self.push(Item::Widget(Box::new(widget)))?;
        }
        Ok(())
    }
}

/// The room a caption without a reserve takes beside a check box: all the box leaves of a
/// content area `w` wide (and `h` tall, when known), the box at the size it can be drawn there.
/// `None` for any other field, or a caption with a reserve of its own.
pub(super) fn auto_check_reserve(f: &Field, placement: Placement, w: f64, h: Option<f64>) -> Option<f64> {
    let caption = f.caption.as_ref()?;
    if f.ui != Ui::CheckButton || caption.reserve.is_some() {
        return None;
    }
    let available = if matches!(placement, Placement::Top | Placement::Bottom) { h? } else { w };
    let limited = h.into_iter().chain([w]).fold(f.check_size.unwrap_or(10.), |side, limit| side.min(limit.max(1.)));
    Some((available - limited).max(0.))
}

/// The widget's own border from the `<ui>` border element. Without one, a check box gets a
/// solid box, as Designer draws it, and any other field has no box of its own.
fn widget_border(b: Option<&Border>, check: bool) -> WidgetBorder {
    if let Some(border) = b {
        let edges = border.visible_edges();
        let shown = border.edges.iter().zip(edges).find_map(|(edge, show)| show.then_some(*edge));
        let shape = if shown.is_none() {
            BorderShape::None
        } else if edges == [false, false, true, false] {
            BorderShape::Underline
        } else {
            BorderShape::Full
        };
        return WidgetBorder {
            shape,
            fill: border.fill().map(|c| c.0),
            color: shown.map(|edge| edge.color.0),
            width: shown.unwrap_or_default().thickness.clamp(0.1, 12.),
        };
    }
    WidgetBorder {
        shape: if check { BorderShape::Full } else { BorderShape::None },
        fill: check.then_some([1.; 3]),
        color: check.then_some([0.; 3]),
        width: if check { 0.5 } else { 0. },
    }
}

/// A template's canonical date `v` (ISO `2016-10-11`, or its basic form `20161011`) written in
/// `pattern`; anything else as it is.
fn canonical_date_in(v: &str, pattern: &str) -> String {
    let input = if v.contains('-') { "yyyy-mm-dd" } else { "yyyymmdd" };
    pattern_to_iso(v, input).map_or_else(|| v.to_owned(), |iso| iso_to_pattern(&iso, pattern))
}
