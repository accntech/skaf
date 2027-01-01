//! Shared controls and layout dimensions for desktop document editors.
use gpui::{prelude::*, *};
use std::ops::Range;
use ui::{Button, Colors, Control, InputState, action_button, col, control, icon, palette, row, spacer};

pub mod flyout;
pub mod font_family;
pub mod font_size;
pub mod custom_color;

/// Bind a shared button to a command owned by the editor in this window.
pub trait WindowCommand<Editor: 'static>: Clone + 'static {
    fn invoke(self, editor: &mut Editor, w: &mut Window, cx: &mut Context<Editor>);
}

pub fn button<Editor: 'static>(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    cmd: impl WindowCommand<Editor>,
    cx: &Context<Editor>,
) -> Button {
    action_button(
        id,
        label,
        cx.listener(move |this, _, w, cx| {
            cx.stop_propagation();
            cmd.clone().invoke(this, w, cx)
        }),
    )
}

pub fn btn<Editor: 'static>(
    id: &'static str,
    symbol: &'static str,
    tip: &'static str,
    cmd: impl WindowCommand<Editor>,
    cx: &Context<Editor>,
) -> Button {
    button(id, tip, cmd, cx).tool_icon(symbol, tip)
}

pub fn labeled<Editor: 'static>(
    id: &'static str,
    symbol: &str,
    label: &'static str,
    cmd: impl WindowCommand<Editor>,
    cx: &Context<Editor>,
) -> Button {
    button(id, label, cmd, cx).labeled(symbol, label)
}

pub fn bind<Editor: 'static>(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    cmd: impl WindowCommand<Editor>,
    cx: &Context<Editor>,
) -> Control {
    control(id, label, palette(cx)).on_click(cx.listener(move |this, _, w, cx| {
        cx.stop_propagation();
        cmd.clone().invoke(this, w, cx)
    }))
}

pub const DOCUMENT_STRIP_HEIGHT: f32 = 32.;
pub const INSPECTOR_HEADER_HEIGHT: f32 = 53.;
pub const PAGE_TOOLBAR_HEIGHT: f32 = 30.;

pub fn page_number_field(
    id: &'static str,
    input: &Entity<InputState>,
    count: usize,
    floating: bool,
    configure: impl FnOnce(ui::NumberControl) -> ui::NumberControl,
) -> Stateful<Div> {
    let digits = count.to_string().len().max(2);
    let field = ui::NumberControl::new(input, format!("Page number, 1 to {count}"), "")
        .height(px(if floating { 26. } else { 21. }))
        .configure(|input| input.text_center().font_weight(FontWeight::MEDIUM).px(px(4.)))
        .digits_only()
        .hide_step_buttons();
    configure(field)
        .build()
        .id(id)
        .debug_selector(move || id.into())
        .w(px(14. + 8. * digits as f32 + 2. * ui::FIELD_GUTTER))
        .mx(px(-2.))
        .on_action(|_: &gpui_component::input::Enter, _, cx| cx.stop_propagation())
        .tooltip(|_, cx| ui::tooltip("Go to page", cx))
}

#[derive(Clone)]
pub struct FindExcerpt {
    pub text: String,
    matched: Option<Range<usize>>,
}

impl FindExcerpt {
    pub fn new(source: &str, matched: Range<usize>) -> Self {
        let mut text = String::new();
        let mut highlight: Option<Range<usize>> = None;
        let mut space = None::<bool>;
        let content = source.trim_start();
        let skipped = source.len() - content.len();
        let mut push = |ch: char, matched| {
            let start = text.len();
            text.push(ch);
            if matched {
                highlight.get_or_insert(start..start).end = text.len();
            }
        };
        for (index, ch) in content.char_indices() {
            let matched = matched.contains(&(skipped + index));
            if ch.is_whitespace() {
                space = Some(space.unwrap_or(false) || matched);
            } else {
                if let Some(marked) = space.take() {
                    push(' ', marked);
                }
                push(ch, matched);
            }
        }
        Self { text, matched: highlight }
    }

    pub fn styled(&self, c: Colors) -> StyledText {
        let mark = HighlightStyle {
            color: Some(rgb(if c.dark { 0xfff1c7 } else { 0x3c2805 }).into()),
            background_color: Some(rgb(if c.dark { 0x6f4c16 } else { 0xfde68a }).into()),
            font_weight: Some(FontWeight::SEMIBOLD),
            ..Default::default()
        };
        StyledText::new(self.text.clone()).with_highlights(self.matched.clone().map(|range| (range, mark)))
    }
}

pub fn find_sidebar_controls(input: &Entity<InputState>, status: String, searching: bool, previous: Button, next: Button, c: Colors) -> Div {
    use gpui_component::{Sizable as _, live_region::LiveRegion, spinner::Spinner};

    col()
        .flex_none()
        .mx(px(9.))
        .gap(px(3.))
        .mb(px(4.))
        .child(
            ::ui::field(input, false, |input| {
                let indicator_id = if searching { "find-spinner" } else { "find-icon" };
                let indicator = div()
                    .debug_selector(move || indicator_id.into())
                    .flex()
                    .flex_none()
                    .size(px(16.))
                    .items_center()
                    .justify_center()
                    .when(searching, |indicator| indicator.child(Spinner::new().with_size(px(16.)).color(c.muted.into()).ease(gpui::linear)))
                    .when(!searching, |indicator| indicator.child(icon("search", 16.).text_color(c.muted)));
                ::ui::input_height(input.aria_label("Find in document").text_size(::ui::SEARCH_TEXT_SIZE).cleanable(true).prefix(indicator), px(32.))
            })
            .debug_selector(|| "find-field".into()),
        )
        .child(
            row()
                .pl(px(6.))
                .text_size(px(12.))
                .pb(px(4.))
                .text_color(c.muted)
                .child(LiveRegion::new("find-status", status))
                .child(spacer())
                .child(previous)
                .child(next),
        )
}

pub fn vertical_scroll_fades(scroll: &ScrollHandle, bg: Rgba) -> gpui::Canvas<()> {
    use gpui::{linear_color_stop, linear_gradient};

    let scroll = scroll.clone();
    gpui::canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            // Read the current scroll range after the viewport has been laid out.
            let above = -scroll.offset().y;
            let below = scroll.max_offset().y - above;
            let height = px(16.).min(bounds.size.height / 4.);
            for (distance, y, angle) in [(above, bounds.top(), 180.), (below, bounds.bottom() - height, 0.)] {
                if distance <= px(0.) || height <= px(0.) {
                    continue;
                }
                let edge = bg.opacity((distance / height).min(1.));
                let gradient = linear_gradient(angle, linear_color_stop(edge, 0.), linear_color_stop(bg.opacity(0.), 1.));
                let strip = Bounds::new(point(bounds.left(), y), size(bounds.size.width, height));
                window.paint_quad(fill(strip, gradient));
            }
        },
    )
    .absolute()
    .inset_0()
}

pub const PAGES_WIDTH: f32 = 184.;

pub fn inspector_width(width: f32) -> f32 {
    if compact_workspace(width) {
        (width - 32.).min(288.)
    } else if width < 1000. {
        224.
    } else {
        248.
    }
}

pub fn compact_workspace(width: f32) -> bool {
    // Allow the widest minimum inspector (Styles), navigation and a readable canvas.
    width < 160. + 304. + 260.
}

pub const SECTION_GAP: f32 = 16.;

pub fn section_list() -> Div {
    col().flex_none().gap(px(SECTION_GAP))
}

pub fn property_section(header: Button, title: &'static str, expanded: bool, body: Div) -> Div {
    let id = header.element_id().clone();
    col().flex_none().child(row().child(header.disclosure(expanded, title))).child(ui::collapsible(id, expanded, div().pt(px(4.)).child(body)))
}

#[cfg(test)]
mod find_excerpt_tests {
    use super::FindExcerpt;

    #[test]
    fn find_excerpt_marks_only_the_matched_bytes_after_compacting_whitespace() {
        let excerpt = FindExcerpt::new("  Café\n  naïve   café", 10..16);
        assert_eq!(excerpt.text, "Café naïve café");
        assert_eq!(&excerpt.text[excerpt.matched.unwrap()], "naïve");
    }
}
