use std::{collections::BTreeMap, sync::Arc};

use opc::LazyPackage;
use xml_tree::{Canonical, El, Node};

use super::{
    Error, Geometry, InsertedKind, LayerOrder, MAX_INSERTED_PICTURE_BYTES, PACKAGE_LIMITS,
    PictureFormat, PresentationEditor, ShapeBounds, SlideEdit, layout,
};

const RELATIONSHIPS: Canonical<'static> = Canonical::new(&[("rel", opc::NS_RELATIONSHIPS)]);
const CONTENT_TYPES: Canonical<'static> = Canonical::new(&[("ct", opc::NS_CONTENT_TYPES)]);
const CONTENT_TYPES_PART: &str = "[Content_Types].xml";
const STRICT_PRESENTATION: &str = "http://purl.oclc.org/ooxml/presentationml/main";
const STRICT_RELATIONSHIPS: &str = "http://purl.oclc.org/ooxml/officeDocument/relationships";
const TRANSITIONAL_RELATIONSHIPS: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

impl PresentationEditor<'_> {
    /// Insert a native PowerPoint rectangle or ellipse.
    pub fn insert_shape(
        &mut self,
        slide: usize,
        bounds: ShapeBounds,
        geometry: Geometry,
    ) -> Result<u32, Error> {
        check_bounds(bounds)?;
        if !matches!(geometry, Geometry::Rectangle | Geometry::Ellipse) {
            return Err(Error::Edit("Choose a rectangle or ellipse."));
        }
        let id = self.next_shape_id(slide)?;
        self.insert_object(slide, id, bounds, InsertedKind::Shape(geometry));
        Ok(id)
    }

    /// Embed a PNG or JPEG in the presentation and return its slide-local ID.
    pub fn insert_picture(
        &mut self,
        slide: usize,
        bounds: ShapeBounds,
        format: PictureFormat,
        bytes: Arc<[u8]>,
    ) -> Result<u32, Error> {
        check_bounds(bounds)?;
        if self.picture_bytes.saturating_add(bytes.len()) > MAX_INSERTED_PICTURE_BYTES {
            return Err(Error::Edit("Too much picture data is staged."));
        }
        let data = layout::inserted_picture(format, &bytes)?;
        let id = self.next_shape_id(slide)?;
        let slide_part = self.part(slide)?;
        let mut package = LazyPackage::open(self.source.as_ref(), &PACKAGE_LIMITS)?;
        let relationships = package.rels(slide_part)?;
        let (extension, _) = picture_type(format);
        let mut suffix = 0u32;
        let (part, relation) = loop {
            let part = format!(
                "ppt/media/skaf-slide{}-shape{id}-{suffix}.{extension}",
                slide + 1
            );
            let relation = format!("rIdSkaf{id}_{suffix}");
            if package.canonical(&part).is_none() && relationships.by_id(&relation).is_none() {
                break (part, relation);
            }
            suffix = suffix
                .checked_add(1)
                .ok_or(Error::Edit("No free picture part name."))?;
        };
        self.picture_bytes += data.bytes.len();
        self.insert_object(
            slide,
            id,
            bounds,
            InsertedKind::Picture {
                data: Arc::new(data),
                part,
                relation,
            },
        );
        Ok(id)
    }

    /// Move one top-level object one step in back-to-front paint order.
    /// Return false when the object is already at the requested edge.
    pub fn move_layer(
        &mut self,
        slide: usize,
        shape_id: u32,
        forward: bool,
    ) -> Result<bool, Error> {
        let current = self.slides.get(&slide);
        let layers = current.map_or(&LayerOrder::Source, |edit| &edit.layers);
        let mut order = match layers {
            LayerOrder::Staged(order) => order.clone(),
            LayerOrder::Source => {
                let part = self.part(slide)?;
                let mut package = LazyPackage::open(self.source.as_ref(), &PACKAGE_LIMITS)?;
                let root = Self::read_slide(&mut package, slide, part)?;
                let tree =
                    layout::tree(&root).ok_or(Error::Edit("The slide has no shape tree."))?;
                let mut order: Vec<_> = tree.elements().filter_map(layout::shape_id).collect();
                let mut seen = std::collections::HashSet::new();
                if order.iter().any(|id| *id == 0 || !seen.insert(*id)) {
                    return Err(Error::Edit("The slide has ambiguous layer identifiers."));
                }
                order.extend(
                    current
                        .into_iter()
                        .flat_map(|edit| edit.inserted.keys().copied()),
                );
                order
            }
        };
        let index = order
            .iter()
            .position(|&id| id == shape_id)
            .ok_or(Error::Edit("The shape no longer exists."))?;
        let destination = if forward {
            (index + 1 < order.len()).then_some(index + 1)
        } else {
            index.checked_sub(1)
        };
        let Some(destination) = destination else {
            return Ok(false);
        };
        if !layers.is_staged() {
            self.check_shape_budget()?;
            self.shape_edits += 1;
        }
        order.swap(index, destination);
        self.edit_mut(slide).layers = LayerOrder::Staged(order);
        Ok(true)
    }
}

fn check_bounds(bounds: ShapeBounds) -> Result<(), Error> {
    if !bounds.valid() {
        return Err(Error::Edit(
            "Enter a supported position and a positive shape size.",
        ));
    }
    Ok(())
}

pub(super) fn apply_layer_order(
    nodes: &mut [Node],
    indices: &BTreeMap<u32, usize>,
    order: &[u32],
) -> Result<(), Error> {
    if indices.len() != order.len() {
        return Err(Error::Edit("The staged layers no longer match the slide."));
    }
    let mut desired: Vec<_> = indices.values().copied().collect();
    desired.sort_unstable();
    let mut current = indices.clone();
    let mut objects: BTreeMap<_, _> = indices.iter().map(|(&id, &index)| (index, id)).collect();
    for (&id, index) in order.iter().zip(desired) {
        let from = *current
            .get(&id)
            .ok_or(Error::Edit("A staged layer could not be located."))?;
        let displaced = *objects
            .get(&index)
            .ok_or(Error::Edit("A staged layer could not be located."))?;
        nodes.swap(index, from);
        current.insert(displaced, from);
        current.insert(id, index);
        objects.insert(from, displaced);
        objects.insert(index, id);
    }
    Ok(())
}

pub(super) fn transform(bounds: ShapeBounds) -> El {
    El::new("a:xfrm")
        .with_child(
            El::new("a:off")
                .with_attr("x", bounds.x)
                .with_attr("y", bounds.y),
        )
        .with_child(
            El::new("a:ext")
                .with_attr("cx", bounds.width)
                .with_attr("cy", bounds.height),
        )
}

fn preset(kind: &str) -> El {
    El::new("a:prstGeom")
        .with_attr("prst", kind)
        .with_child(El::new("a:avLst"))
}

pub(super) fn shape(
    id: u32,
    bounds: ShapeBounds,
    geometry: Geometry,
    presentation_ns: &str,
    drawing_ns: &str,
) -> El {
    let (kind, name) = if geometry == Geometry::Ellipse {
        ("ellipse", "Ellipse")
    } else {
        ("rect", "Rectangle")
    };
    let identity = El::new("p:nvSpPr")
        .with_child(
            El::new("p:cNvPr")
                .with_attr("id", id)
                .with_attr("name", format!("{name} {id}")),
        )
        .with_child(El::new("p:cNvSpPr"))
        .with_child(El::new("p:nvPr"));
    let props = El::new("p:spPr")
        .with_child(transform(bounds))
        .with_child(preset(kind))
        .with_child(
            El::new("a:solidFill").with_child(El::new("a:srgbClr").with_attr("val", "487393")),
        );
    El::new("p:sp")
        .with_attr("xmlns:p", presentation_ns)
        .with_attr("xmlns:a", drawing_ns)
        .with_child(identity)
        .with_child(props)
}

fn relation_namespace(presentation_ns: &str) -> &'static str {
    if presentation_ns == STRICT_PRESENTATION {
        STRICT_RELATIONSHIPS
    } else {
        TRANSITIONAL_RELATIONSHIPS
    }
}

pub(super) fn picture(
    id: u32,
    bounds: ShapeBounds,
    rel: &str,
    presentation_ns: &str,
    drawing_ns: &str,
) -> El {
    let identity = El::new("p:nvPicPr")
        .with_child(
            El::new("p:cNvPr")
                .with_attr("id", id)
                .with_attr("name", format!("Picture {id}")),
        )
        .with_child(El::new("p:cNvPicPr"))
        .with_child(El::new("p:nvPr"));
    let fill = El::new("p:blipFill")
        .with_child(El::new("a:blip").with_attr("r:embed", rel))
        .with_child(El::new("a:stretch").with_child(El::new("a:fillRect")));
    El::new("p:pic")
        .with_attr("xmlns:p", presentation_ns)
        .with_attr("xmlns:a", drawing_ns)
        .with_attr("xmlns:r", relation_namespace(presentation_ns))
        .with_child(identity)
        .with_child(fill)
        .with_child(
            El::new("p:spPr")
                .with_child(transform(bounds))
                .with_child(preset("rect")),
        )
}

fn namespaced(root: &El, local: &str) -> El {
    if root.prefix().is_empty() {
        El::new(local)
    } else {
        El::new(format!("{}:{local}", root.prefix()))
    }
}

fn picture_type(format: PictureFormat) -> (&'static str, &'static str) {
    match format {
        PictureFormat::Png => ("png", "image/png"),
        PictureFormat::Jpeg => ("jpeg", "image/jpeg"),
    }
}

pub(super) fn stage_picture_parts(
    package: &mut LazyPackage<'_>,
    slide_part: &str,
    edit: &SlideEdit,
    replacements: &mut BTreeMap<String, Vec<u8>>,
    additions: &mut BTreeMap<String, Vec<u8>>,
    media: &mut Vec<(String, PictureFormat)>,
) -> Result<(), Error> {
    let mut pictures = edit
        .inserted
        .values()
        .filter_map(|item| match &item.kind {
            InsertedKind::Picture {
                data,
                part,
                relation,
            } => Some((data, part, relation)),
            _ => None,
        })
        .peekable();
    if pictures.peek().is_none() {
        return Ok(());
    }

    let slide_xml = package
        .read(slide_part)?
        .ok_or(Error::Edit("The slide part is missing."))?;
    let (slide, _) = opc::editable_xml(slide_part, &slide_xml, &super::OOXML)?;
    let namespace = slide
        .ns_decls()
        .find(|(prefix, _)| *prefix == slide.prefix())
        .map(|(_, uri)| uri)
        .ok_or(Error::Edit("The slide namespace is missing."))?;
    let relationship_type = format!("{}/image", relation_namespace(namespace));

    let rel_part = opc::rels_path(slide_part);
    let existing = package.read(&rel_part)?;
    let mut root = if let Some(bytes) = &existing {
        let (original, canonical) = opc::editable_xml(&rel_part, bytes, &RELATIONSHIPS)?;
        if !canonical.is("rel:Relationships") {
            return Err(Error::Edit("Invalid slide relationships."));
        }
        original
    } else {
        El::new("Relationships").with_attr("xmlns", opc::NS_RELATIONSHIPS)
    };
    for (data, part, relation) in pictures {
        let child = namespaced(&root, "Relationship")
            .with_attr("Id", relation.as_str())
            .with_attr("Type", relationship_type.as_str())
            .with_attr("Target", opc::relative(slide_part, part));
        root.children.push(Node::El(child));
        additions.insert(part.clone(), data.bytes.clone());
        media.push((part.clone(), data.format));
    }
    if existing.is_some() {
        replacements.insert(opc::normalize(&rel_part), opc::encode_xml(&root));
    } else {
        additions.insert(rel_part, opc::encode_xml(&root));
    }
    Ok(())
}

pub(super) fn stage_picture_types(
    package: &mut LazyPackage<'_>,
    media: Vec<(String, PictureFormat)>,
    replacements: &mut BTreeMap<String, Vec<u8>>,
) -> Result<(), Error> {
    if media.is_empty() {
        return Ok(());
    }
    let bytes = package
        .read(CONTENT_TYPES_PART)?
        .ok_or(Error::Edit("The content type list is missing."))?;
    let (mut root, canonical) = opc::editable_xml(CONTENT_TYPES_PART, &bytes, &CONTENT_TYPES)?;
    if !canonical.is("ct:Types") {
        return Err(Error::Edit("Invalid presentation content types."));
    }
    for (part, format) in media {
        let (_, mime) = picture_type(format);
        let child = namespaced(&root, "Override")
            .with_attr("PartName", format!("/{part}"))
            .with_attr("ContentType", mime);
        root.children.push(Node::El(child));
    }
    replacements.insert(opc::normalize(CONTENT_TYPES_PART), opc::encode_xml(&root));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::new_presentation;

    const BOUNDS: ShapeBounds = ShapeBounds {
        x: 300_000,
        y: 400_000,
        width: 900_000,
        height: 750_000,
    };

    // A valid one-pixel PNG with an IHDR, IDAT and IEND chunk.
    const PNG: &[u8] = &[
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6,
        0, 0, 0, 31, 21, 196, 137, 0, 0, 0, 13, 73, 68, 65, 84, 120, 156, 99, 248, 207, 192, 240,
        31, 0, 5, 0, 1, 255, 137, 153, 61, 29, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ];

    #[test]
    fn inserted_objects_and_layer_order_survive_reopening() -> Result<(), Error> {
        let input = new_presentation()?;
        let mut editor = PresentationEditor::open(&input)?;
        let original = editor.slide_layout(0)?;
        let text_id = original.shapes[0].id;
        assert_eq!(editor.shape_paragraph_indices(0, text_id)?, [0]);
        editor.set_paragraph(0, 0, "")?;
        assert_eq!(editor.shape_paragraph_indices(0, text_id)?, [0]);

        let ellipse = editor.insert_shape(0, BOUNDS, Geometry::Ellipse)?;
        let snapshot = editor.clone();
        let picture = editor.insert_picture(0, BOUNDS, PictureFormat::Png, Arc::from(PNG))?;
        assert!(!editor.move_layer(0, picture, true)?);
        assert!(editor.move_layer(0, picture, false)?);
        let rectangle = editor.insert_shape(0, BOUNDS, Geometry::Rectangle)?;
        let changed = ShapeBounds { x: 200, ..BOUNDS };
        editor.set_shape_bounds(0, picture, changed)?;

        let assert_layout = |layout: crate::SlideLayout| {
            let objects = &layout.shapes[original.shapes.len()..];
            assert_eq!(
                objects.iter().map(|object| object.id).collect::<Vec<_>>(),
                [picture, ellipse, rectangle]
            );
            assert_eq!(objects[0].bounds, changed);
            assert!(objects[0].editable);
            assert_eq!(
                objects[0]
                    .picture
                    .as_ref()
                    .map(|item| item.data.bytes.as_slice()),
                Some(PNG)
            );
            assert_eq!(objects[1].geometry, Geometry::Ellipse);
            assert_eq!(objects[2].geometry, Geometry::Rectangle);
        };
        assert_layout(editor.slide_layout(0)?);
        assert_eq!(
            snapshot
                .slide_layout(0)?
                .shapes
                .last()
                .map(|shape| shape.id),
            Some(ellipse)
        );
        let output = editor.save_bytes()?;
        let mut reopened = PresentationEditor::open(&output)?;
        assert_layout(reopened.slide_layout(0)?);
        reopened.set_shape_bounds(0, picture, BOUNDS)?;

        let mut original_package = LazyPackage::open(&input, &PACKAGE_LIMITS)?;
        let mut edited_package = LazyPackage::open(&output, &PACKAGE_LIMITS)?;
        let main = editor
            .presentation()
            .main_part
            .as_deref()
            .ok_or(Error::Unsupported)?;
        assert_eq!(original_package.read(main)?, edited_package.read(main)?);
        Ok(())
    }

    #[test]
    fn invalid_picture_does_not_change_the_editor() -> Result<(), Error> {
        let input = new_presentation()?;
        let mut editor = PresentationEditor::open(&input)?;
        assert!(
            editor
                .insert_picture(0, BOUNDS, PictureFormat::Jpeg, Arc::from(PNG))
                .is_err()
        );
        assert_eq!(editor.save_bytes()?, input);
        Ok(())
    }
}
