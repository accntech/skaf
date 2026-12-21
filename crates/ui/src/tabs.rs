//! Segmented tabs for sibling views.
use super::*;

pub fn segmented<const N: usize>(
    id: (&'static str, usize),
    label: &'static str,
    selected: usize,
    triggers: [Button; N],
    c: Colors,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    assert!(selected < N, "the selected tab must be in the tab list");
    let progress = window.with_element_namespace(id, |window| {
        motion::tween("tab-indicator", selected as f32, 195, window, cx)
    });
    let inset = px(3.);
    let gap = px(2.);
    let indicator = canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let lanes = N as f32;
            let width = (bounds.size.width - gap * (lanes - 1.)) / lanes;
            let origin = bounds.origin + point((width + gap) * progress, px(0.));
            surface::paint_frame(
                window,
                Bounds {
                    origin,
                    size: size(width, bounds.size.height),
                },
                if c.dark { c.soft } else { c.bg },
                c.line,
            );
        },
    )
    .absolute()
    .inset(inset);

    row()
        .id(id)
        .debug_selector(move || id.0.into())
        .role(Role::TabList)
        .aria_label(label)
        .flex_none()
        .p(inset)
        .gap(gap)
        .squircle(surface::CONTROL + inset, c.hover)
        .child(indicator)
        .children(triggers.into_iter().enumerate().map(|(index, trigger)| {
            trigger
                .tab_segment(index == selected)
                .flex_1()
                .min_w_0()
                .h(px(32.))
                .text_size(px(13.))
                .font_weight(FontWeight::MEDIUM)
        }))
}

pub fn reveal(id: impl Into<ElementId>, content: Div) -> AnimationElement<Div> {
    content.with_animation(id, motion::enter(150), |body, t| {
        body.opacity(0.78 + 0.22 * t)
    })
}
