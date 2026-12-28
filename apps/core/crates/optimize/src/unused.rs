//! Drop exclusively owned page image and form resources whose names are absent from the file.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet, VecDeque};

use craft_pdf::cos::{Dict, Document, ObjRef, Object, Stream};

use crate::{OptimizeError, Stage};

const DECODE_LIMIT: usize = 1 << 31;
const CHECK_INTERVAL: usize = 64 << 20;
const DIRECT_DEPTH: usize = 128;

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum Location {
    Xobjects(ObjRef),
    Resources(ObjRef),
    Page(ObjRef),
}

#[derive(Clone, Copy)]
enum Role {
    Ordinary = 1,
    Picture = 2,
    Xobjects = 4,
}

impl Role {
    fn field(self, key: &[u8]) -> Self {
        match (self, key) {
            (Self::Xobjects, _) | (_, b"SMask" | b"Mask" | b"Thumb" | b"Image") => Self::Picture,
            (_, b"XObject") => Self::Xobjects,
            _ => Self::Ordinary,
        }
    }
}

#[derive(Default)]
struct Occurrences {
    references: usize,
    roles: u8,
}

#[derive(Default)]
struct Inventory {
    objects: HashMap<u32, Occurrences>,
    scan: VecDeque<(ObjRef, Role, bool)>,
    incomplete: bool,
}

impl Inventory {
    fn walk(doc: &Document) -> Self {
        let mut inventory = Self::default();
        for (_, object) in doc.trailer().iter() {
            inventory.visit(object, Role::Ordinary, true, 0);
        }
        while let Some((reference, role, counts)) = inventory.scan.pop_front() {
            inventory.visit(&doc.get(reference), role, counts, 0);
        }
        inventory
    }

    fn visit(&mut self, object: &Object, role: Role, count: bool, depth: usize) {
        if depth > DIRECT_DEPTH {
            self.incomplete = true;
            return;
        }
        let record = match object {
            Object::Ref(reference) => {
                let occurrence = self.objects.entry(reference.num).or_default();
                if count {
                    occurrence.references = occurrence.references.saturating_add(1);
                }
                if occurrence.roles & role as u8 == 0 {
                    let first = occurrence.roles == 0;
                    occurrence.roles |= role as u8;
                    self.scan.push_back((*reference, role, first));
                }
                return;
            }
            Object::Array(entries) => {
                for entry in entries {
                    self.visit(entry, role, count, depth + 1);
                }
                return;
            }
            Object::Dict(dictionary) => dictionary,
            Object::Stream(stream) => &stream.dict,
            _ => return,
        };
        for (key, entry) in record.iter() {
            self.visit(entry, role.field(key), count, depth + 1);
        }
    }

    fn owned(&self, reference: ObjRef) -> bool {
        self.objects.get(&reference.num).is_some_and(|object| object.references == 1)
    }

    fn picture_only(&self, number: u32) -> bool {
        self.objects.get(&number).is_some_and(|object| object.roles == Role::Picture as u8)
    }
}

struct Candidate {
    location: Location,
    names: Vec<Vec<u8>>,
}

fn page_resources(doc: &Document, number: ObjRef, inventory: &Inventory) -> Option<Candidate> {
    let page = doc.get(number);
    let page = page.as_dict()?;
    if page.name(b"Type") != Some(b"Page") || page.contains(b"Kids") {
        return None;
    }
    let external;
    let (mut owner, resources) = match page.get(b"Resources")? {
        Object::Dict(resources) => (Location::Page(number), resources),
        Object::Ref(reference) if inventory.owned(*reference) => {
            external = doc.get(*reference);
            (Location::Resources(*reference), external.as_dict()?)
        }
        _ => return None,
    };
    let indirect;
    let xobjects = match resources.get(b"XObject")? {
        Object::Dict(resources) => resources,
        Object::Ref(reference) if inventory.owned(*reference) => {
            owner = Location::Xobjects(*reference);
            indirect = doc.get(*reference);
            indirect.as_dict()?
        }
        _ => return None,
    };
    let names: Vec<_> = xobjects
        .iter()
        .filter_map(|(name, entry)| {
            let keep = if entry.as_ref().is_some() { eligible(&doc.resolve(entry)) } else { eligible(entry) };
            keep.then(|| name.clone())
        })
        .collect();
    (!names.is_empty()).then_some(Candidate { location: owner, names })
}

fn eligible(entry: &Object) -> bool {
    matches!(entry, Object::Stream(stream) if matches!(stream.dict.name(b"Subtype"), Some(b"Form" | b"Image")))
}

struct NameScan {
    remaining: HashSet<Vec<u8>>,
    longest: usize,
    scratch: Vec<u8>,
}

impl NameScan {
    fn new(candidates: &[Candidate]) -> Self {
        let remaining: HashSet<_> = candidates.iter().flat_map(|entry| entry.names.iter().cloned()).collect();
        let longest = remaining.iter().map(Vec::len).max().unwrap_or_default();
        Self { remaining, longest, scratch: Vec::new() }
    }

    fn read(&mut self, mut data: &[u8]) {
        while !self.remaining.is_empty() {
            let Some(slash) = data.iter().position(|&byte| byte == b'/') else { break };
            let suffix = &data[slash + 1..];
            let end = suffix
                .iter()
                .position(|byte| {
                    matches!(
                        byte,
                        b'\0' | b'\t' | b'\n' | b'\x0c' | b'\r' | b' ' | b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
                    )
                })
                .unwrap_or(suffix.len());
            let raw = &suffix[..end];
            data = &suffix[end..];
            if raw.len() > self.longest.saturating_mul(3) {
                continue;
            }
            if !raw.contains(&b'#') {
                self.remaining.remove(raw);
                continue;
            }
            self.scratch.clear();
            let mut i = 0;
            while let Some(&byte) = raw.get(i) {
                if self.scratch.len() == self.longest {
                    break;
                }
                if byte == b'#'
                    && let Some(&[a, b]) = raw.get(i + 1..i + 3)
                    && let Some(decoded) = digit(a).zip(digit(b)).map(|(a, b)| a << 4 | b)
                {
                    self.scratch.push(decoded);
                    i += 3;
                } else {
                    self.scratch.push(byte);
                    i += 1;
                }
            }
            if i == raw.len() {
                self.remaining.remove(self.scratch.as_slice());
            }
        }
    }
}

fn digit(byte: u8) -> Option<u8> {
    match byte.to_ascii_lowercase() {
        byte @ b'0'..=b'9' => Some(byte - b'0'),
        byte @ b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    }
}

struct StreamPolicy {
    encrypted: bool,
    unencrypted_metadata: bool,
}

impl StreamPolicy {
    fn of(doc: &Document) -> Self {
        let encryption = doc.trailer().get(b"Encrypt");
        let unencrypted_metadata = encryption.is_some_and(|entry| {
            let encryption = doc.resolve(entry);
            matches!(encryption.as_dict().and_then(|dict| dict.get(b"EncryptMetadata")), Some(Object::Bool(false)))
        });
        Self { encrypted: encryption.is_some(), unencrypted_metadata }
    }

    fn open<'a>(&self, stream: &'a Stream, picture_only: bool, limit: usize) -> Result<Option<Cow<'a, [u8]>>, ()> {
        let dictionary = &stream.dict;
        if dictionary.contains(b"F")
            || dictionary.contains(b"DP")
            || self.encrypted
                && match dictionary.name(b"Type") {
                    Some(b"XRef") => true,
                    Some(b"Metadata") => self.unencrypted_metadata,
                    _ => false,
                }
        {
            return Err(());
        }
        let mut filter_count = 0;
        let mut image_codec = false;
        let mut filter = |name: &[u8]| {
            filter_count += 1;
            image_codec |= matches!(name, b"DCTDecode" | b"DCT" | b"JPXDecode" | b"JBIG2Decode" | b"CCITTFaxDecode" | b"CCF");
            name != b"Crypt"
        };
        match dictionary.get(b"Filter") {
            None => {}
            Some(Object::Name(name)) if filter(name) => {}
            Some(Object::Array(filters)) if filters.iter().all(|entry| entry.as_name().is_some_and(&mut filter)) => {}
            _ => return Err(()),
        }
        if matches!(dictionary.get(b"DecodeParms"), Some(Object::Ref(_))) {
            return Err(());
        }
        if image_codec {
            return (picture_only && dictionary.name(b"Subtype") == Some(b"Image")).then_some(None).ok_or(());
        }
        let direct = |object: &Object| match object {
            Object::Null => true,
            Object::Dict(parameters) => parameters.iter().all(|(_, value)| matches!(value, Object::Int(_))),
            _ => false,
        };
        let params = dictionary.get(b"DecodeParms");
        match params {
            None => {}
            Some(param @ (Object::Dict(_) | Object::Null)) if filter_count == 1 && direct(param) => {}
            Some(Object::Array(list)) if filter_count == list.len() && list.iter().all(direct) => {}
            _ => return Err(()),
        }
        if dictionary.get(b"Filter").is_none() && params.is_none() {
            return (stream.raw.len() <= limit).then_some(Some(Cow::Borrowed(stream.raw.as_ref()))).ok_or(());
        }
        stream.decoded_strict_within(limit).map(|bytes| Some(Cow::Owned(bytes))).map_err(|_| ())
    }
}

impl Candidate {
    fn prune(self, doc: &mut Document, absent: &HashSet<Vec<u8>>) -> Result<usize, OptimizeError> {
        let names: Vec<_> = self.names.into_iter().filter(|name| absent.contains(name)).collect();
        if names.is_empty() {
            return Ok(0);
        }
        let edit = |dictionary: &mut Dict| {
            for name in &names {
                dictionary.remove(name);
            }
        };
        let descend = |dictionary: &mut Dict| {
            if let Some(Object::Dict(resources)) = dictionary.get_mut(b"XObject") {
                edit(resources);
            }
        };
        match self.location {
            Location::Xobjects(reference) => doc.update_dict(reference, edit)?,
            Location::Resources(reference) => doc.update_dict(reference, descend)?,
            Location::Page(reference) => doc.update_dict(reference, |page| {
                if let Some(Object::Dict(resources)) = page.get_mut(b"Resources") {
                    descend(resources);
                }
            })?,
        }
        Ok(names.len())
    }
}

pub(crate) fn remove_unused(doc: &mut Document, pages: &[ObjRef], progress: &mut dyn FnMut(Stage) -> bool) -> Result<usize, OptimizeError> {
    let inventory = Inventory::walk(doc);
    if inventory.incomplete {
        return Ok(0);
    }
    let mut selected = HashSet::new();
    let candidates: Vec<_> =
        pages.iter().filter_map(|&page| page_resources(doc, page, &inventory)).filter(|candidate| selected.insert(candidate.location)).collect();
    if candidates.is_empty() {
        return Ok(0);
    }

    let policy = StreamPolicy::of(doc);
    let mut scanner = NameScan::new(&candidates);
    let mut analyzed = 0;
    let mut heartbeat = CHECK_INTERVAL;
    for number in doc.object_numbers().into_iter().filter(|number| inventory.objects.contains_key(number)) {
        if scanner.remaining.is_empty() {
            return Ok(0);
        }
        let value = doc.get(ObjRef::new(number, doc.generation(number)));
        let Object::Stream(stream) = &*value else { continue };
        let payload = match policy.open(stream, inventory.picture_only(number), DECODE_LIMIT - analyzed) {
            Ok(Some(payload)) => payload,
            Ok(None) => continue,
            Err(()) => return Ok(0),
        };
        analyzed += payload.len();
        if analyzed >= heartbeat {
            heartbeat = analyzed.saturating_add(CHECK_INTERVAL);
            if !progress(Stage::CleanUp) {
                return Err(OptimizeError::Cancelled);
            }
        }
        scanner.read(&payload);
    }
    candidates.into_iter().try_fold(0, |removed, candidate| Ok(removed + candidate.prune(doc, &scanner.remaining)?))
}
