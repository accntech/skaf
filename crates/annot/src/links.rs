//! Links (ISO 32000-2 §12.5.6.5): create, edit and remove link annotations with Acrobat's Link
//! Properties (appearance and a go-to-page or open-a-web-page action).

use std::collections::{HashMap, HashSet};

use craft_pdf::cos::{Dict, Document, ObjRef, Object, PdfString};

use crate::create::{normalize, num_array};
use crate::lookup::{read_value, with_annots};
use crate::{AnnotError, annots, page_ref, page_refs, set_annots};

/// Where a link goes.
#[derive(Clone, Debug, PartialEq)]
pub enum LinkAction {
    /// A page of this document (0-based), shown at `zoom`.
    Page {
        page: usize,
        zoom: LinkZoom,
    },
    Uri(String),
    /// Something Baya PDF doesn't edit yet (named destination, JavaScript…): kept as is.
    Other(String),
}

/// How a go-to-page link shows its page: Acrobat's Go to a page view zoom, written as an
/// explicit destination (ISO 32000-2 §12.3.2.2, Table 149). Positions are written `null`, so the
/// reader keeps its position in that direction, as a new bookmark does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LinkZoom {
    /// `/Fit`: the whole page in the window.
    FitPage,
    /// `/FitH null`: the page's width across the window.
    FitWidth,
    /// `/FitV null`: the page's height down the window.
    FitHeight,
    /// `/FitB`: the page's content (its bounding box) in the window.
    FitVisible,
    /// `/XYZ null null null`: the reader's zoom is kept.
    Inherit,
    /// `/XYZ null null z` with z = percent / 100; 100 is Actual Size. A new zoom is written
    /// within 1–6400%; a link rewritten with the zoom it has keeps its own factor.
    Percent(f64),
}

impl LinkZoom {
    /// The zoom an explicit destination array (`[page /XYZ …]`, `[page /Fit]`, …) asks for. The
    /// boxed variants read as their unboxed ones, and a `/FitR` rectangle or a missing or unknown
    /// type as Fit Page, the view links had before they carried a zoom. A link whose page and zoom
    /// are unchanged is not rewritten, so its position is kept; one given a new page keeps how its
    /// zoom is written (`write_action`) but not its position.
    fn of_dest(doc: &Document, dest: &[Object]) -> Self {
        dest.get(1).map_or(Self::FitPage, |kind| {
            read_value(doc, kind, |kind| match kind.as_name() {
                Some(b"FitB") => Self::FitVisible,
                Some(b"FitH" | b"FitBH") => Self::FitWidth,
                Some(b"FitV" | b"FitBV") => Self::FitHeight,
                Some(b"XYZ") => dest
                    .get(4)
                    .and_then(|number| as_number(doc, number))
                    .filter(|factor| factor.is_finite() && *factor > 0.0)
                    .map_or(Self::Inherit, |factor| Self::Percent((factor * 100.0).min(f64::MAX))),
                _ => Self::FitPage,
            })
        })
    }

    /// The destination's elements after the page reference.
    fn operands(self) -> Result<Vec<Object>, AnnotError> {
        let (name, count) = match self {
            Self::FitPage => ("Fit", 0),
            Self::FitWidth => ("FitH", 1),
            Self::FitHeight => ("FitV", 1),
            Self::FitVisible => ("FitB", 0),
            Self::Inherit | Self::Percent(_) => ("XYZ", 3),
        };
        let mut operands = Vec::with_capacity(count + 1);
        operands.push(Object::name(name));
        operands.resize(count + 1, Object::Null);
        if let Self::Percent(percent) = self {
            if !percent.is_finite() || percent <= 0.0 {
                return Err(AnnotError::Invalid("the link's zoom must be a positive percentage".into()));
            }
            operands[count] = Object::Real((percent / 100.0).clamp(0.01, 64.0));
        }
        Ok(operands)
    }
}

/// Acrobat's Link Properties ▸ Appearance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LinkStyle {
    /// A visible rectangle (`/Border` width > 0) or invisible.
    pub visible: bool,
    pub color: [f64; 3],
    /// 1 thin, 2 medium, 3 thick.
    pub width: f64,
    pub dashed: bool,
    pub underline: bool,
    /// Highlight style when clicked: None, Invert, Outline, Inset (`/H` N, I, O, P).
    pub highlight: Highlight,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Highlight {
    None,
    Invert,
    Outline,
    Inset,
}

impl Highlight {
    pub const ALL: [Highlight; 4] = [Highlight::None, Highlight::Invert, Highlight::Outline, Highlight::Inset];

    fn code(self) -> &'static str {
        match self {
            Highlight::None => "N",
            Highlight::Invert => "I",
            Highlight::Outline => "O",
            Highlight::Inset => "P",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Highlight::None => "None",
            Highlight::Invert => "Invert",
            Highlight::Outline => "Outline",
            Highlight::Inset => "Inset",
        }
    }
}

impl Default for LinkStyle {
    fn default() -> Self {
        // Acrobat's defaults for a new link: invisible rectangle, invert highlight.
        LinkStyle { visible: false, color: [0.0, 0.0, 1.0], width: 1.0, dashed: false, underline: false, highlight: Highlight::Invert }
    }
}

/// A link on a page.
#[derive(Clone, Debug, PartialEq)]
pub struct LinkItem {
    pub page: usize,
    /// Index in the page's `/Annots`.
    pub index: usize,
    pub obj: Option<ObjRef>,
    pub rect: [f64; 4],
    pub action: LinkAction,
    pub style: LinkStyle,
}

/// Bytes of web-address text one listing keeps, counted after conversion to UTF-8; past it a link
/// lists as [`LinkAction::Other`].
pub(crate) const MAX_URI_BYTES: usize = 16 << 20;

fn as_number(doc: &Document, value: &Object) -> Option<f64> {
    read_value(doc, value, Object::as_f64)
}

fn with_values<T>(doc: &Document, value: Option<&Object>, read: impl FnOnce(&[Object]) -> T) -> T {
    match value {
        Some(value) => read_value(doc, value, |array| read(array.as_array().map_or(&[], Vec::as_slice))),
        None => read(&[]),
    }
}

fn exact_numbers<const N: usize>(doc: &Document, values: &[Object]) -> Option<[f64; N]> {
    let mut numbers = [0.0; N];
    let mut filtered = values.iter().filter_map(|value| as_number(doc, value));
    for slot in &mut numbers {
        *slot = filtered.next()?;
    }
    filtered.next().is_none().then_some(numbers)
}

fn link_destination(doc: &Document, dest: Option<&Object>, pages: &HashMap<ObjRef, usize>) -> LinkAction {
    with_values(doc, dest, |dest| {
        let page = match dest.first() {
            Some(Object::Ref(r)) => pages.get(r).copied(),
            Some(Object::Int(i)) => usize::try_from(*i).ok(),
            _ => None,
        };
        page.map_or_else(|| LinkAction::Other("named destination".into()), |page| LinkAction::Page { page, zoom: LinkZoom::of_dest(doc, dest) })
    })
}

fn web_address(doc: &Document, uri: Option<&Object>, remaining: &mut usize) -> LinkAction {
    let decode = |bytes: &[u8]| {
        // Check the lossy UTF-8 size before allocating. Invalid sequences may expand.
        let bytes_in_text = bytes.utf8_chunks().try_fold(0usize, |len, chunk| {
            let len = len + chunk.valid().len() + 3 * usize::from(!chunk.invalid().is_empty());
            (len <= *remaining).then_some(len)
        });
        match bytes_in_text {
            Some(len) => {
                *remaining -= len;
                LinkAction::Uri(String::from_utf8_lossy(bytes).into_owned())
            }
            None => LinkAction::Other("web address too long".into()),
        }
    };
    let mut decode = decode;
    match uri {
        Some(uri) => read_value(doc, uri, |uri| decode(uri.as_string().map_or(&[], |s| s.bytes.as_slice()))),
        None => decode(&[]),
    }
}

fn action_of(doc: &Document, d: &Dict, pages: &HashMap<ObjRef, usize>, remaining: &mut usize) -> LinkAction {
    if let Some(dest) = d.get(b"Dest") {
        return link_destination(doc, Some(dest), pages);
    }
    let no_action = || LinkAction::Other("no action".into());
    let Some(action) = d.get(b"A") else { return no_action() };
    read_value(doc, action, |action| {
        let Some(action) = action.as_dict() else { return no_action() };
        match action.name(b"S") {
            Some(b"URI") => web_address(doc, action.get(b"URI"), remaining),
            Some(b"GoTo") => link_destination(doc, action.get(b"D"), pages),
            Some(other) => LinkAction::Other(String::from_utf8_lossy(other).into_owned()),
            None => no_action(),
        }
    })
}

fn style_of(doc: &Document, d: &Dict) -> LinkStyle {
    let from_border = || with_values(doc, d.get(b"Border"), |values| values.iter().filter_map(|value| as_number(doc, value)).nth(2));
    let (width, dashed, underline) = d
        .get(b"BS")
        .and_then(|value| {
            read_value(doc, value, |value| {
                let border = value.as_dict()?;
                let width = border.get(b"W").and_then(Object::as_f64).unwrap_or(1.0);
                let kind = border.name(b"S");
                Some((width, kind == Some(b"D"), kind == Some(b"U")))
            })
        })
        .unwrap_or_else(|| (from_border().unwrap_or(1.0), false, false));
    LinkStyle {
        visible: width > 0.0,
        color: with_values(doc, d.get(b"C"), |values| exact_numbers(doc, values)).unwrap_or([0.0, 0.0, 1.0]),
        width: if width > 0.0 { width } else { 1.0 },
        dashed,
        underline,
        highlight: match d.name(b"H") {
            Some(b"N") => Highlight::None,
            Some(b"O") => Highlight::Outline,
            Some(b"P") => Highlight::Inset,
            _ => Highlight::Invert,
        },
    }
}

fn link_dict(value: &Object) -> Option<&Dict> {
    value.as_dict().filter(|dict| dict.name(b"Subtype") == Some(b"Link"))
}

/// Every link in the document.
pub fn list(doc: &Document) -> Vec<LinkItem> {
    let Ok(pages) = page_refs(doc) else { return Vec::new() };
    let mut page_numbers = HashMap::new();
    let mut results = Vec::new();
    let mut seen = HashSet::new();
    let mut remaining = MAX_URI_BYTES;
    for (page, reference) in pages.iter().copied().enumerate() {
        with_annots(doc, reference, |entries| {
            for (index, entry) in entries.iter().enumerate() {
                let obj = entry.as_ref();
                if obj.is_some_and(|reference| !seen.insert(reference)) {
                    continue;
                }
                read_value(doc, entry, |value| {
                    let Some(dict) = link_dict(value) else { return };
                    let Some(rect) = with_values(doc, dict.get(b"Rect"), |values| exact_numbers(doc, values)) else { return };
                    if page_numbers.is_empty() {
                        page_numbers.extend(pages.iter().copied().enumerate().map(|(index, r)| (r, index)));
                    }
                    results.push(LinkItem {
                        page,
                        index,
                        obj,
                        rect: normalize(rect),
                        action: action_of(doc, dict, &page_numbers, &mut remaining),
                        style: style_of(doc, dict),
                    });
                });
            }
        });
    }
    results
}

fn write_style(d: &mut Dict, s: &LinkStyle) {
    let width = if s.visible { s.width.clamp(0.5, 12.0) } else { 0.0 };
    let appearance = match (s.dashed, s.underline) {
        (true, _) => "D",
        (false, true) => "U",
        _ => "S",
    };
    let mut border = [(b"W".to_vec(), Object::Real(width)), (b"S".to_vec(), Object::name(appearance))].into_iter().collect::<Dict>();
    if s.dashed {
        border.set(b"D".to_vec(), Object::Array(vec![Object::Int(3)]));
    }
    for (key, value) in [(b"BS".as_slice(), Object::Dict(border)), (b"C", crate::create::rgb(s.color)), (b"H", Object::name(s.highlight.code()))] {
        d.set(key.to_vec(), value);
    }
    d.remove(b"Border");
}

/// Bytes of `u` as a 7-bit ASCII URI string (§12.6.4.8).
fn uri_bytes(u: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(u.len());
    for &b in u.as_bytes() {
        if (0x21..=0x7e).contains(&b) {
            out.push(b);
        } else {
            const HEX: &[u8; 16] = b"0123456789ABCDEF";
            out.extend_from_slice(&[b'%', HEX[usize::from(b >> 4)], HEX[usize::from(b & 15)]]);
        }
    }
    out
}

/// The explicit destination array link `d` goes to now: its `/Dest`, or a GoTo action's `/D`.
fn with_current_dest<T>(doc: &Document, d: &Dict, read: impl FnOnce(&[Object]) -> T) -> T {
    if let Some(dest) = d.get(b"Dest") {
        return with_values(doc, Some(dest), read);
    }
    match d.get(b"A") {
        Some(action) => read_value(doc, action, |action| {
            let dest = action.as_dict().filter(|a| a.name(b"S") == Some(b"GoTo")).and_then(|a| a.get(b"D"));
            with_values(doc, dest, read)
        }),
        None => read(&[]),
    }
}

fn write_action(doc: &Document, d: &mut Dict, a: &LinkAction) -> Result<(), AnnotError> {
    match a {
        LinkAction::Page { page, zoom } => {
            let target = page_ref(doc, *page)?;
            let mut operands = zoom.operands()?;
            let unchanged = with_current_dest(doc, d, |c| {
                if c.is_empty() || LinkZoom::of_dest(doc, c) != *zoom {
                    return false;
                }
                // The page and zoom the link has (`link_edit` naming its own page): the
                // destination is left as it is, position on the page and GoTo form included.
                let same_page = match c.first() {
                    Some(Object::Ref(r)) => *r == target,
                    Some(Object::Int(i)) => usize::try_from(*i).ok() == Some(*page),
                    _ => false,
                };
                if same_page {
                    return true;
                }
                // A new page with the zoom the link has keeps how that zoom is written: a boxed
                // fit (`/FitBH`, `/FitBV`) and its own `/XYZ` factor, even one outside the 1–6400%
                // a new zoom is written within. Positions belong to the old page and are dropped.
                let (slot, own) = match zoom {
                    LinkZoom::Percent(_) => (operands.get_mut(3), c.get(4)),
                    LinkZoom::FitWidth | LinkZoom::FitHeight => (operands.get_mut(0), c.get(1)),
                    _ => (None, None),
                };
                if let (Some(slot), Some(own)) = (slot, own) {
                    *slot = read_value(doc, own, Clone::clone);
                }
                false
            });
            if unchanged {
                return Ok(());
            }
            let mut dest = vec![Object::Ref(target)];
            dest.extend(operands);
            d.remove(b"A");
            d.set(b"Dest".to_vec(), Object::Array(dest));
        }
        LinkAction::Uri(u) => {
            let u = u.trim();
            if u.is_empty() {
                return Err(AnnotError::Invalid("type the web address first".into()));
            }
            uri_action(d, u);
        }
        LinkAction::Other(_) => {}
    }
    Ok(())
}

/// Check link geometry before writing PDF objects: a user or automation call can supply
/// non-finite coordinates or a finite pair whose difference overflows to infinity.
fn checked_rect(rect: [f64; 4]) -> Result<[f64; 4], AnnotError> {
    let [left, bottom, right, top] = rect;
    if [left, bottom, right, top].into_iter().any(|coordinate| !coordinate.is_finite()) {
        return Err(AnnotError::Invalid("the link area must have finite coordinates".into()));
    }
    let valid_edge = |a: f64, b: f64| {
        let length = (a - b).abs();
        length >= 2.0 && length.is_finite()
    };
    if valid_edge(left, right) && valid_edge(bottom, top) {
        Ok(normalize(rect))
    } else {
        Err(AnnotError::Invalid("the link area is too small or too large".into()))
    }
}

/// Add a link over `rect` (user space). Returns its index in the page's `/Annots`.
pub fn add(doc: &mut Document, page: usize, rect: [f64; 4], action: &LinkAction, style: &LinkStyle) -> Result<usize, AnnotError> {
    let leaf = page_ref(doc, page)?;
    let mut entries = annots(doc, leaf);
    let position = entries.len();
    entries.push(Object::Ref(new_link(doc, leaf, rect, action, style)?));
    set_annots(doc, leaf, entries)?;
    Ok(position)
}

/// A link annotation object for page `p`, not yet on the page's `/Annots`.
fn new_link(doc: &mut Document, p: ObjRef, rect: [f64; 4], action: &LinkAction, style: &LinkStyle) -> Result<ObjRef, AnnotError> {
    let r = checked_rect(rect)?;
    if matches!(action, LinkAction::Other(_)) {
        return Err(AnnotError::Invalid("choose a page or a web address".into()));
    }
    let mut template = link_template(p, style);
    write_action(doc, &mut template, action)?;
    Ok(insert_link(doc, template, r))
}

fn link_template(page: ObjRef, style: &LinkStyle) -> Dict {
    let mut d = Dict::new();
    d.set(b"Type".to_vec(), Object::name("Annot"));
    d.set(b"Subtype".to_vec(), Object::name("Link"));
    d.set(b"P".to_vec(), Object::Ref(page));
    d.set(b"F".to_vec(), Object::Int(4));
    write_style(&mut d, style);
    d
}

fn insert_link(doc: &mut Document, mut template: Dict, rect: [f64; 4]) -> ObjRef {
    template.set(b"Rect".to_vec(), num_array(&rect));
    doc.add(Object::Dict(template))
}

fn uri_action(d: &mut Dict, uri: &str) {
    let mut action = Dict::new();
    action.set(b"S".to_vec(), Object::name("URI"));
    action.set(b"URI".to_vec(), PdfString::literal(uri_bytes(uri)));
    d.remove(b"Dest");
    d.set(b"A".to_vec(), Object::Dict(action));
}

fn link_at(doc: &Document, page: usize, index: usize) -> Result<(ObjRef, ObjRef), AnnotError> {
    let p = page_ref(doc, page)?;
    let r = with_annots(doc, p, |entries| {
        let entry = entries.get(index).ok_or(AnnotError::NoSuchAnnotation { page, index })?;
        entry.as_ref().ok_or_else(|| AnnotError::Invalid("an inline link can't be edited".into()))
    })?;
    if link_dict(&doc.get(r)).is_none() {
        return Err(AnnotError::Invalid("that annotation isn't a link".into()));
    }

    Ok((p, r))
}

/// Link Properties: change a link's area, action and/or appearance.
pub fn set(
    doc: &mut Document,
    page: usize,
    index: usize,
    rect: Option<[f64; 4]>,
    action: Option<&LinkAction>,
    style: Option<&LinkStyle>,
) -> Result<(), AnnotError> {
    let (_, r) = link_at(doc, page, index)?;
    let mut d = doc.get(r).as_dict().cloned().unwrap_or_default();
    if let Some(rect) = rect {
        let rr = checked_rect(rect)?;
        d.set(b"Rect".to_vec(), num_array(&rr));
    }
    if let Some(s) = style {
        write_style(&mut d, s);
    }
    if let Some(a) = action {
        write_action(doc, &mut d, a)?;
    }
    doc.set(r, Object::Dict(d));
    Ok(())
}

/// Delete one link.
pub fn delete(doc: &mut Document, page: usize, index: usize) -> Result<(), AnnotError> {
    let (id, _) = link_at(doc, page, index)?;
    let retained = with_annots(doc, id, |list| list.iter().enumerate().filter(|(i, _)| *i != index).map(|(_, value)| value.clone()).collect());
    set_annots(doc, id, retained).map_err(Into::into)
}

/// Remove every link on `pages` (all when `None`). Returns how many went.
pub fn remove_all(doc: &mut Document, pages: Option<&[usize]>) -> Result<usize, AnnotError> {
    let refs = page_refs(doc)?;
    let subset = pages.map(|indices| indices.iter().copied().collect::<HashSet<_>>());
    let mut removed = 0;
    for (index, page) in refs.into_iter().enumerate() {
        if subset.as_ref().is_some_and(|pages| !pages.contains(&index)) {
            continue;
        }
        let remaining = with_annots(doc, page, |entries| {
            let is_link = |entry: &Object| read_value(doc, entry, |value| link_dict(value).is_some());
            let first = entries.iter().position(is_link)?;
            let mut remaining = entries[..first].to_vec();
            remaining.extend(entries[first + 1..].iter().filter(|entry| !is_link(entry)).cloned());
            Some((entries.len() - remaining.len(), remaining))
        });
        if let Some((count, remaining)) = remaining {
            set_annots(doc, page, remaining)?;
            removed += count;
        }
    }
    Ok(removed)
}

/// Recognise common ASCII mailbox addresses without mistaking domains, partial words or
/// invalid labels for e-mail links. The returned end is in source-character indices.
fn email_at(chars: &[char], start: usize) -> Option<(usize, String)> {
    fn mailbox(c: char) -> bool {
        c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '+' | '%' | '-')
    }
    fn hostname(c: char) -> bool {
        c.is_ascii_alphanumeric() || matches!(c, '.' | '-')
    }

    let candidate = chars.get(start..)?;
    if start.checked_sub(1).and_then(|i| chars.get(i)).is_some_and(|&c| mailbox(c) || c == '@') {
        return None;
    }
    let local = candidate.iter().take(65).take_while(|&&c| mailbox(c)).count();
    if !(1..=64).contains(&local) || candidate.get(local) != Some(&'@') {
        return None;
    }
    let local_part = &candidate[..local];
    if local_part.first() == Some(&'.') || local_part.last() == Some(&'.') || local_part.windows(2).any(|pair| pair == ['.', '.']) {
        return None;
    }
    let suffix = &candidate[local + 1..];
    let domain_len = suffix.iter().take(254).take_while(|&&c| hostname(c)).count();
    if domain_len > 253 {
        return None;
    }
    let mut domain = &suffix[..domain_len];
    while domain.last() == Some(&'.') {
        domain = &domain[..domain.len() - 1];
    }
    if suffix.get(domain.len()).is_some_and(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '@' | '_')) {
        return None;
    }
    let mut labels = domain.split(|ch| *ch == '.').peekable();
    let mut count = 0;
    while let Some(label) = labels.next() {
        if label.len() > 63
            || !label.first()?.is_ascii_alphanumeric()
            || !label.last()?.is_ascii_alphanumeric()
            || (label.len() < 2 && labels.peek().is_none())
        {
            return None;
        }
        count += 1;
    }
    if count < 2 {
        return None;
    }
    let size = local + 1 + domain.len();
    let mut address = String::with_capacity(7 + size);
    address.push_str("mailto:");
    address.extend(&candidate[..size]);
    Some((start + size, address))
}

/// The longest web address [`find_urls`] reads, in characters (browsers and servers commonly
/// stop near 2,000). Each address it might be is read this far at most, so text whose brackets
/// never close (`https://a/(https://a/(…`, without a space) costs this much per address in it,
/// not a pass over the rest of the page each.
const MAX_URL_CHARS: usize = 2048;

/// Find web addresses in text: `http(s)://…`, `www.…` and bare e-mail addresses become
/// `mailto:`. Returns character ranges and the URI for each.
///
/// No other scheme is ever found, and a `www.` or e-mail address that is part of one written with
/// another scheme (`ftp://www.example.com`, `smb://admin@example.org`) is not taken out of it:
/// it would open with a scheme the text doesn't say. Brackets inside a web address belong to it
/// when they pair up (`…/wiki/Mercury_(planet)`); an unpaired one ends it.
pub fn find_urls(chars: &[char]) -> Vec<(std::ops::Range<usize>, String)> {
    find_urls_with_scan_observer(chars, |_| {})
}

fn stops_web(c: char) -> bool {
    c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'' | '[' | ']' | '{' | '}')
}

/// Parenthesis pairs over a rolling lookahead. A later candidate inside an unmatched
/// opening reuses the same lookahead, so nested prefixes cannot force repeated scanning.
#[derive(Default)]
struct WebBrackets {
    base: usize,
    through: usize,
    pairs: Vec<(Option<usize>, usize)>,
    closes: Vec<usize>,
}

impl WebBrackets {
    fn pair(&mut self, chars: &[char], at: usize, limit: usize) -> (Option<usize>, usize) {
        if at < self.base || limit > self.through || self.pairs.is_empty() {
            self.base = at;
            self.through = at.saturating_add(2 * MAX_URL_CHARS);
            let end = self.through.min(chars.len());
            self.pairs.clear();
            self.pairs.resize(end - at, (None, end));
            self.closes.clear();
            let mut stop = end;
            for (offset, &ch) in chars[at..end].iter().enumerate().rev() {
                let absolute = at + offset;
                match ch {
                    ')' => self.closes.push(absolute),
                    '(' => self.pairs[offset] = (self.closes.pop(), stop),
                    ch if stops_web(ch) => {
                        self.closes.clear();
                        stop = absolute;
                    }
                    _ => {}
                }
            }
        }
        self.pairs[at - self.base]
    }
}

enum WebEnd {
    End(usize),
    TooLong(usize),
}

fn scan_web(chars: &[char], start: usize, brackets: &mut WebBrackets, observe: &mut impl FnMut(usize)) -> WebEnd {
    let limit = start.saturating_add(MAX_URL_CHARS);
    let mut at = start;
    while at < limit {
        observe(at - start);
        match chars.get(at).copied() {
            Some('(') => {
                let (mate, stop) = brackets.pair(chars, at, limit);
                if let Some(mate) = mate.filter(|mate| *mate < limit) {
                    observe(mate - start);
                    at = mate + 1;
                    continue;
                }
                observe(stop.min(limit - 1) - start);
                return WebEnd::End(at);
            }
            Some(ch) if ch != ')' && !stops_web(ch) => at += 1,
            _ => return WebEnd::End(at),
        }
    }
    WebEnd::TooLong(at)
}

/// Observe candidate scan offsets and boundaries examined through the lookahead.
pub(crate) fn find_urls_with_scan_observer(chars: &[char], mut observe: impl FnMut(usize)) -> Vec<(std::ops::Range<usize>, String)> {
    let mut out = Vec::new();
    let mut brackets = WebBrackets::default();
    let mut i = 0;
    while let Some(&first) = chars.get(i) {
        let before = i.checked_sub(1).and_then(|j| chars.get(j)).copied();
        if before.is_some_and(char::is_alphanumeric) {
            i += 1;
            continue;
        }
        let begins = |prefix: &[u8]| {
            chars
                .get(i..i + prefix.len())
                .is_some_and(|source| source.iter().zip(prefix).all(|(ch, byte)| ch.eq_ignore_ascii_case(&char::from(*byte))))
        };
        let add_http = first.eq_ignore_ascii_case(&'w') && begins(b"www.") && before.is_none_or(|ch| !"/\\:@.-_~%+=&#".contains(ch));
        let explicit = first.eq_ignore_ascii_case(&'h') && (begins(b"https://") || begins(b"http://"));
        if add_http || explicit {
            let end = match scan_web(chars, i, &mut brackets, &mut observe) {
                WebEnd::End(end) => end,
                WebEnd::TooLong(end) => {
                    i = end;
                    continue;
                }
            };
            let mut candidate = &chars[i..end];
            while candidate.last().is_some_and(|ch| ".,;:!?".contains(*ch)) {
                candidate = &candidate[..candidate.len() - 1];
            }
            if candidate.contains(&'.') && candidate.iter().map(|ch| ch.len_utf8()).sum::<usize>() > 6 {
                let mut address = if add_http { String::from("http://") } else { String::new() };
                address.extend(candidate);
                out.push((i..i + candidate.len(), address));
                i += candidate.len();
                continue;
            }
        }
        if !matches!(before, Some('/' | '\\'))
            && let Some((end, address)) = email_at(chars, i)
        {
            out.push((i..end, address));
            i = end;
        } else {
            i += 1;
        }
    }
    out
}

/// Create links for found URLs: `(page, quads, uri)` with quads in user space (one link per
/// line rectangle). Returns how many links were added.
pub fn add_many(doc: &mut Document, links: &[(usize, Vec<[f64; 4]>, String)], style: &LinkStyle) -> Result<usize, AnnotError> {
    let pages = page_refs(doc)?;
    let mut validated = Vec::with_capacity(links.len());
    for (page, rects, uri) in links {
        let p = *pages.get(*page).ok_or(AnnotError::NoSuchPage(*page))?;
        let uri = uri.trim();
        if uri.is_empty() {
            return Err(AnnotError::Invalid("type the web address first".into()));
        }
        let areas = rects.iter().copied().map(checked_rect).collect::<Result<Vec<_>, _>>()?;
        validated.push((p, areas, uri));
    }
    let mut pending = Vec::<(ObjRef, Vec<Object>)>::new();
    let mut positions = HashMap::new();
    let mut count = 0;
    for (page, areas, uri) in validated {
        if areas.is_empty() {
            continue;
        }
        let slot = *positions.entry(page).or_insert_with(|| {
            pending.push((page, annots(doc, page)));
            pending.len() - 1
        });
        let mut template = link_template(page, style);
        uri_action(&mut template, uri);
        count += areas.len();
        pending[slot].1.extend(areas.into_iter().map(|r| Object::Ref(insert_link(doc, template.clone(), r))));
    }
    for (page, entries) in pending {
        set_annots(doc, page, entries)?;
    }
    Ok(count)
}
