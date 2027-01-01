//! PDF choice transitions. Visible row positions and PDF widget indices can differ.
use super::fields::option_label;
use anyhow::{Result, ensure};
use skaf_pdf_engine::{FieldValue, FormField, FormFieldKind, field_flags};
use std::collections::BTreeSet;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ChoiceKind {
    Combo,
    List,
    Multiple,
    Radio,
    Checkbox,
}

#[derive(Clone)]
pub(super) struct OptionRow {
    pub(super) index: usize,
    pub(super) label: String,
    pub(super) selectable: bool,
    on_state: Option<String>,
}

#[derive(Clone)]
enum ChoiceInput {
    Rows(BTreeSet<usize>),
    CustomText,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChoiceRevision {
    Committed,
    Edited,
}

#[derive(Clone)]
pub(super) struct ChoiceState {
    pub(super) kind: ChoiceKind,
    pub(super) items: Vec<OptionRow>,
    input: ChoiceInput,
    pub(super) highlight: usize,
    required: bool,
    pub(super) editable_combo: bool,
    revision: ChoiceRevision,
    linked_name: bool,
}

impl ChoiceState {
    pub(super) fn new(
        field: &FormField,
        widget: Option<usize>,
        linked_name: bool,
        page: Option<usize>,
    ) -> Option<Self> {
        let kind = match field.kind {
            FormFieldKind::Combo => ChoiceKind::Combo,
            FormFieldKind::List if field.has(field_flags::MULTI_SELECT) => ChoiceKind::Multiple,
            FormFieldKind::List => ChoiceKind::List,
            FormFieldKind::Radio => ChoiceKind::Radio,
            FormFieldKind::CheckBox => ChoiceKind::Checkbox,
            _ => return None,
        };
        let radio = kind == ChoiceKind::Radio;
        let checkbox = kind == ChoiceKind::Checkbox;
        let editable_combo = kind == ChoiceKind::Combo && field.has(field_flags::EDIT);
        let mut items: Vec<_> = if radio {
            field
                .widgets
                .iter()
                .enumerate()
                .filter_map(|(index, widget)| {
                    let label = field.export_of(index)?;
                    (!widget.hidden).then(|| OptionRow {
                        index,
                        label: label.to_owned(),
                        selectable: !widget.read_only,
                        on_state: widget.on_state.clone(),
                    })
                })
                .collect()
        } else if checkbox {
            vec![OptionRow {
                index: widget.unwrap_or(0),
                label: "Checked".into(),
                selectable: true,
                on_state: None,
            }]
        } else {
            field
                .options
                .iter()
                .enumerate()
                .map(|(index, option)| OptionRow {
                    index,
                    label: option_label(option).to_owned(),
                    selectable: true,
                    on_state: None,
                })
                .collect()
        };
        let selected: BTreeSet<_> = if radio || checkbox {
            items
                .iter()
                .filter(|row| field.widget_on(row.index))
                .map(|row| row.index)
                .collect()
        } else {
            field.selected.iter().copied().collect()
        };
        // Read the complete selection before scoping the inline radio list.
        let highlight = if radio && let Some(page) = page {
            items.retain(|item| field.widgets[item.index].page == Some(page));
            items
                .iter()
                .position(|item| Some(item.index) == widget)
                .unwrap_or(0)
        } else {
            items
                .iter()
                .position(|row| row.selectable && selected.contains(&row.index))
                .or_else(|| items.iter().position(|row| row.selectable))
                .unwrap_or(0)
        };
        Some(Self {
            kind,
            items,
            highlight,
            input: if editable_combo && selected.is_empty() && !field.value.is_empty() {
                ChoiceInput::CustomText
            } else {
                ChoiceInput::Rows(selected)
            },
            required: field.has(field_flags::REQUIRED)
                || (radio && field.has(field_flags::NO_TOGGLE_TO_OFF)),
            editable_combo,
            revision: ChoiceRevision::Committed,
            linked_name,
        })
    }

    pub(super) fn custom_changed(&mut self) {
        if self.editable_combo {
            self.input = ChoiceInput::CustomText;
            self.revision = ChoiceRevision::Edited;
        }
    }

    pub(super) fn is_custom(&self) -> bool {
        matches!(self.input, ChoiceInput::CustomText)
    }

    pub(super) fn mark_committed(&mut self) {
        self.revision = ChoiceRevision::Committed;
    }

    pub(super) fn is_selected(&self, index: usize) -> bool {
        matches!(&self.input, ChoiceInput::Rows(selected) if selected.contains(&index))
    }

    pub(super) fn selected_row(&self) -> Option<&OptionRow> {
        self.items.iter().find(|row| self.is_selected(row.index))
    }

    pub(super) fn highlighted(&self, row: usize) -> bool {
        !self.is_custom() && self.highlight == row
    }

    pub(super) fn choose_radio_widget(&mut self, widget: usize) {
        if self.kind == ChoiceKind::Radio
            && let Some(row) = self.items.iter().position(|row| row.index == widget)
        {
            self.choose(row);
        }
    }

    pub(super) fn radio_widget(&self) -> Option<usize> {
        if self.kind != ChoiceKind::Radio {
            return None;
        }
        self.items.get(self.highlight).map(|row| row.index)
    }

    pub(super) fn choose(&mut self, row: usize) {
        let Some(item) = self.items.get(row).filter(|item| item.selectable) else {
            return;
        };
        if matches!(self.kind, ChoiceKind::Multiple | ChoiceKind::Checkbox)
            && let ChoiceInput::Rows(selected) = &mut self.input
        {
            if !selected.remove(&item.index) {
                selected.insert(item.index);
            }
        } else {
            self.input = ChoiceInput::Rows(BTreeSet::from([item.index]));
        }
        self.highlight = row;
        self.revision = ChoiceRevision::Edited;
    }

    pub(super) fn move_highlight(&mut self, backwards: bool) -> Option<usize> {
        let next = if backwards {
            (0..self.highlight)
                .rev()
                .find(|&row| self.items[row].selectable)
        } else {
            (self.highlight.saturating_add(1)..self.items.len())
                .find(|&row| self.items[row].selectable)
        };
        let next = next?;
        self.highlight = next;
        if matches!(
            self.kind,
            ChoiceKind::Radio | ChoiceKind::List | ChoiceKind::Combo
        ) {
            self.choose(next);
        }
        Some(next)
    }

    pub(super) fn value(&self, text: String) -> Result<Option<FieldValue>> {
        if self.revision == ChoiceRevision::Committed {
            return Ok(None);
        }
        let selected = match &self.input {
            ChoiceInput::CustomText => {
                ensure!(
                    !self.required || !text.trim().is_empty(),
                    "Select an answer before continuing."
                );
                return Ok(Some(FieldValue::Text(text)));
            }
            ChoiceInput::Rows(selected) => selected,
        };
        ensure!(
            !self.required || !selected.is_empty(),
            "Select an answer before continuing."
        );
        let value = match self.kind {
            ChoiceKind::Radio => {
                let selected = selected.first().copied();
                if self.linked_name {
                    FieldValue::Radio(
                        selected
                            .and_then(|index| self.items.iter().find(|row| row.index == index))
                            .and_then(|row| row.on_state.clone()),
                    )
                } else {
                    selected.map_or(FieldValue::Radio(None), FieldValue::Widget)
                }
            }
            ChoiceKind::Checkbox if self.linked_name => FieldValue::Check(!selected.is_empty()),
            ChoiceKind::Checkbox => selected
                .first()
                .copied()
                .map_or(FieldValue::Check(false), FieldValue::Widget),
            _ => FieldValue::ChoiceIndices(selected.iter().copied().collect()),
        };
        Ok(Some(value))
    }
}

/// A direct click has no draft. Only a widget with an on-state can be
/// switched on by index. Linked fields use the shared boolean value.
pub(super) fn toggle_checkbox(
    field: &FormField,
    widget: Option<usize>,
    linked_name: bool,
) -> FieldValue {
    let on = widget.is_none_or(|i| !field.widget_on(i));
    match widget {
        Some(i)
            if on && !linked_name && field.widgets.get(i).is_some_and(|w| w.on_state.is_some()) =>
        {
            FieldValue::Widget(i)
        }
        _ => FieldValue::Check(on),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ChoiceInput, ChoiceState, FieldValue, FormField, FormFieldKind, field_flags,
        toggle_checkbox,
    };
    use skaf_pdf_engine::{Edit, NewField, Session};

    fn field(kind: FormFieldKind) -> FormField {
        let mut session = Session::new();
        let bytes = session.create_blank(400., 500., 1).unwrap();
        let id = session.open_new("choices.pdf", bytes).unwrap();
        session
            .apply(
                id,
                Edit::AddField {
                    page: 0,
                    rect: [20., 60., 200., 82.],
                    name: Some("Test".into()),
                    kind: NewField::Text { multiline: false },
                },
            )
            .unwrap();
        let mut field = session.get(id).unwrap().form[0].clone();
        field.kind = kind;
        field
    }

    #[test]
    fn list_rows_preserve_indices_labels_and_boundaries() {
        let mut field = field(FormFieldKind::List);
        let mut empty = ChoiceState::new(&field, None, false, None).unwrap();
        assert!(empty.items.is_empty());
        assert_eq!(empty.move_highlight(false), None);
        assert_eq!(empty.move_highlight(true), None);
        empty.choose(0);
        assert_eq!(empty.value(String::new()).unwrap(), None);

        field.options = vec![("a".into(), "".into()), ("a".into(), "Second".into())];
        field.selected = vec![1];
        let mut list = ChoiceState::new(&field, None, false, None).unwrap();
        assert_eq!(list.items[0].label, "a");
        assert_eq!(list.selected_row().unwrap().label, "Second");
        assert!(list.highlighted(1));
        list.choose(2);
        assert_eq!(list.move_highlight(false), None);
        assert_eq!(list.value(String::new()).unwrap(), None);
        assert_eq!(list.move_highlight(true), Some(0));
        assert_eq!(list.move_highlight(true), None);
        assert_eq!(
            list.value(String::new()).unwrap(),
            Some(FieldValue::ChoiceIndices(vec![0]))
        );

        field.flags = field_flags::MULTI_SELECT;
        let mut multi = ChoiceState::new(&field, None, false, None).unwrap();
        assert_eq!(multi.move_highlight(true), Some(0));
        assert!(multi.is_selected(1) && !multi.is_selected(0));
        assert_eq!(multi.value(String::new()).unwrap(), None);
        multi.choose(0);
        assert_eq!(
            multi.value(String::new()).unwrap(),
            Some(FieldValue::ChoiceIndices(vec![0, 1]))
        );
        multi.choose(1);
        multi.choose(0);
        assert_eq!(
            multi.value(String::new()).unwrap(),
            Some(FieldValue::ChoiceIndices(vec![]))
        );
    }

    #[test]
    fn editable_combo_validates_only_changes_and_switches_back_to_rows() {
        let mut field = field(FormFieldKind::Combo);
        field.options = vec![("a".into(), "A".into()), ("b".into(), "B".into())];
        field.flags = field_flags::EDIT | field_flags::REQUIRED;
        field.value = vec!["custom".into()];
        let mut combo = ChoiceState::new(&field, None, false, None).unwrap();
        assert!(combo.is_custom() && !combo.highlighted(0));
        assert_eq!(combo.value(String::new()).unwrap(), None);
        assert_eq!(combo.move_highlight(false), Some(1));
        assert_eq!(
            combo.value("old".into()).unwrap(),
            Some(FieldValue::ChoiceIndices(vec![1]))
        );
        combo.custom_changed();
        assert!(combo.selected_row().is_none());
        assert!(combo.value("   ".into()).is_err());
        assert_eq!(
            combo.value(" new ".into()).unwrap(),
            Some(FieldValue::Text(" new ".into()))
        );
        combo.mark_committed();
        assert_eq!(combo.value(" new ".into()).unwrap(), None);
    }

    #[test]
    fn radio_page_scope_keeps_original_widgets_and_off_page_selection() {
        let mut field = field(FormFieldKind::Radio);
        field.widgets = (0..5)
            .map(|i| {
                let mut widget = field.widgets[0].clone();
                widget.page = Some(usize::from(i == 0));
                widget.hidden = i == 1;
                widget.read_only = i == 3;
                widget.on_state = Some(format!("on{i}"));
                widget.state = (i == 0).then(|| "on0".into());
                widget
            })
            .collect();
        field.options = (0..5)
            .map(|i| (format!("export{i}"), String::new()))
            .collect();
        let dialog = ChoiceState::new(&field, Some(4), false, None).unwrap();
        assert_eq!(
            dialog.items.iter().map(|row| row.index).collect::<Vec<_>>(),
            [0, 2, 3, 4]
        );
        assert_eq!(dialog.radio_widget(), Some(0));
        for linked in [false, true] {
            let mut radio = ChoiceState::new(&field, Some(4), linked, Some(0)).unwrap();
            assert_eq!(radio.items.len(), 3);
            assert!(radio.is_selected(0) && radio.highlighted(2));
            assert_eq!(radio.items[2].label, "export4");
            radio.choose_radio_widget(1);
            radio.choose(1);
            assert_eq!(radio.move_highlight(false), None);
            assert_eq!(radio.value(String::new()).unwrap(), None);
            assert_eq!(radio.move_highlight(true), Some(0));
            assert_eq!(radio.radio_widget(), Some(2));
            assert_eq!(radio.move_highlight(false), Some(2));
            assert_eq!(
                radio.value(String::new()).unwrap(),
                Some(if linked {
                    FieldValue::Radio(Some("on4".into()))
                } else {
                    FieldValue::Widget(4)
                })
            );
            radio.input = ChoiceInput::Rows(Default::default());
            assert_eq!(
                radio.value(String::new()).unwrap(),
                Some(FieldValue::Radio(None))
            );
        }
        field.flags = field_flags::NO_TOGGLE_TO_OFF;
        let mut required = ChoiceState::new(&field, None, false, None).unwrap();
        required.choose_radio_widget(2);
        required.input = ChoiceInput::Rows(Default::default());
        assert!(required.value(String::new()).is_err());
    }

    #[test]
    fn checkbox_draft_and_immediate_toggle_preserve_engine_values() {
        let mut field = field(FormFieldKind::CheckBox);
        field.widgets.push(field.widgets[0].clone());
        assert_eq!(
            toggle_checkbox(&field, None, false),
            FieldValue::Check(true)
        );
        assert_eq!(
            toggle_checkbox(&field, Some(1), false),
            FieldValue::Check(true)
        );
        field.widgets[1].on_state = Some("Yes".into());
        for linked in [false, true] {
            let mut check = ChoiceState::new(&field, Some(1), linked, None).unwrap();
            assert_eq!(check.move_highlight(false), None);
            assert_eq!(check.value(String::new()).unwrap(), None);
            check.choose(0);
            let on = if linked {
                FieldValue::Check(true)
            } else {
                FieldValue::Widget(1)
            };
            assert_eq!(toggle_checkbox(&field, Some(1), linked), on);
            assert_eq!(check.value(String::new()).unwrap(), Some(on));
            check.choose(0);
            assert_eq!(
                check.value(String::new()).unwrap(),
                Some(FieldValue::Check(false))
            );
        }
        field.widgets[1].state = Some("Yes".into());
        assert_eq!(
            toggle_checkbox(&field, Some(1), false),
            FieldValue::Check(false)
        );
    }
}
