use craft_pdf::cos::content::Matrix;

use super::draw::{draw, params};
use super::layout::{first_undrawable, is_thai, shaped_arabic, thai_error};
use super::types::{Added, AddedImage, AddedText, CHAR_SPACING_LIMIT, Family, Ink, MarkerScan, TAG};
use super::{Content, Dict, Document, EditError, GlyphError, MarkKind, ObjRef, Object, PdfString, Stream, align_from, contents, page_list};

/// A text item's gray or CMYK ink. Items written before inks, and an ink out of range or not
/// made only of numbers (a `/Gray` name, a `/CMYK` entry that isn't a number), have none: the
/// text paints in its RGB `/Color`.
fn ink(doc: &Document, d: &Dict) -> Option<Ink> {
    if let Some(gray) = d.get(b"Gray") {
        let level = read_value(doc, gray, Object::as_f64)?;
        return (0.0..=1.0).contains(&level).then_some(Ink::Gray(level));
    }
    read_value(doc, d.get(b"CMYK")?, |object| {
        let raw: &[Object; 4] = object.as_array()?.as_slice().try_into().ok()?;
        let mut components = [0.0; 4];
        for (component, entry) in components.iter_mut().zip(raw) {
            let value = entry.as_f64()?;
            if !(0.0..=1.0).contains(&value) {
                return None;
            }
            *component = value;
        }
        Some(Ink::Cmyk(components))
    })
}

/// `f` of `o`, a reference followed. A direct value is read where it is, never copied, so a
/// large one a file puts there costs nothing to look at.
fn read_value<T>(doc: &Document, o: &Object, f: impl FnOnce(&Object) -> T) -> T {
    match o {
        Object::Ref(_) => f(&doc.resolve(o)),
        direct => f(direct),
    }
}

/// Parses an added item dictionary (`/PCAdded`) into [`Content`].
fn parse(doc: &Document, d: &Dict) -> Option<Content> {
    let rect = parameters(doc, d, b"Rect")?;
    match d.name(b"Kind")? {
        b"Text" => Some(Content::Text(read_text(doc, d, rect))),
        b"Image" => Some(Content::Image(AddedImage {
            rect,
            image: d.reference(b"Image")?,
            qr_text: d.get(b"QRText").and_then(Object::as_string).map(PdfString::to_text),
            angle: d.get(b"Angle").and_then(Object::as_f64).filter(|v| v.is_finite()).unwrap_or_default(),
            rotation: (d.int(b"Rotate").unwrap_or_default().rem_euclid(360) / 90) as u8,
            flip_h: matches!(d.get(b"FlipH"), Some(Object::Bool(true))),
            flip_v: matches!(d.get(b"FlipV"), Some(Object::Bool(true))),
            crop: parameters(doc, d, b"Crop").unwrap_or([0.0; 4]),
        })),
        _ => None,
    }
}

fn parameters<const N: usize>(doc: &Document, dict: &Dict, key: &[u8]) -> Option<[f64; N]> {
    read_value(doc, dict.get(key)?, |entry| {
        let mut values = entry.as_array()?.iter().filter_map(Object::as_f64);
        let mut array = [0.0; N];
        for number in &mut array {
            *number = values.next()?;
        }
        values.next().is_none().then_some(array)
    })
}

fn read_text(doc: &Document, dict: &Dict, rect: [f64; 4]) -> AddedText {
    let (family, bold, italic) = Family::from_base(dict.name(b"Font").unwrap_or(b"Helvetica"));
    let text = dict
        .get(b"Text")
        .map(|entry| read_value(doc, entry, |text| text.as_string().map_or_else(String::new, PdfString::to_text)))
        .unwrap_or_default();
    let align = align_from(dict.int(b"Align"));
    let paragraph_count = crate::paragraph_align::count(&text);
    let alignments = dict
        .get(b"Aligns")
        .map(|entry| {
            read_value(doc, entry, |entries| {
                entries
                    .as_array()
                    .into_iter()
                    .flatten()
                    .take(paragraph_count)
                    .map(|entry| entry.as_int().map(|align| align_from(Some(align))))
                    .collect()
            })
        })
        .unwrap_or_default();
    let mut item = AddedText {
        rect,
        text,
        family,
        bold,
        italic,
        size: dict.get(b"Size").and_then(Object::as_f64).unwrap_or(12.0),
        color: parameters(doc, dict, b"Color").unwrap_or([0.0; 3]),
        ink: ink(doc, dict),
        align,
        aligns: crate::paragraph_align::tidy(alignments, align),
        char_spacing: dict.get(b"CharSpacing").and_then(Object::as_f64).filter(|n| n.is_finite()).unwrap_or_default(),
        font_resource: dict.name(b"FontResource").map(|name| String::from_utf8_lossy(name).into_owned()),
    };
    if let Some(ink) = item.painted_ink() {
        item.set_ink(Some(ink));
    } else {
        item.ink = None;
    }
    item
}

fn with_resolved<T>(doc: &Document, object: &Object, f: impl FnOnce(&Object) -> T) -> T {
    match object {
        Object::Ref(reference) => {
            let resolved = doc.get(*reference);
            f(&resolved)
        }
        direct => f(direct),
    }
}

fn for_each_content_entry(doc: &Document, page: &skaf_model::Page, mut visit: impl FnMut(&Object)) {
    let Some(entry) = page.dict.get(b"Contents") else { return };
    let referenced = entry.as_ref().map(|reference| doc.get(reference));
    let entries = referenced.as_deref().unwrap_or(entry).as_array().map_or(std::slice::from_ref(entry), Vec::as_slice);
    for entry in entries {
        visit(entry);
    }
}

/// Finds page marks and editable added content in one pass over the page content entries.
pub fn scan_markers(doc: &Document) -> MarkerScan {
    let mut scan = MarkerScan::default();
    for (index, page) in page_list(doc).iter().enumerate() {
        scan_page(doc, index, page, &mut scan, true);
    }
    scan
}

pub(crate) fn added_at(doc: &Document, index: usize, page: &skaf_model::Page) -> Vec<Added> {
    let mut scan = MarkerScan::default();
    scan_page(doc, index, page, &mut scan, false);
    scan.added
}

fn scan_page(doc: &Document, index: usize, page: &skaf_model::Page, scan: &mut MarkerScan, include_marks: bool) {
    let unit = page.user_unit(doc);
    let view = std::cell::OnceCell::new();
    for_each_content_entry(doc, page, |entry| {
        with_resolved(doc, entry, |object| {
            let Some(dict) = object.as_dict() else { return };
            let tag = dict.name(b"PCMark");
            if include_marks
                && let Some(kind) = [MarkKind::HeaderFooter, MarkKind::Watermark, MarkKind::Background, MarkKind::PrinterMarks]
                    .into_iter()
                    .find(|kind| tag == Some(kind.tag().as_bytes()))
                && !scan.marks.contains(&kind)
            {
                scan.marks.push(kind);
            }

            if tag != Some(TAG.as_bytes()) {
                return;
            }
            let Some(reference) = entry.as_ref() else { return };
            let Some(raw) = dict.get(b"PCAdded") else { return };
            with_resolved(doc, raw, |parameters| {
                let Some(parameters) = parameters.as_dict() else { return };
                let Some(content) = parse(doc, parameters) else { return };
                let scale = written_user_unit(parameters);
                let mut content = content.scaled(unit / scale);
                if scale == unit
                    && let Some(original) = basis(doc, reference, parameters)
                    && let Some(transform) = Matrix(original).then_into(view.get_or_init(|| page.view_matrix(doc)), unit)
                {
                    content = content.with_rect(transform.bbox(content.rect()));
                }
                scan.added.push(Added { page: index, obj: reference, content });
            });
        });
    });
}

/// The view an existing item was drawn for: the one a later move kept (`/MoveOrigin`), else the
/// one `write` recorded (`/DrawBasis`), else, for an item written before that was recorded, the
/// matrix its stream starts with (`q … cm`, as `draw` writes it). Reading the stream inflates it,
/// so only older items pay for that. `None` when none of them reads as six finite numbers, or the
/// stream can't be decoded.
fn basis(doc: &Document, obj: ObjRef, params: &Dict) -> Option<[f64; 6]> {
    let source = if let Some(entry) = params.get(b"MoveOrigin").or_else(|| params.get(b"DrawBasis")) {
        read_value(doc, entry, |entry| Matrix::from_operands(entry.as_array()?))?.0
    } else {
        let object = doc.get(obj);
        let Object::Stream(stream) = object.as_ref() else { return None };
        let data = item_operations(stream)?;
        let mut tokens = data.split(u8::is_ascii_whitespace).filter(|word| !word.is_empty());
        if tokens.next()? != b"q" {
            return None;
        }
        let mut view = [0.0; 6];
        for coefficient in &mut view {
            *coefficient = std::str::from_utf8(tokens.next()?).ok()?.parse().ok()?;
        }
        if tokens.next()? != b"cm" {
            return None;
        }
        view
    };
    source.iter().all(|value| value.is_finite() && value.abs() <= 1e12).then_some(source)
}

fn item_operations(stream: &Stream) -> Option<Vec<u8>> {
    stream.decoded_within(craft_pdf::cos::MAX_PAGE_DECODED.max(stream.raw.len().saturating_mul(16))).ok()
}

/// Matrix helpers for moving a box between two views (display space to user space).
trait Views {
    /// The matrix from this view's display space to `to`'s: through user space. `None` when the
    /// views are the same (nothing to move) or `to` has no inverse. `unit` is the page's
    /// /UserUnit, which both views share.
    fn then_into(&self, to: &[f64; 6], unit: f64) -> Option<Matrix>;
}

impl Views for Matrix {
    fn then_into(&self, to: &[f64; 6], unit: f64) -> Option<Matrix> {
        // The same view within a thousandth of a displayed unit. The difference is measured as
        // the page shows it: a view matrix holds /UserUnit's inverse, and a shift of its origin
        // in user space moves the item `unit` times as far on the page, so a crop moved by 0.0005
        // under a /UserUnit of 10000 is a 5-unit move, not the same view.
        let same = self.0.iter().zip(to).all(|(a, b)| (a - b).abs() * unit <= 1e-3);
        if same {
            return None;
        }
        Some(self.then(&Matrix(*to).invert()?))
    }
}

/// Validates that `c` has finite positions, sensible dimensions, and encodable text.
fn validate(content: &Content) -> Result<(), EditError> {
    let [left, bottom, right, top] = content.rect();
    let invalid = |message: &str| EditError::Invalid(message.to_owned());
    if ![left, bottom, right, top].into_iter().all(f64::is_finite) {
        return Err(invalid("invalid position"));
    }
    let width = (right - left).abs();
    let Content::Text(text) = content else {
        return if width < 1.0 || (top - bottom).abs() < 1.0 { Err(invalid("the image is too small")) } else { Ok(()) };
    };
    if text.text.trim().is_empty() {
        return Err(invalid("type some text first"));
    }
    if !(1.0..=500.0).contains(&text.size) {
        return Err(invalid("the font size must be between 1 and 500 points"));
    }
    if !(-CHAR_SPACING_LIMIT..=CHAR_SPACING_LIMIT).contains(&text.char_spacing) {
        return Err(EditError::Invalid(format!("the character spacing must be between -{CHAR_SPACING_LIMIT} and {CHAR_SPACING_LIMIT} points")));
    }
    if text.ink.is_some_and(|ink| !ink.valid()) {
        return Err(invalid("a gray level and each CMYK value must be from 0 to 1"));
    }
    if width < 1.0 {
        return Err(invalid("the text box is too narrow"));
    }
    if text.font_resource.is_some() {
        return Ok(());
    }
    if text.text.chars().any(is_thai) && skaf_fonts::document_thai_font().is_none() {
        return Err(thai_error(GlyphError::NoFont, &text.text));
    }
    let missing = if skaf_fonts::document_arabic_font().is_none() && text.text.chars().any(shaped_arabic) {
        text.text.chars().find(|&c| c != '\n' && !(shaped_arabic(c) || is_thai(c) && skaf_fonts::thai_has(c) || skaf_fonts::win_ansi_encodable(c)))
    } else {
        first_undrawable(text)
    };
    missing.map(crate::undrawable).map_or(Ok(()), Err)
}

/// The /UserUnit an item records it was written for, read as a page's own is: a number from 1 up,
/// at most [`skaf_model::MAX_USER_UNIT`]; none (or anything else) is 1. The list and a restyle
/// both read it here, so they agree on whether the page's /UserUnit changed since.
fn written_user_unit(params: &Dict) -> f64 {
    params.get(b"UserUnit").and_then(Object::as_f64).filter(|u| u.is_finite() && *u >= 1.0).map_or(1.0, |u| u.min(skaf_model::MAX_USER_UNIT))
}

/// Write an item's stream (new, or replacing `obj`) and make its resources available to the page.
fn write(doc: &mut Document, page: &skaf_model::Page, source: &Content, replacement: Option<ObjRef>) -> Result<ObjRef, EditError> {
    let unit = page.user_unit(doc);
    let current_view = page.view_matrix(doc);
    let original_view = replacement.and_then(|reference| {
        let stream = doc.get(reference);
        let parameters = doc.resolve(stream.as_dict()?.get(b"PCAdded")?);
        let parameters = parameters.as_dict()?;
        if written_user_unit(parameters) != unit {
            return None;
        }
        let previous = basis(doc, reference, parameters)?;
        let inverse = Matrix(current_view).then_into(&previous, unit)?;
        Some((previous, source.with_rect(inverse.bbox(source.rect()))))
    });
    let (view, content) = original_view.as_ref().map_or((current_view, source), |(view, content)| (*view, content));

    let mut resources = crate::place::copied_dict(doc, &page.dict, b"Resources");
    if let Some(reference) = replacement {
        drop_fonts(doc, &mut resources, &own_fonts(doc, reference));
    }
    let taken = crate::place::copied_dict(doc, &resources, b"Font");
    let drawn = draw(doc, content, view, &taken, replacement.is_some())?;
    for (category, entries) in drawn.resources.iter() {
        let mut merged = crate::place::copied_dict(doc, &resources, category);
        if let Some(entries) = entries.as_dict() {
            for (key, entry) in entries.iter() {
                merged.set(key.clone(), entry.clone());
            }
        }
        resources.set(category.clone(), Object::Dict(merged));
    }

    let mut parameters = params(content, drawn.custom_rect);
    if unit != 1.0 {
        parameters.set(b"UserUnit".to_vec(), Object::Real(unit));
    }
    parameters.set(b"DrawBasis".to_vec(), Object::Array(view.into_iter().map(Object::Real).collect()));
    let mut dict = crate::place::tagged(TAG);
    dict.set(b"PCAdded".to_vec(), Object::Dict(parameters));
    let stream = Stream::flate(dict, &drawn.stream);

    let reference = match replacement {
        Some(reference) => {
            doc.set(reference, Object::Stream(stream));
            reference
        }
        None => crate::place::place_stream_on_top(doc, page, stream)?,
    };
    doc.update_dict(page.obj, |d| d.set(b"Resources".to_vec(), Object::Dict(resources)))?;
    Ok(reference)
}

/// Every added item, page by page, in drawing order.
pub fn list_added(doc: &Document) -> Vec<Added> {
    scan_markers(doc).added
}

/// Add an item to a page (0-based). Returns its index among the page's added items.
pub fn add_content(doc: &mut Document, index: usize, content: &Content) -> Result<usize, EditError> {
    validate(content)?;
    let pages = page_list(doc);
    let page = pages.get(index).ok_or(EditError::NoSuchPage(index))?;
    let slot = added_at(doc, index, page).len();
    write(doc, page, content, None)?;
    Ok(slot)
}

fn find(doc: &Document, page: usize, index: usize) -> Result<(skaf_model::Page, Added), EditError> {
    let missing = || EditError::Invalid(format!("page {} has no added item {}", page.saturating_add(1), index.saturating_add(1)));
    let mut pages = page_list(doc);
    if page >= pages.len() {
        return Err(missing());
    }
    let selected = pages.swap_remove(page);
    let item = added_at(doc, page, &selected).into_iter().nth(index).ok_or_else(missing)?;
    Ok((selected, item))
}

/// Replace item `index` of `page` (moved, resized, retyped or reformatted).
pub fn update_content(doc: &mut Document, page: usize, index: usize, c: &Content) -> Result<(), EditError> {
    let (page, item) = find(doc, page, index)?;
    if !matches!((&item.content, c), (Content::Text(_), Content::Text(_)) | (Content::Image(_), Content::Image(_))) {
        return Err(EditError::Invalid("an item can't change between text and image".into()));
    }
    validate(c)?;
    write(doc, &page, c, Some(item.obj))?;
    Ok(())
}

/// Remove item `index` of `page`.
pub fn delete_content(doc: &mut Document, page: usize, index: usize) -> Result<(), EditError> {
    let (p, a) = find(doc, page, index)?;
    let list: Vec<Object> = contents(doc, &p)?.into_iter().filter(|o| o.as_ref() != Some(a.obj)).collect();
    let fonts = own_fonts(doc, a.obj);
    // Only the page's own resources carry an item's fonts (`write` gives the page a copy).
    let res = match p.dict.get(b"Resources") {
        Some(Object::Dict(d)) if !fonts.is_empty() => Some(d.clone()),
        _ => None,
    };
    let res = res.map(|mut r| {
        drop_fonts(doc, &mut r, &fonts);
        r
    });
    doc.update_dict(p.obj, |d| {
        d.set(b"Contents".to_vec(), Object::Array(list));
        if let Some(r) = res {
            d.set(b"Resources".to_vec(), Object::Dict(r));
        }
    })?;
    Ok(())
}

/// Leave only item `index` on `page`: its contents become the item's own stream and its
/// annotations go, so a render of the page (on a transparent backdrop) is the item's pixels
/// alone. For previews on a copy of the document; the page's resources stay as they are.
pub fn isolate_content(doc: &mut Document, page: usize, index: usize) -> Result<(), EditError> {
    let (p, a) = find(doc, page, index)?;
    // An item's stream starts from the page's initial graphics state: `place_tagged` closes
    // everything drawn before it, so it draws the same on its own.
    doc.update_dict(p.obj, |d| {
        d.set(b"Contents".to_vec(), Object::Array(vec![Object::Ref(a.obj)]));
        d.remove(b"Annots");
    })?;
    Ok(())
}

/// The Type 3 fonts an Arabic item's stream shows text with. Each item has its own (`draw_shaped`
/// names them so), so they go when the item is replaced or deleted.
fn own_fonts(doc: &Document, obj: ObjRef) -> Vec<Vec<u8>> {
    let object = doc.get(obj);
    let Object::Stream(stream) = object.as_ref() else { return Vec::new() };
    let Some(data) = item_operations(stream) else { return Vec::new() };
    let mut names = std::collections::BTreeSet::new();
    for token in data.split(u8::is_ascii_whitespace) {
        if let Some(name) = token.strip_prefix(b"/").filter(|name| name.starts_with(b"PCAr")) {
            names.insert(name);
        }
    }
    names.into_iter().map(Vec::from).collect()
}

fn drop_fonts(doc: &Document, res: &mut Dict, names: &[Vec<u8>]) {
    let Some(entry) = res.get(b"Font").filter(|_| !names.is_empty()) else { return };
    let excluded: std::collections::HashSet<&[u8]> = names.iter().map(Vec::as_slice).collect();
    let remaining = read_value(doc, entry, |object| {
        Some(
            object
                .as_dict()?
                .iter()
                .filter(|(name, _)| !excluded.contains(name.as_slice()))
                .map(|(name, entry)| (name.clone(), entry.clone()))
                .collect(),
        )
    });
    if let Some(fonts) = remaining {
        res.set(b"Font".to_vec(), Object::Dict(fonts));
    }
}
