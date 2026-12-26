//! Page and heading navigation in the shared desktop workspace.
use super::*;
use crate::canvas::{THUMB, Thumbnail};
use crate::ui::{btn, button, rule};
use gpui_base::Positioner;
use gpui_component::scroll::{Scrollbar, ScrollbarMode};
use skaf_docs::{doc::StoryRef, layout::DocLayout};

const HEADER: f32 = 92.;
const FOOTER: f32 = 36.;
// Keep the virtualized page range in sync with the two fixed rows above the list.
pub(super) const PAGE_ROW: f32 = THUMB + 28.;
pub(super) const RAIL_CHROME: f32 = HEADER + FOOTER;

pub(super) struct Heading {
    pos: Pos,
    level: u8,
    title: String,
    page: usize,
    folded: bool,
}

fn headings<'a>(tab: &'a mut WordTab, layout: &DocLayout) -> &'a [Heading] {
    let rev = tab.session.rev();
    if tab.headings.as_ref().is_none_or(|(r, _)| *r != rev) {
        let doc = &tab.session.doc;
        let folded = tab
            .headings
            .iter()
            .flat_map(|(_, rows)| rows)
            .filter(|h| h.folded)
            .map(|h| (&h.pos, h.title.as_str()))
            .collect::<std::collections::HashSet<_>>();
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
                    folded: folded.contains(&(&pos, title.as_str())),
                    pos,
                    level,
                    title,
                    page,
                })
            })
            .collect();
        tab.headings = Some((rev, headings));
    }
    &tab.headings.as_ref().unwrap().1
}

fn outline(tab: &mut WordTab, layout: &DocLayout, c: Colors, cx: &Context<Editor>) -> (Div, Div) {
    let scroll = tab.nav_scroll.clone();
    let focus = tab.session.sel.drag.end.clone();
    let page = tab.view.page;
    let headings = headings(tab, layout);
    let count = headings.len();
    let summary = row().child(format!(
        "{count} {}",
        if count == 1 { "heading" } else { "headings" }
    ));
    let mut list = col().flex_none().px(px(8.)).py(px(6.));
    if headings.is_empty() {
        return (
            summary,
            list.child(
                col()
                    .p(px(6.))
                    .gap(px(6.))
                    .child(div().font_weight(FontWeight::MEDIUM).child("No headings"))
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(17.))
                            .text_color(c.muted)
                            .child("Apply a heading style to show a section here."),
                    ),
            ),
        );
    }

    // Highlight the enclosing section even when the caret is in a body paragraph.
    let active = if focus.story == StoryRef::Body {
        headings.partition_point(|h| h.pos.path <= focus.path)
    } else {
        headings.partition_point(|h| h.page <= page)
    }
    .checked_sub(1);
    let mut hidden_below = None;
    let mut visible = Vec::new();
    for (i, h) in headings.iter().enumerate() {
        if hidden_below.is_some_and(|level| h.level > level) {
            continue;
        }
        let branch = headings.get(i + 1).is_some_and(|next| next.level > h.level);
        hidden_below = (branch && h.folded).then_some(h.level);
        visible.push((i, h, branch));
    }
    let current = active.and_then(|index| {
        visible
            .iter()
            .rev()
            .find(|(i, _, _)| *i <= index)
            .map(|v| v.0)
    });
    for (i, h, branch) in visible {
        let selected = current == Some(i);
        let mut line = row()
            .flex_none()
            .h(px(34.))
            .pl(px(f32::from(h.level.min(4)) * 10.));
        if branch {
            let label = if h.folded {
                "Expand section"
            } else {
                "Collapse section"
            };
            let title = format!("{label} {}", h.title);
            line = line.child(
                ::ui::action_button(
                    ("word-fold", i),
                    title.clone(),
                    cx.listener(move |editor, _, _, cx| {
                        if let Some(tab) = editor.word_mut()
                            && let Some((revision, headings)) = &mut tab.headings
                            && *revision == tab.session.rev()
                            && let Some(h) = headings.get_mut(i)
                        {
                            h.folded = !h.folded;
                            cx.notify();
                        }
                    }),
                )
                .debug_selector(move || format!("word-fold-{i}"))
                .expanded(!h.folded)
                .tip(title)
                .size(px(24.))
                .reveal_on_focus(&scroll)
                .child(::ui::icon(
                    if h.folded {
                        "chevron-right"
                    } else {
                        "chevron-down"
                    },
                    13.,
                )),
            );
        } else {
            line = line.child(div().w(px(24.)).flex_none());
        }
        let target = button(
            ("word-heading", i),
            h.title.clone(),
            Command::Word(Action::Heading(h.pos.clone())),
            cx,
        )
        .debug_selector(move || format!("word-heading-{i}"))
        .tip(h.title.clone())
        .reveal_on_focus(&scroll)
        .selected(selected)
        .flex_1()
        .min_w_0()
        .gap(px(6.))
        .px(px(6.))
        .h(px(32.))
        .font_weight(if selected || h.level == 0 {
            FontWeight::MEDIUM
        } else {
            FontWeight::NORMAL
        })
        .text_size(px(13.))
        .justify_start()
        .child(div().min_w_0().flex_1().truncate().child(h.title.clone()))
        .child(
            div()
                .text_color(if selected { c.fg } else { c.muted })
                .text_size(px(12.))
                .child((h.page + 1).to_string()),
        );
        list = list.child(line.child(target));
    }
    (summary, list)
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
    let triggers = [
        ("word-nav-pages", "Pages", false),
        ("word-nav-outline", "Outline", true),
    ]
    .map(|(id, label, outline)| {
        button(id, label, Command::Word(Action::Outline(outline)), cx).child(label)
    });
    let top = ::ui::tabs::segmented(
        ("word-navigator-tabs", id.0),
        "Document navigation",
        usize::from(tab.outline),
        triggers,
        c,
        w,
        cx,
    )
    .mx(px(10.));
    let (summary, list) = if tab.outline {
        outline(tab, layout, c, cx)
    } else {
        let page = tab.view.page;
        let summary = row()
            .child(format!("Page {} of {count}", (page + 1).min(count)))
            .child(::ui::spacer())
            .child(
                btn(
                    "word-nav-prev",
                    "chevron-up",
                    "Previous page",
                    Command::Word(Action::Page(page.saturating_sub(1))),
                    cx,
                )
                .size(px(28.))
                .enabled(page > 0),
            )
            .child(
                btn(
                    "word-nav-next",
                    "chevron-down",
                    "Next page",
                    Command::Word(Action::Page(page + 1)),
                    cx,
                )
                .size(px(28.))
                .enabled(page + 1 < count),
            );
        let list = col()
            .flex_none()
            .h(px(count as f32 * PAGE_ROW + 12.))
            .pt(px(6. + rows.start as f32 * PAGE_ROW))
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
                let thumbnail = ::ui::reveal_focused(
                    button.element,
                    ("word-page", i),
                    &tab.nav_scroll,
                    button.focus,
                )
                .on_click(cx.listener(move |editor, _, w, cx| {
                    cx.stop_propagation();
                    editor.dispatch(Command::Word(Action::Page(i)), w, cx);
                }));
                let starts_section = i == 0 || layout.pages[i - 1].section != target.section;
                let can_split = tab.command_enabled("layout.break")
                    && layout
                        .page_body_start(i)
                        .is_some_and(|pos| pos.path.depth() == 0);
                let boundary = row()
                    .h(px(28.))
                    .flex_none()
                    .justify_center()
                    .items_center()
                    .text_size(px(12.))
                    .text_color(c.muted)
                    .when(starts_section, |row| {
                        row.child(format!("Section {}", target.section + 1))
                    })
                    .when(!starts_section && can_split, |row| {
                        row.child(
                            ui::button(
                                ("word-start-section", i),
                                "Start section here",
                                Command::Word(Action::StartSectionOnPage(i)),
                                cx,
                            )
                            .h(px(24.))
                            .px(px(7.))
                            .text_size(px(12.))
                            .child("Start section here")
                            .tip("Start a new section at the beginning of this page"),
                        )
                    });
                col()
                    .flex_none()
                    .h(px(PAGE_ROW))
                    .child(boundary)
                    .child(thumbnail)
            }));
        (summary, list)
    };
    let label = if tab.outline { "Outline" } else { "Pages" };
    let unit = if words == 1 { "word" } else { "words" };
    let viewport = col()
        .id(("word-navigator", id.0))
        .debug_selector(|| "word-navigation-list".into())
        .role(Role::TabPanel)
        .aria_label(label)
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .track_scroll(&tab.nav_scroll)
        .child(::ui::tabs::reveal((label, id.0), list));
    col()
        .h_full()
        .flex_none()
        .bg(if tab.outline { c.bg } else { c.soft })
        .border_r_1()
        .border_color(c.line)
        .child(
            col()
                .flex_none()
                .h(px(HEADER))
                .bg(c.bg)
                .pt(px(10.))
                .child(top)
                .child(
                    summary
                        .flex_1()
                        .min_h_0()
                        .pl(px(14.))
                        .pr(px(8.))
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD),
                ),
        )
        .child(
            col()
                .relative()
                .min_h_0()
                .flex_1()
                .child(::ui::smooth_scroll_with(viewport, &tab.nav_scroll))
                .child(
                    Scrollbar::vertical(&tab.nav_scroll)
                        .viewport_from_layout()
                        .mode(ScrollbarMode::Always),
                ),
        )
        .child(
            row()
                .flex_none()
                .h(px(FOOTER))
                .px(px(14.))
                .bg(c.bg)
                .text_size(px(12.))
                .text_color(c.muted)
                .child(format!("{words} {unit}"))
                .when(tab.live.is_some(), |s| {
                    s.child(::ui::spacer()).child(if tab.session.dirty {
                        "Syncing"
                    } else {
                        "Live"
                    })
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
    let width = f32::from(viewport.size.width) - 22. - 16. * (digits - 2) as f32;
    let compact = width < 536.;
    let target = px(if compact { ::ui::TOUCH_TARGET } else { 32. });
    let (positioner, bar) = editor.page_toolbar_frame(viewport, compact, false, opacity, cx);
    let step_from = tab
        .page_input
        .read(cx)
        .value()
        .trim()
        .parse::<usize>()
        .unwrap_or(page + 1);
    let jump = ::ui::NumberControl::new(&tab.page_input, format!("Page number, 1 to {count}"), "")
        .step_enabled(step_from < count, step_from > 1)
        .height(px(26.))
        .digits_only()
        .on_first_press(cx.listener(|editor, _: &MouseDownEvent, w, cx| {
            editor.dispatch(Command::GoToPage, w, cx);
        }))
        .on_step(cx.listener(move |editor, direction: &f64, w, cx| {
            let Some(tab) = editor.word() else { return };
            let current = tab
                .page_input
                .read(cx)
                .value()
                .trim()
                .parse::<usize>()
                .unwrap_or(tab.view.page + 1);
            let next = current
                .saturating_add_signed(*direction as isize)
                .clamp(1, count.max(1));
            editor.dispatch(Command::Word(Action::Page(next - 1)), w, cx);
            if let Some(tab) = editor.word() {
                tab.page_input.update(cx, |input, cx| {
                    input.set_value(next.to_string(), w, cx);
                    input.select_all(w, cx);
                });
            }
        }))
        .build()
        .id("word-jump")
        .debug_selector(|| "word-jump".into())
        .w(px(36. + 8. * digits as f32 + 2. * ::ui::FIELD_GUTTER))
        .mx(px(-2.))
        .on_action(|_: &gpui_component::input::Enter, _, cx| cx.stop_propagation())
        .tooltip(|_, cx| ::ui::tooltip("Go to page", cx));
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
