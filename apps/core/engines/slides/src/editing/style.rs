use std::sync::Arc;

use opc::LazyPackage;
use xml_tree::{El, Node};

use super::{
    Error, InsertedKind, PACKAGE_LIMITS, PresentationEditor, child_pair, element_pairs, layout,
};
use crate::Align;

/// One text style change for every paragraph in a slide object.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TextStyle {
    Font(String),
    /// Hundredths of a typographic point, from 100 to 40,000.
    Size(u32),
    Bold(bool),
    Italic(bool),
    Underline(bool),
    /// Packed RGB color in 0xRRGGBB order.
    Color(u32),
    Alignment(Align),
    Bullets(bool),
}

#[derive(Clone, Default, Debug)]
pub(super) struct TextStyles {
    font: Option<Arc<str>>,
    size: Option<u32>,
    bold: Option<bool>,
    italic: Option<bool>,
    underline: Option<bool>,
    color: Option<u32>,
    alignment: Option<Align>,
    bullets: Option<bool>,
}

impl PresentationEditor<'_> {
    /// Format the top-level text object while leaving unrelated style properties intact.
    pub fn set_text_style(
        &mut self,
        slide: usize,
        shape_id: u32,
        style: TextStyle,
    ) -> Result<(), Error> {
        match &style {
            TextStyle::Font(font)
                if font.trim().is_empty()
                    || font.len() > 256
                    || !font.chars().all(xml_tree::is_xml_char) =>
            {
                return Err(Error::Edit("Enter a valid font family."));
            }
            TextStyle::Size(size) if !(100..=40_000).contains(size) => {
                return Err(Error::Edit("Enter a font size from 1 to 400 points."));
            }
            TextStyle::Color(color) if *color > 0xff_ffff => {
                return Err(Error::Edit("Enter a valid RGB text color."));
            }
            _ => {}
        }
        let current = self.slides.get(&slide);
        if !current.is_some_and(|edit| edit.styles.contains_key(&shape_id)) {
            if let Some(inserted) = current.and_then(|edit| edit.inserted.get(&shape_id)) {
                if !matches!(inserted.kind, InsertedKind::Text(_)) {
                    return Err(Error::Edit("Select a text object."));
                }
            } else {
                self.check_shape_budget()?;
                let part = self.part(slide)?;
                let mut package = LazyPackage::open(self.source.as_ref(), &PACKAGE_LIMITS)?;
                let original = Self::read_slide(&mut package, slide, part)?;
                if !layout::find_shape(&original, shape_id)
                    .and_then(|shape| shape.child("p:txBody"))
                    .is_some_and(|body| body.child("a:p").is_some())
                {
                    return Err(Error::Edit("Select a text object."));
                }
                self.shape_edits += 1;
            }
        }
        let target = self.edit_mut(slide).styles.entry(shape_id).or_default();
        match style {
            TextStyle::Font(value) => target.font = Some(value.into()),
            TextStyle::Size(value) => target.size = Some(value),
            TextStyle::Bold(value) => target.bold = Some(value),
            TextStyle::Italic(value) => target.italic = Some(value),
            TextStyle::Underline(value) => target.underline = Some(value),
            TextStyle::Color(value) => target.color = Some(value),
            TextStyle::Alignment(value) => target.alignment = Some(value),
            TextStyle::Bullets(value) => target.bullets = Some(value),
        }
        Ok(())
    }
}

fn named(local: &str, ns: &str) -> El {
    El::new(format!("a:{local}")).with_attr("xmlns:a", ns)
}

fn child_index(el: &El, canonical: &str) -> Option<usize> {
    el.children
        .iter()
        .position(|node| matches!(node, Node::El(child) if child.is(canonical)))
}

impl TextStyles {
    fn has_run_style(&self) -> bool {
        self.font.is_some()
            || self.size.is_some()
            || self.bold.is_some()
            || self.italic.is_some()
            || self.underline.is_some()
            || self.color.is_some()
    }

    fn run_props(&self, original: &mut El, canonical: &El, ns: &str) {
        if let Some(size) = self.size {
            original.set_attr("sz", size);
        }
        if let Some(bold) = self.bold {
            original.set_attr("b", u8::from(bold));
        }
        if let Some(italic) = self.italic {
            original.set_attr("i", u8::from(italic));
        }
        if let Some(underline) = self.underline {
            original.set_attr("u", if underline { "sng" } else { "none" });
        }
        // Replace or add children in schema order. Keep a copy of the
        // canonical child names for matching without changing source prefixes.
        let mut names = child_names(canonical);
        if let Some(color) = self.color {
            let fill = named("solidFill", ns)
                .with_child(named("srgbClr", ns).with_attr("val", format!("{color:06X}")));
            replace_property(
                original,
                &mut names,
                &[
                    "a:noFill",
                    "a:solidFill",
                    "a:gradFill",
                    "a:blipFill",
                    "a:pattFill",
                    "a:grpFill",
                ],
                &["a:ln"],
                fill,
            );
        }
        if let Some(font) = &self.font {
            let latin = named("latin", ns).with_attr("typeface", font.as_ref());
            replace_property(
                original,
                &mut names,
                &["a:latin"],
                &[
                    "a:ln",
                    "a:noFill",
                    "a:solidFill",
                    "a:gradFill",
                    "a:blipFill",
                    "a:pattFill",
                    "a:grpFill",
                    "a:effectLst",
                    "a:effectDag",
                    "a:highlight",
                    "a:uLnTx",
                    "a:uLn",
                    "a:uFillTx",
                    "a:uFill",
                ],
                latin,
            );
        }
    }

    fn paragraph(&self, original: &mut El, canonical: &El, ns: &str) {
        if self.has_run_style() {
            for (original, canonical) in element_pairs(original, canonical) {
                match canonical.name.as_str() {
                    "a:r" | "a:fld" | "a:br" => {
                        if let Some((props, canonical_props)) =
                            child_pair(original, canonical, "a:rPr")
                        {
                            self.run_props(props, canonical_props, ns);
                        } else {
                            let mut props = named("rPr", ns);
                            self.run_props(&mut props, &El::new("a:rPr"), ns);
                            original.children.insert(0, Node::El(props));
                        }
                    }
                    "a:endParaRPr" => self.run_props(original, canonical, ns),
                    _ => {}
                }
            }
        }
        if self.alignment.is_none() && self.bullets.is_none() && !self.has_run_style() {
            return;
        }
        if let Some(index) = child_index(canonical, "a:pPr") {
            if let (Node::El(props), Node::El(canonical_props)) =
                (&mut original.children[index], &canonical.children[index])
            {
                self.paragraph_props(props, canonical_props, ns);
            }
        } else {
            let mut props = named("pPr", ns);
            self.paragraph_props(&mut props, &El::new("a:pPr"), ns);
            original.children.insert(0, Node::El(props));
        }
    }

    fn paragraph_props(&self, original: &mut El, canonical: &El, ns: &str) {
        if let Some(alignment) = self.alignment {
            original.set_attr(
                "algn",
                match alignment {
                    Align::Left => "l",
                    Align::Center => "ctr",
                    Align::Right => "r",
                },
            );
        }
        if self.has_run_style() {
            if let Some((props, canonical_props)) = child_pair(original, canonical, "a:defRPr") {
                self.run_props(props, canonical_props, ns);
            } else {
                let mut props = named("defRPr", ns);
                self.run_props(&mut props, &El::new("a:defRPr"), ns);
                let index = child_index(canonical, "a:extLst").unwrap_or(original.children.len());
                original.children.insert(index, Node::El(props));
            }
        }
        if let Some(bullets) = self.bullets {
            let choice = if bullets {
                named("buChar", ns).with_attr("char", "•")
            } else {
                named("buNone", ns)
            };
            replace_property(
                original,
                &mut child_names(canonical),
                &["a:buNone", "a:buAutoNum", "a:buChar", "a:buBlip"],
                &[
                    "a:lnSpc",
                    "a:spcBef",
                    "a:spcAft",
                    "a:buClrTx",
                    "a:buClr",
                    "a:buSzTx",
                    "a:buSzPct",
                    "a:buSzPts",
                    "a:buFontTx",
                    "a:buFont",
                ],
                choice,
            );
        }
    }

    pub(super) fn apply(&self, shape: &mut El, canonical: &El, ns: &str) {
        if let Some((body, canonical_body)) = child_pair(shape, canonical, "p:txBody") {
            for (paragraph, canonical_paragraph) in element_pairs(body, canonical_body) {
                if canonical_paragraph.is("a:p") {
                    self.paragraph(paragraph, canonical_paragraph, ns);
                }
            }
        }
    }
}

fn child_names(root: &El) -> Vec<String> {
    root.children
        .iter()
        .map(|node| match node {
            Node::El(element) => element.name.clone(),
            _ => String::new(),
        })
        .collect()
}

fn replace_property(
    original: &mut El,
    names: &mut Vec<String>,
    group: &[&str],
    preceding: &[&str],
    property: El,
) {
    for index in (0..names.len()).rev() {
        if group.contains(&names[index].as_str()) {
            names.remove(index);
            original.children.remove(index);
        }
    }
    let index = names
        .iter()
        .rposition(|name| preceding.contains(&name.as_str()))
        .map_or(0, |index| index + 1);
    names.insert(index, property.name.clone());
    original.children.insert(index, Node::El(property));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ShapeBounds, new_presentation};

    #[test]
    fn formatting_applies_to_existing_and_inserted_text() -> Result<(), Error> {
        let bytes = new_presentation()?;
        let mut editor = PresentationEditor::open(&bytes)?;
        let title = editor.slide_layout(0)?.shapes[0].id;
        let inserted = editor.insert_text_box(
            0,
            ShapeBounds {
                x: 0,
                y: 100,
                width: 1_000_000,
                height: 400_000,
            },
            "Another text box",
        )?;
        for id in [title, inserted] {
            for style in [
                TextStyle::Font("Georgia".into()),
                TextStyle::Size(2600),
                TextStyle::Bold(true),
                TextStyle::Italic(true),
                TextStyle::Underline(true),
                TextStyle::Color(0x22_3344),
                TextStyle::Alignment(Align::Right),
                TextStyle::Bullets(true),
            ] {
                editor.set_text_style(0, id, style)?;
            }
        }
        editor.set_paragraph(0, 0, "Edited title")?;
        let verify = |layout: crate::SlideLayout| -> Result<(), Error> {
            for (id, expected) in [(title, "Edited title"), (inserted, "Another text box")] {
                let object = layout
                    .shapes
                    .iter()
                    .find(|shape| shape.id == id)
                    .ok_or(Error::Edit("The test shape is missing."))?;
                let paragraph = &object.paragraphs[0];
                assert_eq!(paragraph.alignment, Align::Right);
                assert!(paragraph.bullets);
                let run = &paragraph.runs[0];
                assert_eq!(run.text, expected);
                assert_eq!(run.font.as_deref(), Some("Georgia"));
                assert_eq!(run.size, 2600);
                assert!(run.bold && run.italic && run.underline);
                assert_eq!(run.color, 0x22_3344);
            }
            Ok(())
        };
        verify(editor.slide_layout(0)?)?;
        let saved = editor.save_bytes()?;
        let reopened = PresentationEditor::open(&saved)?;
        verify(reopened.slide_layout(0)?)?;
        Ok(())
    }
}
