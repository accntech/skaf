//! PDF/A-2 6.2.10: a graphics state's blend mode is one ISO 32000-1 defines, and a page that
//! contains transparency, in a file without a PDF/A output intent, names its blending colour
//! space: its `/Group` dictionary has a `/CS` entry, which as any colour space in such a file is
//! not a device space without a default (6.2.4.3).
//!
//! A page contains transparency when something its resources reach can paint transparently (ISO
//! 32000-1 11.6.4.4 to 11.6.6): a graphics state with a constant alpha (`/CA`, `/ca`) below 1,
//! a blend mode other than `Normal` or `Compatible`, or a soft mask; an image with a soft mask
//! (`/SMask`, or `/SMaskInData` above 0); or a transparency group XObject. The resources looked
//! through are the page's own, those of the form XObjects, tiling patterns and Type 3 fonts they
//! hold, and those of the appearance streams of the page's annotations. Whether the content uses
//! a resource is not asked: a resource a page holds is one it may paint with. Blend modes are read
//! from the same graphics states, so private data (`/PieceInfo`) is never taken for one.

use std::collections::HashMap;

use craft_pdf::cos::{Dict, Document, ObjRef, Object};

/// How many dictionaries one page's search reads, across its resources, XObjects, patterns, Type
/// 3 fonts and appearance streams. An object [`Shared`] holds counts as one read.
const MAX_VISITS: usize = 4096;
/// How deep resources nest (a form XObject in a form XObject, ...).
const MAX_DEPTH: usize = 32;
/// The resource categories that hold what a page paints with, read in this order.
/// How many unknown blend mode names one search gathers: enough to name them in the report,
/// without a `/BM` array of a million names comparing each with all the others.
const MAX_BLEND_NAMES: usize = 32;
/// How many objects [`Shared`] keeps what was found under.
const MAX_SHARED: usize = 1 << 16;

/// What the graphics a page's resources reach paint with.
#[derive(Clone, Debug, Default)]
pub(crate) struct Painting {
    /// Something paints transparently.
    pub(crate) transparency: bool,
    /// Something paints with a soft mask, a constant alpha below 1 or a blend mode: what
    /// `transparency` holds except a transparency group, which on its own paints opaque content
    /// as it would be painted without it ([`crate::page_uses_transparency`]).
    pub(crate) paints_transparently: bool,
    /// The blend modes graphics states name that ISO 32000-1 doesn't define.
    pub(crate) unknown_blend_modes: Vec<String>,
}

impl Painting {
    fn merge(&mut self, other: &Self) {
        self.transparency |= other.transparency;
        self.paints_transparently |= other.paints_transparently;
        for label in &other.unknown_blend_modes {
            self.unknown(label);
        }
    }

    fn unknown(&mut self, label: &str) {
        if self.unknown_blend_modes.len() < MAX_BLEND_NAMES && !self.unknown_blend_modes.iter().any(|name| name == label) {
            self.unknown_blend_modes.push(label.to_owned());
        }
    }
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum Role {
    Resources,
    GraphicsState,
    Stream,
    Pattern,
    Font,
}

type Key = (ObjRef, Role);

#[derive(Default)]
pub(crate) struct Shared(HashMap<Key, Painting>);

fn resolve<T>(doc: &Document, value: &Object, f: impl FnOnce(&Object) -> T) -> T {
    if value.as_ref().is_some() { f(&doc.resolve(value)) } else { f(value) }
}

fn named(doc: &Document, dict: &Dict, key: &[u8], want: &[u8]) -> bool {
    dict.get(key).is_some_and(|value| resolve(doc, value, |value| value.as_name() == Some(want)))
}

fn entry<T>(doc: &Document, dict: &Dict, key: &[u8], read: impl FnOnce(&Object) -> Option<T>) -> Option<T> {
    resolve(doc, dict.get(key)?, read)
}

pub(crate) fn page_painting(doc: &Document, page: &Dict, shared: &mut Shared) -> Painting {
    scan(doc, page, shared).0
}

#[cfg(test)]
pub(crate) fn page_reads(doc: &Document, page: &Dict, shared: &mut Shared) -> usize {
    scan(doc, page, shared).1
}

fn scan(doc: &Document, page: &Dict, shared: &mut Shared) -> (Painting, usize) {
    let mut reader = Reader { doc, shared, visited: HashMap::new(), budget: MAX_VISITS };
    let mut output = Painting::default();
    if let Some(resources) = page.get(b"Resources") {
        output.merge(&reader.visit(resources, Role::Resources, 0).0);
    }
    entry(doc, page, b"Annots", |array| {
        for annotation in array.as_array()? {
            if reader.budget == 0 {
                break;
            }
            resolve(doc, annotation, |annot| {
                entry(doc, annot.as_dict()?, b"AP", |normal| {
                    for (_, appearance) in normal.as_dict()?.iter() {
                        resolve(doc, appearance, |object| match object {
                            Object::Stream(_) => output.merge(&reader.visit(appearance, Role::Stream, 0).0),
                            Object::Dict(states) => {
                                for (_, state) in states.iter() {
                                    output.merge(&reader.visit(state, Role::Stream, 0).0);
                                }
                            }
                            _ => {}
                        });
                    }
                    Some(())
                })
            });
        }
        Some(())
    });
    (output, MAX_VISITS - reader.budget)
}

struct Reader<'a> {
    doc: &'a Document,
    shared: &'a mut Shared,
    visited: HashMap<Key, usize>,
    budget: usize,
}

impl Reader<'_> {
    fn visit(&mut self, object: &Object, role: Role, depth: usize) -> (Painting, bool) {
        if self.budget == 0 || depth > MAX_DEPTH {
            return (Painting::default(), false);
        }
        let key = object.as_ref().map(|reference| (reference, role));
        if let Some(key) = key {
            if let Some(previous) = self.shared.0.get(&key) {
                self.budget -= 1;
                return (previous.clone(), true);
            }
            if self.visited.get(&key).is_some_and(|&previous| previous <= depth) {
                return (Painting::default(), false);
            }
            self.visited.insert(key, depth);
        }
        self.budget -= 1;
        let doc = self.doc;
        let result = resolve(doc, object, |object| self.inspect(object, role, depth));
        if result.1
            && let Some(key) = key
            && self.shared.0.len() < MAX_SHARED
        {
            self.shared.0.insert(key, result.0.clone());
        }
        result
    }

    fn inspect(&mut self, object: &Object, role: Role, depth: usize) -> (Painting, bool) {
        let mut painting = Painting::default();
        let mut complete = true;
        let doc = self.doc;
        let mut visit = |this: &mut Self, value: &Object, role, depth| {
            let (branch, finished) = this.visit(value, role, depth);
            painting.merge(&branch);
            complete &= finished;
        };

        let dict = if matches!(role, Role::Stream) {
            let Object::Stream(stream) = object else { return (painting, complete) };
            &stream.dict
        } else {
            let Some(dict) = object.as_dict() else { return (painting, complete) };
            dict
        };
        match role {
            Role::Resources => {
                for (category, role) in
                    [(b"ExtGState".as_slice(), Role::GraphicsState), (b"XObject", Role::Stream), (b"Pattern", Role::Pattern), (b"Font", Role::Font)]
                {
                    entry(doc, dict, category, |items| {
                        for (_, item) in items.as_dict()?.iter() {
                            if self.budget == 0 {
                                // A visit beyond the limit marks the cached result incomplete.
                                visit(self, item, role, depth);
                                return None;
                            }
                            visit(self, item, role, depth);
                        }
                        Some(())
                    });
                }
            }
            Role::GraphicsState => {
                let mut local = graphics(doc, dict);
                let mask = entry(doc, dict, b"SMask", |mask| {
                    let Object::Dict(mask) = mask else { return None };
                    local.transparency = true;
                    local.paints_transparently = true;
                    mask.get(b"G").map(|group| self.visit(group, Role::Stream, depth + 1))
                });
                if let Some((other, finished)) = mask {
                    local.merge(&other);
                    complete = finished;
                }
                return (local, complete);
            }
            Role::Stream if named(doc, dict, b"Subtype", b"Image") => {
                let soft_mask = entry(doc, dict, b"SMask", |mask| Some(matches!(mask, Object::Stream(_)))).unwrap_or_default();
                let embedded = entry(doc, dict, b"SMaskInData", Object::as_int).is_some_and(|value| value > 0);
                painting.transparency = soft_mask || embedded;
                painting.paints_transparently = painting.transparency;
            }
            Role::Stream => {
                let grouped = entry(doc, dict, b"Group", |group| Some(named(doc, group.as_dict()?, b"S", b"Transparency"))).unwrap_or_default();
                if let Some(resources) = dict.get(b"Resources") {
                    visit(self, resources, Role::Resources, depth + 1);
                }
                painting.transparency |= grouped;
            }
            Role::Pattern => {
                for (key, role) in [(b"ExtGState".as_slice(), Role::GraphicsState), (b"Resources", Role::Resources)] {
                    if let Some(value) = dict.get(key) {
                        visit(self, value, role, depth + 1);
                    }
                }
            }
            Role::Font if named(doc, dict, b"Subtype", b"Type3") => {
                if let Some(resources) = dict.get(b"Resources") {
                    visit(self, resources, Role::Resources, depth + 1);
                }
            }
            Role::Font => {}
        }
        (painting, complete)
    }
}

fn graphics(doc: &Document, state: &Dict) -> Painting {
    let mut painting = Painting::default();
    let mut first = true;
    let mut blend = false;
    let mut analyze_blend = |value: &Object| {
        if let Some(mode) = value.as_name() {
            if first {
                blend = !matches!(mode, b"Normal" | b"Compatible");
                first = false;
            }
            if !BLEND_MODES.contains(&mode) {
                painting.unknown(&String::from_utf8_lossy(mode));
            }
        }
    };
    if let Some(mode) = state.get(b"BM") {
        resolve(doc, mode, |value| {
            if let Object::Array(names) = value {
                for name in names {
                    resolve(doc, name, &mut analyze_blend);
                }
            } else {
                analyze_blend(value);
            }
        });
    }
    let partial_alpha = [b"CA".as_slice(), b"ca"].iter().any(|key| entry(doc, state, key, Object::as_f64).is_some_and(|n| n < 1.0));
    painting.transparency = partial_alpha || blend;
    painting.paints_transparently = painting.transparency;
    painting
}

pub(crate) fn page_names_blending_space(doc: &Document, page: &Dict) -> bool {
    entry(doc, page, b"Group", |group| {
        entry(doc, group.as_dict()?, b"CS", |chosen| {
            let device = |name: &[u8]| match name {
                b"DeviceGray" => Some((b"DefaultGray".as_slice(), 1)),
                b"DeviceRGB" => Some((b"DefaultRGB".as_slice(), 3)),
                b"DeviceCMYK" => Some((b"DefaultCMYK".as_slice(), 4)),
                _ => None,
            };
            let alternative = match chosen {
                Object::Name(name) => device(name),
                Object::Array(names) => match names.as_slice() {
                    [family] => resolve(doc, family, |family| family.as_name().and_then(device)),
                    _ => None,
                },
                _ => None,
            };
            if let Some((key, count)) = alternative {
                entry(doc, page, b"Resources", |resources| {
                    entry(doc, resources.as_dict()?, b"ColorSpace", |spaces| {
                        entry(doc, spaces.as_dict()?, key, |space| blending_components(doc, space))
                    })
                })
                .filter(|&components| components == count)
            } else {
                blending_components(doc, chosen)
            }
        })
    })
    .is_some()
}

fn blending_components(doc: &Document, value: &Object) -> Option<i64> {
    let members = value.as_array()?;
    let family = members.first()?;
    resolve(doc, family, |family| match family.as_name()? {
        b"CalGray" | b"CalRGB" => resolve(doc, members.get(1)?, |params| {
            entry(doc, params.as_dict()?, b"WhitePoint", |white| {
                let [a, b, c] = white.as_array()?.as_slice() else { return None };
                let read = |coordinate| resolve(doc, coordinate, Object::as_f64);
                (read(a)? > 0.0 && read(b)? == 1.0 && read(c)? > 0.0).then_some(if family.as_name() == Some(b"CalGray") { 1 } else { 3 })
            })
        }),
        b"ICCBased" => resolve(doc, members.get(1)?, |profile| {
            let Object::Stream(stream) = profile else { return None };
            let count = entry(doc, &stream.dict, b"N", Object::as_int).filter(|n| matches!(n, 1 | 3 | 4))?;
            if let Ok(bytes) = stream.decoded_within(super::MAX_ICC_PROFILE)
                && let Some(space) = bytes.get(16..20)
            {
                let expected = match space {
                    b"GRAY" => 1,
                    b"RGB " => 3,
                    b"CMYK" => 4,
                    _ => return None,
                };
                (count == expected).then_some(count)
            } else {
                Some(count)
            }
        }),
        _ => None,
    })
}

/// The blend modes of ISO 32000-1 11.3.5 (Tables 136 and 137), and `Compatible` (Table 58).
const BLEND_MODES: &[&[u8]] = &[
    b"Normal",
    b"Compatible",
    b"Multiply",
    b"Screen",
    b"Overlay",
    b"Darken",
    b"Lighten",
    b"ColorDodge",
    b"ColorBurn",
    b"HardLight",
    b"SoftLight",
    b"Difference",
    b"Exclusion",
    b"Hue",
    b"Saturation",
    b"Color",
    b"Luminosity",
];

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use craft_pdf::cos::Document;

    use super::{Shared, page_names_blending_space, page_painting};
    use crate::{Level, verify};

    fn build(objs: &[&str]) -> Document {
        let mut out = b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n".to_vec();
        let mut offsets = Vec::new();
        for (i, o) in objs.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n{o}\nendobj\n", i + 1).as_bytes());
        }
        let xref = out.len();
        out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
        for o in offsets {
            out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
        }
        let id = "/ID [<00112233445566778899AABBCCDDEEFF> <00112233445566778899AABBCCDDEEFF>]";
        out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R {id} >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).as_bytes());
        Document::open(Arc::new(out)).unwrap()
    }

    #[test]
    fn walks_soft_mask_transparency_group_for_unknown_blend_modes() {
        let doc = build(&[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>",
            "<< /Type /Page /Parent 2 0 R /Group << /S /Transparency /CS [/CalRGB << /WhitePoint [0.9505 1 1.089] >>] >> /Resources << /ExtGState << /G0 << /SMask << /Type /Mask /S /Luminosity /G 4 0 R >> >> >> >> >>",
            "<< /Type /XObject /Subtype /Form /BBox [0 0 10 10] /Resources << /ExtGState << /G1 << /BM /MaskCustom >> >> >> /Length 0 >>\nstream\n\nendstream",
        ]);
        let page = &baya_pdf_model::pages(&doc)[0];
        let painting = page_painting(&doc, &page.dict, &mut Shared::default());
        assert!(painting.transparency);
        assert_eq!(painting.unknown_blend_modes, ["MaskCustom"]);
        let messages: Vec<String> = verify(&doc, Level::A2b).into_iter().filter(|i| i.clause == "6.2.10").map(|i| i.message).collect();
        assert_eq!(messages, ["A graphics state uses the blend mode MaskCustom, which ISO 32000-1 doesn't define"]);
    }

    #[test]
    fn resolves_indirect_subtypes_and_transparency_group_kinds() {
        // Indirect `/Image` subtype on an image with `/SMaskInData 1`.
        let doc = build(&[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>",
            "<< /Type /Page /Parent 2 0 R /Resources << /XObject << /Im 4 0 R >> >> >>",
            "<< /Type /XObject /Subtype 5 0 R /Width 1 /Height 1 /SMaskInData 1 /Length 0 >>\nstream\n\nendstream",
            "/Image",
        ]);
        let page = &baya_pdf_model::pages(&doc)[0];
        assert!(page_painting(&doc, &page.dict, &mut Shared::default()).transparency);

        // Indirect `/Transparency` group kind `/S` on a form XObject.
        let doc = build(&[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>",
            "<< /Type /Page /Parent 2 0 R /Resources << /XObject << /Fm 4 0 R >> >> >>",
            "<< /Type /XObject /Subtype /Form /BBox [0 0 10 10] /Group << /S 5 0 R >> /Length 0 >>\nstream\n\nendstream",
            "/Transparency",
        ]);
        let page = &baya_pdf_model::pages(&doc)[0];
        assert!(page_painting(&doc, &page.dict, &mut Shared::default()).transparency);

        // Indirect `/Type3` subtype on a font with translucent resources and an unknown blend mode.
        let doc = build(&[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>",
            "<< /Type /Page /Parent 2 0 R /Resources << /Font << /F0 4 0 R >> >> >>",
            "<< /Type /Font /Subtype 5 0 R /Resources << /ExtGState << /G << /ca 0.5 /BM /T3Mode >> >> >> >>",
            "/Type3",
        ]);
        let page = &baya_pdf_model::pages(&doc)[0];
        let painting = page_painting(&doc, &page.dict, &mut Shared::default());
        assert!(painting.transparency);
        assert_eq!(painting.unknown_blend_modes, ["T3Mode"]);
    }

    #[test]
    fn accepts_single_element_device_colour_array_with_default_space() {
        let cal_rgb = "[/CalRGB << /WhitePoint [0.9505 1 1.089] >>]";
        let doc = build(&[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R 4 0 R 5 0 R 6 0 R] /Count 4 /MediaBox [0 0 200 200] >>",
            &format!(
                "<< /Type /Page /Parent 2 0 R /Group << /S /Transparency /CS [/DeviceRGB] >> /Resources << /ColorSpace << /DefaultRGB {cal_rgb} >> >> >>"
            ),
            &format!(
                "<< /Type /Page /Parent 2 0 R /Group << /S /Transparency /CS [7 0 R] >> /Resources << /ColorSpace << /DefaultRGB {cal_rgb} >> >> >>"
            ),
            "<< /Type /Page /Parent 2 0 R /Group << /S /Transparency /CS [/DeviceRGB] >> /Resources << >> >>",
            &format!(
                "<< /Type /Page /Parent 2 0 R /Group << /S /Transparency /CS [/DeviceRGB /Extra] >> /Resources << /ColorSpace << /DefaultRGB {cal_rgb} >> >> >>"
            ),
            "/DeviceRGB",
        ]);
        let pages = baya_pdf_model::pages(&doc);
        assert!(page_names_blending_space(&doc, &pages[0].dict));
        assert!(page_names_blending_space(&doc, &pages[1].dict));
        assert!(!page_names_blending_space(&doc, &pages[2].dict));
        assert!(!page_names_blending_space(&doc, &pages[3].dict));
    }

    #[test]
    fn a_transparency_group_alone_does_not_paint_transparently() {
        let doc = build(&[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>",
            "<< /Type /Page /Parent 2 0 R /Resources << /XObject << /Fm 4 0 R >> >> >>",
            "<< /Type /XObject /Subtype /Form /BBox [0 0 10 10] /Group << /S /Transparency >> /Length 0 >>\nstream\n\nendstream",
        ]);
        let page = &baya_pdf_model::pages(&doc)[0];
        assert!(page_painting(&doc, &page.dict, &mut Shared::default()).transparency);
        assert!(!crate::page_uses_transparency(&doc, &page.dict));

        // The same group with a constant alpha below 1 inside it.
        let doc = build(&[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>",
            "<< /Type /Page /Parent 2 0 R /Resources << /XObject << /Fm 4 0 R >> >> >>",
            "<< /Type /XObject /Subtype /Form /BBox [0 0 10 10] /Group << /S /Transparency >> /Resources << /ExtGState << /G << /ca 0.5 >> >> >> /Length 0 >>\nstream\n\nendstream",
        ]);
        let page = &baya_pdf_model::pages(&doc)[0];
        assert!(crate::page_uses_transparency(&doc, &page.dict));
    }
}
