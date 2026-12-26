use skaf_docs_reader_model::control::{ContentControl, ControlKind, ControlLock, ListItem, RadioState};
use skaf_docs_xml::{El, Writer};
use std::collections::{BTreeMap, HashMap};

const LIMIT: usize = 8192;

pub(super) fn read(root: &El) -> HashMap<&str, (ContentControl, String)> {
    let mut forms = HashMap::new();
    let Some(body) = root.child("office:body").and_then(|b| b.child("office:text")).and_then(|b| b.child("office:forms")) else { return forms };
    let mut order = 0u32;
    let mut pending = vec![body.elements()];
    while let Some(level) = pending.last_mut() {
        let Some(item) = level.next() else {
            pending.pop();
            continue;
        };
        if item.is("form:form") {
            order += 1;
            for control in item.elements().filter(|el| !el.is("form:form")) {
                if forms.len() == LIMIT {
                    return forms;
                }
                if let Some(id) = control.attr("form:id").or_else(|| control.attr("xml:id")).filter(|id| id.len() <= 256)
                    && let Some(record) = read_control(control, order, forms.len() as i64 + 1)
                {
                    forms.entry(id).or_insert(record);
                }
            }
            if pending.len() < 32 {
                pending.push(item.elements());
            }
        }
    }
    forms
}

fn read_control(element: &El, form: u32, id: i64) -> Option<(ContentControl, String)> {
    let name = element.attr("form:name").unwrap_or_default();
    let current = element.attr("form:current-value").or_else(|| element.attr("form:value")).unwrap_or_default();
    let selected = |key| element.attr(key).is_some_and(|value| matches!(value, "true" | "checked" | "1"));
    let title = element.attr("form:label").unwrap_or(name);
    let mut text = current.to_owned();
    let mut radio = None;
    let kind = match element.name.as_str() {
        "form:radio" | "form:checkbox" => {
            let is_radio = element.is("form:radio");
            let (checked_char, unchecked_char) = if is_radio { ('◉', '○') } else { ('☒', '☐') };
            let default = selected(if is_radio { "form:selected" } else { "form:state" });
            let key = if is_radio { "form:current-selected" } else { "form:current-state" };
            let checked = if element.has_attr(key) { selected(key) } else { default };
            if is_radio {
                radio = Some(RadioState::new(form, name.into(), default));
            }
            text = if checked { checked_char } else { unchecked_char }.to_string();
            ControlKind::CheckBox { checked, checked_char, unchecked_char, checked_font: String::new(), unchecked_font: String::new() }
        }
        "form:textarea" => ControlKind::Text { multi_line: true },
        "form:text" | "form:formatted-text" => ControlKind::Text { multi_line: false },
        "form:listbox" | "form:combobox" => {
            if text.is_empty() {
                let selected =
                    element.elements().find(|option| option.attr("form:current-selected").or_else(|| option.attr("form:selected")) == Some("true"));
                if let Some(label) = selected.and_then(|option| option.attr("form:label")) {
                    text = label.into();
                }
            }
            let items = element
                .elements()
                .filter(|el| matches!(el.name.as_str(), "form:item" | "form:option"))
                .take(2048)
                .filter_map(|el| {
                    let display = el.attr("form:label")?;
                    Some(ListItem::new(display.into(), el.attr("form:value").unwrap_or(display).into()))
                })
                .collect();
            if element.is("form:listbox") {
                ControlKind::DropDown { items, last_value: text.clone() }
            } else {
                ControlKind::ComboBox { items, last_value: text.clone() }
            }
        }
        _ => return None,
    };
    let lock = if selected("form:readonly") { ControlLock::ContentLocked } else { ControlLock::Unlocked };
    Some((ContentControl { id: Some(id), tag: name.into(), title: title.into(), radio, kind, lock, ..ContentControl::default() }, text))
}

#[derive(Default)]
pub(super) struct FormWriter {
    by_form: BTreeMap<u32, Vec<El>>,
    index: usize,
}
impl FormWriter {
    pub fn anchor(&mut self, output: &mut Writer, control: &ContentControl, text: &str) {
        if self.index >= LIMIT {
            output.text(text);
            return;
        }
        self.index += 1;
        let id = format!("control{}", self.index);
        let name = if control.tag.is_empty() { &control.title } else { &control.tag };
        let (mut props, form) = match &control.kind {
            ControlKind::CheckBox { checked, .. } => {
                if let Some(radio) = control.radio_state() {
                    (
                        El::new("form:radio")
                            .with_attr("form:name", &radio.group.name)
                            .with_attr("form:selected", radio.initially_selected)
                            .with_attr("form:current-selected", checked),
                        radio.group.form_id,
                    )
                } else {
                    (
                        El::new("form:checkbox")
                            .with_attr("form:name", name)
                            .with_attr("form:current-state", if *checked { "checked" } else { "unchecked" }),
                        0,
                    )
                }
            }
            ControlKind::Text { multi_line } => (
                El::new(if *multi_line { "form:textarea" } else { "form:text" }).with_attr("form:name", name).with_attr("form:current-value", text),
                0,
            ),
            ControlKind::DropDown { items, .. } | ControlKind::ComboBox { items, .. } => {
                let combo = matches!(control.kind, ControlKind::ComboBox { .. });
                let mut pick =
                    El::new(if combo { "form:combobox" } else { "form:listbox" }).with_attr("form:name", name).with_attr("form:current-value", text);
                for item in items.iter().take(2048) {
                    pick.push(
                        El::new(if combo { "form:item" } else { "form:option" })
                            .with_attr("form:label", item.display())
                            .with_attr("form:value", item.stored_value()),
                    );
                }
                (pick, 0)
            }
            _ => {
                output.text(text);
                return;
            }
        };
        props.set_attr("form:id", &id);
        props.set_attr("xml:id", &id);
        props.set_attr("form:label", &control.title);
        if !control.lock.can_edit() {
            props.set_attr("form:readonly", "true");
        }
        self.by_form.entry(form).or_default().push(props);
        let mut drawing = output.tag("draw:control").attr("text:anchor-type", "as-char").attr("draw:control", id);
        if let Some([w, h]) = control.form_size {
            drawing = drawing.attr("svg:width", format!("{w}pt")).attr("svg:height", format!("{h}pt"));
        }
        drawing.empty();
    }

    pub fn write(&self, out: &mut Writer) {
        if self.by_form.is_empty() {
            return;
        }
        out.open("office:forms", &[]);
        for (id, items) in &self.by_form {
            out.tag("form:form").attr("form:name", format!("Form{id}")).open();
            for form in items {
                out.tree(form);
            }
            out.close();
        }
        out.close();
    }
}
