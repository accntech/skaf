//! Bind the shared underline controls to PDF markup.
use super::*;
use desktop_shell::underline as controls;
use skaf_pdf_engine::UnderlineStyle as Style;

pub(super) fn sample(style: Style, length: f32, weight: f32) -> impl IntoElement {
    controls::sample(shared_style(style), length, weight)
}

pub(super) fn paint(style: Style, bounds: Bounds<Pixels>, weight: f32, ink: Rgba, w: &mut Window) {
    controls::paint(shared_style(style), bounds, weight, ink, w);
}

pub(super) enum Trigger {
    Tool {
        id: &'static str,
        action: fn() -> Command,
        selected: bool,
        show_label: bool,
    },
    Inspector,
}

pub(super) fn picker(
    trigger: Trigger,
    current: Style,
    cx: &Context<Editor>,
    choose: impl Fn(&mut Editor, Style, &mut Window, &mut Context<Editor>) + 'static,
) -> Div {
    let trigger = match trigger {
        Trigger::Inspector => controls::Trigger::Inspector,
        Trigger::Tool {
            id,
            action,
            selected,
            show_label,
        } => {
            let editor = cx.weak_entity();
            let title = if matches!(action(), Command::Mode(_)) {
                id
            } else {
                "Underline"
            };
            controls::Trigger::Tool {
                id,
                title,
                selected,
                show_label,
                glyph: controls::glyph,
                action: Box::new(move |w, cx| {
                    _ = editor.update(cx, |editor, cx| editor.dispatch(action(), w, cx));
                }),
            }
        }
    };
    controls::picker(
        trigger,
        shared_style(current),
        cx,
        move |editor, style, w, cx| {
            choose(editor, pdf_style(style), w, cx);
        },
    )
}

fn shared_style(style: Style) -> controls::Style {
    match style {
        Style::Single => controls::Style::Single,
        Style::Double => controls::Style::Double,
        Style::Thick => controls::Style::Thick,
        Style::Dotted => controls::Style::Dotted,
        Style::Dash => controls::Style::Dash,
        Style::DotDash => controls::Style::DotDash,
        Style::DotDotDash => controls::Style::DotDotDash,
        Style::Wave => controls::Style::Wave,
    }
}

fn pdf_style(style: controls::Style) -> Style {
    match style {
        controls::Style::Single => Style::Single,
        controls::Style::Double => Style::Double,
        controls::Style::Thick => Style::Thick,
        controls::Style::Dotted => Style::Dotted,
        controls::Style::Dash => Style::Dash,
        controls::Style::DotDash => Style::DotDash,
        controls::Style::DotDotDash => Style::DotDotDash,
        controls::Style::Wave => Style::Wave,
    }
}
