//! Page and heading navigation in the shared desktop workspace.
use super::*;
use crate::motion::PageJump;
use crate::ui::{button, rule};
use desktop_shell::thumbnail::{THUMB, Thumbnail};
use gpui_component::{
    menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem},
    scroll::{Scrollbar, ScrollbarMode},
};
use serde_json::json;
use skaf_docs::{
    doc::StoryRef,
    layout::{DocLayout, ViewMode, outline as layout_outline},
};

const PAGES_HEADER: f32 = 56.;
const OUTLINE_HEADER: f32 = 92.;
const PAGE_ROW: f32 = THUMB + 28.;

impl WordTab {
    pub(super) fn thumbnail_rows(
        &mut self,
        count: usize,
        height: f32,
        w: &Window,
        cx: &App,
    ) -> Range<usize> {
        let height = (height - PAGES_HEADER).max(1.);
        let limit = (count as f32 * PAGE_ROW + 12. - height).max(0.);
        let offset = self.nav_scroll.offset();
        let page = self.viewport.view.page;
        let previous = self.viewport.stack.thumbnail.replace(page);
        let changed = previous != Some(page);
        let mut scroll = match std::mem::take(&mut self.viewport.stack.thumbnail_motion) {
            stack::ThumbnailMotion::Jumping { jump, last_offset }
                if last_offset == offset && !cx.has_active_drag() =>
            {
                Some(jump)
            }
            _ => None,
        };
        if changed {
            let jump = if previous.is_some() && !cx.has_active_drag() {
                PageJump::animated(offset, cx)
            } else {
                PageJump::Instant
            };
            scroll = Some(jump);
        }

        let top = if let Some(jump) = scroll {
            let row = page as f32 * PAGE_ROW;
            let reveal = (-f32::from(offset.y))
                .min(row)
                .max(row + PAGE_ROW + 12. - height)
                .clamp(0., limit);
            let target = point(px(0.), px(-reveal));
            let mut next = jump.offset(target, w, cx);
            next.y = next.y.clamp(px(-limit), px(0.));
            self.nav_scroll.set_offset(next);
            if next != target {
                self.viewport.stack.thumbnail_motion = stack::ThumbnailMotion::Jumping {
                    jump,
                    last_offset: next,
                };
            }
            -f32::from(next.y)
        } else {
            (-f32::from(offset.y)).clamp(0., limit)
        };

        // Use the same offset for painting and for choosing which rows to mount.
        let start = ((top / PAGE_ROW) as usize).saturating_sub(1);
        let end = (((top + height) / PAGE_ROW) as usize + 2).min(count);
        start..end
    }
}

fn run_heading_command<Editor: crate::Host>(
    editor: &mut Editor,
    pos: Pos,
    command: &'static str,
    w: &mut Window,
    cx: &mut Context<Editor>,
) {
    if let Some(tab) = editor.word_mut() {
        tab.session.set_selection(skaf_docs::Selection::caret(pos));
    }
    editor.run_word(command, json!({}), w, cx);
}

fn select_heading_section<Editor: crate::Host>(
    editor: &mut Editor,
    pos: Pos,
    w: &mut Window,
    cx: &mut Context<Editor>,
) {
    let focus = editor.focus().clone();
    if let Some(tab) = editor.word_mut()
        && let Some(&block) = pos.path.0.first()
    {
        let start_idx = block as usize;
        let depths = layout_outline::levels(&tab.session.doc);
        let end_idx = layout_outline::subtree_end(&depths, start_idx)
            .saturating_sub(1)
            .max(start_idx);
        let end_pos = tab
            .session
            .doc
            .body
            .get(end_idx)
            .and_then(|b| b.as_para())
            .map(|p| Pos::body(end_idx, p.text.len()))
            .unwrap_or_else(|| tab.session.doc.clamp(&Pos::body(end_idx + 1, 0)));
        let start_pos = tab.session.doc.clamp(&Pos::body(start_idx, 0));
        tab.session
            .set_selection(skaf_docs::Selection::new(start_pos, end_pos));
        tab.viewport.reveal = Some(stack::Reveal::Caret);
        w.focus(&focus, cx);
        w.notify_text_selection_changed(&focus);
        cx.notify();
    }
}

pub(super) enum HeadingDetection {
    Undetected,
    Empty {
        revision: u64,
    },
    Review {
        revision: u64,
        items: Vec<(skaf_docs::outline::SuggestedHeading, bool)>,
    },
}

impl HeadingDetection {
    fn detected(revision: u64, suggestions: Vec<skaf_docs::outline::SuggestedHeading>) -> Self {
        if suggestions.is_empty() {
            Self::Empty { revision }
        } else {
            Self::Review {
                revision,
                items: suggestions
                    .into_iter()
                    .map(|heading| (heading, true))
                    .collect(),
            }
        }
    }

    fn review(&self, requested: u64) -> Option<&[(skaf_docs::outline::SuggestedHeading, bool)]> {
        match self {
            Self::Review { revision, items } if *revision == requested => Some(items),
            _ => None,
        }
    }

    fn toggle(&mut self, requested: u64, index: usize) -> bool {
        if let Self::Review { revision, items } = self
            && *revision == requested
            && let Some((_, enabled)) = items.get_mut(index)
        {
            *enabled = !*enabled;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod heading_detection_tests {
    use super::HeadingDetection;
    use skaf_docs::outline::SuggestedHeading;

    #[test]
    fn heading_review_rejects_edits_from_an_old_revision() {
        let mut state = HeadingDetection::detected(1, Vec::new());
        assert!(matches!(state, HeadingDetection::Empty { revision: 1 }));
        assert!(state.review(1).is_none());

        state = HeadingDetection::detected(
            2,
            vec![SuggestedHeading {
                block: 3,
                level: 1,
                title: "Heading".to_owned(),
            }],
        );
        assert!(!state.toggle(1, 0));
        assert!(state.review(3).is_none());
        assert!(state.review(2).unwrap()[0].1);
        assert!(state.toggle(2, 0));
        assert!(!state.review(2).unwrap()[0].1);
    }
}

fn suggested_outline_ui<Editor: crate::Host>(
    tab: &WordTab,
    rev: u64,
    c: Colors,
    cx: &Context<Editor>,
) -> Option<(Div, Div)> {
    let items = tab.heading_detection.review(rev)?;
    let checked_count = items.iter().filter(|(_, on)| *on).count();
    let summary = row()
        .w_full()
        .items_center()
        .justify_between()
        .child(format!("{checked_count} suggested"))
        .child(
            ::ui::action_button(
                "word-suggest-close",
                "Cancel heading detection",
                cx.listener(|editor, _, _, cx| {
                    if let Some(tab) = editor.word_mut() {
                        tab.heading_detection = HeadingDetection::Undetected;
                        cx.notify();
                    }
                }),
            )
            .size(px(24.))
            .tip("Cancel")
            .child(::ui::icon("x", 13.)),
        );

    let mut list = col().flex_none().px(px(8.)).py(px(6.)).gap(px(4.));
    list = list.child(
        col()
            .p(px(8.))
            .gap(px(6.))
            .rounded(px(7.))
            .bg(c.soft)
            .border_1()
            .border_color(c.line)
            .child(
                div()
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .text_color(c.muted)
                    .child("Detected from font size and weight. Uncheck any line to skip."),
            )
            .child(
                row()
                    .gap(px(6.))
                    .child(
                        ::ui::action_button(
                            "word-suggest-apply",
                            "Apply heading styles",
                            cx.listener(|editor, _, w, cx| {
                                let payload = editor.word().and_then(|tab| {
                                    let items = tab.heading_detection.review(tab.session.rev())?;
                                    let selected: Vec<_> = items
                                        .iter()
                                        .filter(|(_, on)| *on)
                                        .map(|(h, _)| json!({"block": h.block, "level": h.level}))
                                        .collect();
                                    (!selected.is_empty()).then_some(selected)
                                });
                                if let Some(headings) = payload {
                                    if let Some(tab) = editor.word_mut() {
                                        tab.heading_detection = HeadingDetection::Undetected;
                                    }
                                    editor.run_word(
                                        "outline.applySuggested",
                                        json!({"headings": headings}),
                                        w,
                                        cx,
                                    );
                                }
                            }),
                        )
                        .primary()
                        .flex_1()
                        .h(px(28.))
                        .text_size(px(12.))
                        .enabled(checked_count > 0)
                        .child("Apply styles"),
                    )
                    .child(
                        ::ui::action_button(
                            "word-suggest-cancel",
                            "Cancel",
                            cx.listener(|editor, _, _, cx| {
                                if let Some(tab) = editor.word_mut() {
                                    tab.heading_detection = HeadingDetection::Undetected;
                                    cx.notify();
                                }
                            }),
                        )
                        .outline()
                        .h(px(28.))
                        .px(px(8.))
                        .text_size(px(12.))
                        .child("Cancel"),
                    ),
            ),
    );

    let scroll = tab.nav_scroll.clone();
    for (i, (item, checked)) in items.iter().enumerate() {
        let indent = f32::from(item.level.saturating_sub(1).min(3)) * 10.;
        let checked = *checked;
        let tag = format!("H{}", item.level);
        list = list.child(
            ::ui::action_button(
                ("word-suggest-item", i),
                item.title.clone(),
                cx.listener(move |editor, _, _, cx| {
                    if let Some(tab) = editor.word_mut()
                        && tab.heading_detection.toggle(tab.session.rev(), i)
                    {
                        cx.notify();
                    }
                }),
            )
            .reveal_on_focus(&scroll)
            .w_full()
            .h(px(30.))
            .pl(px(4. + indent))
            .pr(px(6.))
            .gap(px(6.))
            .justify_start()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_none()
                    .size(px(14.))
                    .rounded(px(3.))
                    .border_1()
                    .border_color(if checked { c.accent } else { c.line })
                    .bg(if checked { c.accent } else { c.bg })
                    .when(checked, |d| {
                        d.text_color(c.bg).child(::ui::icon("check", 10.))
                    }),
            )
            .child(
                div()
                    .flex_none()
                    .px(px(4.))
                    .py(px(1.))
                    .rounded(px(4.))
                    .bg(c.soft)
                    .text_size(px(10.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c.muted)
                    .child(tag),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_size(px(12.5))
                    .child(item.title.clone()),
            ),
        );
    }

    Some((summary, list))
}

fn outline<Editor: crate::Host>(
    tab: &mut WordTab,
    layout: &Arc<DocLayout>,
    c: Colors,
    cx: &Context<Editor>,
) -> (Option<Div>, Div) {
    let rev = tab.session.rev();
    if let Some((summary, list)) = suggested_outline_ui(tab, rev, c, cx) {
        return (Some(summary), list);
    }
    let scroll = tab.nav_scroll.clone();
    let focus = tab.session.sel.drag.end.clone();
    let page = tab.viewport.view.page;
    let read_only = tab.storage.read_only();
    let outline_view = tab.session.view.mode == ViewMode::Outline;
    let no_visual_found = matches!(tab.heading_detection, HeadingDetection::Empty { revision } if revision == rev);
    let headings = tab.headings.headings(&tab.session, layout);
    let count = headings.len();
    let has_branches = headings
        .windows(2)
        .any(|pair| pair[1].level > pair[0].level);

    let mut list = col().flex_none().px(px(8.)).py(px(6.));
    if headings.is_empty() {
        let mut empty = col().px(px(6.)).py(px(10.)).gap(px(12.)).child(
            col()
                .gap(px(4.))
                .child(
                    div()
                        .text_size(px(13.))
                        .font_weight(FontWeight::MEDIUM)
                        .child("No headings yet"),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .line_height(px(17.))
                        .text_color(c.muted)
                        .child("Apply a heading style or detect sections from your document."),
                ),
        );
        if !read_only {
            let mut actions = col()
                .gap(px(4.))
                .child(
                    ::ui::action_button(
                        "word-outline-detect",
                        "Detect headings",
                        cx.listener(|editor, _, _, cx| {
                            if let Some(tab) = editor.word_mut() {
                                let rev = tab.session.rev();
                                let detected =
                                    skaf_docs::outline::suggest_headings(&tab.session.doc);
                                tab.heading_detection = HeadingDetection::detected(rev, detected);
                                cx.notify();
                            }
                        }),
                    )
                    .outline()
                    .w_full()
                    .h(px(32.))
                    .gap(px(6.))
                    .justify_center()
                    .text_size(px(12.5))
                    .child(::ui::icon("list-filter", 14.))
                    .child("Detect headings"),
                )
                .child(
                    ::ui::action_button(
                        "word-outline-make-h1",
                        "Add heading at cursor",
                        cx.listener(|editor, _, w, cx| {
                            editor.run_word("outline.level", json!({"level": 1}), w, cx);
                        }),
                    )
                    .w_full()
                    .h(px(28.))
                    .justify_center()
                    .text_size(px(12.))
                    .text_color(c.muted)
                    .child("Add heading at cursor"),
                );
            if no_visual_found {
                actions = actions.child(
                    div()
                        .pt(px(2.))
                        .text_size(px(11.5))
                        .line_height(px(16.))
                        .text_color(c.muted)
                        .child("No visual headings found."),
                );
            }
            empty = empty.child(actions);
        }
        return (None, list.child(empty));
    }

    let mut summary = row()
        .w_full()
        .items_center()
        .justify_between()
        .child(format!(
            "{count} {}",
            if count == 1 { "heading" } else { "headings" }
        ));
    let mut header_actions = row().items_center().gap(px(2.));
    if has_branches {
        header_actions = header_actions
            .child(
                ::ui::action_button(
                    "word-outline-expand-all",
                    "Expand all headings",
                    cx.listener(|editor, _, _, cx| {
                        if let Some(tab) = editor.word_mut() {
                            tab.headings.fold_all(false);
                            cx.notify();
                        }
                    }),
                )
                .size(px(24.))
                .tip("Expand all")
                .child(::ui::icon("maximize-2", 12.)),
            )
            .child(
                ::ui::action_button(
                    "word-outline-collapse-all",
                    "Collapse all headings",
                    cx.listener(|editor, _, _, cx| {
                        if let Some(tab) = editor.word_mut() {
                            tab.headings.fold_all(true);
                            cx.notify();
                        }
                    }),
                )
                .size(px(24.))
                .tip("Collapse all")
                .child(::ui::icon("minimize-2", 12.)),
            );
    }
    header_actions = header_actions.child(
        ::ui::action_button(
            "word-outline-view-toggle",
            if outline_view {
                "Close Outline View"
            } else {
                "Open Outline View"
            },
            cx.listener(move |editor, _, w, cx| {
                let cmd = if outline_view {
                    "outline.close"
                } else {
                    "view.outline"
                };
                editor.run_word(cmd, json!({}), w, cx);
            }),
        )
        .size(px(24.))
        .selected(outline_view)
        .tip(if outline_view {
            "Close Outline View"
        } else {
            "Outline View"
        })
        .child(::ui::icon("list-multilevel", 13.)),
    );
    summary = summary.child(header_actions);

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
    let editor_handle = cx.weak_entity();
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
                            && tab.headings.toggle(tab.session.rev(), i)
                        {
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
        let row_el = if read_only {
            line.child(target).into_any_element()
        } else {
            let pos = h.pos.clone();
            let level = h.level;
            let editor = editor_handle.clone();
            line.child(target)
                .context_menu(move |menu, _, _| {
                    let cmd_item = |label: &'static str, cmd: &'static str, enabled: bool| {
                        let editor = editor.clone();
                        let pos = pos.clone();
                        PopupMenuItem::new(label)
                            .disabled(!enabled)
                            .on_click(move |_, w, cx| {
                                let _ = editor.update(cx, |ed, cx| {
                                    run_heading_command(ed, pos.clone(), cmd, w, cx);
                                });
                            })
                    };
                    let sel_editor = editor.clone();
                    let sel_pos = pos.clone();
                    menu.accessibility_label("Heading actions")
                        .min_w(px(184.))
                        .item(cmd_item("Promote", "outline.promote", level > 0))
                        .item(cmd_item("Demote", "outline.demote", level < 8))
                        .separator()
                        .item(cmd_item("Move section up", "outline.moveUp", true))
                        .item(cmd_item("Move section down", "outline.moveDown", true))
                        .separator()
                        .item(
                            PopupMenuItem::new("Select section").on_click(move |_, w, cx| {
                                let _ = sel_editor.update(cx, |ed, cx| {
                                    select_heading_section(ed, sel_pos.clone(), w, cx);
                                });
                            }),
                        )
                        .item(cmd_item(
                            "Remove from outline",
                            "outline.demoteToBody",
                            true,
                        ))
                })
                .into_any_element()
        };
        list = list.child(row_el);
    }
    (Some(summary), list)
}

fn format_count(count: usize) -> String {
    let digits = count.to_string();
    let mut grouped = String::with_capacity(digits.len() + (digits.len() - 1) / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

fn proof_button<Editor: crate::Host>(
    tab: &WordTab,
    count: Option<(usize, bool)>,
    compact: bool,
    c: Colors,
    cx: &Context<Editor>,
) -> ::ui::Button {
    let open = tab.proof_open();
    let (label, status) = match count {
        Some((count, more)) => {
            let number = format_count(count);
            let (prefix, suffix) = if more { ("More than ", "+") } else { ("", "") };
            let unit = if count == 1 && !more {
                "issue"
            } else {
                "issues"
            };
            let label = if compact {
                format!("{number}{suffix}")
            } else {
                format!("{number}{suffix} {unit}")
            };
            (label, format!("{prefix}{number} {unit}"))
        }
        None => (
            if compact { "…" } else { "Checking…" }.into(),
            "Checking for issues".into(),
        ),
    };
    button(
        "word-proof-count",
        format!("Spelling and grammar, {status}"),
        Command::Word(Action::TogglePanel(DocsPanel::Proof)),
        cx,
    )
    .expanded(open)
    .panel_selected(open)
    .h(px(24.))
    .px(px(6.))
    .gap(px(4.))
    .text_size(px(12.))
    .font_weight(FontWeight::NORMAL)
    .when(!open, |s| s.text_color(c.muted))
    .child(::ui::icon("list-checks", 14.))
    .child(label)
    .tip(if open {
        "Hide spelling and grammar"
    } else {
        "Show spelling and grammar"
    })
}

pub(super) fn rail<Editor: crate::Host>(
    (id, tab): (WordId, &mut WordTab),
    layout: &Arc<DocLayout>,
    rows: Range<usize>,
    c: Colors,
    w: &mut Window,
    cx: &mut Context<Editor>,
) -> Div {
    let count = layout.pages.len();
    let preview = tab.showing_autofill_preview();
    let show_outline = !preview && tab.outline;
    let top = if preview {
        div()
            .mx(px(14.))
            .h(px(32.))
            .flex()
            .items_center()
            .text_size(px(13.))
            .font_weight(FontWeight::SEMIBOLD)
            .child("Pages")
            .into_any_element()
    } else {
        let triggers = [
            ("word-nav-pages", "Pages", false),
            ("word-nav-outline", "Outline", true),
        ]
        .map(|(id, label, outline)| {
            button(id, label, Command::Word(Action::Outline(outline)), cx).child(label)
        });
        ::ui::tabs::segmented(
            ("word-navigator-tabs", id.0),
            "Document navigation",
            usize::from(show_outline),
            triggers,
            c,
            w,
            cx,
        )
        .mx(px(10.))
        .into_any_element()
    };
    let (summary, list) = if show_outline {
        outline(tab, layout, c, cx)
    } else {
        let list = col()
            .flex_none()
            .h(px(count as f32 * PAGE_ROW + 12.))
            .pt(px(6. + rows.start as f32 * PAGE_ROW))
            .children(rows.map(|i| {
                let target = &layout.pages[i];
                let image = tab.thumbnail(i, preview).map(|cache| cache.image.clone());
                let button = Thumbnail {
                    page: i,
                    aspect: target.w / target.h,
                    selected: i == tab.viewport.view.page,
                    grid: false,
                    settle: None,
                    moving: false,
                }
                .button("word-page", c, image, w, cx);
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
                let can_remove =
                    target.section > 0 && tab.command_enabled("layout.removeSectionBreak");
                let boundary = row()
                    .h(px(28.))
                    .flex_none()
                    .justify_center()
                    .items_center()
                    .gap(px(2.))
                    .text_size(px(12.))
                    .text_color(c.muted)
                    .when(!preview && starts_section, |row| {
                        let section = target.section;
                        let number = section + 1;
                        let title = format!("Section {number}");
                        let edit_tip = format!("Edit Section {number} page setup");
                        row.child(
                            ui::button(
                                ("word-edit-section", section),
                                edit_tip.clone(),
                                Command::Word(Action::EditSection(i)),
                                cx,
                            )
                            .reveal_on_focus(&tab.nav_scroll)
                            .h(px(24.))
                            .px(px(7.))
                            .text_size(px(12.))
                            .child(title)
                            .tip(edit_tip),
                        )
                        .when(can_remove, |row| {
                            let remove_label = format!("Remove Section {number}");
                            let remove_tip =
                                format!("Merge Section {number} into Section {section}");
                            row.child(
                                ui::button(
                                    ("word-remove-section", section),
                                    remove_label,
                                    Command::Word(Action::RemoveSection(section)),
                                    cx,
                                )
                                .reveal_on_focus(&tab.nav_scroll)
                                .size(px(24.))
                                .child(::ui::icon("x", 12.))
                                .tip(remove_tip),
                            )
                        })
                    })
                    .when(!preview && !starts_section && can_split, |row| {
                        row.child(
                            ui::button(
                                ("word-start-section", i),
                                "Start section here",
                                Command::Word(Action::StartSectionOnPage(i)),
                                cx,
                            )
                            .reveal_on_focus(&tab.nav_scroll)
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
        (None, list)
    };
    let label = if show_outline { "Outline" } else { "Pages" };
    let viewport = col()
        .id(("word-navigator", id.0))
        .debug_selector(|| "word-navigation-list".into())
        .when(!preview, |s| s.role(Role::TabPanel))
        .aria_label(label)
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .track_scroll(&tab.nav_scroll)
        .child(::ui::tabs::reveal((label, id.0), list));
    col()
        .h_full()
        .flex_none()
        .bg(c.bg)
        .border_r_1()
        .border_color(c.line)
        .child(
            col()
                .flex_none()
                .h(px(if summary.is_some() {
                    OUTLINE_HEADER
                } else {
                    PAGES_HEADER
                }))
                .bg(c.bg)
                .pt(px(10.))
                .when(summary.is_none(), |header| header.pb(px(8.)))
                .child(top)
                .when_some(summary, |header, summary| {
                    header.child(
                        summary
                            .flex_1()
                            .min_h_0()
                            .pl(px(14.))
                            .pr(px(8.))
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD),
                    )
                }),
        )
        .child(
            col()
                .relative()
                .min_h_0()
                .flex_1()
                .child(
                    ::ui::smooth_scroll_with(viewport, &tab.nav_scroll).on_input(cx.listener(
                        move |editor, _, _, _| {
                            if let Some(tab) = editor.words_mut().tabs.get_mut(&id) {
                                tab.viewport.stack.thumbnail_motion =
                                    stack::ThumbnailMotion::Settled;
                            }
                        },
                    )),
                )
                .child(
                    Scrollbar::vertical(&tab.nav_scroll)
                        .viewport_from_layout()
                        .mode(ScrollbarMode::Always),
                ),
        )
}

pub(super) fn outline_bar<Editor: crate::Host>(
    tab: &WordTab,
    width: f32,
    c: Colors,
    cx: &Context<Editor>,
) -> (f32, Option<Div>) {
    if tab.session.view.mode != ViewMode::Outline {
        return (0., None);
    }
    const HEIGHT: f32 = 40.;
    let read_only = tab.storage.read_only();
    let show_all_controls = width >= if read_only { 380. } else { 600. };
    let editor = cx.weak_entity();
    let current_level = skaf_docs::selection_para(&tab.session)
        .outline_level
        .filter(|&d| d < 9)
        .map(|d| d + 1);
    let level_label = match current_level {
        Some(n) => format!("Level {n}"),
        None => "Body text".into(),
    };
    let show_level = tab.session.view.outline.show_level;
    let show_label = if (1..=9).contains(&show_level) {
        format!("Show: Level {show_level}")
    } else {
        "Show: All levels".into()
    };
    let first_line = tab.session.view.outline.first_line_only;
    let show_formatting = !tab.session.view.outline.hide_formatting;
    let level_actions = [
        (
            "word-outline-promote",
            "Promote heading",
            "arrow-left",
            "outline.promote",
        ),
        (
            "word-outline-demote",
            "Demote heading",
            "arrow-right",
            "outline.demote",
        ),
    ];
    let move_actions = [
        (
            "word-outline-move-up",
            "Move section up",
            "arrow-up",
            "outline.moveUp",
        ),
        (
            "word-outline-move-down",
            "Move section down",
            "arrow-down",
            "outline.moveDown",
        ),
    ];
    let display_actions = [
        (
            "word-outline-first-line",
            "Show first line only",
            "First line only",
            "outline.firstLineOnly",
            first_line,
        ),
        (
            "word-outline-formatting",
            "Show text formatting",
            "Formatting",
            "outline.showFormatting",
            show_formatting,
        ),
    ];

    let mut bar = row()
        .debug_selector(|| "word-outline-bar".into())
        .flex_none()
        .h(px(HEIGHT))
        .px(px(10.))
        .gap(px(4.))
        .items_center()
        .bg(c.soft)
        .border_b_1()
        .border_color(c.line);

    if !read_only {
        let lvl_editor = editor.clone();
        let level_picker = ::ui::Button::new("word-outline-level", level_label.clone())
            .outline()
            .h(px(28.))
            .px(px(8.))
            .gap(px(4.))
            .text_size(px(12.))
            .child(if width < 340. {
                "Level".into()
            } else {
                level_label
            })
            .child(::ui::icon("chevron-down", 12.))
            .dropdown_menu(move |mut menu, _, _| {
                menu = menu.accessibility_label("Outline level").min_w(px(136.));
                for lvl in 1..=9_u8 {
                    let ed = lvl_editor.clone();
                    menu = menu.item(
                        PopupMenuItem::new(format!("Level {lvl}"))
                            .checked(current_level == Some(lvl))
                            .on_click(move |_, w, cx| {
                                let _ = ed.update(cx, |editor, cx| {
                                    editor.run_word("outline.level", json!({"level": lvl}), w, cx);
                                });
                            }),
                    );
                }
                let ed = lvl_editor.clone();
                menu.separator().item(
                    PopupMenuItem::new("Body text")
                        .checked(current_level.is_none())
                        .on_click(move |_, w, cx| {
                            let _ = ed.update(cx, |editor, cx| {
                                editor.run_word("outline.demoteToBody", json!({}), w, cx);
                            });
                        }),
                )
            });

        if show_all_controls {
            let edit_button = |(id, label, icon, command)| {
                ::ui::action_button(
                    id,
                    label,
                    cx.listener(move |editor, _, w, cx| {
                        editor.run_word(command, json!({}), w, cx);
                    }),
                )
                .size(px(28.))
                .tip(label)
                .child(::ui::icon(icon, 14.))
            };
            bar = bar
                .children(level_actions.map(edit_button))
                .child(level_picker)
                .child(rule(c))
                .children(move_actions.map(edit_button))
                .child(rule(c));
        } else {
            bar = bar.child(level_picker);
        }
    }

    let show_editor = editor.clone();
    let show_picker = ::ui::Button::new("word-outline-show-level", show_label.clone())
        .outline()
        .h(px(28.))
        .px(px(8.))
        .gap(px(4.))
        .text_size(px(12.))
        .child(if width < 340. {
            "Show".into()
        } else {
            show_label
        })
        .child(::ui::icon("chevron-down", 12.))
        .dropdown_menu(move |mut menu, _, _| {
            menu = menu
                .accessibility_label("Show outline levels")
                .min_w(px(148.));
            let all_ed = show_editor.clone();
            menu = menu.item(
                PopupMenuItem::new("All levels")
                    .checked(show_level == 0)
                    .on_click(move |_, w, cx| {
                        let _ = all_ed.update(cx, |editor, cx| {
                            editor.run_word("outline.showAll", json!({}), w, cx);
                        });
                    }),
            );
            menu = menu.separator();
            for lvl in 1..=9_u8 {
                let ed = show_editor.clone();
                menu = menu.item(
                    PopupMenuItem::new(format!("Level {lvl}"))
                        .checked(show_level == lvl)
                        .on_click(move |_, w, cx| {
                            let _ = ed.update(cx, |editor, cx| {
                                editor.run_word("outline.showLevel", json!({"level": lvl}), w, cx);
                            });
                        }),
                );
            }
            menu
        });

    bar = bar.child(show_picker);
    if show_all_controls {
        bar = bar
            .children(display_actions.map(|(id, label, text, command, selected)| {
                ::ui::action_button(
                    id,
                    label,
                    cx.listener(move |editor, _, w, cx| {
                        editor.run_word(command, json!({}), w, cx);
                    }),
                )
                .h(px(28.))
                .px(px(8.))
                .text_size(px(12.))
                .selected(selected)
                .child(text)
            }))
            .child(::ui::spacer());
    } else {
        let more = ::ui::Button::new("word-outline-more", "More outline options")
            .size(px(28.))
            .tip("More outline options")
            .child(::ui::icon("ellipsis", 17.))
            .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, window, _| {
                menu = menu
                    .accessibility_label("More outline options")
                    .max_h(toolbar::more_height(window))
                    .scrollable(true);
                let item = |label, command| {
                    let editor = editor.clone();
                    PopupMenuItem::new(label).on_click(move |_, w, cx| {
                        let _ = editor.update(cx, |editor, cx| {
                            editor.run_word(command, json!({}), w, cx);
                        });
                    })
                };
                if !read_only {
                    for (_, label, icon, command) in level_actions.into_iter().chain(move_actions) {
                        menu = menu.item(item(label, command).icon(::ui::icon(icon, 14.)));
                    }
                    menu = menu.separator();
                }
                for (_, label, _, command, selected) in display_actions {
                    menu = menu.item(item(label, command).checked(selected));
                }
                menu
            });
        bar = bar.child(::ui::spacer()).child(more);
    }
    bar = bar.child(
        ::ui::action_button(
            "word-outline-close",
            "Close outline view",
            cx.listener(|editor, _, w, cx| {
                editor.run_word("outline.close", json!({}), w, cx);
            }),
        )
        .outline()
        .h(px(28.))
        .px(px(8.))
        .text_size(px(12.))
        .tip("Close outline view")
        .child("Close"),
    );

    (HEIGHT, Some(bar))
}

pub(super) fn page_controls<Editor: crate::Host>(
    tab: &mut WordTab,
    count: usize,
    proof_count: Option<(usize, bool)>,
    width: f32,
    floating: bool,
    c: Colors,
    cx: &Context<Editor>,
) -> crate::chrome::PageControls {
    let page = tab.viewport.view.page;
    let digits = count.to_string().len().max(2);
    let step_from = tab
        .page_input
        .read(cx)
        .value()
        .trim()
        .parse::<usize>()
        .unwrap_or(page + 1);
    let jump = ::ui::NumberControl::new(&tab.page_input, format!("Page number, 1 to {count}"), "")
        .step_enabled(step_from < count, step_from > 1)
        .height(px(if floating { 26. } else { 21. }))
        .configure(|input| {
            input
                .text_center()
                .font_weight(FontWeight::MEDIUM)
                .px(px(4.))
        })
        .digits_only()
        .hide_step_buttons()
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
                .unwrap_or(tab.viewport.view.page + 1);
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
        .w(px(14. + 8. * digits as f32 + 2. * ::ui::FIELD_GUTTER))
        .mx(px(-2.))
        .on_action(|_: &gpui_component::input::Enter, _, cx| cx.stop_propagation())
        .tooltip(|_, cx| ::ui::tooltip("Go to page", cx));
    let preview = tab.showing_autofill_preview();
    let details = (!preview && !floating).then(|| {
        let rev = tab.session.rev();
        let words = match tab.word_count {
            Some((revision, count)) if revision == rev => count,
            _ => {
                let count = tab.session.word_count();
                tab.word_count = Some((rev, count));
                count
            }
        };
        let unit = if words == 1 { "word" } else { "words" };
        let label = format!("{} {unit}", format_count(words));
        row()
            .min_w_0()
            .gap(px(2.))
            .child(
                div()
                    .id("word-count")
                    .debug_selector(|| "word-count".into())
                    .min_w_0()
                    .truncate()
                    .text_color(c.muted)
                    .child(label.clone())
                    .tooltip(move |_, cx| ::ui::tooltip(label.clone(), cx)),
            )
            .child(proof_button(tab, proof_count, width < 410., c, cx).flex_none())
    });
    let status = if preview {
        Some("Preview")
    } else if tab.live.current().is_some() {
        Some(if tab.session.dirty { "Syncing" } else { "Live" })
    } else if tab.storage.read_only() {
        Some("Read only")
    } else if tab.session.dirty {
        Some("Unsaved changes")
    } else {
        None
    };
    crate::chrome::PageControls {
        page,
        count,
        field: jump,
        details,
        zoom: tab.viewport.view.zoom,
        status: status.map(str::to_owned),
    }
}

#[cfg(test)]
mod tests {
    use super::format_count;

    #[test]
    fn status_bar_formats_counts_with_commas() {
        assert_eq!(format_count(0), "0");
        assert_eq!(format_count(999), "999");
        assert_eq!(format_count(1_747), "1,747");
        assert_eq!(format_count(1_000_002), "1,000,002");
    }
}
