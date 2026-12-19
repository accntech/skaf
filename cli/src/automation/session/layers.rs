use std::collections::{BTreeMap, BTreeSet};

use lopdf::{Dictionary, Document, Object, ObjectId};
use lopdf::{Stream, content::Content, decode_text_string};
use serde::Deserialize;
use serde_json::{Value, json};

use super::input;

#[derive(Default)]
pub(super) struct Visibility(BTreeMap<ObjectId, bool>);
struct Layer {
    id: ObjectId,
    name: String,
    initial: bool,
    visible: bool,
}
fn lookup<'a>(pdf: &'a Document, dict: &'a Dictionary, key: &[u8]) -> Option<&'a Object> {
    dict.get_deref(key, pdf).ok()
}
fn inventory(pdf: &Document, visibility: &Visibility) -> Result<Vec<Layer>, String> {
    let catalog = pdf.catalog().map_err(|e| e.to_string())?;
    let Some(props) = lookup(pdf, catalog, b"OCProperties") else {
        return Ok(vec![]);
    };
    let props = props.as_dict().map_err(|e| e.to_string())?;
    let config = lookup(pdf, props, b"D").and_then(|o| o.as_dict().ok());
    let default =
        config.and_then(|d| d.get(b"BaseState").and_then(Object::as_name).ok()) != Some(b"OFF");
    let mut overrides = BTreeMap::new();
    for (key, on) in [(b"ON".as_slice(), true), (b"OFF".as_slice(), false)] {
        if let Some(ids) = config
            .and_then(|d| lookup(pdf, d, key))
            .and_then(|v| v.as_array().ok())
        {
            for id in ids {
                overrides.insert(id.as_reference().map_err(|e| e.to_string())?, on);
            }
        }
    }
    let mut items = Vec::new();
    for group in props
        .get_deref(b"OCGs", pdf)
        .and_then(Object::as_array)
        .map_err(|e| e.to_string())?
    {
        let id = group.as_reference().map_err(|e| e.to_string())?;
        let name = pdf
            .get_dictionary(id)
            .and_then(|d| d.get_deref(b"Name", pdf))
            .and_then(decode_text_string)
            .map_err(|e| e.to_string())?;
        let initial = overrides.get(&id).copied().unwrap_or(default);
        items.push(Layer {
            id,
            name,
            initial,
            visible: visibility.0.get(&id).copied().unwrap_or(initial),
        });
    }
    Ok(items)
}
impl Visibility {
    pub(super) fn describe(&self, pdf: &Document, report: &mut Value) -> Result<(), String> {
        let entries = inventory(pdf, self)?;
        report["layers"] = json!(
            entries
                .iter()
                .map(|row| json!({"name":row.name,"initial":row.initial,"visible":row.visible}))
                .collect::<Vec<_>>()
        );
        report["layer_order"] = json!(
            entries
                .iter()
                .enumerate()
                .map(|(i, row)| json!({"layer":i+1,"name":row.name,"depth":0}))
                .collect::<Vec<_>>()
        );
        Ok(())
    }
    pub(super) fn set(&mut self, pdf: &Document, args: Value) -> Result<Value, String> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Settings {
            #[serde(rename = "doc")]
            _doc: usize,
            layer: Value,
            visible: bool,
        }
        let request: Settings = input("layer_set", args)?;
        let mut entries = inventory(pdf, self)?;
        let mut matched = false;
        for (i, row) in entries.iter_mut().enumerate() {
            if request.layer == row.name || request.layer == i + 1 {
                matched = true;
                row.visible = request.visible;
                self.0.insert(row.id, row.visible);
            }
        }
        if !matched {
            return Err("unknown layer name or index".into());
        }
        Ok(
            json!({"layers":entries.iter().map(|l|json!({"name":l.name,"visible":l.visible})).collect::<Vec<_>>()}),
        )
    }
    pub(super) fn apply(&self, pdf: &mut Document, number: u32) -> Result<(), String> {
        let entries = inventory(pdf, self)?;
        if entries.is_empty() {
            return Ok(());
        }
        let hidden: BTreeSet<_> = entries
            .iter()
            .filter(|l| !l.visible)
            .map(|l| l.id)
            .collect();
        let id = *pdf.get_pages().get(&number).ok_or("invalid page")?;
        let summary = crate::pdf::Summary { document: pdf };
        let resources = summary
            .inherited(id, b"Resources")
            .and_then(|r| r.as_dict().ok());
        let dict = |key: &[u8]| {
            resources
                .and_then(|d| lookup(pdf, d, key))
                .and_then(|o| o.as_dict().ok())
        };
        let properties = dict(b"Properties");
        let objects = dict(b"XObject");
        let bytes = pdf
            .get_page_content_with_limit(id, 16 * 1024 * 1024)
            .map_err(|e| e.to_string())?;
        let content = Content::decode(&bytes).map_err(|e| e.to_string())?;
        let mut stack = Vec::new();
        let mut visible = true;
        let mut ops = Vec::new();
        for op in content.operations {
            match op.operator.as_str() {
                "BDC" | "BMC" => {
                    let layer = op.operands.first().and_then(|o| o.as_name().ok()) == Some(b"OC");
                    stack.push((visible, layer));
                    if layer {
                        let id = op
                            .operands
                            .get(1)
                            .and_then(|o| o.as_name().ok())
                            .and_then(|k| properties?.get(k).ok()?.as_reference().ok())
                            .ok_or("unsupported optional content membership")?;
                        visible &= !hidden.contains(&id);
                        continue;
                    }
                }
                "EMC" => {
                    let (previous, layer) = stack.pop().ok_or("unbalanced marked content")?;
                    visible = previous;
                    if layer {
                        continue;
                    }
                }
                "Do" => {
                    let layer = op
                        .operands
                        .first()
                        .and_then(|o| o.as_name().ok())
                        .and_then(|k| {
                            objects?
                                .get_deref(k, pdf)
                                .ok()?
                                .as_stream()
                                .ok()?
                                .dict
                                .get(b"OC")
                                .ok()?
                                .as_reference()
                                .ok()
                        });
                    if layer.is_some_and(|id| hidden.contains(&id)) {
                        continue;
                    }
                }
                _ => {}
            }
            if visible {
                ops.push(op)
            }
        }
        if !stack.is_empty() {
            return Err("unterminated marked content".into());
        }
        let stream = pdf.add_object(Stream::new(
            Dictionary::new(),
            Content { operations: ops }
                .encode()
                .map_err(|e| e.to_string())?,
        ));
        pdf.get_dictionary_mut(id)
            .map_err(|e| e.to_string())?
            .set("Contents", stream);
        let catalog = pdf.catalog_mut().map_err(|e| e.to_string())?;
        catalog.remove(b"OCProperties");
        Ok(())
    }
}
