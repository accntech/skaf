//! Drawing tool state and document commands for page ink.

mod canvas;
mod lasso;
mod page_objects;
mod shapes;
mod tools;

use crate::{CmdResult, CommandSpec, Session, p};
use serde_json::{Value, json};
use skaf_docs_model::freeform::InkTool;

pub use canvas::{PlacedInk, ink_at, ink_on, strokes_in_drawing_order};
pub(crate) use lasso::rekey_lasso;
pub use lasso::{LassoSelection, lasso_bounds, lasso_selection};
#[cfg(test)]
use tools::MAX_WIDTH;
pub use tools::{CustomPen, DrawMode, DrawState, MAX_PENS, PenSettings, custom_pen, lenient_pens};

pub fn specs() -> Vec<CommandSpec> {
    const TOOLS: &str = "Draw › Tools";
    const PENS: &str = "Draw › Pens";
    const CONVERT: &str = "Draw › Convert";
    const PEN: &str = r#"Optionally set stroke "width" in points and "color" as six hexadecimal digits (RRGGBB)."#;
    let tool = |id, caption, action| CommandSpec::new(id, caption, TOOLS, action);
    let pen = |id, caption, action| CommandSpec::new(id, caption, PENS, action).pure();
    [
        tool("draw.select","Select strokes",tools::select).pure(),
        tool("draw.lasso","Select by tracing",lasso::select).pure().params(
            r#"{"page"?: n, "points"?: [[x, y], …], "clear"?: bool}  (provide a closed path to select strokes. Omit it to activate the lasso or set clear to deselect)"#,
        ),
        tool("draw.lassoMove","Move Selected Ink",lasso::move_items).params(r#"{"dx": pt, "dy": pt}"#),
        tool("draw.lassoDelete","Delete Selected Ink",lasso::delete),
        tool("draw.lassoColor","Recolor Selected Ink",lasso::color).params(r#"{"color": "RRGGBB"}"#),
        tool("draw.eraser","Erase strokes",tools::eraser).pure().params(
            r#"{"page"?: n, "x"?: pt, "y"?: pt}  (specify a point to erase a stroke or omit it to activate the eraser)"#,
        ),
        pen("draw.pen","Draw with pen",|editor,data| tools::pick(editor,data,InkTool::Pen)).params(PEN),
        pen("draw.pencil","Draw with pencil",|editor,data| tools::pick(editor,data,InkTool::Pencil)).params(PEN),
        pen("draw.highlighter","Highlight with ink",|editor,data| tools::pick(editor,data,InkTool::Highlighter)).params(PEN),
        pen("draw.addPen","Create pen",tools::add).params(
            r#"{"kind"?: "pen|pencil|highlighter", "color"?: "RRGGBB", "width"?: pt}  (select this pen and save it for reuse)"#,
        ),
        pen("draw.removePen","Remove Pen",tools::remove).params(r#"{"index": n}"#),
        CommandSpec::new("draw.stroke","Draw Ink",PENS,canvas::stroke).params(
            r#"{"page": n, "points": [[x, y], …] (up to 5000 points in page coordinates), "tool"?: "pen|pencil|highlighter", "color"?: "RRGGBB", "width"?: pt}"#,
        ),
        tool("draw.erase","Erase Ink",canvas::erase).params(r#"Give the "page" number and the erase point in "x" and "y", measured in points."#),
        CommandSpec::new("draw.inkToShape","Recognize shapes",CONVERT,shapes::toggle).pure().params(
            r#"{"value"?: bool}  (omit to convert the selected ink or toggle automatic shape recognition when nothing is selected)"#,
        ),
        CommandSpec::new("draw.convertInk","Convert to Shapes",CONVERT,shapes::selected),
        CommandSpec::new("draw.replay","Play back strokes","Draw › Replay",canvas::replay).pure().params(
            r#"{"value"?: bool}  (toggle playback and return strokes in drawing order)"#,
        ),
        CommandSpec::new("review.hideInk","Conceal ink","Review › Ink",hide).pure().params(r#"{"value"?: bool}"#),
    ].into()
}

fn hide(editor: &mut Session, request: &Value) -> CmdResult {
    editor.view.hide_ink = p::bool(request, "value").unwrap_or(!editor.view.hide_ink);
    Ok(json!({"value":editor.view.hide_ink}))
}

#[cfg(test)]
mod tests;
