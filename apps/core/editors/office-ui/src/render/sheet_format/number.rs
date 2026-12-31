use std::{cell::Cell, rc::Rc, sync::Arc};

use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme as _, Sizable as _, WindowExt as _,
    input::InputEvent,
    menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
    scroll::ScrollableElement as _,
};
use skaf_sheets_engine::{CellStyle, FormattedCell, WorkbookSession};
use ui::{Button, Colors, InputState, action_button, col, icon, row};

use super::{COMMA_FORMAT_ID, Change, SheetFormatting, StyleTarget, Tool};
use crate::document::{CellKind, Target};

mod presets;
use presets::{
    CATEGORIES, CURRENCIES, Category, MAX_DECIMALS, NEGATIVES, RIBBON_OPTIONS, Settings,
};

const FORMAT_MENU_WIDTH: Pixels = px(232.);

fn comma_style() -> CellStyle {
    CellStyle {
        num_fmt_id: COMMA_FORMAT_ID,
        ..CellStyle::default()
    }
}

pub(super) fn set_code(code: impl Into<String>) -> Change {
    let code = code.into();
    Arc::new(move |style| style.set_number_format(&code))
}

#[derive(Clone)]
struct Sample {
    book: WorkbookSession,
    sheet: usize,
    row: u32,
    column: u32,
}

impl Sample {
    fn read(target: &StyleTarget, cx: &App) -> Option<Self> {
        let Target::Cell(sheet, row, column) = target.cell? else {
            return None;
        };
        let editor = target.editor.upgrade()?;
        let view = editor.read(cx);
        if !target.matches(view) {
            return None;
        }
        Some(Self {
            book: view.workbook_session()?.clone(),
            sheet,
            row,
            column,
        })
    }

    fn preview(&self, code: &str) -> Option<FormattedCell> {
        self.book
            .preview_number_format(self.sheet, self.row, self.column, code)
    }

    fn general_precision(&self) -> u8 {
        let numeric = self
            .book
            .grid_cell(self.sheet, self.row, self.column)
            .ok()
            .flatten()
            .is_some_and(|cell| cell.kind == CellKind::Number);
        if numeric {
            self.preview("General")
                .map_or(0, |cell| presets::general_precision(&cell.text))
        } else {
            0
        }
    }
}

fn number_menu_item(
    label: &'static str,
    example: &'static str,
    category: Category,
    preview: Option<FormattedCell>,
    width: Pixels,
    colors: Colors,
) -> PopupMenuItem {
    let preview = preview.filter(|cell| {
        !cell.text.trim().is_empty()
            && match category {
                Category::General => true,
                Category::Text => cell.kind == CellKind::Text,
                _ => cell.kind == CellKind::Number,
            }
    });
    let subtitle = preview.as_ref().map_or_else(
        || example.to_owned(),
        |cell| match cell
            .blank_fill_at
            .and_then(|at| cell.text.split_at_checked(at))
        {
            Some((prefix, value)) if !prefix.trim().is_empty() => {
                format!("{}   {}", prefix.trim(), value.trim())
            }
            _ => cell.text.trim().to_owned(),
        },
    );
    let color = preview
        .and_then(|cell| cell.format_color)
        .map_or(colors.muted, rgb);
    let accessible = format!("{label}, {subtitle}");
    let subtitle = SharedString::from(subtitle);
    PopupMenuItem::element(move |_, _| {
        col()
            .debug_selector(move || format!("sheets-number-option-{label}"))
            .w(width)
            .min_w_0()
            .h(px(37.))
            .justify_center()
            .child(div().line_height(px(16.)).truncate().child(label))
            .child(
                div()
                    .text_size(px(11.))
                    .line_height(px(14.))
                    .text_color(color)
                    .truncate()
                    .child(subtitle.clone()),
            )
    })
    .accessibility_label(accessible)
}

impl SheetFormatting {
    pub(super) fn number_label(&self) -> &'static str {
        if self.mixed.number {
            "Mixed"
        } else if self.style.number_format_code() == comma_style().number_format_code() {
            "Comma Style"
        } else {
            Settings::read(&self.style).ribbon_label()
        }
    }

    pub(super) fn number_options(
        &self,
        mut menu: PopupMenu,
        viewport_width: Pixels,
        cx: &App,
    ) -> PopupMenu {
        let width = FORMAT_MENU_WIDTH.min(viewport_width - px(16.));
        let content_width = width - px(45.);
        menu = menu.min_w(width).max_w(width);
        let sample = Sample::read(&self.target, cx);
        let current = self.number_label();
        let comma = comma_style();
        let comma_code = comma.number_format_code();
        for (category, label, code, example) in RIBBON_OPTIONS {
            let selected = current == label;
            let preview = sample.as_ref().and_then(|sample| sample.preview(code));
            let item = number_menu_item(label, example, category, preview, content_width, self.c);
            menu = menu.item(self.configure_item(item, selected, set_code(code)));
            if category == Category::Accounting {
                let preview = sample
                    .as_ref()
                    .and_then(|sample| sample.preview(comma_code));
                let item = number_menu_item(
                    "Comma Style",
                    "1,234.50",
                    Category::Accounting,
                    preview,
                    content_width,
                    self.c,
                );
                menu = menu.item(self.configure_item(
                    item,
                    current == "Comma Style",
                    self.change(Tool::Comma),
                ));
            }
        }
        menu.separator()
            .item(self.format_cells_item("More Number Formats…"))
    }

    pub(super) fn format_cells_item(&self, label: &'static str) -> PopupMenuItem {
        let format = self.clone();
        PopupMenuItem::element(move |_, _| {
            div()
                .debug_selector(move || {
                    if label.starts_with("More") {
                        "sheets-more-number-formats".into()
                    } else {
                        "sheets-format-cells-menu".into()
                    }
                })
                .child(label)
        })
        .accessibility_label(label)
        .disabled(!self.enabled)
        .on_click(move |_, w, cx| {
            let format = format.clone();
            w.defer(cx, move |w, cx| format.open_number_dialog(w, cx));
        })
    }

    pub(super) fn accounting_options(&self, mut menu: PopupMenu) -> PopupMenu {
        for (label, currency) in CURRENCIES {
            let code = Settings {
                currency,
                ..Settings::new(Category::Accounting)
            }
            .code();
            let selected = !self.mixed.number && self.style.number_format_code() == code;
            menu = menu.item(self.item(label, selected, set_code(code)));
        }
        menu.separator()
            .item(self.format_cells_item("More Number Formats…"))
    }

    pub(super) fn change_decimals(&self, increase: bool, w: &mut Window, cx: &mut App) {
        let precision =
            Sample::read(&self.target, cx).map_or(0, |sample| sample.general_precision());
        self.target.apply(
            Arc::new(move |style| presets::adjust(style, increase, precision)),
            w,
            cx,
        );
    }

    pub(super) fn open_number_dialog(&self, w: &mut Window, cx: &mut App) {
        if !self.enabled {
            return;
        }
        let Some(sample) = Sample::read(&self.target, cx) else {
            return;
        };
        let initial = (!self.mixed.number).then_some(self.style.number_format_code().to_owned());
        let starting = (!self.mixed.number).then(|| Settings::read(&self.style));
        let original = self.style.number_format_code();
        let draft = NumberDraft {
            initial,
            starting,
            original: original.to_owned(),
            settings: Rc::new(Cell::new(starting)),
            decimals: format_input(starting.map_or(2, |s| s.decimals).to_string(), w, cx),
            custom: format_input(original.to_owned(), w, cx),
        };
        let mut formats = sample.book.custom_number_formats();
        formats.retain(|code| {
            !RIBBON_OPTIONS
                .iter()
                .any(|&(_, _, preset, _)| preset == code)
        });
        let codes = Rc::new(
            RIBBON_OPTIONS
                .iter()
                .map(|&(_, _, code, _)| code.to_owned())
                .chain(formats)
                .collect::<Vec<_>>(),
        );
        let target = self.target.clone();
        let c = self.c;

        w.open_dialog(cx, move |dialog, w, cx| {
            let code = draft.code(cx);
            let valid = code.as_deref().is_some_and(CellStyle::valid_number_format);
            let preview = if valid {
                code.as_deref().and_then(|code| sample.preview(code))
            } else {
                None
            };
            let height = (w.viewport_size().height - px(170.)).clamp(px(180.), px(360.));
            let unchanged = code.as_ref() == draft.initial.as_ref();
            let can_apply = valid || unchanged;
            let apply_target = target.clone();
            let apply = move |w: &mut Window, cx: &mut App| {
                if !unchanged && let Some(code) = &code {
                    apply_target.apply(set_code(code.clone()), w, cx);
                } else {
                    apply_target.restore_grid_focus(w, cx);
                }
            };
            let confirm = apply.clone();
            let compact = w.viewport_size().width < px(460.);
            let body = row()
                .items_stretch()
                .gap(px(if compact { 10. } else { 16. }))
                .h(height)
                .debug_selector(|| "sheets-format-cells-dialog".into())
                .child(draft.categories(c, compact))
                .child(
                    col()
                        .flex_1()
                        .min_w_0()
                        .gap_3()
                        .child(selected_cell_preview(preview, valid, c))
                        .child(
                            div().min_h_0().flex_1().mx(px(-4.)).child(
                                col()
                                    .id("sheets-number-options")
                                    .h_full()
                                    .gap_3()
                                    .px(px(4.))
                                    .pb(px(4.))
                                    .children(draft.options(&codes, &sample.book, c, cx))
                                    .overflow_y_scrollbar(),
                            ),
                        ),
                );
            let primary = action_button("sheets-format-cells-ok", "OK", move |_, w, cx| {
                if can_apply {
                    w.close_dialog(cx);
                    apply(w, cx);
                }
            })
            .primary()
            .enabled(can_apply)
            .min_w(px(80.))
            .labeled("", "OK");
            ui::dialog::form(
                dialog,
                "sheets-format-cells",
                "Format Cells",
                body,
                primary,
                c,
            )
            .width(px(550.))
            .on_ok(move |_, w, cx| {
                if can_apply {
                    confirm(w, cx);
                }
                can_apply
            })
        });
    }
}

#[derive(Clone)]
struct NumberDraft {
    initial: Option<String>,
    starting: Option<Settings>,
    original: String,
    settings: Rc<Cell<Option<Settings>>>,
    decimals: Entity<InputState>,
    custom: Entity<InputState>,
}

#[derive(Clone)]
struct PresetOption<T> {
    name: SharedString,
    example: Option<SharedString>,
    value: T,
}

impl<T> PresetOption<T> {
    fn new(name: impl Into<SharedString>, value: T) -> Self {
        Self {
            name: name.into(),
            example: None,
            value,
        }
    }

    fn example(mut self, example: impl Into<SharedString>) -> Self {
        self.example = Some(example.into());
        self
    }

    fn description(&self) -> SharedString {
        self.example.as_ref().map_or_else(
            || self.name.clone(),
            |example| format!("{}, for example {example}", self.name).into(),
        )
    }
}

impl NumberDraft {
    fn decimals(&self, cx: &App) -> Option<u8> {
        self.decimals
            .read(cx)
            .value()
            .trim()
            .parse::<u8>()
            .ok()
            .filter(|&n| n <= MAX_DECIMALS)
    }

    fn code(&self, cx: &App) -> Option<String> {
        let mut settings = self.settings.get()?;
        if settings.category == Category::Custom {
            return Some(self.custom.read(cx).value().to_string());
        }
        if settings.category.uses_decimals() {
            settings.decimals = self.decimals(cx)?;
        }
        // Some built-ins have equivalent codes with different pad characters or
        // exponent widths. Keep the imported code until the user changes a setting.
        if Some(settings) == self.starting {
            return self.initial.clone();
        }
        Some(settings.code())
    }

    fn categories(&self, c: Colors, compact: bool) -> Div {
        col()
            .w(px(if compact { 108. } else { 126. }))
            .flex_none()
            .min_h_0()
            .pr(px(8.))
            .border_r_1()
            .border_color(c.line)
            .gap(px(6.))
            .child(field_label("Category"))
            .child(
                col()
                    .id("sheets-number-categories")
                    .flex_1()
                    .min_h_0()
                    .p_0p5()
                    .children(CATEGORIES.map(|category| {
                        let draft = self.clone();
                        let label = category.label();
                        let selected = self
                            .settings
                            .get()
                            .is_some_and(|settings| settings.category == category);
                        action_button(
                            ("sheets-number-category", category as usize),
                            label,
                            move |_, w, cx| {
                                let current = draft.settings.get();
                                if current.is_some_and(|settings| settings.category == category) {
                                    return;
                                }
                                let base_code =
                                    draft.code(cx).unwrap_or_else(|| draft.original.clone());
                                let settings = draft
                                    .starting
                                    .filter(|settings| settings.category == category)
                                    .unwrap_or_else(|| Settings::new(category));
                                draft.settings.set(Some(settings));
                                draft.decimals.update(cx, |input, cx| {
                                    input.set_value(settings.decimals.to_string(), w, cx)
                                });
                                if category == Category::Custom {
                                    draft
                                        .custom
                                        .update(cx, |input, cx| input.set_value(base_code, w, cx));
                                }
                                w.refresh();
                            },
                        )
                        .debug_selector(move || format!("sheets-number-category-{label}"))
                        .panel_selected(selected)
                        .justify_start()
                        .w_full()
                        .h(px(25.))
                        .px(ui::choice::TRIGGER_PADDING)
                        .text_sm()
                        .text_color(if selected { c.fg } else { c.muted })
                        .when(selected, |button| button.font_weight(FontWeight::SEMIBOLD))
                        .child(label)
                    }))
                    .overflow_y_scrollbar(),
            )
    }

    fn options(
        &self,
        codes: &[String],
        book: &WorkbookSession,
        c: Colors,
        cx: &App,
    ) -> Vec<AnyElement> {
        let Some(mut settings) = self.settings.get() else {
            return vec![
                div()
                    .text_sm()
                    .text_color(c.muted)
                    .child("The selected cells use different number formats.")
                    .into_any_element(),
            ];
        };
        let category = settings.category;
        let mut controls = Vec::new();
        if category.uses_decimals() {
            let decimals = self.decimals(cx);
            let invalid = decimals.is_none();
            settings.decimals = decimals.unwrap_or(settings.decimals);
            controls.push(
                field(
                    "Decimal places",
                    col()
                        .gap_1()
                        .child(
                            div().w(px(84.)).child(
                                ui::field(&self.decimals, invalid, |input| {
                                    ui::input_height(
                                        input.small().aria_label("Decimal places").text_sm(),
                                        px(32.),
                                    )
                                })
                                .m(px(-ui::FIELD_GUTTER)),
                            ),
                        )
                        .when(invalid, |row| {
                            row.child(div().text_xs().text_color(c.danger).child("Enter 0 to 30."))
                        })
                        .when(category == Category::Scientific, |control| {
                            control.child(hint("Digits after the decimal point, before E.", c))
                        }),
                )
                .into_any_element(),
            );
        }
        if category == Category::Number {
            let draft = self.settings.clone();
            controls.push(
                ui::Checkbox::new(
                    "sheets-number-grouping",
                    "Thousands separator",
                    settings.grouped,
                    move |checked, w, _| {
                        if let Some(mut settings) = draft.get() {
                            settings.grouped = *checked;
                            draft.set(Some(settings));
                            w.refresh();
                        }
                    },
                )
                .min_h(px(24.))
                .text_sm()
                .into_any_element(),
            );
        }
        if matches!(category, Category::Currency | Category::Accounting) {
            controls.push(
                self.picker(
                    "sheets-number-symbol",
                    "Symbol",
                    CURRENCIES.map(|(name, value)| PresetOption::new(name, value)),
                    settings.currency,
                    |settings, value| settings.currency = value,
                    c,
                )
                .into_any_element(),
            );
        }
        if matches!(category, Category::Number | Category::Currency) {
            let choices = NEGATIVES.map(|(name, negative)| {
                let code = Settings {
                    negative,
                    ..settings
                }
                .code();
                let sample = book.preview_number_value(-1234.5678, &code);
                PresetOption::new(name, negative).example(sample.text.trim().to_owned())
            });
            controls.push(
                self.picker(
                    "sheets-number-negative",
                    "Negative numbers",
                    choices,
                    settings.negative,
                    |settings, value| settings.negative = value,
                    c,
                )
                .into_any_element(),
            );
        }
        if !category.types().is_empty() {
            let label = match category {
                Category::Date => "Date format",
                Category::Time => "Time format",
                Category::Fraction => "Fraction format",
                Category::Special => "Special format",
                _ => "Format",
            };
            let choices = category.types().iter().map(|&(name, value)| {
                if let Some((name, sample)) = name.split_once(" · ") {
                    PresetOption::new(name, value).example(sample)
                } else {
                    PresetOption::new(name, value)
                }
            });
            controls.push(
                self.picker(
                    "sheets-number-type",
                    label,
                    choices,
                    settings.format_type,
                    |settings, value| settings.format_type = value,
                    c,
                )
                .when(category == Category::Special, |field| {
                    field.child(hint("Format region: English (United States).", c))
                })
                .into_any_element(),
            );
        }
        match category {
            Category::Custom => {
                let entered = self.custom.read(cx).value();
                let invalid = !CellStyle::valid_number_format(&entered);
                let mono = cx.theme().mono_font_family.clone();
                let choices = codes
                    .iter()
                    .enumerate()
                    .map(|(index, code)| {
                        let input = self.custom.clone();
                        let value = code.clone();
                        let selected = entered.as_ref() == code;
                        action_button(
                            ("sheets-number-code-option", index),
                            SharedString::from(code.clone()),
                            move |_, w, cx| {
                                input.update(cx, |field, cx| field.set_value(value.clone(), w, cx));
                                w.refresh();
                            },
                        )
                        .selected(selected)
                        .justify_start()
                        .w_full()
                        .min_h(px(25.))
                        .py(px(4.))
                        .px(ui::choice::TRIGGER_PADDING)
                        .text_xs()
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .whitespace_normal()
                                .line_height(px(16.))
                                .font_family(mono.clone())
                                .child(code.clone()),
                        )
                    })
                    .collect::<Vec<_>>();
                controls.push(
                    field(
                        "Format code",
                        ui::field(&self.custom, invalid, |input| {
                            ui::input_height(
                                input
                                    .small()
                                    .aria_label("Format code")
                                    .font_family(mono)
                                    .text_sm(),
                                px(32.),
                            )
                        })
                        .m(px(-ui::FIELD_GUTTER))
                        .debug_selector(|| "sheets-number-format-code".into()),
                    )
                    .into_any_element(),
                );
                if invalid {
                    controls.push(
                        div()
                            .text_xs()
                            .text_color(c.danger)
                            .child("Enter a valid Excel format code.")
                            .into_any_element(),
                    );
                }
                controls.push(
                    field(
                        "Presets",
                        col()
                            .gap(px(6.))
                            .child(
                                div()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(c.line)
                                    .overflow_hidden()
                                    .child(
                                        col()
                                            .id("sheets-number-custom-codes")
                                            .max_h(px(156.))
                                            .p_1()
                                            .pr(px(9.))
                                            .children(choices)
                                            .overflow_y_scrollbar(),
                                    ),
                            )
                            .child(hint("Scroll for more presets.", c)),
                    )
                    .into_any_element(),
                );
            }
            Category::General => controls
                .push(hint("Uses the spreadsheet’s default number display.", c).into_any_element()),
            Category::Accounting => {
                let code = settings.code();
                controls.push(
                    field(
                        "Alignment example",
                        col()
                            .max_w(px(200.))
                            .px(px(8.))
                            .gap_1()
                            .text_sm()
                            .text_color(c.muted)
                            .children([1234.5, 9.75].map(|value| {
                                preview_value(book.preview_number_value(value, &code))
                            })),
                    )
                    .into_any_element(),
                );
            }
            Category::Percentage => {
                controls.push(hint("For example, 0.25 displays as 25%.", c).into_any_element());
            }
            Category::Text => {
                controls.push(
                    hint("New entries like 007 keep their leading zeros.", c).into_any_element(),
                );
            }
            _ => {}
        }
        controls
    }

    fn picker<T: Copy + PartialEq + 'static>(
        &self,
        id: &'static str,
        label: &'static str,
        options: impl IntoIterator<Item = PresetOption<T>>,
        current: T,
        set: fn(&mut Settings, T),
        c: Colors,
    ) -> Div {
        let options: Vec<_> = options.into_iter().collect();
        let selected = options.iter().find(|option| option.value == current);
        let description = selected.map(PresetOption::description).unwrap_or_default();
        let value = row()
            .flex_1()
            .min_w_0()
            .gap(px(6.))
            .when_some(selected, |row, option| {
                row.child(div().min_w_0().truncate().child(option.name.clone()))
                    .when_some(option.example.clone(), |row, example| {
                        row.child(
                            div()
                                .min_w_0()
                                .max_w(relative(0.45))
                                .truncate()
                                .text_xs()
                                .text_color(c.muted)
                                .child(example),
                        )
                    })
            });
        let draft = self.settings.clone();
        field(
            label,
            Button::new(id, label)
                .outline()
                .justify_between()
                .h(px(32.))
                .w_full()
                .px(ui::choice::TRIGGER_PADDING)
                .gap(ui::choice::TRIGGER_PADDING)
                .text_sm()
                .description(description)
                .child(value)
                .child(icon("chevron-down", 12.).text_color(c.muted))
                .dropdown_menu(move |menu, w, _| {
                    let max_height = (w.viewport_size().height - px(96.)).clamp(px(96.), px(320.));
                    let max_width = (w.viewport_size().width - px(32.)).clamp(px(100.), px(382.));
                    let menu = menu
                        .accessibility_label(label)
                        .max_h(max_height)
                        .max_w(max_width)
                        .scrollable(true);
                    options.iter().fold(menu, |menu, option| {
                        let draft = draft.clone();
                        let value = option.value;
                        let item = if let Some(example) = option.example.clone() {
                            let name = option.name.clone();
                            PopupMenuItem::element(move |_, _| {
                                col()
                                    .min_w_0()
                                    .py(px(3.))
                                    .child(div().text_sm().child(name.clone()))
                                    .child(
                                        div().text_xs().text_color(c.muted).child(example.clone()),
                                    )
                            })
                            .accessibility_label(option.description())
                        } else {
                            PopupMenuItem::new(option.name.clone())
                        };
                        menu.item(item.checked(value == current).on_click(move |_, w, _| {
                            if let Some(mut settings) = draft.get() {
                                set(&mut settings, value);
                                draft.set(Some(settings));
                                w.refresh();
                            }
                        }))
                    })
                }),
        )
    }
}

fn selected_cell_preview(cell: Option<FormattedCell>, valid: bool, c: Colors) -> Div {
    let output = div()
        .id("sheets-number-sample")
        .debug_selector(|| "sheets-number-sample".into())
        .min_h(px(33.))
        .pb(px(10.))
        .border_b_1()
        .border_color(c.line)
        .text_size(px(18.))
        .line_height(px(22.))
        .child(match cell {
            Some(cell) => preview_value(cell),
            None if valid => hint("Empty cell", c),
            None => hint("Preview unavailable", c),
        });
    field("Selected cell preview", output)
}

fn preview_value(cell: FormattedCell) -> Div {
    let content = row()
        .gap_2()
        .w_full()
        .min_w_0()
        .font_features(FontFeatures::new([(
            FontFeatureTag::expect_valid(*b"tnum"),
            1,
        )]))
        .when_some(cell.format_color, |text, color| text.text_color(rgb(color)));
    if let Some((symbol, amount)) = cell
        .blank_fill_at
        .and_then(|at| cell.text.split_at_checked(at))
    {
        content
            .justify_between()
            .child(div().flex_none().child(symbol.trim_end().to_owned()))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(amount.trim_start().to_owned()),
            )
    } else {
        content.child(div().min_w_0().truncate().child(cell.text))
    }
}

fn hint(text: &'static str, c: Colors) -> Div {
    div().text_sm().text_color(c.muted).child(text)
}

fn format_input(value: String, w: &mut Window, cx: &mut App) -> Entity<InputState> {
    let input = cx.new(|cx| InputState::new(w, cx).default_value(value));
    cx.subscribe(&input, |_, _: &InputEvent, cx| cx.refresh_windows())
        .detach();
    input
}

fn field(label: &'static str, control: impl IntoElement) -> Div {
    col().gap(px(6.)).child(field_label(label)).child(control)
}

fn field_label(label: &'static str) -> Div {
    div().text_sm().font_weight(FontWeight::MEDIUM).child(label)
}

#[cfg(test)]
mod dialog_tests {
    use gpui::{AppContext as _, Modifiers, TestAppContext, VisualTestContext, px, size};

    use super::{Category, Settings};
    use crate::{OfficeView, Root};

    #[gpui::test]
    fn more_number_formats_uses_the_shared_card_and_applies_the_draft(cx: &mut TestAppContext) {
        cx.update(|cx| {
            ui::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut editor = None;
        let window = cx.open_window(size(px(1728.), px(900.)), |w, cx| {
            let view = cx.new(|cx| OfficeView::workbook_tab(None, w, cx));
            editor = Some(view.clone());
            Root::new(view, w, cx)
        });
        let editor = editor.unwrap();
        let mut test = VisualTestContext::from_window(window.into(), cx);
        let draw = |test: &mut VisualTestContext| {
            test.run_until_parked();
            test.update(|w, cx| w.draw(cx).clear(cx));
        };
        let click = |test: &mut VisualTestContext, selector| {
            let bounds = test
                .debug_bounds(selector)
                .unwrap_or_else(|| panic!("Missing {selector}"));
            test.simulate_click(bounds.center(), Modifiers::default());
            draw(test);
        };
        let format = |test: &mut VisualTestContext| {
            test.update(|_, cx| {
                editor
                    .read(cx)
                    .workbook_session()
                    .unwrap()
                    .resolved_cell_style(0, 0, 0)
                    .map_or_else(
                        || "General".to_owned(),
                        |style| style.number_format_code().to_owned(),
                    )
            })
        };
        draw(&mut test);
        click(&mut test, "sheet-cell-A1");
        click(&mut test, "sheets-number-format");
        click(&mut test, "sheets-more-number-formats");
        assert!(test.debug_bounds("sheets-format-cells").is_some());
        assert!(
            test.debug_bounds("sheets-format-cells-ok")
                .unwrap()
                .size
                .width
                >= px(80.)
        );
        click(&mut test, "sheets-number-category-Number");
        test.simulate_keystrokes("escape");
        draw(&mut test);
        assert!(test.debug_bounds("sheets-format-cells").is_none());
        assert_eq!(format(&mut test), "General");

        click(&mut test, "sheets-number-format");
        click(&mut test, "sheets-more-number-formats");
        click(&mut test, "sheets-number-category-Number");
        click(&mut test, "sheets-number-grouping");
        test.simulate_resize(size(px(420.), px(345.)));
        draw(&mut test);
        let card = test.debug_bounds("sheets-format-cells").unwrap();
        let ok = test.debug_bounds("sheets-format-cells-ok").unwrap();
        assert!(card.right() <= px(420.) && card.bottom() <= px(345.));
        assert!(ok.right() <= card.right() && ok.bottom() <= card.bottom());
        test.dispatch_action(gpui_component::dialog::Confirm { secondary: false });
        draw(&mut test);
        assert!(test.debug_bounds("sheets-format-cells").is_none());
        assert_eq!(
            format(&mut test),
            Settings {
                grouped: true,
                ..Settings::new(Category::Number)
            }
            .code()
        );
    }
}
