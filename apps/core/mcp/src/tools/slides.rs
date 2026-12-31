use super::{Page, Tools, index, truncate};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use skaf_slides_engine::{PresentationEditor, ShapeBounds, SlideCommand};

pub(super) fn properties(existing: bool) -> Value {
    let mut fields = json!({"path":{"type":"string"},"output":{"type":"string"},"page":{"type":"integer","minimum":1},
        "x":{"type":"integer"},"y":{"type":"integer"},"width":{"type":"integer","minimum":1},"height":{"type":"integer","minimum":1}});
    if existing {
        fields["shape"] = json!({"type":"integer","minimum":1});
    } else {
        fields["text"] = json!({"type":"string","minLength":1});
    }
    fields
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Shape<'a> {
    path: &'a str,
    output: &'a str,
    page: usize,
    shape: Option<u32>,
    text: Option<&'a str>,
    x: i64,
    y: i64,
    width: u64,
    height: u64,
}

impl Tools {
    pub(super) fn slide_layout(&self, args: &Value) -> Result<Value> {
        let Page { path, page } = Page::deserialize(args)?;
        let bytes = self.read.read(path)?;
        let layout = PresentationEditor::open(&bytes)?.slide_layout(index(page)?)?;
        let shapes = layout
            .shapes
            .iter()
            .map(|s| {
                let bounds = s.bounds;
                json!({"shape":s.id,"name":truncate(&s.name,256),"editable":s.editable,
                "x":bounds.x,"y":bounds.y,"width":bounds.width,"height":bounds.height})
            })
            .collect::<Vec<_>>();
        Ok(
            json!({"page":page,"width":layout.size.width_emu,"height":layout.size.height_emu,
            "units":"EMU","approximate":layout.approximate,"shapes":shapes}),
        )
    }

    pub(super) fn write_shape(&self, name: &str, args: &Value) -> Result<Value> {
        let edit = Shape::deserialize(args)?;
        let page = index(edit.page)?;
        let bounds = ShapeBounds {
            x: edit.x,
            y: edit.y,
            width: edit.width,
            height: edit.height,
        };
        self.create(edit.output, "pptx", || {
            let bytes = self.read.read(edit.path)?;
            let mut editor = PresentationEditor::open(&bytes)?;
            let command = if name == "slides_set_shape" {
                ensure!(args.get("text").is_none(), "Choose a shape ID.");
                let id = edit
                    .shape
                    .filter(|id| *id > 0)
                    .context("Specify a shape ID.")?;
                SlideCommand::SetBounds {
                    slide: page,
                    shape: id,
                    bounds,
                }
            } else {
                ensure!(
                    args.get("shape").is_none(),
                    "New text boxes receive a new ID."
                );
                SlideCommand::InsertTextBox {
                    slide: page,
                    bounds,
                    text: edit
                        .text
                        .context("Enter text for the text box.")?
                        .to_owned(),
                }
            };
            editor.execute(command)?;
            Ok(editor.save_bytes()?)
        })
    }
}
