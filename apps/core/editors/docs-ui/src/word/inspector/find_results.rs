use super::*;
use skaf_docs::layout::DocLayout;

impl WordTab {
    pub(in crate::word) fn sidebar_find_matches(&self, cx: &App) -> Option<&[(Pos, Pos)]> {
        let search = &self.session.find;
        let text = self.find_ui.inspector_find.read(cx).value();
        (self.find_ui.pending_inspector_find.is_none()
            && !text.is_empty()
            && search.results_revision == Some((self.session.rev(), self.session.story()))
            && search.query == text.as_str())
        .then_some(&search.results)
    }
}

pub(in crate::word) trait WordInspectorFindResultsExt: crate::Host {
    fn word_find_results(&self, tab: &WordTab, layout: &Arc<DocLayout>, cx: &Context<Self>) -> Div {
        let Some(matches) = tab.sidebar_find_matches(cx).filter(|rows| !rows.is_empty()) else {
            return div();
        };
        let input = tab.find_ui.inspector_find.entity_id();
        let revision = tab.session.rev();
        let generation = tab.session.find.results_gen;
        let layout = Arc::clone(layout);
        let list = gpui::uniform_list(
            ("word-find-results", input),
            matches.len(),
            cx.processor(move |editor, visible: Range<usize>, _, cx| {
                let Some(tab) = editor
                    .word()
                    .filter(|tab| tab.find_ui.inspector_find.entity_id() == input)
                else {
                    return Vec::new();
                };
                let Some(matches) = tab.sidebar_find_matches(cx) else {
                    return Vec::new();
                };
                let c = editor.colors();
                let scroll = &tab.find_ui.find_results_scroll.0.borrow().base_handle;
                visible
                    .filter_map(|index| {
                        let (start, end) = matches.get(index)?;
                        let hint = tab.session.page_hint;
                        let page = layout
                            .caret_on(start, hint)
                            .or_else(|| layout.caret_on(end, hint))
                            .map(|caret| caret.page);
                        let label =
                            page.map_or_else(|| "Match".to_owned(), |p| format!("Page {}", p + 1));
                        let snippet = excerpt(&tab.session.doc, start, end).unwrap_or_else(|| {
                            let query = &tab.session.find.query;
                            crate::ui::FindExcerpt::new(query, 0..query.len())
                        });
                        let row = ::ui::active(
                            ::ui::control(
                                ("word-find-result", index),
                                format!("{label}, {}", snippet.text),
                                c,
                            ),
                            index == tab.session.find.current,
                            c,
                        )
                        .debug_selector(move || format!("word-find-result-{index}"))
                        .reveal_on_focus(scroll)
                        .w_full()
                        .h(px(68.))
                        .px(px(6.))
                        .py(px(7.))
                        .items_start()
                        .child(
                            col()
                                .w_full()
                                .gap(px(3.))
                                .line_height(px(16.))
                                .child(
                                    div()
                                        .text_color(c.muted)
                                        .text_size(px(12.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(label),
                                )
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .line_clamp(2)
                                        .child(snippet.styled(c)),
                                ),
                        )
                        .on_click(cx.listener(move |editor, _, w, cx| {
                            let Some(tab) = editor.word().filter(|tab| {
                                tab.inspector
                                    && tab.panel == DocsPanel::Find
                                    && tab.find_ui.inspector_find.entity_id() == input
                                    && tab.session.rev() == revision
                                    && tab.session.find.results_gen == generation
                            }) else {
                                return;
                            };
                            let Some((start, end)) = tab
                                .sidebar_find_matches(cx)
                                .and_then(|rows| rows.get(index))
                            else {
                                return;
                            };
                            let range = json!({"anchor":start,"focus":end});
                            editor.apply_word("select.range", range, false, w, cx);
                            let compact =
                                crate::ui::compact_workspace(f32::from(w.viewport_size().width));
                            if let Some(tab) = editor.word_mut() {
                                tab.session.find.current = index;
                                if compact && tab.find_ui.fuzzy_before_replace.is_none() {
                                    tab.inspector = false;
                                    w.focus(editor.focus(), cx);
                                }
                            }
                            cx.notify();
                        }));
                        Some(div().px(px(9.)).child(row))
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&tab.find_ui.find_results_scroll)
        .size_full();
        let scroll = &tab.find_ui.find_results_scroll.0.borrow().base_handle;
        col()
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .child(::ui::smooth_scroll_with(list, scroll))
            .child(Scrollbar::vertical(scroll).mode(ScrollbarMode::Hover))
    }
}
impl<T: crate::Host> WordInspectorFindResultsExt for T {}

fn excerpt(doc: &WordDocument, start: &Pos, end: &Pos) -> Option<crate::ui::FindExcerpt> {
    let paragraph = doc.para_at(start)?;
    let left = paragraph.text.get(..start.off)?;
    let right = paragraph.text.get(start.off..)?;
    let before = left
        .chars()
        .rev()
        .take(18)
        .map(char::len_utf8)
        .sum::<usize>();
    let limit = right.char_indices().nth(60).map_or(right.len(), |(i, _)| i);
    let match_end = if start.paragraph == end.paragraph {
        end.off.checked_sub(start.off)?.min(limit)
    } else {
        limit
    };
    let after = right
        .get(match_end..limit)?
        .char_indices()
        .nth(30)
        .map_or(limit, |(i, _)| match_end + i);
    let mut text = paragraph.plain_text_in(start.off - before..start.off)?;
    let first = text.len();
    text.push_str(&paragraph.plain_text_in(start.off..start.off + match_end)?);
    let last = text.len();
    text.push_str(&paragraph.plain_text_in(start.off + match_end..start.off + after)?);
    let excerpt = crate::ui::FindExcerpt::new(&text, first..last);
    (!excerpt.text.is_empty()).then_some(excerpt)
}
