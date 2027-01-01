//! Inline properties for the selected widget. The document is updated only at commit.
use super::*;
use gpui_component::input::{Enter, Escape, IndentInline, OutdentInline};

const PROPERTIES: [Property; 5] = [
    Property::Name,
    Property::Measure(Measure::Left),
    Property::Measure(Measure::Top),
    Property::Measure(Measure::Width),
    Property::Measure(Measure::Height),
];

#[derive(Clone, Copy, PartialEq, Eq)]
struct InputTarget {
    document: DocId,
    page: usize,
    widget: (u32, u16),
}

struct PropertyInput {
    input: Entity<InputState>,
    committed: String,
    draft: PropertyDraft,
    _subscription: Subscription,
}

enum PropertyDraft {
    Synced,
    Editing,
    Rejected(String),
}

impl PropertyDraft {
    fn changed(value: &str, committed: &str) -> Self {
        if value == committed { Self::Synced } else { Self::Editing }
    }

    fn error(&self) -> Option<&String> {
        match self {
            Self::Rejected(error) => Some(error),
            _ => None,
        }
    }
}

pub(super) struct PropertyInputs {
    target: InputTarget,
    fields: [PropertyInput; PROPERTIES.len()],
    active: Option<usize>,
}

fn unchanged(property: Property, committed: &str, value: &str, rect: [f64; 4]) -> bool {
    if committed == value {
        return true;
    }
    if let Property::Measure(measure) = property
        && let Ok(value) = value.parse::<f64>()
    {
        return value == measure.value(rect) || committed.parse::<f64>() == Ok(value);
    }
    false
}

impl Editor {
    fn studio_input_source(&self) -> Option<(InputTarget, &str, [f64; 4])> {
        if !self.in_studio() || self.studio.reviewing() || self.studio.canvas.placing().is_some() {
            return None;
        }
        let doc = self.doc().filter(|doc| doc.allows_modification())?;
        let (field, index) = self.studio_editable().ok()?;
        let page = self.page();
        let widget = &field.widgets[index];
        Some((
            InputTarget {
                document: doc.id,
                page,
                widget: (widget.obj.num, widget.obj.generation),
            },
            field.name.as_str(),
            widget_rect(&doc.info.pages[page], widget),
        ))
    }

    pub(crate) fn sync_studio_property_inputs(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some((target, name, rect)) = self.studio_input_source() else {
            self.studio.inputs = None;
            return;
        };
        let values = [
            name.to_owned(),
            Measure::Left.display(rect),
            Measure::Top.display(rect),
            Measure::Width.display(rect),
            Measure::Height.display(rect),
        ];
        if let Some(inputs) = self
            .studio
            .inputs
            .as_mut()
            .filter(|inputs| inputs.target == target)
        {
            for (field, value) in inputs.fields.iter_mut().zip(values) {
                if field.committed != value {
                    field
                        .input
                        .update(cx, |input, cx| input.set_value(value.clone(), w, cx));
                    field.committed = value;
                    field.draft = PropertyDraft::Synced;
                }
            }
            return;
        }
        self.studio.inputs = Some(PropertyInputs {
            target,
            active: None,
            fields: std::array::from_fn(|index| {
                let committed = values[index].clone();
                let input = cx.new(|cx| InputState::new(w, cx).default_value(committed.clone()));
                let subscription =
                    cx.subscribe_in(&input, w, move |editor, input, event, w, cx| {
                        let Some(inputs) = editor.studio.inputs.as_mut() else {
                            return;
                        };
                        if inputs.fields[index].input != *input {
                            return;
                        }
                        match event {
                            InputEvent::Focus => inputs.active = Some(index),
                            InputEvent::Change => {
                                let field = &mut inputs.fields[index];
                                field.draft = PropertyDraft::changed(input.read(cx).value().as_str(), &field.committed);
                            }
                            InputEvent::Blur => {
                                if inputs.active == Some(index) {
                                    inputs.active = None;
                                }
                                editor.commit_studio_property(index, w, cx);
                            }
                            _ => return,
                        }
                        cx.notify();
                    });
                PropertyInput {
                    input,
                    committed,
                    draft: PropertyDraft::Synced,
                    _subscription: subscription,
                }
            }),
        });
    }

    pub(super) fn focus_studio_name(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.compact_drawers.set_inspector(true, false);
        self.studio_panel_top();
        self.sync_studio_property_inputs(w, cx);
        if let Some(inputs) = &self.studio.inputs {
            inputs.fields[0].input.update(cx, |input, cx| {
                input.focus(w, cx);
                input.select_all(w, cx);
            });
        }
    }

    pub(crate) fn studio_property_input_focused(&self, w: &Window, cx: &App) -> bool {
        self.studio.inputs.as_ref().is_some_and(|inputs| {
            inputs
                .fields
                .iter()
                .any(|field| field.input.focus_handle(cx).is_focused(w))
        })
    }

    pub(crate) fn finish_pending_studio_property(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(inputs) = &self.studio.inputs else {
            return;
        };
        let active = inputs
            .fields
            .iter()
            .position(|field| field.input.focus_handle(cx).is_focused(w))
            .or(inputs.active);
        if let Some(index) = active {
            self.commit_studio_property(index, w, cx);
        }
    }

    fn commit_studio_property(
        &mut self,
        index: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((target, _, rect)) = self.studio_input_source() else {
            return false;
        };
        let Some(inputs) = self
            .studio
            .inputs
            .as_ref()
            .filter(|inputs| inputs.target == target)
        else {
            return false;
        };
        let field = &inputs.fields[index];
        if field.input.read(cx).is_composing() {
            return false;
        }
        let draft = field.input.read(cx).value();
        let value = draft.trim();
        let property = PROPERTIES[index];
        if draft.as_str() != field.committed && !unchanged(property, &field.committed, value, rect)
        {
            if let Err(error) = self.studio_set_property(property, value, cx) {
                if let Some(inputs) = self.studio.inputs.as_mut() {
                    inputs.fields[index].draft = PropertyDraft::Rejected(error.to_string());
                }
                cx.notify();
                return false;
            }
            self.sync_studio_property_inputs(w, cx);
        }
        self.reset_studio_property(index, w, cx);
        true
    }

    fn reset_studio_property(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        let Some(inputs) = self.studio.inputs.as_mut() else {
            return;
        };
        let field = &mut inputs.fields[index];
        if field.input.read(cx).value().as_str() != field.committed {
            field.input.update(cx, |input, cx| {
                input.set_value(field.committed.clone(), w, cx)
            });
        }
        field.draft = PropertyDraft::Synced;
        cx.notify();
    }

    fn studio_property_key(
        &mut self,
        index: usize,
        key: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(field) = self
            .studio
            .inputs
            .as_ref()
            .map(|inputs| &inputs.fields[index])
        else {
            return;
        };
        if field.input.read(cx).is_composing() {
            return;
        }
        match key {
            "escape" => {
                self.reset_studio_property(index, w, cx);
                w.focus(&self.focus, cx);
            }
            "enter" if self.commit_studio_property(index, w, cx) => w.focus(&self.focus, cx),
            "tab" | "shift-tab" if self.commit_studio_property(index, w, cx) => {
                let backwards = key == "shift-tab";
                // Respect the actual tab order across checkboxes and option controls.
                let next = match (index, backwards) {
                    (2..=4, true) => Some(index - 1),
                    (1..=3, false) => Some(index + 1),
                    _ => None,
                };
                if let Some(next) =
                    next.and_then(|next| self.studio.inputs.as_ref()?.fields.get(next))
                {
                    next.input.update(cx, |input, cx| {
                        input.focus(w, cx);
                        input.select_all(w, cx);
                    });
                } else if backwards {
                    w.focus_prev(cx);
                } else {
                    w.focus_next(cx);
                }
            }
            _ => {}
        }
        w.prevent_default();
        cx.stop_propagation();
    }

    pub(super) fn studio_property_input(
        &self,
        index: usize,
        id: &'static str,
        label: &'static str,
        cx: &Context<Self>,
    ) -> Div {
        let c = self.colors();
        let mut control = col()
            .min_w_0()
            .flex_1()
            .child(panel::heading(label, c).ml(px(::ui::FIELD_GUTTER)));
        if let Some(inputs) = &self.studio.inputs {
            let field = &inputs.fields[index];
            let input = if let Property::Measure(measure) = PROPERTIES[index] {
                let min = if matches!(measure, Measure::Width | Measure::Height) {
                    4.
                } else {
                    0.
                };
                ::ui::NumberControl::new(&field.input, label, "pt")
                    .invalid(field.draft.error().is_some())
                    .range(min, f64::MAX, 0.1)
                    .fallback(field.committed.parse().unwrap_or(min))
                    .build()
            } else {
                ::ui::field(&field.input, field.draft.error().is_some(), |input| {
                    ::ui::input_height(input.aria_label(label), px(32.))
                })
            }
            .id(id)
            .debug_selector(|| id.into())
            .capture_action(cx.listener(move |editor, _: &Enter, w, cx| {
                editor.studio_property_key(index, "enter", w, cx);
            }))
            .capture_action(cx.listener(move |editor, _: &Escape, w, cx| {
                editor.studio_property_key(index, "escape", w, cx);
            }))
            .capture_action(cx.listener(move |editor, _: &IndentInline, w, cx| {
                editor.studio_property_key(index, "tab", w, cx);
            }))
            .capture_action(cx.listener(move |editor, _: &OutdentInline, w, cx| {
                editor.studio_property_key(index, "shift-tab", w, cx);
            }));
            control = control
                .child(::ui::reveal_focused(
                    input,
                    ("studio-property-focus", index),
                    &self.studio.scroll,
                    field.input.focus_handle(cx),
                ))
                .when_some(field.draft.error().cloned(), |control, error| {
                    control.child(
                        panel::note(error, c)
                            .mx(px(::ui::FIELD_GUTTER))
                            .text_color(c.danger),
                    )
                });
        }
        control
    }
}

#[cfg(test)]
mod tests {
    use super::{Measure, Property, unchanged};
    use crate::forms::studio::tests::studio_window;
    use crate::forms::studio::{Action, Kind, widget_rect};
    use crate::{Command, Editor};
    use gpui::{Focusable as _, TestAppContext, VisualTestContext};

    #[test]
    fn unchanged_measurements_keep_unrounded_coordinates() {
        let rect = [24.12345, 10., 90., 40.];
        let left = Property::Measure(Measure::Left);
        assert!(unchanged(left, "24.12", "24.12", rect));
        assert!(unchanged(left, "24.12", "24.1200", rect));
        assert!(unchanged(left, "24.12", "24.12345", rect));
        assert!(!unchanged(left, "24.12", "24.126", rect));
        assert!(!unchanged(left, "24.12", "NaN", rect));
        assert!(!unchanged(Property::Name, "024", "24", rect));
    }

    #[gpui::test]
    fn property_edits_commit_on_tab_enter_and_blur_and_cancel_on_escape(cx: &mut TestAppContext) {
        let (mut view, editor) = studio_window(cx, false);
        view.update(|w, cx| {
            editor.update(cx, |editor, cx| {
                editor.dispatch(Command::Studio(Action::Place(Kind::Text)), w, cx);
                editor.dispatch(Command::Studio(Action::Center), w, cx);
            });
            w.draw(cx).clear(cx);
        });
        let edit = |view: &mut VisualTestContext, index: usize, value: &str| {
            view.update(|w, cx| {
                let input = editor.read(cx).studio.inputs.as_ref().unwrap().fields[index]
                    .input
                    .clone();
                input.update(cx, |input, cx| {
                    input.focus(w, cx);
                    input.set_value(value.to_owned(), w, cx);
                });
                w.draw(cx).clear(cx);
            });
        };
        let left = |editor: &Editor| editor.studio_input_source().unwrap().2[0];
        edit(&mut view, 0, "Customer");
        view.simulate_keystrokes("tab");
        view.update(|w, cx| {
            let editor = editor.read(cx);
            assert_eq!(editor.studio_target().unwrap().0.name, "Customer");
            assert!(!editor.studio_property_input_focused(w, cx));
        });

        edit(&mut view, 1, "-1");
        view.simulate_keystrokes("tab");
        view.update(|w, cx| {
            let editor = editor.read(cx);
            let field = &editor.studio.inputs.as_ref().unwrap().fields[1];
            assert!(field.input.focus_handle(cx).is_focused(w));
            assert!(field.draft.error().is_some());
            assert_eq!(left(editor), 143.);
        });
        view.simulate_keystrokes("escape");
        view.update(|w, cx| {
            let editor = editor.read(cx);
            let field = &editor.studio.inputs.as_ref().unwrap().fields[1];
            assert_eq!(field.input.read(cx).value().as_str(), "143");
            assert!(field.draft.error().is_none());
            assert!(editor.focus.is_focused(w));
        });

        edit(&mut view, 1, "44.125");
        view.simulate_keystrokes("enter");
        view.update(|w, cx| {
            let editor = editor.read(cx);
            assert_eq!(left(editor), 44.125);
            assert!(editor.focus.is_focused(w));
        });
        view.update(|w, cx| w.draw(cx).clear(cx));
        view.run_until_parked();
        edit(&mut view, 1, "27");
        view.run_until_parked();
        view.update(|w, cx| {
            let focus = editor.read(cx).focus.clone();
            focus.focus(w, cx);
            w.draw(cx).clear(cx);
        });
        view.run_until_parked();
        view.update(|w, cx| {
            assert!((left(editor.read(cx)) - 27.).abs() < 1e-8);
            editor.update(cx, |editor, cx| editor.dispatch(Command::Undo, w, cx));
            let doc = editor.read(cx).doc().unwrap();
            assert_eq!(
                widget_rect(&doc.info.pages[0], &doc.form[0].widgets[0])[0],
                44.125
            );
        });
    }
}
