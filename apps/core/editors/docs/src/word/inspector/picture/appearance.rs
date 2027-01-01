//! Editable border, corner and shadow settings for a selected picture.
use super::*;
use crate::word::{WordId, inspector::formatting::word_choice_button};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use skaf_docs::picture_appearance::{Appearance, Corner, REMOVE_BORDER, Shadow};

const COMMAND: &str = "picture.appearance";

#[derive(Clone, Copy)]
enum Field {
    BorderColor,
    BorderWidth,
    Radius,
    Shadow(ShadowKind, ShadowField),
}

#[derive(Clone, Copy)]
enum ShadowKind {
    Inner,
    Outer,
}

#[derive(Clone, Copy)]
enum ShadowField {
    Color,
    Opacity,
    X,
    Y,
    Blur,
}

impl ShadowKind {
    fn get(self, settings: &Appearance) -> &Shadow {
        match self {
            Self::Inner => &settings.inner,
            Self::Outer => &settings.outer,
        }
    }

    fn get_mut(self, settings: &mut Appearance) -> &mut Shadow {
        match self {
            Self::Inner => &mut settings.inner,
            Self::Outer => &mut settings.outer,
        }
    }
}

const FIELDS: [(&str, &str, Field); 13] = [
    (
        "word-picture-border-color",
        "Border color",
        Field::BorderColor,
    ),
    (
        "word-picture-border-width",
        "Border width",
        Field::BorderWidth,
    ),
    ("word-picture-corner-radius", "Radius", Field::Radius),
    (
        "word-picture-inner-shadow-color",
        "Color",
        Field::Shadow(ShadowKind::Inner, ShadowField::Color),
    ),
    (
        "word-picture-inner-shadow-opacity",
        "Opacity",
        Field::Shadow(ShadowKind::Inner, ShadowField::Opacity),
    ),
    (
        "word-picture-inner-shadow-x",
        "X offset",
        Field::Shadow(ShadowKind::Inner, ShadowField::X),
    ),
    (
        "word-picture-inner-shadow-y",
        "Y offset",
        Field::Shadow(ShadowKind::Inner, ShadowField::Y),
    ),
    (
        "word-picture-inner-shadow-blur",
        "Blur",
        Field::Shadow(ShadowKind::Inner, ShadowField::Blur),
    ),
    (
        "word-picture-outer-shadow-color",
        "Color",
        Field::Shadow(ShadowKind::Outer, ShadowField::Color),
    ),
    (
        "word-picture-outer-shadow-opacity",
        "Opacity",
        Field::Shadow(ShadowKind::Outer, ShadowField::Opacity),
    ),
    (
        "word-picture-outer-shadow-x",
        "X offset",
        Field::Shadow(ShadowKind::Outer, ShadowField::X),
    ),
    (
        "word-picture-outer-shadow-y",
        "Y offset",
        Field::Shadow(ShadowKind::Outer, ShadowField::Y),
    ),
    (
        "word-picture-outer-shadow-blur",
        "Blur",
        Field::Shadow(ShadowKind::Outer, ShadowField::Blur),
    ),
];

fn color_value(color: [u8; 3]) -> u32 {
    u32::from_be_bytes([0, color[0], color[1], color[2]])
}

impl Field {
    fn color(self, settings: &Appearance) -> Option<[u8; 3]> {
        match self {
            Self::BorderColor => Some(settings.border_color),
            Self::Shadow(kind, ShadowField::Color) => Some(kind.get(settings).color),
            _ => None,
        }
    }

    fn text(self, settings: &Appearance) -> String {
        let value: i32 = match self {
            Self::BorderColor => return format!("#{:06X}", color_value(settings.border_color)),
            Self::BorderWidth => settings.border_width.into(),
            Self::Radius => settings.radius.into(),
            Self::Shadow(kind, field) => {
                let shadow = kind.get(settings);
                match field {
                    ShadowField::Color => return format!("#{:06X}", color_value(shadow.color)),
                    ShadowField::Opacity => shadow.opacity.into(),
                    ShadowField::X => shadow.x.into(),
                    ShadowField::Y => shadow.y.into(),
                    ShadowField::Blur => shadow.blur.into(),
                }
            }
        };
        value.to_string()
    }

    fn parse(self, text: &str, settings: &Appearance) -> Option<Appearance> {
        let mut next = *settings;
        let int = |min, max| {
            let value = text.trim().parse::<i16>().ok()?;
            (min..=max).contains(&value).then_some(value)
        };
        let color = || {
            let [_, r, g, b] = ::ui::color::parse_hex(text)?.to_be_bytes();
            Some([r, g, b])
        };
        match self {
            Self::BorderColor => next.border_color = color()?,
            Self::BorderWidth => next.border_width = u16::try_from(int(0, 256)?).ok()?,
            Self::Radius => next.radius = u16::try_from(int(0, 256)?).ok()?,
            Self::Shadow(kind, field) => {
                let shadow = kind.get_mut(&mut next);
                match field {
                    ShadowField::Color => shadow.color = color()?,
                    ShadowField::Opacity => shadow.opacity = u8::try_from(int(0, 100)?).ok()?,
                    ShadowField::X => shadow.x = int(-256, 256)?,
                    ShadowField::Y => shadow.y = int(-256, 256)?,
                    ShadowField::Blur => shadow.blur = u16::try_from(int(0, 256)?).ok()?,
                }
            }
        }
        Some(next)
    }

    fn numeric_spec(self) -> Option<(&'static str, i16, i16)> {
        match self {
            Self::BorderColor | Self::Shadow(_, ShadowField::Color) => None,
            Self::Shadow(_, ShadowField::Opacity) => Some(("%", 0, 100)),
            Self::Shadow(_, ShadowField::X | ShadowField::Y) => Some(("px", -256, 256)),
            _ => Some(("px", 0, 256)),
        }
    }

    fn accessible_label(self, label: &str) -> String {
        match self {
            Self::Shadow(ShadowKind::Inner, _) => format!("Inner shadow {}", label.to_lowercase()),
            Self::Shadow(ShadowKind::Outer, _) => format!("Outer shadow {}", label.to_lowercase()),
            _ => label.to_owned(),
        }
    }

    fn error(self) -> &'static str {
        match self {
            Self::BorderColor | Self::Shadow(_, ShadowField::Color) => {
                "Enter a color like #175AC7."
            }
            Self::Shadow(_, ShadowField::Opacity) => "Enter an opacity from 0 to 100 percent.",
            Self::Shadow(_, ShadowField::X | ShadowField::Y) => {
                "Enter an offset from −256 to 256 px."
            }
            _ => "Enter a whole number from 0 to 256 px.",
        }
    }
}

pub(super) struct Inputs {
    settings: Appearance,
    fields: [Entity<InputState>; FIELDS.len()],
}

fn current(tab: &WordTab) -> Option<&Inputs> {
    let form = tab.picture.inputs.as_ref()?;
    (tab.picture.view == PictureView::Adjustments
        && tab.inspector
        && tab.panel == Picture
        && tab.session.rev() == form.revision
        && skaf_docs::object_selection(&tab.session).is_some_and(|(pos, _)| pos == form.pos))
    .then_some(())?;
    form.appearance.as_ref()
}

impl Inputs {
    pub(super) fn focused_field(&self, w: &Window, cx: &App) -> Option<usize> {
        self.fields
            .iter()
            .position(|field| field.focus_handle(cx).is_focused(w))
    }

    pub(super) fn focus_field(&self, index: usize, w: &mut Window, cx: &mut App) {
        w.focus(&self.fields[index].focus_handle(cx), cx);
    }

    pub(super) fn new<Editor: crate::Host>(
        settings: Appearance,
        w: &mut Window,
        cx: &mut Context<Editor>,
    ) -> Self {
        let fields = std::array::from_fn(|i| {
            let (_, _, property) = FIELDS[i];
            let initial = property.text(&settings);
            let field = cx.new(|cx| InputState::new(w, cx).default_value(initial));
            cx.subscribe_in(&field, w, move |editor, field, event, w, cx| {
                let Some(form) = editor.word().and_then(current) else {
                    return;
                };
                if field != &form.fields[i] || !editor.word_command_enabled(COMMAND) {
                    return;
                }
                match event {
                    InputEvent::Focus => field.update(cx, |input, cx| input.select_all(w, cx)),
                    InputEvent::PressEnter { .. } | InputEvent::Blur => {
                        let enter = matches!(event, InputEvent::PressEnter { .. });
                        let original = property.text(&form.settings);
                        let input = field.read(cx).value();
                        if input.as_str() == original {
                            if enter {
                                w.focus(editor.focus(), cx);
                            }
                        } else if let Some(next) = property.parse(input.as_str(), &form.settings) {
                            editor.apply_word(COMMAND, json!(next), enter, w, cx);
                        } else {
                            field.update(cx, |input, cx| input.set_value(original, w, cx));
                            editor.message(property.error(), cx);
                        }
                        cx.notify();
                    }
                    _ => {}
                }
            })
            .detach();
            field
        });
        Self { settings, fields }
    }

    pub(super) fn sync<Editor: crate::Host>(
        &mut self,
        settings: Appearance,
        w: &mut Window,
        cx: &mut Context<Editor>,
    ) {
        if self.settings == settings {
            return;
        }
        for ((_, _, property), field) in FIELDS.iter().zip(&self.fields) {
            let next = property.text(&settings);
            if next != property.text(&self.settings) && field.read(cx).value().as_str() != next {
                field.update(cx, |input, cx| input.set_value(next, w, cx));
            }
        }
        self.settings = settings;
    }
}

fn settings_for<Editor: crate::Host>(
    editor: &Editor,
    tab_id: Option<WordId>,
    selection: &Pos,
) -> Option<Appearance> {
    let tab = editor.word()?;
    if editor.active_word() != tab_id
        || tab.picture.view != PictureView::Adjustments
        || !tab.inspector
        || tab.panel != Picture
        || !tab.command_enabled(COMMAND)
        || skaf_docs::object_selection(&tab.session).is_none_or(|(pos, _)| pos != *selection)
    {
        return None;
    }
    Some(tab.picture_look()?.appearance())
}

pub(super) fn controls<Editor: crate::Host>(
    editor: &Editor,
    tab: &WordTab,
    c: Colors,
    cx: &Context<Editor>,
) -> Div {
    let Some(picture) = tab.picture.inputs.as_ref() else {
        return div();
    };
    let Some(form) = picture.appearance.as_ref() else {
        return div();
    };
    let enabled = tab.command_enabled(COMMAND);
    let field_at = |index: usize| {
        let (id, label, property) = FIELDS[index];
        let state = &form.fields[index];
        let invalid = property
            .parse(state.read(cx).value().as_str(), &form.settings)
            .is_none();
        let swatch = property.color(&form.settings);
        let input = if let Some((unit, min, max)) = property.numeric_spec() {
            let state_for_step = state.clone();
            ::ui::NumberControl::new(state, property.accessible_label(label), unit)
                .invalid(invalid)
                .enabled(enabled)
                .height(px(32.))
                .on_step(cx.listener(move |editor, direction: &f64, w, cx| {
                    let Some(form) = editor.word().and_then(current) else {
                        return;
                    };
                    if state_for_step != form.fields[index] || !editor.word_command_enabled(COMMAND)
                    {
                        return;
                    }
                    let current = state_for_step.read(cx).value();
                    let value = current
                        .trim()
                        .parse::<i16>()
                        .ok()
                        .or_else(|| property.text(&form.settings).parse().ok())
                        .unwrap_or(0);
                    let next = value.saturating_add(*direction as i16).clamp(min, max);
                    if let Some(next) = property.parse(&next.to_string(), &form.settings) {
                        editor.apply_word(COMMAND, json!(next), false, w, cx);
                    }
                }))
                .build()
        } else {
            field(state, invalid, |input| {
                input_height(
                    input
                        .aria_label(property.accessible_label(label))
                        .disabled(!enabled)
                        .when_some(swatch, |input, color| {
                            input.prefix(::ui::inspector::color_swatch(color_value(color), c))
                        }),
                    px(32.),
                )
            })
        };
        column(label, c).child(input.debug_selector(move || id.into()))
    };
    let corner = form.settings.corner;
    let corner_label = match corner {
        Corner::Round => "Round",
        Corner::Squircle => "Squircle",
    };
    let selection = picture.pos.clone();
    let corner_selection = selection.clone();
    let tab_id = editor.active_word();
    let weak_editor = cx.weak_entity();
    let corner = word_choice_button("word-picture-corner-shape", "Corner shape", corner_label)
        .enabled(enabled)
        .choice_menu(move |mut menu, _, _| {
            menu = menu.accessibility_label("Corner shape");
            for (option, label) in [(Corner::Round, "Round"), (Corner::Squircle, "Squircle")] {
                let weak_editor = weak_editor.clone();
                let selection = corner_selection.clone();
                menu = menu.item(
                    PopupMenuItem::new(label)
                        .checked(option == corner)
                        .on_click(move |_, w, cx| {
                            _ = weak_editor.update(cx, |editor, cx| {
                                if let Some(mut settings) = settings_for(editor, tab_id, &selection)
                                {
                                    settings.corner = option;
                                    editor.apply_word(COMMAND, json!(settings), false, w, cx);
                                }
                            });
                        }),
                );
            }
            menu
        });
    let shadow = |kind: ShadowKind, id: &'static str, label: &'static str, first: usize| {
        let checked = kind.get(&form.settings).enabled;
        let selection = selection.clone();
        col()
            .gap(px(4.))
            .child(
                div().px(px(6.)).child(
                    ::ui::Checkbox::new(
                        id,
                        label,
                        checked,
                        cx.listener(move |editor, value: &bool, w, cx| {
                            if let Some(mut next) = settings_for(editor, tab_id, &selection) {
                                kind.get_mut(&mut next).enabled = *value;
                                editor.apply_word(COMMAND, json!(next), false, w, cx);
                            }
                        }),
                    )
                    .enabled(enabled)
                    .h(px(32.))
                    .w_full(),
                ),
            )
            .when(checked, |group| {
                group
                    .child(pair(field_at(first), field_at(first + 1)))
                    .child(pair(field_at(first + 2), field_at(first + 3)))
                    .child(pair(field_at(first + 4), div()))
            })
    };

    col()
        .gap(px(4.))
        .child(pair(field_at(0), field_at(1)))
        .when(
            tab.picture_look().is_some_and(|look| look.has_border()),
            |controls| {
                controls.child(
                    div().px(px(6.)).child(
                        editor
                            .word_tool("Remove border", REMOVE_BORDER, json!({}), cx)
                            .debug_selector(|| "word-picture-remove-border".into()),
                    ),
                )
            },
        )
        .child(pair(
            column("Corner shape", c).child(div().p(px(6.)).child(corner)),
            field_at(2),
        ))
        .child(shadow(
            ShadowKind::Outer,
            "word-picture-outer-shadow",
            "Outer shadow",
            8,
        ))
        .child(shadow(
            ShadowKind::Inner,
            "word-picture-inner-shadow",
            "Inner shadow",
            3,
        ))
}

fn column(label: &'static str, c: Colors) -> Div {
    col().min_w_0().child(
        div()
            .px(px(6.))
            .text_size(px(12.))
            .text_color(c.muted)
            .child(label),
    )
}

fn pair(left: Div, right: Div) -> Div {
    row()
        .items_start()
        .child(left.min_w_0().flex_1())
        .child(right.min_w_0().flex_1())
}
