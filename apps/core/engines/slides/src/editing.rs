use std::{
    collections::{BTreeMap, HashSet},
    sync::Arc,
};

use opc::LazyPackage;
use xml_tree::{El, Node};

use crate::{
    Budget, Error, Format, MAX_PACKAGE_BYTES, MAX_TEXT, OOXML, PACKAGE_LIMITS, Presentation,
    ShapeBounds, SlideLayout, layout,
};

const MAX_EDIT_BYTES: usize = 8 << 20;
const MAX_PARAGRAPH_BYTES: usize = 64 << 10;
const MAX_SHAPE_EDITS: usize = 16_384;

#[derive(Clone, Debug)]
struct InsertedTextBox {
    bounds: ShapeBounds,
    text: Arc<str>,
}

#[derive(Clone, Default, Debug)]
struct SlideEdit {
    paragraphs: BTreeMap<usize, Arc<str>>,
    hidden: Option<bool>,
    positions: BTreeMap<u32, ShapeBounds>,
    inserted: BTreeMap<u32, InsertedTextBox>,
}

#[derive(Clone, Debug)]
enum Source<'a> {
    Borrowed(&'a [u8]),
    Shared(Arc<[u8]>),
}

impl AsRef<[u8]> for Source<'_> {
    fn as_ref(&self) -> &[u8] {
        match self {
            Self::Borrowed(bytes) => bytes,
            Self::Shared(bytes) => bytes,
        }
    }
}

/// Stage text, geometry and visibility changes in an existing PPTX package.
#[derive(Clone, Debug)]
pub struct PresentationEditor<'a> {
    source: Source<'a>,
    presentation: Arc<Presentation>,
    slides: Arc<BTreeMap<usize, Arc<SlideEdit>>>,
    text_bytes: usize,
    shape_edits: usize,
}

impl PresentationEditor<'static> {
    /// Share immutable package bytes and the original presentation between editing snapshots.
    pub fn open_shared(bytes: Arc<[u8]>) -> Result<Self, Error> {
        Self::from_source(Source::Shared(bytes))
    }
}

impl<'a> PresentationEditor<'a> {
    pub fn open(bytes: &'a [u8]) -> Result<Self, Error> {
        Self::from_source(Source::Borrowed(bytes))
    }

    fn from_source(source: Source<'a>) -> Result<Self, Error> {
        let bytes = source.as_ref();
        let presentation = Presentation::open(bytes)?;
        let main = presentation
            .main_part
            .as_deref()
            .ok_or(Error::Unsupported)?;
        let mut package = LazyPackage::open(bytes, &PACKAGE_LIMITS)?;
        let types = package.read_limited("[Content_Types].xml", 4 << 20)?;
        let types = types.as_deref().map(opc::ContentTypes::parse);
        let expected =
            "application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml";
        if types
            .as_ref()
            .and_then(|types| types.of(main))
            .is_some_and(|part_type| part_type != expected)
            || package
                .rels(main)?
                .list
                .iter()
                .any(|rel| rel.kind() == "vbaProject")
        {
            return Err(Error::Unsupported);
        }
        if presentation.write_protected {
            return Err(Error::Edit("The presentation is protected."));
        }
        let mut seen = HashSet::new();
        if presentation
            .parts
            .iter()
            .any(|part| !seen.insert(opc::normalize(part)))
        {
            return Err(Error::Edit("Multiple slides share the same package part."));
        }
        Ok(Self {
            source,
            presentation: Arc::new(presentation),
            slides: Arc::default(),
            text_bytes: 0,
            shape_edits: 0,
        })
    }

    /// Read the original slide order and text. Edits use these stable indices.
    pub fn presentation(&self) -> &Presentation {
        &self.presentation
    }

    /// Take the original presentation inspected by the editor.
    pub fn into_presentation(self) -> Presentation {
        Arc::unwrap_or_clone(self.presentation)
    }

    /// Replace a displayed paragraph, keeping existing run styling where
    /// possible. The zero-based paragraph index comes from `Slide::paragraphs`.
    /// Fields and explicit line breaks require a presentation application.
    pub fn set_paragraph(
        &mut self,
        slide: usize,
        paragraph: usize,
        text: &str,
    ) -> Result<(), Error> {
        check_text(text, true)?;
        let part = self.part(slide)?;
        let old = self
            .presentation
            .slides()
            .get(slide)
            .and_then(|slide| slide.paragraphs.get(paragraph))
            .ok_or(Error::ParagraphIndex(slide, paragraph))?;
        let previous = self
            .slides
            .get(&slide)
            .and_then(|edit| edit.paragraphs.get(&paragraph));
        let text_bytes = self.text_bytes - previous.map_or(0, |value| value.len());
        if old == text {
            if previous.is_some() {
                self.edit_mut(slide).paragraphs.remove(&paragraph);
            }
            self.text_bytes = text_bytes;
            return Ok(());
        }
        if text_bytes + text.len() > MAX_EDIT_BYTES {
            return Err(Error::Edit("Too much slide text is staged."));
        }
        if previous.is_none() {
            let mut package = LazyPackage::open(self.source.as_ref(), &PACKAGE_LIMITS)?;
            let canonical = package
                .read_xml(part, &crate::xml(&OOXML))?
                .ok_or(Error::MissingSlide(slide + 1))?;
            let mut budget = Budget::new("Slide text", MAX_TEXT);
            let mut index = 0;
            let mut found = false;
            if let Some(body) = canonical.child("p:cSld") {
                for element in body.descendants().filter(|element| element.is("a:p")) {
                    if crate::text(element, Format::PowerPoint, &mut budget)?.is_empty() {
                        continue;
                    }
                    if index == paragraph {
                        check_paragraph(element)?;
                        found = true;
                        break;
                    }
                    index += 1;
                }
            }
            if !found {
                return Err(Error::ParagraphIndex(slide, paragraph));
            }
        }
        self.text_bytes = text_bytes + text.len();
        self.edit_mut(slide)
            .paragraphs
            .insert(paragraph, text.into());
        Ok(())
    }

    /// Set the slide's hidden flag using its zero-based deck index.
    pub fn set_hidden(&mut self, slide: usize, hidden: bool) -> Result<(), Error> {
        let original = self
            .presentation
            .slides()
            .get(slide)
            .ok_or(Error::SlideIndex(slide))?
            .hidden;
        self.edit_mut(slide).hidden = (hidden != original).then_some(hidden);
        Ok(())
    }

    /// Build a native view of the slide, including the changes staged in this editor.
    pub fn slide_layout(&self, slide: usize) -> Result<SlideLayout, Error> {
        let mut package = LazyPackage::open(self.source.as_ref(), &PACKAGE_LIMITS)?;
        let part = self.part(slide)?;
        let root = if let Some(edit) = self.slides.get(&slide).filter(|edit| !edit.is_empty()) {
            let bytes = self.rewrite_slide(&mut package, slide, part, edit)?;
            opc::editable_xml(part, &bytes, &OOXML)?.1
        } else {
            Self::read_slide(&mut package, slide, part)?
        };
        layout::read_layout(&mut package, part, &root, self.presentation.slide_size())
    }

    /// Move and resize a directly positioned, unlocked shape by its slide-local ID.
    pub fn set_shape_bounds(
        &mut self,
        slide: usize,
        shape_id: u32,
        bounds: ShapeBounds,
    ) -> Result<(), Error> {
        if !bounds.valid() {
            return Err(Error::Edit(
                "Enter a supported position and a positive shape size.",
            ));
        }
        let current = self.slides.get(&slide);
        if current.is_some_and(|edit| edit.inserted.contains_key(&shape_id)) {
            let item = self
                .edit_mut(slide)
                .inserted
                .get_mut(&shape_id)
                .ok_or(Error::Edit("The staged text box could not be located."))?;
            item.bounds = bounds;
            return Ok(());
        }
        if current.is_some_and(|edit| edit.positions.contains_key(&shape_id)) {
            self.edit_mut(slide).positions.insert(shape_id, bounds);
            return Ok(());
        }
        self.check_shape_budget()?;
        let part = self.part(slide)?;
        let mut package = LazyPackage::open(self.source.as_ref(), &PACKAGE_LIMITS)?;
        let canonical = Self::read_slide(&mut package, slide, part)?;
        let shape = layout::find_shape(&canonical, shape_id)
            .ok_or(Error::Edit("The shape no longer exists."))?;
        if !layout::movable(shape) {
            return Err(Error::Edit(
                "This shape has a locked or unsupported position.",
            ));
        }
        self.edit_mut(slide).positions.insert(shape_id, bounds);
        self.shape_edits += 1;
        Ok(())
    }

    /// Add a one-line editable text box and return its ID.
    pub fn insert_text_box(
        &mut self,
        slide: usize,
        bounds: ShapeBounds,
        text: &str,
    ) -> Result<u32, Error> {
        if !bounds.valid() {
            return Err(Error::Edit(
                "Enter a supported position and a positive shape size.",
            ));
        }
        check_text(text, false)?;
        if self.text_bytes + text.len() > MAX_EDIT_BYTES {
            return Err(Error::Edit("Too much slide text is staged."));
        }
        self.check_shape_budget()?;
        let part = self.part(slide)?;
        let edit = self.slides.get(&slide);
        let latest = edit
            .and_then(|edit| edit.inserted.last_key_value())
            .map(|(&id, _)| id);
        let max_id = if let Some(id) = latest {
            id
        } else {
            let mut package = LazyPackage::open(self.source.as_ref(), &PACKAGE_LIMITS)?;
            let root = Self::read_slide(&mut package, slide, part)?;
            let tree = layout::tree(&root).ok_or(Error::Edit("The slide has no shape tree."))?;
            tree.descendants()
                .filter(|el| el.is("p:cNvPr"))
                .filter_map(|el| el.attr_u32("id"))
                .max()
                .unwrap_or(1)
        };
        let id = max_id
            .checked_add(1)
            .ok_or(Error::Edit("The slide has no free shape identifiers."))?;
        self.edit_mut(slide).inserted.insert(
            id,
            InsertedTextBox {
                bounds,
                text: text.into(),
            },
        );
        self.shape_edits += 1;
        self.text_bytes += text.len();
        Ok(id)
    }

    /// Change the text in a staged insertion without changing its shape ID or bounds.
    pub fn set_inserted_text(&mut self, slide: usize, id: u32, text: &str) -> Result<(), Error> {
        check_text(text, false)?;
        let previous = self
            .slides
            .get(&slide)
            .and_then(|edit| edit.inserted.get(&id))
            .ok_or(Error::Edit(
                "The text box was not inserted in this editing session.",
            ))?;
        if previous.text.as_ref() == text {
            return Ok(());
        }
        let text_bytes = self.text_bytes - previous.text.len() + text.len();
        if text_bytes > MAX_EDIT_BYTES {
            return Err(Error::Edit("Too much slide text is staged."));
        }
        let item = self
            .edit_mut(slide)
            .inserted
            .get_mut(&id)
            .ok_or(Error::Edit("The staged text box could not be located."))?;
        item.text = text.into();
        self.text_bytes = text_bytes;
        Ok(())
    }

    fn edit_mut(&mut self, slide: usize) -> &mut SlideEdit {
        Arc::make_mut(Arc::make_mut(&mut self.slides).entry(slide).or_default())
    }

    fn check_shape_budget(&self) -> Result<(), Error> {
        if self.shape_edits >= MAX_SHAPE_EDITS {
            return Err(Error::Edit("Too many shape changes are staged."));
        }
        Ok(())
    }

    pub fn save_bytes(&self) -> Result<Vec<u8>, Error> {
        let mut package = LazyPackage::open(self.source.as_ref(), &PACKAGE_LIMITS)?;
        let mut replacements = BTreeMap::new();
        for (&slide, edit) in self.slides.iter() {
            if !edit.is_empty() {
                let part = self.part(slide)?;
                let updated = self.rewrite_slide(&mut package, slide, part, edit)?;
                replacements.insert(opc::normalize(part), updated);
            }
        }
        let bytes = opc::rewrite_parts(self.source.as_ref(), &PACKAGE_LIMITS, replacements)?;
        if bytes.len() > MAX_PACKAGE_BYTES {
            return Err(Error::TooLarge);
        }
        Ok(bytes)
    }

    fn read_slide(package: &mut LazyPackage<'_>, slide: usize, part: &str) -> Result<El, Error> {
        package
            .read_xml(part, &crate::xml(&OOXML))?
            .ok_or(Error::MissingSlide(slide + 1))
    }

    fn rewrite_slide(
        &self,
        package: &mut LazyPackage<'_>,
        slide: usize,
        part: &str,
        edit: &SlideEdit,
    ) -> Result<Vec<u8>, Error> {
        let bytes = package.read(part)?.ok_or(Error::MissingSlide(slide + 1))?;
        let (mut original, canonical) = opc::editable_xml(part, &bytes, &OOXML)?;
        if let Some(hidden) = edit.hidden {
            original.set_attr("show", if hidden { "0" } else { "1" });
        }
        if !edit.paragraphs.is_empty() {
            let mut budget = Budget::new("Slide text", MAX_TEXT);
            let mut index = 0;
            let mut modified = 0;
            for (original, canonical) in
                element_pairs(&mut original, &canonical).filter(|(_, child)| child.is("p:cSld"))
            {
                modified += replace_paragraphs(
                    original,
                    canonical,
                    &edit.paragraphs,
                    &mut index,
                    &mut budget,
                )?;
            }
            if modified != edit.paragraphs.len() {
                return Err(Error::Edit("A staged paragraph could not be located."));
            }
        }
        // Match the canonical tree before appending the new nodes. Existing
        // branches retain their original namespace prefixes and extensions.
        if !edit.positions.is_empty() || !edit.inserted.is_empty() {
            edit_shapes(&mut original, &canonical, edit)?;
        }
        Ok(opc::encode_xml(&original))
    }

    fn part(&self, slide: usize) -> Result<&str, Error> {
        self.presentation
            .parts
            .get(slide)
            .map(String::as_str)
            .ok_or(Error::SlideIndex(slide))
    }
}

fn check_text(text: &str, allow_empty: bool) -> Result<(), Error> {
    if (!allow_empty && text.is_empty())
        || text.len() > MAX_PARAGRAPH_BYTES
        || text.contains(['\n', '\r'])
        || !text.chars().all(xml_tree::is_xml_char)
    {
        return Err(Error::Edit(
            "Enter one line of valid slide text up to 64 KiB.",
        ));
    }
    Ok(())
}

impl SlideEdit {
    fn is_empty(&self) -> bool {
        self.hidden.is_none()
            && self.paragraphs.is_empty()
            && self.positions.is_empty()
            && self.inserted.is_empty()
    }
}

fn child_pair<'a>(
    original: &'a mut El,
    canonical: &'a El,
    name: &str,
) -> Option<(&'a mut El, &'a El)> {
    element_pairs(original, canonical).find(|(_, child)| child.is(name))
}

fn edit_shapes(original: &mut El, canonical: &El, edit: &SlideEdit) -> Result<(), Error> {
    // The slide root declares its own namespace. Use the corresponding DrawingML
    // namespace for local insertions into both Transitional and Strict files.
    let presentation_ns = original
        .ns_decls()
        .find(|(prefix, _)| *prefix == original.prefix())
        .map(|(_, uri)| uri.to_owned())
        .ok_or(Error::Edit("The slide namespace is missing."))?;
    let drawing_ns = if presentation_ns == "http://purl.oclc.org/ooxml/presentationml/main" {
        "http://purl.oclc.org/ooxml/drawingml/main"
    } else {
        "http://schemas.openxmlformats.org/drawingml/2006/main"
    };
    let missing_tree = || Error::Edit("The slide has no shape tree.");
    let (original, canonical) =
        child_pair(original, canonical, "p:cSld").ok_or_else(missing_tree)?;
    let (original, canonical) =
        child_pair(original, canonical, "p:spTree").ok_or_else(missing_tree)?;
    let mut modified = 0;
    for (shape, spec) in element_pairs(original, canonical) {
        if let Some(bounds) = layout::shape_id(spec).and_then(|id| edit.positions.get(&id)) {
            let missing = || Error::Edit("A staged shape could not be located.");
            let (props, spec) = child_pair(shape, spec, "p:spPr").ok_or_else(missing)?;
            let (transform, spec) = child_pair(props, spec, "a:xfrm").ok_or_else(missing)?;
            let (origin, _) = child_pair(transform, spec, "a:off").ok_or_else(missing)?;
            origin.set_attr("x", bounds.x);
            origin.set_attr("y", bounds.y);
            let (extent, _) = child_pair(transform, spec, "a:ext").ok_or_else(missing)?;
            extent.set_attr("cx", bounds.width);
            extent.set_attr("cy", bounds.height);
            modified += 1;
        }
    }
    if modified != edit.positions.len() {
        return Err(Error::Edit("A staged shape could not be located."));
    }
    let insert_at = canonical
        .children
        .iter()
        .position(|node| matches!(node, Node::El(el) if el.is("p:extLst")))
        .unwrap_or(original.children.len());
    original.children.splice(
        insert_at..insert_at,
        edit.inserted
            .iter()
            .map(|(&id, shape)| Node::El(text_box(id, shape, &presentation_ns, drawing_ns))),
    );
    Ok(())
}

fn text_box(id: u32, shape: &InsertedTextBox, presentation_ns: &str, drawing_ns: &str) -> El {
    let ShapeBounds {
        x,
        y,
        width,
        height,
    } = shape.bounds;
    let identity = El::new("p:nvSpPr")
        .with_child(
            El::new("p:cNvPr")
                .with_attr("id", id)
                .with_attr("name", format!("Text Box {id}")),
        )
        .with_child(El::new("p:cNvSpPr").with_attr("txBox", 1))
        .with_child(El::new("p:nvPr"));
    let properties = El::new("p:spPr")
        .with_child(
            El::new("a:xfrm")
                .with_child(El::new("a:off").with_attr("x", x).with_attr("y", y))
                .with_child(
                    El::new("a:ext")
                        .with_attr("cx", width)
                        .with_attr("cy", height),
                ),
        )
        .with_child(
            El::new("a:prstGeom")
                .with_attr("prst", "rect")
                .with_child(El::new("a:avLst")),
        )
        .with_child(El::new("a:noFill"));
    let text = El::new("p:txBody")
        .with_child(El::new("a:bodyPr").with_attr("wrap", "square"))
        .with_child(El::new("a:lstStyle"))
        .with_child(
            El::new("a:p").with_child(
                El::new("a:r")
                    .with_child(El::new("a:rPr").with_attr("sz", 1800))
                    .with_child(El::new("a:t").with_text(shape.text.as_ref())),
            ),
        );
    El::new("p:sp")
        .with_attr("xmlns:p", presentation_ns)
        .with_attr("xmlns:a", drawing_ns)
        .with_child(identity)
        .with_child(properties)
        .with_child(text)
}

fn element_pairs<'a>(
    original: &'a mut El,
    canonical: &'a El,
) -> impl Iterator<Item = (&'a mut El, &'a El)> {
    original
        .children
        .iter_mut()
        .zip(&canonical.children)
        .filter_map(|(original, canonical)| match (original, canonical) {
            (Node::El(original), Node::El(canonical)) => Some((original, canonical)),
            _ => None,
        })
}

fn replace_paragraphs(
    original: &mut El,
    canonical: &El,
    edits: &BTreeMap<usize, Arc<str>>,
    index: &mut usize,
    budget: &mut Budget,
) -> Result<usize, Error> {
    let mut modified = 0;
    for (original, canonical) in element_pairs(original, canonical) {
        if canonical.is("a:p") && !crate::text(canonical, Format::PowerPoint, budget)?.is_empty() {
            if let Some(replacement) = edits.get(index) {
                replace_runs(original, canonical, replacement)?;
                modified += 1;
            }
            *index += 1;
        }
        modified += replace_paragraphs(original, canonical, edits, index, budget)?;
    }
    Ok(modified)
}

fn check_paragraph(paragraph: &El) -> Result<(), Error> {
    if paragraph
        .elements()
        .any(|node| node.is("a:br") || node.is("a:fld"))
        || !paragraph
            .children("a:r")
            .any(|run| run.child("a:t").is_some())
    {
        return Err(Error::Edit(
            "The paragraph has a field or line break, or contains no editable text run.",
        ));
    }
    Ok(())
}

fn replace_runs(original: &mut El, canonical: &El, mut text: &str) -> Result<(), Error> {
    check_paragraph(canonical)?;
    let mut runs = canonical
        .children("a:r")
        .filter(|run| run.child("a:t").is_some())
        .count();
    for (original, canonical) in element_pairs(original, canonical).filter(|(_, run)| run.is("a:r"))
    {
        let Some((original, canonical)) =
            element_pairs(original, canonical).find(|(_, node)| node.is("a:t"))
        else {
            continue;
        };
        runs -= 1;
        // Keep each run's original length where possible, leaving any
        // additional text in the last run. Split on UTF-8 boundaries.
        let end = if runs == 0 {
            text.len()
        } else {
            text.char_indices()
                .nth(canonical.text().chars().count())
                .map_or(text.len(), |(index, _)| index)
        };
        let (next, remaining) = text.split_at(end);
        original
            .children
            .retain(|node| !matches!(node, Node::Text(_) | Node::CData(_)));
        original.push(next);
        text = remaining;
    }
    Ok(())
}
