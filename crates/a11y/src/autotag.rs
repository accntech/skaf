//! Validate page syntax and collect byte ranges before assembling a new structure tree.
//! Only add markers to the original decoded bytes. Unchanged operators, including
//! inline images, never pass through a PDF serializer.
use craft_pdf::cos::content::{Op, Pieces};
use craft_pdf::cos::{DecodeBudget, Dict, Document, ObjRef, Object, Stream};
use std::io::Write;
use std::ops::Range;

use crate::autotag_roles::{self, Evidence};
use crate::autotag_running::{self, Edge, Frame, PageText};

const MAX_PAGES: usize = 1_000;
const MAX_PAGE_BYTES: usize = 16 * 1024 * 1024;
const MAX_OPERATORS: usize = 100_000;
/// What all pages together may decode and keep: pages can share one stream, so the per-page limits
/// alone let a small file retain a plan for every page. Real documents stay far under these.
const MAX_TOTAL_BYTES: usize = 128 * 1024 * 1024;
const MAX_TOTAL_OPERATORS: usize = 2_000_000;
const MAX_TEXT_OBJECTS: usize = 4_096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AutoTagResult {
    pub pages: usize,
    pub paragraphs: usize,
    pub headings: usize,
    /// Text objects marked as running header artifacts.
    pub headers: usize,
    /// Text objects marked as running footer artifacts, page numbers included.
    pub footers: usize,
}

/// A text object auto-tag marks as a running header or footer instead of tagging it.
#[derive(Clone, Debug, PartialEq)]
pub struct RunningText {
    /// 0-based page index.
    pub page: usize,
    /// `"Header"` or `"Footer"`, the artifact subtype written.
    pub subtype: &'static str,
    /// The text shown, at most 256 characters.
    pub text: String,
}

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum AutoTagError {
    #[error("the document already has a structure tree; review its existing tags instead")]
    AlreadyTagged,
    #[error("the document has no text objects to tag")]
    NoText,
    #[error("the document has too many pages to auto-tag in one edit (maximum {MAX_PAGES})")]
    TooManyPages,
    #[error("page {page}: {reason}")]
    Unsupported { page: usize, reason: String },
    #[error("the PDF has no document catalog")]
    NoCatalog,
    #[error(transparent)]
    Cos(#[from] craft_pdf::cos::CosError),
}

use AutoTagError::*;

struct Region {
    span: Range<usize>,
    text: Option<usize>,
}
struct Sheet {
    key: ObjRef,
    bytes: Vec<u8>,
    regions: Vec<Region>,
    evidence: Vec<Evidence>,
    frame: Frame,
}
struct Book {
    catalog: ObjRef,
    sheets: Vec<Sheet>,
    edges: Vec<Vec<Option<Edge>>>,
}

fn reject(n: usize, reason: impl Into<String>) -> AutoTagError {
    Unsupported { page: n + 1, reason: reason.into() }
}

fn decode(doc: &Document, d: &Dict, index: usize) -> Result<Pieces, AutoTagError> {
    let Some(contents) = d.get(b"Contents") else { return Ok(Pieces::join::<Vec<u8>>(&[])) };
    let obj = doc.resolve(contents);
    let items = match obj.as_ref() {
        Object::Array(list) => list.as_slice(),
        Object::Stream(_) => std::slice::from_ref(contents),
        _ => return Err(reject(index, "contents are not a stream or array of streams")),
    };
    let limit = || reject(index, "decoding the content takes more than 16 MiB");
    let mut remaining = MAX_PAGE_BYTES;
    let mut data = Vec::new();
    for item in items {
        let node = doc.resolve(item);
        let Object::Stream(stream) = node.as_ref() else { return Err(reject(index, "contents include a non-stream object")) };
        if remaining <= 1 {
            return Err(limit());
        }
        let mut allowance = DecodeBudget::new(remaining - 1, 0);
        match allowance.decode_strict(doc, stream) {
            Ok(bytes) => {
                remaining = remaining.checked_sub(bytes.len() + 1).ok_or_else(limit)?;
                data.push(bytes);
            }
            Err(_) if allowance.remaining() == 0 => return Err(limit()),
            Err(e) => {
                let problem = match e {
                    craft_pdf::cos::CosError::Filter(s) => s,
                    other => other.to_string(),
                };
                return Err(reject(index, format!("content cannot be decoded strictly: {problem}")));
            }
        }
    }
    Ok(Pieces::join(&data))
}
fn member(doc: &Document, owner: &Dict, key: &[u8]) -> Dict {
    owner.get(key).and_then(|x| doc.resolve(x).as_dict().cloned()).unwrap_or_default()
}
fn permitted(op: &Op) -> bool {
    if !matches!(op.name(0), Some(b"P" | b"Span" | b"PCSoft" | b"PCHard")) {
        return false;
    }
    match (op.op.as_slice(), op.operands.as_slice()) {
        (b"BMC", [_]) => true,
        (b"BDC", [_, Object::Dict(d)]) => !d.contains(b"MCID"),
        _ => false,
    }
}
fn image(doc: &Document, names: &Dict, op: &Op) -> bool {
    op.name(0)
        .and_then(|key| names.get(key))
        .is_some_and(|v| matches!(doc.resolve(v).as_ref(),Object::Stream(s) if s.dict.name(b"Subtype")==Some(b"Image")))
}
#[derive(Default)]
struct Ranges {
    text: Option<(usize, usize, bool)>,
    path: Option<(usize, usize)>,
    depth: usize,
    epoch: usize,
    spans: Vec<(usize, usize)>,
    regions: Vec<Region>,
}
impl Ranges {
    fn scan(&mut self, doc: &Document, names: &Dict, ops: &[Op], page: usize) -> Result<(), AutoTagError> {
        let fail = |reason: &str| reject(page, reason);
        for (idx, op) in ops.iter().enumerate() {
            let code = op.op.as_slice();
            let outside = self.text.is_none();
            if self.path.is_some() && matches!(code, b"BT" | b"Do" | b"BI" | b"sh") {
                return Err(fail("painted content interrupts an unfinished path"));
            }
            match code {
                b"Tf" | b"Tc" | b"Tw" | b"Tz" | b"TL" | b"Tr" | b"Ts" | b"G" | b"g" | b"RG" | b"rg" | b"K" | b"k" | b"cs" | b"CS" | b"SC" | b"sc"
                | b"SCN" | b"scn" => (),
                b"BDC" | b"BMC" if permitted(op) => {
                    self.depth += 1;
                    self.epoch += 1;
                }
                b"EMC" if op.operands.is_empty() && self.depth > self.text.map_or(0, |v| v.1) => {
                    self.depth -= 1;
                    self.epoch += 1;
                }
                b"BT" if outside => self.text = Some((idx, self.depth, false)),
                b"ET" => {
                    let Some((start, depth, painted)) = self.text.take() else { return Err(fail("unmatched ET operator")) };
                    if self.depth != depth {
                        return Err(fail("unterminated marked content in a text object"));
                    }
                    if painted {
                        if self.spans.len() == MAX_TEXT_OBJECTS {
                            return Err(fail("too many text objects (maximum 4096)"));
                        }
                        self.regions.push(Region { span: ops[start].span.start..op.span.end, text: Some(self.spans.len()) });
                        self.spans.push((start, idx));
                    }
                }
                b"Td" | b"TD" | b"Tm" | b"T*" if !outside => (),
                b"Tj" | b"TJ" | b"'" | b"\"" if !outside => {
                    if let Some(run) = &mut self.text {
                        run.2 = true;
                    }
                }
                b"m" | b"re" if outside => {
                    self.path.get_or_insert((op.span.start, self.epoch));
                }
                b"n" if outside => self.path = None,
                b"q" | b"Q" | b"cm" | b"w" | b"J" | b"j" | b"M" | b"d" | b"ri" | b"i" | b"gs" | b"l" | b"c" | b"v" | b"y" | b"h" | b"W" | b"W*"
                    if outside => {}
                b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" | b"S" | b"s" if outside => {
                    let (start, at) = self.path.take().unwrap_or((op.span.start, self.epoch));
                    if at != self.epoch {
                        return Err(fail("marked content opens or closes inside a path"));
                    }
                    self.regions.push(Region { span: start..op.span.end, text: None });
                }
                b"BI" | b"sh" | b"Do" if outside && (code != b"Do" || image(doc, names, op)) => {
                    self.regions.push(Region { span: op.span.clone(), text: None })
                }
                _ => return Err(reject(page, format!("unsupported or painted operator {}", String::from_utf8_lossy(code)))),
            }
        }
        if self.depth != 0 {
            return Err(fail("unterminated marked content"));
        }
        if self.text.is_some() {
            return Err(fail("unterminated BT text object"));
        }
        if self.path.is_some() {
            return Err(fail("unterminated path object"));
        }
        Ok(())
    }
}
fn analyze(doc: &Document) -> Result<Book, AutoTagError> {
    let catalog = doc.root().ok_or(NoCatalog)?;
    let node = doc.get(catalog);
    let d = node.as_dict().ok_or(NoCatalog)?;
    if d.contains(b"StructTreeRoot") {
        return Err(AlreadyTagged);
    }
    if d.contains(b"AcroForm") {
        return Err(reject(0, "form fields need their own tags; this text-only action cannot tag them"));
    }
    let pages = baya_pdf_model::pages(doc);
    if pages.len() > MAX_PAGES {
        return Err(TooManyPages);
    }
    let mut sheets = Vec::with_capacity(pages.len());
    let mut book = autotag_roles::Fonts::default();
    let (mut size, mut count) = (MAX_TOTAL_BYTES, MAX_TOTAL_OPERATORS);
    for (i, p) in pages.into_iter().enumerate() {
        let d = &p.dict;
        if d.contains(b"StructParents") {
            return Err(reject(i, "page already has a structure parent key"));
        }
        if let Some(ann) = d.get(b"Annots")
            && doc.resolve(ann).as_array().is_none_or(|a| !a.is_empty())
        {
            return Err(reject(i, "annotations need separate structure tags"));
        }
        let joined = decode(doc, d, i)?;
        let excess = || reject(i, "the document has too much content to auto-tag in one edit");
        size = size.checked_sub(joined.data().len()).ok_or_else(excess)?;
        let parsed = joined.parse();
        if parsed.skipped != 0 || parsed.ambiguous_images != 0 || parsed.ops.len() > MAX_OPERATORS {
            return Err(reject(i, "content has malformed or too many operators"));
        }
        count = count.checked_sub(parsed.ops.len()).ok_or_else(excess)?;
        let res = member(doc, d, b"Resources");
        let mut r = Ranges::default();
        r.scan(doc, &member(doc, &res, b"XObject"), &parsed.ops, i)?;
        let evidence = autotag_roles::evidence(doc, &mut book, &member(doc, &res, b"Font"), &parsed.ops, &r.spans);
        let frame = Frame { crop: p.crop(doc), rotation: p.rotation(doc) };
        sheets.push(Sheet { key: p.obj, regions: r.regions, bytes: joined.data().to_vec(), evidence, frame });
    }
    if sheets.iter().all(|s| s.evidence.is_empty()) {
        return Err(NoText);
    }
    let body = autotag_roles::body_size(sheets.iter().flat_map(|s| &s.evidence));
    let page_text: Vec<_> = sheets.iter().map(|s| PageText { objects: &s.evidence, frame: s.frame }).collect();
    let edges = autotag_running::find(&page_text, body);
    Ok(Book { catalog, sheets, edges })
}
pub fn running_text(doc: &Document) -> Result<Vec<RunningText>, AutoTagError> {
    let Book { sheets, edges, .. } = analyze(doc)?;
    Ok(sheets
        .into_iter()
        .zip(edges)
        .enumerate()
        .flat_map(|(page, (s, row))| {
            s.evidence.into_iter().zip(row).filter_map(move |(item, edge)| Some(RunningText { page, text: item.text, subtype: edge?.subtype() }))
        })
        .collect())
}

fn element(parent: ObjRef, role: &str, kids: Object) -> Dict {
    let mut d = Dict::new();
    d.set("P", Object::Ref(parent));
    d.set("K", kids);
    d.set("S", Object::name(role));
    d.set("Type", Object::name("StructElem"));
    d
}
pub fn autotag_text(doc: &mut Document) -> Result<AutoTagResult, AutoTagError> {
    let Book { catalog, mut sheets, edges } = analyze(doc)?;
    let mut evidence = vec![];
    for (sheet, row) in sheets.iter_mut().zip(&edges) {
        evidence.extend(sheet.evidence.drain(..).zip(row).filter_map(|(item, mark)| mark.is_none().then_some(item)));
    }
    let mut tags = autotag_roles::roles(&evidence).into_iter();
    drop(evidence);
    let mut copy = doc.clone();
    let root = copy.add(Object::Null);
    let parent = copy.add(Object::Null);
    let mut kids = Vec::new();
    let mut nums = Vec::new();
    let mut report = AutoTagResult { pages: 0, paragraphs: 0, headings: 0, headers: 0, footers: 0 };
    for (index, (sheet, row)) in sheets.into_iter().zip(edges).enumerate() {
        if sheet.regions.is_empty() {
            continue;
        }
        let mut parents = Vec::new();
        let mut data = Vec::with_capacity(sheet.bytes.len() + sheet.regions.len() * 24);
        let mut pos = 0;
        for Region { span, text } in sheet.regions {
            let bad = || reject(index, "content has malformed or too many operators");
            data.extend_from_slice(sheet.bytes.get(pos..span.start).ok_or_else(bad)?);
            match text {
                None => data.extend_from_slice(b"\n/Artifact BMC\n"),
                Some(i) if row.get(i).is_some_and(Option::is_some) => {
                    let edge = row[i].ok_or_else(bad)?;
                    if edge == Edge::Top {
                        report.headers += 1;
                    } else {
                        report.footers += 1;
                    }
                    writeln!(data, "\n/Artifact <</Type /Pagination /Subtype /{}>> BDC", edge.subtype()).map_err(|_| bad())?;
                }
                Some(_) => {
                    let id = i64::try_from(parents.len()).map_err(|_| TooManyPages)?;
                    let role = tags.next().unwrap_or("P");
                    let mut d = element(parent, role, Object::Int(id));
                    d.set("Pg", Object::Ref(sheet.key));
                    parents.push(Object::Ref(copy.add(d)));
                    if role == "P" {
                        report.paragraphs += 1;
                    } else {
                        report.headings += 1;
                    }
                    writeln!(data, "\n/{role} <</MCID {id}>> BDC").map_err(|_| bad())?;
                }
            }
            pos = span.end;
            data.extend_from_slice(sheet.bytes.get(span).ok_or_else(bad)?);
            data.extend_from_slice(b"\nEMC\n");
        }
        data.extend_from_slice(&sheet.bytes[pos..]);
        let stream = copy.add(Stream::flate(Dict::new(), &data));
        let key = i64::try_from(report.pages).map_err(|_| TooManyPages)?;
        copy.update_dict(sheet.key, |d| {
            d.set("Contents", Object::Ref(stream));
            if !parents.is_empty() {
                d.set("StructParents", Object::Int(key));
            }
        })?;
        if !parents.is_empty() {
            kids.extend_from_slice(&parents);
            nums.extend([Object::Int(key), Object::Array(parents)]);
            report.pages += 1;
        }
    }
    copy.set(parent, element(root, "Document", Object::Array(kids)));
    let mut tree = Dict::new();
    tree.set("Nums", Object::Array(nums));
    let mut structure = Dict::new();
    structure.set("ParentTree", Object::Ref(copy.add(tree)));
    structure.set("ParentTreeNextKey", Object::Int(i64::try_from(report.pages).map_err(|_| TooManyPages)?));
    structure.set("K", Object::Ref(parent));
    structure.set("Type", Object::name("StructTreeRoot"));
    copy.set(root, structure);
    let mut info = member(&copy, copy.get(catalog).as_dict().ok_or(NoCatalog)?, b"MarkInfo");
    info.set("Marked", Object::Bool(true));
    copy.update_dict(catalog, |d| {
        d.set("MarkInfo", Object::Dict(info));
        d.set("StructTreeRoot", Object::Ref(root));
    })?;
    *doc = copy;
    Ok(report)
}
