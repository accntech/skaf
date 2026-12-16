//! PDF/A-2 6.2.4.4, Separation and DeviceN colour spaces:
//!
//! - Separation spaces of the same colorant name agree on their alternate space and tint
//!   transform, also where a DeviceN space's `/Colorants` dictionary holds them. They are compared
//!   as objects, whether stored directly or by reference, at any depth (ISO 32000-1 7.3.10);
//! - a DeviceN space names each spot colorant it uses in the `/Colorants` dictionary of its
//!   attributes (ISO 32000-1 8.6.6.5, Table 71); a null or missing entry defines nothing. The
//!   process colorants (`Cyan`, `Magenta`, `Yellow`, `Black`, and those an NChannel space's
//!   `/Process` lists) and `None` are not spot colorants.
//!
//! Colour spaces are found wherever they are written: in resource dictionaries, images, shadings
//! and other colour spaces, direct or by reference.

use std::collections::{BTreeSet, HashMap, HashSet};

use craft_pdf::cos::{DecodeBudget, Dict, Document, ObjRef, Object, Stream};

/// How deep a direct object is followed (arrays and dictionaries inside one another): as deep as
/// the parser nests them.
const MAX_DEPTH: u8 = 128;
/// How deep two definitions are compared, references followed.
const MAX_COMPARE_DEPTH: u8 = 32;
/// How many object pairs the comparisons of one document visit in all. Past it, a comparison
/// claims no difference.
const MAX_COMPARE_STEPS: u32 = 1 << 20;
/// The decoded bytes the stream comparisons of one document may spend in all.
const MAX_COMPARE_BYTES: usize = 64 << 20;
/// The stream entries that say how the data is stored, not what it is.
const ENCODING: [&[u8]; 3] = [b"Length", b"Filter", b"DecodeParms"];
/// The colorants of DeviceCMYK, which a DeviceN space may name without defining them.
const PROCESS: [&[u8]; 4] = [b"Cyan", b"Magenta", b"Yellow", b"Black"];

/// What the colour spaces of a document break of 6.2.4.4.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Findings {
    /// Colorant names whose Separation spaces differ, in name order.
    pub(crate) differing: BTreeSet<String>,
    /// Spot colorants a DeviceN space uses without a `/Colorants` entry, in name order.
    pub(crate) undefined: BTreeSet<String>,
}

pub(crate) fn check(doc: &Document, objects: &[(ObjRef, std::sync::Arc<Object>)]) -> Findings {
    let mut scan = Definitions {
        doc,
        first: HashMap::new(),
        problems: Findings::default(),
        comparator: Comparator {
            document: doc,
            confirmed: HashSet::new(),
            pairs_left: MAX_COMPARE_STEPS,
            decoded: DecodeBudget::new(MAX_COMPARE_BYTES, 0),
        },
    };
    for (_, object) in objects {
        shapes(object, 0, &mut |array| scan.record(array));
    }
    scan.problems
}

fn shapes<'a>(value: &'a Object, depth: u8, visit: &mut impl FnMut(&'a [Object])) {
    if depth > MAX_DEPTH {
        return;
    }
    let fields = match value {
        Object::Array(entries) => {
            visit(entries);
            for entry in entries {
                shapes(entry, depth + 1, visit);
            }
            return;
        }
        Object::Dict(dict) => dict,
        Object::Stream(stream) => &stream.dict,
        _ => return,
    };
    for (_, entry) in fields.iter() {
        shapes(entry, depth + 1, visit);
    }
}

fn read<T>(doc: &Document, object: &Object, examine: impl FnOnce(&Object) -> T) -> T {
    if object.as_ref().is_some() { examine(&doc.resolve(object)) } else { examine(object) }
}

fn is_named(doc: &Document, object: &Object, name: &[u8]) -> bool {
    read(doc, object, |value| value.as_name() == Some(name))
}

fn present(doc: &Document, value: &Object) -> bool {
    read(doc, value, |value| !matches!(value, Object::Null))
}

fn with_dict<T>(doc: &Document, value: Option<&Object>, f: impl FnOnce(Option<&Dict>) -> T) -> T {
    match value {
        Some(value) => read(doc, value, |value| f(value.as_dict())),
        None => f(None),
    }
}

struct Definitions<'a> {
    doc: &'a Document,
    first: HashMap<Vec<u8>, (&'a Object, &'a Object)>,
    problems: Findings,
    comparator: Comparator<'a>,
}

impl<'a> Definitions<'a> {
    fn record(&mut self, array: &'a [Object]) {
        let Some(kind) = array.first() else { return };
        let doc = self.doc;
        read(doc, kind, |kind| match kind.as_name() {
            Some(b"Separation") => {
                if let [_, name, alternate, transform, ..] = array {
                    read(doc, name, |name| {
                        let Some(name) = name.as_name() else { return };
                        if let Some(&(first_alt, first_tint)) = self.first.get(name) {
                            let comparator = &mut self.comparator;
                            if !comparator.equivalent(first_alt, alternate, 0) || !comparator.equivalent(first_tint, transform, 0) {
                                self.problems.differing.insert(String::from_utf8_lossy(name).into_owned());
                            }
                        } else {
                            self.first.insert(name.to_vec(), (alternate, transform));
                        }
                    });
                }
            }
            Some(b"DeviceN") => self.require_components(array),
            _ => {}
        });
    }

    fn require_components(&mut self, array: &[Object]) {
        let Some(names) = array.get(1) else { return };
        let doc = self.doc;
        with_dict(doc, array.get(4), |attr| {
            let process = attr
                .filter(|attr| attr.get(b"Subtype").is_some_and(|subtype| is_named(doc, subtype, b"NChannel")))
                .and_then(|attr| attr.get(b"Process"));
            let builtin: HashSet<Vec<u8>> = with_dict(doc, process, |process| {
                process.and_then(|process| process.get(b"Components")).map_or_else(HashSet::new, |components| {
                    read(doc, components, |components| {
                        components
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|item| read(doc, item, |item| item.as_name().map(<[u8]>::to_vec)))
                            .collect()
                    })
                })
            });
            let dictionary = attr.and_then(|attr| attr.get(b"Colorants"));
            with_dict(doc, dictionary, |colorants| {
                read(doc, names, |names| {
                    for value in names.as_array().into_iter().flatten() {
                        read(doc, value, |value| {
                            let Some(name) = value.as_name() else { return };
                            if name == b"None" || PROCESS.contains(&name) || builtin.contains(name) {
                                return;
                            }
                            let defined = colorants.and_then(|colorants| colorants.get(name)).is_some_and(|definition| {
                                read(doc, definition, |definition| {
                                    let Some([kind, actual, alternate, transform, ..]) = definition.as_array().map(Vec::as_slice) else {
                                        return false;
                                    };
                                    is_named(doc, kind, b"Separation")
                                        && is_named(doc, actual, name)
                                        && present(doc, alternate)
                                        && present(doc, transform)
                                })
                            });
                            if !defined {
                                self.problems.undefined.insert(String::from_utf8_lossy(name).into_owned());
                            }
                        });
                    }
                });
            });
        });
    }
}

fn same_number(integer: i64, real: f64) -> bool {
    real.is_finite() && real.trunc() == real && i128::from(integer) == real as i128 && integer as f64 == real
}

struct Comparator<'a> {
    document: &'a Document,
    confirmed: HashSet<(ObjRef, ObjRef)>,
    pairs_left: u32,
    decoded: DecodeBudget,
}

impl Comparator<'_> {
    fn equivalent(&mut self, left: &Object, right: &Object, depth: u8) -> bool {
        let pair = left.as_ref().zip(right.as_ref()).map(|(a, b)| if (a.num, a.generation) <= (b.num, b.generation) { (a, b) } else { (b, a) });
        if pair.is_some_and(|(a, b)| a == b || self.confirmed.contains(&(a, b))) || self.pairs_left == 0 {
            return true;
        }
        self.pairs_left -= 1;
        if depth > MAX_COMPARE_DEPTH {
            return false;
        }
        let doc = self.document;
        let equal = read(doc, left, |left| read(doc, right, |right| self.resolved(left, right, depth + 1)));
        if equal && let Some(pair) = pair {
            self.confirmed.insert(pair);
        }
        equal
    }

    fn resolved(&mut self, left: &Object, right: &Object, next: u8) -> bool {
        match (left, right) {
            (Object::Array(left), Object::Array(right)) => {
                left.len() == right.len() && left.iter().zip(right).all(|(a, b)| self.equivalent(a, b, next))
            }
            (Object::Dict(left), Object::Dict(right)) => self.entries(left, right, next, &[]),
            (Object::Stream(left), Object::Stream(right)) => self.bytes(left, right, next) && self.entries(&left.dict, &right.dict, next, &ENCODING),
            (Object::Int(left), Object::Real(right)) | (Object::Real(right), Object::Int(left)) => same_number(*left, *right),
            _ => left == right,
        }
    }

    fn entries(&mut self, left: &Dict, right: &Dict, depth: u8, ignore: &[&[u8]]) -> bool {
        let document = self.document;
        let count = |dict: &Dict| dict.iter().filter(|(key, value)| !ignore.contains(&key.as_slice()) && present(document, value)).count();
        count(left) == count(right)
            && left.iter().all(|(key, value)| {
                ignore.contains(&key.as_slice())
                    || !present(document, value)
                    || right.get(key).filter(|value| present(document, value)).is_some_and(|other| self.equivalent(value, other, depth))
            })
    }

    fn bytes(&mut self, left: &Stream, right: &Stream, depth: u8) -> bool {
        let same_encoding = |this: &mut Self, key: &[u8]| {
            let a = left.dict.get(key).filter(|entry| present(this.document, entry));
            let b = right.dict.get(key).filter(|entry| present(this.document, entry));
            match (a, b) {
                (Some(a), Some(b)) => this.equivalent(a, b, depth),
                _ => a.is_none() && b.is_none(),
            }
        };
        if left.raw == right.raw && same_encoding(self, b"Filter") && same_encoding(self, b"DecodeParms") {
            return true;
        }
        match (self.decoded.decode(left), self.decoded.decode(right)) {
            (Ok(a), Ok(b)) => a == b,
            _ => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::sync::Arc;

    use craft_pdf::cos::{Dict, Document, Object};

    use super::{Findings, check, same_number};
    use crate::{Level, objects, verify};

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

    fn spot_findings(spaces: &str, extra: &[&str]) -> Findings {
        let page = format!("<< /Type /Page /Parent 2 0 R /Resources << /ColorSpace << {spaces} >> >> >>");
        let mut objs = vec![
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>",
            &page,
            "<< /FunctionType 2 /Domain [0 1] /C0 [1 1 1] /C1 [1 0 0] /N 1 >>",
            "<< /FunctionType 2 /Domain [0 1] /C0 [1 1 1] /C1 [0 1 0] /N 1 >>",
            "/Separation",
            "/DeviceN",
        ];
        objs.extend_from_slice(extra);
        let doc = build(&objs);
        let verified: Vec<String> = verify(&doc, Level::A2b).into_iter().filter(|i| i.clause == "6.2.4.4").map(|i| i.message).collect();
        let found = check(&doc, &objects(&doc));
        assert_eq!(verified.len(), found.differing.len() + found.undefined.len());
        found
    }

    #[test]
    fn resolves_indirect_separation_and_devicen_family_names() {
        // Object 6 is `/Separation` and object 7 is `/DeviceN`.
        let found = spot_findings("/A [6 0 R /Gold /DeviceRGB 4 0 R] /B [/Separation /Gold /DeviceRGB 5 0 R]", &[]);
        assert_eq!(found.differing, BTreeSet::from(["Gold".to_string()]));

        let found = spot_findings("/A [7 0 R [/Foil] /DeviceRGB 4 0 R << /Colorants << >> >>]", &[]);
        assert_eq!(found.undefined, BTreeSet::from(["Foil".to_string()]));

        // A `/Colorants` entry whose `/Separation` family name is indirect defines the colorant.
        let found = spot_findings("/A [7 0 R [/Foil] /DeviceRGB 4 0 R << /Colorants << /Foil [6 0 R /Foil /DeviceRGB 4 0 R] >> >>]", &[]);
        assert_eq!(found, Findings::default());
    }

    #[test]
    fn rejects_incomplete_or_null_operand_colorant_separations() {
        for bad in [
            "[/Separation /Spot]",
            "[/Separation /Spot /DeviceRGB]",
            "[/Separation /Spot null 4 0 R]",
            "[/Separation /Spot /DeviceRGB null]",
            "[/Separation /Spot 99 0 R 4 0 R]",
            "[/Separation /Spot /DeviceRGB 99 0 R]",
        ] {
            let spaces = format!("/A [/DeviceN [/Spot] /DeviceRGB 4 0 R << /Colorants << /Spot {bad} >> >>]");
            let found = spot_findings(&spaces, &[]);
            assert_eq!(found.undefined, BTreeSet::from(["Spot".to_string()]), "{bad}");
        }
        let valid = "/A [/DeviceN [/Spot] /DeviceRGB 4 0 R << /Colorants << /Spot [/Separation /Spot /DeviceRGB 4 0 R] >> >>]";
        assert_eq!(spot_findings(valid, &[]), Findings::default());
    }

    #[test]
    fn ignores_null_dictionary_entries_and_matches_int_real_numbers() {
        let extra = [
            "<< /FunctionType 2 /Domain [0.0 1.0] /C0 [1.0 1.0 1.0] /C1 [1.0 0.0 0.0] /N 1.0 /Range null /Encode 99 0 R >>",
            "<< /FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1] /Length 15 >>\nstream\n{ dup dup pop }\nendstream",
            "<< /FunctionType 4 /Domain [0.0 1.0] /Range [0.0 1.0 0.0 1.0 0.0 1.0] /Filter null /DecodeParms null /Length 15 >>\nstream\n{ dup dup pop }\nendstream",
            "<< /FunctionType 2 /Domain [0 1] /C0 [1 1 1] /C1 [1 0.5 0] /N 1 >>",
        ];
        // Object 8 has float equivalents of object 4's integers plus null/dangling optional keys.
        let found = spot_findings("/A [/Separation /Red /DeviceRGB 4 0 R] /B [/Separation /Red /DeviceRGB 8 0 R]", &extra);
        assert_eq!(found, Findings::default());

        // Object 9 and object 10 are identical Type 4 streams where object 10 has `/Filter null /DecodeParms null` and float domain/range.
        let found = spot_findings("/A [/Separation /Red /DeviceRGB 9 0 R] /B [/Separation /Red /DeviceRGB 10 0 R]", &extra);
        assert_eq!(found, Findings::default());

        // Genuinely different numeric values still report differing.
        let found = spot_findings("/A [/Separation /Red /DeviceRGB 8 0 R] /B [/Separation /Red /DeviceRGB 11 0 R]", &extra);
        assert_eq!(found.differing, BTreeSet::from(["Red".to_string()]));

        // Precision-losing large integers do not falsely match rounded floats.
        let mut doc = build(&[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>",
            "<< /Type /Page /Parent 2 0 R >>",
        ]);
        let mut fn_int = Dict::new();
        fn_int.set(b"N".to_vec(), Object::Int(i64::MAX));
        let mut fn_real = Dict::new();
        fn_real.set(b"N".to_vec(), Object::Real(i64::MAX as f64));
        let r_int = doc.add(Object::Dict(fn_int));
        let r_real = doc.add(Object::Dict(fn_real));
        let sep_a = Object::Array(vec![Object::name("Separation"), Object::name("Big"), Object::name("DeviceGray"), Object::Ref(r_int)]);
        let sep_b = Object::Array(vec![Object::name("Separation"), Object::name("Big"), Object::name("DeviceGray"), Object::Ref(r_real)]);
        doc.add(sep_a);
        doc.add(sep_b);
        let found = check(&doc, &objects(&doc));
        assert_eq!(found.differing, BTreeSet::from(["Big".to_string()]));

        assert!(same_number(0, -0.0));
        assert!(same_number(i64::MIN, i64::MIN as f64));
        assert!(!same_number(i64::MIN + 1, (i64::MIN + 1) as f64));
        assert!(!same_number(0, f64::NAN));
        assert!(!same_number(0, f64::INFINITY));
        assert!(!same_number(0, f64::NEG_INFINITY));
    }
}
