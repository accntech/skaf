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
    weighted_segmented(
        id,
        label,
        selected,
        triggers.map(|button| (button, 1.)),
        c,
        window,
        cx,
    )
}

/// Allocate space by relative weight when the tab labels have different widths,
/// switching the active indicator immediately without sliding.
pub fn weighted_segmented_static<const N: usize>(
    id: (&'static str, usize),
    label: &'static str,
    selected: usize,
    triggers: [(Button, f32); N],
    c: Colors,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    segmented_inner(id, label, selected, triggers, false, c, window, cx)
}

/// Allocate space by relative weight when the tab labels have different widths.
pub fn weighted_segmented<const N: usize>(
    id: (&'static str, usize),
    label: &'static str,
    selected: usize,
    triggers: [(Button, f32); N],
    c: Colors,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    segmented_inner(id, label, selected, triggers, true, c, window, cx)
}

#[allow(clippy::too_many_arguments)]
fn segmented_inner<const N: usize>(
    id: (&'static str, usize),
    label: &'static str,
    selected: usize,
    triggers: [(Button, f32); N],
    animate: bool,
    c: Colors,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    assert!(selected < N, "the selected tab must be in the tab list");
    let progress = if animate {
        window.with_element_namespace(id, |window| {
            motion::tween("tab-indicator", selected as f32, 195, window, cx)
        })
    } else {
        selected as f32
    };
    let inset = px(3.);
    let gap = px(2.);
    let total: f32 = triggers.iter().map(|(_, weight)| weight).sum();
    let mut offset = 0.;
    let segments = triggers.each_ref().map(|(_, weight)| {
        let start = offset;
        offset += weight / total;
        (start, weight / total)
    });
    let indicator = canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let available = bounds.size.width - gap * (N as f32 - 1.);
            let lane = |index: usize| {
                let (start, width) = segments[index];
                (available * start + gap * index as f32, available * width)
            };
            let (left, width) = lane(progress.floor() as usize);
            let (next_left, next_width) = lane(progress.ceil() as usize);
            let progress = progress.fract();
            surface::paint_frame(
                window,
                Bounds {
                    origin: bounds.origin + point(left + (next_left - left) * progress, px(0.)),
                    size: size(width + (next_width - width) * progress, bounds.size.height),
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
        .children(
            triggers
                .into_iter()
                .enumerate()
                .map(|(index, (trigger, weight))| {
                    trigger
                        .tab_segment(index == selected)
                        .flex_1()
                        .flex_grow(weight)
                        .border_0()
                        .min_w_0()
                        .h(px(32.))
                        .text_size(px(13.))
                        .font_weight(FontWeight::MEDIUM)
                }),
        )
}

pub fn reveal(id: impl Into<ElementId>, content: Div) -> AnimationElement<Div> {
    content.with_animation(id, motion::enter(150), |body, t| {
        body.opacity(0.78 + 0.22 * t)
    })
}
