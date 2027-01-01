//! preflight — Standards: PDF/A (L4).
//!
//! [`verify`] checks a document against the parts of ISO 19005-2/-3 (PDF/A-2b, PDF/A-3b) that can
//! be decided from the object graph:
//!
//! - identification: XMP metadata with `pdfaid:part` and `pdfaid:conformance`, consistent with
//!   the document information dictionary;
//! - no encryption; no LZW; no external streams;
//! - an output intent (`GTS_PDFA1`) with an ICC profile when device colour is used;
//! - every font embedded;
//! - annotations: allowed types, printable, not hidden, with appearance streams;
//! - actions: none of the forbidden kinds (JavaScript, Launch, Sound, Movie, ResetForm,
//!   ImportData, Hide, SetOCGState, Rendition, Trans, GoTo3DView, and the PDF 1.2 SetState and
//!   NOP that ISO 32000-1 no longer defines); Named actions only for NextPage, PrevPage,
//!   FirstPage and LastPage (ISO 32000-1 12.6.4.11, Table 212); no additional actions on the
//!   catalog, pages, fields or widgets; `NeedAppearances` not true;
//! - images: no `Interpolate`, no `Alternates`, no OPI; no PostScript XObjects;
//! - embedded files: PDF/A-2 only allows embedded PDF/A files; PDF/A-3 needs `AFRelationship`.
//!
//! [`convert`] fixes what can be fixed without changing how pages look (XMP, the sRGB output
//! intent, forbidden actions, annotation flags, Interpolate, NeedAppearances, encryption) and
//! returns what remains. Fonts that aren't embedded can't be fixed here.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

mod actions;
mod colour;
mod conversion;
mod gstate;
mod header;
pub mod icc;
mod inks;
mod limits;
mod spot;
mod trailer;
mod transparency;
mod xmp;
mod xmp_extension;
mod xmp_types;

#[cfg(test)]
use actions::LIMIT as MAX_ACTION_CHAIN;
use actions::{chain_forbidden, is_action};
#[cfg(test)]
use colour::{DeviceColour, content_colour};
use colour::{drawing_fonts, is_content, referenced_content, uses_device_colour};
pub use conversion::convert;
use craft_pdf::cos::{Dict, Document, ObjRef, Object};
pub use inks::{Ink, InkList, MAX_INKS, inks};

/// The PDF/A part and conformance level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    A2b,
    A3b,
}

impl Level {
    pub fn part(self) -> u8 {
        2 + u8::from(self == Self::A3b)
    }

    pub fn label(self) -> &'static str {
        ["PDF/A-2b", "PDF/A-3b"][usize::from(self == Self::A3b)]
    }

    pub fn from_id(id: &str) -> Option<Level> {
        let mut signature = [0u8; 6];
        let mut length = 0;
        for byte in id.bytes().filter(|byte| !matches!(byte, b'/' | b'-' | b' ')) {
            *signature.get_mut(length)? = byte.to_ascii_lowercase();
            length += 1;
        }
        match &signature[..length] {
            b"pdfa2b" | b"a2b" | b"2b" => Some(Self::A2b),
            b"pdfa3b" | b"a3b" | b"3b" => Some(Self::A3b),
            _ => None,
        }
    }
}

/// A rule a document breaks.
///
/// [`message`](Issue::message) is the problem in English, ready to read. An interface that reads in
/// another language says it from [`pattern`](Issue::pattern) and [`value`](Issue::value) instead:
/// the pattern is wording of ours, listed in [`WORDINGS`], and the value — when there is one — is
/// the document's own name for something, a PDF keyword that reads the same in every language.
/// A wording that names more than one thing has a named hole, such as `{object}`, for each, so a
/// language can put them in its own order; [`values`](Issue::values) fills those.
/// [`Issue::said`] does that.
#[derive(Clone, Debug, PartialEq)]
pub struct Issue {
    /// The ISO 19005-2 clause.
    pub clause: &'static str,
    pub message: String,
    /// The problem as it is worded here, with `{}` or a named hole where the document's own name goes.
    pub pattern: &'static str,
    /// What goes in the pattern's `{}`: an annotation subtype, an action, a font, a page number.
    pub value: Option<String>,
    /// What goes in each of the pattern's named holes, by the hole's name (`"{object}"`, braces
    /// included).
    pub values: Vec<(&'static str, String)>,
    /// 0-based page, when the problem is on a page.
    pub page: Option<usize>,
    /// The indirect object the problem is in, when that is what locates it: a metadata stream.
    pub object: Option<ObjRef>,
    /// Whether [`convert`] can fix it.
    pub fixable: bool,
}

impl Issue {
    /// The problem as one sentence, said in the language `words` translates into.
    ///
    /// The wording is translated and the document's own name goes in afterwards, in one pass, so a
    /// font called `{}` cannot turn into anything else. With [`in_english`] this is
    /// [`message`](Issue::message).
    pub fn said(&self, words: Words) -> String {
        fill(&words(self.pattern), self.value.as_deref(), &self.values)
    }
}

/// `wording` with its holes filled: the first `{}` with `value`, and each named hole, such as
/// `{object}`, with its entry in `values`. A hole with nothing for it stays as it is written.
///
/// The values go in during one pass over the wording, so a value with braces in it is never read
/// as a hole.
fn fill(mut pattern: &str, positional: Option<&str>, named: &[(&str, String)]) -> String {
    let mut output = String::with_capacity(pattern.len());
    let mut positional = positional.into_iter();
    while let Some(start) = pattern.find('{') {
        let (literal, field) = pattern.split_at(start);
        output.push_str(literal);
        let Some(end) = field.find('}') else {
            output.push_str(field);
            return output;
        };
        let (marker, rest) = field.split_at(end + 1);
        let mut replacement = None;
        if marker == "{}" {
            replacement = positional.next();
        }
        output.push_str(replacement.or_else(|| named.iter().find_map(|(key, word)| (*key == marker).then_some(word.as_str()))).unwrap_or(marker));
        pattern = rest;
    }
    output.push_str(pattern);
    output
}

/// How an interface says one of our wordings in its own language: given the English in [`WORDINGS`],
/// the same wording in that language. [`in_english`] keeps the English.
pub type Words<'a> = &'a dyn Fn(&str) -> String;

/// The [`Words`] that translate nothing: the wording as it is written here.
pub fn in_english(wording: &str) -> String {
    wording.to_owned()
}

/// Every problem [`verify`] can report, in English, with `{}` or a named hole, such as `{object}`,
/// where the document's own name goes.
///
/// An interface that shows them in another language translates these, which is the whole reason they
/// are gathered here; `wordings_are_complete` fails if a rule says something that is not on the
/// list. What [`convert`] reports as fixed is not here: that is read by scripts, in English.
pub const WORDINGS: &[&str] = &[
    // Identification and metadata.
    "The document has no XMP metadata",
    "The metadata doesn't identify the file as {}",
    "The title in the metadata and the document information differ",
    "The XMP property {property} in metadata stream {object} should have the value type {type}",
    "The XMP property {property} in metadata stream {object}, written {written}, should have the value type {type}",
    "The XMP extension schema {schema} in metadata stream {object} has no {entry} entry",
    "The XMP extension schema {schema} in metadata stream {object} describes {item} without a {entry} entry",
    "The XMP extension schema {schema} in metadata stream {object} has an empty {entry} entry",
    "The XMP extension schema {schema} in metadata stream {object} describes {item} with an empty {entry} entry",
    "The XMP extension schema container in metadata stream {object} holds no rdf:Bag",
    "The XMP extension schema container in metadata stream {object} holds {found}, not one rdf:Bag",
    "Metadata stream {object} writes the namespace {namespace} without a prefix, not with {prefix}",
    "Metadata stream {object} writes the namespace {namespace} with the prefix {written}, not {prefix}",
    // The document as a whole.
    "The file doesn't start with a %PDF-1.0 to %PDF-1.7 header line",
    "The file header isn't followed by a comment of four bytes above 127",
    "The trailer has no file identifier (ID)",
    "The file identifier (ID) in the trailer isn't two non-empty strings",
    "The document is encrypted",
    "An integer is outside the 32-bit range",
    "A real number is outside ±3.403 × 10³⁸, or nonzero but within ±1.175 × 10⁻³⁸",
    "A CMap maps a character code to a CID above 65535",
    "A string is longer than 32767 bytes",
    "A name is longer than 127 bytes",
    "Page {} has a boundary smaller than 3 or larger than 14400 units",
    "Device colour is used, but there is no PDF/A output intent",
    "Page {} has transparency but no device-independent blending colour space or PDF/A output intent",
    "A graphics state uses the blend mode {}, which ISO 32000-1 doesn't define",
    "DeviceCMYK is used: it needs a CMYK output intent (not added automatically)",
    "DeviceCMYK is used, but the PDF/A output intent isn't a CMYK profile",
    "DeviceRGB is used, but the PDF/A output intent isn't an RGB profile",
    "Separation colour spaces named {} differ in their alternate space or tint transform",
    "The spot colour {} of a DeviceN colour space isn't in its Colorants dictionary",
    "The document has additional actions (/AA)",
    "The document has document-level JavaScript",
    "A graphics state has a transfer function (TR)",
    "A graphics state has a transfer function (TR2) other than Default",
    "A graphics state has a halftone phase (HTP)",
    "A halftone has type {}: only types 1 and 5 are allowed",
    "A halftone's HalftoneType is missing or isn't an integer",
    "A halftone has a HalftoneName",
    "A halftone has a transfer function, which only a non-primary colorant's halftone may have",
    "The halftone for the colorant {} has no transfer function",
    "A graphics state has the rendering intent {}, which isn't a standard one",
    "A graphics state has a rendering intent that isn't a name",
    "The form asks viewers to make appearances (NeedAppearances)",
    "Some content could not be read for device colour",
    // Pages, actions, annotations and fields.
    "Page {} has additional actions",
    "A {} action isn't allowed",
    "{} annotations aren't allowed",
    "A {} annotation isn't set to print, or is hidden",
    "A {} annotation has no appearance stream",
    "A {} annotation has additional actions",
    "A form field has additional actions",
    // Fonts, streams, images and embedded files.
    "The font {} isn't embedded",
    "A font isn't embedded",
    "A stream uses LZW compression",
    "A stream refers to an external file",
    "An image asks to be interpolated",
    "An image has alternates or OPI information",
    "PostScript XObjects aren't allowed",
    "Embedded files must be PDF/A files themselves (use PDF/A-3 for others)",
    "An embedded file has no AFRelationship",
];

/// What a document declares (the Standards panel).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Declared {
    /// `pdfaid:part` and `pdfaid:conformance`, e.g. (2, "B").
    pub pdfa: Option<(u8, String)>,
    pub pdfua: Option<u8>,
    /// Output intents' condition identifiers: every intent the document lists (each object
    /// once), each identifier cut to [`MAX_IDENTIFIER_BYTES`].
    pub output_intents: Vec<String>,
}

const FORBIDDEN_ACTIONS: &[&[u8]] = &[
    b"JavaScript",
    b"Launch",
    b"Sound",
    b"Movie",
    b"ResetForm",
    b"ImportData",
    b"Hide",
    b"SetOCGState",
    b"Rendition",
    b"Trans",
    b"GoTo3DView",
    b"SetState",
    b"NOP",
];
/// The named actions of ISO 32000-1 Table 212, the only ones a Named action may name.
const NAMED_ACTIONS: &[&[u8]] = &[b"NextPage", b"PrevPage", b"FirstPage", b"LastPage"];
const FORBIDDEN_ANNOTS: &[&[u8]] = &[b"Sound", b"Movie", b"Screen", b"3D", b"RichMedia"];

fn with_catalog<T>(doc: &Document, inspect: impl FnOnce(&Dict) -> T) -> Option<T> {
    doc.get(doc.root()?).as_dict().map(inspect)
}

fn catalog(doc: &Document) -> Dict {
    with_catalog(doc, Dict::clone).unwrap_or_default()
}

fn metadata(doc: &Document) -> Option<String> {
    with_catalog(doc, |cat| {
        with_entry(doc, cat, b"Metadata", |value| {
            let Object::Stream(stream) = value else { return None };
            stream.decoded_within(xmp::MAX_XMP_BYTES).ok().map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        })
    })
    .flatten()
    .flatten()
}

pub fn declared(doc: &Document) -> Declared {
    let mut result = Declared::default();
    if let Some(text) = metadata(doc) {
        let xmp = xmp::Packet::new(&text);
        result.pdfa = xmp.identifier(xmp::PDFA_ID, "part").and_then(|part| part.parse().ok()).map(|part| {
            let standard = xmp.identifier(xmp::PDFA_ID, "conformance").unwrap_or_default().to_uppercase();
            (part, standard)
        });
        result.pdfua = xmp.identifier(xmp::PDFUA_ID, "part").and_then(|part| part.parse().ok());
    }
    let mut listed = std::collections::HashSet::new();
    visit_intents(doc, |reference, intent| {
        if reference.is_none_or(|reference| listed.insert(reference)) {
            let name = with_entry(doc, intent, b"OutputConditionIdentifier", |value| {
                value.as_string().map(|identifier| {
                    if identifier.bytes.len() > MAX_IDENTIFIER_BYTES {
                        let short = craft_pdf::cos::PdfString { bytes: identifier.bytes[..MAX_IDENTIFIER_BYTES].to_vec(), hex: identifier.hex };
                        short.to_text()
                    } else {
                        identifier.to_text()
                    }
                })
            })
            .flatten()
            .unwrap_or_default();
            result.output_intents.push(name);
        }
        true
    });
    result
}

const MAX_IDENTIFIER_BYTES: usize = 1024;
const MAX_ICC_PROFILE: usize = 16 << 20;

type Inventory = [(ObjRef, std::sync::Arc<Object>)];

fn objects(doc: &Document) -> Vec<(ObjRef, std::sync::Arc<Object>)> {
    doc.object_numbers().into_iter().map(|num| ObjRef::new(num, doc.generation(num))).map(|reference| (reference, doc.get(reference))).collect()
}

fn dict_of(object: &Object) -> Option<&Dict> {
    match object {
        Object::Stream(stream) => Some(&stream.dict),
        other => other.as_dict(),
    }
}

fn visit_intents(doc: &Document, mut visit: impl FnMut(Option<ObjRef>, &Dict) -> bool) {
    with_catalog(doc, |root| {
        with_entry(doc, root, b"OutputIntents", |entry| {
            for entry in entry.as_array().into_iter().flatten() {
                let keep_reading = inspect_object(doc, entry, |value| value.as_dict().is_none_or(|dict| visit(entry.as_ref(), dict)));
                if !keep_reading {
                    break;
                }
            }
        });
    });
}

fn with_entry<T>(doc: &Document, dict: &Dict, key: &[u8], read: impl FnOnce(&Object) -> T) -> Option<T> {
    dict.get(key).map(|value| inspect_object(doc, value, read))
}

#[derive(Default)]
enum Intent {
    #[default]
    Absent,
    FirstProfileUnusable,
    StreamFound {
        first_channels: Option<i64>,
    },
}

impl Intent {
    fn inspect(doc: &Document) -> Self {
        let mut result = Self::default();
        visit_intents(doc, |_, intent| {
            if intent.name(b"S") != Some(b"GTS_PDFA1") {
                return true;
            }
            with_entry(doc, intent, b"DestOutputProfile", |profile| match (&result, profile) {
                (Self::Absent, Object::Stream(stream)) => {
                    let first_channels = stream.dict.int(b"N").or_else(|| {
                        let profile = stream.decoded_within(MAX_ICC_PROFILE).ok()?;
                        match profile.get(16..20)? {
                            b"GRAY" => Some(1),
                            b"RGB " => Some(3),
                            b"CMYK" => Some(4),
                            _ => None,
                        }
                    });
                    result = Self::StreamFound { first_channels };
                }
                (Self::Absent, _) => result = Self::FirstProfileUnusable,
                // Later streams satisfy the stream requirement. Channels still come from the first profile.
                (Self::FirstProfileUnusable, Object::Stream(_)) => result = Self::StreamFound { first_channels: None },
                _ => {}
            });
            !result.has_stream()
        });
        result
    }

    fn has_stream(&self) -> bool {
        matches!(self, Self::StreamFound { .. })
    }

    fn chosen_channels(&self) -> Option<Option<i64>> {
        match *self {
            Self::Absent => None,
            Self::FirstProfileUnusable => Some(None),
            Self::StreamFound { first_channels } => Some(first_channels),
        }
    }
}

#[cfg(test)]
fn pdfa_intent_profile(doc: &Document) -> Option<Option<i64>> {
    Intent::inspect(doc).chosen_channels()
}

fn has_pdfa_intent(doc: &Document) -> bool {
    let mut exists = false;
    visit_intents(doc, |_, intent| {
        exists = intent.name(b"S") == Some(b"GTS_PDFA1") && intent.contains(b"DestOutputProfile");
        !exists
    });
    exists
}

#[cfg(test)]
thread_local! {
    /// Page `/Annots` entries read while matching annotations to their pages.
    static ANNOT_ENTRIES_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Check the document against the supported PDF/A rules.
pub fn verify(doc: &Document, level: Level) -> Vec<Issue> {
    let objects = objects(doc);
    let pages = model::pages(doc);
    let mut scan = Verification { document: doc, level, issues: Vec::new() };
    scan.identification();
    scan.xmp(&objects);
    let intent = Intent::inspect(doc);
    scan.device_colour(&intent, &objects);
    scan.catalog_actions();
    let mut uses = std::collections::HashMap::new();
    for (index, page) in pages.iter().enumerate() {
        if page.dict.contains(b"AA") {
            scan.issue("6.5.2", "Page {} has additional actions", Some((index + 1).to_string()), Some(index), true);
        }
        with_entry(doc, &page.dict, b"Annots", |entries| {
            if let Some(array) = entries.as_array() {
                #[cfg(test)]
                ANNOT_ENTRIES_READ.with(|read| read.set(read.get() + array.len()));
                for reference in array.iter().filter_map(Object::as_ref) {
                    uses.entry(reference).or_insert(index);
                }
            }
        });
    }
    scan.transparency(&pages, intent.has_stream());
    let fonts = drawing_fonts(doc, &objects);
    for (reference, object) in &objects {
        scan.inspect(object, fonts.contains(reference), uses.get(reference).copied());
    }
    for (index, page) in pages.iter().enumerate() {
        with_entry(doc, &page.dict, b"Annots", |entries| {
            for entry in entries.as_array().into_iter().flatten() {
                if matches!(entry, Object::Dict(_)) {
                    scan.inspect(entry, false, Some(index));
                }
            }
        });
    }
    scan.operating_limits(&objects, &pages);
    scan.spot_colours(&objects);
    scan.graphics_states();
    scan.finish()
}

fn inspect_object<T>(doc: &Document, object: &Object, read: impl FnOnce(&Object) -> T) -> T {
    if object.as_ref().is_some() { read(&doc.resolve(object)) } else { read(object) }
}

struct Verification<'a> {
    document: &'a Document,
    level: Level,
    issues: Vec<Issue>,
}

impl Verification<'_> {
    fn issue(&mut self, clause: &'static str, pattern: &'static str, value: Option<String>, page: Option<usize>, fixable: bool) {
        let message = fill(pattern, value.as_deref(), &[]);
        self.issues.push(Issue { clause, message, pattern, value, page, fixable, values: Vec::new(), object: None });
    }

    fn located_issue(&mut self, clause: &'static str, pattern: &'static str, object: ObjRef, values: Vec<(&'static str, String)>) {
        let message = fill(pattern, None, &values);
        self.issues.push(Issue { clause, message, pattern, values, object: Some(object), fixable: false, value: None, page: None });
    }

    fn finish(self) -> Vec<Issue> {
        let keep: Vec<_> = {
            let mut kinds = std::collections::HashSet::new();
            self.issues.iter().map(|issue| kinds.insert((issue.clause, issue.page, issue.message.as_str()))).collect()
        };
        self.issues.into_iter().zip(keep).filter_map(|(issue, keep)| keep.then_some(issue)).collect()
    }

    fn identification(&mut self) {
        let doc = self.document;
        if let Some(xml) = metadata(doc) {
            let packet = xmp::Packet::new(&xml);
            let part = match self.level {
                Level::A2b => "2",
                Level::A3b => "3",
            };
            let correct_part = packet.identifier(xmp::PDFA_ID, "part").as_deref() == Some(part);
            let base_or_higher = matches!(packet.identifier(xmp::PDFA_ID, "conformance").as_deref(), Some("A" | "B" | "U"));
            if !correct_part || !base_or_higher {
                self.issue("6.6.4", "The metadata doesn't identify the file as {}", Some(self.level.label().to_owned()), None, true);
            }
            let title = with_entry(doc, doc.trailer(), b"Info", |info| {
                let field = info.as_dict()?.get(b"Title")?;
                inspect_object(doc, field, |field| field.as_string().map(|text| text.to_text()))
            })
            .flatten();
            if title.as_ref().zip(xmp::value(&xml, "dc:title")).is_some_and(|(a, b)| *a != b) {
                self.issue("6.6.3", "The title in the metadata and the document information differ", None, None, true);
            }
        } else {
            self.issue("6.6.2.1", "The document has no XMP metadata", None, None, true);
        }
        let header::Header { version, comment } = header::check(doc);
        if version {
            self.issue("6.1.2", "The file doesn't start with a %PDF-1.0 to %PDF-1.7 header line", None, None, true);
        }
        if comment {
            self.issue("6.1.2", "The file header isn't followed by a comment of four bytes above 127", None, None, true);
        }
        if let Some(problem) = trailer::check(doc) {
            match problem {
                trailer::IdProblem::Missing => self.issue("6.1.3", "The trailer has no file identifier (ID)", None, None, true),
                trailer::IdProblem::Malformed => {
                    self.issue("6.1.3", "The file identifier (ID) in the trailer isn't two non-empty strings", None, None, true)
                }
            }
        }
        if doc.trailer().contains(b"Encrypt") {
            self.issue("6.1.3", "The document is encrypted", None, None, true);
        }
    }

    fn xmp(&mut self, objects: &Inventory) {
        let mut extension = xmp_extension::Findings::default();
        xmp_types::for_each_packet(objects, |reference, xml| {
            for ((name, written), want) in xmp_types::mistyped(xml) {
                let alias = (written != name).then_some(written);
                let mut values = vec![("{property}", name), ("{object}", reference.to_string()), ("{type}", want)];
                if let Some(alias) = alias {
                    values.push(("{written}", alias));
                    self.located_issue(
                        "6.6.2.3.1",
                        "The XMP property {property} in metadata stream {object}, written {written}, should have the value type {type}",
                        reference,
                        values,
                    );
                } else {
                    self.located_issue(
                        "6.6.2.3.1",
                        "The XMP property {property} in metadata stream {object} should have the value type {type}",
                        reference,
                        values,
                    );
                }
            }
            extension.add(reference, xml);
        });

        for missing in extension.missing {
            let mut fields = vec![("{schema}", missing.schema), ("{object}", missing.object.to_string()), ("{entry}", missing.entry)];
            if let Some(item) = missing.item {
                fields.push(("{item}", item));
                if missing.empty {
                    self.located_issue(
                        "6.6.2.3.3",
                        "The XMP extension schema {schema} in metadata stream {object} describes {item} with an empty {entry} entry",
                        missing.object,
                        fields,
                    );
                } else {
                    self.located_issue(
                        "6.6.2.3.3",
                        "The XMP extension schema {schema} in metadata stream {object} describes {item} without a {entry} entry",
                        missing.object,
                        fields,
                    );
                }
            } else if missing.empty {
                self.located_issue(
                    "6.6.2.3.3",
                    "The XMP extension schema {schema} in metadata stream {object} has an empty {entry} entry",
                    missing.object,
                    fields,
                );
            } else {
                self.located_issue(
                    "6.6.2.3.3",
                    "The XMP extension schema {schema} in metadata stream {object} has no {entry} entry",
                    missing.object,
                    fields,
                );
            }
        }
        for container in extension.not_bag {
            let mut fields = vec![("{object}", container.object.to_string())];
            if container.found.is_empty() {
                self.located_issue(
                    "6.6.2.3.3",
                    "The XMP extension schema container in metadata stream {object} holds no rdf:Bag",
                    container.object,
                    fields,
                );
            } else {
                fields.push(("{found}", container.found));
                self.located_issue(
                    "6.6.2.3.3",
                    "The XMP extension schema container in metadata stream {object} holds {found}, not one rdf:Bag",
                    container.object,
                    fields,
                );
            }
        }
        for prefix in extension.prefixes {
            let mut fields =
                vec![("{object}", prefix.object.to_string()), ("{namespace}", prefix.namespace.to_string()), ("{prefix}", prefix.own.to_string())];
            if prefix.written.is_empty() {
                self.located_issue(
                    "6.6.2.3.3",
                    "Metadata stream {object} writes the namespace {namespace} without a prefix, not with {prefix}",
                    prefix.object,
                    fields,
                );
            } else {
                fields.push(("{written}", prefix.written));
                self.located_issue(
                    "6.6.2.3.3",
                    "Metadata stream {object} writes the namespace {namespace} with the prefix {written}, not {prefix}",
                    prefix.object,
                    fields,
                );
            }
        }
    }

    fn device_colour(&mut self, intent: &Intent, inventory: &Inventory) {
        let colour = uses_device_colour(self.document, inventory);
        if colour.incomplete {
            self.issue("6.2.3", "Some content could not be read for device colour", None, None, false);
        }
        if let Some(components) = intent.chosen_channels() {
            if colour.cmyk && !(colour.default_cmyk || components == Some(4)) {
                self.issue("6.2.4.3", "DeviceCMYK is used, but the PDF/A output intent isn't a CMYK profile", None, None, false);
            }
            if colour.rgb && !(colour.default_rgb || components == Some(3)) {
                self.issue("6.2.4.3", "DeviceRGB is used, but the PDF/A output intent isn't an RGB profile", None, None, false);
            }
        } else if colour.any() {
            self.issue("6.2.3", "Device colour is used, but there is no PDF/A output intent", None, None, !colour.cmyk);
            if colour.cmyk {
                self.issue("6.2.4.3", "DeviceCMYK is used: it needs a CMYK output intent (not added automatically)", None, None, false);
            }
        }
    }

    fn catalog_actions(&mut self) {
        let doc = self.document;
        with_catalog(doc, |catalog| {
            if catalog.contains(b"AA") {
                self.issue("6.5.2", "The document has additional actions (/AA)", None, None, true);
            }
            if with_entry(doc, catalog, b"Names", |names| names.as_dict().is_some_and(|map| map.contains(b"JavaScript"))) == Some(true) {
                self.issue("6.5.1", "The document has document-level JavaScript", None, None, true);
            }
            if with_entry(doc, catalog, b"AcroForm", |form| {
                matches!(form.as_dict().and_then(|form| form.get(b"NeedAppearances")), Some(Object::Bool(true)))
            }) == Some(true)
            {
                self.issue("6.4.1", "The form asks viewers to make appearances (NeedAppearances)", None, None, true);
            }
        });
    }

    fn transparency(&mut self, pages: &[model::Page], profile_present: bool) {
        let mut cache = transparency::Shared::default();
        for (index, page) in pages.iter().enumerate() {
            let found = transparency::page_painting(self.document, &page.dict, &mut cache);
            for name in found.unknown_blend_modes {
                self.issue("6.2.10", "A graphics state uses the blend mode {}, which ISO 32000-1 doesn't define", Some(name), Some(index), false);
            }
            if found.transparency && !(profile_present || transparency::page_names_blending_space(self.document, &page.dict)) {
                self.issue(
                    "6.2.10",
                    "Page {} has transparency but no device-independent blending colour space or PDF/A output intent",
                    Some((index + 1).to_string()),
                    Some(index),
                    false,
                );
            }
        }
    }

    fn operating_limits(&mut self, inventory: &Inventory, pages: &[model::Page]) {
        let doc = self.document;
        let referenced = referenced_content(doc, inventory);
        let limits::Exceeded { int, real, string, name } = limits::exceeded_on_pages(doc, inventory, &referenced, pages);
        if int {
            self.issue("6.1.13", "An integer is outside the 32-bit range", None, None, false);
        }
        if real {
            self.issue("6.1.13", "A real number is outside ±3.403 × 10³⁸, or nonzero but within ±1.175 × 10⁻³⁸", None, None, false);
        }
        if string {
            self.issue("6.1.13", "A string is longer than 32767 bytes", None, None, false);
        }
        if limits::cid_over_limit(doc, inventory) {
            self.issue("6.1.13", "A CMap maps a character code to a CID above 65535", None, None, false);
        }
        if name {
            self.issue("6.1.13", "A name is longer than 127 bytes", None, None, false);
        }
        for (index, _) in pages.iter().enumerate().filter(|(_, page)| limits::page_box_out_of_range(doc, &page.dict)) {
            self.issue(
                "6.1.13",
                "Page {} has a boundary smaller than 3 or larger than 14400 units",
                Some((index + 1).to_string()),
                Some(index),
                false,
            );
        }
    }

    fn spot_colours(&mut self, inventory: &Inventory) {
        let spot::Findings { differing, undefined } = spot::check(self.document, inventory);
        for color in differing {
            self.issue("6.2.4.4", "Separation colour spaces named {} differ in their alternate space or tint transform", Some(color), None, false);
        }
        for color in undefined {
            self.issue("6.2.4.4", "The spot colour {} of a DeviceN colour space isn't in its Colorants dictionary", Some(color), None, false);
        }
    }

    fn graphics_states(&mut self) {
        let gstate::Findings {
            transfer,
            transfer2,
            phase,
            halftone_types,
            untyped,
            halftone_name,
            halftone_transfer,
            missing_transfer,
            intents,
            intent_not_name,
        } = gstate::check(self.document);
        if transfer {
            self.issue("6.2.5", "A graphics state has a transfer function (TR)", None, None, false);
        }
        if transfer2 {
            self.issue("6.2.5", "A graphics state has a transfer function (TR2) other than Default", None, None, false);
        }
        if phase {
            self.issue("6.2.5", "A graphics state has a halftone phase (HTP)", None, None, false);
        }
        for ty in halftone_types {
            self.issue("6.2.5", "A halftone has type {}: only types 1 and 5 are allowed", Some(ty.to_string()), None, false);
        }
        if untyped {
            self.issue("6.2.5", "A halftone's HalftoneType is missing or isn't an integer", None, None, false);
        }
        if halftone_name {
            self.issue("6.2.5", "A halftone has a HalftoneName", None, None, false);
        }
        if halftone_transfer {
            self.issue("6.2.5", "A halftone has a transfer function, which only a non-primary colorant's halftone may have", None, None, false);
        }
        for colorant in missing_transfer {
            self.issue("6.2.5", "The halftone for the colorant {} has no transfer function", Some(colorant), None, false);
        }
        for name in intents {
            self.issue("6.2.5", "A graphics state has the rendering intent {}, which isn't a standard one", Some(name), None, false);
        }
        if intent_not_name {
            self.issue("6.2.5", "A graphics state has a rendering intent that isn't a name", None, None, false);
        }
    }

    fn inspect(&mut self, object: &Object, draws: bool, page: Option<usize>) {
        let Some(dictionary) = dict_of(object) else { return };
        let ty = dictionary.name(b"Type");
        let subtype = dictionary.name(b"Subtype");
        let embedded_action = |key| dictionary.get(key).and_then(Object::as_dict);
        let actions = [
            (dictionary.contains(b"S") && is_action(dictionary)).then_some(dictionary),
            embedded_action(b"A".as_slice()),
            embedded_action(b"OpenAction"),
        ];
        for action in &actions {
            if let Some(reason) = action.and_then(|action| chain_forbidden(self.document, action)) {
                self.issue("6.5.1", "A {} action isn't allowed", Some(reason), None, true);
            }
        }
        let annotation = matches!(object, Object::Dict(_)) && is_annotation(self.document, dictionary, ty, subtype, page.is_some());
        if annotation {
            if subtype.is_some_and(|subtype| FORBIDDEN_ANNOTS.contains(&subtype)) {
                self.issue("6.3.1", "{} annotations aren't allowed", Some(display_name(subtype)), page, true);
                return;
            }
            self.annotation(dictionary, subtype, page);
        } else if dictionary.contains(b"FT") && dictionary.contains(b"AA") {
            self.issue("6.5.2", "A form field has additional actions", None, None, true);
        }
        if draws
            && (ty == Some(b"Font") || dictionary.contains(b"BaseFont") && subtype.is_some())
            && subtype != Some(b"Type3")
            && !embedded_font(self.document, dictionary, subtype)
        {
            if let Some(name) = dictionary.name(b"BaseFont") {
                self.issue("6.2.11.4", "The font {} isn't embedded", Some(display_name(Some(name))), None, false);
            } else {
                self.issue("6.2.11.4", "A font isn't embedded", None, None, false);
            }
        }
        if let Object::Stream(stream) = object {
            self.stream(&stream.dict);
        }
        if ty == Some(b"Filespec") && dictionary.contains(b"EF") {
            if self.level == Level::A2b {
                self.issue("6.8", "Embedded files must be PDF/A files themselves (use PDF/A-3 for others)", None, None, false);
            } else if !dictionary.contains(b"AFRelationship") {
                self.issue("6.8", "An embedded file has no AFRelationship", None, None, true);
            }
        }
    }

    fn annotation(&mut self, annotation: &Dict, subtype: Option<&[u8]>, page: Option<usize>) {
        let flags = annotation.int(b"F").unwrap_or_default();
        if subtype != Some(b"Popup") && flags & 39 != 4 {
            self.issue("6.3.2", "A {} annotation isn't set to print, or is hidden", Some(display_name(subtype)), page, true);
        }
        if !matches!(subtype, Some(b"Link" | b"Popup"))
            && !normal_appearance(self.document, annotation)
            && !point_annotation(self.document, annotation)
        {
            self.issue("6.3.3", "A {} annotation has no appearance stream", Some(display_name(subtype)), page, false);
        }
        if annotation.contains(b"AA") {
            self.issue("6.5.2", "A {} annotation has additional actions", Some(display_name(subtype)), page, true);
        }
    }

    fn stream(&mut self, stream: &Dict) {
        let doc = self.document;
        let lzw = |filter: &Object| matches!(filter.as_name(), Some(b"LZW" | b"LZWDecode"));
        if with_entry(doc, stream, b"Filter", |filters| match filters {
            Object::Array(filters) => filters.iter().any(|filter| inspect_object(doc, filter, lzw)),
            single => lzw(single),
        }) == Some(true)
        {
            self.issue("6.1.7.2", "A stream uses LZW compression", None, None, false);
        }
        if stream.contains(b"F") || stream.contains(b"FFilter") {
            self.issue("6.1.7.1", "A stream refers to an external file", None, None, false);
        }
        match stream.name(b"Subtype") {
            Some(b"Image") => {
                if matches!(stream.get(b"Interpolate"), Some(Object::Bool(true))) {
                    self.issue("6.2.8", "An image asks to be interpolated", None, None, true);
                }
                if stream.contains(b"Alternates") || stream.contains(b"OPI") {
                    self.issue("6.2.8", "An image has alternates or OPI information", None, None, true);
                }
            }
            Some(b"PS") => self.issue("6.2.9", "PostScript XObjects aren't allowed", None, None, false),
            _ => {}
        }
    }
}

fn display_name(name: Option<&[u8]>) -> String {
    String::from_utf8_lossy(name.unwrap_or_default()).into_owned()
}

fn is_annotation(doc: &Document, dict: &Dict, ty: Option<&[u8]>, subtype: Option<&[u8]>, on_page: bool) -> bool {
    ty == Some(b"Annot")
        || subtype.is_some() && (on_page || dict.contains(b"P")) && with_entry(doc, dict, b"Rect", |rect| rect.as_array().is_some()) == Some(true)
}

fn normal_appearance(doc: &Document, annotation: &Dict) -> bool {
    with_entry(doc, annotation, b"AP", |property| property.as_dict().is_some_and(|dict| dict.contains(b"N"))) == Some(true)
}

fn point_annotation(doc: &Document, annotation: &Dict) -> bool {
    with_entry(doc, annotation, b"Rect", |rect| {
        let Some(array) = rect.as_array() else { return false };
        let mut numbers = array.iter().filter_map(|entry| inspect_object(doc, entry, Object::as_f64));
        match (numbers.next(), numbers.next(), numbers.next(), numbers.next(), numbers.next()) {
            (Some(a), Some(b), Some(c), Some(d), None) => (c - a).abs() < 1e-6 && (d - b).abs() < 1e-6,
            _ => false,
        }
    }) == Some(true)
}

fn embedded_font(doc: &Document, dictionary: &Dict, subtype: Option<&[u8]>) -> bool {
    let has_program = |font: &Dict| {
        with_entry(doc, font, b"FontDescriptor", |descriptor| {
            descriptor
                .as_dict()
                .is_some_and(|descriptor| [b"FontFile".as_slice(), b"FontFile2", b"FontFile3"].iter().any(|key| descriptor.contains(key)))
        })
        .unwrap_or(false)
    };
    if subtype == Some(b"Type0") {
        with_entry(doc, dictionary, b"DescendantFonts", |list| {
            list.as_array()
                .and_then(|list| list.first())
                .is_some_and(|font| inspect_object(doc, font, |font| font.as_dict().is_some_and(has_program)))
        })
        .unwrap_or(false)
    } else {
        has_program(dictionary)
    }
}

/// Inspect the page resources for actual transparency. A transparency group alone does not
/// change the result unless its resources can paint transparently.
pub fn page_uses_transparency(doc: &Document, page: &Dict) -> bool {
    let mut shared = transparency::Shared::default();
    transparency::page_painting(doc, page, &mut shared).paints_transparently
}

/// What [`convert`] did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub fixed: Vec<String>,
    /// Problems left (the document isn't conforming while any remain).
    pub remaining: Vec<Issue>,
}

#[cfg(test)]
mod tests;
