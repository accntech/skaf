//! Page boxes (ISO 32000-2 §14.11.2): Acrobat's Set Page Boxes and Crop, execution plan M4.4.
//!
//! The crop, bleed, trim and art boxes default to their "parent" box (crop → media; the others
//! → crop) and are clipped to the media box. Margins are measured inward from the media box in
//! default user space (unrotated), as Acrobat's dialog does.

use craft_pdf::cos::{Document, Object};

use crate::{OrganizeError, check, visit_pages};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageBox {
    Media,
    Crop,
    Bleed,
    Trim,
    Art,
}

const BOX_NAMES: [(PageBox, &str, &[u8]); 5] = [
    (PageBox::Media, "media", b"MediaBox"),
    (PageBox::Crop, "crop", b"CropBox"),
    (PageBox::Bleed, "bleed", b"BleedBox"),
    (PageBox::Trim, "trim", b"TrimBox"),
    (PageBox::Art, "art", b"ArtBox"),
];

impl PageBox {
    pub fn key(self) -> &'static [u8] {
        BOX_NAMES[self as usize].2
    }

    pub fn from_name(name: &str) -> Option<Self> {
        let name = name.trim();
        BOX_NAMES
            .iter()
            .find_map(|&(kind, short, key)| (name.eq_ignore_ascii_case(short) || name.as_bytes().eq_ignore_ascii_case(key)).then_some(kind))
    }
}

/// What to set a box to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BoxSpec {
    /// Back to its default (the parent box).
    Remove,
    /// An absolute rectangle in default user space.
    Rect([f64; 4]),
    /// Margins inward from the media box: left, bottom, right, top (default user-space units of the
    /// unrotated page; points only on a page without `/UserUnit`).
    Margins([f64; 4]),
}

/// Parses a 4-number PDF rectangle `[x0, y0, x1, y1]` into `[xmin, ymin, xmax, ymax]` when it has
/// finite coordinates and positive width and height.
fn rect_of(o: Option<&Object>, doc: &Document) -> Option<[f64; 4]> {
    let array = doc.resolve(o?);
    let mut numbers = array.as_array()?.iter().filter_map(|x| doc.resolve(x).as_f64());
    let coordinates = [numbers.next()?, numbers.next()?, numbers.next()?, numbers.next()?];
    if numbers.next().is_some() || coordinates.iter().any(|v| !v.is_finite()) {
        return None;
    }
    let rect = normalized(coordinates);
    let sides = [rect[2] - rect[0], rect[3] - rect[1]];
    sides.into_iter().all(|side| side > 0.0 && side.is_finite()).then_some(rect)
}

fn normalized([x0, y0, x1, y1]: [f64; 4]) -> [f64; 4] {
    [x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)]
}

const BOUNDARY_BOXES: [&[u8]; 3] = [b"BleedBox", b"TrimBox", b"ArtBox"];

fn model_page(obj: craft_pdf::cos::ObjRef, attributes: impl IntoIterator<Item = (&'static [u8], Object)>) -> baya_pdf_model::Page {
    let mut dict = craft_pdf::cos::Dict::new();
    for (key, value) in attributes {
        dict.set(key.to_vec(), value);
    }
    baya_pdf_model::Page { obj, dict }
}

/// Returns the coordinate-wise intersection of two normalized `[xmin, ymin, xmax, ymax]` rectangles.
fn intersect(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    [a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2]), a[3].min(b[3])]
}

/// The effective boxes of every page: media, crop, bleed, trim, art. Each is normalized and
/// clipped as the renderer reads it ([`baya_pdf_model::Page::crop`]), so the crop box is the
/// region a viewer shows, whatever corners, extra entries or overflowing numbers the file has.
pub fn page_boxes(doc: &Document) -> Result<Vec<[[f64; 4]; 5]>, OrganizeError> {
    let mut result = Vec::new();
    visit_pages::<()>(doc, |obj, [_, media, crop, _]| {
        let leaf = doc.get(obj);
        let own = BOUNDARY_BOXES.into_iter().map(|key| (key, leaf.as_dict().and_then(|dict| dict.get(key))));
        let attrs = [(&b"MediaBox"[..], media), (b"CropBox", crop)].into_iter().chain(own);
        let page = model_page(obj, attrs.filter_map(|(key, value)| Some((key, value?.clone()))));
        let [bleed, trim, art] = BOUNDARY_BOXES.map(|key| page.boundary_box(doc, key));
        result.push([page.media(doc), page.crop(doc), bleed, trim, art]);
        std::ops::ControlFlow::Continue(())
    })?;
    Ok(result)
}

/// The bleed, trim and art boxes each page sets itself, clipped to the media box; `None` where
/// the page leaves the box to its default (the crop box). These are what Show art, trim and
/// bleed boxes draws: a default box is the crop box, the page's own edge.
pub fn defined_page_boxes(doc: &Document) -> Result<Vec<[Option<[f64; 4]>; 3]>, OrganizeError> {
    let mut result = Vec::new();
    visit_pages::<()>(doc, |page, [_, media, _, _]| {
        let bounds = rect_of(media, doc).unwrap_or([0.0, 0.0, 612.0, 792.0]);
        let leaf = doc.get(page);
        result.push(BOUNDARY_BOXES.map(|key| {
            let rect = rect_of(leaf.as_dict()?.get(key), doc)?;
            let clipped = intersect(bounds, rect);
            (clipped[2] > clipped[0] && clipped[3] > clipped[1]).then_some(clipped)
        }));
        std::ops::ControlFlow::Continue(())
    })?;
    Ok(result)
}

/// Set a box on `pages` (0-based). Margins apply to each page's own media box.
pub fn set_page_box(doc: &mut Document, pages: &[usize], which: PageBox, spec: BoxSpec) -> Result<(), OrganizeError> {
    let mut all = Vec::new();
    visit_pages::<()>(doc, |page, [_, media, _, _]| {
        all.push((page, media.cloned()));
        std::ops::ControlFlow::Continue(())
    })?;
    check(pages, all.len())?;
    let bad = |m: &str| OrganizeError::InvalidBox(m.to_string());
    if which == PageBox::Media && spec == BoxSpec::Remove {
        return Err(bad("the media box can't be removed"));
    }
    // Validate every page first so a failure changes nothing.
    let mut plan = Vec::new();
    for &i in pages {
        let (page, media) = &all[i];
        let media = model_page(*page, media.clone().map(|value| (&b"MediaBox"[..], value))).media(doc);
        let rect = match spec {
            BoxSpec::Remove => None,
            BoxSpec::Rect(r) => {
                if !r.iter().all(|x| x.is_finite()) {
                    return Err(bad("the rectangle is not a number"));
                }
                let r = normalized(r);
                Some(if which == PageBox::Media { r } else { intersect(r, media) })
            }
            BoxSpec::Margins(m) => {
                if !m.iter().all(|x| x.is_finite() && *x >= 0.0) {
                    return Err(bad("margins must be zero or more"));
                }
                Some([media[0] + m[0], media[1] + m[1], media[2] - m[2], media[3] - m[3]])
            }
        };
        if let Some(r) = rect {
            let (w, h) = (r[2] - r[0], r[3] - r[1]);
            if !w.is_finite() || !h.is_finite() {
                return Err(bad("the rectangle is not a number"));
            }
            if w < 1.0 || h < 1.0 {
                return Err(bad(&format!("page {} would be smaller than a point", i + 1)));
            }
        }
        plan.push((i, *page, rect, media));
    }
    for &(_, page, rect, _) in &plan {
        doc.update_dict(page, |d| match rect {
            Some(r) => d.set(which.key().to_vec(), Object::Array(r.iter().map(|v| Object::Real(*v)).collect())),
            None => {
                d.remove(which.key());
            }
        })?;
    }
    if spec == BoxSpec::Remove && which == PageBox::Crop {
        // An inherited crop box from an ancestor `/Pages` node would come back after removal:
        // pin the page's media box explicitly only when an ancestor still supplies a valid CropBox.
        let selected: std::collections::HashMap<_, _> = plan.into_iter().map(|(index, _, _, media)| (index, media)).collect();
        let mut pin = Vec::new();
        let mut index = 0;
        visit_pages::<()>(doc, |page, [_, _, crop, _]| {
            if let Some(media) = selected.get(&index)
                && rect_of(crop, doc).is_some()
            {
                pin.push((page, *media));
            }
            index += 1;
            std::ops::ControlFlow::Continue(())
        })?;
        for (page, media) in pin {
            doc.update_dict(page, |dict| dict.set(b"CropBox".to_vec(), Object::Array(media.into_iter().map(Object::Real).collect())))?;
        }
    }
    Ok(())
}
