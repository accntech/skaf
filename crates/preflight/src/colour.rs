//! Track the device color spaces used by PDF resources and content streams.

use std::collections::HashSet;
use std::sync::Arc;

use craft_pdf::cos::{DecodeBudget, Dict, Document, ObjRef, Object, content::ops};

use super::{dict_of, inspect_object};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct DeviceColour {
    pub(super) gray: bool,
    pub(super) rgb: bool,
    pub(super) cmyk: bool,
    pub(super) default_rgb: bool,
    pub(super) default_cmyk: bool,
    pub(super) incomplete: bool,
}

impl DeviceColour {
    pub(super) fn any(self) -> bool {
        self.gray || self.rgb || self.cmyk
    }

    fn all(self) -> bool {
        self.gray && self.rgb && self.cmyk
    }

    fn device(&mut self, name: &[u8], aliases: bool) {
        if name == b"DeviceGray" || aliases && name == b"G" {
            self.gray = true;
        }
        if name == b"DeviceRGB" || aliases && name == b"RGB" {
            self.rgb = true;
        }
        if name == b"DeviceCMYK" || aliases && name == b"CMYK" {
            self.cmyk = true;
        }
    }

    fn resources(&mut self, doc: &Document, spaces: &Dict) {
        for (key, space) in spaces.iter() {
            match key.as_slice() {
                b"DefaultGray" => {}
                b"DefaultRGB" => self.default_rgb = true,
                b"DefaultCMYK" => self.default_cmyk = true,
                _ => self.definition(doc, space, 0),
            }
        }
    }

    fn definition(&mut self, doc: &Document, space: &Object, depth: usize) {
        if depth > 8 {
            return;
        }
        match space {
            Object::Ref(reference) => self.definition(doc, &doc.get(*reference), depth + 1),
            Object::Name(name) => self.device(name, false),
            Object::Array(entries) => {
                let Some(head) = entries.first() else { return };
                let mut family = doc.resolve(head);
                for _ in 0..8 {
                    let Some(next) = Object::as_ref(&family) else { break };
                    family = doc.get(next);
                }
                let Some(name) = family.as_name() else { return };
                if entries.len() == 1 {
                    self.device(name, false);
                } else {
                    let index = match name {
                        b"I" | b"Indexed" | b"Pattern" => 1,
                        b"Separation" | b"DeviceN" => 2,
                        _ => return,
                    };
                    if let Some(space) = entries.get(index) {
                        self.definition(doc, space, depth + 1);
                    }
                }
            }
            _ => {}
        }
    }
}

pub(super) fn content_colour(bytes: &[u8], found: &mut DeviceColour) -> usize {
    let mut operations = ops(bytes);
    let mut visited = 0;
    while !found.all()
        && let Some(operator) = operations.next()
    {
        visited += 1;
        match operator.op.as_slice() {
            b"g" | b"G" => found.gray = true,
            b"rg" | b"RG" => found.rgb = true,
            b"k" | b"K" => found.cmyk = true,
            b"cs" | b"CS" => {
                if let Some(name) = operator.name(0) {
                    found.device(name, false);
                }
            }
            b"BI" => {
                if let Some((dictionary, _)) = &operator.inline
                    && let Some(space) = dictionary.get(b"CS").or_else(|| dictionary.get(b"ColorSpace"))
                {
                    let device = match space {
                        Object::Name(_) => space.as_name(),
                        Object::Array(entries) => match entries.as_slice() {
                            [family, base, ..] if matches!(family.as_name(), Some(b"I" | b"Indexed")) => base.as_name(),
                            _ => None,
                        },
                        _ => None,
                    };
                    if let Some(name) = device {
                        found.device(name, true);
                    }
                }
            }
            _ => {}
        }
    }
    visited
}

pub(super) fn is_content(stream: &Dict) -> bool {
    stream.name(b"Subtype").map_or_else(|| stream.contains(b"BBox") && !stream.contains(b"ShadingType"), |name| name == b"Form")
}

fn child_dictionary<T>(doc: &Document, dict: &Dict, name: &[u8], read: impl FnOnce(&Dict) -> T) -> Option<T> {
    inspect_object(doc, dict.get(name)?, |value| value.as_dict().map(read))
}

pub(super) fn drawing_fonts(doc: &Document, objects: &[(ObjRef, Arc<Object>)]) -> HashSet<ObjRef> {
    let mut fonts = HashSet::new();
    for dictionary in objects.iter().filter_map(|(_, value)| dict_of(value)) {
        child_dictionary(doc, dictionary, b"Resources", |resources| {
            child_dictionary(doc, resources, b"Font", |entries| {
                fonts.extend(entries.iter().filter_map(|(_, entry)| entry.as_ref()).map(|reference| {
                    std::iter::successors(Some(reference), |reference| Object::as_ref(&doc.get(*reference))).take(33).last().unwrap_or(reference)
                }));
            });
        });
    }
    fonts
}

struct Content<'a> {
    doc: &'a Document,
    streams: HashSet<ObjRef>,
    visited_procs: HashSet<ObjRef>,
}

impl Content<'_> {
    fn font_procedures(&mut self, dictionary: &Dict, depth: usize) {
        if dictionary.name(b"Subtype") == Some(b"Type3")
            && let Some(procedures) = dictionary.get(b"CharProcs")
            && procedures.as_ref().is_none_or(|reference| self.visited_procs.insert(reference))
        {
            inspect_object(self.doc, procedures, |value| {
                if let Some(procedures) = value.as_dict() {
                    self.streams.extend(procedures.iter().filter_map(|(_, procedure)| procedure.as_ref()));
                }
            });
        }
        for (_, value) in dictionary.iter() {
            self.child(value, depth + 1);
        }
    }

    fn child(&mut self, value: &Object, depth: usize) {
        if depth > 8 {
            return;
        }
        match value {
            Object::Array(items) => items.iter().for_each(|item| self.child(item, depth + 1)),
            Object::Dict(dictionary) => self.font_procedures(dictionary, depth),
            _ => {}
        }
    }
}

pub(super) fn referenced_content(doc: &Document, objects: &[(ObjRef, Arc<Object>)]) -> HashSet<ObjRef> {
    let mut content = Content { doc, streams: HashSet::new(), visited_procs: HashSet::new() };
    for page in baya_pdf_model::pages(doc) {
        if let Some(value) = page.dict.get(b"Contents") {
            match value {
                Object::Array(list) => content.streams.extend(list.iter().filter_map(Object::as_ref)),
                Object::Ref(reference) => match &*doc.get(*reference) {
                    Object::Array(list) => content.streams.extend(list.iter().filter_map(Object::as_ref)),
                    _ => {
                        content.streams.insert(*reference);
                    }
                },
                _ => {}
            }
        }
    }
    for dictionary in objects.iter().filter_map(|(_, value)| dict_of(value)) {
        content.font_procedures(dictionary, 0);
    }
    content.streams
}

pub(super) fn uses_device_colour(doc: &Document, objects: &[(ObjRef, Arc<Object>)]) -> DeviceColour {
    let mut found = DeviceColour::default();
    let content = referenced_content(doc, objects);
    let mut allowance = DecodeBudget::new(1 << 30, usize::MAX);
    for (reference, value) in objects {
        let Some(dictionary) = dict_of(value) else { continue };
        let mut from_color_spaces = |dictionary: &Dict| child_dictionary(doc, dictionary, b"ColorSpace", |spaces| found.resources(doc, spaces));
        from_color_spaces(dictionary);
        child_dictionary(doc, dictionary, b"Resources", from_color_spaces);
        if let Some(space) = dictionary.get(b"ColorSpace") {
            found.definition(doc, space, 0);
        }
        if !found.all()
            && let Object::Stream(stream) = &**value
            && (content.contains(reference) || is_content(&stream.dict))
        {
            match allowance.decode(stream) {
                Ok(bytes) => {
                    content_colour(&bytes, &mut found);
                }
                Err(_) => found.incomplete = true,
            }
        }
    }
    found
}
