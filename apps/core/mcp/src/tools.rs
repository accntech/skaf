use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use skaf_docs_engine::{
    doc::{Document as WordDocument, StoryRef},
    io,
};
use skaf_pdf_engine::{Document, Session};
use std::{path::Path, sync::Arc};

use crate::files::Folder;

mod sheets;
mod slides;

pub struct Tools {
    pub(crate) desktop: Option<desktop_control::Client>,
    pub(crate) read: Folder,
    pub(crate) write: Option<Folder>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input<'a> {
    path: &'a str,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page<'a> {
    path: &'a str,
    page: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sheet<'a> {
    path: &'a str,
    sheet: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Text<'a> {
    path: &'a str,
    text: &'a str,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SlideEdit<'a> {
    path: &'a str,
    output: &'a str,
    page: usize,
    paragraph: usize,
    text: &'a str,
}

fn index(number: usize) -> Result<usize> {
    number.checked_sub(1).context("Numbers start at one.")
}

impl Tools {
    pub fn list(&self) -> Vec<Value> {
        let path =
            || json!({"path":{"type":"string","description":"Path relative to the input folder."}});
        let mut tools = vec![
            tool(
                "pdf_info",
                "Read a PDF’s page count and properties.",
                path(),
                &["path"],
                true,
            ),
            tool(
                "pdf_page_text",
                "Read the words on a PDF page.",
                json!({"path":{"type":"string"},"page":{"type":"integer","minimum":1}}),
                &["path", "page"],
                true,
            ),
            tool(
                "docs_text",
                "Read body text from a supported word-processing file.",
                path(),
                &["path"],
                true,
            ),
            tool(
                "workbook_sheets",
                "List the worksheets in a supported workbook.",
                path(),
                &["path"],
                true,
            ),
            tool(
                "workbook_verify",
                "Compare native formula results against the saved XLSX or XLSM caches. Reports up to 100 mismatches without changing the file.",
                path(),
                &["path"],
                true,
            ),
            tool(
                "workbook_cell",
                "Read a value, formula, saved cache and calculation state at an absolute XLSX or XLSM cell address. Sheet, row and column start at one.",
                json!({"path":{"type":"string"},"sheet":{"type":"integer","minimum":1},"row":{"type":"integer","minimum":1},"column":{"type":"integer","minimum":1}}),
                &["path", "sheet", "row", "column"],
                true,
            ),
            tool(
                "workbook_range",
                "Read an absolute rectangle including blank cells and formula states. Use next_row or next_column to page. Coordinates start at one.",
                json!({"path":{"type":"string"},"sheet":{"type":"integer","minimum":1},"row":{"type":"integer","minimum":1},"column":{"type":"integer","minimum":1},"rows":{"type":"integer","minimum":1,"maximum":64},"columns":{"type":"integer","minimum":1,"maximum":64}}),
                &["path", "sheet", "row", "column", "rows", "columns"],
                true,
            ),
            tool(
                "workbook_rows",
                "Preview up to 100 populated rows with their source row numbers. Sheet and row numbers start at one.",
                json!({"path":{"type":"string"},"sheet":{"type":"integer","minimum":1}}),
                &["path", "sheet"],
                true,
            ),
            tool(
                "slides_layout",
                "Read PPTX slide and shape coordinates in English Metric Units (914400 per inch). Page numbers start at one.",
                json!({"path":{"type":"string"},"page":{"type":"integer","minimum":1}}),
                &["path", "page"],
                true,
            ),
            tool(
                "slides_text",
                "Read text from one slide in a supported presentation. Slide numbers start at one.",
                json!({"path":{"type":"string"},"page":{"type":"integer","minimum":1}}),
                &["path", "page"],
                true,
            ),
        ];
        if self.desktop.is_some() {
            tools.extend([
                tool(
                    "desktop_present",
                    "Open a detached PDF or DOCX copy in the connected Skaf window.",
                    path(),
                    &["path"],
                    false,
                ),
                tool(
                    "desktop_status",
                    "Read page count, current page and save status of the presented copy.",
                    json!({}),
                    &[],
                    true,
                ),
                tool(
                    "desktop_go_to_page",
                    "Go to a page of the presented copy. Page numbers start at one.",
                    json!({"page":{"type":"integer","minimum":1}}),
                    &["page"],
                    false,
                ),
            ]);
        }
        if self.write.is_some() {
            tools.extend([
                tool("workbook_set_range","Save an XLSX or XLSM copy after atomically applying a rectangle of literal values. Null clears a cell. Coordinates start at one.",
                    json!({"path":{"type":"string"},"output":{"type":"string"},"sheet":{"type":"integer","minimum":1},"row":{"type":"integer","minimum":1},"column":{"type":"integer","minimum":1},"values":{"type":"array","minItems":1,"maxItems":64,"items":{"type":"array","minItems":1,"maxItems":64,"items":{"type":["string","number","boolean","null"]}}}}),
                    &["path","output","sheet","row","column","values"], false),
                tool("workbook_set_cell", "Save an XLSX or XLSM copy with one literal cell changed. Sheet, row and column start at one. Null clears a cell.",
                    json!({"path":{"type":"string"},"output":{"type":"string"},"sheet":{"type":"integer","minimum":1},"row":{"type":"integer","minimum":1},"column":{"type":"integer","minimum":1},"value":{"type":["string","number","boolean","null"]}}),
                    &["path","output","sheet","row","column","value"], false),
                tool("slides_set_shape","Save a PPTX copy with new bounds for one editable shape. Use slides_layout for IDs and dimensions.",
                    slides::properties(true), &["path","output","page","shape","x","y","width","height"],false),
                tool("slides_insert_text_box","Save a PPTX copy with a new text box. Use slides_layout for dimensions.",
                    slides::properties(false),&["path","output","page","text","x","y","width","height"],false),
                tool("slides_set_paragraph", "Save a PPTX copy with a visible text paragraph changed. Slide and paragraph numbers start at one.",
                    json!({"path":{"type":"string"},"output":{"type":"string"},"page":{"type":"integer","minimum":1},"paragraph":{"type":"integer","minimum":1},"text":{"type":"string"}}),
                    &["path","output","page","paragraph","text"], false),
                tool(
                    "pdf_create",
                    "Create a blank, one-page PDF in the output folder.",
                    json!({"path":{"type":"string"}}),
                    &["path"],
                    false,
                ),
                tool(
                    "docs_create",
                    "Create a DOCX from plain text in the output folder.",
                    json!({"path":{"type":"string"},"text":{"type":"string"}}),
                    &["path", "text"],
                    false,
                ),
            ]);
        }
        tools
    }

    pub fn call(&self, name: &str, args: &Value) -> Result<Value> {
        match name {
            "desktop_present" | "desktop_status" | "desktop_go_to_page" => self.live(name, args),
            "workbook_set_cell" | "workbook_set_range" => self.write_cells(name, args),
            "workbook_verify" => {
                let Input { path } = Input::deserialize(args)?;
                sheets::verify(self.read.read(path)?)
            }
            "slides_layout" => self.slide_layout(args),
            "slides_set_shape" | "slides_insert_text_box" => self.write_shape(name, args),
            "slides_set_paragraph" => {
                let edit = SlideEdit::deserialize(args)?;
                self.create(edit.output, "pptx", || {
                    let bytes = self.read.read(edit.path)?;
                    let mut editor = skaf_slides_engine::PresentationEditor::open(&bytes)?;
                    editor.execute(skaf_slides_engine::SlideCommand::SetParagraph {
                        slide: index(edit.page)?,
                        paragraph: index(edit.paragraph)?,
                        text: edit.text.to_owned(),
                    })?;
                    Ok(editor.save_bytes()?)
                })
            }
            "pdf_info" => {
                let Input { path } = Input::deserialize(args)?;
                self.pdf(path, |doc| Ok(json!({"pages":doc.info.pages.len(),"encrypted":doc.info.encrypted,"tagged":doc.info.tagged})))
            }
            "pdf_page_text" => {
                let Page { path, page } = Page::deserialize(args)?;
                self.pdf(path, |doc| {
                    doc.check_copying()?;
                    let index = page
                        .checked_sub(1)
                        .filter(|&index| index < doc.info.pages.len())
                        .context("Choose an existing PDF page.")?;
                    let words = doc.words_on_pages(&[index]);
                    let text = words
                        .iter()
                        .map(|word| word.text.as_str())
                        .collect::<Vec<_>>()
                        .join(" ");
                    Ok(text_result(&text))
                })
            }
            "docs_text" => {
                let Input { path } = Input::deserialize(args)?;
                let name = Path::new(path)
                    .file_name()
                    .and_then(|name| name.to_str())
                    .context("Choose a document filename.")?;
                let bytes = self.read.read(path)?;
                let book = io::open_bytes(name, &bytes).map_err(anyhow::Error::msg)?;
                Ok(text_result(&book.plain_text(StoryRef::Body)))
            }
            "workbook_sheets" => {
                let Input { path } = Input::deserialize(args)?;
                let bytes = self.read.read(path)?;
                let workbook = skaf_sheets_engine::Workbook::open(&bytes)?;
                let sheets = workbook.sheet_names();
                Ok(
                    json!({"sheets":sheets.iter().take(100).map(|name| bounded(name)).collect::<Vec<_>>(),"total":sheets.len()}),
                )
            }
            "workbook_cell" | "workbook_range" => self.read_cells(name, args),
            "workbook_rows" => {
                const ROWS: usize = 100;
                const COLUMNS: usize = 30;
                const CELL_LENGTH: usize = 80;
                let Sheet { path, sheet } = Sheet::deserialize(args)?;
                let bytes = self.read.read(path)?;
                if Path::new(path).extension().is_some_and(|ext| {
                    ext.eq_ignore_ascii_case("xlsx") || ext.eq_ignore_ascii_case("xlsm")
                }) {
                    return sheets::preview(bytes, index(sheet)?);
                }
                let workbook = skaf_sheets_engine::Workbook::open(&bytes)?;
                let index = sheet
                    .checked_sub(1)
                    .context("Choose a sheet number of at least one.")?;
                let worksheet = workbook.read_sheet(index)?;
                let mut truncated = worksheet.rows.len() > ROWS;
                let rows: Vec<Vec<_>> = worksheet
                    .rows
                    .iter()
                    .take(ROWS)
                    .map(|row| {
                        truncated |= row.len() > COLUMNS;
                        row.iter()
                            .take(COLUMNS)
                            .map(|cell| {
                                let value = truncate(cell, CELL_LENGTH);
                                truncated |= value.len() < cell.len();
                                value
                            })
                            .collect()
                    })
                    .collect();
                Ok(
                    json!({"sheet":bounded(&worksheet.name),"rows":rows,"row_numbers":worksheet.row_indices.iter().take(ROWS).map(|n|n+1).collect::<Vec<_>>(),"total":worksheet.rows.len(),"truncated":truncated}),
                )
            }
            "slides_text" => {
                let Page { path, page } = Page::deserialize(args)?;
                let bytes = self.read.read(path)?;
                let presentation = skaf_slides_engine::Presentation::open(&bytes)?;
                let slide = page
                    .checked_sub(1)
                    .and_then(|index| presentation.slides().get(index))
                    .context("Choose an existing slide.")?;
                let text = slide.paragraphs.join("\n");
                Ok(
                    json!({"title":slide.title.as_deref().map(bounded),"hidden":slide.hidden,"slides":presentation.slides().len(),"content":text_result(&text)}),
                )
            }
            "pdf_create" => {
                let Input { path } = Input::deserialize(args)?;
                self.create(path, "pdf", || {
                    Ok(Arc::unwrap_or_clone(
                        Session::new().create_blank(612., 792., 1)?,
                    ))
                })
            }
            "docs_create" => {
                let Text { path, text } = Text::deserialize(args)?;
                self.create(path, "docx", || {
                    let book = WordDocument::from_text(text);
                    io::save_bytes("new.docx", &book).map_err(anyhow::Error::msg)
                })
            }
            _ => bail!("Unknown Skaf tool."),
        }
    }

    fn live(&self, name: &str, args: &Value) -> Result<Value> {
        use desktop_control::Action;
        let desktop = self
            .desktop
            .as_ref()
            .context("No desktop window is connected.")?;
        let action = match name {
            "desktop_status" => {
                ensure!(
                    args.is_null() || args.as_object().is_some_and(|o| o.is_empty()),
                    "Status takes no arguments."
                );
                Action::Status
            }
            "desktop_go_to_page" => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct GoTo {
                    page: usize,
                }
                Action::GoTo(index(GoTo::deserialize(args)?.page)?)
            }
            "desktop_present" => {
                let Input { path } = Input::deserialize(args)?;
                let bytes = self.read.read(path)?;
                let extension = Path::new(path)
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or_default();
                if extension.eq_ignore_ascii_case("pdf") && bytes.starts_with(b"%PDF-") {
                    let mut session = Session::new();
                    session.set_javascript(false);
                    let pdf =
                        session.prepare_open("Presented copy.pdf", None, Arc::new(bytes), None)?;
                    Action::PresentPdf(Box::new(pdf))
                } else {
                    ensure!(
                        extension.eq_ignore_ascii_case("docx") && bytes.starts_with(b"PK\x03\x04"),
                        "Choose a PDF or DOCX."
                    );
                    let doc = io::open_bytes("Presented copy.docx", &bytes)
                        .map_err(anyhow::Error::msg)?;
                    Action::PresentDocs(Box::new(doc))
                }
            }
            _ => bail!("Unknown desktop tool."),
        };
        let state = desktop.call(action).map_err(anyhow::Error::msg)?;
        Ok(json!({"kind":state.kind,"page":state.page,"pages":state.pages,"dirty":state.dirty}))
    }

    fn pdf(&self, path: &str, read: impl FnOnce(&Document) -> Result<Value>) -> Result<Value> {
        let bytes = self.read.read(path)?;
        ensure!(bytes.starts_with(b"%PDF-"), "Choose a PDF document.");
        let mut session = Session::new();
        session.set_javascript(false);
        let id = session.open("Document.pdf", None, Arc::new(bytes), None)?;
        read(session.get(id).context("Could not read the PDF.")?)
    }

    fn create(
        &self,
        path: &str,
        suffix: &str,
        encode: impl FnOnce() -> Result<Vec<u8>>,
    ) -> Result<Value> {
        let write = self
            .write
            .as_ref()
            .context("The MCP server has no output folder.")?;
        ensure!(
            Path::new(path)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case(suffix)),
            "Choose a .{suffix} filename."
        );
        write.create(path, &encode()?)?;
        Ok(json!({"path":path}))
    }
}

fn tool(name: &str, description: &str, properties: Value, required: &[&str], read: bool) -> Value {
    json!({"name":name,"description":description,
        "inputSchema":{"type":"object","properties":properties,"required":required,"additionalProperties":false},
        "annotations":{"readOnlyHint":read,"destructiveHint":false,"openWorldHint":false}})
}

fn text_result(text: &str) -> Value {
    let part = truncate(text, 24_000);
    json!({"text":part,"truncated":part.len() < text.len()})
}

fn bounded(text: &str) -> &str {
    truncate(text, 250)
}

fn truncate(text: &str, characters: usize) -> &str {
    &text[..text
        .char_indices()
        .nth(characters)
        .map_or(text.len(), |(index, _)| index)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn office_tools_preserve_originals_and_require_a_new_destination() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let workbook = skaf_sheets_engine::new_workbook()?;
        let slides = skaf_slides_engine::new_presentation()?;
        fs::write(root.join("book.xlsx"), &workbook)?;
        fs::write(root.join("deck.pptx"), &slides)?;
        let mut tools = Tools {
            read: Folder::open(root)?,
            write: None,
            desktop: None,
        };
        let cell = json!({"path":"book.xlsx","output":"copy.xlsx","sheet":1,"row":25,"column":7,"value":"=literal"});
        let paragraph = json!({"path":"deck.pptx","output":"copy.pptx","page":1,"paragraph":2,"text":"New subtitle"});
        for (name, args) in [
            ("workbook_set_cell", &cell),
            ("slides_set_paragraph", &paragraph),
        ] {
            assert!(!tools.list().iter().any(|tool| tool["name"] == name));
            assert!(tools.call(name, args).is_err());
        }
        tools.write = Some(Folder::open(root)?);
        for (name, args) in [
            ("workbook_set_cell", &cell),
            ("slides_set_paragraph", &paragraph),
        ] {
            assert!(tools.list().iter().any(|tool| tool["name"] == name));
            tools.call(name, args)?;
            assert!(tools.call(name, args).is_err());
        }
        let read = |row| {
            tools.call(
                "workbook_cell",
                &json!({"path":"copy.xlsx","sheet":1,"row":row,"column":7}),
            )
        };
        assert_eq!(read(25)?["value"], "=literal");
        assert!(read(24)?["value"].is_null());
        assert!(read(0).is_err());
        let result = tools.call("slides_text", &json!({"path":"copy.pptx","page":1}))?;
        assert_eq!(
            result["content"]["text"],
            "Presentation title\nNew subtitle"
        );
        assert_eq!(fs::read(root.join("book.xlsx"))?, workbook);
        assert_eq!(fs::read(root.join("deck.pptx"))?, slides);
        Ok(())
    }

    #[test]
    fn live_tools_require_an_explicit_window_and_only_send_valid_actions() -> Result<()> {
        use desktop_control::{Action, Status};
        let dir = tempfile::tempdir()?;
        let mut tools = Tools {
            read: Folder::open(dir.path())?,
            write: Some(Folder::open(dir.path())?),
            desktop: None,
        };
        let path = json!({"path":"present.pdf"});
        tools.call("pdf_create", &path)?;
        assert!(!tools.list().iter().any(|t| t["name"] == "desktop_present"));
        assert!(tools.call("desktop_present", &path).is_err());
        let (client, window) = desktop_control::channel();
        tools.desktop = Some(client);
        assert!(
            tools
                .call("desktop_go_to_page", &json!({"page":0}))
                .is_err()
        );
        assert!(tools.call("desktop_status", &path).is_err());
        assert!(
            tools
                .call("desktop_present", &json!({"path":"../present.pdf"}))
                .is_err()
        );
        let host = std::thread::spawn(move || {
            for i in 0..3 {
                let Ok(request) = window.recv_blocking() else {
                    return;
                };
                request.handle(|action| {
                    assert!(matches!(
                        (i, action),
                        (0, Action::PresentPdf(_)) | (1, Action::Status) | (2, Action::GoTo(0))
                    ));
                    Ok(Status {
                        kind: "pdf",
                        page: 1,
                        pages: 1,
                        dirty: false,
                    })
                });
            }
        });
        for (name, args) in [
            ("desktop_present", path),
            ("desktop_status", json!({})),
            ("desktop_go_to_page", json!({"page":1})),
        ] {
            assert_eq!(tools.call(name, &args)?["page"], 1);
        }
        assert!(host.join().is_ok());
        assert!(tools.call("desktop_status", &json!({})).is_err());
        Ok(())
    }
}
