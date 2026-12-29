use lopdf::{Dictionary, Document, Object};
use lopdf::{
    Stream,
    content::{Content, Operation},
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::registry::tool;
use super::{Raster, Session, get_document, input};

pub(super) fn tools() -> Vec<Value> {
    let id = json!({"type":"integer","minimum":1});
    let flag = json!({"type":"boolean"});
    let color = json!({"type":"string"});
    vec![
        tool(
            "view_reading_colors",
            "Choose temporary foreground and paper colors for the open document.",
            false,
            Some("a11y.reading_options"),
            &["doc", "mode"],
            json!({"doc":id,"mode":{"type":"string","enum":["off","black-on-white","white-on-black","yellow-on-black","green-on-black","custom"]},"text":color,"background":color,"only_black":flag,"line_art":flag}),
        ),
        tool(
            "render_preview",
            "Rasterize one page within a pixel limit.",
            true,
            None,
            &[],
            json!({"doc":id,"page":id,"max_side":{"type":"integer","minimum":1,"maximum":4096}}),
        ),
    ]
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    doc: usize,
    mode: String,
    text: Option<String>,
    background: Option<String>,
    only_black: Option<bool>,
    line_art: Option<bool>,
}
pub(super) struct Palette {
    ink: [u8; 3],
    paper: [u8; 3],
    only_black: bool,
    line_art: bool,
}
fn parse(value: Option<&str>) -> Result<[u8; 3], String> {
    let rgb = value
        .and_then(|s| s.strip_prefix('#'))
        .filter(|s| s.len() == 6 && s.bytes().all(|c| c.is_ascii_hexdigit()))
        .ok_or("expected #RRGGBB")?;
    let component = |start: usize| {
        u8::from_str_radix(&rgb[start..start + 2], 16).map_err(|_| "expected #RRGGBB")
    };
    Ok([component(0)?, component(2)?, component(4)?])
}
fn format_rgb(color: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", color[0], color[1], color[2])
}
pub(super) fn configure(session: &mut Session, args: Value) -> Result<Value, String> {
    let options: Settings = input("view_reading_colors", args)?;
    let item = get_document(&mut session.documents, options.doc)?;
    item.allow_document_access()?;
    let (ink, paper) = match options.mode.as_str() {
        "off" => {
            item.palette = None;
            return Ok(
                json!({"mode":"off","text":null,"background":null,"only_black":false,"line_art":false}),
            );
        }
        "black-on-white" => ([0; 3], [255; 3]),
        "white-on-black" => ([255; 3], [0; 3]),
        "yellow-on-black" => ([255, 255, 0], [0; 3]),
        "green-on-black" => ([0, 255, 0], [0; 3]),
        "custom" => (
            parse(options.text.as_deref())?,
            parse(options.background.as_deref())?,
        ),
        _ => return Err("unknown reading color mode".into()),
    };
    let only_black = options.only_black.unwrap_or(false);
    let line_art = options.line_art.unwrap_or(true);
    item.palette = Some(Palette {
        ink,
        paper,
        only_black,
        line_art,
    });
    Ok(
        json!({"mode":options.mode,"text":format_rgb(ink),"background":format_rgb(paper),"only_black":only_black,"line_art":line_art}),
    )
}

fn paint(key: &str, color: [u8; 3]) -> Operation {
    Operation::new(key, color.map(|n| Object::from(n as f32 / 255.)).to_vec())
}

impl Palette {
    // Modify a rendering snapshot. Image samples, form resources and the saved PDF are untouched.
    pub(super) fn apply(&self, pdf: &mut Document, page: u32) -> Result<(), String> {
        let id = *pdf.get_pages().get(&page).ok_or("missing page")?;
        let inspector = crate::pdf::Summary { document: pdf };
        let bounds = inspector
            .inherited(id, b"MediaBox")
            .and_then(|b| b.as_array().ok())
            .filter(|a| a.len() == 4)
            .ok_or("invalid page bounds")?;
        let coords = bounds
            .iter()
            .map(|v| v.as_float().map_err(|e| e.to_string()))
            .collect::<Result<Vec<_>, _>>()?;
        let mut ops = vec![
            Operation::new("q", vec![]),
            paint("rg", self.paper),
            Operation::new(
                "re",
                vec![
                    coords[0].into(),
                    coords[1].into(),
                    (coords[2] - coords[0]).into(),
                    (coords[3] - coords[1]).into(),
                ],
            ),
            Operation::new("f", vec![]),
            Operation::new("Q", vec![]),
        ];
        let bytes = pdf
            .get_page_content_with_limit(id, 16 * 1024 * 1024)
            .map_err(|e| e.to_string())?;
        let source = Content::decode(&bytes).map_err(|e| e.to_string())?;
        let mut black = [true; 2];
        let mut stack = vec![];
        for op in source.operations {
            let key = op.operator.as_str();
            match key {
                "q" => stack.push(black),
                "Q" => black = stack.pop().unwrap_or([true; 2]),
                "rg" | "RG" | "g" | "G" | "k" | "K" | "sc" | "SC" | "scn" | "SCN" => {
                    black[usize::from(key.as_bytes()[0].is_ascii_uppercase())] = match key {
                        "k" | "K" => op
                            .operands
                            .last()
                            .and_then(|v| v.as_float().ok())
                            .is_some_and(|k| k >= 0.9),
                        _ => op
                            .operands
                            .iter()
                            .all(|v| v.as_float().is_ok_and(|n| n <= 0.1)),
                    }
                }
                _ => {}
            }
            let mark = matches!(key, "Tj" | "TJ" | "'" | "\"")
                || self.line_art
                    && matches!(key, "S" | "s" | "B" | "b" | "B*" | "b*" | "f" | "F" | "f*");
            if mark {
                ops.push(Operation::new("q", vec![]));
                if !self.only_black || black[0] {
                    ops.push(paint("rg", self.ink))
                }
                if !self.only_black || black[1] {
                    ops.push(paint("RG", self.ink))
                }
            }
            ops.push(op);
            if mark {
                ops.push(Operation::new("Q", vec![]))
            }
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
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Preview {
    doc: Option<usize>,
    page: Option<u32>,
    max_side: Option<u32>,
}
pub(super) fn raster(session: &Session, value: Value) -> Result<(Raster, u32), String> {
    let options: Preview = input("render_preview", value)?;
    let doc = options
        .doc
        .or_else(|| {
            if session.documents.len() == 1 {
                session.documents.keys().next().copied()
            } else {
                None
            }
        })
        .ok_or("select one document")?;
    let limit = options.max_side.unwrap_or(1024);
    if !(1..=4096).contains(&limit) {
        return Err("Choose max_side in the range 1–4096".into());
    }
    Ok((
        Raster {
            doc,
            page: options.page.unwrap_or(1),
            dpi: None,
            hide_text_block: None,
            hide_added_text: None,
        },
        limit,
    ))
}
