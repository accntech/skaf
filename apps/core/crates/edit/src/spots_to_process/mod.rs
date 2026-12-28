//! Convert spot inks to process colours, for a press without a plate for them. A `Separation`
//! or `DeviceN` space naming the chosen spot inks, whose alternate is `DeviceCMYK`, is replaced
//! wherever it is used by `DeviceCMYK`, with each colour computed by the space's tint transform
//! (ISO 32000-1 §8.6.6.4, §8.6.6.5): the same CMYK the page shows on screen, now printed on the
//! process plates.
//!
//! What is rewritten: `cs`/`CS` and `sc`/`scn`/`SC`/`SCN` in page content, forms, tiling
//! patterns and annotation appearances (as `k`/`K`; `cs` gives the space's initial colour, every
//! tint 1.0, §8.6.6.4); images (as 8-bit `DeviceCMYK`, through their `/Decode`); `Indexed`
//! spaces over a converted space (their lookup table, §8.6.6.3); and axial and radial shadings
//! (sampled at [`SHADING_SEGMENTS`] + 1 points and joined linearly).
//!
//! The space's own array is never rewritten, so anything not reached here (a Type 3 glyph, a
//! soft mask, a refused object) still draws correctly, with the spot.
//!
//! Refused, and listed in [`SpotsConverted::refused`]: a space whose alternate is not
//! `DeviceCMYK` (that is a colour conversion), a `DeviceN` that also names a spot not chosen, a
//! tint transform that can't be read or doesn't map the space's tints to 4 values, an uncoloured
//! pattern or inline image painting in the space, other shading types, images whose data isn't
//! decoded here (picture codecs) or that carry a colour-key mask or a soft mask with a matte, and
//! short lookup tables.
//!
//! Overprint: an overprinted spot paint left the process plates alone. As `DeviceCMYK` it
//! replaces them where its components are nonzero, and under overprint mode 0 (and always for
//! images and shadings, §8.6.7) where they are zero too. So every stream that paints a converted
//! colour with overprint on is listed in [`SpotsConverted::overprint_changed`], in either mode.

mod content;
mod reach;
mod samples;
mod tint;
mod units;

use std::collections::{BTreeMap, BTreeSet, HashMap};

use craft_pdf::cos::{Dict, Document, ObjRef, Object};

use crate::EditError;
use tint::Func;

pub use samples::SHADING_SEGMENTS;

/// Nesting followed inside one object.
const MAX_NESTING: usize = 24;
/// The most colorants one `DeviceN` space may name (ISO 32000-1 Annex C).
const MAX_COLORANTS: usize = 32;
/// Refusals listed; past it they are counted in a note.
const MAX_REFUSALS: usize = 256;
/// The longest name a PDF reader has to accept (ISO 32000-1 Annex C).
const MAX_INK_NAME: usize = 127;
/// Inks one call may name.
const MAX_INKS: usize = 256;
/// The colorants that are not spots.
const NOT_SPOTS: [&[u8]; 6] = [b"Cyan", b"Magenta", b"Yellow", b"Black", b"All", b"None"];

/// Something that could not be converted, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpotRefusal {
    /// The ink, as text (empty when the refusal concerns a whole stream).
    pub ink: String,
    /// The object it was found in, when known.
    pub object: Option<ObjRef>,
    pub reason: String,
}

/// What [`convert_spots_to_process`] changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SpotsConverted {
    /// Distinct colour spaces something was converted out of.
    pub spaces: usize,
    /// Colour operators rewritten.
    pub paints: usize,
    pub images: usize,
    /// `Indexed` lookup tables rewritten.
    pub lookups: usize,
    pub shadings: usize,
    /// Objects rewritten.
    pub objects: usize,
    pub refused: Vec<SpotRefusal>,
    /// Streams that paint a converted colour with overprint on, whose result on the process
    /// plates is now different.
    pub overprint_changed: Vec<ObjRef>,
    /// What else the caller should be told.
    pub notes: Vec<String>,
}

impl SpotsConverted {
    /// Colours converted, of every kind.
    #[must_use]
    pub fn converted(&self) -> usize {
        self.paints + self.images + self.lookups + self.shadings
    }

    fn refuse(&mut self, object: Option<ObjRef>, ink: &[u8], reason: String) {
        let label = ink_text(ink);
        if self.refused.iter().any(|r| r.object == object && r.reason == reason && r.ink == label) {
            return;
        }
        match self.refused.len().cmp(&MAX_REFUSALS) {
            std::cmp::Ordering::Less => self.refused.push(SpotRefusal { object, ink: label, reason }),
            std::cmp::Ordering::Equal => self.disclose(format!("More than {MAX_REFUSALS} things could not be converted; only the first are listed.")),
            std::cmp::Ordering::Greater => {}
        }
    }

    fn disclose(&mut self, note: String) {
        if !self.notes.contains(&note) {
            self.notes.push(note);
        }
    }

    fn overprinted(&mut self, at: ObjRef) {
        if !self.overprint_changed.contains(&at) {
            self.overprint_changed.push(at);
        }
    }
}

/// An ink name as text: its UTF-8 as is, and `#XX` for `#`, a space or control byte, and any byte
/// that isn't UTF-8.
fn ink_text(name: &[u8]) -> String {
    use std::fmt::Write;
    let mut text = String::with_capacity(name.len());
    for part in name.utf8_chunks() {
        for ch in part.valid().chars() {
            if ch.is_control() || ch.is_ascii_whitespace() || ch == '#' {
                for byte in ch.encode_utf8(&mut [0; 4]).bytes() {
                    let _ = write!(text, "#{byte:02X}");
                }
            } else {
                text.push(ch);
            }
        }
        for byte in part.invalid() {
            let _ = write!(text, "#{byte:02X}");
        }
    }
    text
}

/// The bytes of an ink name given as text, with `#XX` for a byte; `None` when a `#` isn't
/// followed by two hex digits.
fn ink_bytes(name: &str) -> Option<Vec<u8>> {
    crate::rename_ink::ink_name_bytes(name)
}

/// Why the ink names `inks` can't be converted, or `None` when they can. Names are UTF-8 text
/// with `#` and two hex digits for any other byte and for `#` itself, as in a PDF name.
#[must_use]
pub fn spot_selection_refusal(inks: &[String]) -> Option<String> {
    selection_names(inks).err()
}

fn selection_names(inks: &[String]) -> Result<Vec<Vec<u8>>, String> {
    if inks.len() > MAX_INKS {
        return Err(format!("at most {MAX_INKS} inks can be named at once"));
    }
    inks.iter()
        .map(|ink| {
            let bytes = ink_bytes(ink).ok_or("a # in an ink name must be followed by two hex digits")?;
            if !(1..=MAX_INK_NAME).contains(&bytes.len()) {
                return Err(format!("an ink name is 1 to {MAX_INK_NAME} bytes"));
            }
            if !is_spot(&bytes) {
                return Err(format!("{ink} is not a spot ink"));
            }
            Ok(bytes)
        })
        .collect()
}

/// Which spot inks convert: every one, or those named.
enum Selection {
    All,
    Only(BTreeSet<Vec<u8>>),
}

impl Selection {
    fn selects(&self, name: &[u8]) -> bool {
        match self {
            Selection::All => true,
            Selection::Only(names) => names.contains(name),
        }
    }
}

/// A `Separation` or `DeviceN` space, read.
struct InkSpace<'a> {
    names: Vec<Vec<u8>>,
    alternate: &'a Object,
    tint: &'a Object,
    capped: bool,
}

fn ink_space<'a>(doc: &Document, items: &'a [Object]) -> Option<InkSpace<'a>> {
    let [family, channels, alternate, tint, ..] = items else {
        return None;
    };
    let channels = doc.resolve(channels);
    let (names, capped) = match doc.resolve(family).as_name()? {
        b"Separation" => (vec![channels.as_name()?.into()], false),
        b"DeviceN" => {
            let names = channels.as_array()?;
            (names.iter().take(MAX_COLORANTS).filter_map(|v| doc.resolve(v).as_name().map(Vec::from)).collect(), names.len() > MAX_COLORANTS)
        }
        _ => return None,
    };
    Some(InkSpace { names, alternate, tint, capped })
}

fn is_spot(name: &[u8]) -> bool {
    !NOT_SPOTS.contains(&name)
}

/// How one convertible space maps its tints to CMYK.
struct Conversion {
    n: usize,
    tint: Func,
    inks: Vec<Vec<u8>>,
}

impl Conversion {
    /// CMYK for `tints`, each clamped to 0..1; `None` for the wrong number of tints.
    fn cmyk(&self, tints: &[f64]) -> Option<[f64; 4]> {
        if self.n != tints.len() {
            return None;
        }
        let evaluated = self.tint.eval(tints)?;
        let mut colour = [0.; 4];
        for (channel, value) in colour.iter_mut().zip(evaluated) {
            if value.is_finite() {
                *channel = value.clamp(0., 1.);
            }
        }
        Some(colour)
    }

    /// CMYK for the space's initial colour, every tint 1.0 (§8.6.6.4).
    fn initial(&self) -> Option<[f64; 4]> {
        self.cmyk([1.; MAX_COLORANTS].get(..self.n)?)
    }

    fn ink(&self) -> &[u8] {
        self.inks.first().map_or(b"".as_slice(), Vec::as_slice)
    }
}

/// Which spaces convert, decided once per distinct space.
struct Spaces<'d> {
    doc: &'d Document,
    selection: Selection,
    memo: HashMap<Vec<u8>, Option<usize>>,
    conversions: Vec<Conversion>,
    /// Every ink some space names, for telling the caller about names none defines.
    defined: BTreeSet<Vec<u8>>,
    /// The images and shadings converted.
    done: BTreeSet<Painted>,
    /// The conversions something was converted with: what [`SpotsConverted::spaces`] counts.
    used: BTreeSet<usize>,
}

/// An image or shading a stream paints with overprint on: its overprint changes only once it is
/// converted. A shading is known by its dictionary's bytes, since it may be a direct object.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Painted {
    Image(ObjRef),
    Shading(Vec<u8>),
}

/// How a shading dictionary is known in [`Painted::Shading`].
fn shading_key(d: &Dict) -> Vec<u8> {
    let mut key = Vec::new();
    craft_pdf::cos::serialize(&Object::Dict(d.clone()), &mut key);
    key
}

impl<'d> Spaces<'d> {
    /// The conversion for colour space `cs`, or `None` when it is not a chosen space or can't be
    /// converted (the refusal recorded once).
    fn lookup(&mut self, cs: &Object, at: Option<ObjRef>, report: &mut SpotsConverted) -> Option<usize> {
        let source = self.doc.resolve(cs);
        let items = source.as_array()?;
        let mut key = Vec::new();
        craft_pdf::cos::serialize(&source, &mut key);
        if let Some(id) = self.memo.get(&key) {
            return *id;
        }
        let decision = ink_space(self.doc, items).and_then(|space| {
            self.defined.extend(space.names.iter().cloned());
            self.decide(space, cs.as_ref().or(at), report)
        });
        let id = decision.map(|conversion| {
            let id = self.conversions.len();
            self.conversions.push(conversion);
            id
        });
        self.memo.insert(key, id);
        id
    }

    fn decide(&self, space: InkSpace<'_>, at: Option<ObjRef>, report: &mut SpotsConverted) -> Option<Conversion> {
        let InkSpace { names, alternate, tint, capped } = space;
        let n = names.len();
        let inks: Vec<_> = names.into_iter().filter(|name| is_spot(name)).collect();
        let chosen = inks.iter().find(|name| self.selection.selects(name))?;
        let evaluate = || -> Result<Func, String> {
            if let Some(missing) = inks.iter().find(|name| !self.selection.selects(name)) {
                return Err(format!("its colour space also names the spot ink {}, which was not chosen", ink_text(missing)));
            }
            if capped {
                return Err(format!("its DeviceN space names more than {MAX_COLORANTS} colorants"));
            }
            if self.doc.resolve(alternate).as_name() != Some(b"DeviceCMYK") {
                return Err("its alternate space is not DeviceCMYK, so converting it would be a colour conversion".into());
            }
            let transform = Func::load(self.doc, tint).map_err(|e| format!("its tint transform cannot be read: {e}"))?;
            let outputs = transform.eval(&[1.; MAX_COLORANTS][..n]).map_or(0, |x| x.len());
            let inputs = transform.inputs();
            if inputs != n || outputs != 4 {
                return Err(format!("its tint transform takes {inputs} and gives {outputs} values, not {n} and 4"));
            }
            Ok(transform)
        };
        match evaluate() {
            Ok(tint) => Some(Conversion { n, tint, inks }),
            Err(why) => {
                report.refuse(at, chosen, why);
                None
            }
        }
    }
}

/// Objects rewritten so far, over the document's own.
struct Work {
    objects: BTreeMap<ObjRef, Object>,
}

/// Convert the spot inks `inks` (every spot ink when empty) to process colours throughout the
/// document; see the module doc. Nothing named is not an error: the counts are zero.
///
/// # Errors
///
/// [`EditError::Invalid`] when [`spot_selection_refusal`] refuses the names.
pub fn convert_spots_to_process(doc: &mut Document, inks: &[String]) -> Result<SpotsConverted, EditError> {
    let names = selection_names(inks).map_err(EditError::Invalid)?;
    let selection = if names.is_empty() { Selection::All } else { Selection::Only(names.iter().cloned().collect()) };
    let mut spaces = Spaces {
        doc,
        selection,
        memo: HashMap::new(),
        conversions: Vec::new(),
        defined: BTreeSet::new(),
        done: BTreeSet::new(),
        used: BTreeSet::new(),
    };
    let mut staged = Work { objects: BTreeMap::new() };
    let mut report = SpotsConverted::default();
    let marks = content::rewrite_pages(&mut spaces, &mut staged, &mut report);
    convert_objects(&mut spaces, &mut staged, &mut report);
    for id in marks.converted(&spaces.done) {
        report.overprinted(id);
    }
    for name in names {
        if !spaces.defined.contains(&name) {
            report.disclose(format!("No colour space names the ink {}.", ink_text(&name)));
        }
    }
    if report.shadings != 0 {
        report.disclose(format!("Converted shadings are sampled at {} points and joined linearly.", SHADING_SEGMENTS + 1));
    }
    report.spaces = spaces.used.len();
    report.objects = staged.objects.len();
    for (id, value) in staged.objects {
        doc.set_existing(id, value)?;
    }
    Ok(report)
}

/// Images, `Indexed` spaces and shadings, in every object of the document.
fn convert_objects(spaces: &mut Spaces<'_>, work: &mut Work, report: &mut SpotsConverted) {
    for (id, original) in spaces.doc.scan_objects_checked() {
        let Ok(value) = original else {
            report.disclose("An object of the file could not be read; anything in it was not converted.".into());
            continue;
        };
        let current = work.objects.get(&id).unwrap_or(&value);
        if let Object::Stream(stream) = current
            && stream.dict.name(b"Subtype") == Some(b"Image")
            && let Some(image) = samples::image(spaces, id, stream, report)
        {
            spaces.done.insert(Painted::Image(id));
            work.objects.insert(id, Object::Stream(image));
            report.images += 1;
        } else if matches!(current, Object::Array(_) | Object::Dict(_) | Object::Stream(_)) {
            let mut next = current.clone();
            if objects(spaces, &mut next, Some(id), 0, report) {
                work.objects.insert(id, next);
            }
        }
    }
}

/// Rewrite `Indexed` spaces and shadings inside `obj`; true when it changed.
fn objects(spaces: &mut Spaces<'_>, obj: &mut Object, at: Option<ObjRef>, depth: usize, report: &mut SpotsConverted) -> bool {
    if depth > MAX_NESTING {
        return false;
    }
    if let Object::Array(children) = obj {
        if let Some(space) = ink_space(spaces.doc, children) {
            spaces.defined.extend(space.names);
        }
        if let Some(palette) = samples::indexed(spaces, children, at, report) {
            report.lookups += 1;
            spaces.done.extend(at.map(Painted::Image));
            *obj = palette;
            return true;
        }
        return children.iter_mut().fold(false, |changed, v| objects(spaces, v, at, depth + 1, report) | changed);
    }
    obj.as_dict_mut().is_some_and(|d| entries(spaces, d, at, depth, report))
}

fn entries(spaces: &mut Spaces<'_>, d: &mut Dict, at: Option<ObjRef>, depth: usize, report: &mut SpotsConverted) -> bool {
    let changed_shade = d.contains(b"ShadingType").then(|| shading_key(d)).filter(|_| samples::shading(spaces, d, at, report));
    if let Some(key) = changed_shade {
        spaces.done.insert(Painted::Shading(key));
        report.shadings += 1;
        return true;
    }
    let keys: Vec<_> =
        d.iter().filter(|(_, v)| matches!(v, Object::Array(_) | Object::Dict(_) | Object::Stream(_))).map(|(k, _)| k.clone()).collect();
    keys.into_iter().fold(false, |changed, key| d.get_mut(&key).is_some_and(|v| objects(spaces, v, at, depth + 1, report)) | changed)
}

/// `/DeviceCMYK`.
fn device_cmyk() -> Object {
    Object::Name(b"DeviceCMYK".to_vec())
}

/// `v` rounded to 4 decimals.
fn real(v: f64) -> Object {
    Object::Real((v * 10_000.0).round() / 10_000.0)
}
