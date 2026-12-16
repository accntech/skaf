//! The inks a document names: every colorant of a `Separation` or `DeviceN` colour space
//! (ISO 32000-1 8.6.6.4 and 8.6.6.5), the alternate spaces it is defined with, and the pages
//! whose resources can draw with it.
//!
//! Read only. A page counts when its resources, the forms, patterns, shadings, images and Type 3
//! fonts they hold, or its annotations' appearances name the ink, whether or not its content
//! paints with it.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use craft_pdf::cos::{Document, ObjRef, Object};

/// How deep a direct object is followed: as deep as the parser nests them.
const MAX_DEPTH: u8 = 128;
/// Objects, direct or indirect, one document's page walks look at in all. Past it, pages are not
/// followed further and [`InkList::complete`] is false.
const MAX_VISITS: usize = 1 << 22;
/// Distinct spot inks listed; a named process ink is always kept. Further names are counted in
/// [`InkList::dropped`].
pub const MAX_INKS: usize = 1024;
/// Distinct alternate spaces kept for one ink. Past it, [`InkList::complete`] is false.
pub const MAX_ALTERNATES: usize = 16;
/// Colorants read from one `DeviceN` space: the most a reader has to accept (ISO 32000-1
/// Annex C). Past it the rest aren't read and [`InkList::complete`] is false, so a names array
/// shared by many spaces costs each of them at most this much.
pub const MAX_COLORANTS: usize = 32;
/// Longest colorant or alternate-space name read, in bytes: the most a reader has to accept (ISO
/// 32000-1 Annex C). A longer one is not read and [`InkList::complete`] is false, so one name
/// shared by many spaces costs each of them nothing.
pub const MAX_NAME_LEN: usize = 127;
/// Distinct dropped names remembered, to count them; past it each further sighting counts.
const MAX_DROPPED_NAMES: usize = 1 << 16;
/// The process colorants, in plate order.
const PROCESS: [&str; 4] = ["Cyan", "Magenta", "Yellow", "Black"];

/// One ink a document names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ink {
    /// The colorant name: its bytes as UTF-8, with `#` and any bytes that aren't UTF-8 written
    /// `#XX` as in a PDF name, so two different names never read the same.
    pub name: String,
    /// `Cyan`, `Magenta`, `Yellow` or `Black`, which print on the process plates.
    pub process: bool,
    /// The family of each alternate space it is defined with (`DeviceCMYK`, `ICCBased`, `Lab`,
    /// ...), sorted. More than one means the definitions disagree on how the ink looks without
    /// its own plate. An alternate whose family can't be read is left out.
    pub alternates: Vec<String>,
    /// 0-based pages whose resources name it, ascending. Empty when only objects no page draws
    /// from name it.
    pub pages: Vec<usize>,
}

/// Every ink a document names, from [`inks`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InkList {
    /// Process inks first, in plate order, then spot inks by name.
    pub inks: Vec<Ink>,
    /// Names past [`MAX_INKS`], not listed: distinct up to 65 536 of them, and past that each
    /// further sighting counts, so the count is approximate.
    pub dropped: usize,
    /// False when a walk stopped at a limit (its allowance, its depth, [`MAX_ALTERNATES`] for one
    /// ink, [`MAX_COLORANTS`] for one space, or [`MAX_NAME_LEN`] for a name), so an ink, a page or an alternate may be missing. It covers the pages
    /// [`baya_pdf_model::pages`] yields; a reference to a missing object counts as null.
    pub complete: bool,
}

#[derive(Default)]
struct Usage {
    alternatives: BTreeSet<String>,
    pages: Vec<usize>,
}

struct Plates<'a> {
    document: &'a Document,
    numbered_pages: HashSet<ObjRef>,
    by_name: BTreeMap<String, Usage>,
    spot_count: usize,
    rejected: BTreeSet<String>,
    overflow: usize,
    complete: bool,
}

pub fn inks(doc: &Document, pages: &[baya_pdf_model::Page]) -> InkList {
    let mut plates = Plates {
        document: doc,
        numbered_pages: pages.iter().map(|page| page.obj).collect(),
        by_name: BTreeMap::new(),
        spot_count: 0,
        rejected: BTreeSet::new(),
        overflow: 0,
        complete: true,
    };
    for number in doc.object_numbers() {
        let object = doc.get(ObjRef::new(number, doc.generation(number)));
        plates.inspect(&object, 0, None, &mut HashSet::new(), &mut 0);
    }
    let mut reads = MAX_VISITS;
    for (index, page) in pages.iter().enumerate() {
        plates.on_page(&page.dict, index, &mut reads);
    }
    let mut ordered: Vec<_> = plates
        .by_name
        .into_iter()
        .map(|(name, usage)| Ink {
            process: PROCESS.contains(&name.as_str()),
            name,
            alternates: usage.alternatives.into_iter().collect(),
            pages: usage.pages,
        })
        .collect();
    // The map is already in spot-name order. A stable sort separates process plates and
    // preserves that order for all names without a process plate.
    ordered.sort_by_key(|plate| PROCESS.iter().position(|&name| name == plate.name).unwrap_or(PROCESS.len()));
    InkList { inks: ordered, dropped: plates.rejected.len().saturating_add(plates.overflow), complete: plates.complete }
}

fn read<T>(doc: &Document, object: &Object, inspect: impl FnOnce(&Object) -> T) -> T {
    if object.as_ref().is_some() { inspect(&doc.resolve(object)) } else { inspect(object) }
}

impl Plates<'_> {
    fn on_page(&mut self, page: &craft_pdf::cos::Dict, number: usize, reads: &mut usize) {
        let mut visited = HashSet::new();
        if let Some(resource) = page.get(b"Resources") {
            self.inspect(resource, 0, Some(number), &mut visited, reads);
        }
        let Some(array) = page.get(b"Annots") else { return };
        let doc = self.document;
        read(doc, array, |array| {
            for annotation in array.as_array().into_iter().flatten() {
                if !self.charge(reads) {
                    break;
                }
                read(doc, annotation, |annotation| {
                    if let Some(paint) = annotation.as_dict().and_then(|dict| dict.get(b"AP")) {
                        self.inspect(paint, 0, Some(number), &mut visited, reads);
                    }
                });
            }
        });
    }

    fn charge(&mut self, reads: &mut usize) -> bool {
        if *reads == 0 {
            self.complete = false;
            false
        } else {
            *reads -= 1;
            true
        }
    }

    fn inspect(&mut self, object: &Object, depth: u8, page: Option<usize>, seen: &mut HashSet<ObjRef>, reads: &mut usize) {
        if depth > MAX_DEPTH {
            if page.is_some() {
                self.complete = false;
            }
            return;
        }
        if page.is_some() && !self.charge(reads) {
            return;
        }
        let next = depth + 1;
        match object {
            Object::Ref(reference) => {
                if page.is_none() || self.numbered_pages.contains(reference) || !seen.insert(*reference) {
                    return;
                }
                let destination = self.document.get(*reference);
                let stops = destination.as_dict().and_then(|dict| dict.name(b"Type")).is_some_and(|name| matches!(name, b"Page" | b"Pages"));
                if !stops {
                    self.inspect(&destination, next, page, seen, reads);
                }
            }
            Object::Array(list) => {
                self.record_space(list, page);
                for child in list {
                    if page.is_some() && *reads == 0 {
                        self.complete = false;
                        break;
                    }
                    self.inspect(child, next, page, seen, reads);
                }
            }
            Object::Dict(dict) => self.inspect_fields(dict, next, page, seen, reads),
            Object::Stream(stream) => self.inspect_fields(&stream.dict, next, page, seen, reads),
            _ => {}
        }
    }

    fn inspect_fields(&mut self, dict: &craft_pdf::cos::Dict, depth: u8, page: Option<usize>, seen: &mut HashSet<ObjRef>, reads: &mut usize) {
        for (_, value) in dict.iter() {
            if page.is_some() && *reads == 0 {
                self.complete = false;
                break;
            }
            self.inspect(value, depth, page, seen, reads);
        }
    }

    fn record_space(&mut self, fields: &[Object], page: Option<usize>) {
        let [kind, components, alternate, ..] = fields else { return };
        let doc = self.document;
        let count = read(doc, kind, |kind| match kind.as_name() {
            Some(b"Separation") => Some(1),
            Some(b"DeviceN") => Some(MAX_COLORANTS),
            _ => None,
        });
        let Some(count) = count else { return };
        let mut alternate_name = None;
        read(doc, alternate, |definition| {
            let mut name = |value: &Object| {
                if let Some(name) = value.as_name() {
                    if name.len() > MAX_NAME_LEN {
                        self.complete = false;
                    } else {
                        alternate_name = Some(name_text(name));
                    }
                }
            };
            if let Some(head) = definition.as_array().and_then(|list| list.first()) {
                read(doc, head, name);
            } else {
                name(definition);
            }
        });
        read(doc, components, |components| {
            if count == 1 {
                self.name(components, alternate_name.as_deref(), page);
            } else if let Some(names) = components.as_array() {
                self.complete &= names.len() <= count;
                for name in names.iter().take(count) {
                    read(doc, name, |name| self.name(name, alternate_name.as_deref(), page));
                }
            }
        });
    }

    fn name(&mut self, entry: &Object, alternate: Option<&str>, page: Option<usize>) {
        let Some(name) = entry.as_name() else { return };
        if name.len() > MAX_NAME_LEN {
            self.complete = false;
            return;
        }
        if matches!(name, b"All" | b"None") {
            return;
        }
        let name = name_text(name);
        use std::collections::btree_map::Entry;
        let usage = match self.by_name.entry(name) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                if !PROCESS.contains(&entry.key().as_str()) {
                    if self.spot_count >= MAX_INKS {
                        let name = entry.into_key();
                        if self.rejected.len() < MAX_DROPPED_NAMES {
                            self.rejected.insert(name);
                        } else if !self.rejected.contains(&name) {
                            self.overflow = self.overflow.saturating_add(1);
                        }
                        return;
                    }
                    self.spot_count += 1;
                }
                entry.insert(Usage::default())
            }
        };
        if let Some(alternate) = alternate
            && !usage.alternatives.contains(alternate)
        {
            if usage.alternatives.len() == MAX_ALTERNATES {
                self.complete = false;
            } else {
                usage.alternatives.insert(alternate.to_owned());
            }
        }
        if let Some(page) = page
            && usage.pages.last() != Some(&page)
        {
            usage.pages.push(page);
        }
    }
}

fn name_text(name: &[u8]) -> String {
    const HEX: &[u8] = b"0123456789ABCDEF";
    let mut text = String::with_capacity(name.len());
    for piece in name.utf8_chunks() {
        let mut parts = piece.valid().split('#');
        if let Some(first) = parts.next() {
            text.push_str(first);
        }
        for tail in parts {
            text.push_str("#23");
            text.push_str(tail);
        }
        for &invalid in piece.invalid() {
            text.extend(['#', char::from(HEX[usize::from(invalid >> 4)]), char::from(HEX[usize::from(invalid & 15)])]);
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::sync::Arc;

    use craft_pdf::cos::Document;

    use super::{InkList, MAX_ALTERNATES, MAX_COLORANTS, MAX_INKS, MAX_NAME_LEN, inks};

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

    /// An array of `DeviceN` spaces naming `/S0` to `/S{count - 1}`, at most [`MAX_COLORANTS`]
    /// to a space, each tinted by function `f`.
    fn floods(count: usize, f: usize) -> String {
        let names: Vec<String> = (0..count).map(|i| format!("/S{i}")).collect();
        let spaces: String = names.chunks(MAX_COLORANTS).map(|c| format!("[/DeviceN [{}] /DeviceCMYK {f} 0 R] ", c.join(" "))).collect();
        format!("[{spaces}]")
    }

    fn list(objs: &[&str]) -> InkList {
        let doc = build(&objs.iter().map(|o| (*o).to_owned()).collect::<Vec<_>>());
        inks(&doc, &baya_pdf_model::pages(&doc))
    }

    #[test]
    fn inks_are_listed_with_their_alternates_and_the_pages_that_draw_from_them() {
        let found = list(&[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /MediaBox [0 0 200 200] >>",
            // Page 1: a spot in its own resources, and a form whose resources name process and spot.
            "<< /Type /Page /Parent 2 0 R /Resources << /ColorSpace << /P [/Separation /Gold /DeviceCMYK 7 0 R] >> /XObject << /F 5 0 R >> >> >>",
            // Page 2: the same spot defined differently, in an annotation's appearance whose
            // form points back at page 1, and a link to page 1. Neither makes page 1's inks page
            // 2's.
            "<< /Type /Page /Parent 2 0 R /Annots [6 0 R 9 0 R] >>",
            "<< /Type /XObject /Subtype /Form /BBox [0 0 1 1] /Resources << /ColorSpace << /N [/DeviceN [/Cyan /Silver /None] /DeviceRGB 7 0 R] >> >> /Length 0 >>\nstream\n\nendstream",
            "<< /Type /Annot /Subtype /Square /Rect [0 0 1 1] /P 4 0 R /AP << /N 8 0 R >> >>",
            "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 1 0] /N 1 >>",
            "<< /Type /XObject /Subtype /Form /BBox [0 0 1 1] /Page 3 0 R /Resources << /ColorSpace << /G [/Separation /Gold [/Lab << /WhitePoint [1 1 1] >>] 7 0 R] >> >> /Length 0 >>\nstream\n\nendstream",
            "<< /Type /Annot /Subtype /Link /Rect [0 0 1 1] /Dest [3 0 R /Fit] >>",
            // Named, but drawn from by no page.
            "[/Separation /Unused /DeviceGray 7 0 R]",
            "[/Separation /All /DeviceGray 7 0 R]",
        ]);
        let names: Vec<&str> = found.inks.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["Cyan", "Gold", "Silver", "Unused"], "process first, then spots by name; All and None aren't inks");
        let ink = |n: &str| found.inks.iter().find(|i| i.name == n).unwrap();
        assert!(ink("Cyan").process && !ink("Gold").process);
        assert_eq!(ink("Gold").alternates, ["DeviceCMYK", "Lab"], "the two definitions disagree");
        assert_eq!(ink("Gold").pages, [0, 1]);
        assert_eq!(ink("Silver").pages, [0], "a form's resources count; a link to the page doesn't");
        assert!(ink("Unused").pages.is_empty());
        assert!(found.complete && found.dropped == 0);
    }

    #[test]
    fn a_resource_cycle_ends_and_a_flood_of_names_is_cut_off() {
        let devicen = floods(MAX_INKS + 10, 6);
        let found = list(&[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>",
            "<< /Type /Page /Parent 2 0 R /Resources 4 0 R >>",
            // The page's resources hold a form whose resources are the page's again.
            "<< /XObject << /F 5 0 R >> /ColorSpace << /N 7 0 R >> >>",
            "<< /Type /XObject /Subtype /Form /BBox [0 0 1 1] /Resources 4 0 R /Length 0 >>\nstream\n\nendstream",
            "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 1 0] /N 1 >>",
            &devicen,
        ]);
        assert!(found.inks.len() <= MAX_INKS && found.dropped > 0, "{} listed, {} dropped", found.inks.len(), found.dropped);
        assert!(found.inks.iter().all(|i| i.pages == [0]));
        assert!(found.complete, "a cycle is not a limit");
    }

    #[test]
    fn process_inks_survive_a_flood_and_too_many_alternates_leave_the_list_incomplete() {
        let flood = floods(MAX_INKS + 10, 4);
        let alternates: String = (0..=MAX_ALTERNATES).map(|i| format!("/A{i} [/Separation /Gold /Alt{i} 4 0 R] ")).collect();
        let found = list(&[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>",
            &format!("<< /Type /Page /Parent 2 0 R /Resources << /ColorSpace << {alternates} /F 5 0 R /K 6 0 R >> >> >>"),
            "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 1 0] /N 1 >>",
            &flood,
            // Met after the flood, in object order.
            "[/Separation /Black /DeviceCMYK 4 0 R]",
        ]);
        assert!(found.inks.iter().any(|i| i.name == "Black" && i.process), "a process ink met after the cap is kept");
        assert!(!found.complete, "an ink's alternates were cut off");
    }

    #[test]
    fn a_names_array_longer_than_a_space_can_be_is_read_only_to_the_limit() {
        let names: String = (0..=MAX_COLORANTS).map(|i| format!("/S{i} ")).collect();
        let found = list(&[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>",
            "<< /Type /Page /Parent 2 0 R /Resources << /ColorSpace << /A 6 0 R /B 7 0 R >> >> >>",
            "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 1 0] /N 1 >>",
            &format!("[{names}]"),
            // Two spaces share the one names array.
            "[/DeviceN 5 0 R /DeviceCMYK 4 0 R]",
            "[/DeviceN 5 0 R /DeviceRGB 4 0 R]",
        ]);
        assert_eq!(found.inks.len(), MAX_COLORANTS, "the names past the limit aren't read");
        assert!(!found.complete, "a space was cut off");
    }

    #[test]
    fn a_page_with_no_type_is_still_a_page_the_walk_stops_at() {
        let found = list(&[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /MediaBox [0 0 200 200] >>",
            // Page 1, with no /Type, names Silver.
            "<< /Parent 2 0 R /Resources << /ColorSpace << /S [/Separation /Silver /DeviceGray 7 0 R] >> >> >>",
            // Page 2's annotation appearance points back at page 1.
            "<< /Type /Page /Parent 2 0 R /Annots [5 0 R] >>",
            "<< /Type /Annot /Subtype /Square /Rect [0 0 1 1] /AP << /N 6 0 R >> >>",
            "<< /Type /XObject /Subtype /Form /BBox [0 0 1 1] /Page 3 0 R /Length 0 >>
stream

endstream",
            "<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >>",
        ]);
        let silver = found.inks.iter().find(|i| i.name == "Silver").map(|i| i.pages.clone());
        assert_eq!(silver, Some(vec![0]), "page 1's ink isn't page 2's");
    }

    #[test]
    fn names_that_differ_only_in_bytes_that_arent_text_stay_two_inks() {
        let found = list(&[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>",
            "<< /Type /Page /Parent 2 0 R /Resources << /ColorSpace << /A [/Separation /Spot#80 /DeviceGray 4 0 R] /B [/Separation /Spot#81 /DeviceGray 4 0 R] /C [/Separation /Spot#2380 /DeviceGray 4 0 R] >> >> >>",
            "<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >>",
        ]);
        let names: BTreeSet<&str> = found.inks.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names.len(), 3, "three different names: {names:?}");
    }

    #[test]
    fn resources_nested_past_the_depth_limit_leave_the_list_incomplete() {
        let mut objs = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /Resources << /ColorSpace << /C 4 0 R /D [/Separation /Beside /DeviceGray << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >>] >> >> >>".to_owned(),
        ];
        // A chain of references deeper than the walk goes, a spot at its far end.
        let links = usize::from(super::MAX_DEPTH) + 10;
        objs.extend((0..links).map(|i| format!("[{} 0 R]", i + 5)));
        objs.push("[/Separation /Deep /DeviceGray << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >>]".to_owned());
        let doc = build(&objs);
        let found = inks(&doc, &baya_pdf_model::pages(&doc));
        assert!(!found.complete, "the page walk stopped before the end of the chain");
        let beside = found.inks.iter().find(|i| i.name == "Beside").map(|i| i.pages.clone());
        assert_eq!(beside, Some(vec![0]), "the rest of the page is still read past the limit");
    }

    #[test]
    fn a_name_past_the_length_limit_is_not_read_and_leaves_the_list_incomplete() {
        let long = "L".repeat(MAX_NAME_LEN + 1);
        let found = list(&[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>",
            "<< /Type /Page /Parent 2 0 R /Resources << /ColorSpace << /A 5 0 R /B 6 0 R /C 7 0 R >> >> >>",
            "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 1 0] /N 1 >>",
            // A long colorant, a long alternate family, and a name at the limit.
            &format!("[/Separation /{long} /DeviceCMYK 4 0 R]"),
            &format!("[/Separation /Ok [/{long} 4 0 R] 4 0 R]"),
            &format!("[/Separation /{} /DeviceCMYK 4 0 R]", "M".repeat(MAX_NAME_LEN)),
        ]);
        let names: Vec<&str> = found.inks.iter().map(|i| i.name.as_str()).collect();
        assert!(names.iter().all(|n| n.len() <= MAX_NAME_LEN), "{names:?}");
        assert!(names.contains(&"Ok"), "a short ink beside a long alternate is still listed");
        assert!(found.inks.iter().any(|i| i.name.len() == MAX_NAME_LEN), "a name at the limit is read");
        let ok = found.inks.iter().find(|i| i.name == "Ok").map(|i| i.alternates.clone());
        assert_eq!(ok, Some(Vec::new()), "the long family is left out");
        assert!(!found.complete, "names were left out");
    }
}
