//! Tab-stop geometry and glyphs. Positions are measured from the text column's
//! leading edge, independent of the paragraph indent.
use super::*;
use skaf_docs::doc::props::{TAB_POS_EPS, TabLeader};

#[derive(Clone, Copy)]
pub(super) struct Track {
    pub left: f32,
    pub width: f32,
    pub rtl: bool,
}

impl Track {
    fn coordinate(self, pos: f32) -> f32 {
        self.left + if self.rtl { self.width - pos } else { pos }
    }

    // Word uses explicit stops first, then resumes the document's default grid.
    pub fn defaults(
        self,
        p: &ResolvedPara,
        tab: &WordTab,
        c: ::ui::Colors,
    ) -> impl Iterator<Item = Div> + use<> {
        let settings = &tab.session.doc.settings;
        let interval = if settings.default_tab > 1. {
            settings.default_tab
        } else {
            36.
        };
        let zoom = tab.viewport.stack.scale;
        let origin = if settings.odf.is_some_and(|o| o.tabs_from_indent) {
            p.indent_left
        } else {
            0.
        };
        let last = p
            .tabs
            .iter()
            .filter(|t| t.appearance.align != TabAlign::Clear)
            .map(|t| t.pos)
            .fold(p.indent_left.max(0.), f32::max);
        let first = ((last - origin + 0.01) / interval).floor() as i32 + 1;
        let end = ((self.width - p.indent_right.max(0.) - origin) / interval).ceil() as i32;
        // Avoid drawing a solid line when default stops are extremely close.
        let end = if interval * zoom < 4. { first } else { end };
        (first..end).map(move |n| {
            let pos = n as f32 * interval + origin;
            div()
                .absolute()
                .top(px(BASELINE + 1.))
                .left(px(self.coordinate(pos) * zoom))
                .w(px(1.))
                .h(px(4.))
                .bg(c.muted.opacity(0.65))
                .debug_selector(move || format!("word-default-tab-{pos}"))
        })
    }

    pub fn marker(self, stop: TabStop, new: bool, step: f32) -> Spec {
        Spec {
            handle: Handle::Tab {
                stop,
                new,
                rtl: self.rtl,
            },
            coordinate: self.coordinate(stop.pos),
            initial: stop.pos,
            min: step,
            max: self.width.min(1584.),
            command: "para.tabs",
            param: "set",
        }
    }

    pub fn place(self, x: f32, align: TabAlign, step: f32) -> Option<Spec> {
        let distance = (x - self.coordinate(0.)) * if self.rtl { -1. } else { 1. };
        let pos = (distance / step).round() * step;
        (pos >= step && pos <= self.width.min(1584.) && distance <= self.width).then(|| {
            self.marker(
                TabStop {
                    pos,
                    appearance: From::from((align, TabLeader::None)),
                },
                true,
                step,
            )
        })
    }
}

pub(super) fn change(
    stop: TabStop,
    new: bool,
    pos: f32,
    remove: bool,
) -> Option<serde_json::Value> {
    if remove {
        return (!new).then(|| json!({"clear":[stop.pos]}));
    }
    if !new && (stop.pos - pos).abs() < TAB_POS_EPS {
        return None;
    }
    let mut params = json!({"set":[TabStop { pos, ..stop }]});
    if !new {
        params["clear"] = json!([stop.pos]);
    }
    Some(params)
}

pub(super) fn label(align: TabAlign) -> &'static str {
    match align {
        TabAlign::Left => "Left tab",
        TabAlign::Center => "Center tab",
        TabAlign::Right => "Right tab",
        TabAlign::Decimal => "Decimal tab",
        TabAlign::Bar => "Bar tab",
        TabAlign::Num => "List tab",
        TabAlign::Clear => "Clear tab",
    }
}

// Keep the stem on the stop, even for the asymmetric left and right glyphs.
pub(super) fn glyph(align: TabAlign, ink: Rgba) -> Div {
    let stroke = |x, y, w, h| {
        div()
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(w))
            .h(px(h))
            .bg(ink)
    };
    div()
        .relative()
        .w(px(12.))
        .h(px(10.))
        .child(stroke(5., 1., 1.5, 8.))
        .when(align != TabAlign::Bar, |d| {
            let (x, width) = match align {
                TabAlign::Left | TabAlign::Num => (5., 7.),
                TabAlign::Right => (0., 6.5),
                _ => (0., 12.),
            };
            d.child(stroke(x, 7.5, width, 1.5))
        })
        .when(align == TabAlign::Decimal, |d| {
            d.child(stroke(8., 3., 2., 2.).rounded_full())
        })
}

pub(super) fn selector<Editor: crate::Host>(
    tab: &WordTab,
    c: ::ui::Colors,
    cx: &Context<Editor>,
) -> Stateful<Div> {
    let kind = tab.tab_kind;
    div()
        .id("word-tab-selector")
        .debug_selector(|| "word-tab-selector".into())
        .absolute()
        .left_0()
        .top_0()
        .occlude()
        .w(px(GUTTER))
        .h(px(TOP))
        .flex()
        .items_center()
        .justify_center()
        .border_r_1()
        .border_b_1()
        .border_color(c.line)
        .bg(surface(c))
        .child(glyph(kind, c.muted))
        .when(!tab.storage.read_only(), |d| {
            d.cursor_pointer()
                .hover(|d| d.bg(c.hover))
                .tooltip(move |_, cx| {
                    ::ui::tooltip(
                        format!(
                            "{} · Click to change type, then click the ruler to add a stop",
                            label(kind)
                        ),
                        cx,
                    )
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |editor, _: &MouseDownEvent, w, cx| {
                        let Some(tab) = editor.word_mut() else { return };
                        tab.tab_kind = match kind {
                            TabAlign::Left | TabAlign::Num => TabAlign::Center,
                            TabAlign::Center => TabAlign::Right,
                            TabAlign::Right => TabAlign::Decimal,
                            TabAlign::Decimal => TabAlign::Bar,
                            TabAlign::Bar | TabAlign::Clear => TabAlign::Left,
                        };
                        w.prevent_default();
                        cx.stop_propagation();
                        cx.notify();
                    }),
                )
        })
}

#[cfg(test)]
mod tests {
    use super::{TabAlign, TabLeader, TabStop, Track, change, json};

    #[test]
    fn rtl_tabs_measure_from_the_right_and_keep_leaders_when_moved() {
        let track = Track {
            left: 72.,
            width: 468.,
            rtl: true,
        };
        let mut stop = TabStop {
            pos: 144.,
            appearance: From::from((TabAlign::Decimal, TabLeader::Dot)),
        };
        let spec = track.marker(stop, false, 4.5);
        assert_eq!(spec.coordinate, 396.);
        assert_eq!(
            track
                .place(396., stop.appearance.align, 4.5)
                .unwrap()
                .initial,
            stop.pos
        );
        assert!(track.place(560., stop.appearance.align, 4.5).is_none());
        assert!(change(stop, false, 144.1, false).is_none());
        let edit = change(stop, false, 180., false).unwrap();
        stop.pos = 180.;
        assert_eq!(edit, json!({"clear":[144.], "set":[stop]}));
    }
}
