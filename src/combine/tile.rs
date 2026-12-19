//! Presentation shared by the Combine grid and list.
use super::{CARD_WIDTH, DRAG_SOURCE_OPACITY, FileLogo, Pages, SourceFailure, SourceStatus};
use crate::{Colors, col, icon, row, ui};
use gpui::{prelude::*, *};
use std::{cell::Cell, rc::Rc, sync::Arc};

pub(super) struct Tile<'a> {
    pub(super) focus_id: SharedString,
    pub(super) display_name: String,
    pub(super) description: SharedString,
    pub(super) status: &'a SourceStatus,
    pub(super) pages: &'a Pages,
    pub(super) list: bool,
    pub(super) selected: bool,
    pub(super) moving: bool,
    pub(super) settle: Option<(Point<Pixels>, f32)>,
    pub(super) drop_after: Option<bool>,
    pub(super) art: Option<Arc<RenderImage>>,
    pub(super) measured_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
}

impl Tile<'_> {
    pub(super) fn render(
        self,
        c: Colors,
        dark: bool,
        select: ui::Control,
        actions: Option<Div>,
    ) -> Stateful<Div> {
        let Self {
            focus_id,
            display_name,
            description,
            status,
            pages,
            list,
            selected,
            moving,
            settle,
            drop_after,
            art,
            measured_bounds,
        } = self;
        let caption = match status {
            SourceStatus::Ready(_) => match pages {
                Pages::File(pages) => {
                    if pages.len() == 1 {
                        "1 page".into()
                    } else {
                        format!("{} pages", pages.len())
                    }
                }
                Pages::Page(page) => format!("Page {}", page + 1),
            },
            SourceStatus::Failed(error) if error.unsupported_extension.is_some() => {
                "Unsupported format".into()
            }
            SourceStatus::Failed(error) => error.message.clone(),
            SourceStatus::Loading => "Preparing preview…".into(),
            SourceStatus::QueuedOffice(_) => "Converts when you combine".into(),
        };
        let face = row()
            .id("combine-card-face")
            .size_full()
            .relative()
            .rounded(px(8.))
            .border_1()
            .border_color(if selected { rgb(0xea580c) } else { c.line })
            .bg(c.bg)
            .hover(|card| card.border_color(if selected { rgb(0xea580c) } else { c.ring }))
            .when_some(settle, |face, (offset, opacity)| {
                face.left(offset.x).top(offset.y).opacity(opacity)
            })
            .when(moving, |face| face.opacity(DRAG_SOURCE_OPACITY))
            .child(
                select
                    .without_pressed_fill()
                    .size_full()
                    .flex_shrink(1.)
                    .min_w_0()
                    .aria_selected(selected)
                    .when(list, |control| control.px(px(9.)).gap(px(12.)))
                    .when(!list, |control| control.flex_col().items_stretch())
                    .child(combine_item_art(
                        c,
                        dark,
                        status,
                        list,
                        art,
                        measured_bounds,
                    ))
                    .child(
                        col()
                            .min_w_0()
                            .when(list, |s| s.flex_1())
                            .when(!list, |s| s.flex_none().px(px(10.)).pb(px(8.)))
                            .child(
                                div()
                                    .truncate()
                                    .font_weight(FontWeight::MEDIUM)
                                    .line_height(px(18.))
                                    .child(display_name),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(11.))
                                    .line_height(px(16.))
                                    .text_color(if matches!(status, SourceStatus::Failed(_)) {
                                        c.danger
                                    } else {
                                        c.muted
                                    })
                                    .child(caption),
                            ),
                    ),
            )
            .when_some(actions, |card, actions| card.child(actions));
        row()
            .id(focus_id.clone())
            .debug_selector(|| focus_id.to_string())
            .tooltip(move |_, cx| ui::tooltip(description.clone(), cx))
            .relative()
            .when(list, |card| card.w_full())
            .when(!list, |card| card.w(px(CARD_WIDTH)).flex_none())
            .child(face)
            .when_some(drop_after, |card, after| {
                card.child(
                    div()
                        .absolute()
                        .bg(rgb(0xea580c))
                        .rounded_full()
                        .when(list, |marker| {
                            marker
                                .left_0()
                                .right_0()
                                .h(px(3.))
                                .when(after, |marker| marker.bottom(px(-5.)))
                                .when(!after, |marker| marker.top(px(-5.)))
                        })
                        .when(!list, |marker| {
                            marker
                                .top_0()
                                .bottom_0()
                                .w(px(3.))
                                .when(after, |marker| marker.right(px(-10.)))
                                .when(!after, |marker| marker.left(px(-10.)))
                        }),
                )
            })
    }
}
pub(super) fn actions(list: bool, c: Colors) -> Div {
    row()
        .gap(px(2.))
        .when(list, |s| s.flex_none().mr(px(8.)))
        .when(!list, |s| {
            s.absolute()
                .top(px(10.))
                .right(px(10.))
                .rounded(px(5.))
                .bg(c.bg)
                .border_1()
                .border_color(c.line)
        })
}
fn combine_item_art(
    c: Colors,
    dark: bool,
    status: &SourceStatus,
    list: bool,
    art: Option<Arc<RenderImage>>,
    measured_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
) -> Div {
    div()
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .bg(c.footer)
        .overflow_hidden()
        .when(list, |art| {
            art.flex_none().w(px(44.)).h(px(35.)).rounded(px(3.))
        })
        .when(!list, |art| {
            art.flex_1().min_h_0().m(px(7.)).rounded(px(4.)).p(px(7.))
        })
        .child(match art {
            Some(art) => img(art)
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            None => {
                let size = if list { 17. } else { 32. };
                match status {
                    SourceStatus::Failed(SourceFailure {
                        unsupported_extension: Some(ext),
                        ..
                    }) => file_extension_icon(ext, 0x626b77, list, dark).into_any_element(),
                    SourceStatus::Failed(_) => icon("triangle-alert", size)
                        .text_color(c.danger)
                        .into_any_element(),
                    SourceStatus::Loading => {
                        icon("loader", size).text_color(c.muted).into_any_element()
                    }
                    SourceStatus::Ready(ready) => ready.logo.view(list, dark).into_any_element(),
                    SourceStatus::QueuedOffice(logo) => logo.view(list, dark).into_any_element(),
                }
            }
        })
        .child(
            canvas(
                move |bounds, _, _| measured_bounds.set(Some(bounds)),
                |_, _, _, _| {},
            )
            .absolute()
            .inset(px(if list { 0. } else { 7. })),
        )
}

impl FileLogo {
    pub(super) fn view(&self, list: bool, dark: bool) -> Div {
        let side = if list { 25. } else { 46. };
        let (label, accent, paper, rule) = match self {
            Self::Word(ext) => return file_extension_icon(ext, 0x066fd1, list, dark),
            Self::Excel(ext) => return file_extension_icon(ext, 0x00852f, list, dark),
            Self::PowerPoint(ext) => return file_extension_icon(ext, 0xc34c00, list, dark),
            Self::Pdf => (Some("PDF"), 0xb13737, 0xffe2e2, 0xe3a1a1),
            Self::Image => (None, 0x6041a5, 0xece4fb, 0xb9a3e3),
            Self::Text => (Some("TXT"), 0x475569, 0xe2e8f0, 0xaebad0),
        };
        div()
            .relative()
            .size(px(side))
            .flex_none()
            .child(
                col()
                    .absolute()
                    .right_0()
                    .top(px(side * 0.04))
                    .w(px(side * 0.70))
                    .h(px(side * 0.90))
                    .rounded(px(side * 0.10))
                    .border_1()
                    .border_color(rgb(rule))
                    .bg(rgb(paper))
                    .items_end()
                    .pt(px(side * 0.17))
                    .pr(px(side * 0.10))
                    .gap(px(side * 0.09))
                    .children((0..2).map(|_| {
                        div()
                            .w(px(side * 0.39))
                            .h(px(side * 0.045))
                            .rounded_full()
                            .bg(rgb(rule))
                    })),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .bottom(px(side * 0.10))
                    .size(px(side * 0.68))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(side * 0.10))
                    .bg(rgb(accent))
                    .text_color(rgb(0xffffff))
                    .child(match label {
                        Some(label) => div()
                            .font_weight(FontWeight::BOLD)
                            .text_size(px(side * 0.27))
                            .line_height(px(side * 0.55))
                            .child(label)
                            .into_any_element(),
                        None => icon("image", side * 0.40)
                            .text_color(rgb(0xffffff))
                            .into_any_element(),
                    }),
            )
    }
}

// Tabler UI file-icon proportions. GPUI tints SVGs as masks, so draw the paper
// and its outline separately and keep the extension as native text.
pub(super) fn file_extension_icon(extension: &str, accent: u32, list: bool, dark: bool) -> Div {
    let side = if list { 30. } else { 49. };
    let long = extension.chars().count() > 4;
    let font_size = side * if long { 0.21 } else { 0.25 };
    let layer = |data: &'static [u8], color| {
        svg()
            .data(data)
            .absolute()
            .inset_0()
            .size_full()
            .text_color(color)
    };
    div()
        .relative()
        .flex_none()
        .size(px(side))
        .child(layer(
            include_bytes!("../../assets/tabler/file-paper.svg"),
            rgb(if dark { 0x171717 } else { 0xffffff }),
        ))
        .child(layer(
            include_bytes!("../../assets/tabler/file-outline.svg"),
            rgb(if dark { 0x525252 } else { 0xd4d4d4 }),
        ))
        .child(
            row()
                .absolute()
                .left(px(if long { -0.13 * side } else { 0. }))
                .bottom(px(side * 0.15))
                .max_w(px(if long { 1.26 * side } else { side }))
                .px(px(side * 0.10))
                .h(px(side * 0.35))
                .rounded(px(side * 0.10))
                .bg(rgb(accent))
                .text_color(rgb(0xffffff))
                .font_weight(FontWeight::BOLD)
                .text_size(px(font_size))
                .line_height(px(side * 0.35))
                .child(div().min_w_0().truncate().child(extension.to_owned())),
        )
}
