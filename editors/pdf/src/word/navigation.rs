//! Page and heading navigation in the shared desktop workspace.
use super::*;
use crate::canvas::{THUMB, Thumbnail};
use gpui_base::Positioner;
use skaf_docs::{doc::StoryRef, layout::DocLayout};
use ui::{bind, btn, rule, surface::SurfaceExt as _};

pub(super) const RAIL_CHROME: f32 = 61. + 47.;

pub(super) struct Heading {
    pos: Pos,
    level: u8,
    title: String,
    page: usize,
}

fn outline(tab: &mut WordTab, layout: &DocLayout, c: Colors, cx: &Context<Editor>) -> Div {
    let rev = tab.session.rev();
    if tab.headings.as_ref().is_none_or(|(r, _)| *r != rev) {
        let doc = &tab.session.doc;
        let headings = doc
            .para_paths(StoryRef::Body)
            .into_iter()
            .filter_map(|path| {
                let pos = Pos::new(StoryRef::Body, path, 0);
                let p = doc.para_at(&pos)?;
                let level = doc.styles.resolve_para(&p.props).outline_level?;
                let title = p.plain_text().trim().to_owned();
                let page = layout.caret_on(&pos, 0)?.page;
                (!title.is_empty()).then_some(Heading {
                    pos,
                    level,
                    title,
                    page,
                })
            })
            .collect();
        tab.headings = Some((rev, headings));
    }
    let headings = &tab.headings.as_ref().unwrap().1;
    col()
        .px(px(10.))
        .when(headings.is_empty(), |s| {
            s.child(
                div()
                    .p(px(6.))
                    .text_color(c.muted)
                    .child("Apply a heading style to add it to the outline."),
            )
        })
        .children(headings.iter().enumerate().map(|(i, h)| {
            ui::active(
                bind(
                    ("word-heading", i),
                    h.title.clone(),
                    Command::Word(Action::Heading(h.pos.clone())),
                    cx,
                ),
                h.pos.path == tab.session.sel.focus.path,
                c,
            )
            .debug_selector(move || format!("word-heading-{i}"))
            .w_full()
            .gap(px(6.))
            .h(px(35.))
            .flex_none()
            .pl(px(8. + f32::from(h.level.min(4)) * 10.))
            .pr(px(6.))
            .child(div().min_w_0().flex_1().truncate().child(h.title.clone()))
            .child(div().text_size(px(11.)).child((h.page + 1).to_string()))
        }))
}

pub(super) fn rail(
    id: WordId,
    tab: &mut WordTab,
    layout: &DocLayout,
    rows: Range<usize>,
    c: Colors,
    w: &mut Window,
    cx: &mut Context<Editor>,
) -> Div {
    let count = layout.pages.len();
    let rev = tab.session.rev();
    let words = match tab.word_count {
        Some((revision, count)) if revision == rev => count,
        _ => {
            let count = tab.session.word_count();
            tab.word_count = Some((rev, count));
            count
        }
    };
    let segment = |id: &'static str, label: &'static str, outline: bool| {
        let selected = tab.outline == outline;
        bind(id, label, Command::Word(Action::Outline(outline)), cx)
            .without_pressed_fill()
            .aria_selected(selected)
            .debug_selector(move || id.into())
            .h(px(29.))
            .justify_center()
            .flex_1()
            .text_size(px(12.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(if selected { c.fg } else { c.muted })
            .child(label)
            .when(selected, |s| s.surface(c.bg, None).shadow_sm())
    };
    let top = row()
        .mx(px(12.))
        .my(px(13.))
        .p(px(3.))
        .h(px(35.))
        .squircle(px(10.), c.hover)
        .flex_none()
        .child(segment("word-nav-pages", "Pages", false))
        .child(segment("word-nav-outline", "Outline", true));
    let list = if tab.outline {
        outline(tab, layout, c, cx)
    } else {
        col()
            .flex_none()
            .h(px(count as f32 * THUMB + 12.))
            .pt(px(6. + rows.start as f32 * THUMB))
            .children(rows.map(|i| {
                let target = &layout.pages[i];
                let preview = tab.thumbnails.get(&i).map(|cache| cache.image.clone());
                let button = Thumbnail {
                    page: i,
                    aspect: target.w / target.h,
                    selected: i == tab.view.page,
                    grid: false,
                    settle: None,
                    moving: false,
                }
                .button("word-page", c, preview, w, cx);
                ui::reveal_focused(
                    button.element,
                    ("word-page", i),
                    &tab.nav_scroll,
                    button.focus,
                )
                .on_click(cx.listener(move |editor, _, w, cx| {
                    cx.stop_propagation();
                    editor.dispatch(Command::Word(Action::Page(i)), w, cx);
                }))
            }))
    };
    let pages = if count == 1 { "page" } else { "pages" };
    let unit = if words == 1 { "word" } else { "words" };
    col()
        .h_full()
        .flex_none()
        .bg(c.soft)
        .border_r_1()
        .border_color(c.line)
        .child(top)
        .child(skaf_ui::smooth_scroll_with(
            col()
                .id(("word-navigator", id.0))
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&tab.nav_scroll)
                .child(list),
            &tab.nav_scroll,
        ))
        .child(
            col()
                .flex_none()
                .h(px(47.))
                .justify_center()
                .items_center()
                .border_t_1()
                .border_color(c.line)
                .text_size(px(12.))
                .text_color(c.muted)
                .child(format!("{count} {pages}  ·  {words} {unit}"))
                .when(tab.live.is_some(), |s| {
                    s.child(if tab.session.dirty { "Syncing" } else { "Live" })
                }),
        )
}

pub(super) fn page_bar(
    editor: &Editor,
    tab: &WordTab,
    count: usize,
    viewport: Bounds<Pixels>,
    opacity: f32,
    cx: &mut Context<Editor>,
) -> Positioner {
    let c = editor.colors();
    let page = tab.view.page;
    let digits = count.to_string().len().max(2);
    let width = f32::from(viewport.size.width) - 16. * (digits - 2) as f32;
    let compact = width < 536.;
    let target = px(if compact { ui::TOUCH_TARGET } else { 32. });
    let (positioner, bar) = editor.page_toolbar_frame(viewport, compact, false, opacity, cx);
    let jump = ui::field(&tab.page_input, false, |input| {
        ui::input_height(ui::numeric_input(input), px(26.))
            .aria_label(format!("Page number, 1 to {count}"))
            .text_center()
            .text_size(px(13.))
            .font_weight(FontWeight::MEDIUM)
            .line_height(px(19.))
            .py_0()
            .px(px(4.))
    })
    .id("word-jump")
    .debug_selector(|| "word-jump".into())
    .w(px(14. + 8. * digits as f32 + 2. * ui::FIELD_GUTTER))
    .mx(px(-2.))
    .capture_any_mouse_down(cx.listener(|s, ev: &MouseDownEvent, w, cx| {
        if ev.button == MouseButton::Left
            && let Some(t) = s.word()
            && !t.page_input.focus_handle(cx).is_focused(w)
        {
            t.page_input.update(cx, |input, cx| {
                input.focus(w, cx);
                input.select_all(w, cx);
            });
            w.prevent_default();
            cx.stop_propagation();
        }
    }))
    .on_action(|_: &gpui_component::input::Enter, _, cx| cx.stop_propagation())
    .tooltip(|_, cx| ui::tooltip("Go to page", cx));
    positioner.child(
        bar.child(
            btn(
                "word-previous",
                "chevron-left",
                "Previous page",
                Command::Next(-1),
                cx,
            )
            .enabled(page > 0),
        )
        .child(jump)
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_color(c.muted)
                .mx(px(4.))
                .child(format!("/ {count}")),
        )
        .child(
            btn(
                "word-next",
                "chevron-right",
                "Next page",
                Command::Next(1),
                cx,
            )
            .enabled(page + 1 < count),
        )
        .when(width >= 365., |s| {
            s.child(rule(c)).child(btn(
                "word-out",
                "minus",
                "Zoom out",
                Command::Zoom(1. / 1.2),
                cx,
            ))
        })
        .child(editor.zoom_button(compact, cx))
        .when(width >= 365., |s| {
            s.child(btn("word-in", "plus", "Zoom in", Command::Zoom(1.2), cx))
        })
        .when(width >= 420., |s| {
            s.child(rule(c)).child(
                btn("word-fit", "fit-page", "Fit page  ⌘0", Command::Fit, cx)
                    .selected(tab.view.zoom == Zoom::Fit),
            )
        })
        .when(width >= 456., |s| {
            s.child(
                btn(
                    "word-width",
                    "move-horizontal",
                    "Fit width",
                    Command::Width,
                    cx,
                )
                .selected(tab.view.zoom == Zoom::Width),
            )
        })
        .when(!compact, |s| {
            s.child(rule(c)).child(editor.page_view_button(cx))
        })
        .child(editor.page_toolbar_visibility_button(target, cx)),
    )
}
