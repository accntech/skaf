//! Search the installed families without changing the Word selection until confirmation.
use super::*;
use gpui_component::{
    ActiveTheme as _, IconName, IndexPath, Sizable as _,
    list::{List, ListDelegate, ListEvent, ListItem, ListState},
    popover::Popover,
};
use nucleo_matcher::{
    Matcher, Utf32String,
    pattern::{Atom, AtomKind, CaseMatching, Normalization},
};
use unicode_segmentation::UnicodeSegmentation as _;

const INSET: Pixels = px(4.);

pub(super) type Picker = Entity<ListState<FontList>>;

struct Family {
    name: SharedString,
    text: Utf32String,
}

struct Match {
    index: usize,
    score: u16,
    positions: Vec<u32>,
}

pub(super) struct FontList {
    families: Vec<Family>,
    current: String,
    matches: Vec<Match>,
    matcher: Matcher,
}

impl FontList {
    fn new(mut names: Vec<String>, current: String) -> Self {
        names.push(current.clone());
        names.sort_by_cached_key(|name| name.to_lowercase());
        names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        let families = names
            .into_iter()
            .map(|name| Family {
                text: Utf32String::from(name.as_str()),
                name: name.into(),
            })
            .collect();
        let mut list = Self {
            families,
            current,
            matches: Vec::new(),
            matcher: Matcher::default(),
        };
        list.search("");
        list
    }

    fn search(&mut self, query: &str) {
        let pattern = Atom::new(
            query.trim(),
            CaseMatching::Ignore,
            Normalization::Smart,
            AtomKind::Fuzzy,
            false,
        );
        self.matches.clear();
        for (index, family) in self.families.iter().enumerate() {
            let mut positions = Vec::new();
            if let Some(score) =
                pattern.indices(family.text.slice(..), &mut self.matcher, &mut positions)
            {
                self.matches.push(Match {
                    index,
                    score,
                    positions,
                });
            }
        }
        // Prefer a complete family name over an equally strong word in another name.
        if !pattern.needle_text().is_empty() {
            self.matches.sort_by_key(|row| {
                let full_name = self.families[row.index].text.len() == row.positions.len();
                std::cmp::Reverse((full_name, row.score))
            });
        }
    }

    fn name(&self, ix: IndexPath) -> Option<SharedString> {
        Some(self.families[self.matches.get(ix.row)?.index].name.clone())
    }
}

// Nucleo indexes graphemes. GPUI styles byte ranges in the original UTF-8 name.
fn highlight_ranges<'a>(
    name: &'a str,
    positions: &'a [u32],
) -> impl Iterator<Item = Range<usize>> + 'a {
    let mut positions = positions.iter().copied().peekable();
    name.grapheme_indices(true)
        .enumerate()
        .filter_map(move |(i, (start, cluster))| {
            positions
                .next_if_eq(&(i as u32))
                .map(|_| start..start + cluster.len())
        })
}

fn preview_label(name: SharedString, width: Pixels) -> Div {
    // Some icon fonts give every letter in their own name zero advance.
    div()
        .truncate()
        .when(width > px(0.), |label| label.font_family(name))
}

impl ListDelegate for FontList {
    type Item = ListItem;

    fn perform_search(
        &mut self,
        query: &str,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) -> Task<()> {
        self.search(query);
        Task::ready(())
    }

    fn items_count(&self, _: usize, _: &App) -> usize {
        self.matches.len()
    }

    fn item_accessibility_label(&self, ix: IndexPath, _: &App) -> Option<SharedString> {
        self.name(ix)
    }

    fn render_item(
        &mut self,
        ix: IndexPath,
        w: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Option<ListItem> {
        let name = self.name(ix)?;
        let font_size = px(14.);
        let style = HighlightStyle {
            color: Some(cx.theme().list_highlight_foreground),
            font_weight: Some(FontWeight::BOLD),
            ..Default::default()
        };
        let ranges = highlight_ranges(&name, &self.matches[ix.row].positions);
        let text =
            StyledText::new(name.clone()).with_highlights(ranges.map(|range| (range, style)));
        // These legacy fonts map Latin letters to pictures. Keep a readable label
        // beside the preview so the highlighted matches still identify the font.
        let label = if matches!(
            name.as_str(),
            "Webdings" | "Wingdings" | "Wingdings 2" | "Wingdings 3"
        ) {
            row().gap(px(10.)).child(text).child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_family(name.clone())
                    .child(name.clone()),
            )
        } else {
            let mut run = w.text_style().to_run(name.len());
            run.font.family = name.clone();
            let preview = w
                .text_system()
                .layout_line(name.clone(), font_size, &[run], None);
            preview_label(name.clone(), preview.width).child(text)
        };
        Some(
            ListItem::new(("word-font-option", ix.row))
                .debug_selector(move || format!("word-font-option-{}", ix.row))
                .h(px(24.))
                .text_size(font_size)
                .px(px(8.))
                .py_0()
                .rounded(px(5.))
                .check_icon(IconName::Check)
                .confirmed(name.eq_ignore_ascii_case(&self.current))
                .child(label),
        )
    }

    fn render_empty(
        &mut self,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> impl IntoElement {
        div()
            .debug_selector(|| "word-font-empty".into())
            .p_3()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child("No matching fonts")
    }

    fn set_selected_index(
        &mut self,
        _: Option<IndexPath>,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) {
    }
}

impl Editor {
    pub(super) fn show_word_fonts(
        &mut self,
        current: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.word_mut() else { return };
        if tab.storage.read_only() {
            return;
        }
        let mut names = cx.text_system().all_font_names();
        names.extend(["Inter", "Arial", "Georgia", "Times New Roman"].map(str::to_owned));
        let fonts = FontList::new(names, current);
        let selected = fonts
            .families
            .iter()
            .position(|f| f.name.eq_ignore_ascii_case(&fonts.current));
        let picker = cx.new(|cx| ListState::new(fonts, w, cx).searchable(true));
        picker.update(cx, |list, cx| {
            if let Some(row) = selected {
                let index = IndexPath::default().row(row);
                list.set_selected_index(Some(index), w, cx);
                list.scroll_to_item(index, ScrollStrategy::Center, w, cx);
            }
            list.focus(w, cx);
        });
        cx.subscribe_in(&picker, w, |editor, list, event, w, cx| {
            let ListEvent::Confirm(ix) = event else {
                return;
            };
            let Some(tab) = editor.word_mut() else { return };
            if tab.font_picker.as_ref() == Some(list)
                && let Some(name) = list.read(cx).delegate().name(*ix)
            {
                tab.font_picker = None;
                editor.run_word(
                    "format.font",
                    serde_json::json!({"name": name.as_str()}),
                    w,
                    cx,
                );
            }
        })
        .detach();
        tab.font_picker = Some(picker);
        cx.notify();
    }
}

fn font_list(picker: &Picker, max_height: Pixels) -> Div {
    div()
        .debug_selector(|| "word-font-list".into())
        .w(toolbar::MORE_WIDTH - INSET * 2.)
        .child(
            List::new(picker)
                .small()
                .search_placeholder("Search fonts")
                .max_h(px(390.).min(max_height))
                .pt(INSET),
        )
}

pub(super) fn in_menu(
    popup: Popover,
    picker: &Picker,
    back: ui::Button,
    w: &Window,
    cx: &Context<Editor>,
) -> Popover {
    // Keep the search field and back button above the scrolling list.
    let available = toolbar::more_height(w) - toolbar::BACK_HEIGHT - INSET * 2. - px(32.);
    let height = (w.viewport_size().height * 0.55)
        .min(available)
        .max(px(24.));
    popup
        .open(true)
        .appearance(false)
        .track_focus(&picker.focus_handle(cx))
        .on_open_change(cx.listener(|editor, open: &bool, w, cx| {
            // The shared popover would otherwise restore focus to More.
            if !*open && let Some(tab) = editor.word_mut() {
                tab.font_picker = None;
                w.focus(&editor.focus, cx);
                cx.notify();
            }
        }))
        .child(toolbar::picker_panel(
            font_list(picker, height),
            INSET,
            Some(back),
            cx,
        ))
}

pub(super) fn popover(
    trigger: ui::Button,
    tab: &WordTab,
    current: String,
    cx: &Context<Editor>,
) -> Popover {
    let picker = tab.font_picker.as_ref();
    Popover::new("word-font-picker")
        .trigger(trigger)
        .open(picker.is_some())
        .p(INSET)
        .on_open_change(cx.listener(move |editor, open: &bool, w, cx| {
            if *open {
                editor.show_word_fonts(current.clone(), w, cx);
            } else if let Some(picker) = editor.word_mut().and_then(|tab| tab.font_picker.take()) {
                if picker.focus_handle(cx).is_focused(w) {
                    w.focus(&editor.focus, cx);
                }
                cx.notify();
            }
        }))
        .when_some(picker, |popup, picker| {
            let picker = picker.clone();
            popup
                .track_focus(&picker.focus_handle(cx))
                .content(move |_, w, _| font_list(&picker, w.viewport_size().height * 0.55))
        })
}

#[cfg(test)]
mod tests {
    use super::{FontList, highlight_ranges};
    use gpui::{Styled, px};

    #[test]
    fn word_font_preview_inherits_ui_font_only_for_zero_width() {
        let mut blank = super::preview_label("Icon Font".into(), px(0.));
        assert!(blank.text_style().font_family.is_none());

        let mut visible = super::preview_label("Skia".into(), px(24.));
        assert_eq!(visible.text_style().font_family.as_deref(), Some("Skia"));
    }

    #[test]
    fn word_font_search_ranks_and_highlights_the_matching_letters() {
        let mut list = FontList::new(
            [
                "Times New Roman",
                "Arial",
                "JetBrains Mono",
                "Arial Black",
                "Jubileum",
            ]
            .map(String::from)
            .to_vec(),
            "ARIAL".into(),
        );
        let labels = |list: &FontList| {
            list.matches
                .iter()
                .map(|row| list.families[row.index].name.to_string())
                .collect::<Vec<_>>()
        };
        list.search(" jBm ");
        assert_eq!(labels(&list), ["JetBrains Mono", "Jubileum"]);
        let letters = |list: &FontList| {
            let row = &list.matches[0];
            let name = &list.families[row.index].name;
            highlight_ranges(name, &row.positions)
                .map(|r| &name[r])
                .collect::<String>()
        };
        assert_eq!(letters(&list), "JBM");
        list.search("tnr");
        assert_eq!(letters(&list), "TNR");
        list.search("zzzzz");
        assert!(list.matches.is_empty());
        list.search(" ");
        assert_eq!(
            labels(&list),
            [
                "Arial",
                "Arial Black",
                "JetBrains Mono",
                "Jubileum",
                "Times New Roman"
            ]
        );
        assert!(list.matches.iter().all(|row| row.positions.is_empty()));
    }

    #[test]
    fn word_font_search_puts_the_full_name_first() {
        let mut list = FontList::new(vec!["Apple Symbols".into()], "Symbol".into());
        list.search("symbol");
        assert_eq!(list.families[list.matches[0].index].name.as_str(), "Symbol");
    }

    #[test]
    fn word_font_highlights_whole_unicode_graphemes() {
        let name = "Étoile A\u{301}文";
        let mut list = FontList::new(Vec::new(), name.into());
        list.search("éa文");
        let ranges = highlight_ranges(name, &list.matches[0].positions);
        assert_eq!(
            ranges.map(|r| &name[r]).collect::<Vec<_>>(),
            ["É", "A\u{301}", "文"]
        );
    }
}
