//! PDF serialization for the guide's fixed page structure.

use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{BufWriter, Seek, Write as _};
use std::path::Path;

use anyhow::{Context, Result, ensure};
use flate2::{Compression, write::ZlibEncoder};

use super::{CHAPTERS, Canvas, HEIGHT, INK, WIDTH, contents_row, literal, rgb};

type Obj = usize;

#[derive(Default)]
struct Objects {
    bodies: Vec<Vec<u8>>,
}

impl Objects {
    fn reserve(&mut self) -> Obj {
        self.add(Vec::new())
    }

    fn add(&mut self, body: impl Into<Vec<u8>>) -> Obj {
        self.bodies.push(body.into());
        self.bodies.len()
    }

    fn set(&mut self, id: Obj, body: String) {
        self.bodies[id - 1] = body.into_bytes();
    }

    fn stream(&mut self, dictionary: &str, contents: &str) -> Result<Obj> {
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(contents.as_bytes())?;
        let compressed = encoder.finish()?;
        let mut body = format!(
            "<< {dictionary} /Filter /FlateDecode /Length {} >>\nstream\n",
            compressed.len()
        )
        .into_bytes();
        body.extend(compressed);
        body.extend(b"\nendstream");
        Ok(self.add(body))
    }

    fn write(&self, mut output: BufWriter<File>, catalog: Obj, info: Obj) -> Result<()> {
        output.write_all(b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n")?;
        let mut offsets = Vec::with_capacity(self.bodies.len());
        for (index, body) in self.bodies.iter().enumerate() {
            ensure!(!body.is_empty(), "PDF object {} is empty", index + 1);
            offsets.push(output.stream_position()?);
            writeln!(output, "{} 0 obj", index + 1)?;
            output.write_all(body)?;
            output.write_all(b"\nendobj\n")?;
        }
        let xref = output.stream_position()?;
        let size = self.bodies.len() + 1;
        writeln!(output, "xref\n0 {size}\n0000000000 65535 f ")?;
        for offset in offsets {
            writeln!(output, "{offset:010} 00000 n ")?;
        }
        writeln!(
            output,
            "trailer\n<< /Size {size} /Root {catalog} 0 R /Info {info} 0 R >>\nstartxref\n{xref}\n%%EOF"
        )?;
        output.flush()?;
        Ok(())
    }
}

fn refs(ids: &[Obj]) -> String {
    let mut result = String::new();
    for id in ids {
        write!(result, " {id} 0 R").unwrap();
    }
    result
}

fn fonts(objects: &mut Objects) -> (Obj, Obj) {
    let mut resources = String::new();
    let mut helvetica = 0;
    for (name, face) in [
        ("Helv", "Helvetica"),
        ("Bold", "Helvetica-Bold"),
        ("Serif", "Times-Roman"),
        ("Italic", "Times-Italic"),
    ] {
        let font = objects.add(format!(
            "<< /Type /Font /Subtype /Type1 /BaseFont /{face} /Encoding /WinAnsiEncoding >>"
        ));
        write!(resources, " /{name} {font} 0 R").unwrap();
        if name == "Helv" {
            helvetica = font;
        }
    }
    (objects.add(format!("<<{resources} >>")), helvetica)
}

fn sky(objects: &mut Objects) -> Obj {
    let colors = [0xd0cee2, 0xeee4e1, super::PAPER];
    let functions = colors
        .windows(2)
        .map(|pair| {
            objects.add(format!(
                "<< /FunctionType 2 /Domain [0 1] /C0 [{}] /C1 [{}] /N 1 >>",
                rgb(pair[0]),
                rgb(pair[1])
            ))
        })
        .collect::<Vec<_>>();
    let stitched = objects.add(format!(
        "<< /FunctionType 3 /Domain [0 1] /Functions [{} ] /Bounds [0.5] /Encode [0 1 0 1] >>",
        refs(&functions)
    ));
    objects.add(format!(
        "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 325 0 535] \
         /Function {stitched} 0 R /Extend [true true] >>"
    ))
}

fn outlines(objects: &mut Objects, pages: &[Obj; 6]) -> Obj {
    let outline = objects.reserve();
    let bookmarks = CHAPTERS.map(|_| objects.reserve());
    for (index, title) in CHAPTERS.iter().enumerate() {
        let id = bookmarks[index];
        let page = pages[index];
        let title = literal(title, 0x90);
        let mut item = format!("<< /Title ({title}) /Parent {outline} 0 R /Dest [{page} 0 R /Fit]");
        if index > 0 {
            write!(item, " /Prev {} 0 R", bookmarks[index - 1]).unwrap();
        }
        if let Some(next) = bookmarks.get(index + 1) {
            write!(item, " /Next {next} 0 R").unwrap();
        }
        item.push_str(" >>");
        objects.set(id, item);
    }
    let [first, .., last] = bookmarks;
    objects.set(
        outline,
        format!(
            "<< /Type /Outlines /First {first} 0 R /Last {last} 0 R /Count {} >>",
            CHAPTERS.len()
        ),
    );
    outline
}

fn note(objects: &mut Objects, y: u16, text: &str) -> Obj {
    let end = y + 15;
    objects.add(format!(
        "<< /Type /Annot /Subtype /Text /Rect [539 {y} 554 {end}] \
         /QuadPoints [539 {y} 554 {y} 539 {end} 554 {end}] /C [0 0 0] /Contents ({}) >>",
        literal(text, 0x90)
    ))
}

fn form(objects: &mut Objects, page: Obj, helvetica: Obj) -> Result<(Obj, Obj)> {
    let background = rgb(0xeeedf6);
    let border = rgb(0x858db4);
    let appearance = objects.stream(
        &format!(
            "/Type /XObject /Subtype /Form /FormType 1 /BBox [0 0 498 207] \
             /Resources << /Font << /Helv {helvetica} 0 R >> >>"
        ),
        &format!(
            "{background} rg\n0 0 498 207 re f\n{border} RG\n0.65 w\n0.325 0.325 497.35 206.35 re s\n\
             /Tx BMC\nq\n1.3 1.3 495.4 204.4 re W n\n0 g 0 G\nQ\nEMC\n"
        ),
    )?;
    let widget = objects.add(format!(
        "<< /Type /Annot /Subtype /Widget /P {page} 0 R /Rect [57 178 555 385] /F 4 \
         /FT /Tx /Ff 4096 /MaxLen 1500 /T (field_observation) /TU (Your field observation) \
         /V () /DV () /DA (/Helv 12 Tf {} rg) /BS << /S /S /W 0.65 >> \
         /MK << /BC [{border}] /BG [{background}] >> /AP << /N {appearance} 0 R >> >>",
        rgb(INK)
    ));
    let form = objects.add(format!(
        "<< /Fields [{widget} 0 R] /DR << /Font << /Helv {helvetica} 0 R >> >> /DA (/Helv 0 Tf 0 g) >>"
    ));
    Ok((form, widget))
}

pub(super) fn save(output: &Path, canvases: [Canvas; 6]) -> Result<()> {
    let mut objects = Objects::default();
    let catalog = objects.reserve();
    let page_tree = objects.reserve();
    let pages = CHAPTERS.map(|_| objects.reserve());
    let (fonts, helvetica) = fonts(&mut objects);
    let sky = sky(&mut objects);
    let outlines = outlines(&mut objects, &pages);
    let (form, widget) = form(&mut objects, pages[5], helvetica)?;
    let mut annots: [Vec<Obj>; 6] = Default::default();
    for (index, page) in pages[2..].iter().enumerate() {
        let y = contents_row(index);
        annots[1].push(objects.add(format!(
            "<< /Type /Annot /Subtype /Link /Border [0 0 0] /Contents () \
             /Dest [{page} 0 R /Fit] /Rect [56 {} 337 {}] >>",
            y - 26.0,
            y + 21.0
        )));
    }
    annots[2].push(note(
        &mut objects,
        251,
        "Sketch the same cloud edge twice. Keep the notch in the same place on both sketches.",
    ));
    annots[4].push(note(
        &mut objects,
        246,
        "Choose one feature that will still be there when the snow melts.",
    ));
    annots[5].push(widget);

    for (index, canvas) in canvases.into_iter().enumerate() {
        let mut resources = format!("/Font {fonts} 0 R");
        if index == 0 {
            write!(resources, " /Shading << /Sky {sky} 0 R >>").unwrap();
        }
        if !canvas.alphas.is_empty() {
            resources.push_str(" /ExtGState <<");
            for (id, (channel, value)) in canvas.alphas.iter().enumerate() {
                write!(resources, " /Alpha{id} << /{channel} {value:.9} >>").unwrap();
            }
            resources.push_str(" >>");
        }
        let annotations = if annots[index].is_empty() {
            String::new()
        } else {
            format!(" /Annots [{} ]", refs(&annots[index]))
        };
        let content = objects.stream("", &canvas.ops)?;
        objects.set(
            pages[index],
            format!(
                "<< /Type /Page /Parent {page_tree} 0 R /Contents {content} 0 R \
             /MediaBox [0 0 {WIDTH} {HEIGHT}] /Resources << {resources} >>{annotations} >>"
            ),
        );
    }
    objects.set(
        page_tree,
        format!(
            "<< /Type /Pages /Count {} /Kids [{} ] >>",
            pages.len(),
            refs(&pages)
        ),
    );
    objects.set(
        catalog,
        format!(
            "<< /Type /Catalog /Pages {page_tree} 0 R /AcroForm {form} 0 R /Outlines {outlines} 0 R \
             /Lang (en) /PageMode /UseNone /ViewerPreferences << /DisplayDocTitle true >> >>"
        ),
    );
    let info = objects.add(format!(
        "<< /Title (Alpine Field Notes) /Creator (Baya PDF) \
         /Subject ({}) /CreationDate (D:20000101000000Z) /ModDate (D:20000101000000Z) >>",
        literal("An illustrated walker’s guide to air, trees and snow", 0x90)
    ));

    let parent = output
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent).with_context(|| format!("could not create {}", parent.display()))?;
    let file = tempfile::NamedTempFile::new_in(parent)
        .with_context(|| format!("could not create a temporary file in {}", parent.display()))?;
    objects.write(BufWriter::new(file.reopen()?), catalog, info)?;
    file.persist(output)
        .with_context(|| format!("could not write {}", output.display()))?;
    Ok(())
}
