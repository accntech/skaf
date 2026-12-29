//! Page color and page border controls use the document commands for save and undo.
use super::*;
use ::ui::surface::SurfaceExt as _;
use font_color::{STANDARD, custom_value, ink, theme_row, unpack};
use gpui_component::{
    Sizable as _,
    menu::{DropdownMenu as _, PopupMenuItem},
};
use serde_json::{Value, json};
use skaf_docs::{
    doc::{
        graphic::PathSeg,
        props::{Border, BorderStyle, Rgb},
        section::PageBorderArt,
    },
    layout::{page_art, page_border},
};

const PAGE_COLOR: &str = "design.pageColor";
const PAGE_BORDERS: &str = "design.pageBorders";

#[derive(Default)]
pub(super) struct State {
    custom: Option<CustomColor>,
    pen: Option<(u64, usize, Border, Option<PageBorderArt>)>,
    gallery: Option<Gallery>,
    scope: Option<Scope>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ColorTarget {
    Page,
    Border,
}

impl ColorTarget {
    fn command(self) -> &'static str {
        match self {
            Self::Page => PAGE_COLOR,
            Self::Border => PAGE_BORDERS,
        }
    }

    fn panel(self) -> DocsPanel {
        match self {
            Self::Page => DocsPanel::PageColor,
            Self::Border => DocsPanel::PageBorders,
        }
    }

    fn prefix(self) -> &'static str {
        match self {
            Self::Page => "word-page-color",
            Self::Border => "word-page-border-color",
        }
    }
}

struct CustomColor {
    target: ColorTarget,
    input: Entity<InputState>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Scope {
    #[default]
    Section,
    Document,
}

impl Scope {
    fn key(self) -> &'static str {
        match self {
            Self::Section => "section",
            Self::Document => "document",
        }
    }
}

const PER_PAGE: usize = 20;
const ART_WIDTHS: &[f32] = &[1., 3., 6., 9., 12., 18., 24., 31.];

#[derive(Clone, Copy)]
enum Gallery {
    Lines,
    Art(usize),
}

#[derive(Clone, Copy)]
enum BorderEdit {
    Box,
    Clear,
    Toggle(usize),
    Style(BorderStyle),
    Art(PageBorderArt),
    Browse(Gallery),
    Width(f32),
    Color(Option<Rgb>),
    Scope(Scope),
}

#[derive(Clone, Copy)]
struct Preset {
    pen: Border,
    art: Option<PageBorderArt>,
    artwork: [Option<PageBorderArt>; 4],
    sides: [Option<Border>; 4],
}

impl Preset {
    fn from_section(section: &skaf_docs::doc::section::SectionProps) -> Self {
        let sides = section.page_borders.map_or([None; 4], |borders| {
            [
                borders.outer[0],
                borders.outer[1],
                borders.outer[2],
                borders.outer[3],
            ]
            .map(|side| side.filter(Border::is_visible))
        });
        let artwork = [0, 3, 2, 1].map(|index| section.page_border_settings.effects[index].art);
        Self {
            art: sides
                .iter()
                .position(Option::is_some)
                .and_then(|i| artwork[i]),
            artwork,
            pen: sides
                .iter()
                .find_map(|b| *b)
                .unwrap_or(Border::single(1.).with_spacing(24.)),
            sides,
        }
    }

    fn change_pen(&mut self, change: impl Fn(&mut Border)) {
        change(&mut self.pen);
        for side in self.sides.iter_mut().flatten() {
            change(side);
        }
    }

    fn parameters(self, scope: Scope) -> Value {
        let sides: serde_json::Map<String, Value> = SIDES
            .into_iter()
            .zip(self.sides)
            .filter_map(|((key, _), side)| {
                let side = side?;
                Some((
                    key.into(),
                    json!({"style":side.style.ooxml(), "width":side.metrics.width, "color":side.color.map(Rgb::hex), "space":side.metrics.space}),
                ))
            })
            .collect();
        json!({"sides": sides, "applyTo": scope.key()})
    }
}

const SIDES: [(&str, &str); 4] = [
    ("top", "Top"),
    ("right", "Right"),
    ("bottom", "Bottom"),
    ("left", "Left"),
];

fn inferred_scope(sections: &[&skaf_docs::doc::section::SectionProps], current: usize) -> Scope {
    if sections.len() <= 1 {
        return Scope::Section;
    }
    let Some(active) = sections.get(current) else {
        return Scope::Section;
    };
    if !active.page_borders.is_some_and(|b| b.any_visible()) {
        return Scope::Section;
    }
    let art = |section: &skaf_docs::doc::section::SectionProps| {
        section.page_border_settings.effects.map(|fx| fx.art)
    };
    let active_art = art(active);
    if sections
        .iter()
        .all(|section| section.page_borders == active.page_borders && art(section) == active_art)
    {
        Scope::Document
    } else {
        Scope::Section
    }
}

fn scope_parameters(preset: Preset, scope: Scope, multi_section: bool) -> Option<Value> {
    if !multi_section || preset.sides.iter().all(Option::is_none) {
        return None;
    }
    let mut parameters = preset.parameters(scope);
    if let Some(art) = preset.art.and_then(PageBorderArt::ooxml) {
        parameters["art"] = json!(art);
    } else {
        parameters["replaceArt"] = json!(true);
    }
    if scope == Scope::Section {
        parameters["clearOthers"] = json!(true);
    }
    Some(parameters)
}

impl WordTab {
    fn border_scope(&self) -> Scope {
        if let Some(scope) = self.background.scope {
            return scope;
        }
        let section = skaf_docs::section_index_of_focus(&self.session);
        let sections: Vec<_> = self
            .session
            .doc
            .sections()
            .into_iter()
            .map(|(_, props)| props)
            .collect();
        inferred_scope(&sections, section)
    }

    fn border_preset(&self) -> (usize, Preset) {
        let section = skaf_docs::section_index_of_focus(&self.session);
        let sections = self.session.doc.sections();
        let props = sections
            .get(section)
            .map_or(&self.session.doc.last_section, |(_, props)| *props);
        let mut preset = Preset::from_section(props);
        if let Some((rev, sec, pen, art)) = self.background.pen
            && rev == self.session.rev()
            && sec == section
        {
            preset.pen = pen;
            preset.art = art;
        }
        (section, preset)
    }
}

trait WordBackgroundLocal: crate::Host {
    fn edit_page_border(
        &mut self,
        tab_at_open: Option<WordId>,
        edit: BorderEdit,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.background_target(tab_at_open, ColorTarget::Border) {
            return;
        }
        if let BorderEdit::Browse(gallery) = edit {
            if let Some(tab) = self.word_mut() {
                tab.background.gallery = Some(gallery);
                cx.notify();
            }
            return;
        }
        if let BorderEdit::Scope(scope) = edit {
            let Some(tab) = self.word() else { return };
            let previous = tab.border_scope();
            let (_, preset) = tab.border_preset();
            let multi_section = tab.session.doc.sections().len() > 1;
            if let Some(tab) = self.word_mut() {
                tab.background.scope = Some(scope);
            }
            if previous != scope
                && let Some(parameters) = scope_parameters(preset, scope, multi_section)
            {
                self.apply_word(PAGE_BORDERS, parameters, false, w, cx);
            } else {
                cx.notify();
            }
            return;
        }
        let Some(tab) = self.word() else { return };
        let scope = tab.border_scope();
        let (section, mut preset) = tab.border_preset();
        match edit {
            BorderEdit::Box => preset.sides.fill(Some(preset.pen)),
            BorderEdit::Clear => preset.sides.fill(None),
            BorderEdit::Toggle(i) => {
                preset.sides[i] = preset.sides[i].is_none().then_some(preset.pen);
            }
            BorderEdit::Style(style) => {
                let reset = preset.art.take().is_some();
                preset.change_pen(|p| {
                    p.style = style;
                    if reset {
                        p.metrics.width = 1.;
                    }
                });
            }
            BorderEdit::Art(art) => {
                let reset = preset.art.replace(art).is_none();
                preset.change_pen(|p| {
                    p.style = BorderStyle::Dotted;
                    if reset {
                        p.metrics.width = 12.;
                    }
                });
            }
            BorderEdit::Browse(_) | BorderEdit::Scope(_) => return,
            BorderEdit::Width(width) => preset.change_pen(|p| p.metrics.width = width),
            BorderEdit::Color(color) => preset.change_pen(|p| p.color = color),
        }
        // With no sides, choosing a pen must not clear borders in other sections.
        if matches!(
            edit,
            BorderEdit::Box | BorderEdit::Clear | BorderEdit::Toggle(_)
        ) || preset.sides.iter().any(Option::is_some)
        {
            let mut parameters = preset.parameters(scope);
            if let Some(art) = preset.art.and_then(PageBorderArt::ooxml) {
                parameters["art"] = json!(art);
            } else if matches!(
                edit,
                BorderEdit::Style(_) | BorderEdit::Box | BorderEdit::Toggle(_)
            ) {
                parameters["replaceArt"] = json!(true);
            }
            self.apply_word(PAGE_BORDERS, parameters, false, w, cx);
        }
        if let Some(tab) = self.word_mut() {
            if matches!(edit, BorderEdit::Art(_) | BorderEdit::Style(_)) {
                // Follow the committed choice, including subsequent undo/redo.
                tab.background.gallery = None;
            }
            if preset.sides.iter().all(Option::is_none) {
                tab.background.pen = Some((tab.session.rev(), section, preset.pen, preset.art));
                cx.notify();
            }
        }
    }

    fn background_target(&self, id: Option<WordId>, target: ColorTarget) -> bool {
        self.active_word() == id
            && self.word().is_some_and(|tab| {
                tab.inspector
                    && tab.panel == target.panel()
                    && tab.command_enabled(target.command())
            })
    }

    fn choose_background_color(
        &mut self,
        id: Option<WordId>,
        target: ColorTarget,
        color: Option<Rgb>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.background_target(id, target) {
            return;
        }
        match target {
            ColorTarget::Page => {
                self.run_word(PAGE_COLOR, json!({"color":color.map(Rgb::hex)}), w, cx);
            }
            ColorTarget::Border => self.edit_page_border(id, BorderEdit::Color(color), w, cx),
        }
    }

    fn open_custom_background(
        &mut self,
        id: Option<WordId>,
        target: ColorTarget,
        initial: Rgb,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.background_target(id, target) {
            return;
        }
        let input = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder("#RRGGBB")
                .default_value(format!("#{}", initial.hex()))
        });
        let mut pending_short_hex = false;
        cx.subscribe_in(&input, w, move |editor, input, event, w, cx| {
            if !editor.background_target(id, target)
                || !editor
                    .word()
                    .and_then(|tab| tab.background.custom.as_ref())
                    .is_some_and(|custom| custom.input == *input)
            {
                return;
            }
            match event {
                InputEvent::Change => {
                    cx.notify();
                    if target == ColorTarget::Page {
                        return;
                    }
                    // A three-digit color can also be the start of a six-digit one.
                    let text = input.read(cx).value();
                    pending_short_hex = text.trim().trim_start_matches('#').len() == 3;
                    if pending_short_hex {
                        return;
                    }
                }
                InputEvent::PressEnter { .. } => {}
                InputEvent::Blur if target == ColorTarget::Border => {
                    if let Some(tab) = editor.word_mut() {
                        tab.background.custom = None;
                        cx.notify();
                    }
                    if !pending_short_hex {
                        return;
                    }
                }
                _ => return,
            }
            pending_short_hex = false;
            if let Some(value) = custom_value(input, cx) {
                editor.choose_background_color(id, target, Some(value), w, cx);
            }
        })
        .detach();
        input.update(cx, |input, cx| {
            input.focus(w, cx);
            input.select_all(w, cx);
        });
        if let Some(tab) = self.word_mut() {
            tab.background.custom = Some(CustomColor { target, input });
        }
        cx.notify();
    }

    fn background_palette(
        &self,
        tab: &WordTab,
        target: ColorTarget,
        current: Option<Rgb>,
        cx: &Context<Self>,
    ) -> Div {
        let c = self.colors();
        let id = self.active_word();
        let key = target.prefix();
        let enabled = tab.command_enabled(target.command());
        let theme = &tab.session.doc.settings.theme_colors;
        let mut selection = current;
        let mut swatch = |group: &'static str, index: usize, label: String, color: Rgb| {
            ::ui::action_button(
                SharedString::from(format!("{key}-{group}-{index}")),
                label.clone(),
                cx.listener(move |editor, _, w, cx| {
                    editor.choose_background_color(id, target, Some(color), w, cx)
                }),
            )
            .debug_selector(move || format!("{key}-{group}-{index}"))
            .tip(label)
            .reveal_on_focus(&tab.inspector_scroll)
            .enabled(enabled)
            .flex_1()
            .min_w_0()
            .h(px(24.))
            .color_option(
                ink(color),
                px(16.),
                selection.take_if(|value| *value == color).is_some(),
            )
        };
        let custom = tab
            .background
            .custom
            .as_ref()
            .filter(|custom| custom.target == target);
        let rows = if target == ColorTarget::Page { 6 } else { 1 };
        let swatches = col()
            .gap(px(4.))
            .child(font_color::palette_heading("Theme colors", c))
            .children((0..rows).map(|shade| {
                row()
                    .gap(px(2.))
                    .children(theme_row(theme, shade).into_iter().enumerate().map(
                        |(index, color)| {
                            let name = font_color::theme_name(index);
                            let label = if shade == 0 {
                                name
                            } else {
                                format!("{name}, shade {shade}")
                            };
                            swatch("theme", shade * 10 + index, label, color)
                        },
                    ))
            }))
            .child(font_color::palette_heading("Standard colors", c).mt(px(6.)))
            .child(
                row().gap(px(2.)).children(
                    STANDARD.into_iter().enumerate().map(|(i, (label, value))| {
                        swatch("standard", i, label.into(), unpack(value))
                    }),
                ),
            );
        let picker = if let Some(custom) = custom {
            let input = custom.input.clone();
            let candidate = custom_value(&input, cx);
            let color_label = if target == ColorTarget::Page {
                "Page color in hexadecimal"
            } else {
                "Border color in hexadecimal"
            };
            row()
                .gap(px(5.))
                .child(
                    div().flex_1().min_w_0().child(
                        ::ui::field(&input, candidate.is_none(), |input| {
                            ::ui::input_height(
                                input
                                    .small()
                                    .aria_label(color_label)
                                    .prefix(::ui::inspector::hex_prefix(candidate.map(ink), c))
                                    .disabled(!enabled),
                                px(32.),
                            )
                        })
                        .m(px(-::ui::FIELD_GUTTER)),
                    ),
                )
                .when(target == ColorTarget::Page, |row| {
                    row.child(
                        ::ui::action_button(
                            SharedString::from(format!("{key}-use-custom")),
                            "Apply custom color",
                            cx.listener(move |editor, _, w, cx| {
                                if editor
                                    .word()
                                    .and_then(|tab| tab.background.custom.as_ref())
                                    .is_some_and(|custom| custom.input == input)
                                    && let Some(color) = custom_value(&input, cx)
                                {
                                    editor.choose_background_color(id, target, Some(color), w, cx);
                                }
                            }),
                        )
                        .enabled(enabled && candidate.is_some())
                        .outline()
                        .h(px(32.))
                        .px(px(8.))
                        .child("Apply"),
                    )
                })
        } else {
            row().child(
                ::ui::action_button(
                    SharedString::from(format!("{key}-custom")),
                    "More colors",
                    cx.listener(move |editor, _, w, cx| {
                        editor.open_custom_background(
                            id,
                            target,
                            current.unwrap_or(if target == ColorTarget::Page {
                                Rgb::WHITE
                            } else {
                                Rgb(0, 0, 0)
                            }),
                            w,
                            cx,
                        );
                    }),
                )
                .debug_selector(move || format!("{key}-custom"))
                .enabled(enabled)
                .outline()
                .reveal_on_focus(&tab.inspector_scroll)
                .map(|button| match target {
                    ColorTarget::Page => button.labeled("palette", "Custom color"),
                    ColorTarget::Border => button
                        .tip("Edit border color")
                        .flex_1()
                        .h(px(32.))
                        .gap(px(6.))
                        .px(px(8.))
                        .text_size(px(12.))
                        .child(::ui::inspector::palette_swatch(
                            current.map_or(rgb(0), ink),
                            px(16.),
                            false,
                        ))
                        .child(div().flex_1().child(current.map_or_else(
                            || "Automatic".into(),
                            |color| format!("#{}", color.hex()),
                        )))
                        .child(::ui::icon("palette", 15.).text_color(c.muted)),
                }),
            )
        };
        match target {
            ColorTarget::Page => swatches.child(picker),
            ColorTarget::Border => col()
                .gap(px(6.))
                .child(
                    row().gap(px(4.)).child(picker.flex_1().min_w_0()).child(
                        ::ui::action_button(
                            "word-page-border-automatic",
                            "Automatic border color",
                            cx.listener(move |editor, _, w, cx| {
                                editor.choose_background_color(id, target, None, w, cx)
                            }),
                        )
                        .debug_selector(|| "word-page-border-automatic".into())
                        .reveal_on_focus(&tab.inspector_scroll)
                        .enabled(enabled)
                        .tool_icon("refresh-cw", "Reset to automatic color"),
                    ),
                )
                .child(swatches),
        }
    }
}
impl<T: crate::Host> WordBackgroundLocal for T {}

pub(in crate::word) trait WordBackgroundExt: crate::Host {
    fn word_page_color_panel(&self, cx: &Context<Self>) -> Div {
        let Some(tab) = self.word() else { return div() };
        let id = self.active_word();
        let settings = &tab.session.doc.settings;
        let current = settings.page_color;
        let clear = current.is_none() && settings.page_picture.is_none();
        let current_color = if let Some(color) = current {
            format!("#{}", color.hex())
        } else if settings.page_picture.is_some() {
            "Picture background".into()
        } else {
            "Current fill".into()
        };
        let fill = col().gap(px(6.)).child(
            row()
                .h(px(32.))
                .gap(px(6.))
                .when_some(current, |row, color| {
                    row.child(::ui::inspector::palette_swatch(ink(color), px(18.), false))
                })
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .text_size(px(12.))
                        .child(current_color),
                )
                .child(
                    ::ui::action_button(
                        "word-page-color-none",
                        "No color",
                        cx.listener(move |editor, _, w, cx| {
                            editor.choose_background_color(id, ColorTarget::Page, None, w, cx)
                        }),
                    )
                    .reveal_on_focus(&tab.inspector_scroll)
                    .enabled(tab.command_enabled(PAGE_COLOR))
                    .selected(clear)
                    .labeled("ban", "No color")
                    .px(px(6.)),
                ),
        );
        crate::ui::section_list()
            .child(tab.property_group("word-page-color-fill", "Fill", fill, cx))
            .child(tab.property_group(
                "word-page-color-palette",
                "Color palette",
                self.background_palette(tab, ColorTarget::Page, current, cx),
                cx,
            ))
    }

    fn word_page_borders_panel(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let Some(tab) = self.word() else { return div() };
        let c = self.colors();
        let id = self.active_word();
        let enabled = tab.command_enabled(PAGE_BORDERS);
        let (_, draft) = tab.border_preset();
        let options = BorderButtons {
            id,
            tab,
            enabled,
            cx,
        };
        let sides = row()
            .gap(px(12.))
            .items_center()
            .child(border_preview(
                draft,
                tab.session.doc.settings.page_color,
                c,
            ))
            .child(
                col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(4.))
                    .child(
                        row()
                            .gap(px(4.))
                            .child(options.edge(
                                "box",
                                "All borders",
                                "border-all",
                                draft.sides.iter().all(Option::is_some),
                                BorderEdit::Box,
                            ))
                            .child(options.edge(
                                "none",
                                "No borders",
                                "border-none",
                                draft.sides.iter().all(Option::is_none),
                                BorderEdit::Clear,
                            )),
                    )
                    .children([[0, 2], [3, 1]].map(|indices| {
                        row().gap(px(4.)).children(indices.map(|i| {
                            let (key, label) = SIDES[i];
                            options.edge(
                                key,
                                format!("{label} border"),
                                &format!("border-{key}"),
                                draft.sides[i].is_some(),
                                BorderEdit::Toggle(i),
                            )
                        }))
                    })),
            );
        let selected_page = art_page(draft.art);
        let gallery = tab.background.gallery.unwrap_or(if draft.art.is_some() {
            Gallery::Art(selected_page)
        } else {
            Gallery::Lines
        });
        let triggers = [
            ("lines", "Lines", "stroke-style", Gallery::Lines),
            ("art", "Art", "image", Gallery::Art(selected_page)),
        ]
        .map(|(key, label, icon, destination)| {
            options
                .control(key, label, false, BorderEdit::Browse(destination))
                .gap(px(5.))
                .child(::ui::icon(icon, 16.))
                .child(label)
        });
        let choices = match gallery {
            Gallery::Lines => col().gap(px(2.)).children(STYLES.chunks(5).map(|styles| {
                row()
                    .gap(px(2.))
                    .children(styles.iter().map(|&(style, label)| {
                        let selected = draft.art.is_none() && draft.pen.style == style;
                        options
                            .control(style.ooxml(), label, selected, BorderEdit::Style(style))
                            .tip(label)
                            .child(stroke_sample(style, if selected { c.accent } else { c.fg }))
                    }))
            })),
            Gallery::Art(page) => options.gallery(page, draft.art, c),
        };
        let weight = options.weight(draft, c);
        let selector = ::ui::tabs::segmented(
            ("word-page-border-tabs", id.map_or(0, |id| id.0)),
            "Border gallery",
            usize::from(matches!(gallery, Gallery::Art(_))),
            triggers,
            c,
            window,
            cx,
        );
        let name = draft
            .art
            .and_then(PageBorderArt::ooxml)
            .map(art_label)
            .or_else(|| {
                STYLES
                    .iter()
                    .find(|(style, _)| *style == draft.pen.style)
                    .map(|(_, label)| label.to_string())
            })
            .unwrap_or_else(|| "Custom".into());
        let stroke = col()
            .gap(px(6.))
            .child(
                row()
                    .gap(px(6.))
                    .child(heading("Style", c).w(px(52.)))
                    .child(div().flex_1().min_w_0().text_size(px(12.)).child(name)),
            )
            .child(weight)
            .child(selector)
            .child(
                col()
                    .squircle_frame(::ui::surface::CONTROL, c.bg, c.line)
                    .p(px(3.))
                    .child(choices),
            );
        let palette = self.background_palette(tab, ColorTarget::Border, draft.pen.color, cx);
        crate::ui::section_list()
            .child(tab.property_group("word-page-border-sides", "Sides", sides, cx))
            .child(tab.property_group("word-page-border-stroke", "Stroke", stroke, cx))
            .child(tab.property_group("word-page-border-color", "Color", palette, cx))
    }

    fn word_page_borders_footer(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let Some(tab) = self.word() else { return div() };
        let c = self.colors();
        let id = self.active_word();
        let enabled = tab.command_enabled(PAGE_BORDERS);
        let section = skaf_docs::section_index_of_focus(&tab.session);
        let scope = tab.border_scope();
        let triggers = [
            (Scope::Section, "file-text", "This section".to_string()),
            (Scope::Document, "files", "All pages".into()),
        ]
        .map(|(s, icon, label)| {
            let key = format!("word-page-border-scope-{}", s.key());
            ::ui::action_button(
                SharedString::from(key.clone()),
                label.clone(),
                cx.listener(move |editor, _, w, cx| {
                    editor.edit_page_border(id, BorderEdit::Scope(s), w, cx);
                }),
            )
            .debug_selector(move || key.clone())
            .enabled(enabled)
            .tip(label.clone())
            .gap(px(4.))
            .child(::ui::icon(icon, 15.))
            .child(div().min_w_0().truncate().child(label))
        });
        col()
            .flex_none()
            .border_t_1()
            .border_color(c.line)
            .px(px(12.))
            .py(px(8.))
            .gap(px(6.))
            .child(
                row()
                    .justify_between()
                    .child(heading("Apply to", c))
                    .child(heading(format!("Section {}", section + 1), c)),
            )
            .child(::ui::tabs::segmented(
                ("word-page-border-scope", id.map_or(0, |id| id.0)),
                "Apply to",
                usize::from(scope == Scope::Document),
                triggers,
                c,
                window,
                cx,
            ))
    }
}
impl<T: crate::Host> WordBackgroundExt for T {}

struct BorderButtons<'a, 'cx, Editor: crate::Host> {
    id: Option<WordId>,
    tab: &'a WordTab,
    enabled: bool,
    cx: &'a Context<'cx, Editor>,
}

fn art_page(art: Option<PageBorderArt>) -> usize {
    art.and_then(PageBorderArt::ooxml)
        .and_then(|name| PageBorderArt::NAMES.iter().position(|&n| n == name))
        .unwrap_or(0)
        / PER_PAGE
}

fn art_label(name: &str) -> String {
    let mut label = String::new();
    for (i, ch) in name.chars().enumerate() {
        if i > 0 && (ch.is_uppercase() || ch.is_ascii_digit()) {
            label.push(' ');
        }
        label.push(if i == 0 { ch.to_ascii_uppercase() } else { ch });
    }
    label
}

impl<Editor: crate::Host> BorderButtons<'_, '_, Editor> {
    fn gallery(&self, page: usize, chosen: Option<PageBorderArt>, c: Colors) -> Div {
        let pages = PageBorderArt::NAMES.len().div_ceil(PER_PAGE);
        let page = page.min(pages - 1);
        let first = page * PER_PAGE;
        let names =
            &PageBorderArt::NAMES[first..(first + PER_PAGE).min(PageBorderArt::NAMES.len())];
        let nav = row()
            .justify_center()
            .items_center()
            .gap(px(5.))
            .child(
                self.control(
                    "art-prev",
                    "Previous art page",
                    false,
                    BorderEdit::Browse(Gallery::Art((page + pages - 1) % pages)),
                )
                .tool_icon("chevron-left", "Previous art page")
                .flex_none(),
            )
            .child(div().text_size(px(12.)).text_color(c.muted).child(format!(
                "{} / {}",
                page + 1,
                pages
            )))
            .child(
                self.control(
                    "art-next",
                    "Next art page",
                    false,
                    BorderEdit::Browse(Gallery::Art((page + 1) % pages)),
                )
                .tool_icon("chevron-right", "Next art page")
                .flex_none(),
            );
        col()
            .gap(px(2.))
            .child(nav)
            .children(names.chunks(5).map(|group| {
                row()
                    .gap(px(2.))
                    .children(group.iter().filter_map(|&name| {
                        let art = PageBorderArt::from_ooxml(name)?;
                        let label = art_label(name);
                        Some(
                            self.control(
                                name,
                                label.clone(),
                                chosen == Some(art),
                                BorderEdit::Art(art),
                            )
                            .tip(label)
                            .child(
                                div().squircle(px(4.), rgb(0xffffff)).p(px(1.)).child(
                                    canvas(
                                        |_, _, _| (),
                                        move |b, _, w, _| {
                                            page_art::sample(
                                                art,
                                                [
                                                    b.left().into(),
                                                    b.top().into(),
                                                    b.size.width.into(),
                                                    b.size.height.into(),
                                                ],
                                                |path, color| paint_art(w, path, color),
                                            );
                                        },
                                    )
                                    .size(px(20.)),
                                ),
                            ),
                        )
                    }))
                    .children((group.len()..5).map(|_| div().flex_1().min_w_0()))
            }))
    }

    fn weight(&self, draft: Preset, c: Colors) -> Div {
        let id = self.id;
        let entity = self.cx.weak_entity();
        let widths = if draft.art.is_some() {
            ART_WIDTHS
        } else {
            WIDTHS
        };
        let width = draft.pen.metrics.width;
        let picker = ::ui::Button::new("word-page-border-width", "Border weight")
            .debug_selector(|| "word-page-border-width".into())
            .reveal_on_focus(&self.tab.inspector_scroll)
            .enabled(self.enabled)
            .outline()
            .w_full()
            .h(px(32.))
            .px(px(8.))
            .gap(px(6.))
            .text_size(px(12.))
            .child(::ui::icon("scale", 15.).text_color(c.muted))
            .child(div().flex_1().child(format!("{width} pt")))
            .child(::ui::icon("chevron-down", 12.))
            .choice_menu(move |menu, _, _| {
                let mut menu = menu.accessibility_label("Border weight");
                for &value in widths {
                    let entity = entity.clone();
                    menu = menu.item(
                        PopupMenuItem::new(format!("{value} pt"))
                            .checked((width - value).abs() < 0.01)
                            .on_click(move |_, w, cx| {
                                _ = entity.update(cx, |editor, cx| {
                                    editor.edit_page_border(id, BorderEdit::Width(value), w, cx)
                                });
                            }),
                    );
                }
                menu
            });
        row()
            .gap(px(6.))
            .child(heading("Weight", c).w(px(52.)))
            .child(div().flex_1().min_w_0().child(picker))
    }

    fn edge(
        &self,
        key: &'static str,
        label: impl Into<SharedString>,
        symbol: &str,
        selected: bool,
        edit: BorderEdit,
    ) -> ::ui::Button {
        let label = label.into();
        self.control(key, label.clone(), selected, edit)
            .tip(label)
            .child(::ui::icon(symbol, 19.))
    }

    fn control(
        &self,
        key: &'static str,
        label: impl Into<SharedString>,
        selected: bool,
        edit: BorderEdit,
    ) -> ::ui::Button {
        let id = self.id;
        ::ui::action_button(
            SharedString::from(format!("word-page-border-{key}")),
            label,
            self.cx
                .listener(move |editor, _, w, cx| editor.edit_page_border(id, edit, w, cx)),
        )
        .debug_selector(move || format!("word-page-border-{key}"))
        .reveal_on_focus(&self.tab.inspector_scroll)
        .enabled(self.enabled)
        .selected(selected)
        .min_w_0()
        .flex_1()
        .h(px(32.))
    }
}

const STYLES: [(BorderStyle, &str); 25] = [
    (BorderStyle::Single, "Single"),
    (BorderStyle::Thick, "Thick"),
    (BorderStyle::Double, "Double"),
    (BorderStyle::Triple, "Triple"),
    (BorderStyle::Dotted, "Dotted"),
    (BorderStyle::DashSmallGap, "Dash, small gap"),
    (BorderStyle::Dashed, "Dash, large gap"),
    (BorderStyle::DotDash, "Dash dot"),
    (BorderStyle::DotDotDash, "Dash dot dot"),
    (BorderStyle::DashDotStroked, "Dash dot stroked"),
    (BorderStyle::ThinThickSmallGap, "Thin thick, small gap"),
    (BorderStyle::ThickThinSmallGap, "Thick thin, small gap"),
    (
        BorderStyle::ThinThickThinSmallGap,
        "Thin thick thin, small gap",
    ),
    (BorderStyle::Wave, "Wave"),
    (BorderStyle::DoubleWave, "Double wave"),
    (BorderStyle::ThinThickMediumGap, "Thin thick, medium gap"),
    (BorderStyle::ThickThinMediumGap, "Thick thin, medium gap"),
    (
        BorderStyle::ThinThickThinMediumGap,
        "Thin thick thin, medium gap",
    ),
    (BorderStyle::ThreeDEmboss, "3D emboss"),
    (BorderStyle::ThreeDEngrave, "3D engrave"),
    (BorderStyle::ThinThickLargeGap, "Thin thick, large gap"),
    (BorderStyle::ThickThinLargeGap, "Thick thin, large gap"),
    (
        BorderStyle::ThinThickThinLargeGap,
        "Thin thick thin, large gap",
    ),
    (BorderStyle::Inset, "Inset"),
    (BorderStyle::Outset, "Outset"),
];

const WIDTHS: &[f32] = &[0.25, 0.5, 0.75, 1., 1.5, 2.25, 3., 4.5, 6.];

fn heading(label: impl Into<SharedString>, c: Colors) -> Div {
    div()
        .text_size(px(12.))
        .text_color(c.muted)
        .child(label.into())
}

fn border_preview(draft: Preset, background: Option<Rgb>, c: Colors) -> Div {
    div()
        .debug_selector(|| "word-page-border-preview".into())
        .w(px(78.))
        .h(px(104.))
        .flex_none()
        .border_1()
        .border_color(c.line)
        .bg(background.map_or(rgb(0xffffff), ink))
        .child(
            gpui::canvas(
                |_, _, _| (),
                move |b, _, w, _| {
                    let bounds = [
                        f32::from(b.left()) + 10.,
                        f32::from(b.top()) + 10.,
                        f32::from(b.right()) - 10.,
                        f32::from(b.bottom()) - 10.,
                    ];
                    let artwork = std::array::from_fn(|i| {
                        let edge = draft.sides[i]?;
                        let art = draft.artwork[i]?;
                        Some(page_art::Edge {
                            art,
                            width: (edge.metrics.width * 0.5).clamp(4., 12.),
                            color: edge.color,
                        })
                    });
                    page_art::paint(bounds, artwork, |path, color| paint_art(w, path, color));
                    let sides = std::array::from_fn(|i| {
                        let side = draft.sides[i].filter(|_| artwork[i].is_none());
                        side.map(|mut border| {
                            border.metrics.width = border.metrics.width.clamp(0.75, 3.5);
                            border
                        })
                    });
                    paint_preview(w, bounds, sides);
                },
            )
            .size_full(),
        )
}

fn stroke_sample(style: BorderStyle, color: Rgba) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, w, _| {
            let y = f32::from(bounds.center().y);
            let border = Border {
                style,
                color: Some(unpack(u32::from(color) >> 8)),
                ..Border::single(1.75)
            };
            paint_preview(
                w,
                [bounds.left().into(), y, bounds.right().into(), y],
                [Some(border), None, None, None],
            );
        },
    )
    .w(px(28.))
    .h(px(16.))
}

fn paint_art(window: &mut Window, segments: Vec<PathSeg>, color: Rgb) {
    let mut path = PathBuilder::fill();
    add_segments(&mut path, segments);
    if let Ok(path) = path.build() {
        window.paint_path(path, ink(color));
    }
}

fn paint_preview(window: &mut Window, bounds: [f32; 4], sides: [Option<Border>; 4]) {
    let uniform = sides.iter().all(|edge| *edge == sides[0])
        && sides[0].is_some_and(|pen| {
            !matches!(
                pen.style,
                BorderStyle::Inset
                    | BorderStyle::Outset
                    | BorderStyle::ThreeDEmboss
                    | BorderStyle::ThreeDEngrave
            )
        });
    page_border::lines(bounds, sides, |side, from, to, border| {
        let width = border.metrics.width;
        let length = (to.0 - from.0).hypot(to.1 - from.1);
        if length <= 0. {
            return;
        }
        let color = ink(border.color.unwrap_or(Rgb::BLACK));
        if uniform && border.style == BorderStyle::Single {
            // Paint one closed outline per rail so no corner gets stroked twice.
            if side == 0 {
                let inset = from.1 - bounds[1] - width / 2.;
                let rect = Bounds::from_corners(
                    point(px(bounds[0] + inset), px(bounds[1] + inset)),
                    point(px(bounds[2] - inset), px(bounds[3] - inset)),
                );
                window.paint_quad(gpui::quad(
                    rect,
                    px(0.),
                    gpui::transparent_black(),
                    px(width),
                    color,
                    gpui::BorderStyle::Solid,
                ));
            }
            return;
        }
        let wave = border.style == BorderStyle::Wave;
        let weight = match border.style {
            BorderStyle::DashDotStroked => width * 0.65,
            BorderStyle::Wave => width * 0.8,
            _ => width,
        };
        let mut path = PathBuilder::stroke(px(weight));
        if wave || border.style == BorderStyle::DashDotStroked {
            let segments = if wave {
                if let gpui::PathStyle::Stroke(options) = &mut path.style {
                    options.line_cap = gpui::LineCap::Round;
                }
                page_border::wave_path(from, to, width)
            } else {
                page_border::striped_path(from, to, width)
            };
            add_segments(&mut path, segments);
        } else {
            if let Some(dashes) = page_border::stroke(border.style).dash_lengths(width, length) {
                let lengths: Vec<_> = dashes.into_iter().map(px).collect();
                path = path.dash_array(&lengths);
            }
            path.move_to(point(px(from.0), px(from.1)));
            path.line_to(point(px(to.0), px(to.1)));
        }
        if let Ok(path) = path.build() {
            window.paint_path(path, color);
        }
    });
}

fn add_segments(path: &mut PathBuilder, segments: Vec<PathSeg>) {
    for seg in segments {
        match seg {
            PathSeg::Move(a, b) => path.move_to(point(px(a), px(b))),
            PathSeg::Line(a, b) => path.line_to(point(px(a), px(b))),
            PathSeg::Cubic(a, b, c, d, x, y) => path.cubic_bezier_to(
                point(px(x), px(y)),
                point(px(a), px(b)),
                point(px(c), px(d)),
            ),
            PathSeg::Close => path.close(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Preset, Scope, inferred_scope, scope_parameters};
    use skaf_docs::doc::{
        props::{Border, Borders},
        section::{PageBorderArt, SectionProps},
    };

    #[test]
    fn inferred_scope_detects_uniform_multi_section_borders() {
        let with_border = SectionProps {
            page_borders: Some(Borders::box_(Border::single(1.))),
            ..Default::default()
        };
        let plain = SectionProps::default();

        assert_eq!(inferred_scope(&[&with_border], 0), Scope::Section);
        assert_eq!(inferred_scope(&[&plain, &plain], 0), Scope::Section);
        assert_eq!(inferred_scope(&[&with_border, &plain], 0), Scope::Section);
        assert_eq!(
            inferred_scope(&[&with_border, &with_border], 0),
            Scope::Document
        );
    }

    #[test]
    fn scope_parameters_apply_current_border_and_clear_others_on_section_scope() {
        let plain = Preset::from_section(&SectionProps::default());
        assert!(scope_parameters(plain, Scope::Document, true).is_none());

        let mut section = SectionProps {
            page_borders: Some(Borders::box_(Border::single(1.5))),
            ..Default::default()
        };
        let line = Preset::from_section(&section);
        assert!(scope_parameters(line, Scope::Document, false).is_none());

        let doc_params = scope_parameters(line, Scope::Document, true).expect("document params");
        assert_eq!(doc_params["applyTo"], "document");
        assert_eq!(doc_params["replaceArt"], true);
        assert!(doc_params.get("clearOthers").is_none());

        let sec_params = scope_parameters(line, Scope::Section, true).expect("section params");
        assert_eq!(sec_params["applyTo"], "section");
        assert_eq!(sec_params["clearOthers"], true);
        assert_eq!(sec_params["replaceArt"], true);

        let art = PageBorderArt::from_ooxml("birdsFlight").expect("art");
        for effect in &mut section.page_border_settings.effects {
            effect.art = Some(art);
        }
        let decorative = Preset::from_section(&section);
        let art_params =
            scope_parameters(decorative, Scope::Section, true).expect("decorative params");
        assert_eq!(art_params["art"], "birdsFlight");
        assert_eq!(art_params["clearOthers"], true);
        assert!(art_params.get("replaceArt").is_none());
    }
}
