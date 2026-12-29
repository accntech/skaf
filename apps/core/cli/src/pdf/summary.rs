use std::collections::{BTreeMap, HashSet};

use lopdf::{Dictionary, Document, Object, ObjectId, decode_text_string};
use quick_xml::events::Event;
use quick_xml::name::{LocalName, ResolveResult};
use quick_xml::{NsReader, XmlVersion};
use serde_json::{Value, json};

pub(crate) struct Summary<'a> {
    pub(crate) document: &'a Document,
}

impl<'a> Summary<'a> {
    pub(crate) fn inspect(
        document: &'a Document,
        path: &str,
        size: usize,
    ) -> Result<Value, String> {
        let summary = Self { document };
        let catalog = document
            .catalog()
            .map_err(|error| format!("{path}: {error}"))?;
        let pages = document.get_pages();
        let info = summary.dictionary(&document.trailer, b"Info");
        let metadata = |key: &[u8]| info.and_then(|info| summary.string(info, key));
        let forms = summary.dictionary(catalog, b"AcroForm");
        let xfa = forms.filter(|form| form.has(b"XFA")).map(|_| {
            if summary
                .value(catalog, b"NeedsRendering")
                .and_then(|value| value.as_bool().ok())
                == Some(true)
            {
                "dynamic"
            } else {
                "static"
            }
        });
        let fields = forms.map_or(0, |form| {
            summary.field_count(summary.array(form, b"Fields"))
        });
        let laid_out =
            xfa == Some("dynamic") && forms.is_some_and(crate::automation::forms::is_laid_out_xdp);
        let xfa_layout =
            laid_out.then(|| json!({"pages":pages.len(),"fields":fields,"warnings":[]}));
        let warnings = if xfa == Some("dynamic") && !laid_out {
            vec!["No supported dynamic XFA layout was available"]
        } else {
            vec![]
        };
        let mark_info = summary.dictionary(catalog, b"MarkInfo");
        let names = summary.dictionary(catalog, b"Names");
        let file_tree = names.and_then(|names| summary.dictionary(names, b"EmbeddedFiles"));
        let mut annotations = 0;
        let mut links = 0;
        let mut transitions = 0;
        for page in pages.values().copied() {
            for annotation in document.get_page_annotations(page).unwrap_or_default() {
                let subtype = summary
                    .value(annotation, b"Subtype")
                    .and_then(|value| value.as_name().ok());
                match subtype {
                    Some(b"Link") => {
                        links += usize::from(annotation.has(b"Dest") || annotation.has(b"A"));
                    }
                    Some(b"Widget" | b"Popup") | None => {}
                    _ => annotations += 1,
                }
            }
            transitions += usize::from(
                document
                    .get_dictionary(page)
                    .is_ok_and(|page| page.has(b"Trans")),
            );
        }
        let custom_properties = info.map_or(0, |info| {
            info.iter()
                .filter(|(key, _)| {
                    !matches!(
                        key.as_slice(),
                        b"Title"
                            | b"Author"
                            | b"Subject"
                            | b"Keywords"
                            | b"Creator"
                            | b"Producer"
                            | b"CreationDate"
                            | b"ModDate"
                            | b"Trapped"
                    )
                })
                .count()
        });
        let mut label_ranges = BTreeMap::new();
        if let Some(labels) = summary.dictionary(catalog, b"PageLabels") {
            for node in summary.tree(labels) {
                for pair in summary.array(node, b"Nums").as_chunks::<2>().0 {
                    if let (Ok(index), Some(style)) = (
                        pair[0].as_i64(),
                        summary.resolve(&pair[1]).and_then(|v| v.as_dict().ok()),
                    ) && let Ok(index) = usize::try_from(index)
                    {
                        label_ranges.insert(index, style);
                    }
                }
            }
        }
        let page_labels = (0..pages.len())
            .map(|index| summary.label(index, &label_ranges))
            .collect::<Vec<_>>();
        let output_intents = summary
            .array(catalog, b"OutputIntents")
            .iter()
            .filter_map(|value| {
                let item = summary.resolve(value)?.as_dict().ok()?;
                summary.string(item, b"OutputConditionIdentifier")
            })
            .collect::<Vec<_>>();
        let tagged = catalog.has(b"StructTreeRoot")
            || mark_info.is_some_and(|mark_info| {
                summary
                    .value(mark_info, b"Marked")
                    .and_then(|value| value.as_bool().ok())
                    == Some(true)
            });
        let javascript = names.is_some_and(|names| names.has(b"JavaScript"))
            || document.objects.values().any(|value| {
                value.as_dict().is_ok_and(|item| {
                    summary
                        .value(item, b"S")
                        .and_then(|value| value.as_name().ok())
                        == Some(b"JavaScript")
                })
            });
        let layers = summary
            .dictionary(catalog, b"OCProperties")
            .map_or(0, |layers| summary.array(layers, b"OCGs").len());
        let attachments = file_tree.map_or(0, |root| {
            summary
                .tree(root)
                .iter()
                .map(|node| summary.array(node, b"Names").len() / 2)
                .sum()
        });
        let bookmarks = summary
            .dictionary(catalog, b"Outlines")
            .map_or(0, |root| summary.outline_count(root));

        let (pdfa, pdfua) = summary.standards(catalog).unwrap_or_default();
        Ok(json!({
            "file": path,
            "file_size": size,
            "pdf_version": document.version,
            "pages": pages.len(),
            "pdf_pages": pages.len(),
            "first_page_pt": pages.first_key_value().and_then(|(_, page)| summary.dimensions(*page)),
            "page_labels": page_labels,
            "title": metadata(b"Title"),
            "author": metadata(b"Author"),
            "creator": metadata(b"Creator"),
            "producer": metadata(b"Producer"),
            "custom_properties": custom_properties,
            "encrypted": document.is_encrypted() || document.was_encrypted(),
            "acroform_fields": fields,
            "fields": fields,
            "annotations": annotations,
            "attachments": attachments,
            "bookmarks": bookmarks,
            "javascript": javascript,
            "layers": layers,
            "links": links,
            "output_intents": output_intents,
            "tagged": tagged,
            "transitions": transitions,
            "pdfa": pdfa,
            "pdfua": pdfua,
            "repairs": [],
            "warnings": warnings,
            "xfa": xfa,
            "xfa_layout": xfa_layout
        }))
    }

    fn resolve(&self, value: &'a Object) -> Option<&'a Object> {
        self.document
            .dereference(value)
            .ok()
            .map(|(_, value)| value)
    }

    pub(crate) fn value(&self, dictionary: &'a Dictionary, key: &[u8]) -> Option<&'a Object> {
        self.resolve(dictionary.get(key).ok()?)
    }

    pub(crate) fn dictionary(
        &self,
        dictionary: &'a Dictionary,
        key: &[u8],
    ) -> Option<&'a Dictionary> {
        self.value(dictionary, key)?.as_dict().ok()
    }

    fn array(&self, dictionary: &'a Dictionary, key: &[u8]) -> &'a [Object] {
        self.value(dictionary, key)
            .and_then(|value| value.as_array().ok())
            .map_or(&[], Vec::as_slice)
    }

    pub(crate) fn string(&self, dictionary: &'a Dictionary, key: &[u8]) -> Option<String> {
        decode_text_string(self.value(dictionary, key)?).ok()
    }

    fn standards(&self, catalog: &'a Dictionary) -> Option<(Option<String>, Option<u16>)> {
        let xmp = self
            .value(catalog, b"Metadata")?
            .as_stream()
            .ok()?
            .get_plain_content_with_limit(2 * 1024 * 1024)
            .ok()?;
        let mut reader = NsReader::from_str(std::str::from_utf8(&xmp).ok()?);
        let mut declarations = Standards::default();

        loop {
            let event = reader.read_event().ok()?;
            let (node, has_content) = match event {
                Event::Start(node) => (node, true),
                Event::Empty(node) => (node, false),
                Event::Eof => break,
                _ => continue,
            };
            for attribute in node.attributes().flatten() {
                let (namespace, name) = reader.resolver().resolve_attribute(attribute.key);
                if let Some(field) = declarations.field(namespace, name)
                    && let Ok(value) = attribute.normalized_value(XmlVersion::Implicit1_0)
                {
                    *field = Some(value.trim().to_owned());
                }
            }
            if has_content {
                let (namespace, name) = reader.resolver().resolve_element(node.name());
                if let Some(field) = declarations.field(namespace, name) {
                    let value = reader.read_text(node.name()).ok()?;
                    *field = Some(value.xml_content(XmlVersion::Implicit1_0).trim().to_owned());
                }
            }
        }

        let pdfa = declarations
            .pdfa_part
            .and_then(|value| value.parse::<u16>().ok())
            .map(|part| {
                let suffix = declarations
                    .pdfa_level
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                format!("PDF/A-{part}{suffix}")
            });
        let pdfua = declarations.pdfua_part.and_then(|value| value.parse().ok());
        Some((pdfa, pdfua))
    }

    fn tree(&self, root: &'a Dictionary) -> Vec<&'a Dictionary> {
        let mut pending = vec![root];
        let mut seen = HashSet::new();
        let mut nodes = Vec::new();
        while let Some(node) = pending.pop() {
            if seen.insert(std::ptr::from_ref(node)) {
                nodes.push(node);
                pending.extend(
                    self.array(node, b"Kids")
                        .iter()
                        .filter_map(|child| self.resolve(child)?.as_dict().ok()),
                );
            }
        }
        nodes
    }

    fn outline_count(&self, root: &'a Dictionary) -> usize {
        let mut pending = self
            .dictionary(root, b"First")
            .into_iter()
            .collect::<Vec<_>>();
        let mut seen = HashSet::new();
        while let Some(node) = pending.pop() {
            if seen.insert(std::ptr::from_ref(node)) {
                pending.extend(self.dictionary(node, b"First"));
                pending.extend(self.dictionary(node, b"Next"));
            }
        }
        seen.len()
    }

    fn field_count(&self, roots: &'a [Object]) -> usize {
        let mut seen = HashSet::new();
        let mut pending = roots.iter().collect::<Vec<_>>();
        let mut fields = 0;
        while let Some(value) = pending.pop() {
            let Some(field) = self.resolve(value).and_then(|value| value.as_dict().ok()) else {
                continue;
            };
            if seen.insert(std::ptr::from_ref(field)) {
                fields += usize::from(field.has(b"T"));
                pending.extend(self.array(field, b"Kids"));
            }
        }
        fields
    }

    pub(crate) fn inherited(&self, mut page: ObjectId, key: &[u8]) -> Option<&'a Object> {
        for _ in 0..64 {
            let node = self.document.get_dictionary(page).ok()?;
            if let Some(value) = self.value(node, key) {
                return Some(value);
            }
            page = node.get(b"Parent").ok()?.as_reference().ok()?;
        }
        None
    }

    pub(crate) fn dimensions(&self, page: ObjectId) -> Option<[f32; 2]> {
        let rectangle = |key| {
            let values: [f32; 4] = self
                .inherited(page, key)?
                .as_array()
                .ok()?
                .iter()
                .map(|v| v.as_float().ok())
                .collect::<Option<Vec<_>>>()?
                .try_into()
                .ok()?;
            Some([
                values[0].min(values[2]),
                values[1].min(values[3]),
                values[0].max(values[2]),
                values[1].max(values[3]),
            ])
        };
        let media = rectangle(b"MediaBox")?;
        let crop = rectangle(b"CropBox").unwrap_or(media);
        let unit = self
            .inherited(page, b"UserUnit")
            .and_then(|value| value.as_float().ok())
            .unwrap_or(1.0);
        let mut dimensions = [
            (media[2].min(crop[2]) - media[0].max(crop[0])).max(0.0) * unit,
            (media[3].min(crop[3]) - media[1].max(crop[1])).max(0.0) * unit,
        ];
        let rotation = self
            .inherited(page, b"Rotate")
            .and_then(|value| value.as_i64().ok())
            .unwrap_or_default();
        if rotation.rem_euclid(180) == 90 {
            dimensions.swap(0, 1);
        }
        Some(dimensions)
    }

    fn label(&self, page: usize, ranges: &BTreeMap<usize, &'a Dictionary>) -> String {
        let Some((&first, descriptor)) = ranges.range(..=page).next_back() else {
            return (page + 1).to_string();
        };
        let mut label = self.string(descriptor, b"P").unwrap_or_default();
        let number = self
            .value(descriptor, b"St")
            .and_then(|value| value.as_i64().ok())
            .and_then(|value| usize::try_from(value).ok())
            .filter(|value| *value > 0)
            .unwrap_or(1)
            .saturating_add(page - first);
        let style = self
            .value(descriptor, b"S")
            .and_then(|value| value.as_name().ok());
        match style {
            Some(b"D") => label.push_str(&number.to_string()),
            Some(b"R" | b"r") => {
                let roman = roman(number.min(3999));
                label.push_str(&if style == Some(b"r") {
                    roman.to_ascii_lowercase()
                } else {
                    roman
                });
            }
            Some(b"A" | b"a") => {
                let letter = if style == Some(b"a") { b'a' } else { b'A' };
                let offset = number - 1;
                label.extend(std::iter::repeat_n(
                    char::from(letter + (offset % 26) as u8),
                    (offset / 26 + 1).min(256),
                ));
            }
            _ => {}
        }
        label
    }
}

#[derive(Default)]
struct Standards {
    pdfa_part: Option<String>,
    pdfa_level: Option<String>,
    pdfua_part: Option<String>,
}

impl Standards {
    fn field(
        &mut self,
        namespace: ResolveResult<'_>,
        name: LocalName<'_>,
    ) -> Option<&mut Option<String>> {
        let ResolveResult::Bound(namespace) = namespace else {
            return None;
        };
        match (namespace.as_ref(), name.as_ref()) {
            ("http://www.aiim.org/pdfa/ns/id/", "part") => Some(&mut self.pdfa_part),
            ("http://www.aiim.org/pdfa/ns/id/", "conformance") => Some(&mut self.pdfa_level),
            ("http://www.aiim.org/pdfua/ns/id/", "part") => Some(&mut self.pdfua_part),
            _ => None,
        }
    }
}

fn roman(mut n: usize) -> String {
    let mut out = String::new();
    for (value, token) in [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ] {
        for _ in 0..n / value {
            out.push_str(token);
        }
        n %= value;
    }
    out
}
