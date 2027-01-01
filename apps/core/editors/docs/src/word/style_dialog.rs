use super::*;
use serde_json::{Map, Value, json};
use skaf_docs::doc::resolve::ResolvedChar;

pub struct StyleDraft {
    tab: WordId,
    pub name: String,
    based_on: String,
    font: String,
    font_focus: FocusHandle,
    font_picker: Option<fonts::Picker>,
    size: Entity<InputState>,
    initial: ResolvedChar,
    bold: bool,
    italic: bool,
}

impl StyleDraft {
    pub fn dismiss_font_picker(&mut self, w: &mut Window, cx: &mut App) -> bool {
        let Some(picker) = self.font_picker.take() else {
            return false;
        };
        if picker.focus_handle(cx).is_focused(w) {
            w.focus(&self.font_focus, cx);
        }
        true
    }

    fn size(&self, cx: &App) -> Option<f32> {
        self.size
            .read(cx)
            .value()
            .trim()
            .parse()
            .ok()
            .filter(|size| (1.0..=1638.0).contains(size))
    }

    pub fn ready(&self, name: &Entity<InputState>, cx: &App) -> bool {
        !name.read(cx).value().trim().is_empty() && self.size(cx).is_some()
    }

    fn patch(&self, font: String, size: f32) -> Map<String, Value> {
        [
            ("font", (font != self.initial.font).then(|| json!(font))),
            ("size", (size != self.initial.size).then(|| json!(size))),
            (
                "bold",
                (self.bold != self.initial.bold).then(|| json!(self.bold)),
            ),
            (
                "italic",
                (self.italic != self.initial.italic).then(|| json!(self.italic)),
            ),
        ]
        .into_iter()
        .filter_map(|(key, value)| value.map(|value| (key.to_owned(), value)))
        .collect()
    }

    fn font_control<Editor: crate::Host>(&self, c: Colors, cx: &Context<Editor>) -> Div {
        let trigger =
            inspector::word_choice_button("word-style-font", "Font family", self.font.clone())
                .w_full()
                .h(px(30.))
                .track_focus(&self.font_focus);
        let picker = fonts::picker_popover(
            "word-style-font-picker",
            trigger,
            self.font_picker.as_ref(),
            cx,
        )
        .trigger_style(StyleRefinement::default().w_full())
        .on_open_change(cx.listener(|editor, open: &bool, w, cx| {
            let Some(draft) = editor.dialog_mut().and_then(|d| d.body.style_mut()) else {
                return;
            };
            if *open {
                let picker = fonts::new_picker(draft.font.clone(), true, w, cx);
                w.focus(&picker.focus_handle(cx), cx);
                draft.font_picker = Some(picker.clone());
                cx.subscribe_in(
                    &picker,
                    w,
                    |editor, source, family: &SharedString, w, cx| {
                        let Some(draft) = editor.dialog_mut().and_then(|d| d.body.style_mut())
                        else {
                            return;
                        };
                        if draft.font_picker.as_ref() == Some(source) {
                            draft.font = family.to_string();
                            draft.dismiss_font_picker(w, cx);
                            cx.notify();
                        }
                    },
                )
                .detach();
            } else {
                draft.dismiss_font_picker(w, cx);
            }
            cx.notify();
        }));
        col()
            .flex_1()
            .min_w_0()
            .gap(px(3.))
            .child(div().text_size(px(12.)).text_color(c.muted).child("Font"))
            .child(picker)
    }

    pub fn view<Editor: crate::Host>(
        &self,
        name: &Entity<InputState>,
        c: Colors,
        cx: &Context<Editor>,
    ) -> Div {
        let field = |id, label, input: &Entity<InputState>| {
            col()
                .gap(px(3.))
                .min_w_0()
                .child(div().text_size(px(12.)).text_color(c.muted).child(label))
                .child(
                    ::ui::field(input, false, |input| {
                        ::ui::input_height(input.aria_label(label), px(30.))
                    })
                    .mx(px(-::ui::FIELD_GUTTER))
                    .debug_selector(move || id),
                )
        };
        let toggle = |id, label, caption, pressed, bold| {
            ::ui::action_button(
                id,
                label,
                cx.listener(move |editor, _, _, cx| {
                    if let Some(style) = editor.dialog_mut().and_then(|d| d.body.style_mut()) {
                        if bold {
                            style.bold = !style.bold;
                        } else {
                            style.italic = !style.italic;
                        }
                        cx.notify();
                    }
                }),
            )
            .outline()
            .selected(pressed)
            .size(px(30.))
            .child(
                div()
                    .when(bold, |s| s.font_weight(FontWeight::BOLD))
                    .when(!bold, |s| s.italic())
                    .child(caption),
            )
        };
        col()
            .debug_selector(|| "word-style-dialog".into())
            .mt(px(13.))
            .gap(px(8.))
            .child(field("word-style-name".into(), "Style name", name))
            .child(
                row()
                    .gap(px(8.))
                    .items_start()
                    .child(self.font_control(c, cx))
                    .child(field("word-style-size".into(), "Size (pt)", &self.size).w(px(72.))),
            )
            .child(
                row()
                    .gap(px(6.))
                    .child(toggle("word-style-edit-bold", "Bold", "B", self.bold, true))
                    .child(toggle(
                        "word-style-edit-italic",
                        "Italic",
                        "I",
                        self.italic,
                        false,
                    )),
            )
    }
}

pub trait WordStyleDialogExt: crate::Host {
    fn make_word_style_draft(
        &mut self,
        id: Option<&str>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<StyleDraft> {
        if !self.commit_word_equation(w, cx) {
            return None;
        }
        let tab = self.word()?;
        let based_on = tab
            .session
            .doc
            .para_at(tab.session.sel.ordered_refs().0)
            .map_or("Normal", inspector::paragraph_style)
            .to_owned();
        let (name, initial) = if let Some(id) = id {
            if !tab.command_enabled("styles.modify") {
                return None;
            }
            let style = tab.session.doc.styles.get(id)?;
            (style.name.clone(), inspector::style_run(tab, style))
        } else {
            if !tab.command_enabled("styles.create") {
                return None;
            }
            let props = tab.session.typing_props();
            (
                String::new(),
                tab.session.doc.styles.resolve_char(Some(&based_on), &props),
            )
        };
        let tab = self.active_word()?;
        let font = initial.font.clone();
        let font_focus = cx.focus_handle();
        let size = cx.new(|cx| InputState::new(w, cx).default_value(initial.size.to_string()));
        cx.subscribe_in(&size, w, |editor, input, event, w, cx| {
            let Some(dialog) = editor.dialog_mut() else {
                return;
            };
            if !dialog
                .body
                .style()
                .is_some_and(|draft| input == &draft.size)
            {
                return;
            }
            match event {
                InputEvent::PressEnter { .. } => editor.dispatch(Command::Accept, w, cx),
                InputEvent::Change => {
                    *dialog.error = None;
                    cx.notify();
                }
                _ => {}
            }
        })
        .detach();
        Some(StyleDraft {
            tab,
            name,
            based_on,
            font,
            font_focus,
            font_picker: None,
            size,
            bold: initial.bold,
            italic: initial.italic,
            initial,
        })
    }

    fn accept_word_style(
        &mut self,
        id: Option<&str>,
        name: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let Some(draft) = self.dialog().and_then(|d| d.style()) else {
            return Ok(());
        };
        ensure!(
            self.active_word() == Some(draft.tab),
            "Return to the document where you opened this dialog."
        );
        let tab = self.word().context("The document is no longer open.")?;
        let sheet = &tab.session.doc.styles;
        let name = name.trim();
        ensure!(!name.is_empty(), "Enter a style name.");
        let font = draft.font.clone();
        let size = draft
            .size(cx)
            .context("Enter a size from 1 to 1,638 points.")?;
        let chars = draft.patch(font, size);
        let (command, params) = if let Some(id) = id {
            ensure!(
                sheet.get(id).is_some(),
                "This style is no longer in the document."
            );
            ensure!(
                !sheet.name_taken(id, name),
                "A style with this name already exists."
            );
            if chars.is_empty() && name == draft.name {
                self.close_dialog(w, cx);
                cx.notify();
                return Ok(());
            }
            (
                "styles.modify",
                json!({"style": id, "name": name, "chr": chars}),
            )
        } else {
            ensure!(
                sheet.find(name).is_none(),
                "A style with this name already exists."
            );
            (
                "styles.create",
                json!({"name": name, "basedOn": draft.based_on, "chr": chars}),
            )
        };
        ensure!(
            tab.command_enabled(command),
            "Style changes are unavailable in this document."
        );
        let rev = tab.session.rev();
        self.apply_word(command, params, false, w, cx);
        if self.word().is_some_and(|tab| tab.session.rev() != rev) {
            self.close_dialog(w, cx);
            cx.notify();
        }
        Ok(())
    }
}
impl<T: crate::Host> WordStyleDialogExt for T {}
