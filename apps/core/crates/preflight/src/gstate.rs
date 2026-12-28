//! PDF/A-2 6.2.5, the extended graphics state: device-dependent settings a conforming file may not
//! rely on.
//!
//! - no transfer function: no `/TR` entry, and `/TR2` only as `/Default` (ISO 32000-1 10.4);
//! - no `/HTP` (halftone phase) entry, a PDF 1.2 key ISO 32000-1 no longer defines;
//! - halftones of type 1 or 5 only, without a `/HalftoneName` (ISO 32000-1 10.5.5); the halftones
//!   a type 5 halftone holds for its colorants are checked the same way;
//! - a halftone's `/TransferFunction` only where one is needed: a type 5 halftone's component for
//!   a non-primary colorant has one, and no other halftone does. The primary colour components
//!   are those of the standard device spaces: Gray; Red, Green and Blue; Cyan, Magenta, Yellow
//!   and Black (ISO 32000-1 10.5.5.6; ISO 32000-2 10.6.5.6). The `Default` component is left as
//!   it is (ISO 32000-1 Table 130);
//! - a rendering intent (`/RI`) that is one of the four of ISO 32000-1 8.6.5.8, Table 70.
//!
//! Graphics state dictionaries are found as the `/ExtGState` entries of resource dictionaries
//! (`/Resources` of pages, forms, Type 3 fonts, patterns and annotation appearances, and an
//! interactive form's `/DR`), and as the `/ExtGState` of a shading pattern (ISO 32000-1 8.7.4.3,
//! Table 76). They are looked for in what the document reaches from its trailer, following
//! references, but not into private application data (`/PieceInfo`), so an object only that data
//! refers to isn't read. A map shared by reference is read once.

use std::collections::{BTreeSet, HashSet, VecDeque};

use craft_pdf::cos::{Dict, Document, ObjRef, Object};

/// How deep a direct object is followed: as deep as the parser nests them.
const MAX_DEPTH: u8 = 128;
/// How many indirect reference hops a dictionary lookup follows, matching `Document::resolve`.
const MAX_REF_HOPS: u8 = 32;
/// The rendering intents of ISO 32000-1 Table 70.
const INTENTS: [&[u8]; 4] = [b"AbsoluteColorimetric", b"RelativeColorimetric", b"Saturation", b"Perceptual"];
/// The entries of a type 5 halftone that aren't colorant halftones.
const HALFTONE_KEYS: [&[u8]; 4] = [b"Type", b"HalftoneType", b"HalftoneName", b"TransferFunction"];
/// The primary colour components of DeviceGray, DeviceRGB and DeviceCMYK, whose halftones take
/// the graphics state's transfer function.
const PRIMARY: [&[u8]; 8] = [b"Gray", b"Red", b"Green", b"Blue", b"Cyan", b"Magenta", b"Yellow", b"Black"];
/// The entries that hold resource dictionaries.
const RESOURCES: [&[u8]; 2] = [b"Resources", b"DR"];

/// What the graphics states of a document break of 6.2.5.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Findings {
    /// A graphics state has a `/TR` entry.
    pub(crate) transfer: bool,
    /// A graphics state has a `/TR2` other than `/Default`.
    pub(crate) transfer2: bool,
    /// A graphics state has an `/HTP`.
    pub(crate) phase: bool,
    /// Halftone types other than 1 and 5, in order.
    pub(crate) halftone_types: BTreeSet<i64>,
    /// A halftone's `/HalftoneType` is missing or isn't an integer.
    pub(crate) untyped: bool,
    /// A halftone has a `/HalftoneName`.
    pub(crate) halftone_name: bool,
    /// A halftone that may not have a `/TransferFunction` has one.
    pub(crate) halftone_transfer: bool,
    /// Non-primary colorants whose halftone has no `/TransferFunction`, in name order.
    pub(crate) missing_transfer: BTreeSet<String>,
    /// Rendering intents outside Table 70, in name order.
    pub(crate) intents: BTreeSet<String>,
    /// A rendering intent isn't a name.
    pub(crate) intent_not_name: bool,
}

pub(crate) fn check(doc: &Document) -> Findings {
    collect(doc).violations
}

#[cfg(test)]
pub(crate) fn reached(doc: &Document) -> usize {
    collect(doc).seen.len()
}

fn collect(doc: &Document) -> Inspector<'_> {
    let mut state = Inspector {
        doc,
        visited_by_role: std::array::from_fn(|_| HashSet::new()),
        seen: HashSet::new(),
        next: VecDeque::new(),
        violations: Findings::default(),
    };
    state.inspect_dict(doc.trailer(), 0);
    while let Some(reference) = state.next.pop_front() {
        state.inspect_object(&doc.get(reference), 0);
    }
    state
}

#[derive(Clone, Copy)]
enum Role {
    Resources = 0,
    StateMap = 1,
    GraphicsState = 2,
}

struct Inspector<'a> {
    doc: &'a Document,
    visited_by_role: [HashSet<u32>; 3],
    seen: HashSet<u32>,
    next: VecDeque<ObjRef>,
    violations: Findings,
}

impl Inspector<'_> {
    fn inspect_object(&mut self, object: &Object, depth: u8) {
        if depth > MAX_DEPTH {
            return;
        }
        match object {
            Object::Ref(reference) => {
                if self.seen.insert(reference.num) {
                    self.next.push_back(*reference);
                }
            }
            Object::Array(items) => {
                for child in items {
                    self.inspect_object(child, depth + 1);
                }
            }
            Object::Dict(dict) => self.inspect_dict(dict, depth),
            Object::Stream(stream) => self.inspect_dict(&stream.dict, depth),
            _ => {}
        }
    }

    fn inspect_dict(&mut self, dict: &Dict, depth: u8) {
        for key in RESOURCES {
            if let Some(resource) = dict.get(key) {
                self.as_role(resource, Role::Resources);
            }
        }
        let shading_pattern = self.read(dict, b"PatternType", |value| matches!(value, Object::Int(2))).unwrap_or_default();
        if shading_pattern && let Some(graphics) = dict.get(b"ExtGState") {
            self.as_role(graphics, Role::GraphicsState);
        }
        for (key, object) in dict.iter() {
            if key != b"PieceInfo" {
                self.inspect_object(object, depth + 1);
            }
        }
    }

    fn as_role(&mut self, value: &Object, role: Role) {
        if let Some(reference) = value.as_ref() {
            // Only commit aliases to the role cache after reaching a terminal target.
            // An overlong or cyclic path cannot hide the same target on a valid path.
            let mut aliases = [0; MAX_REF_HOPS as usize + 1];
            let mut next = reference;
            let read = &mut self.visited_by_role[role as usize];
            for index in 0..aliases.len() {
                if read.contains(&next.num) || aliases[..index].contains(&next.num) {
                    return;
                }
                aliases[index] = next.num;
                let target = self.doc.get(next);
                if let Object::Ref(reference) = &*target {
                    next = *reference;
                } else {
                    read.extend(aliases[..=index].iter().copied());
                    if let Some(dict) = target.as_dict() {
                        self.dispatch(dict, role);
                    }
                    break;
                }
            }
        } else if let Some(dict) = value.as_dict() {
            self.dispatch(dict, role);
        }
    }

    fn dispatch(&mut self, dict: &Dict, role: Role) {
        match role {
            Role::Resources => {
                if let Some(states) = dict.get(b"ExtGState") {
                    self.as_role(states, Role::StateMap);
                }
            }
            Role::StateMap => {
                for (_, value) in dict.iter() {
                    self.as_role(value, Role::GraphicsState);
                }
            }
            Role::GraphicsState => self.state(dict),
        }
    }

    fn read<T>(&self, dict: &Dict, key: &[u8], f: impl FnOnce(&Object) -> T) -> Option<T> {
        read_value(self.doc, dict.get(key)?, f)
    }

    fn state(&mut self, dict: &Dict) {
        self.violations.transfer |= self.read(dict, b"TR", |_| ()).is_some();
        self.violations.transfer2 |= self.read(dict, b"TR2", |v| v.as_name() != Some(b"Default")).unwrap_or_default();
        self.violations.phase |= self.read(dict, b"HTP", |_| ()).is_some();
        let doc = self.doc;
        if let Some(halftone) = dict.get(b"HT") {
            read_value(doc, halftone, |halftone| {
                if let Some(dict) = halftone.as_dict() {
                    self.halftone(dict, None);
                } else if halftone.as_name() != Some(b"Default") {
                    self.violations.untyped = true;
                }
            });
        }
        if let Some(intent) = dict.get(b"RI") {
            read_value(doc, intent, |intent| match intent.as_name() {
                Some(name) if INTENTS.contains(&name) => {}
                Some(name) => {
                    self.violations.intents.insert(String::from_utf8_lossy(name).into_owned());
                }
                None => self.violations.intent_not_name = true,
            });
        }
    }

    fn halftone(&mut self, dict: &Dict, channel: Option<&[u8]>) {
        let ty = self.read(dict, b"HalftoneType", |value| if let Object::Int(value) = value { Some(*value) } else { None }).flatten();
        match ty {
            Some(1 | 5) => {}
            Some(ty) => {
                self.violations.halftone_types.insert(ty);
            }
            None => self.violations.untyped = true,
        }
        self.violations.halftone_name |= self.read(dict, b"HalftoneName", |_| ()).is_some();
        let transfer = self.read(dict, b"TransferFunction", |_| ()).is_some();
        match channel {
            Some(b"Default") => {}
            Some(channel) if needs_transfer(channel) => {
                if !transfer {
                    self.violations.missing_transfer.insert(String::from_utf8_lossy(channel).into_owned());
                }
            }
            _ => self.violations.halftone_transfer |= transfer,
        }
        if ty == Some(5) && channel.is_none() {
            let doc = self.doc;
            for (component, value) in dict.iter().filter(|(key, _)| !HALFTONE_KEYS.contains(&key.as_slice())) {
                read_value(doc, value, |value| {
                    if let Some(child) = value.as_dict() {
                        self.halftone(child, Some(component));
                    } else {
                        self.violations.untyped = true;
                        if needs_transfer(component) {
                            self.violations.missing_transfer.insert(String::from_utf8_lossy(component).into_owned());
                        }
                    }
                });
            }
        }
    }
}

fn needs_transfer(channel: &[u8]) -> bool {
    channel != b"Default" && !PRIMARY.contains(&channel)
}

fn read_value<T>(doc: &Document, value: &Object, read: impl FnOnce(&Object) -> T) -> Option<T> {
    let complete = |value: &Object| !matches!(value, Object::Ref(_) | Object::Null);
    if value.as_ref().is_some() {
        let actual = doc.resolve(value);
        complete(&actual).then(|| read(&actual))
    } else {
        complete(value).then(|| read(value))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::sync::Arc;

    use craft_pdf::cos::Document;

    use super::{Findings, check};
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
    fn type5_halftone_transfer_function_is_not_treated_as_colorant() {
        let doc = build(&[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>",
            "<< /Type /Page /Parent 2 0 R /Resources << /ExtGState << /G << /HT << /HalftoneType 5 /Default 5 0 R /Cyan 5 0 R /TransferFunction 4 0 R >> >> >> >> >>",
            "<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >>",
            "<< /HalftoneType 1 /Frequency 60 /Angle 45 /SpotFunction /Round >>",
        ]);
        let found = check(&doc);
        assert_eq!(found, Findings { halftone_transfer: true, ..Findings::default() });
        let messages: Vec<String> = verify(&doc, Level::A2b).into_iter().filter(|i| i.clause == "6.2.5").map(|i| i.message).collect();
        assert_eq!(messages, ["A halftone has a transfer function, which only a non-primary colorant's halftone may have"]);
    }

    #[test]
    fn type5_halftone_non_dict_colorant_reports_untyped_and_missing_transfer() {
        let doc = build(&[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>",
            "<< /Type /Page /Parent 2 0 R /Resources << /ExtGState << /G << /HT << /HalftoneType 5 /Default 4 0 R /Spot /Default /NullColorant null >> >> >> >> >>",
            "<< /HalftoneType 1 /Frequency 60 /Angle 45 /SpotFunction /Round >>",
        ]);
        let found = check(&doc);
        assert_eq!(found, Findings { untyped: true, missing_transfer: BTreeSet::from(["Spot".to_string()]), ..Findings::default() });
    }

    #[test]
    fn non_default_non_dict_halftone_reports_untyped() {
        for ht in ["/Round", "42", "[1 2]", "(Screen)"] {
            let page = format!("<< /Type /Page /Parent 2 0 R /Resources << /ExtGState << /G << /HT {ht} >> >> >> >>");
            let doc = build(&["<< /Type /Catalog /Pages 2 0 R >>", "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>", &page]);
            assert_eq!(check(&doc), Findings { untyped: true, ..Findings::default() }, "{ht}");
            let messages: Vec<String> = verify(&doc, Level::A2b).into_iter().filter(|i| i.clause == "6.2.5").map(|i| i.message).collect();
            assert_eq!(messages, ["A halftone's HalftoneType is missing or isn't an integer"], "{ht}");
        }
        for allowed in ["/Default", "null"] {
            let page = format!("<< /Type /Page /Parent 2 0 R /Resources << /ExtGState << /G << /HT {allowed} >> >> >> >>");
            let doc = build(&["<< /Type /Catalog /Pages 2 0 R >>", "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>", &page]);
            assert_eq!(check(&doc), Findings::default(), "{allowed}");
        }
    }

    #[test]
    fn chained_indirect_references_and_cycles_resolve_across_gstate() {
        // Multi-hop chains to conformant values (/Default, null, /Perceptual, HalftoneType 1) must not trigger false positives.
        let conformant = build(&[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>",
            "<< /Type /Page /Parent 2 0 R /Resources 4 0 R >>",
            "5 0 R",
            "<< /ExtGState 6 0 R /Pattern << /P << /PatternType 18 0 R /Shading << /ShadingType 2 >> /ExtGState 8 0 R >> >> >>",
            "7 0 R",
            "<< /G 8 0 R /Cycle 22 0 R >>",
            "9 0 R",
            "<< /TR 10 0 R /TR2 12 0 R /HT 14 0 R /RI 16 0 R /HTP 22 0 R >>",
            "11 0 R",
            "null",
            "13 0 R",
            "/Default",
            "15 0 R",
            "<< /HalftoneType 20 0 R /HalftoneName 10 0 R /TransferFunction 10 0 R >>",
            "17 0 R",
            "/Perceptual",
            "19 0 R",
            "2",
            "21 0 R",
            "1",
            "23 0 R",
            "22 0 R",
        ]);
        assert_eq!(check(&conformant), Findings::default());

        // Multi-hop chains to forbidden settings and shading pattern ExtGState are still caught,
        // while non-shading /PatternType values (1, null, real 2.0) do not treat /ExtGState as a single state.
        let violations = build(&[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>",
            "<< /Type /Page /Parent 2 0 R /Resources 4 0 R >>",
            "5 0 R",
            "<< /ExtGState 6 0 R /Pattern << /S << /PatternType 14 0 R /Shading << /ShadingType 2 >> /ExtGState 10 0 R >> /T << /PatternType 1 /ExtGState << /TR2 /Identity >> >> /N << /PatternType null /ExtGState << /HTP [0 1] >> >> /R << /PatternType 2.0 /ExtGState << /RI /Custom >> >> >> >>",
            "7 0 R",
            "<< /G 8 0 R >>",
            "9 0 R",
            "<< /HT 12 0 R >>",
            "11 0 R",
            "<< /TR /Identity >>",
            "13 0 R",
            "/Round",
            "15 0 R",
            "2",
        ]);
        assert_eq!(check(&violations), Findings { transfer: true, untyped: true, ..Findings::default() });
    }

    #[test]
    fn aborted_deep_ref_chain_and_shared_role_dict_do_not_hide_findings() {
        // Objects 4..=38 form a 35-hop chain to object 39 (`<< /TR /Identity >>`), exceeding MAX_REF_HOPS
        // from `/Long 4 0 R`, while `/Short 37 0 R` reaches object 39 in two hops.
        let mut objs = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /Resources << /ExtGState << /Long 4 0 R /Short 37 0 R >> >> >>".to_owned(),
        ];
        for next in 5..=39 {
            objs.push(format!("{next} 0 R"));
        }
        objs.push("<< /TR /Identity >>".to_owned());
        let refs: Vec<&str> = objs.iter().map(String::as_str).collect();
        assert_eq!(check(&build(&refs)), Findings { transfer: true, ..Findings::default() });

        // One dictionary reused as /Resources, /ExtGState map, and graphics state is still checked in each role.
        let reused = build(&[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>",
            "<< /Type /Page /Parent 2 0 R /Resources 4 0 R >>",
            "<< /ExtGState 4 0 R /G 4 0 R /HTP [0 1] >>",
        ]);
        assert_eq!(check(&reused), Findings { phase: true, ..Findings::default() });
    }
}
