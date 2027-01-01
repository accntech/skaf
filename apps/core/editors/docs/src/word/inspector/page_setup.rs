//! Page geometry, margin measurements and background tools for the active section.
use super::*;
use formatting::{property_section, word_choice_button, word_section};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
pub(crate) mod columns;
pub(crate) mod paper;
use ::ui::surface::SurfaceExt as _;
use columns::ColumnDraft;
use paper::{CustomSize, Paper};
use skaf_docs::doc::SectionProps;

const SIDES: [&str; 4] = ["top", "bottom", "left", "right"];
const MARGINS: &str = "layout.margins";

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Scope {
    #[default]
    Sections,
    Document,
    Page,
}

#[derive(Default)]
enum Draft<T> {
    #[default]
    Closed,
    Editing(T),
}

impl<T> Draft<T> {
    fn current(&self) -> Option<&T> {
        match self {
            Self::Closed => None,
            Self::Editing(draft) => Some(draft),
        }
    }

    fn current_mut(&mut self) -> Option<&mut T> {
        match self {
            Self::Closed => None,
            Self::Editing(draft) => Some(draft),
        }
    }
}

#[derive(Default)]
enum Discovery {
    #[default]
    Idle,
    Querying {
        _task: gpui::Task<()>,
    },
    Ready,
}

#[derive(Default)]
pub(in crate::word) struct PageSetup {
    toggled: std::collections::HashSet<&'static str>,
    fields: Option<MarginFields>,
    scope: Scope,
    custom: Draft<CustomSize>,
    columns: Draft<ColumnDraft>,
    papers: Vec<Paper>,
    discovery: Discovery,
}

impl PageSetup {
    pub(in crate::word) fn dismiss(&mut self) {
        self.fields = None;
        self.custom = Draft::Closed;
        self.columns = Draft::Closed;
        self.scope = Scope::Sections;
        self.discovery = Discovery::Idle;
    }

    pub(in crate::word) fn target_section(&mut self) {
        self.scope = Scope::Sections;
    }

    fn params(&self, page: usize, mut args: Value) -> Value {
        match self.scope {
            Scope::Sections => {}
            Scope::Document => args["apply"] = json!("document"),
            Scope::Page => {
                args["apply"] = json!("page");
                args["page"] = json!(page);
            }
        }
        args
    }

    fn range(
        &self,
        tab: &WordTab,
        layout: &skaf_docs::layout::DocLayout,
    ) -> std::ops::RangeInclusive<usize> {
        match self.scope {
            Scope::Sections => skaf_docs::page_setup_range(&tab.session),
            Scope::Document => 0..=tab.session.doc.sections().len() - 1,
            Scope::Page => {
                let page = &layout.pages[tab.viewport.view.page];
                let end = page
                    .sect_frames
                    .iter()
                    .map(|(index, _)| *index)
                    .max()
                    .unwrap_or(page.section);
                page.section..=end
            }
        }
    }

    fn section<'a>(
        &self,
        tab: &'a WordTab,
        layout: &skaf_docs::layout::DocLayout,
    ) -> Option<&'a SectionProps> {
        if self.scope == Scope::Page {
            let index = layout.pages.get(tab.viewport.view.page)?.section;
            return tab.session.doc.sections().get(index).map(|entry| entry.1);
        }
        word_section(&tab.session, tab.viewport.view.page, layout)
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Target {
    revision: u64,
    selection: skaf_docs::Selection,
    page_hint: usize,
    page: usize,
    scope: Scope,
}

impl Target {
    fn new(tab: &WordTab) -> Self {
        Self {
            revision: tab.session.rev(),
            selection: tab.session.sel.clone(),
            page_hint: tab.session.page_hint,
            page: tab.viewport.view.page,
            scope: tab.fields.page_setup.scope,
        }
    }
}

pub(in crate::word) struct MarginFields {
    inputs: [Entity<InputState>; 4],
    displayed: [String; 4],
    target: Target,
    sections: std::ops::RangeInclusive<usize>,
    page: (f32, f32),
    gutter: f32,
    values: [f32; 4],
    mixed: [bool; 4],
    mixed_size: bool,
    mixed_orientation: bool,
}

fn margins(sec: &SectionProps) -> [f32; 4] {
    [
        sec.margin_top,
        sec.margin_bottom,
        sec.margin_left,
        sec.margin_right,
    ]
}

impl MarginFields {
    fn new<Editor: crate::Host>(
        w: &mut Window,
        cx: &mut Context<Editor>,
        target: Target,
        sec: &SectionProps,
    ) -> Self {
        let inputs = std::array::from_fn(|index| {
            let input = cx.new(|cx| InputState::new(w, cx));
            cx.subscribe_in(
                &input,
                w,
                move |editor, input, event: &InputEvent, w, cx| {
                    let enter = matches!(event, InputEvent::PressEnter { .. });
                    if enter || matches!(event, InputEvent::Blur) {
                        editor.change_page_margin(input, index, None, enter, w, cx);
                    }
                    cx.notify();
                },
            )
            .detach();
            input
        });
        Self {
            inputs,
            displayed: Default::default(),
            target,
            sections: 0..=0,
            page: (sec.page_w, sec.page_h),
            gutter: sec.gutter,
            values: margins(sec),
            mixed: [false; 4],
            mixed_size: false,
            mixed_orientation: false,
        }
    }

    fn fits(&self, index: usize, value: f32) -> bool {
        let mut sides = self.values;
        sides[index] = value;
        let [t, b, l, r] = sides;
        value >= 0. && skaf_docs::margins_fit(self.page, (t.abs(), b.abs(), l, r), self.gutter)
    }
}

pub(in crate::word) trait WordInspectorPageSetupExt: crate::Host {
    fn sync_page_setup(
        &mut self,
        layout: &skaf_docs::layout::DocLayout,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.active_word() else {
            return;
        };
        let Some(tab) = self.word_mut() else { return };
        if tab.panel != Layout || !tab.inspector {
            tab.fields.page_setup.dismiss();
            return;
        }
        let Some(sec) = tab.fields.page_setup.section(tab, layout).cloned() else {
            tab.fields.page_setup.dismiss();
            return;
        };
        if tab.fields.page_setup.fields.is_none() {
            tab.fields.page_setup.refresh_papers(id, cx);
        }
        let session = &tab.session;
        let range = tab.fields.page_setup.range(tab, layout);
        let target = Target::new(tab);
        let fields = tab
            .fields
            .page_setup
            .fields
            .get_or_insert_with(|| MarginFields::new(w, cx, target.clone(), &sec));
        let changed = fields.target != target;
        if changed {
            tab.fields.page_setup.custom = Draft::Closed;
            tab.fields.page_setup.columns = Draft::Closed;
        }
        fields.target = target;
        fields.sections = range.clone();
        fields.page = (sec.page_w, sec.page_h);
        fields.gutter = sec.gutter;
        fields.values = margins(&sec);
        let previous_mixed = fields.mixed;
        fields.mixed = [false; 4];
        fields.mixed_size = false;
        fields.mixed_orientation = false;
        if range.start() != range.end() {
            for &(_, other) in &session.doc.sections()[range] {
                let values = margins(other);
                for (i, mixed) in fields.mixed.iter_mut().enumerate() {
                    *mixed |= (values[i] - fields.values[i]).abs() > 0.001;
                }
                fields.mixed_orientation |= other.landscape != sec.landscape;
                fields.mixed_size |=
                    !Paper::matches((sec.page_w, sec.page_h), (other.page_w, other.page_h));
            }
        }
        fields.displayed = std::array::from_fn(|i| {
            if fields.mixed[i] {
                String::new()
            } else {
                session.units().number(fields.values[i], '.')
            }
        });
        for (i, (input, value)) in fields.inputs.iter().zip(&fields.displayed).enumerate() {
            if previous_mixed[i] != fields.mixed[i] {
                let placeholder = if fields.mixed[i] { "Mixed" } else { "" };
                input.update(cx, |state, cx| state.set_placeholder(placeholder, w, cx));
            }
            if (changed || !input.read(cx).has_selection_focus(w, cx))
                && input.read(cx).value().as_str() != value
            {
                input.update(cx, |state, cx| state.set_value(value.clone(), w, cx));
            }
        }
    }

    fn word_layout_controls(
        &self,
        tab: &WordTab,
        layout: &skaf_docs::layout::DocLayout,
        c: Colors,
        w: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let section = |key: &'static str, title: &'static str, body: Div| {
            let expanded_by_default =
                !matches!(key, "word-layout-background" | "word-layout-columns");
            let expanded = expanded_by_default ^ tab.fields.page_setup.toggled.contains(key);
            let header = action_button(
                key,
                title,
                cx.listener(move |editor, _, _, cx| {
                    if let Some(tab) = editor.word_mut() {
                        if !tab.fields.page_setup.toggled.remove(key) {
                            tab.fields.page_setup.toggled.insert(key);
                        }
                        cx.notify();
                    }
                }),
            )
            .debug_selector(move || key.into())
            .reveal_on_focus(&tab.inspector_scroll);
            property_section(header, title, expanded, body)
        };
        let color = tab.session.doc.settings.page_color;
        let background = col().children(
            [
                ("word-layout-watermark", "type", Watermark),
                ("word-layout-page-color", "paragraph-shading", PageColor),
                ("word-layout-page-borders", "page-borders", PageBorders),
            ]
            .map(|(id, icon, panel)| {
                crate::ui::bind(
                    id,
                    panel_title(panel),
                    Command::Word(Action::Panel(panel)),
                    cx,
                )
                .debug_selector(move || id.into())
                .reveal_on_focus(&tab.inspector_scroll)
                .h(px(32.))
                .w_full()
                .gap(px(8.))
                .px(px(6.))
                .child(::ui::icon(icon, 16.))
                .child(panel_title(panel))
                .child(::ui::spacer())
                .when_some(color.filter(|_| panel == PageColor), |b, rgb| {
                    b.child(div().size(px(16.)).squircle_frame(
                        px(4.),
                        font_color::ink(rgb),
                        c.line,
                    ))
                })
                .child(::ui::icon("chevron-right", 13.).text_color(c.muted))
            }),
        );
        let controls = crate::ui::section_list().text_size(px(13.));
        let controls = if let (Some(sec), Some(fields)) = (
            tab.fields.page_setup.section(tab, layout),
            &tab.fields.page_setup.fields,
        ) {
            let units = tab.session.units();
            let unit = match units.suffix().trim() {
                "\"" => "in",
                other => other,
            };
            let (paper, dimensions) = self.paper_picker(tab, sec, fields, unit, c, cx);
            let orientation = row().gap(px(6.)).children(
                [
                    ("word-layout-portrait", "Portrait", "portrait", false),
                    ("word-layout-landscape", "Landscape", "landscape", true),
                ]
                .map(|(id, label, value, landscape)| {
                    let selected = !fields.mixed_orientation && sec.landscape == landscape;
                    let params = tab
                        .fields
                        .page_setup
                        .params(tab.viewport.view.page, json!({"value":value}));
                    action_button(
                        id,
                        label,
                        cx.listener(move |editor, _, w, cx| {
                            editor.run_word("layout.orientation", params.clone(), w, cx);
                        }),
                    )
                    .debug_selector(move || id.into())
                    .enabled(tab.command_enabled("layout.orientation"))
                    .reveal_on_focus(&tab.inspector_scroll)
                    .outline()
                    .selected(selected)
                    .flex_1()
                    .min_w_0()
                    .h(px(32.))
                    .gap(px(6.))
                    .text_size(px(12.))
                    .when(selected, |b| {
                        b.child(::ui::surface::outline(::ui::surface::CONTROL, px(1.), c.fg))
                    })
                    .child(
                        div()
                            .flex_none()
                            .border_1()
                            .border_color(c.fg)
                            .w(px(if landscape { 14. } else { 10. }))
                            .h(px(if landscape { 10. } else { 14. })),
                    )
                    .child(label)
                }),
            );
            let page = col()
                .px(px(6.))
                .gap(px(6.))
                .child(
                    row()
                        .gap(px(10.))
                        .child(page_preview(
                            &sec.binding_geometry(&tab.session.doc.settings),
                            color.map(font_color::ink),
                            tab.session.doc.settings.mirror_margins,
                            c,
                        ))
                        .child(
                            col().flex_1().min_w_0().gap(px(4.)).child(paper).child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(c.muted)
                                    .child(dimensions),
                            ),
                        ),
                )
                .when_some(tab.fields.page_setup.custom.current(), |page, draft| {
                    page.child(draft.controls(tab, unit, c, cx))
                })
                .child(orientation);
            let mut title = if fields.mixed.contains(&true) {
                "Mixed"
            } else {
                "Custom"
            }
            .to_string();
            let mut presets = Vec::new();
            for ((key, values), name) in skaf_docs::MARGIN_PRESETS.into_iter().zip([
                "Normal",
                "Narrow",
                "Moderate",
                "Wide",
                "Mirrored",
                "Office 2003",
            ]) {
                if key == "mirrored" {
                    continue;
                }
                let [top, _, left, _] = values;
                let label = if top == left {
                    format!("{name} · {} {unit} all sides", units.number(top, '.'))
                } else {
                    format!(
                        "{name} · {} / {} {unit}",
                        units.number(top, '.'),
                        units.number(left, '.')
                    )
                };
                let checked = !fields.mixed.contains(&true)
                    && values
                        .into_iter()
                        .zip(fields.values)
                        .all(|(wanted, value)| (wanted - value).abs() < 0.5);
                if checked {
                    title.clone_from(&label);
                }
                presets.push((
                    label,
                    tab.fields
                        .page_setup
                        .params(tab.viewport.view.page, json!({"preset":key})),
                    checked,
                ));
            }
            let preset = self.word_choice(
                "word-layout-margin-preset",
                "Margin preset",
                title,
                MARGINS,
                presets,
                cx,
            );
            let mirrored = tab.session.doc.settings.mirror_margins;
            let mut invalid_margin = false;
            let mut field = |index: usize, label: &'static str| {
                let id = format!("word-layout-margin-{}", SIDES[index]);
                let input = &fields.inputs[index];
                let state = input.read(cx);
                let invalid = state.has_selection_focus(w, cx)
                    && state.value().trim() != fields.displayed[index]
                    && !skaf_docs::parse_measure(&state.value(), units)
                        .is_some_and(|v| fields.fits(index, v));
                invalid_margin |= invalid;
                let target = input.clone();
                let number = ::ui::NumberControl::new(input, format!("{label} margin"), unit)
                    .selectors(format!("{id}-increase"), format!("{id}-decrease"))
                    .enabled(tab.command_enabled(MARGINS))
                    .invalid(invalid)
                    .height(px(32.))
                    .on_step(cx.listener(move |editor, step: &f64, w, cx| {
                        editor.change_page_margin(&target, index, Some(*step), false, w, cx);
                    }))
                    .build();
                col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(4.))
                    .child(
                        div()
                            .px(px(::ui::FIELD_GUTTER))
                            .text_size(px(12.))
                            .text_color(c.muted)
                            .child(label),
                    )
                    .child(
                        div()
                            .mx(px(::ui::FIELD_GUTTER))
                            .debug_selector(move || id.clone())
                            .child(number.m(px(-::ui::FIELD_GUTTER))),
                    )
            };
            let margin_controls = col()
                .gap(px(6.))
                .child(col().px(px(6.)).child(preset))
                .child(row().child(field(0, "Top")).child(field(1, "Bottom")))
                .child(
                    row()
                        .child(field(2, if mirrored { "Inside" } else { "Left" }))
                        .child(field(3, if mirrored { "Outside" } else { "Right" })),
                )
                .child(
                    ::ui::Checkbox::new(
                        "word-layout-mirror",
                        "Mirror margins for all pages",
                        mirrored,
                        cx.listener(|editor, value: &bool, w, cx| {
                            cx.stop_propagation();
                            editor.run_word(MARGINS, json!({"mirror":value}), w, cx);
                        }),
                    )
                    .enabled(tab.command_enabled(MARGINS))
                    .px(px(6.))
                    .h(px(32.))
                    .w_full(),
                )
                .when(invalid_margin, |group| {
                    group.child(
                        div()
                            .px(px(6.))
                            .text_size(px(12.))
                            .text_color(c.danger)
                            .debug_selector(|| "word-layout-margin-error".into())
                            .child("Enter a nonnegative margin that leaves room for text."),
                    )
                });
            controls
                .child(self.page_scope(tab, c, cx))
                .child(section("word-layout-page", "Paper size", page))
                .child(section("word-layout-margins", "Margins", margin_controls))
                .child(section(
                    "word-layout-columns",
                    "Columns",
                    self.column_controls(tab, fields, unit, c, cx),
                ))
        } else {
            controls
        };
        controls.child(section(
            "word-layout-background",
            "Page appearance",
            background,
        ))
    }
}
impl<T: crate::Host> WordInspectorPageSetupExt for T {}

trait WordInspectorPageSetupLocal: crate::Host {
    fn change_page_margin(
        &mut self,
        input: &Entity<InputState>,
        index: usize,
        step: Option<f64>,
        enter: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.word() else { return };
        let Some(fields) = &tab.fields.page_setup.fields else {
            return;
        };
        let session = &tab.session;
        if !tab.inspector
            || tab.panel != Layout
            || !tab.command_enabled(MARGINS)
            || fields.inputs[index] != *input
            || fields.target != Target::new(tab)
        {
            return;
        }
        let text = input.read(cx).value();
        // Leaving a rounded field untouched must preserve the original point value.
        let same = text.trim() == fields.displayed[index];
        let units = session.units();
        let value = skaf_docs::parse_measure(&text, units);
        let next = if let Some(direction) = step {
            let unit = units.pt_per_unit();
            let increment = if unit >= 12. { 0.1 } else { 1. };
            let start = if same {
                fields.values[index]
            } else {
                value.unwrap_or(fields.values[index])
            };
            (start + direction as f32 * increment * unit).max(0.)
        } else if !same && let Some(value) = value {
            value
        } else {
            return;
        };
        if fields.fits(index, next)
            && (fields.mixed[index] || (fields.values[index] - next).abs() > 0.001)
        {
            let params = tab
                .fields
                .page_setup
                .params(tab.viewport.view.page, json!({(SIDES[index]): next}));
            self.apply_word(MARGINS, params, enter, w, cx);
        }
    }
}
impl<T: crate::Host> WordInspectorPageSetupLocal for T {}

fn page_preview(sec: &SectionProps, fill: Option<Rgba>, mirrored: bool, c: Colors) -> Div {
    let paper = fill.unwrap_or(rgb(0xffffff));
    let ink = if ::ui::theme::contrast_ratio(rgb(0x171717), paper) >= 3. {
        rgb(0x171717)
    } else {
        rgb(0xffffff)
    };
    let max_width = if mirrored { 28. } else { 58. };
    let scale = (max_width / sec.page_w.max(1.)).min(58. / sec.page_h.max(1.));
    let width = (sec.page_w * scale).max(2.);
    let height = (sec.page_h * scale).max(2.);
    let inside = (sec.margin_left + sec.gutter).max(0.) * scale;
    let outside = sec.margin_right.max(0.) * scale;
    let top = sec.margin_top.abs() * scale;
    let text_height = (height - top - sec.margin_bottom.abs() * scale).max(0.);
    let mut columns = sec.column_boxes();
    columns.sort_by(|left, right| left.0.total_cmp(&right.0));
    let sheet = |even: bool| {
        let count = (text_height / 4.).floor() as usize;
        let left = if even { outside } else { inside };
        div()
            .relative()
            .flex_none()
            .debug_selector(move || {
                if even {
                    "word-layout-paper-even"
                } else {
                    "word-layout-paper-preview"
                }
                .into()
            })
            .w(px(width))
            .h(px(height))
            .bg(paper)
            .border_1()
            .border_color(c.muted)
            .overflow_hidden()
            .children(columns.iter().flat_map(|&(x, width)| {
                (0..count).map(move |i| {
                    let fraction = if i == 0 {
                        0.68
                    } else if i == count - 1 {
                        0.54
                    } else {
                        1.
                    };
                    div()
                        .absolute()
                        .left(px(left + x * scale))
                        .top(px(top + i as f32 * 4.))
                        .h(px(if i == 0 { 2. } else { 1. }))
                        .w(px(width * scale * fraction))
                        .bg(ink.alpha(if i == 0 { 0.62 } else { 0.35 }))
                })
            }))
            .when(sec.columns.separator, |sheet| {
                sheet.children(columns.windows(2).map(|pair| {
                    let [(x, width), (next, _)] = [pair[0], pair[1]];
                    div()
                        .absolute()
                        .left(px(left + (x + width + next) * scale / 2.))
                        .top(px(top))
                        .w(px(1.))
                        .h(px(text_height))
                        .bg(ink.alpha(0.55))
                }))
            })
    };
    row()
        .flex_none()
        .size(px(60.))
        .gap(px(2.))
        .justify_center()
        .when(mirrored, |r| r.child(sheet(true)))
        .child(sheet(false))
}
