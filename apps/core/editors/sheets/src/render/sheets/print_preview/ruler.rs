//! Paper rulers in inches, independent of the worksheet's content scaling.

use gpui::{Div, div, prelude::*, px};
use ui::Colors;

use super::{PIXELS_PER_INCH, Preview, pixels};

const RAIL: f64 = 22.;

pub(super) fn frame(preview: &Preview, page: Div, zoom: f64, colors: Colors) -> Div {
    let inch = PIXELS_PER_INCH * zoom;
    let width = preview.paper.0 * inch;
    let height = preview.paper.1 * inch;
    let margin = preview.setup.margins;
    let horizontal = ruler(
        preview.paper.0,
        (margin.left, margin.right),
        inch,
        false,
        colors,
    )
    .absolute()
    .left(pixels(RAIL))
    .top(px(0.));
    let vertical = ruler(
        preview.paper.1,
        (margin.top, margin.bottom),
        inch,
        true,
        colors,
    )
    .absolute()
    .left(px(0.))
    .top(pixels(RAIL));
    div()
        .mx_auto()
        .relative()
        .flex_none()
        .debug_selector(|| "sheets-print-rulers".into())
        .w(pixels(width + RAIL))
        .h(pixels(height + RAIL))
        .child(
            div()
                .absolute()
                .left(pixels(RAIL))
                .top(pixels(RAIL))
                .child(page),
        )
        .child(
            div()
                .absolute()
                .top(px(0.))
                .left(px(0.))
                .w(pixels(RAIL))
                .h(pixels(RAIL))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(9.))
                .text_color(colors.muted)
                .child("in"),
        )
        .child(horizontal)
        .child(vertical)
}

fn ruler(length: f64, margins: (f64, f64), inch: f64, vertical: bool, colors: Colors) -> Div {
    let extent = length * inch;
    let mut rail = div()
        .relative()
        .overflow_hidden()
        .bg(colors.soft)
        .text_color(colors.muted)
        .text_size(px(8.))
        .when(vertical, |rail| rail.w(pixels(RAIL)).h(pixels(extent)))
        .when(!vertical, |rail| rail.w(pixels(extent)).h(pixels(RAIL)));
    for step in 0..=((length * 4.).floor() as u32) {
        let coordinate = f64::from(step) * inch / 4.;
        let full = step.is_multiple_of(4);
        let tick = if full {
            7.
        } else if step.is_multiple_of(2) {
            5.
        } else {
            3.
        };
        rail = rail.child(
            div()
                .absolute()
                .bg(colors.muted)
                .when(vertical, |mark| {
                    mark.right(px(0.))
                        .top(pixels(coordinate))
                        .w(pixels(tick))
                        .h(px(1.))
                })
                .when(!vertical, |mark| {
                    mark.bottom(px(0.))
                        .left(pixels(coordinate))
                        .h(pixels(tick))
                        .w(px(1.))
                }),
        );
        if full {
            rail = rail.child(
                div()
                    .absolute()
                    .when(vertical, |label| label.left(px(3.)).top(pixels(coordinate)))
                    .when(!vertical, |label| {
                        label.top(px(1.)).left(pixels(coordinate + 2.))
                    })
                    .child((step / 4).to_string()),
            );
        }
    }
    for mark in [margins.0 * inch, (length - margins.1) * inch] {
        rail = rail.child(
            div()
                .absolute()
                .bg(colors.accent)
                .when(vertical, |tick| {
                    tick.right(px(0.))
                        .top(pixels(mark))
                        .h(px(1.))
                        .w(pixels(RAIL))
                })
                .when(!vertical, |tick| {
                    tick.bottom(px(0.))
                        .left(pixels(mark))
                        .w(px(1.))
                        .h(pixels(RAIL))
                }),
        );
    }
    rail
}
