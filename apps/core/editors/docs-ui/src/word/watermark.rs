use super::*;
use ::ui::surface::SurfaceExt as _;
use ::ui::{NumberControl, action_button, field, input_height};
use gpui_component::popover::Popover;
use serde_json::json;
use skaf_docs::doc::props::Rgb;
use skaf_docs::{
    doc::Watermark,
    watermark::{PICTURE, REMOVE, TEXT, picture_options},
};

const PRESETS: [(&str, &str, bool); 6] = [
    ("Confidential", "CONFIDENTIAL", true),
    ("Draft", "DRAFT", true),
    ("Do Not Copy", "DO NOT COPY", true),
    ("Confidential", "CONFIDENTIAL", false),
    ("Draft", "DRAFT", false),
    ("Do Not Copy", "DO NOT COPY", false),
];

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Mode {
    #[default]
    Text,
    Picture,
}

#[derive(Default)]
pub(super) struct State {
    form: Option<Form>,
    collapsed: std::collections::HashSet<&'static str>,
}

#[derive(Clone, Copy)]
enum ExistingPicture {
    Missing,
    Present,
}

enum PictureSource {
    Existing(ExistingPicture),
    Replacement {
        previous: ExistingPicture,
        path: PathBuf,
    },
}

impl PictureSource {
    fn existing(&self) -> ExistingPicture {
        match self {
            Self::Existing(existing)
            | Self::Replacement {
                previous: existing, ..
            } => *existing,
        }
    }

    fn has_current(&self) -> bool {
        matches!(self.existing(), ExistingPicture::Present)
    }

    fn path(&self) -> Option<&PathBuf> {
        match self {
            Self::Replacement { path, .. } => Some(path),
            Self::Existing(_) => None,
        }
    }

    fn available(&self) -> bool {
        self.has_current() || self.path().is_some()
    }
}

enum PictureChoice {
    Ready(PictureSource),
    Choosing {
        source: PictureSource,
        request: Rc<()>,
    },
}

impl PictureChoice {
    fn source(&self) -> &PictureSource {
        match self {
            Self::Ready(source) | Self::Choosing { source, .. } => source,
        }
    }

    fn begin(&mut self) -> Rc<()> {
        let source = self.take_source();
        let request = Rc::new(());
        *self = Self::Choosing {
            source,
            request: request.clone(),
        };
        request
    }

    fn take_source(&mut self) -> PictureSource {
        match std::mem::replace(
            self,
            Self::Ready(PictureSource::Existing(ExistingPicture::Missing)),
        ) {
            Self::Ready(source) | Self::Choosing { source, .. } => source,
        }
    }

    fn finish(&mut self, expected: &Rc<()>, replacement: Option<PathBuf>) -> bool {
        if !matches!(self, Self::Choosing { request, .. } if Rc::ptr_eq(request, expected)) {
            return false;
        }
        let source = self.take_source();
        *self = Self::Ready(match replacement {
            Some(path) => PictureSource::Replacement {
                previous: source.existing(),
                path,
            },
            None => source,
        });
        true
    }

    fn cancel(&mut self) {
        *self = Self::Ready(self.take_source());
    }
}

struct Form {
    picker: Option<fonts::Picker>,
    palette: bool,
    revision: u64,
    mode: Mode,
    text: Entity<InputState>,
    font: Entity<InputState>,
    size: Entity<InputState>,
    color: Entity<InputState>,
    diagonal: bool,
    semitransparent: bool,
    picture: PictureChoice,
    scale: Entity<InputState>,
    washout: bool,
    transparency: Entity<InputState>,
}

pub(in crate::word) trait WordWatermarkExt: crate::Host {
    fn sync_watermark_inputs(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.word_mut() else { return };
        if tab.panel != DocsPanel::Watermark {
            if let Some(form) = &mut tab.watermark.form {
                form.picker = None;
                form.picture.cancel();
            }
            return;
        }
        let revision = tab.session.rev();
        if tab
            .watermark
            .form
            .as_ref()
            .is_some_and(|form| form.revision == revision)
        {
            return;
        }
        let doc = &tab.session.doc;
        let text = doc
            .settings
            .watermark
            .clone()
            .unwrap_or_else(Watermark::default);
        let picture = picture_options(doc);
        let mut input = |value: String| {
            let field = cx.new(|cx| InputState::new(w, cx).default_value(value));
            cx.subscribe(&field, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            })
            .detach();
            field
        };
        tab.watermark.form = Some(Form {
            picker: None,
            palette: false,
            revision,
            mode: if picture.is_some() {
                Mode::Picture
            } else {
                Mode::Text
            },
            text: input(text.typography.text),
            font: input(text.typography.font),
            size: input(
                text.placement
                    .size
                    .map_or_else(|| "Auto".into(), |[_, size]| size.to_string()),
            ),
            color: input(format!("#{}", text.ink.color.hex())),
            diagonal: text.placement.diagonal,
            semitransparent: text.ink.semitransparent,
            picture: PictureChoice::Ready(PictureSource::Existing(if picture.is_some() {
                ExistingPicture::Present
            } else {
                ExistingPicture::Missing
            })),
            scale: input(
                picture
                    .as_ref()
                    .and_then(|picture| picture.scale)
                    .map_or_else(|| "Auto".into(), scale_label),
            ),
            transparency: input(picture.as_ref().map_or(0., |p| p.transparency).to_string()),
            washout: picture.is_none_or(|picture| picture.washout),
        });
    }

    fn word_watermark_panel(&self, cx: &Context<Self>) -> Div {
        let Some(tab) = self.word() else { return div() };
        let Some(form) = &tab.watermark.form else {
            return div();
        };
        let c = self.colors();
        let section = |key: &'static str, title: &'static str, body: Div| {
            let expanded = !tab.watermark.collapsed.contains(key);
            let header = action_button(
                key,
                title,
                cx.listener(move |editor, _, _, cx| {
                    if let Some(tab) = editor.word_mut() {
                        if !tab.watermark.collapsed.remove(key) {
                            tab.watermark.collapsed.insert(key);
                        }
                        cx.notify();
                    }
                }),
            )
            .debug_selector(move || key.into())
            .reveal_on_focus(&tab.inspector_scroll);
            inspector::property_section(header, title, expanded, body.px(px(6.)))
        };
        let controls = crate::ui::section_list().text_size(px(13.));
        match form.mode {
            Mode::Text => {
                let enabled = tab.command_enabled(TEXT);
                let character = col()
                    .gap(px(6.))
                    .child(caption("Text", c))
                    .child(text_field(
                        "word-watermark-text",
                        "Watermark text",
                        &form.text,
                        enabled,
                        form.text.read(cx).value().trim().is_empty(),
                    ))
                    .child(caption("Font family", c))
                    .child(
                        ::ui::ComboControl::new(
                            "word-watermark-font",
                            &form.font,
                            "Font family",
                            self.watermark_fonts(form, enabled, c, cx),
                        )
                        .invalid(form.font.read(cx).value().trim().is_empty())
                        .enabled(enabled)
                        .open(form.picker.is_some())
                        .build()
                        .m(px(-::ui::FIELD_GUTTER)),
                    )
                    .child(number_field(
                        "word-watermark-size",
                        &form.size,
                        "Size",
                        "pt",
                        enabled,
                        c,
                        (8., 200., 36.),
                    ));
                let color = Rgb::parse(&form.color.read(cx).value());
                let appearance = col()
                    .gap(px(6.))
                    .child(
                        row()
                            .gap(px(6.))
                            .child(caption("Color", c).flex_1())
                            .child(
                                action_button(
                                    "word-watermark-swatch",
                                    "Choose watermark color",
                                    cx.listener(|editor, _, _, cx| {
                                        if let Some(form) = editor.watermark_form() {
                                            form.palette = !form.palette;
                                            cx.notify();
                                        }
                                    }),
                                )
                                .enabled(enabled)
                                .tip("Choose watermark color")
                                .expanded(form.palette)
                                .size(px(32.))
                                .child(
                                    div().size(px(21.)).squircle_frame(
                                        px(4.),
                                        color.map_or(c.bg, font_color::ink),
                                        c.fg.alpha(0.25),
                                    ),
                                ),
                            )
                            .child(div().w(px(108.)).child(text_field(
                                "word-watermark-color",
                                "Hex color",
                                &form.color,
                                enabled,
                                color.is_none(),
                            ))),
                    )
                    .when(enabled && form.palette, |body| {
                        body.child(self.watermark_colors(form, color, cx))
                    })
                    .child(
                        row().gap(px(6.)).children(
                            [
                                ("word-watermark-diagonal", "Diagonal", true),
                                ("word-watermark-horizontal", "Horizontal", false),
                            ]
                            .map(|(id, label, diagonal)| {
                                let selected = form.diagonal == diagonal;
                                action_button(
                                    id,
                                    label,
                                    cx.listener(move |editor, _, _, cx| {
                                        if let Some(form) = editor.watermark_form() {
                                            form.diagonal = diagonal;
                                            cx.notify();
                                        }
                                    }),
                                )
                                .outline()
                                .enabled(enabled)
                                .selected(selected)
                                .when(selected, |b| {
                                    b.child(::ui::surface::outline(
                                        ::ui::surface::CONTROL,
                                        px(1.),
                                        c.fg,
                                    ))
                                })
                                .flex_1()
                                .min_w_0()
                                .h(px(32.))
                                .gap(px(5.))
                                .text_size(px(12.))
                                .child(direction_icon(diagonal))
                                .child(label)
                            }),
                        ),
                    )
                    .child(toggle(
                        "word-watermark-transparency",
                        "Semitransparent",
                        form.semitransparent,
                        enabled,
                        |form, value| form.semitransparent = value,
                        cx,
                    ));
                controls
                    .child(section("word-watermark-character", "Character", character))
                    .child(section(
                        "word-watermark-appearance",
                        "Appearance",
                        appearance,
                    ))
                    .child(section(
                        "word-watermark-presets",
                        "Quick presets",
                        self.watermark_presets(tab, c, cx),
                    ))
            }
            Mode::Picture => {
                let enabled = tab.command_enabled(PICTURE);
                let name = form.picture.source().path()
                    .map(|path| Self::name(path))
                    .unwrap_or_else(|| {
                        if form.picture.source().has_current() {
                            "Current picture".into()
                        } else {
                            "No picture selected".into()
                        }
                    });
                let label = if form.picture.source().available() {
                    "Replace picture"
                } else {
                    "Choose picture"
                };
                let picture = col()
                    .gap(px(6.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(c.muted)
                            .truncate()
                            .child(name),
                    )
                    .child(
                        action_button(
                            "word-watermark-choose",
                            label,
                            cx.listener(|editor, _, w, cx| editor.choose_watermark_picture(w, cx)),
                        )
                        .enabled(enabled)
                        .outline()
                        .h(px(32.))
                        .gap(px(6.))
                        .child(::ui::icon("image", 16.))
                        .child(label),
                    );
                let appearance = col()
                    .gap(px(6.))
                    .child(number_field(
                        "word-watermark-scale",
                        &form.scale,
                        "Scale",
                        "%",
                        enabled,
                        c,
                        (1., 500., 100.),
                    ))
                    .child(number_field(
                        "word-watermark-picture-transparency",
                        &form.transparency,
                        "Transparency",
                        "%",
                        enabled,
                        c,
                        (0., 100., 0.),
                    ))
                    .child(toggle(
                        "word-watermark-washout",
                        "Washout",
                        form.washout,
                        enabled,
                        |form, value| form.washout = value,
                        cx,
                    ));
                controls
                    .child(section("word-watermark-picture", "Picture", picture))
                    .child(section(
                        "word-watermark-picture-appearance",
                        "Appearance",
                        appearance,
                    ))
            }
        }
    }

    fn watermark_footer(&self, cx: &Context<Self>) -> Div {
        let Some(tab) = self.word() else { return div() };
        let Some(form) = tab.watermark.form.as_ref() else {
            return div();
        };
        let c = self.colors();
        let issue = form.params(cx).err();
        let ready = match form.mode {
            Mode::Text => tab.command_enabled(TEXT),
            Mode::Picture => {
                tab.command_enabled(PICTURE) && (form.picture.source().available())
            }
        };
        let remove = tab.command_enabled(REMOVE)
            && (tab.session.doc.settings.watermark.is_some() || form.picture.source().has_current());
        col()
            .flex_none()
            .px(px(15.))
            .py(px(10.))
            .gap(px(6.))
            .when_some(issue, |footer, message| {
                footer.child(
                    div()
                        .debug_selector(|| "word-watermark-error".into())
                        .text_size(px(12.))
                        .text_color(c.danger)
                        .child(message),
                )
            })
            .child(
                row()
                    .gap(px(6.))
                    .child(
                        action_button(
                            "word-watermark-apply",
                            "Apply watermark",
                            cx.listener(|editor, _, w, cx| editor.apply_watermark(w, cx)),
                        )
                        .primary()
                        .enabled(ready && issue.is_none())
                        .h(px(32.))
                        .flex_1()
                        .min_w_0()
                        .child("Apply watermark"),
                    )
                    .child(
                        action_button(
                            "word-watermark-remove",
                            "Remove watermark",
                            cx.listener(|editor, _, w, cx| {
                                if editor.word().is_some_and(|tab| {
                                    tab.panel == DocsPanel::Watermark && tab.command_enabled(REMOVE)
                                }) {
                                    editor.run_word(REMOVE, json!({}), w, cx);
                                }
                            }),
                        )
                        .enabled(remove)
                        .outline()
                        .tool_icon("trash", "Remove watermark"),
                    ),
            )
    }
}
impl<T: crate::Host> WordWatermarkExt for T {}

trait WordWatermarkLocal: crate::Host {
    fn watermark_presets(&self, tab: &WordTab, c: Colors, cx: &Context<Self>) -> Div {
        let active = tab.session.doc.settings.watermark.as_ref();
        let enabled = tab.command_enabled(TEXT);
        let preset = |index: usize| {
            let (label, text, diagonal) = PRESETS[index];
            let direction = if diagonal { "diagonal" } else { "horizontal" };
            let name = format!("Apply {label}, {direction}");
            let selected = active.is_some_and(|wm| {
                wm == &{
                    let mut mark = Watermark::default();
                    mark.typography.text = text.into();
                    mark.placement.diagonal = diagonal;
                    mark
                }
            });
            action_button(
                SharedString::from(format!("word-watermark-preset-{index}")),
                name.clone(),
                cx.listener(move |editor, _, w, cx| {
                    if editor.word().is_some_and(|tab| {
                        tab.panel == DocsPanel::Watermark && tab.command_enabled(TEXT)
                    }) {
                        editor.run_word(TEXT, json!({"text": text,"diagonal":diagonal}), w, cx);
                    }
                }),
            )
            .tip(name)
            .reveal_on_focus(&tab.inspector_scroll)
            .enabled(enabled)
            .selected(selected)
            .outline()
            .when(selected, |b| {
                b.child(::ui::surface::outline(::ui::surface::CONTROL, px(1.), c.fg))
            })
            .w(px(44.))
            .h(px(32.))
            .child(direction_icon(diagonal))
        };
        col()
            .gap(px(5.))
            .child(caption("Applies immediately to all pages", c))
            .children((0..3).map(|index| {
                row()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(12.))
                            .child(PRESETS[index].0),
                    )
                    .child(preset(index))
                    .child(preset(index + 3))
            }))
    }

    fn watermark_colors(&self, form: &Form, current: Option<Rgb>, cx: &Context<Self>) -> Div {
        row().justify_between().children(
            [
                ("Light gray", Rgb(192, 192, 192)),
                ("Gray", Rgb(128, 128, 128)),
                ("Black", Rgb(0, 0, 0)),
                ("Red", Rgb(185, 46, 46)),
                ("Blue", Rgb(37, 99, 206)),
                ("Green", Rgb(35, 125, 76)),
            ]
            .map(|(name, color)| {
                let input = form.color.clone();
                action_button(
                    (ElementId::from("word-watermark-color"), name),
                    name,
                    cx.listener(move |editor, _, w, cx| {
                        if let Some(form) = editor.watermark_form()
                            && form.color == input
                        {
                            form.palette = false;
                            input.update(cx, |field, cx| {
                                field.set_value(format!("#{}", color.hex()), w, cx)
                            });
                            cx.notify();
                        }
                    }),
                )
                .debug_selector(move || format!("word-watermark-color-{name}"))
                .tip(name)
                .size(px(32.))
                .color_option(
                    font_color::ink(color),
                    px(24.),
                    current == Some(color),
                )
            }),
        )
    }

    fn watermark_fonts(
        &self,
        form: &Form,
        enabled: bool,
        c: Colors,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let trigger = ::ui::ComboControl::trigger(
            "word-watermark-font-list",
            "Choose font family",
            enabled,
            c,
        )
        .expanded(form.picker.is_some());
        Popover::new("word-watermark-font-picker")
            .anchor(gpui::Anchor::TopRight)
            .trigger(trigger)
            .appearance(false)
            .open(form.picker.is_some())
            .on_open_change(cx.listener(|editor, open: &bool, w, cx| {
                let Some(form) = editor.watermark_form() else {
                    return;
                };
                if *open {
                    let current = form.font.read(cx).value().to_string();
                    let picker = fonts::new_picker(current, true, w, cx);
                    picker.focus_handle(cx).focus(w, cx);
                    cx.subscribe_in(&picker, w, |editor, list, name: &SharedString, w, cx| {
                        if let Some(form) = editor.watermark_form()
                            && form.picker.as_ref() == Some(list)
                        {
                            form.picker = None;
                            form.font
                                .update(cx, |field, cx| field.set_value(name.clone(), w, cx));
                            w.focus(editor.focus(), cx);
                            cx.notify();
                        }
                    })
                    .detach();
                    form.picker = Some(picker);
                } else {
                    form.picker = None;
                }
                cx.notify();
            }))
            .when_some(form.picker.as_ref(), |popup, picker| {
                popup
                    .track_focus(&picker.focus_handle(cx))
                    .child(fonts::panel(picker, None, cx))
            })
    }

    fn watermark_form(&mut self) -> Option<&mut Form> {
        let tab = self.word_mut()?;
        (tab.panel == DocsPanel::Watermark)
            .then_some(tab.watermark.form.as_mut())
            .flatten()
    }

    fn apply_watermark(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(form) = self.watermark_form()
            && let Ok((command, params)) = form.params(cx)
        {
            self.run_word(command, params, w, cx);
        }
    }

    fn choose_watermark_picture(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let active = self.active_word();
        let Some(form) = self.watermark_form() else {
            return;
        };
        let revision = form.revision;
        let request = form.picture.begin();
        let answer = Self::choose(
            w,
            cx,
            PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some("Choose a watermark picture".into()),
            },
            Some(crate::files::FileTypes::Images),
        );
        cx.spawn_in(w, async move |this, cx| {
            let result = answer.await;
            let _ = cx.update(|w, cx| {
                this.update(cx, |editor, cx| {
                    if editor.active_word() != active
                        || editor
                            .word()
                            .is_none_or(|tab| tab.session.rev() != revision)
                    {
                        return;
                    }
                    let Some(form) = editor.watermark_form() else {
                        return;
                    };
                    if form.mode != Mode::Picture {
                        return;
                    }
                    let (path, error) = match result {
                        Ok(paths) => (paths.and_then(|paths| paths.into_iter().next()), None),
                        Err(error) => (None, Some(error)),
                    };
                    if form.picture.finish(&request, path) {
                        if let Some(error) = error {
                            editor.error(error, w, cx);
                        }
                        cx.notify();
                    }
                })
            });
        })
        .detach();
    }
}
impl<T: crate::Host> WordWatermarkLocal for T {}

// Scale is recovered from the image width. Hide rounding noise from that
// conversion without rounding away intentionally precise percentages.
fn scale_label(scale: f32) -> String {
    let rounded = (scale * 1000.).round() / 1000.;
    if (rounded - scale).abs() <= 2. * f32::EPSILON * scale {
        rounded.to_string()
    } else {
        scale.to_string()
    }
}

fn number(
    input: &Entity<InputState>,
    min: f32,
    max: f32,
    hint: &'static str,
    cx: &App,
) -> Result<Option<f32>, &'static str> {
    let raw = input.read(cx).value();
    let value = raw.trim();
    if value.is_empty() || value.eq_ignore_ascii_case("auto") {
        return Ok(None);
    }
    value
        .parse::<f32>()
        .ok()
        .filter(|number| (min..=max).contains(number))
        .map(Some)
        .ok_or(hint)
}

impl Mode {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Text => "Text",
            Self::Picture => "Picture",
        }
    }
}

impl State {
    pub(super) fn mode(&self) -> Mode {
        self.form.as_ref().map_or(Mode::Text, |f| f.mode)
    }

    pub(super) fn tabs<Editor: crate::Host>(
        &self,
        document: usize,
        c: Colors,
        w: &mut Window,
        cx: &mut Context<Editor>,
    ) -> Stateful<Div> {
        let triggers = [
            (Mode::Text, "word-watermark-tab-text"),
            (Mode::Picture, "word-watermark-tab-picture"),
        ]
        .map(|(mode, id)| {
            action_button(
                id,
                mode.label(),
                cx.listener(move |editor, _, w, cx| {
                    if let Some(tab) = editor.word_mut()
                        && let Some(form) = &mut tab.watermark.form
                    {
                        form.mode = mode;
                        if mode != Mode::Picture {
                            form.picture.cancel();
                        }
                        form.picker = None;
                        tab.inspector_scroll.set_offset(point(px(0.), px(0.)));
                        w.focus(editor.focus(), cx);
                        cx.notify();
                    }
                }),
            )
            .child(mode.label())
        });
        ::ui::tabs::segmented(
            ("word-watermark-tabs", document),
            "Watermark",
            usize::from(self.mode() == Mode::Picture),
            triggers,
            c,
            w,
            cx,
        )
        .mx(px(14.))
        .mb(px(6.))
    }
}

impl Form {
    fn params(&self, cx: &App) -> Result<(&'static str, serde_json::Value), &'static str> {
        match self.mode {
            Mode::Text => {
                let text = self.text.read(cx).value();
                let font = self.font.read(cx).value();
                let color = self.color.read(cx).value();
                if text.trim().is_empty() {
                    return Err("Enter watermark text.");
                }
                if font.trim().is_empty() {
                    return Err("Enter a font family.");
                }
                let size = number(
                    &self.size,
                    8.,
                    200.,
                    "Enter Auto or a text size from 8 to 200 pt.",
                    cx,
                )?;
                if Rgb::parse(&color).is_none() {
                    return Err("Enter a hex color such as #C0C0C0.");
                }
                Ok((
                    TEXT,
                    json!({
                        "text": text.as_str(),
                        "font": font.as_str(),
                        "size": size,
                        "color": color.as_str(),
                        "diagonal": self.diagonal,
                        "semitransparent": self.semitransparent
                    }),
                ))
            }
            Mode::Picture => {
                let scale = number(
                    &self.scale,
                    1.,
                    500.,
                    "Enter Auto or a scale from 1 to 500 percent.",
                    cx,
                )?;
                let transparency = self
                    .transparency
                    .read(cx)
                    .value()
                    .trim()
                    .parse::<f32>()
                    .ok()
                    .filter(|n| (0.0..=100.0).contains(n))
                    .ok_or("Enter a transparency from 0 to 100 percent.")?;
                let path = self.picture.source().path()
                    .map(|path| {
                        path.to_str()
                            .ok_or("The picture path contains text Skaf cannot read.")
                    })
                    .transpose()?;
                Ok((
                    PICTURE,
                    json!({
                        "path": path,
                        "scale": scale,
                        "washout": self.washout,
                        "transparency": transparency
                    }),
                ))
            }
        }
    }
}

fn direction_icon(diagonal: bool) -> impl IntoElement {
    let glyph = ::ui::icon("type", 15.);
    if diagonal {
        glyph.rotate(gpui::radians(-std::f32::consts::FRAC_PI_4))
    } else {
        glyph
    }
}

fn caption(label: &'static str, c: Colors) -> Div {
    div().text_size(px(12.)).text_color(c.muted).child(label)
}

fn text_field(
    id: &'static str,
    label: &'static str,
    entity: &Entity<InputState>,
    enabled: bool,
    invalid: bool,
) -> Div {
    div().min_w_0().debug_selector(move || id.into()).child(
        field(entity, invalid, |input| {
            input_height(input.aria_label(label).disabled(!enabled), px(32.))
        })
        .m(px(-::ui::FIELD_GUTTER)),
    )
}

fn number_field(
    id: &'static str,
    entity: &Entity<InputState>,
    label: &'static str,
    unit: &'static str,
    enabled: bool,
    c: Colors,
    (min, max, fallback): (f64, f64, f64),
) -> Div {
    row()
        .gap(px(6.))
        .child(caption(label, c).flex_1().min_w_0())
        .child(
            div().w(px(108.)).debug_selector(move || id.into()).child(
                NumberControl::new(entity, label, unit)
                    .enabled(enabled)
                    .height(px(32.))
                    .range(min, max, 1.)
                    .fallback(fallback)
                    .build()
                    .m(px(-::ui::FIELD_GUTTER)),
            ),
        )
}

fn toggle<Editor: crate::Host>(
    id: &'static str,
    title: &'static str,
    selected: bool,
    enabled: bool,
    change: fn(&mut Form, bool),
    cx: &Context<Editor>,
) -> impl IntoElement {
    ::ui::Checkbox::new(
        id,
        title,
        selected,
        cx.listener(move |editor, value: &bool, _, cx| {
            if let Some(form) = editor.watermark_form() {
                change(form, *value);
                cx.notify()
            }
        }),
    )
    .enabled(enabled)
    .h(px(32.))
    .text_size(px(13.))
}

#[cfg(test)]
mod tests {
    #[test]
    fn watermark_picture_selection_ignores_a_replaced_chooser() {
        use super::{ExistingPicture, PictureChoice, PictureSource};
        use std::path::{Path, PathBuf};

        let mut choice = PictureChoice::Ready(PictureSource::Existing(ExistingPicture::Present));
        let old = choice.begin();
        let current = choice.begin();
        assert!(!choice.finish(&old, Some(PathBuf::from("old.png"))));
        assert!(choice.source().has_current());
        assert!(choice.finish(&current, Some(PathBuf::from("new.png"))));
        assert_eq!(
            choice.source().path().map(PathBuf::as_path),
            Some(Path::new("new.png"))
        );

        let dismissed = choice.begin();
        choice.cancel();
        assert!(!choice.finish(&dismissed, Some(PathBuf::from("dismissed.png"))));
        assert_eq!(
            choice.source().path().map(PathBuf::as_path),
            Some(Path::new("new.png"))
        );
    }

    #[test]
    fn watermark_scale_hides_width_conversion_noise() {
        assert_eq!(super::scale_label(34.999996), "35");
        assert_eq!(super::scale_label(43.25), "43.25");
        assert_eq!(super::scale_label(12.3456), "12.3456");
    }
}
