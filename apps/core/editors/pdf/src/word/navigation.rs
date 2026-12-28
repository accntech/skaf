//! Page and heading navigation in the shared desktop workspace.
use super::*;
use crate::canvas::{THUMB, Thumbnail};
use crate::motion::PageJump;
use crate::ui::{btn, button, rule};
use gpui_base::Positioner;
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
const FOOTER: f32 = 36.;
// Keep the virtualized page range in sync with the fixed header and footer around the list.
const PAGE_ROW: f32 = THUMB + 28.;
const RAIL_CHROME: f32 = PAGES_HEADER + FOOTER;

impl WordTab {
    pub(super) fn thumbnail_rows(
        &mut self,
        count: usize,
        height: f32,
        w: &Window,
        cx: &App,
    ) -> Range<usize> {
        let height = (height - RAIL_CHROME).max(1.);
        let limit = (count as f32 * PAGE_ROW + 12. - height).max(0.);
        let offset = self.nav_scroll.offset();
        let page = self.view.page;
        let previous = self.stack.thumbnail.replace(page);
        let changed = previous != Some(page);
        let mut scroll = self
            .stack
            .thumbnail_scroll
            .take()
            .filter(|(_, last)| *last == offset && !cx.has_active_drag());
        if changed {
            let jump = if previous.is_some() && !cx.has_active_drag() {
                PageJump::animated(offset, cx)
            } else {
                PageJump::Instant
            };
            scroll = Some((jump, offset));
        }

        let top = if let Some((jump, _)) = scroll {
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
                self.stack.thumbnail_scroll = Some((jump, next));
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

fn run_heading_command(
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

fn select_heading_section(editor: &mut Editor, pos: Pos, w: &mut Window, cx: &mut Context<Editor>) {
    let focus = editor.focus.clone();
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
        tab.reveal = Some(stack::Reveal::Caret);
        w.focus(&focus, cx);
        w.notify_text_selection_changed(&focus);
        cx.notify();
    }
}

fn suggested_outline_ui(
    tab: &WordTab,
    rev: u64,
    c: Colors,
    cx: &Context<Editor>,
) -> Option<(Div, Div)> {
    let (saved_rev, items) = tab.suggested_headings.as_ref()?;
    if *saved_rev != rev {
        return None;
    }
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
                        tab.suggested_headings = None;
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
                                    let (saved_rev, items) = tab.suggested_headings.as_ref()?;
                                    if *saved_rev != tab.session.rev() {
                                        return None;
                                    }
                                    let selected: Vec<_> = items
                                        .iter()
                                        .filter(|(_, on)| *on)
                                        .map(|(h, _)| json!({"block": h.block, "level": h.level}))
                                        .collect();
                                    (!selected.is_empty()).then_some(selected)
                                });
                                if let Some(headings) = payload {
                                    if let Some(tab) = editor.word_mut() {
                                        tab.suggested_headings = None;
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
                                    tab.suggested_headings = None;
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
                        && let Some((saved_rev, items)) = &mut tab.suggested_headings
                        && *saved_rev == tab.session.rev()
                        && let Some((_, on)) = items.get_mut(i)
                    {
                        *on = !*on;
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

fn outline(
    tab: &mut WordTab,
    layout: &DocLayout,
    c: Colors,
    cx: &Context<Editor>,
) -> (Option<Div>, Div) {
    let rev = tab.session.rev();
    if let Some((summary, list)) = suggested_outline_ui(tab, rev, c, cx) {
        return (Some(summary), list);
    }
    let scroll = tab.nav_scroll.clone();
    let focus = tab.session.sel.drag.end.clone();
    let page = tab.view.page;
    let read_only = tab.storage.read_only();
    let outline_view = tab.session.view.mode == ViewMode::Outline;
    let no_visual_found = tab.suggested_none_rev == Some(rev);
    let headings = headings(tab, layout);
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
                                if detected.is_empty() {
                                    tab.suggested_headings = None;
                                    tab.suggested_none_rev = Some(rev);
                                } else {
                                    tab.suggested_none_rev = None;
                                    tab.suggested_headings = Some((
                                        rev,
                                        detected.into_iter().map(|h| (h, true)).collect(),
                                    ));
                                }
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
                        if let Some(tab) = editor.word_mut()
                            && let Some((_, rows)) = &mut tab.headings
                        {
                            for h in rows {
                                h.folded = false;
                            }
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
                        if let Some(tab) = editor.word_mut()
                            && let Some((_, rows)) = &mut tab.headings
                        {
                            for i in 0..rows.len() {
                                let branch = rows
                                    .get(i + 1)
                                    .is_some_and(|next| next.level > rows[i].level);
                                rows[i].folded = branch;
                            }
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

#[cfg(test)]
mod tests {
    use super::format_count;

    #[test]
    fn proofing_footer_formats_counts_with_commas() {
        assert_eq!(format_count(0), "0");
        assert_eq!(format_count(999), "999");
        assert_eq!(format_count(1_747), "1,747");
        assert_eq!(format_count(1_000_002), "1,000,002");
    }
}

fn proof_button(
    tab: &WordTab,
    count: Option<(usize, bool)>,
    c: Colors,
    cx: &Context<Editor>,
) -> ::ui::Button {
    let open = tab.proof_open();
    let (count, status) = match count {
        Some((count, more)) => {
            let number = format_count(count);
            let (prefix, suffix) = if more { ("More than ", "+") } else { ("", "") };
            let unit = if count == 1 && !more {
                "issue"
            } else {
                "issues"
            };
            (
                format!("{number}{suffix}"),
                format!("{prefix}{number} {unit}"),
            )
        }
        None => ("…".into(), "Checking for issues".into()),
    };
    let toggle = button(
        "word-proof-count",
        format!("Spelling and grammar, {status}"),
        Command::Word(Action::TogglePanel(DocsPanel::Proof)),
        cx,
    )
    .debug_selector(|| "word-proof-count".into())
    .expanded(open);
    let toggle = if open {
        toggle.primary()
    } else {
        toggle.outline()
    };
    toggle
        .h(px(28.))
        .px(px(6.))
        .gap(px(4.))
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(
            col()
                .relative()
                .flex_none()
                .w(px(18.))
                .h(px(20.))
                .text_size(px(8.))
                .line_height(px(11.))
                .when(!open, |icon| icon.text_color(c.accent))
                .child("ABC")
                .child(
                    div()
                        .absolute()
                        .bottom_0()
                        .right_0()
                        .child(::ui::icon("check", 11.)),
                ),
        )
        .child(count)
        .tip(if open {
            "Hide spelling and grammar"
        } else {
            "Show spelling and grammar"
        })
}

pub(super) fn rail(
    id: WordId,
    tab: &mut WordTab,
    layout: &DocLayout,
    rows: Range<usize>,
    proof_count: Option<(usize, bool)>,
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
                    selected: i == tab.view.page,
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
    let summary_text = if preview {
        format!(
            "Page {} of {}",
            format_count(tab.view.page + 1),
            format_count(count)
        )
    } else {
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
        format!("{} {unit}", format_count(words))
    };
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
                            if let Some(tab) = editor.words.tabs.get_mut(&id) {
                                tab.stack.thumbnail_scroll = None;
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
        .child(
            row()
                .flex_none()
                .h(px(FOOTER))
                .pl(px(14.))
                .pr(px(8.))
                .gap(px(6.))
                .bg(c.bg)
                .text_size(px(12.))
                .text_color(c.muted)
                .child(
                    col()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().child(summary_text))
                        .when(!preview && tab.live.is_some(), |s| {
                            s.child(div().text_size(px(10.)).child(if tab.session.dirty {
                                "Syncing"
                            } else {
                                "Live"
                            }))
                        }),
                )
                .when(!preview, |s| {
                    s.child(proof_button(tab, proof_count, c, cx).flex_none())
                }),
        )
}

pub(super) fn outline_bar(tab: &WordTab, c: Colors, cx: &Context<Editor>) -> (f32, Option<Div>) {
    if tab.session.view.mode != ViewMode::Outline {
        return (0., None);
    }
    const HEIGHT: f32 = 40.;
    let read_only = tab.storage.read_only();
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

    let mut bar = row()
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
            .child(level_label)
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

        bar = bar
            .child(
                ::ui::action_button(
                    "word-outline-promote",
                    "Promote heading",
                    cx.listener(|editor, _, w, cx| {
                        editor.run_word("outline.promote", json!({}), w, cx);
                    }),
                )
                .size(px(28.))
                .tip("Promote")
                .child(::ui::icon("arrow-left", 14.)),
            )
            .child(
                ::ui::action_button(
                    "word-outline-demote",
                    "Demote heading",
                    cx.listener(|editor, _, w, cx| {
                        editor.run_word("outline.demote", json!({}), w, cx);
                    }),
                )
                .size(px(28.))
                .tip("Demote")
                .child(::ui::icon("arrow-right", 14.)),
            )
            .child(level_picker)
            .child(rule(c))
            .child(
                ::ui::action_button(
                    "word-outline-move-up",
                    "Move section up",
                    cx.listener(|editor, _, w, cx| {
                        editor.run_word("outline.moveUp", json!({}), w, cx);
                    }),
                )
                .size(px(28.))
                .tip("Move up")
                .child(::ui::icon("arrow-up", 14.)),
            )
            .child(
                ::ui::action_button(
                    "word-outline-move-down",
                    "Move section down",
                    cx.listener(|editor, _, w, cx| {
                        editor.run_word("outline.moveDown", json!({}), w, cx);
                    }),
                )
                .size(px(28.))
                .tip("Move down")
                .child(::ui::icon("arrow-down", 14.)),
            )
            .child(rule(c));
    }

    let show_editor = editor.clone();
    let show_picker = ::ui::Button::new("word-outline-show-level", show_label.clone())
        .outline()
        .h(px(28.))
        .px(px(8.))
        .gap(px(4.))
        .text_size(px(12.))
        .child(show_label)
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

    bar = bar
        .child(show_picker)
        .child(
            ::ui::action_button(
                "word-outline-first-line",
                "Show first line only",
                cx.listener(|editor, _, w, cx| {
                    editor.run_word("outline.firstLineOnly", json!({}), w, cx);
                }),
            )
            .h(px(28.))
            .px(px(8.))
            .text_size(px(12.))
            .selected(first_line)
            .child("First line only"),
        )
        .child(
            ::ui::action_button(
                "word-outline-formatting",
                "Show text formatting",
                cx.listener(|editor, _, w, cx| {
                    editor.run_word("outline.showFormatting", json!({}), w, cx);
                }),
            )
            .h(px(28.))
            .px(px(8.))
            .text_size(px(12.))
            .selected(show_formatting)
            .child("Formatting"),
        )
        .child(::ui::spacer())
        .child(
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

pub(super) fn page_bar(
    editor: &Editor,
    tab: &WordTab,
    count: usize,
    viewport: Bounds<Pixels>,
    focus: bool,
    opacity: f32,
    cx: &mut Context<Editor>,
) -> Positioner {
    let c = editor.colors();
    let page = tab.view.page;
    let digits = count.to_string().len().max(2);
    let width = f32::from(viewport.size.width) - 16. * (digits - 2) as f32;
    let compact = width < if focus { 500. } else { 590. };
    let target = if !compact || width <= 320. {
        px(32.)
    } else if width < 360. {
        px(36.)
    } else {
        px(::ui::TOUCH_TARGET)
    };
    let width = width - 22. - f32::from(target);
    let (positioner, bar) = editor.page_toolbar_frame(viewport, compact, focus, opacity, cx);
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
        .w(px(14. + 8. * digits as f32 + 2. * ::ui::FIELD_GUTTER))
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
                .when(!compact, |s| s.mx(px(4.)))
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
        .when(!focus && width >= 456., |s| {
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
        .when(!focus && !compact, |s| {
            s.child(rule(c)).child(editor.page_view_button(cx))
        })
        .when(!focus, |s| {
            s.child(editor.alignment_button(target, cx))
                .child(editor.page_toolbar_visibility_button(target, cx))
        })
        .when(focus, |s| {
            s.when(!compact, |s| s.child(rule(c)))
                .child(editor.exit_focus_button(target, compact, cx))
        }),
    )
}
