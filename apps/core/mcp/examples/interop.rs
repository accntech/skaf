//! Round-trip only the generated fixtures in the interoperability test folder.
//! The independent readers in scripts/check-interop.py check the resulting files.
use anyhow::{Context, Result, ensure};
use skaf_docs_engine::io;
use skaf_pdf_engine::Session;
use skaf_slides_engine::{PresentationEditor, ShapeBounds};
use std::{fs, io::Write, path::PathBuf, sync::Arc};

fn main() -> Result<()> {
    let root = PathBuf::from(
        std::env::args_os()
            .nth(1)
            .context("Missing fixture directory.")?,
    );
    let write = |name: &str, data: &[u8]| fs::File::create_new(root.join(name))?.write_all(data);
    let mut pdf = Session::new();
    pdf.set_javascript(false);
    let id = pdf.open(
        "input.pdf",
        None,
        Arc::new(fs::read(root.join("input.pdf"))?),
        None,
    )?;
    let bytes = pdf.save_full_bytes(id)?;
    pdf.check_save(id, &bytes)?;
    write("copy.pdf", &bytes)?;

    let book = io::open_bytes("input.docx", &fs::read(root.join("input.docx"))?)
        .map_err(anyhow::Error::msg)?;
    write(
        "copy.docx",
        &io::save_bytes("copy.docx", &book).map_err(anyhow::Error::msg)?,
    )?;

    let input = fs::read(root.join("input.pptx"))?;
    let mut slides = PresentationEditor::open(&input)?;
    let layout = slides.slide_layout(0)?;
    let shape = layout
        .shapes
        .iter()
        .find(|s| s.name == "Move me")
        .context("Missing shape.")?;
    ensure!(shape.editable, "The generated text box should be editable.");
    slides.set_shape_bounds(
        0,
        shape.id,
        ShapeBounds {
            x: 914400,
            ..shape.bounds
        },
    )?;
    slides.insert_text_box(
        0,
        ShapeBounds {
            x: 914400,
            y: 3657600,
            width: 1828800,
            height: 457200,
        },
        "Added by Skaf",
    )?;
    write("layout.pptx", &slides.save_bytes()?)?;
    Ok(())
}
