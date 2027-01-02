use std::{cell::Cell, rc::Rc};

use gpui::{App, Context, Entity, SharedString, Window, prelude::*, px};
use gpui_component::{
    IndexPath, WindowExt as _,
    input::InputState,
    select::{SearchableVec, Select, SelectEvent, SelectState},
};
use skaf_sheets_engine::{
    AutoFilterRule, FilterComparison, FilterCondition, FilterDateGroup, FilterPeriod,
};
use ui::{action_button, col};

use super::{OfficeView, Position};

type Choice = Entity<SelectState<SearchableVec<SharedString>>>;

const OPS: [(&str, FilterComparison); 9] = [
    ("Equals", FilterComparison::Equal),
    ("Does not equal", FilterComparison::NotEqual),
    ("Greater than", FilterComparison::Greater),
    ("At least", FilterComparison::GreaterOrEqual),
    ("Less than", FilterComparison::Less),
    ("At most", FilterComparison::LessOrEqual),
    ("Contains", FilterComparison::Equal),
    ("Begins with", FilterComparison::Equal),
    ("Ends with", FilterComparison::Equal),
];
const PERIODS: &[(&str, FilterPeriod)] = &[
    ("Above average", FilterPeriod::AboveAverage),
    ("Below average", FilterPeriod::BelowAverage),
    ("Today", FilterPeriod::Today),
    ("Yesterday", FilterPeriod::Yesterday),
    ("Tomorrow", FilterPeriod::Tomorrow),
    ("This week", FilterPeriod::ThisWeek),
    ("Last week", FilterPeriod::LastWeek),
    ("Next week", FilterPeriod::NextWeek),
    ("This month", FilterPeriod::ThisMonth),
    ("Last month", FilterPeriod::LastMonth),
    ("Next month", FilterPeriod::NextMonth),
    ("This quarter", FilterPeriod::ThisQuarter),
    ("Last quarter", FilterPeriod::LastQuarter),
    ("Next quarter", FilterPeriod::NextQuarter),
    ("This year", FilterPeriod::ThisYear),
    ("Last year", FilterPeriod::LastYear),
    ("Next year", FilterPeriod::NextYear),
    ("Year to date", FilterPeriod::YearToDate),
    ("January", FilterPeriod::Month(1)),
    ("February", FilterPeriod::Month(2)),
    ("March", FilterPeriod::Month(3)),
    ("April", FilterPeriod::Month(4)),
    ("May", FilterPeriod::Month(5)),
    ("June", FilterPeriod::Month(6)),
    ("July", FilterPeriod::Month(7)),
    ("August", FilterPeriod::Month(8)),
    ("September", FilterPeriod::Month(9)),
    ("October", FilterPeriod::Month(10)),
    ("November", FilterPeriod::Month(11)),
    ("December", FilterPeriod::Month(12)),
    ("First quarter", FilterPeriod::Quarter(1)),
    ("Second quarter", FilterPeriod::Quarter(2)),
    ("Third quarter", FilterPeriod::Quarter(3)),
    ("Fourth quarter", FilterPeriod::Quarter(4)),
];
const ICON_SETS: &[&str] = &[
    "3Arrows",
    "3ArrowsGray",
    "3Flags",
    "3TrafficLights1",
    "3TrafficLights2",
    "3Signs",
    "3Symbols",
    "3Symbols2",
    "3Stars",
    "3Triangles",
    "4Arrows",
    "4ArrowsGray",
    "4RedToBlack",
    "4Rating",
    "4TrafficLights",
    "5Arrows",
    "5ArrowsGray",
    "5Rating",
    "5Quarters",
    "5Boxes",
];

#[derive(Clone)]
struct FilterForm {
    mode: Choice,
    first: Choice,
    first_value: Entity<InputState>,
    join: Choice,
    second: Choice,
    second_value: Entity<InputState>,
    ranking: Choice,
    count: Entity<InputState>,
    period: Choice,
    dates: Entity<InputState>,
    color_kind: Choice,
    color_hex: Entity<InputState>,
    icon_set: Choice,
    icon_index: Choice,
}

impl OfficeView {
    pub(super) fn open_advanced_filter(
        &mut self,
        sheet: usize,
        at: Position,
        existing: Option<AutoFilterRule>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let form = FilterForm::new(existing, w, cx);
        let editor = cx.weak_entity();
        let invalid = Rc::new(Cell::new(false));
        let colors = ui::palette(cx);
        let apply = {
            let form = form.clone();
            let invalid = invalid.clone();
            move |w: &mut Window, cx: &mut App| {
                let Some(rule) = form.rule(cx) else {
                    invalid.set(true);
                    w.refresh();
                    return false;
                };
                let _ = editor.update(cx, |view, cx| {
                    view.commit_filter_rule(sheet, at, Some(rule), w, cx)
                });
                true
            }
        };
        w.open_dialog(cx, move |dialog, _, cx| {
            let contents = form.render(cx).when(invalid.get(), |contents| {
                contents.child(match selected(&form.mode, cx) {
                    1 => "Enter a whole number in the allowed range.",
                    3 => "Enter comma-separated dates in the format shown above.",
                    4 => "Enter a six-digit color code.",
                    5 => "Choose a position available in this icon set.",
                    _ => "Check the filter criteria and try again.",
                })
            });
            let button = action_button("sheets-advanced-filter-apply", "Apply", {
                let apply = apply.clone();
                move |_, w, cx| {
                    if apply(w, cx) {
                        w.close_dialog(cx);
                    }
                }
            })
            .primary()
            .labeled("", "Apply")
            .debug_selector(|| "sheets-advanced-filter-apply".into());
            ui::dialog::form(
                dialog,
                "sheets-advanced-filter-dialog",
                "Custom filter",
                contents,
                button,
                colors,
            )
            .width(px(350.))
            .on_ok({
                let apply = apply.clone();
                move |_, w, cx| apply(w, cx)
            })
        });
    }
}

impl FilterForm {
    fn new(existing: Option<AutoFilterRule>, w: &mut Window, cx: &mut App) -> Self {
        let (mut mode, mut first, mut join, mut second, mut rank, mut period, mut color_kind) =
            (0, 0, 0, 0, 0, 0, 0);
        let (mut a, mut b, mut count, mut dates) =
            (String::new(), String::new(), "10".to_owned(), String::new());
        let mut color_hex = String::new();
        let (mut icon_set, mut icon_index) = (3, 0);
        match existing {
            Some(AutoFilterRule::Compare {
                first: op,
                second: extra,
                and,
            }) => {
                (first, a) = comparison_input(op);
                if let Some(op) = extra {
                    (second, b) = comparison_input(op);
                    join = if and { 1 } else { 2 };
                }
            }
            Some(AutoFilterRule::Ranked {
                count: amount,
                bottom,
                percent,
            }) => {
                mode = 1;
                count = amount.to_string();
                rank = usize::from(bottom) * 2 + usize::from(percent);
            }
            Some(AutoFilterRule::Dynamic(choice)) => {
                mode = 2;
                period = PERIODS
                    .iter()
                    .position(|(_, item)| *item == choice)
                    .unwrap_or(0);
            }
            Some(AutoFilterRule::Values { dates: groups, .. }) if !groups.is_empty() => {
                mode = 3;
                dates = groups
                    .iter()
                    .map(format_date)
                    .collect::<Vec<_>>()
                    .join(", ");
            }
            Some(AutoFilterRule::Color { fill, rgb }) => {
                mode = 4;
                color_kind = usize::from(!fill);
                color_hex = format!("#{rgb:06X}");
            }
            Some(AutoFilterRule::Icon { set, index }) => {
                mode = 5;
                icon_set = ICON_SETS.iter().position(|name| *name == set).unwrap_or(3);
                icon_index = index.map_or(0, |index| usize::from(index) + 1);
            }
            _ => {}
        }
        Self {
            mode: choices(
                [
                    "Compare values",
                    "Top or bottom",
                    "Date period or average",
                    "Calendar dates",
                    "Cell or font color",
                    "Conditional icon",
                ],
                mode,
                w,
                cx,
            ),
            first: choices(OPS.map(|(name, _)| name), first, w, cx),
            first_value: input(a, w, cx),
            join: choices(["One condition", "And", "Or"], join, w, cx),
            second: choices(OPS.map(|(name, _)| name), second, w, cx),
            second_value: input(b, w, cx),
            ranking: choices(
                ["Top items", "Top percent", "Bottom items", "Bottom percent"],
                rank,
                w,
                cx,
            ),
            count: input(count, w, cx),
            period: choices(PERIODS.iter().map(|(name, _)| *name), period, w, cx),
            dates: input(dates, w, cx),
            color_kind: choices(["Cell fill", "Font color"], color_kind, w, cx),
            color_hex: input(color_hex, w, cx),
            icon_set: choices(ICON_SETS.iter().copied(), icon_set, w, cx),
            icon_index: choices(
                [
                    "No icon",
                    "First icon",
                    "Second icon",
                    "Third icon",
                    "Fourth icon",
                    "Fifth icon",
                ],
                icon_index,
                w,
                cx,
            ),
        }
    }

    fn render(&self, cx: &App) -> gpui::Div {
        let mut fields = col().gap_3().child(picker(&self.mode, "Filter by"));
        match selected(&self.mode, cx) {
            1 => {
                fields = fields
                    .child(picker(&self.ranking, "Show"))
                    .child(text_field(&self.count, "Count"))
            }
            2 => fields = fields.child(picker(&self.period, "Period")),
            3 => {
                fields = fields.child(text_field(
                    &self.dates,
                    "Dates (YYYY, YYYY-MM, or YYYY-MM-DD)",
                ))
            }
            4 => {
                fields = fields
                    .child(picker(&self.color_kind, "Color from"))
                    .child(text_field(&self.color_hex, "Color code (#RRGGBB)"))
            }
            5 => {
                fields = fields
                    .child(picker(&self.icon_set, "Icon set"))
                    .child(picker(&self.icon_index, "Show"))
            }
            _ => {
                fields = fields
                    .child(picker(&self.first, "Condition"))
                    .child(text_field(&self.first_value, "Value"))
                    .child(picker(&self.join, "Combine"));
                if selected(&self.join, cx) != 0 {
                    fields = fields
                        .child(picker(&self.second, "Second condition"))
                        .child(text_field(&self.second_value, "Second value"));
                }
            }
        }
        fields
    }

    fn rule(&self, cx: &App) -> Option<AutoFilterRule> {
        Some(match selected(&self.mode, cx) {
            1 => {
                let choice = selected(&self.ranking, cx);
                let percent = choice % 2 == 1;
                let count = self.count.read(cx).value().trim().parse().ok()?;
                if !(1..=if percent { 100 } else { 500 }).contains(&count) {
                    return None;
                }
                AutoFilterRule::Ranked {
                    count,
                    bottom: choice >= 2,
                    percent,
                }
            }
            2 => AutoFilterRule::Dynamic(PERIODS.get(selected(&self.period, cx))?.1),
            3 => AutoFilterRule::Values {
                values: Default::default(),
                blanks: false,
                dates: self
                    .dates
                    .read(cx)
                    .value()
                    .split(',')
                    .map(|value| parse_date(value.trim()))
                    .collect::<Option<_>>()?,
            },
            4 => {
                let value = self.color_hex.read(cx).value();
                let hex = value.trim().trim_start_matches('#');
                if hex.len() != 6 {
                    return None;
                }
                AutoFilterRule::Color {
                    fill: selected(&self.color_kind, cx) == 0,
                    rgb: u32::from_str_radix(hex, 16).ok()?,
                }
            }
            5 => {
                let set = *ICON_SETS.get(selected(&self.icon_set, cx))?;
                let index = selected(&self.icon_index, cx);
                if index > usize::from(set.as_bytes()[0] - b'0') {
                    return None;
                }
                AutoFilterRule::Icon {
                    set: set.into(),
                    index: index.checked_sub(1).map(|index| index as u8),
                }
            }
            _ => {
                let join = selected(&self.join, cx);
                let first = condition(
                    selected(&self.first, cx),
                    self.first_value.read(cx).value().to_string(),
                );
                let second = (join != 0).then(|| {
                    condition(
                        selected(&self.second, cx),
                        self.second_value.read(cx).value().to_string(),
                    )
                });
                AutoFilterRule::Compare {
                    first,
                    second,
                    and: join == 1,
                }
            }
        })
    }
}

fn choices<'a>(
    labels: impl IntoIterator<Item = &'a str>,
    index: usize,
    w: &mut Window,
    cx: &mut App,
) -> Choice {
    let options: Vec<_> = labels
        .into_iter()
        .map(|s| SharedString::from(s.to_owned()))
        .collect();
    let select = cx.new(|cx| {
        SelectState::new(
            SearchableVec::new(options),
            Some(IndexPath::new(index)),
            w,
            cx,
        )
        .searchable(false)
    });
    let window = w.window_handle();
    cx.subscribe(&select, move |_, _: &SelectEvent<_>, cx| {
        let _ = window.update(cx, |_, w, _| w.refresh());
    })
    .detach();
    select
}

fn selected(choice: &Choice, cx: &App) -> usize {
    choice
        .read(cx)
        .selected_index(cx)
        .map_or(0, |index| index.row)
}

fn picker(choice: &Choice, label: &'static str) -> impl IntoElement + use<> {
    col()
        .gap_1()
        .child(label)
        .child(Select::new(choice).accessibility_label(label).w_full())
}

fn input(value: String, w: &mut Window, cx: &mut App) -> Entity<InputState> {
    cx.new(|cx| InputState::new(w, cx).default_value(value))
}

fn text_field(input: &Entity<InputState>, label: &'static str) -> impl IntoElement + use<> {
    col().gap_1().child(label).child(
        gpui::div()
            .debug_selector(move || format!("filter-input-{label}"))
            .child(ui::field(input, false, |input| input.aria_label(label))),
    )
}

fn comparison_input(op: FilterCondition) -> (usize, String) {
    (
        OPS.iter()
            .position(|(_, kind)| *kind == op.comparison)
            .unwrap_or(0),
        op.value,
    )
}

fn condition(index: usize, value: String) -> FilterCondition {
    let escaped = || {
        value
            .replace('~', "~~")
            .replace('*', "~*")
            .replace('?', "~?")
    };
    let value = match index {
        6 => format!("*{}*", escaped()),
        7 => format!("{}*", escaped()),
        8 => format!("*{}", escaped()),
        _ => value,
    };
    FilterCondition {
        comparison: OPS[index].1,
        value,
    }
}

fn format_date(date: &FilterDateGroup) -> String {
    let mut text = date.year.to_string();
    let mut sep = '-';
    for value in [date.month, date.day, date.hour, date.minute, date.second] {
        let Some(value) = value else {
            break;
        };
        text.push_str(&format!("{sep}{value:02}"));
        sep = match text.len() {
            10 => 'T',
            13 | 16 => ':',
            _ => '-',
        };
    }
    text
}

fn parse_date(input: &str) -> Option<FilterDateGroup> {
    let mut parts = input.split(['-', 'T', ':']);
    let year: u16 = parts.next()?.parse().ok()?;
    let (month, day, hour, minute, second) = (
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
    );
    let parse = |part: Option<&str>, lower, upper| match part {
        Some(value) => value
            .parse::<u8>()
            .ok()
            .filter(|v| (lower..=upper).contains(v))
            .map(Some),
        None => Some(None),
    };
    if !(1900..=9999).contains(&year) || parts.next().is_some() {
        return None;
    }
    Some(FilterDateGroup {
        year,
        month: parse(month, 1, 12)?,
        day: parse(day, 1, 31)?,
        hour: parse(hour, 0, 23)?,
        minute: parse(minute, 0, 59)?,
        second: parse(second, 0, 59)?,
    })
}

#[cfg(test)]
#[test]
fn custom_filter_opens_from_the_keyboard_and_applies_to_table_rows() -> anyhow::Result<()> {
    use crate::{PreparedOffice, Root, document::Target};
    use gpui::{
        AnyWindowHandle, HeadlessAppContext, Keystroke, Modifiers, TestAppContext,
        VisualTestContext, size,
    };
    use std::{path::PathBuf, sync::Arc};

    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../engines/sheets/testdata/worksheet-table-totals.xlsx");
    let prepared = PreparedOffice::open(source)?;
    let capture = std::env::var_os("SKAF_FILTER_CAPTURE").map(PathBuf::from);
    let mut cx = HeadlessAppContext::with_platform(
        gpui_platform::current_text_system(),
        Arc::new(ui::SolarIcons),
        if capture.is_some() {
            gpui_platform::current_headless_renderer
        } else {
            || Ok(None)
        },
    );
    cx.update(|cx| {
        gpui_component::init(cx);
        ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window: AnyWindowHandle = cx
        .open_window(size(px(1050.), px(610.)), |w, cx| {
            let view = cx.new(|cx| OfficeView::workbook_tab(Some(prepared), w, cx));
            editor = Some(view.clone());
            cx.new(|cx| Root::new(view, w, cx))
        })?
        .into();
    let editor = editor.unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        editor.update(cx, |view, cx| {
            view.select(Target::Cell(0, 0, 1), w, cx);
            view.sheets.grid.focus(w, cx);
        });
        w.dispatch_keystroke(Keystroke::parse("alt-down").unwrap(), cx);
    })?;
    let mut selectors = TestAppContext::single();
    selectors.app = cx.app.clone();
    let mut visual = VisualTestContext::from_window(window, &selectors);
    let frame = |cx: &mut HeadlessAppContext, name: &str| -> anyhow::Result<()> {
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| w.draw(cx).clear(cx))?;
        if let Some(folder) = &capture {
            std::fs::create_dir_all(folder)?;
            cx.capture_screenshot(window)?.save(folder.join(name))?;
        }
        Ok(())
    };
    frame(&mut cx, "filter-01-values.png")?;
    let button = visual
        .debug_bounds("sheets-advanced-filter")
        .unwrap()
        .center();
    visual.simulate_click(button, Modifiers::default());
    frame(&mut cx, "filter-02-custom.png")?;
    let value = visual.debug_bounds("filter-input-Value").unwrap().center();
    visual.simulate_click(value, Modifiers::default());
    cx.update_window(window, |_, w, cx| {
        w.dispatch_keystroke(Keystroke::parse("4->4").unwrap(), cx)
    })?;
    frame(&mut cx, "filter-03-criterion.png")?;
    let apply = visual
        .debug_bounds("sheets-advanced-filter-apply")
        .unwrap()
        .center();
    visual.simulate_click(apply, Modifiers::default());
    frame(&mut cx, "filter-04-result.png")?;
    cx.update(|cx| {
        let view = editor.read(cx);
        let book = view.workbook_session().unwrap();
        assert_eq!(book.sheet_layout(0).unwrap().hidden_rows, [2].into());
        assert_eq!(book.cell(0, 3, 1).unwrap().value.unwrap().text, "4");
    });
    Ok(())
}
