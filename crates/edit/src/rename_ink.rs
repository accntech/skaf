//! Rename a spot ink. Every `Separation` and `DeviceN` colour space that names it (ISO 32000-1
//! 8.6.6.4, 8.6.6.5) names the new ink instead, with the `DeviceN` attributes keyed by it
//! (`/Colorants`, and `/MixingHints` `/Solidities`, `/DotGain` and `/PrintingOrder`) and a page's
//! `/SeparationInfo /DeviceColorant` (14.11.4). Renaming to an ink the file already names makes
//! the two print on that one plate.
//!
//! Each space keeps its own alternate space and tint transform, so the page looks the same on
//! screen; [`InkRenamed::alternates_differ`] says when the two inks were defined with different
//! alternates. A `DeviceN` space naming both inks is left as it is and counted in
//! [`InkRenamed::refused`]: renaming would give it two components of one ink.
//!
//! Ink names are given as text: UTF-8, with `#` followed by two hex digits for any other byte
//! and for `#` itself, as in a PDF name (ISO 32000-1 7.3.5), so a name listed that way can be
//! renamed.
//!
//! Content streams aren't read or rewritten: they name colour spaces by resource name, not by
//! ink. An inline image's own colour space keeps the old name.
//!
//! Adapted from pdfcer's `crates/pdfcer-core/src/prepress/ink_alias.rs` and
//! `crates/pdfcer-core/src/edit/ink_manager.rs` at b76734ff (same author, MIT).

use std::collections::{BTreeMap, BTreeSet};

use craft_pdf::cos::{Dict, Document, ObjRef, Object};

use crate::EditError;

/// Nesting followed inside one object. Past it, [`InkRenamed::complete`] is false.
const MAX_DEPTH: u8 = 64;
/// Values, direct or indirect, one rename looks at in all. Past it, [`InkRenamed::complete`] is
/// false.
const MAX_VISITS: usize = 1 << 22;
/// The longest name a PDF reader has to accept (ISO 32000-1 Annex C).
pub const MAX_INK_NAME: usize = 127;
/// The process colorants, which name the device's own plates.
const PROCESS: [&[u8]; 4] = [b"Cyan", b"Magenta", b"Yellow", b"Black"];

/// What [`rename_ink`] changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InkRenamed {
    /// Colour spaces, and pages' `/SeparationInfo` colorants, that named the ink and now name
    /// the new one.
    pub spaces: usize,
    /// Objects rewritten.
    pub objects: usize,
    /// `DeviceN` spaces naming both inks, left as they were.
    pub refused: usize,
    /// The new name was already an ink in the file, so two inks now print as one.
    pub merged: bool,
    /// The two inks were defined with different alternate space families.
    pub alternates_differ: bool,
    /// False when the walk stopped at a limit or an object couldn't be read, so a space may
    /// still name the old ink.
    pub complete: bool,
}

/// The bytes of ink name `name`, given as text with `#XX` for a byte (see the module doc), or
/// `None` when a `#` isn't followed by two hex digits.
#[must_use]
pub fn ink_name_bytes(name: &str) -> Option<Vec<u8>> {
    fn digit(c: u8) -> Option<u8> {
        match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + 10),
            b'A'..=b'F' => Some(c - b'A' + 10),
            _ => None,
        }
    }
    let mut source = name.bytes();
    let mut decoded = Vec::with_capacity(name.len());
    while let Some(byte) = source.next() {
        let value = if byte == b'#' { digit(source.next()?)? * 16 + digit(source.next()?)? } else { byte };
        decoded.push(value);
    }
    Some(decoded)
}

/// Why `from` can't be renamed to `to`, or `None` when it can.
#[must_use]
pub fn ink_rename_refusal(from: &str, to: &str) -> Option<String> {
    rename_names(from, to).err()
}

fn rename_names(from: &str, to: &str) -> Result<(Vec<u8>, Vec<u8>), String> {
    let decode = |text| ink_name_bytes(text).ok_or("a # in an ink name must be followed by two hex digits");
    let (source, target) = (decode(from)?, decode(to)?);
    if let Some(reason) = byte_refusal(&source, &target) { Err(reason) } else { Ok((source, target)) }
}
fn byte_refusal(from: &[u8], to: &[u8]) -> Option<String> {
    let names = [from, to];
    match () {
        () if names.iter().any(|n| n.is_empty()) => Some("an ink name can't be empty".into()),
        () if names.iter().any(|n| n.len() > MAX_INK_NAME) => Some(format!("an ink name can be at most {MAX_INK_NAME} bytes")),
        () if names.iter().any(|n| matches!(*n, b"All" | b"None")) => Some("All and None aren't inks".into()),
        () if PROCESS.contains(&from) => Some(format!("{} is a process ink and can't be renamed", String::from_utf8_lossy(from))),
        () if from == to => Some("the ink already has that name".into()),
        _ => None,
    }
}

/// Rename spot ink `from` to `to` in every colour space that names it; see the module doc.
/// `to` may be a process ink (`Black`) or another spot. Nothing changes when no space names
/// `from`: the counts are zero.
///
/// # Errors
///
/// [`EditError::Invalid`] when [`ink_rename_refusal`] refuses the names.
pub fn rename_ink(doc: &mut Document, from: &str, to: &str) -> Result<InkRenamed, EditError> {
    let (source, target) = rename_names(from, to).map_err(EditError::Invalid)?;
    let mut edit = Renamer::new(doc, &source, &target);
    for (id, read) in doc.scan_objects_checked() {
        let Ok(original) = read else {
            edit.complete = false;
            continue;
        };
        let slot = edit.slot(id);
        let mut current = edit.work.get(&slot).unwrap_or(&original).clone();
        if edit.rename(&mut current, 0) {
            edit.work.insert(slot, current);
        }
    }
    if edit.protected.iter().any(|at| edit.work.contains_key(at)) {
        return Err(EditError::Invalid(
            "a DeviceN space naming both inks shares objects with a space being renamed, so renaming would change it; nothing was changed".into(),
        ));
    }
    edit.report.alternates_differ = !(edit.from_alternates.is_empty() || edit.to_alternates.is_empty() || edit.to_alternates == edit.from_alternates);
    edit.report.objects = edit.work.len();
    edit.report.complete = edit.complete;
    let report = edit.report;
    for (id, obj) in edit.work {
        doc.set_existing(id, obj)?;
    }
    Ok(report)
}

struct Renamer<'d> {
    doc: &'d Document,
    from: &'d [u8],
    to: &'d [u8],
    /// Objects rewritten so far, by reference.
    work: BTreeMap<ObjRef, Object>,
    report: InkRenamed,
    from_alternates: BTreeSet<Vec<u8>>,
    to_alternates: BTreeSet<Vec<u8>>,
    /// Objects a refused `DeviceN` reaches through its names or attributes: none may change.
    protected: BTreeSet<ObjRef>,
    visits: usize,
    complete: bool,
}

type ChildEdit<'d> = fn(&mut Renamer<'d>, &mut Object) -> bool;

impl<'d> Renamer<'d> {
    fn new(doc: &'d Document, from: &'d [u8], to: &'d [u8]) -> Self {
        Self {
            doc,
            from,
            to,
            work: BTreeMap::new(),
            report: InkRenamed::default(),
            from_alternates: BTreeSet::new(),
            to_alternates: BTreeSet::new(),
            protected: BTreeSet::new(),
            visits: MAX_VISITS,
            complete: true,
        }
    }

    /// The one key for a live slot: a reference with any generation the slot accepts names the
    /// same object, so its rewrites accumulate in one entry instead of two snapshots.
    fn slot(&self, at: ObjRef) -> ObjRef {
        let generations = self.doc.accepted_generations(at.num);
        if generations.first() == Some(&at.generation) {
            return at;
        }
        generations.first().filter(|_| generations.contains(&at.generation)).map_or(at, |first| ObjRef::new(at.num, *first))
    }

    /// An object with this rename's earlier rewrites applied.
    fn current(&self, at: ObjRef) -> Object {
        self.work.get(&at).cloned().unwrap_or_else(|| (*self.doc.get(at)).clone())
    }

    /// Run `f` on a value as the file has it, through one reference, without copying it.
    fn resolved<R>(&self, o: &Object, f: impl FnOnce(&Object) -> R) -> R {
        match o {
            Object::Ref(r) => f(&self.doc.get(*r)),
            other => f(other),
        }
    }

    /// The name `o` is, directly or through a reference.
    fn name_bytes(&self, o: &Object) -> Option<Vec<u8>> {
        self.resolved(o, |x| x.as_name().map(<[u8]>::to_vec))
    }

    /// Apply `f` to `obj`, or, when it is a reference, to the object it names (recorded as a
    /// rewrite). True when `obj` itself changed.
    fn through(&mut self, obj: &mut Object, f: fn(&mut Self, &mut Object) -> bool) -> bool {
        match obj.as_ref().map(|id| self.slot(id)) {
            None => f(self, obj),
            Some(id) => {
                let mut target = self.current(id);
                if f(self, &mut target) {
                    self.work.insert(id, target);
                }
                false
            }
        }
    }

    /// Spend one visit; false once the allowance is gone.
    fn spend(&mut self) -> bool {
        if self.visits == 0 {
            self.complete = false;
            return false;
        }
        self.visits -= 1;
        true
    }

    /// Rename inside `obj`; true when it changed. References aren't followed: every indirect
    /// object is visited on its own.
    fn rename(&mut self, obj: &mut Object, depth: u8) -> bool {
        if depth > MAX_DEPTH {
            self.complete = false;
            return false;
        }
        if !self.spend() {
            return false;
        }
        if let Object::Array(values) = obj {
            return self.array(values, depth + 1);
        }
        obj.as_dict_mut().is_some_and(|d| self.dict(d, depth + 1))
    }

    fn dict(&mut self, d: &mut Dict, depth: u8) -> bool {
        let keys = d.iter().map(|(k, _)| k.clone()).collect::<Vec<_>>();
        keys.into_iter().fold(false, |changed, key| {
            let Some(value) = d.get_mut(&key) else {
                return changed;
            };
            if key == b"DeviceColorant" {
                if self.is_from(value) {
                    *value = Object::Name(self.to.to_vec());
                    self.report.spaces = self.report.spaces.saturating_add(1);
                    return true;
                }
                self.report.merged |= self.resolved(value, |v| v.as_name() == Some(self.to));
            }
            self.rename(value, depth) | changed
        })
    }

    /// The name or string `from`, directly or through a reference.
    fn is_from(&self, o: &Object) -> bool {
        self.resolved(o, |x| match x {
            Object::Name(n) => n == self.from,
            Object::String(s) => s.bytes == self.from,
            _ => false,
        })
    }

    /// The family name of an alternate space: its name, or its array's first entry.
    fn family(&self, o: Option<&Object>) -> Option<Vec<u8>> {
        self.resolved(o?, |x| match x {
            Object::Name(n) => Some(n.clone()),
            Object::Array(a) => a.first().and_then(|f| self.name_bytes(f)),
            _ => None,
        })
    }

    /// The inks a `Separation` or `DeviceN` array names, and whether it is a `Separation`;
    /// `None` for any other array.
    fn ink_space(&self, items: &[Object]) -> Option<(bool, Vec<Vec<u8>>)> {
        let [family, list, ..] = items else {
            return None;
        };
        let separation = self.resolved(family, |v| match v.as_name()? {
            b"Separation" => Some(true),
            b"DeviceN" => Some(false),
            _ => None,
        })?;
        let names = self.resolved(list, |v| {
            if let Some(name) = v.as_name() {
                return vec![name.to_vec()];
            }
            v.as_array().into_iter().flatten().filter_map(|child| self.name_bytes(child)).collect()
        });
        Some((separation, names))
    }

    fn array(&mut self, items: &mut [Object], depth: u8) -> bool {
        let Some((separation, names)) = self.ink_space(items) else {
            return items.iter_mut().fold(false, |prior, v| self.rename(v, depth) | prior);
        };
        let source = names.iter().any(|n| n == self.from);
        let target = names.iter().any(|n| n == self.to);
        if target && (!source || !separation) {
            self.report.merged = true;
            self.to_alternates.extend(self.family(items.get(2)));
        }
        if source && target && !separation {
            self.report.refused = self.report.refused.saturating_add(1);
            for slot in [1, 4] {
                if let Some(o) = items.get(slot) {
                    self.protect(o, depth);
                }
            }
            return false;
        }
        let mut changed = false;
        if source {
            self.report.spaces = self.report.spaces.saturating_add(1);
            self.from_alternates.extend(self.family(items.get(2)));
            if let Some(value) = items.get_mut(1) {
                changed = if self.resolved(value, |v| v.as_name().is_some()) { self.entry(value) } else { self.through(value, Self::entries) };
            }
        }
        if let Some(attrs) = items.get_mut(4) {
            if !source {
                changed |= self.rename(attrs, depth);
            }
            changed |= self.through(attrs, Self::attributes);
            if source {
                changed |= self.rename(attrs, depth);
            }
        }
        changed
    }

    /// Each entry of a names array.
    fn entries(&mut self, obj: &mut Object) -> bool {
        let Object::Array(list) = obj else {
            return self.entry(obj);
        };
        let mut edits = 0;
        for entry in list {
            edits += usize::from(self.entry(entry));
        }
        edits != 0
    }

    /// One ink name, given directly or through a reference. A reference is replaced by the new
    /// name itself, so an indirect name object that other spaces may share is never rewritten.
    fn entry(&self, e: &mut Object) -> bool {
        let change = self.resolved(e, |v| v.as_name() == Some(self.from));
        if change {
            *e = Object::Name(self.to.to_vec());
        }
        change
    }

    /// Record every object `o` reaches, through references, as [`Renamer::protected`].
    fn protect(&mut self, o: &Object, depth: u8) {
        if depth > MAX_DEPTH {
            self.complete = false;
            return;
        }
        if !self.spend() {
            return;
        }
        if let Some(refid) = o.as_ref() {
            if self.protected.insert(self.slot(refid)) {
                self.protect(&self.doc.get(refid), depth + 1);
            }
            return;
        }
        let values = o.as_array().into_iter().flatten().chain(o.as_dict().into_iter().flat_map(Dict::iter).map(|(_, v)| v));
        for child in values {
            if self.visits == 0 {
                self.complete = false;
                break;
            }
            self.protect(child, depth + 1);
        }
    }

    /// A `DeviceN` attributes dictionary: its `/Colorants` and `/MixingHints`.
    fn attributes(&mut self, obj: &mut Object) -> bool {
        self.named_children(obj, &[(b"Colorants", Self::rekey), (b"MixingHints", Self::mixing_hints)])
    }

    fn mixing_hints(&mut self, obj: &mut Object) -> bool {
        self.named_children(obj, &[(b"Solidities", Self::rekey), (b"DotGain", Self::rekey), (b"PrintingOrder", Self::reorder)])
    }

    fn named_children(&mut self, obj: &mut Object, fields: &[(&[u8], ChildEdit<'d>)]) -> bool {
        let Some(d) = obj.as_dict_mut() else { return false };
        fields.iter().fold(false, |changed, (key, edit)| d.get_mut(key).is_some_and(|v| self.through(v, *edit)) | changed)
    }

    /// Rename the key `from`, or drop it when `to` is already a key, keeping `to`'s value.
    fn rekey(&mut self, obj: &mut Object) -> bool {
        let Some(d) = obj.as_dict_mut() else { return false };
        let Some(value) = d.remove(self.from) else { return false };
        if !d.contains(self.to) {
            d.set(self.to.to_vec(), value);
        }
        true
    }

    /// Rename `from` in a `/PrintingOrder` array, or drop it when `to` is already listed.
    fn reorder(&mut self, obj: &mut Object) -> bool {
        let Object::Array(order) = obj else {
            return false;
        };
        let matches = |v: &Object, want: &[u8]| self.resolved(v, |x| x.as_name() == Some(want));
        let collision = order.iter().any(|v| matches(v, self.to));
        let mut changed = false;
        order.retain_mut(|v| {
            if !matches(v, self.from) {
                return true;
            }
            changed = true;
            if !collision {
                *v = Object::Name(self.to.to_vec());
            }
            !collision
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use craft_pdf::cos::{Document, ObjRef, Object};

    use super::{MAX_DEPTH, MAX_INK_NAME, rename_ink};

    /// A document of the objects `objs`, numbered from 1, with object 1 its catalog.
    fn build(objs: &[String]) -> Document {
        let mut out = b"%PDF-1.7\n".to_vec();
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
        out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).as_bytes());
        Document::open(Arc::new(out)).unwrap()
    }

    fn doc(objs: &[&str]) -> Document {
        build(&objs.iter().map(|o| (*o).to_owned()).collect::<Vec<_>>())
    }

    /// How often `name` appears, as a name or a dictionary key, anywhere in the document.
    fn mentions(doc: &Document, name: &[u8]) -> usize {
        fn count(o: &Object, name: &[u8]) -> usize {
            match o {
                Object::Name(n) => usize::from(n == name),
                Object::Array(a) => a.iter().map(|v| count(v, name)).sum(),
                Object::Dict(d) => d.iter().map(|(k, v)| usize::from(k == name) + count(v, name)).sum(),
                Object::Stream(s) => s.dict.iter().map(|(k, v)| usize::from(k == name) + count(v, name)).sum(),
                _ => 0,
            }
        }
        doc.scan_objects().map(|(_, o)| count(&o, name)).sum()
    }

    fn get(doc: &Document, num: u32) -> Object {
        (*doc.get(ObjRef::new(num, 0))).clone()
    }

    const TINT: &str = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 1 0] /N 1 >>";

    /// A document of `objs`, numbered from 1, whose object number `aliased` is headed generation 1
    /// while its xref row says 0: a slot accepting both, as a damaged file's can.
    fn aliased(objs: &[&str], aliased: usize) -> Document {
        let mut out = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for (i, o) in objs.iter().enumerate() {
            offsets.push(out.len());
            let generation = u8::from(i + 1 == aliased);
            out.extend_from_slice(format!("{} {generation} obj\n{o}\nendobj\n", i + 1).as_bytes());
        }
        let xref = out.len();
        out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
        for o in offsets {
            out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).as_bytes());
        Document::open(Arc::new(out)).unwrap()
    }

    const PAGE: &str = "<< /Type /Page /Parent 2 0 R /Resources << /ColorSpace << /A 4 0 R /B 5 0 R >> >> >>";

    fn with_page(spaces: &[&str]) -> Document {
        let mut objs = vec!["<< /Type /Catalog /Pages 2 0 R >>", "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>", PAGE];
        objs.extend_from_slice(spaces);
        doc(&objs)
    }

    #[test]
    fn a_slot_reached_by_two_generations_accumulates_one_rewrite() {
        let mut d = aliased(
            &[
                "<< /Type /Catalog /Pages 2 0 R >>",
                "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>",
                "<< /Type /Page /Parent 2 0 R /Resources << /ColorSpace << /A 4 0 R >> >> >>",
                "[/DeviceN [/Gold /Cyan] /DeviceCMYK 6 0 R 5 1 R]",
                "<< /Colorants << /Gold [/Separation /Gold /DeviceCMYK 6 0 R] >> >>",
                TINT,
            ],
            5,
        );
        assert_eq!(d.accepted_generations(5), [0, 1]);
        let done = rename_ink(&mut d, "Gold", "Silver").unwrap();
        assert!(done.complete && done.spaces >= 2, "{done:?}");
        assert_eq!(mentions(&d, b"Gold"), 0, "the key and the nested space both follow");
        assert_eq!(mentions(&d, b"Silver"), 3);
    }

    #[test]
    fn a_destination_ink_is_found_wherever_it_is_carried() {
        // Only a DeviceN that also names the source carries it: that space is refused, but the
        // destination is in the file.
        let mut d = with_page(&["[/Separation /Gold /DeviceCMYK 6 0 R]", "[/DeviceN [/Gold /Silver] /DeviceCMYK 6 0 R]", TINT]);
        let done = rename_ink(&mut d, "Gold", "Silver").unwrap();
        assert!(done.merged && done.refused == 1 && done.spaces == 1, "{done:?}");
        // A DeviceColorant entry carries it too.
        let mut d = with_page(&["[/Separation /Gold /DeviceCMYK 6 0 R]", "<< /DeviceColorant /Silver >>", TINT]);
        let done = rename_ink(&mut d, "Gold", "Silver").unwrap();
        assert!(done.merged && done.spaces == 1, "{done:?}");
        // No destination anywhere: not a merge.
        let mut d = with_page(&["[/Separation /Gold /DeviceCMYK 6 0 R]", "[/DeviceN [/Cyan] /DeviceCMYK 6 0 R]", TINT]);
        assert!(!rename_ink(&mut d, "Gold", "Silver").unwrap().merged);
    }

    #[test]
    fn colorants_defined_only_in_the_attributes_are_rekeyed_with_their_names() {
        let mut d = with_page(&[
            concat!(
                "[/DeviceN [/Cyan] /DeviceCMYK 6 0 R << /Colorants << /Gold [/Separation /Gold /DeviceCMYK 6 0 R] >> ",
                "/MixingHints << /PrintingOrder [/Gold] >> >>]"
            ),
            "[/DeviceN [/Cyan] /DeviceCMYK 6 0 R]",
            TINT,
        ]);
        let done = rename_ink(&mut d, "Gold", "Silver").unwrap();
        assert!(done.complete && done.spaces == 1 && !done.merged, "{done:?}");
        assert_eq!(mentions(&d, b"Gold"), 0);
        assert_eq!(mentions(&d, b"Silver"), 3, "the colorants key, the space and the printing order");
    }

    #[test]
    fn a_colorant_defined_only_in_the_attributes_is_counted_when_its_target_is_also_defined() {
        let mut d = with_page(&[
            concat!(
                "[/DeviceN [/Cyan] /DeviceCMYK 6 0 R << /Colorants << /Gold [/Separation /Gold /DeviceCMYK 6 0 R] ",
                "/Silver [/Separation /Silver /DeviceCMYK 6 0 R] >> >>]"
            ),
            "[/DeviceN [/Cyan] /DeviceCMYK 6 0 R]",
            TINT,
        ]);
        let done = rename_ink(&mut d, "Gold", "Silver").unwrap();
        assert!(done.spaces == 1, "{done:?}");
        assert_eq!(mentions(&d, b"Gold"), 0);
        assert_eq!(mentions(&d, b"Silver"), 2, "the destination's own definition stays, and nothing else");
    }

    #[test]
    fn renaming_an_ink_renames_every_space_and_attribute_that_names_it() {
        let mut d = doc(&[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>",
            concat!(
                "<< /Type /Page /Parent 2 0 R /Resources << /ColorSpace << /G 4 0 R ",
                "/N [/DeviceN 5 0 R /DeviceCMYK 6 0 R << /Colorants << /Gold [/Separation /Gold /DeviceCMYK 6 0 R] >> ",
                "/MixingHints << /Solidities << /Gold 0.5 >> /DotGain << /Gold 6 0 R >> /PrintingOrder [/Gold /Cyan] >> >>] >> >> ",
                "/SeparationInfo << /Pages [3 0 R] /DeviceColorant /Gold >> >>"
            ),
            "[/Separation /Gold /DeviceCMYK 6 0 R]",
            // The DeviceN names array, given by reference.
            "[/Gold /Cyan]",
            TINT,
        ]);
        let done = rename_ink(&mut d, "Gold", "Silver").unwrap();
        assert_eq!(mentions(&d, b"Gold"), 0, "every mention of the ink is renamed: {done:?}");
        assert!(mentions(&d, b"Silver") >= 6, "{done:?}");
        assert!(done.spaces >= 3 && done.objects >= 2 && done.complete && !done.merged && done.refused == 0, "{done:?}");
        assert_eq!(get(&d, 6), get(&doc(&[TINT]), 1), "tint transforms are kept");
    }

    #[test]
    fn an_object_whose_header_has_another_generation_than_the_xref_is_still_renamed() {
        // Object 3's header and the page's reference say generation 1; the xref row says 0.
        let objs = [
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [4 0 R] /Count 1 >>",
            "[/Separation /Gold /DeviceCMYK << /FunctionType 2 /Domain [0 1] /N 1 >>]",
            "<< /Type /Page /Parent 2 0 R /Resources << /ColorSpace << /CS0 3 1 R >> >> >>",
        ];
        let mut out = b"%PDF-1.7
"
        .to_vec();
        let mut offsets = Vec::new();
        for (i, o) in objs.iter().enumerate() {
            offsets.push(out.len());
            let generation = u32::from(i == 2);
            out.extend_from_slice(
                format!(
                    "{} {generation} obj
{o}
endobj
",
                    i + 1
                )
                .as_bytes(),
            );
        }
        let xref = out.len();
        out.extend_from_slice(
            format!(
                "xref
0 {}
0000000000 65535 f 
",
                objs.len() + 1
            )
            .as_bytes(),
        );
        for o in offsets {
            out.extend_from_slice(
                format!(
                    "{o:010} 00000 n 
"
                )
                .as_bytes(),
            );
        }
        out.extend_from_slice(
            format!(
                "trailer
<< /Size {} /Root 1 0 R >>
startxref
{xref}
%%EOF
",
                objs.len() + 1
            )
            .as_bytes(),
        );
        let mut d = Document::open(Arc::new(out)).unwrap();
        let before = mentions(&d, b"Gold");
        let done = rename_ink(&mut d, "Gold", "Silver").unwrap();
        assert_eq!(before, 1, "the space is reachable before the rename");
        assert_eq!((mentions(&d, b"Gold"), mentions(&d, b"Silver")), (0, 1), "{done:?}");
        let page = get(&d, 4);
        let space = page
            .as_dict()
            .and_then(|p| p.get(b"Resources"))
            .and_then(Object::as_dict)
            .and_then(|r| r.get(b"ColorSpace"))
            .and_then(Object::as_dict)
            .and_then(|c| c.get(b"CS0"))
            .cloned();
        let named = space
            .and_then(|r| r.as_ref())
            .map(|r| d.get(r))
            .is_some_and(|o| o.as_array().is_some_and(|a| a.get(1).and_then(Object::as_name) == Some(b"Silver".as_slice())));
        assert!(named, "the page's reference still reaches the renamed space");
    }

    #[test]
    fn renaming_onto_a_named_ink_merges_them_and_leaves_a_devicen_naming_both() {
        let mut d = doc(&[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>",
            "<< /Type /Page /Parent 2 0 R /Resources << /ColorSpace << /A 4 0 R /B 5 0 R /C 6 0 R /D 7 0 R >> >> >>",
            "[/Separation /Gold /DeviceCMYK 8 0 R]",
            "[/Separation /Silver /DeviceRGB 8 0 R]",
            "[/DeviceN [/Gold /Silver] /DeviceCMYK 8 0 R]",
            concat!(
                "[/DeviceN [/Gold /Cyan] /DeviceCMYK 8 0 R << /Colorants << /Gold [/Separation /Gold /DeviceCMYK 8 0 R] ",
                "/Silver [/Separation /Silver /DeviceRGB 8 0 R] >> /MixingHints << /PrintingOrder [/Gold /Silver /Cyan] >> >>]"
            ),
            TINT,
        ]);
        let before = get(&d, 6);
        let done = rename_ink(&mut d, "Gold", "Silver").unwrap();
        assert!(done.merged && done.alternates_differ, "{done:?}");
        assert_eq!(done.refused, 1, "{done:?}");
        assert_eq!(get(&d, 6), before, "a DeviceN naming both inks is left as it was");
        let space = get(&d, 7);
        let attrs = space.as_array().and_then(|a| a.get(4)).and_then(Object::as_dict).cloned().unwrap_or_default();
        let colorants = attrs.get(b"Colorants").and_then(Object::as_dict).cloned().unwrap_or_default();
        assert!(colorants.get(b"Gold").is_none(), "{colorants:?}");
        let kept = colorants.get(b"Silver").and_then(Object::as_array).and_then(|a| a.get(2)).and_then(Object::as_name);
        assert_eq!(kept, Some(&b"DeviceRGB"[..]), "the ink already there keeps its own definition");
        let hints = attrs.get(b"MixingHints").and_then(Object::as_dict).cloned().unwrap_or_default();
        let order = hints.get(b"PrintingOrder").and_then(Object::as_array).cloned().unwrap_or_default();
        assert_eq!(order.iter().filter(|o| o.as_name() == Some(b"Silver")).count(), 1, "{order:?}");
    }

    #[test]
    fn an_indirect_name_in_a_printing_order_is_renamed_or_dropped_like_a_direct_one() {
        let mut d = doc(&[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>",
            concat!(
                "<< /Type /Page /Parent 2 0 R /Resources << /ColorSpace << ",
                "/A [/DeviceN [/Gold /Cyan] /DeviceCMYK 4 0 R << /MixingHints << /PrintingOrder [5 0 R /Cyan] >> >>] ",
                "/B [/DeviceN [/Gold /Magenta] /DeviceCMYK 4 0 R << /MixingHints << /PrintingOrder [5 0 R /Silver /Magenta] >> >>] >> >> >>"
            ),
            TINT,
            "/Gold",
        ]);
        rename_ink(&mut d, "Gold", "Silver").unwrap();
        let page = get(&d, 3);
        let spaces = page
            .as_dict()
            .and_then(|p| p.get(b"Resources"))
            .and_then(Object::as_dict)
            .and_then(|r| r.get(b"ColorSpace"))
            .and_then(Object::as_dict)
            .cloned()
            .unwrap_or_default();
        let order = |key: &[u8]| -> Vec<Object> {
            let attrs = spaces.get(key).and_then(Object::as_array).and_then(|a| a.get(4)).and_then(Object::as_dict).cloned().unwrap_or_default();
            let hints = attrs.get(b"MixingHints").and_then(Object::as_dict).cloned().unwrap_or_default();
            hints.get(b"PrintingOrder").and_then(Object::as_array).cloned().unwrap_or_default()
        };
        let silver = Object::Name(b"Silver".to_vec());
        assert_eq!(order(b"A"), vec![silver.clone(), Object::Name(b"Cyan".to_vec())], "the reference is replaced by the new name");
        assert_eq!(order(b"B"), vec![silver, Object::Name(b"Magenta".to_vec())], "and dropped when the new name is listed");
        assert_eq!(get(&d, 5), Object::Name(b"Gold".to_vec()), "the shared name object is untouched");
    }

    #[test]
    fn an_indirect_name_is_renamed_where_it_is_used_and_never_in_the_object_shared() {
        let mut d = doc(&[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>",
            "<< /Type /Page /Parent 2 0 R /Resources << /ColorSpace << /A [/DeviceN [5 0 R /Cyan] /DeviceCMYK 4 0 R] /B [/Separation 5 0 R /DeviceCMYK 4 0 R] /C [/DeviceN [5 0 R /Silver] /DeviceCMYK 4 0 R] >> >> >>",
            TINT,
            "/Gold",
        ]);
        let done = rename_ink(&mut d, "Gold", "Silver").unwrap();
        assert_eq!((done.spaces, done.refused), (2, 1), "{done:?}");
        assert_eq!(get(&d, 5), Object::Name(b"Gold".to_vec()), "the shared name object is left alone");
        let spaces = get(&d, 3);
        let cs = |key: &[u8]| {
            let d = spaces
                .as_dict()
                .and_then(|p| p.get(b"Resources"))
                .and_then(Object::as_dict)
                .and_then(|r| r.get(b"ColorSpace"))
                .and_then(Object::as_dict);
            d.and_then(|d| d.get(key)).and_then(Object::as_array).cloned().unwrap_or_default()
        };
        assert_eq!(cs(b"A").get(1).and_then(Object::as_array).and_then(|n| n.first()), Some(&Object::Name(b"Silver".to_vec())));
        assert_eq!(cs(b"B").get(1), Some(&Object::Name(b"Silver".to_vec())));
        assert_eq!(
            cs(b"C").get(1).and_then(Object::as_array).and_then(|n| n.first()),
            Some(&Object::Ref(ObjRef::new(5, 0))),
            "the refused space still names Gold"
        );
    }

    #[test]
    fn a_refused_devicen_sharing_objects_with_a_renamed_space_refuses_the_rename() {
        let mut d = doc(&[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>",
            "<< /Type /Page /Parent 2 0 R /Resources << /ColorSpace << /A 5 0 R /B [/DeviceN [/Gold /Silver] /DeviceCMYK 4 0 R << /Colorants << /Gold 5 0 R >> >>] >> >> >>",
            TINT,
            "[/Separation /Gold /DeviceCMYK 4 0 R]",
        ]);
        assert!(rename_ink(&mut d, "Gold", "Silver").is_err());
        assert!(!d.is_modified(), "nothing was changed");
    }

    #[test]
    fn names_that_cant_be_renamed_are_refused_and_an_unnamed_ink_changes_nothing() {
        let mut d = doc(&[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>",
            "<< /Type /Page /Parent 2 0 R /Resources << /ColorSpace << /G [/Separation /Gold /DeviceCMYK 4 0 R] >> >> >>",
            TINT,
        ]);
        let long = "x".repeat(MAX_INK_NAME + 1);
        for (from, to) in [("Black", "Gold"), ("All", "Gold"), ("Gold", "None"), ("Gold", "Gold"), ("", "X"), ("Gold", long.as_str())] {
            assert!(rename_ink(&mut d, from, to).is_err(), "{from} -> {to}");
        }
        let done = rename_ink(&mut d, "Rust", "Silver").unwrap();
        assert_eq!((done.spaces, done.objects), (0, 0), "{done:?}");
        assert!(!d.is_modified());
    }

    #[test]
    fn a_name_given_with_hex_escapes_is_the_ink_with_those_bytes() {
        let mut d = doc(&[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>",
            "<< /Type /Page /Parent 2 0 R /Resources << /ColorSpace << /A [/Separation /Spot#80 /DeviceCMYK 4 0 R] /B [/Separation /No#232 /DeviceCMYK 4 0 R] >> >> /SeparationInfo << /Pages [3 0 R] /DeviceColorant /Plate#80 >> >>",
            TINT,
        ]);
        assert_eq!(rename_ink(&mut d, "Spot#80", "Gold#20Leaf").unwrap().spaces, 1);
        assert_eq!(rename_ink(&mut d, "No#232", "Silver").unwrap().spaces, 1, "#23 is a literal #");
        assert_eq!(rename_ink(&mut d, "Plate#80", "Copper").unwrap().spaces, 1, "a page's separation colorant alone counts");
        assert_eq!(mentions(&d, b"Gold Leaf"), 1);
        assert_eq!(mentions(&d, b"Silver") + mentions(&d, b"Copper"), 2);
        assert_eq!(mentions(&d, b"Spot\x80") + mentions(&d, b"No#2") + mentions(&d, b"Plate\x80"), 0);
        for bad in ["Gold#2", "Gold#+1", "Gold#zz"] {
            assert!(rename_ink(&mut d, bad, "X").is_err(), "{bad}: a # needs two hex digits");
        }
        let at_limit = "#41".repeat(MAX_INK_NAME);
        assert!(rename_ink(&mut d, "Silver", &at_limit).is_ok(), "the limit is on the decoded bytes");
        let past = "#41".repeat(MAX_INK_NAME + 1);
        assert!(rename_ink(&mut d, &at_limit, &past).is_err(), "one byte past the limit");
    }

    #[test]
    fn nesting_past_the_limit_leaves_the_rename_incomplete() {
        let depth = usize::from(MAX_DEPTH) + 4;
        let nested = format!("{}[/Separation /Gold /DeviceCMYK 4 0 R]{}", "[".repeat(depth), "]".repeat(depth));
        let page = format!(
            "<< /Type /Page /Parent 2 0 R /Resources << /ColorSpace << /G 5 0 R /H [/Separation /Gold /DeviceCMYK 4 0 R] >> >> /Junk {nested} >>"
        );
        let mut d = build(&[
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>".to_owned(),
            page,
            TINT.to_owned(),
            "[/Separation /Gold /DeviceCMYK 4 0 R]".to_owned(),
        ]);
        let done = rename_ink(&mut d, "Gold", "Silver").unwrap();
        assert!(!done.complete, "{done:?}");
        assert!(done.spaces >= 2, "what is in reach is still renamed: {done:?}");
    }
}
