//! 3D annotations (ISO 32000-2 §13.6.2): a U3D or PRC model shown in a rectangle on a page,
//! with a poster (`/AP /N`) for printing, for readers without 3D, and until it is activated.

use super::create::{finite, normalize, num_array};
use super::lookup::{annots, page_ref, read_value, set_annots};
use super::types::{FLAG_PRINT, Meta};
use super::{AnnotError, Dict, Document, ObjRef, Object, PdfString, Stream, appearance, n};
use std::fmt::Write;

/// The largest model accepted, in bytes: well past real U3D/PRC files, and bounded because the
/// model is held and compressed in memory.
pub const MAX_MODEL_BYTES: usize = 256 << 20;

/// What the poster says when there is no picture.
const PLACEHOLDER_LABEL: &str = "3D model";

/// A 3D stream's data format (§13.6.3): ECMA-363 U3D or ISO 14739-1 PRC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelFormat {
    U3d,
    Prc,
}

impl ModelFormat {
    /// The format a model file's first bytes declare: U3D files start `U3D\0` (ECMA-363 file
    /// header block type), PRC files start `PRC`.
    ///
    /// # Errors
    ///
    /// [`AnnotError::NotAModel`] for anything else.
    pub fn detect(bytes: &[u8]) -> Result<Self, AnnotError> {
        match bytes {
            [b'U', b'3', b'D', 0, ..] => Ok(Self::U3d),
            [b'P', b'R', b'C', ..] => Ok(Self::Prc),
            _ => Err(AnnotError::NotAModel),
        }
    }

    /// The 3D stream's `/Subtype`.
    pub fn subtype(self) -> &'static str {
        match self {
            Self::U3d => "U3D",
            Self::Prc => "PRC",
        }
    }

    /// The PDF version a document holding it needs (§13.6): a 3D annotation is 1.6, a PRC stream
    /// 1.7 under Adobe's extension, declared by [`add_3d_model`] (PDF 2.0 takes PRC as standard).
    pub fn version(self) -> &'static str {
        match self {
            Self::U3d => "1.6",
            Self::Prc => "1.7",
        }
    }
}

/// When a reader turns the poster into the live model (§13.6.2, the activation dictionary's
/// `/A`). The standard's default is [`Self::Click`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Activation {
    /// `/XA`: when the user clicks it; it prints as its poster.
    #[default]
    Click,
    /// `/PO`: when the page opens.
    PageOpen,
    /// `/PV`: when the page becomes visible.
    PageVisible,
}

impl Activation {
    /// Every activation, with the word a tool argument names it by.
    pub const ALL: [(Self, &'static str); 3] = [(Self::Click, "click"), (Self::PageOpen, "page_open"), (Self::PageVisible, "page_visible")];

    /// The `/A` name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Click => "XA",
            Self::PageOpen => "PO",
            Self::PageVisible => "PV",
        }
    }
}

/// A picture already in the document (an image XObject, or a form XObject whose `/Matrix` maps it
/// to `size` points) drawn into `at`, a box inside the annotation's rectangle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PosterPicture {
    pub xobject: ObjRef,
    pub image: bool,
    pub size: (f64, f64),
    pub at: [f64; 4],
}

/// A 3D model to add on `page` (0-based) in `rect` (user space).
#[derive(Clone, Debug, PartialEq)]
pub struct NewModel3d<'a> {
    pub page: usize,
    pub rect: [f64; 4],
    pub model: &'a [u8],
    pub activation: Activation,
    /// The poster's picture; `None` draws a labelled frame.
    pub poster: Option<PosterPicture>,
    /// `/Contents`: the annotation's alternate description (§12.5.2).
    pub contents: &'a str,
}

/// Check a model before anything is added: its size and its format.
///
/// # Errors
///
/// [`AnnotError::ModelTooLarge`] past [`MAX_MODEL_BYTES`], else as [`ModelFormat::detect`].
pub fn check_model(model: &[u8]) -> Result<ModelFormat, AnnotError> {
    check_model_size(model, MAX_MODEL_BYTES)?;
    ModelFormat::detect(model)
}

fn check_model_size(model: &[u8], max: usize) -> Result<(), AnnotError> {
    if model.len() > max {
        return Err(AnnotError::ModelTooLarge { size: model.len(), max });
    }
    Ok(())
}

/// Add a 3D annotation: the model in a Flate-compressed 3D stream referenced from `/3DD` (so the
/// annotation has its own instance, §13.6.2), `/3DA` stating only `/A`, and the poster as `/AP /N`.
/// No view (`/3DV`, `/VA`) is written: readers open on the model's own default view. A document
/// older than [`ModelFormat::version`] is raised to it. Returns its index in the page's `/Annots`.
///
/// # Errors
///
/// As [`check_model`]; [`AnnotError::NoSuchPage`]; [`AnnotError::Invalid`] for a rectangle with no
/// area or a poster box outside it.
pub fn add_3d_model(doc: &mut Document, new: &NewModel3d<'_>, meta: &Meta) -> Result<usize, AnnotError> {
    let format = check_model(new.model)?;
    let page = page_ref(doc, new.page)?;
    let rect = normalize(new.rect);
    if !finite(&new.rect) || rect[2] - rect[0] < 1.0 || rect[3] - rect[1] < 1.0 {
        return Err(AnnotError::Invalid("invalid rectangle for the 3D model (each side at least 1 pt)".into()));
    }
    let poster = match &new.poster {
        Some(p) => picture_poster(rect, p)?,
        None => placeholder_poster(rect),
    };
    let catalog = model_catalog(doc, format);
    let model = Stream::flate(dict([(b"Type".as_slice(), Object::name("3D")), (b"Subtype", Object::name(format.subtype()))]), new.model);
    let mut list = annots(doc, page);
    let index = list.len();
    let model = doc.add(Object::Stream(model));
    let poster = doc.add(Object::Stream(poster));
    let annotation = annotation_dict(new, rect, page, model, poster, meta);
    list.push(Object::Ref(doc.add(Object::Dict(annotation))));
    set_annots(doc, page, list)?;
    if let Some((reference, catalog)) = catalog {
        doc.set(reference, Object::Dict(catalog));
    }
    Ok(index)
}

fn model_catalog(doc: &Document, format: ModelFormat) -> Option<(ObjRef, Dict)> {
    fn version(bytes: &[u8]) -> Option<(u16, u16)> {
        let (major, minor) = std::str::from_utf8(bytes).ok()?.split_once('.')?;
        Some((major.parse().ok()?, minor.parse().ok()?))
    }
    let root = doc.root()?;
    let object = doc.get(root);
    let catalog = object.as_dict()?;
    let advertised = catalog.get(b"Version").and_then(|value| read_value(doc, value, |value| version(value.as_name()?)));
    let effective = advertised.max(version(doc.version().as_bytes())).unwrap_or_default();
    let minimum = match format {
        ModelFormat::U3d => (1, 6),
        ModelFormat::Prc => (1, 7),
    };
    let extensions = (format == ModelFormat::Prc && effective < (2, 0)).then(|| prc_extension(doc, catalog)).flatten();
    if effective >= minimum && extensions.is_none() {
        return None;
    }
    let mut catalog = catalog.clone();
    if effective < minimum {
        catalog.set(b"Version".to_vec(), Object::name(format.version()));
    }
    if let Some(extensions) = extensions {
        catalog.set(b"Extensions".to_vec(), Object::Dict(extensions));
    }
    Some((root, catalog))
}

fn prc_extension(doc: &Document, catalog: &Dict) -> Option<Dict> {
    let read_dict = |value: Option<&Object>| match value {
        Some(value) => read_value(doc, value, |value| value.as_dict().cloned()),
        None => Some(Dict::new()),
    };
    let mut extensions = read_dict(catalog.get(b"Extensions"))?;
    let mut adobe = read_dict(extensions.get(b"ADBE"))?;
    if adobe.get(b"ExtensionLevel").and_then(|value| read_value(doc, value, Object::as_int)).is_some_and(|level| level >= 1) {
        return None;
    }
    adobe.set(b"BaseVersion".to_vec(), Object::name("1.7"));
    adobe.set(b"ExtensionLevel".to_vec(), Object::Int(1));
    extensions.set(b"ADBE".to_vec(), Object::Dict(adobe));
    Some(extensions)
}

fn dict<const N: usize>(entries: [(&[u8], Object); N]) -> Dict {
    entries.into_iter().map(|(key, value)| (key.to_vec(), value)).collect()
}

fn annotation_dict(new: &NewModel3d<'_>, rect: [f64; 4], page: ObjRef, stream: ObjRef, poster: ObjRef, meta: &Meta) -> Dict {
    let mut result = dict([
        (b"Type", Object::name("Annot")),
        (b"Subtype", Object::name("3D")),
        (b"Rect", num_array(&rect)),
        (b"P", Object::Ref(page)),
        (b"F", Object::Int(FLAG_PRINT)),
        (b"3DD", Object::Ref(stream)),
        (b"3DA", Object::Dict(dict([(b"A", Object::name(new.activation.name()))]))),
        (b"AP", Object::Dict(dict([(b"N", Object::Ref(poster))]))),
    ]);
    for (key, value) in [(b"Contents".as_slice(), new.contents), (b"NM", meta.id.as_str())] {
        if !value.is_empty() {
            result.set(key.to_vec(), PdfString::text(value));
        }
    }
    if let Some(date) = &meta.date {
        result.set(b"M".to_vec(), PdfString::literal(date.as_bytes().to_vec()));
    }
    result
}

/// The poster drawing `p` into its box, which must lie within `rect`.
fn picture_poster(rect: [f64; 4], p: &PosterPicture) -> Result<Stream, AnnotError> {
    let at = normalize(p.at);
    // A box fitted to `rect` in floating point can end a few ulps outside it: allow that, then clamp.
    let slack = rect.iter().fold(1.0_f64, |m, v| m.max(v.abs())) * 1e-9;
    let near = finite(&p.at) && at[0] >= rect[0] - slack && at[1] >= rect[1] - slack && at[2] <= rect[2] + slack && at[3] <= rect[3] + slack;
    let at = [at[0].max(rect[0]), at[1].max(rect[1]), at[2].min(rect[2]), at[3].min(rect[3])];
    if !(near && at[2] > at[0] && at[3] > at[1]) {
        return Err(AnnotError::Invalid("the poster must fit inside the 3D model's rectangle".into()));
    }
    let place = appearance::picture_place(at, p.image, Some(p.size)).ok_or_else(|| AnnotError::Invalid("the poster picture has no size".into()))?;
    let resources = dict([(b"XObject", Object::Dict(dict([(b"Pic", Object::Ref(p.xobject))])))]);
    Ok(appearance::form(rect, format!("q {place} /Pic Do Q\n").as_bytes(), resources))
}

/// A light frame with "3D model" centred in it, shrunk to fit (left out when even 2 pt won't).
fn placeholder_poster(rect: [f64; 4]) -> Stream {
    let [x0, y0, x1, y1] = rect;
    let (w, h) = (x1 - x0, y1 - y0);
    let mut c =
        format!("0.94 g {} {} {} {} re f\n0.45 G 1 w {} {} {} {} re S\n", n(x0), n(y0), n(w), n(h), n(x0 + 0.5), n(y0 + 0.5), n(w - 1.0), n(h - 1.0));
    let mut resources = Dict::new();
    let unit = appearance::text_width(PLACEHOLDER_LABEL, 1.0);
    let size = if unit > 0.0 { (w * 0.8 / unit).min(h * 0.4).min(14.0) } else { 0.0 };
    if size >= 2.0 {
        let (tx, ty) = (x0 + (w - unit * size) / 2.0, y0 + (h - size * 0.7) / 2.0);
        let _ = writeln!(c, "BT 0.3 g /Helv {} Tf {} {} Td ({PLACEHOLDER_LABEL}) Tj ET", n(size), n(tx), n(ty));
        resources.set(b"Font".to_vec(), appearance::helvetica_resource());
    }
    appearance::form(rect, c.as_bytes(), resources)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_size_is_capped() {
        assert_eq!(check_model_size(&[0; 8], 8), Ok(()));
        assert_eq!(check_model_size(&[0; 9], 8), Err(AnnotError::ModelTooLarge { size: 9, max: 8 }));
    }

    #[test]
    fn the_format_is_read_from_the_header() {
        assert_eq!(ModelFormat::detect(b"U3D\0rest"), Ok(ModelFormat::U3d));
        assert_eq!(ModelFormat::detect(b"PRC8800"), Ok(ModelFormat::Prc));
        for junk in [&b""[..], b"U3D", b"U3DX", b"PR", b"%PDF-1.7", b"prc"] {
            assert_eq!(ModelFormat::detect(junk), Err(AnnotError::NotAModel), "{junk:?}");
        }
    }

    #[test]
    fn the_placeholder_label_shrinks_to_fit_and_is_dropped_when_it_cannot() {
        let wide = String::from_utf8(placeholder_poster([0.0, 0.0, 300.0, 200.0]).decoded().unwrap().to_vec()).unwrap();
        assert!(wide.contains("/Helv 14 Tf") && wide.contains("(3D model) Tj"), "{wide}");
        let tiny = placeholder_poster([0.0, 0.0, 4.0, 4.0]);
        assert!(!String::from_utf8(tiny.decoded().unwrap().to_vec()).unwrap().contains("Tj"));
        assert!(tiny.dict.get(b"Resources").and_then(Object::as_dict).is_none_or(|r| r.get(b"Font").is_none()));
    }
}
