//! Compose print sheets from page and annotation Form XObjects.

use std::{
    collections::{HashMap, HashSet},
    io::Write,
    sync::Arc,
};

use craft_pdf::cos::serialize;

use super::{Content, DecodeBudget, Dict, Document, Matrix, ObjRef, Object, PrintError, SaveOptions, Settings, Sheet, Stream, layout, write_full};

pub(crate) fn decoded_contents(doc: &Document, page: &Dict, budget: &mut DecodeBudget) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    if let Some(source) = page.get(b"Contents") {
        for stream in budget.decode_contents(doc, source) {
            if let Ok(stream) = stream {
                bytes.extend_from_slice(&stream);
                bytes.push(b' ');
            } else if budget.remaining() == 0 {
                return None;
            }
        }
    }
    Some(bytes)
}

pub fn keep_printed(doc: &mut Document, content: Content) {
    for page in baya_pdf_model::pages(doc) {
        let retained = page.dict.get(b"Annots").map(|array| {
            doc.resolve(array)
                .as_array()
                .into_iter()
                .flatten()
                .filter(|entry| doc.resolve(entry).as_dict().is_some_and(|annot| prints(doc, annot, content)))
                .cloned()
                .collect()
        });
        if retained.is_some() || content == Content::FormFieldsOnly {
            let _ = doc.update_dict(page.obj, |dict| {
                if let Some(items) = retained {
                    dict.set(b"Annots".to_vec(), Object::Array(items));
                }
                if content == Content::FormFieldsOnly {
                    dict.remove(b"Contents");
                }
            });
        }
    }
}

fn flags(doc: &Document, annot: &Dict) -> i64 {
    annot.get(b"F").and_then(|entry| doc.resolve(entry).as_int()).unwrap_or_default()
}

fn standard(name: &[u8]) -> bool {
    matches!(
        name,
        b"Text"
            | b"Link"
            | b"FreeText"
            | b"Line"
            | b"Square"
            | b"Circle"
            | b"Polygon"
            | b"PolyLine"
            | b"Highlight"
            | b"Underline"
            | b"Squiggly"
            | b"StrikeOut"
            | b"Caret"
            | b"Stamp"
            | b"Ink"
            | b"Popup"
            | b"FileAttachment"
            | b"Sound"
            | b"Movie"
            | b"Screen"
            | b"Widget"
            | b"PrinterMark"
            | b"TrapNet"
            | b"Watermark"
            | b"3D"
            | b"Redact"
            | b"Projection"
            | b"RichMedia"
    )
}

pub(crate) fn prints(doc: &Document, annot: &Dict, content: Content) -> bool {
    let flags = flags(doc, annot);
    if flags & 6 != 4 {
        return false;
    }
    let subtype = annot.get(b"Subtype").map(|value| doc.resolve(value));
    let subtype = subtype.as_ref().and_then(|value| value.as_name()).unwrap_or_default();
    if matches!(subtype, b"Widget") {
        true
    } else if matches!(subtype, b"Popup") || content == Content::FormFieldsOnly || flags & 1 != 0 && !standard(subtype) {
        false
    } else {
        match content {
            Content::Document => subtype == b"Link",
            Content::DocumentAndStamps => matches!(subtype, b"Link" | b"Stamp"),
            Content::DocumentAndMarkups => true,
            Content::FormFieldsOnly => false,
        }
    }
}

enum Resolved<'a> {
    Local(&'a Object),
    Indirect(ObjRef, Arc<Object>),
}

impl Resolved<'_> {
    fn value(&self) -> &Object {
        match self {
            Self::Local(value) => value,
            Self::Indirect(_, value) => value,
        }
    }

    fn id(&self) -> Option<ObjRef> {
        match self {
            Self::Local(_) => None,
            Self::Indirect(id, _) => Some(*id),
        }
    }
}

/// Resolve an alias chain while retaining the terminal object's identity.
fn follow<'a>(doc: &Document, initial: &'a Object) -> Result<Resolved<'a>, PrintError> {
    let mut current = Resolved::Local(initial);
    let mut visited = HashSet::new();
    loop {
        let Some(reference) = current.value().as_ref() else { return Ok(current) };
        if visited.len() == 64 || !visited.insert(reference) {
            return Err(PrintError::Invalid("an optional-content resource has a cyclic reference or more than 64 references".into()));
        }
        if doc.generation(reference.num) != reference.generation {
            return Err(PrintError::Invalid("an optional-content or annotation reference uses a stale generation".into()));
        }
        current = Resolved::Indirect(reference, doc.try_get(reference.num)?);
    }
}

fn numbers<const N: usize>(doc: &Document, object: &Object) -> Option<[f64; N]> {
    let value = follow(doc, object).ok()?;
    let items: &[Object; N] = value.value().as_array()?.as_slice().try_into().ok()?;
    let mut result = [0.0; N];
    for (number, item) in result.iter_mut().zip(items) {
        *number = follow(doc, item).ok()?.value().as_f64().filter(|value| value.is_finite())?;
    }
    Some(result)
}

pub(crate) fn appearance(doc: &Document, annot: &Dict) -> Option<ObjRef> {
    let dictionary = follow(doc, annot.get(b"AP")?).ok()?;
    let normal = follow(doc, dictionary.value().as_dict()?.get(b"N")?).ok()?;
    match normal.value() {
        Object::Stream(_) => normal.id(),
        Object::Dict(variants) => {
            let key = follow(doc, annot.get(b"AS")?).ok()?;
            let variant = follow(doc, variants.get(key.value().as_name()?)?).ok()?;
            matches!(variant.value(), Object::Stream(_)).then(|| variant.id()).flatten()
        }
        _ => None,
    }
}

pub(crate) fn appearance_matrix(doc: &Document, form: &Dict, [l, b, r, t]: [f64; 4]) -> Option<Matrix> {
    let box_in_form = numbers(doc, form.get(b"BBox")?)?;
    let matrix = form.get(b"Matrix").and_then(|entry| numbers::<6>(doc, entry)).map_or(Matrix::IDENTITY, Matrix);
    let [x, y, u, v] = matrix.bbox(box_in_form);
    if u <= x || v <= y {
        return None;
    }
    let horizontal = (r - l) / (u - x);
    let vertical = (t - b) / (v - y);
    Some(Matrix([horizontal, 0.0, 0.0, vertical, l - horizontal * x, b - vertical * y]))
}

enum Layer {
    Indirect(ObjRef),
    Direct(Dict),
}

fn membership(doc: &Document, annotation: &Dict) -> Result<Option<Layer>, PrintError> {
    let Some(raw) = annotation.get(b"OC") else { return Ok(None) };
    let chosen = follow(doc, raw)?;
    let dictionary = match chosen.value() {
        Object::Null => return Ok(None),
        Object::Dict(dict) => dict,
        _ => return Err(PrintError::Invalid("an annotation's optional-content entry is not an OCG or OCMD dictionary".into())),
    };
    let subtype = dictionary.get(b"Type").map(|value| follow(doc, value)).transpose()?;
    match (subtype.as_ref().and_then(|entry| entry.value().as_name()), chosen.id()) {
        (Some(b"OCG" | b"OCMD"), Some(id)) => Ok(Some(Layer::Indirect(id))),
        (Some(b"OCMD"), None) => Ok(Some(Layer::Direct(dictionary.clone()))),
        (Some(b"OCG"), None) => Err(PrintError::Invalid("an annotation's optional-content group must be indirect".into())),
        _ => Err(PrintError::Invalid("an annotation's optional-content dictionary must have Type OCG or OCMD".into())),
    }
}

fn properties(doc: &Document, resource: Option<&Object>) -> Result<Dict, PrintError> {
    let invalid = |name| PrintError::Invalid(format!("cannot preserve annotation layers: page {name} is not a dictionary"));
    let Some(resource) = resource else { return Ok(Dict::new()) };
    let dictionary = follow(doc, resource).map_err(|error| PrintError::Invalid(format!("cannot preserve annotation layers: {error}")))?;
    match dictionary.value() {
        Object::Null => Ok(Dict::new()),
        Object::Dict(dict) => {
            let Some(value) = dict.get(b"Properties") else { return Ok(Dict::new()) };
            match follow(doc, value)?.value() {
                Object::Null => Ok(Dict::new()),
                Object::Dict(properties) => Ok(properties.clone()),
                _ => Err(invalid("Properties")),
            }
        }
        _ => Err(invalid("Resources")),
    }
}

fn counterrotate(m: Matrix, [x, _, _, y]: [f64; 4], rotation: i64) -> Matrix {
    let mut turn = match rotation {
        90 => Matrix([0.0, 1.0, -1.0, 0.0, 0.0, 0.0]),
        180 => Matrix([-1.0, 0.0, 0.0, -1.0, 0.0, 0.0]),
        270 => Matrix([0.0, -1.0, 1.0, 0.0, 0.0, 0.0]),
        _ => return m,
    };
    let [a, b, c, d, ..] = turn.0;
    turn.0[4] = x - (a * x + c * y);
    turn.0[5] = y - (b * x + d * y);
    m.then(&turn)
}

struct Mark {
    form: ObjRef,
    pose: Matrix,
    layer: Option<Layer>,
    promote: bool,
}

fn markings(doc: &Document, page: &baya_pdf_model::Page, content: Content, index: usize) -> Result<Vec<Mark>, PrintError> {
    let mut result = Vec::new();
    let array = page.dict.get(b"Annots").map(|value| doc.resolve(value));
    for raw in array.as_ref().and_then(|array| array.as_array()).into_iter().flatten() {
        let object = doc.resolve(raw);
        let Some(dict) = object.as_dict().filter(|dict| prints(doc, dict, content)) else { continue };
        let Some([l, b, r, t]) = dict.get(b"Rect").and_then(|rect| numbers::<4>(doc, rect)) else { continue };
        let rect = [l.min(r), b.min(t), l.max(r), b.max(t)];
        let Some(form) = appearance(doc, dict) else { continue };
        let program = doc.get(form);
        let Object::Stream(stream) = program.as_ref() else { continue };
        let Some(mut pose) = appearance_matrix(doc, &stream.dict, rect) else { continue };
        let fixed = flags(doc, dict) & 16 != 0 || dict.get(b"Subtype").is_some_and(|value| doc.resolve(value).as_name() == Some(b"Text"));
        if fixed {
            pose = counterrotate(pose, rect, page.rotation(doc));
            if pose.0.iter().any(|value| !value.is_finite()) {
                return Err(PrintError::Invalid(format!("page {} has a non-finite NoRotate annotation placement", index + 1)));
            }
        }
        if pose.0.iter().any(|value| !value.is_finite()) {
            continue;
        }
        result.push(Mark { form, pose, promote: !stream.dict.contains(b"Subtype"), layer: membership(doc, dict)? });
    }
    Ok(result)
}

fn resource_name(dict: &Dict, prefix: &str, next: &mut usize) -> Result<String, PrintError> {
    loop {
        let label = format!("{prefix}{next}");
        *next = next.checked_add(1).ok_or_else(|| PrintError::Invalid("too many print resources".into()))?;
        if !dict.contains(label.as_bytes()) {
            return Ok(label);
        }
    }
}

fn pdf_numbers(bytes: &mut Vec<u8>, numbers: &[f64]) {
    for &number in numbers {
        serialize(&Object::Real(number), bytes);
        bytes.push(b' ');
    }
}

fn real_array(points: &[f64]) -> Object {
    Object::Array(points.iter().copied().map(Object::Real).collect())
}

pub(crate) fn page_form(
    doc: &mut Document,
    pages: &[baya_pdf_model::Page],
    index: usize,
    content: Content,
    promoted: &mut HashMap<ObjRef, ObjRef>,
) -> Result<ObjRef, PrintError> {
    let page = pages.get(index).ok_or_else(|| PrintError::Invalid(format!("there is no page {}", index.saturating_add(1))))?;
    let resource = page.dict.get(b"Resources");
    let marks = markings(doc, page, content, index)?;
    let mut layers = if marks.iter().any(|mark| mark.layer.is_some()) { Some(properties(doc, resource)?) } else { None };
    let mut body = Vec::new();
    if content != Content::FormFieldsOnly {
        let mut bytes = decoded_contents(doc, &page.dict, &mut DecodeBudget::page())
            .ok_or_else(|| PrintError::Invalid(format!("page {} has more content than can be printed", index + 1)))?;
        if !bytes.is_empty() {
            body.extend_from_slice(b"q\n");
            body.append(&mut bytes);
            body.extend_from_slice(b"\nQ\n");
        }
    }
    let resources = if marks.is_empty() {
        resource.filter(|value| doc.resolve(value).as_dict().is_some()).cloned().unwrap_or_else(|| Object::Dict(Dict::new()))
    } else {
        let mut resources = resource.and_then(|value| follow(doc, value).ok()).and_then(|value| value.value().as_dict().cloned()).unwrap_or_default();
        let mut objects = resources.get(b"XObject").and_then(|raw| doc.resolve(raw).as_dict().cloned()).unwrap_or_default();
        let (mut objects_index, mut layers_index) = (0, 0);
        for mark in marks {
            let protect = mark.layer.is_some();
            if let (Some(layer), Some(properties)) = (mark.layer, layers.as_mut()) {
                let id = match layer {
                    Layer::Indirect(id) => id,
                    Layer::Direct(dict) => doc.add(dict),
                };
                let key = resource_name(properties, "PCPrOC", &mut layers_index)?;
                let _ = writeln!(body, "/OC /{key} BDC");
                properties.set(key.into_bytes(), Object::Ref(id));
            }
            let id = if mark.promote {
                *promoted.entry(mark.form).or_insert_with(|| {
                    let program = doc.get(mark.form);
                    if let Object::Stream(program) = program.as_ref() {
                        let mut copy = program.clone();
                        copy.dict.set(b"Subtype".to_vec(), Object::name("Form"));
                        doc.add(copy)
                    } else {
                        mark.form
                    }
                })
            } else {
                mark.form
            };
            let name = resource_name(&objects, "PCPrA", &mut objects_index)?;
            body.extend_from_slice(b"q ");
            pdf_numbers(&mut body, &mark.pose.0);
            let _ = writeln!(body, "cm /{name} Do Q");
            if protect {
                body.extend_from_slice(b"EMC\n");
            }
            objects.set(name.into_bytes(), Object::Ref(id));
        }
        resources.set(b"XObject".to_vec(), Object::Dict(objects));
        if let Some(layers) = layers {
            resources.set(b"Properties".to_vec(), Object::Dict(layers));
        }
        Object::Dict(resources)
    };
    let mut form: Dict = [
        (b"Type".to_vec(), Object::name("XObject")),
        (b"Subtype".to_vec(), Object::name("Form")),
        (b"BBox".to_vec(), real_array(&page.crop(doc))),
        (b"Resources".to_vec(), resources),
    ]
    .into_iter()
    .collect();
    if let Some(group) = page.dict.get(b"Group") {
        form.set(b"Group".to_vec(), group.clone());
    }
    Ok(doc.add(Stream::flate(form, &body)))
}

#[cfg(test)]
thread_local! {
    pub(crate) static PAGES_LISTED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn decorations(bytes: &mut Vec<u8>, sheet: &Sheet) {
    if sheet.borders.is_empty() && sheet.lines.is_empty() {
        return;
    }
    bytes.extend_from_slice(b"q 0 G 0.5 w\n");
    fn rounded(bytes: &mut Vec<u8>, input: &[f64]) {
        for &value in input {
            let temp = format!("{value:.4}");
            let text = temp.trim_end_matches('0').trim_end_matches('.');
            let text = if text == "-0" { "0" } else { text };
            bytes.extend_from_slice(text.as_bytes());
            bytes.push(b' ');
        }
    }
    for &[l, b, r, t] in &sheet.borders {
        rounded(bytes, &[l, b, r - l, t - b]);
        bytes.extend_from_slice(b"re S\n");
    }
    for &[x, y, a, b] in &sheet.lines {
        rounded(bytes, &[x, y]);
        bytes.extend_from_slice(b"m ");
        rounded(bytes, &[a, b]);
        bytes.extend_from_slice(b"l S\n");
    }
    bytes.extend_from_slice(b"Q\n");
}

/// Emit a new catalog and sheet tree. The caller enforces printing permission.
pub fn impose(source: &Document, settings: &Settings) -> Result<Vec<u8>, PrintError> {
    let pages = baya_pdf_model::pages(source);
    #[cfg(test)]
    PAGES_LISTED.with(|counter| counter.set(counter.get() + pages.len()));
    let size: Vec<_> = pages.iter().map(|page| page.display_size(source)).collect();
    let plan = layout(&size, settings)?;
    let mut output = source.clone();
    let mut rendered = HashMap::new();
    let mut promoted = HashMap::new();
    let tree = output.add(Object::Null);
    let mut leafs = Vec::with_capacity(plan.len());

    for sheet in &plan {
        let mut code = Vec::new();
        let mut named = Dict::new();
        for (cell, placement) in sheet.placed.iter().enumerate() {
            let (form, view) = match rendered.entry(placement.page) {
                std::collections::hash_map::Entry::Occupied(cached) => *cached.get(),
                std::collections::hash_map::Entry::Vacant(slot) => {
                    let form = page_form(&mut output, &pages, placement.page, settings.content, &mut promoted)?;
                    let view = Matrix(pages[placement.page].view_matrix(source)).invert().unwrap_or_default();
                    *slot.insert((form, view))
                }
            };
            let label = format!("P{cell}");
            named.set(label.as_bytes().to_vec(), Object::Ref(form));
            code.extend_from_slice(b"q ");
            pdf_numbers(&mut code, &placement.matrix.0);
            code.extend_from_slice(b"cm ");
            let [l, b, r, t] = placement.clip;
            pdf_numbers(&mut code, &[l, b, r - l, t - b]);
            code.extend_from_slice(b"re W n ");
            pdf_numbers(&mut code, &view.0);
            let _ = writeln!(code, "cm /{label} Do Q");
        }
        decorations(&mut code, sheet);
        let contents = output.add(Stream::flate(Dict::new(), &code));
        let resources = [(b"XObject".to_vec(), Object::Dict(named))].into_iter().collect();
        let leaf: Dict = [
            (b"Type".to_vec(), Object::name("Page")),
            (b"Parent".to_vec(), Object::Ref(tree)),
            (b"MediaBox".to_vec(), real_array(&[0.0, 0.0, sheet.size.0, sheet.size.1])),
            (b"Resources".to_vec(), Object::Dict(resources)),
            (b"Contents".to_vec(), Object::Ref(contents)),
        ]
        .into_iter()
        .collect();
        leafs.push(Object::Ref(output.add(leaf)));
    }
    let branches =
        [(b"Type".to_vec(), Object::name("Pages")), (b"Count".to_vec(), Object::Int(leafs.len() as i64)), (b"Kids".to_vec(), Object::Array(leafs))]
            .into_iter()
            .collect();
    output.set(tree, Object::Dict(branches));
    let mut catalog: Dict = [(b"Type".to_vec(), Object::name("Catalog")), (b"Pages".to_vec(), Object::Ref(tree))].into_iter().collect();
    if let Some(layers) = source.root().and_then(|root| source.get(root).as_dict().and_then(|dict| dict.get(b"OCProperties").cloned())) {
        catalog.set(b"OCProperties".to_vec(), layers);
    }
    let root = output.add(catalog);
    output.trailer_mut().set(b"Root".to_vec(), Object::Ref(root));
    output.trailer_mut().remove(b"Info");
    if output.trailer().contains(b"Encrypt") {
        output.remove_encryption();
    }
    Ok(write_full(&output, &SaveOptions::default())?)
}

pub fn sheet_pages(sheets: &[Sheet]) -> Vec<Vec<usize>> {
    sheets.iter().map(|sheet| sheet.placed.iter().map(|item| item.page).collect()).collect()
}
