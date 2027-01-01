//! Shared presentation for comment cards anchored to a document or sheet.
use gpui::{prelude::*, *};
use gpui_component::input::{Textarea, TextareaState};
use ui::{Button, Colors, action_button, col, row};

pub fn author(name: impl Into<SharedString>) -> Div {
    div().min_w_0().truncate().text_sm().font_weight(FontWeight::SEMIBOLD).child(name.into())
}

fn avatar(name: &str, size: Pixels, colors: Colors) -> Div {
    let initial = name.trim().chars().next().map_or_else(|| "?".to_owned(), |ch| ch.to_uppercase().collect());
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(size)
        .rounded_full()
        .bg(colors.comment_accent)
        .text_color(colors.comment_foreground())
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .child(initial)
}

pub fn heading(name: &str, author: Div, location: String, colors: Colors) -> Div {
    row().gap_2().child(avatar(name, px(25.), colors)).child(author.flex_1()).child(div().text_xs().text_color(colors.muted).child(location))
}

pub fn messages(id: impl Into<ElementId>, scroll: &ScrollHandle) -> Stateful<Div> {
    col().id(id).track_scroll(scroll).pl(px(33.)).gap_2().min_h_0().overflow_y_scroll()
}

pub fn reply(name: &str, author: Div, message: Div, colors: Colors) -> Div {
    row()
        .flex_none()
        .gap_2()
        .border_t_1()
        .border_color(colors.line)
        .pt_2()
        .items_start()
        .child(avatar(name, px(19.), colors))
        .child(col().min_w_0().flex_1().child(author).child(message))
}

pub fn message(body: impl Into<SharedString>, date: Option<String>, colors: Colors) -> Div {
    col()
        .gap_1()
        .flex_none()
        .child(div().text_sm().line_height(px(19.)).whitespace_normal().child(body.into()))
        .when_some(date, |message, date| message.child(div().text_xs().text_color(colors.muted).child(date)))
}

pub fn composer(input: &Entity<TextareaState>, editing: bool, expanded: bool, disabled: bool) -> Div {
    let line_height = px(20.);
    let height = if expanded { px(64.) } else { line_height + gpui_component::Size::default().input_py() * 2. + px(2.) };
    let label = if editing { "Edit comment" } else { "Reply" };
    div().flex_none().child(Textarea::new(input).aria_label(label).line_height(line_height).h(height).disabled(disabled))
}

pub fn actions() -> Div {
    row().gap_2().justify_end().flex_none()
}

pub fn cancel(id: impl Into<ElementId>, enabled: bool, listener: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Button {
    action_button(id, "Cancel", listener).labeled("", "Cancel").h(px(27.)).enabled(enabled)
}

pub fn submit(id: impl Into<ElementId>, editing: bool, enabled: bool, listener: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Button {
    let label = if editing { "Save" } else { "Reply" };
    action_button(id, label, listener).labeled("", label).h(px(27.)).comment_primary().enabled(enabled)
}
