//! Search the installed families without changing the editor selection until confirmation.
use ::ui::choice;
use gpui::{prelude::*, *};
use gpui_base::actions::{Confirm, SelectDown, SelectUp};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::{ActiveTheme as _, menu::MenuSurfaces, popover::Popover, scroll::Scrollbar};
use nucleo_matcher::{
    Matcher, Utf32String,
    pattern::{Atom, AtomKind, CaseMatching, Normalization},
};
use std::ops::Range;
use ui::{col, icon, row};
use unicode_segmentation::UnicodeSegmentation as _;

const INSET: Pixels = choice::INSET;
const ROW_HEIGHT: Pixels = px(36.);
const SEARCH_HEIGHT: Pixels = px(26.);
const SAMPLE: &str = "Aa";
const SAMPLE_WIDTH: Pixels = px(36.);

pub type Picker = Entity<FontPicker>;

pub struct PickerLayout {
    pub width: Pixels,
    pub header_height: Pixels,
    pub height: fn(&Window) -> Pixels,
}

pub struct FontPicker {
    id: SharedString,
    panel: bool,
    layout: PickerLayout,
    list: FontList,
    query: Entity<InputState>,
    scroll: UniformListScrollHandle,
    cursor: ResultCursor,
}

enum ResultCursor {
    NoMatches,
    Highlighted(usize),
}

struct Family {
    name: SharedString,
    text: Utf32String,
}

struct Match {
    index: usize,
    score: u16,
    positions: Vec<u32>,
}

struct FontList {
    families: Vec<Family>,
    current: String,
    matches: Vec<Match>,
    matcher: Matcher,
}

impl FontList {
    fn new(mut names: Vec<String>, current: String) -> Self {
        if !current.is_empty() {
            names.push(current.clone());
        }
        names.sort_by_cached_key(|name| name.to_lowercase());
        names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        let families = names.into_iter().map(|name| Family { text: Utf32String::from(name.as_str()), name: name.into() }).collect();
        let mut list = Self { families, current, matches: Vec::new(), matcher: Matcher::default() };
        list.search("");
        list
    }

    fn search(&mut self, query: &str) {
        let pattern = Atom::new(query.trim(), CaseMatching::Ignore, Normalization::Smart, AtomKind::Fuzzy, false);
        self.matches.clear();
        for (index, family) in self.families.iter().enumerate() {
            let mut positions = Vec::new();
            if let Some(score) = pattern.indices(family.text.slice(..), &mut self.matcher, &mut positions) {
                self.matches.push(Match { index, score, positions });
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

    fn current_index(&self) -> Option<usize> {
        self.matches.iter().position(|m| self.families[m.index].name.eq_ignore_ascii_case(&self.current))
    }
}

// Nucleo indexes graphemes. GPUI styles byte ranges in the original UTF-8 name.
fn highlight_ranges<'a>(name: &'a str, positions: &'a [u32]) -> impl Iterator<Item = Range<usize>> + 'a {
    let mut positions = positions.iter().copied().peekable();
    name.grapheme_indices(true)
        .enumerate()
        .filter_map(move |(i, (start, cluster))| positions.next_if_eq(&(i as u32)).map(|_| start..start + cluster.len()))
}

impl Focusable for FontPicker {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.query.focus_handle(cx)
    }
}

impl EventEmitter<SharedString> for FontPicker {}

impl FontPicker {
    pub fn in_panel(&self) -> bool {
        self.panel
    }

    fn new(id: SharedString, list: FontList, panel: bool, layout: PickerLayout, w: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| InputState::new(w, cx).placeholder("Search fonts"));
        cx.subscribe(&query, |picker, input, event, cx| {
            if matches!(event, InputEvent::Change) {
                let value = input.read(cx).value();
                picker.list.search(&value);
                picker.reset_cursor(value.trim().is_empty());
                cx.notify();
            }
        })
        .detach();
        let mut picker = Self { id, panel, layout, list, query, scroll: UniformListScrollHandle::new(), cursor: ResultCursor::NoMatches };
        picker.reset_cursor(true);
        picker
    }

    fn reset_cursor(&mut self, show_current: bool) {
        let (index, strategy) =
            if show_current { (self.list.current_index().unwrap_or_default(), ScrollStrategy::Center) } else { (0, ScrollStrategy::Top) };
        self.cursor = if self.list.matches.is_empty() { ResultCursor::NoMatches } else { ResultCursor::Highlighted(index) };
        self.scroll.scroll_to_item_strict(index, strategy);
    }

    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let count = self.list.matches.len();
        let ResultCursor::Highlighted(active) = self.cursor else {
            return;
        };
        let next = (active + if forward { 1 } else { count - 1 }) % count;
        self.cursor = ResultCursor::Highlighted(next);
        self.scroll.scroll_to_item(next, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn selector(&self, suffix: &str) -> SharedString {
        format!("{}-{suffix}", self.id).into()
    }

    fn option(&self, ix: usize, w: &mut Window, cx: &Context<Self>) -> Stateful<Div> {
        let c = ::ui::palette(cx);
        let matched = &self.list.matches[ix];
        let name = self.list.families[matched.index].name.clone();
        let current = name.eq_ignore_ascii_case(&self.list.current);
        let style = HighlightStyle { color: Some(cx.theme().list_highlight_foreground), font_weight: Some(FontWeight::BOLD), ..Default::default() };
        let ranges = highlight_ranges(&name, &matched.positions);
        let label = StyledText::new(name.clone()).with_highlights(ranges.map(|r| (r, style)));
        // Keep the family name readable even for symbol and zero-advance fonts.
        let mut run = w.text_style().to_run(SAMPLE.len());
        run.font.family = name.clone();
        let size = px(20.);
        let preview = w.text_system().layout_line(SAMPLE, size, &[run], None);
        let sample = row()
            .flex_none()
            .w(SAMPLE_WIDTH)
            .justify_center()
            .overflow_hidden()
            .text_size(size * (SAMPLE_WIDTH / preview.width.max(SAMPLE_WIDTH)))
            .line_height(px(26.))
            .when_else(preview.width > px(0.), |s| s.font_family(name.clone()).child(SAMPLE), |s| s.text_color(c.muted).child("–"));
        let highlighted = matches!(self.cursor, ResultCursor::Highlighted(index) if index == ix);
        let fill = if highlighted { c.tint.into() } else { transparent_black() };
        let outline = if highlighted && !current { c.ring.into() } else { transparent_black() };
        let option = self.selector(&format!("option-{ix}"));
        let label_id = self.selector(&format!("label-{ix}"));
        let active = self.selector("active");
        let check = self.selector("check");
        row()
            .id(option.clone())
            .debug_selector(move || option.to_string())
            .role(Role::ListBoxOption)
            .aria_label(name.clone())
            .aria_selected(highlighted)
            .when(current, |s| s.aria_description("Current font"))
            .cursor_pointer()
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(name.clone())))
            .aria_position_in_set(ix + 1)
            .aria_size_of_set(self.list.matches.len())
            .relative()
            .w_full()
            .h(ROW_HEIGHT - choice::GAP)
            .px(px(5.))
            .gap(px(4.))
            .justify_start()
            .text_size(px(13.))
            .text_color(c.fg)
            .child(
                ::ui::surface::face(fill, outline)
                    .inset_0()
                    .when(highlighted, |s| s.debug_selector(move || active.to_string()))
                    .when(!current, |s| s.hover(move |s| s.text_color(c.hover)))
                    .active(move |s| s.text_color(c.tint)),
            )
            .when(current && !highlighted, |s| s.child((cx.global::<MenuSurfaces>().current)(cx)))
            .child(div().min_w_0().flex_1().truncate().debug_selector(move || label_id.to_string()).child(label))
            .child(sample)
            .child(div().flex_none().when(current, |s| s.debug_selector(move || check.to_string())).child(choice::check(current)))
    }
}

impl Render for FontPicker {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = ::ui::palette(cx);
        let count = self.list.matches.len();
        let field = ::ui::field(&self.query, false, |input| {
            ::ui::input_height(input, SEARCH_HEIGHT)
                .aria_label("Search fonts")
                .text_size(::ui::SEARCH_TEXT_SIZE)
                .prefix(icon("search", 16.).text_color(c.muted))
                .cleanable(true)
        });
        let available = (self.layout.height)(w) - self.layout.header_height - INSET * 2. - SEARCH_HEIGHT - px(2. * ::ui::FIELD_GUTTER);
        // Center the current family with a whole number of rows on either side.
        let capacity = available.min(w.viewport_size().height * 0.55) / ROW_HEIGHT;
        let rows = 1. + 2. * ((capacity - 1.) / 2.).floor().clamp(0., 5.);
        let list = self.selector("list");
        let search = self.selector("search");
        let empty = self.selector("empty");
        col()
            .id(list.clone())
            .debug_selector(move || list.to_string())
            .key_context("List")
            .w(self.layout.width - INSET * 2.)
            .on_action(cx.listener(|s, _: &SelectUp, _, cx| s.step(false, cx)))
            .on_action(cx.listener(|s, _: &SelectDown, _, cx| s.step(true, cx)))
            .on_action(cx.listener(|s, _: &Confirm, _, cx| {
                if let ResultCursor::Highlighted(index) = s.cursor
                    && let Some(m) = s.list.matches.get(index)
                {
                    cx.emit(s.list.families[m.index].name.clone());
                }
            }))
            .child(field.debug_selector(move || search.to_string()))
            .when_else(
                count == 0,
                |s| {
                    s.child(
                        col()
                            .debug_selector(move || empty.to_string())
                            .h(ROW_HEIGHT * rows.min(2.))
                            .justify_center()
                            .items_center()
                            .text_size(px(13.))
                            .text_color(c.muted)
                            .child("No matching fonts"),
                    )
                },
                |s| {
                    let items = uniform_list(
                        self.selector("results"),
                        count,
                        cx.processor(|picker, range: Range<usize>, w, cx| {
                            range.map(|ix| div().h(ROW_HEIGHT).pr(INSET).child(picker.option(ix, w, cx))).collect()
                        }),
                    )
                    .track_scroll(&self.scroll)
                    .size_full();
                    let scroll = &self.scroll.0.borrow().base_handle;
                    let scrollbar = (cx.global::<MenuSurfaces>().scrollbar)(Scrollbar::vertical(scroll), cx);
                    s.child(
                        col()
                            .relative()
                            .overflow_hidden()
                            .id(self.selector("options"))
                            .role(Role::ListBox)
                            .aria_label("Font family")
                            .h(ROW_HEIGHT * rows.min(count as f32))
                            .child(::ui::smooth_scroll_with(items, scroll))
                            .child(scrollbar),
                    )
                },
            )
    }
}

pub fn new_picker(
    id: SharedString,
    current: String,
    panel: bool,
    layout: PickerLayout,
    extra_families: &[&str],
    w: &mut Window,
    cx: &mut App,
) -> Picker {
    let mut names = ::ui::theme::system_font_names(cx);
    names.extend(["Inter", "Arial", "Georgia", "Times New Roman"].map(str::to_owned));
    names.extend(extra_families.iter().map(|name| (*name).to_owned()));
    picker_from_families(id, current, panel, layout, names, w, cx)
}

pub fn picker_from_families(
    id: SharedString,
    current: String,
    panel: bool,
    layout: PickerLayout,
    names: Vec<String>,
    w: &mut Window,
    cx: &mut App,
) -> Picker {
    let fonts = FontList::new(names, current);
    cx.new(|cx| FontPicker::new(id, fonts, panel, layout, w, cx))
}

pub const PANEL_WIDTH: Pixels = px(272.);
pub const HEADER_HEIGHT: Pixels = px(28.);

pub fn picker_height(window: &Window) -> Pixels {
    use ::ui::chrome::{TITLEBAR_HEIGHT, TOOLBAR_HEIGHT};
    (window.viewport_size().height - px(TITLEBAR_HEIGHT + TOOLBAR_HEIGHT + 8.)).max(px(32.))
}

pub fn panel(picker: &Picker, back: Option<::ui::Button>, cx: &App) -> Div {
    let layout = &picker.read(cx).layout;
    let header = row()
        .h(layout.header_height)
        .gap(px(4.))
        .when(back.is_none(), |s| s.pl(px(5.)))
        .children(back)
        .text_size(px(15.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(::ui::palette(cx).fg)
        .child("Font family");
    let surfaces = cx.global::<MenuSurfaces>();
    div().relative().w(layout.width).p(INSET).child((surfaces.panel)(cx, true)).child(
        col().when(layout.header_height > px(0.), |s| s.child(header)).child(picker.clone()).with_animation(
            "font-family-reveal",
            crate::motion::enter(110),
            |body, t| body.opacity(0.6 + 0.4 * t),
        ),
    )
}

pub fn popover(id: impl Into<ElementId>, trigger: ::ui::Button, picker: Option<&Picker>, cx: &App) -> Popover {
    Popover::new(id)
        .anchor(Anchor::TopRight)
        .trigger(trigger)
        .open(picker.is_some())
        .appearance(false)
        .when_some(picker, |popup, picker| popup.track_focus(&picker.focus_handle(cx)).child(panel(picker, None, cx)))
}

#[cfg(test)]
mod tests {
    use super::{FontList, highlight_ranges};

    #[test]
    fn word_font_current_index_follows_filtered_rows() {
        let mut list = FontList::new(vec!["Arial".into(), "Georgia".into()], "GEORGIA".into());
        assert_eq!(list.current_index(), Some(1));
        list.search("grg");
        assert_eq!(list.current_index(), Some(0));
        list.search("arial");
        assert_eq!(list.current_index(), None);
    }

    #[test]
    fn word_font_search_ranks_and_highlights_the_matching_letters() {
        let mut list =
            FontList::new(["Times New Roman", "Arial", "JetBrains Mono", "Arial Black", "Jubileum"].map(String::from).to_vec(), "ARIAL".into());
        let labels = |list: &FontList| list.matches.iter().map(|row| list.families[row.index].name.to_string()).collect::<Vec<_>>();
        list.search(" jBm ");
        assert_eq!(labels(&list), ["JetBrains Mono", "Jubileum"]);
        let letters = |list: &FontList| {
            let row = &list.matches[0];
            let name = &list.families[row.index].name;
            highlight_ranges(name, &row.positions).map(|r| &name[r]).collect::<String>()
        };
        assert_eq!(letters(&list), "JBM");
        list.search("tnr");
        assert_eq!(letters(&list), "TNR");
        list.search("zzzzz");
        assert!(list.matches.is_empty());
        list.search(" ");
        assert_eq!(labels(&list), ["Arial", "Arial Black", "JetBrains Mono", "Jubileum", "Times New Roman"]);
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
        assert_eq!(ranges.map(|r| &name[r]).collect::<Vec<_>>(), ["É", "A\u{301}", "文"]);
    }
}
