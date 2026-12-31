//! Inspect PowerPoint and OpenDocument decks and edit PowerPoint slides.

use archive::Budget;
use opc::{LazyPackage, Limits};
use xml_tree::{Canonical, Doctype, El, Node, Options};

mod new;
pub use new::new_presentation;

mod deck;
pub use deck::{
    SlideLayoutChoice, add_slide, apply_slide_layout, delete_slide, duplicate_slide, move_slide,
    set_speaker_notes, slide_layout_choices, speaker_notes,
};

mod deckcraft;
pub use deckcraft::{DeckCraftPreview, DeckCraftPreviewError};

mod editing;
pub use editing::{PresentationEditor, SlideCommand, SlideCommandResult, TextStyle};

mod layout;
pub use layout::{
    Align, EMU_PER_POINT, Geometry, PictureData, PictureFormat, ShapeBounds, SlideLayout,
    SlideParagraph, SlidePicture, SlideRun, SlideShape, Vertical,
};

const MAX_PACKAGE_BYTES: usize = 256 << 20;
const MAX_SLIDES: usize = 10_000;
const MAX_TEXT: u64 = 32 << 20;
const PACKAGE_LIMITS: Limits = Limits::new(20_000, 16 << 20, 128 << 20);

const OOXML: Canonical<'static> = Canonical::new(&[
    (
        "p14",
        "http://schemas.microsoft.com/office/powerpoint/2010/main",
    ),
    (
        "p",
        "http://schemas.openxmlformats.org/presentationml/2006/main",
    ),
    ("p", "http://purl.oclc.org/ooxml/presentationml/main"),
    ("a", "http://schemas.openxmlformats.org/drawingml/2006/main"),
    ("a", "http://purl.oclc.org/ooxml/drawingml/main"),
    (
        "r",
        "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
    ),
    (
        "r",
        "http://purl.oclc.org/ooxml/officeDocument/relationships",
    ),
]);
const ODF: Canonical<'static> = Canonical::new(&[
    ("office", "urn:oasis:names:tc:opendocument:xmlns:office:1.0"),
    ("draw", "urn:oasis:names:tc:opendocument:xmlns:drawing:1.0"),
    ("text", "urn:oasis:names:tc:opendocument:xmlns:text:1.0"),
    (
        "presentation",
        "urn:oasis:names:tc:opendocument:xmlns:presentation:1.0",
    ),
]);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Format {
    PowerPoint,
    OpenDocument,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SlideSize {
    pub width_emu: u64,
    pub height_emu: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Slide {
    pub name: Option<String>,
    pub title: Option<String>,
    pub paragraphs: Vec<String>,
    pub hidden: bool,
}

#[derive(Clone, Debug)]
pub struct Presentation {
    format: Format,
    slide_size: Option<SlideSize>,
    slides: Vec<Slide>,
    parts: Vec<String>,
    write_protected: bool,
    main_part: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("The presentation exceeds 256 MiB.")]
    TooLarge,
    #[error("The presentation contains more than {MAX_SLIDES} slides.")]
    TooManySlides,
    #[error("The presentation exceeds the text limit.")]
    TextLimit,
    #[error("The package does not contain a supported presentation.")]
    Unsupported,
    #[error("The presentation is missing a valid part for slide {0}.")]
    MissingSlide(usize),
    #[error("Cannot edit the presentation. {0}")]
    Edit(&'static str),
    #[error("No slide at index {0}.")]
    SlideIndex(usize),
    #[error("No paragraph at index {1} on slide {0}.")]
    ParagraphIndex(usize, usize),
    #[error(transparent)]
    Package(#[from] opc::Error),
}

impl Presentation {
    pub fn open(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_PACKAGE_BYTES {
            return Err(Error::TooLarge);
        }
        let mut package = LazyPackage::open(bytes, &PACKAGE_LIMITS)?;
        if package.read_limited("mimetype", 256)?.is_some_and(|mime| {
            matches!(
                mime.as_slice(),
                b"application/vnd.oasis.opendocument.presentation"
                    | b"application/vnd.oasis.opendocument.presentation-template"
            )
        }) {
            read_odf(&mut package)
        } else {
            read_powerpoint(&mut package)
        }
    }

    pub fn format(&self) -> Format {
        self.format
    }

    pub fn slide_size(&self) -> Option<SlideSize> {
        self.slide_size
    }

    pub fn slides(&self) -> &[Slide] {
        &self.slides
    }
}

fn xml(names: &'static Canonical<'static>) -> Options<'static> {
    Options {
        doctype: Doctype::Reject,
        ..Options::canonical(names).strict()
    }
}

fn read_powerpoint(package: &mut LazyPackage<'_>) -> Result<Presentation, Error> {
    let main = package
        .rels("")?
        .list
        .into_iter()
        .find(|link| !link.external && link.kind() == "officeDocument")
        .ok_or(Error::Unsupported)?
        .target;
    let options = xml(&OOXML);
    let root = package
        .read_xml(&main, &options)?
        .filter(|root| root.is("p:presentation"))
        .ok_or(Error::Unsupported)?;
    let slide_size = root.child("p:sldSz").and_then(|size| {
        let width = size.attr("cx")?.parse().ok()?;
        let height = size.attr("cy")?.parse().ok()?;
        (width > 0 && height > 0).then_some(SlideSize {
            width_emu: width,
            height_emu: height,
        })
    });
    let rels = package.rels(&main)?;
    let mut slides = Vec::new();
    let mut parts = Vec::new();
    let mut budget = Budget::new("Presentation text", MAX_TEXT);
    if let Some(list) = root.child("p:sldIdLst") {
        for (index, entry) in list.children("p:sldId").enumerate() {
            if index >= MAX_SLIDES {
                return Err(Error::TooManySlides);
            }
            let missing = || Error::MissingSlide(index + 1);
            let link = entry
                .attr("r:id")
                .and_then(|id| rels.by_id(id))
                .filter(|link| !link.external && link.kind() == "slide")
                .ok_or_else(missing)?;
            let part = package
                .canonical(&link.target)
                .or_else(|| package.canonical(&opc::percent_decode(&link.target)))
                .ok_or_else(missing)?;
            let slide = package
                .read_xml(&part, &options)?
                .filter(|slide| slide.is("p:sld"))
                .ok_or_else(missing)?;
            slides.push(powerpoint_slide(&slide, &mut budget)?);
            parts.push(part);
        }
    }
    Ok(Presentation {
        format: Format::PowerPoint,
        slide_size,
        slides,
        parts,
        write_protected: root.child("p:modifyVerifier").is_some(),
        main_part: Some(main),
    })
}

fn powerpoint_slide(root: &El, budget: &mut Budget) -> Result<Slide, Error> {
    let hidden = matches!(root.attr("show"), Some("0" | "false"));
    let body = root.child("p:cSld");
    let name = copy_attr(body.and_then(|el| el.attr("name")), budget)?;
    let title_shape = body
        .into_iter()
        .flat_map(El::descendants)
        .filter(|shape| shape.is("p:sp"))
        .find(|shape| {
            let placeholder = shape
                .child("p:nvSpPr")
                .and_then(|nv| nv.child("p:nvPr"))
                .and_then(|nv| nv.child("p:ph"));
            matches!(
                placeholder.and_then(|ph| ph.attr("type")),
                Some("title" | "ctrTitle")
            )
        });
    let title = title_shape
        .and_then(|shape| shape.descendants().find(|el| el.is("a:p")))
        .map(|el| text(el, Format::PowerPoint, budget))
        .transpose()?
        .filter(|title| !title.is_empty());
    let paragraphs = paragraphs(
        body.into_iter()
            .flat_map(El::descendants)
            .filter(|el| el.is("a:p")),
        Format::PowerPoint,
        budget,
    )?;
    Ok(Slide {
        name,
        title,
        paragraphs,
        hidden,
    })
}

fn read_odf(package: &mut LazyPackage<'_>) -> Result<Presentation, Error> {
    let root = package
        .read_xml("content.xml", &xml(&ODF))?
        .filter(|root| root.is("office:document-content"))
        .ok_or(Error::Unsupported)?;
    let body = root
        .child("office:body")
        .and_then(|body| body.child("office:presentation"))
        .ok_or(Error::Unsupported)?;
    let mut budget = Budget::new("Presentation text", MAX_TEXT);
    let mut slides = Vec::new();
    for page in body.children("draw:page") {
        if slides.len() >= MAX_SLIDES {
            return Err(Error::TooManySlides);
        }
        let name = copy_attr(page.attr("draw:name"), &mut budget)?;
        let title_shape = page
            .children("draw:frame")
            .find(|el| el.attr("presentation:class") == Some("title"));
        let title = title_shape
            .and_then(|el| {
                el.descendants()
                    .find(|el| el.is("text:p") || el.is("text:h"))
            })
            .map(|el| text(el, Format::OpenDocument, &mut budget))
            .transpose()?
            .filter(|title| !title.is_empty());
        let mut paragraphs = Vec::new();
        odf_paragraphs(page, &mut paragraphs, &mut budget)?;
        let hidden = page.attr("presentation:visibility") == Some("hidden");
        slides.push(Slide {
            name,
            title,
            paragraphs,
            hidden,
        });
    }
    Ok(Presentation {
        format: Format::OpenDocument,
        slide_size: None,
        slides,
        parts: Vec::new(),
        write_protected: false,
        main_part: None,
    })
}

fn odf_paragraphs(root: &El, output: &mut Vec<String>, budget: &mut Budget) -> Result<(), Error> {
    for child in root.elements() {
        match child.name.as_str() {
            "text:p" | "text:h" => push_paragraph(child, Format::OpenDocument, output, budget)?,
            "office:annotation" | "presentation:notes" => {}
            _ => odf_paragraphs(child, output, budget)?,
        }
    }
    Ok(())
}

fn copy_attr(value: Option<&str>, budget: &mut Budget) -> Result<Option<String>, Error> {
    value
        .map(|s| {
            budget.charge_len(s.len()).map_err(|_| Error::TextLimit)?;
            Ok(s.to_owned())
        })
        .transpose()
}

fn paragraphs<'a>(
    elements: impl IntoIterator<Item = &'a El>,
    format: Format,
    budget: &mut Budget,
) -> Result<Vec<String>, Error> {
    let mut output = Vec::new();
    for el in elements {
        push_paragraph(el, format, &mut output, budget)?;
    }
    Ok(output)
}

fn push_paragraph(
    el: &El,
    format: Format,
    output: &mut Vec<String>,
    budget: &mut Budget,
) -> Result<(), Error> {
    let value = text(el, format, budget)?;
    if !value.is_empty() {
        budget
            .charge_len(size_of::<String>())
            .map_err(|_| Error::TextLimit)?;
        output.push(value);
    }
    Ok(())
}

fn text(el: &El, format: Format, budget: &mut Budget) -> Result<String, Error> {
    let mut output = String::new();
    match format {
        Format::PowerPoint => {
            for child in el.elements() {
                match child.name.as_str() {
                    "a:r" | "a:fld" => {
                        if let Some(t) = child.child_text("a:t") {
                            append(&mut output, &t, budget)?;
                        }
                    }
                    "a:br" => append(&mut output, "\n", budget)?,
                    _ => {}
                }
            }
        }
        Format::OpenDocument => odf_text(el, &mut output, budget)?,
    }
    Ok(output)
}

fn odf_text(el: &El, output: &mut String, budget: &mut Budget) -> Result<(), Error> {
    for child in &el.children {
        match child {
            Node::Text(s) | Node::CData(s) => append(output, s, budget)?,
            Node::El(child) => match child.name.as_str() {
                "text:s" => {
                    let count = child
                        .attr("text:c")
                        .map_or(Ok(1), str::parse)
                        .map_err(|_| Error::TextLimit)?;
                    budget.charge_len(count).map_err(|_| Error::TextLimit)?;
                    output.extend(std::iter::repeat_n(' ', count));
                }
                "text:tab" => append(output, "\t", budget)?,
                "text:line-break" => append(output, "\n", budget)?,
                "office:annotation" => {}
                _ => odf_text(child, output, budget)?,
            },
            _ => {}
        }
    }
    Ok(())
}

fn append(output: &mut String, value: &str, budget: &mut Budget) -> Result<(), Error> {
    budget
        .charge_len(value.len())
        .map_err(|_| Error::TextLimit)?;
    output.push_str(value);
    Ok(())
}

#[cfg(test)]
mod tests;
