//! Give embedded fonts unique identities before handing PDF pages to Windows.

use std::{collections::HashMap, sync::Arc};

use crate::PrintError;
use craft_pdf::cos::{DecodeBudget, Dict, Document, ObjRef, Object, SaveOptions, Stream, write_full};

pub const RENAME_FOR_SPOOLER: bool = cfg!(windows);
const PROGRAM_LIMIT: usize = 64 << 20;
const TOTAL_LIMIT: usize = 512 << 20;
const IDENTITY: &[u16] = &[1, 3, 4, 6, 16, 18, 20, 21, 25];

#[derive(Clone, Copy)]
enum Destination {
    Font(ObjRef),
    Descriptor(ObjRef),
    Composite(ObjRef),
    Inline(ObjRef),
    IndirectArray(ObjRef),
}

struct Rewrite {
    stream: ObjRef,
    true_type: bool,
    destinations: Vec<Destination>,
}

#[derive(Default)]
struct Inventory {
    lookup: HashMap<ObjRef, usize>,
    plans: Vec<Rewrite>,
}

impl Inventory {
    fn record(&mut self, doc: &Document, font: &Dict, name_sites: &[Destination]) {
        if !font.name(b"Subtype").is_some_and(|kind| matches!(kind, b"TrueType" | b"Type1" | b"MMType1" | b"CIDFontType0" | b"CIDFontType2")) {
            return;
        }
        let Some(descriptor) = font.get(b"FontDescriptor") else { return };
        let Some(dict) = doc.dict(descriptor) else { return };
        let (stream, true_type) = if let Some(reference) = dict.reference(b"FontFile2") {
            (reference, true)
        } else {
            let Some(reference) = dict.reference(b"FontFile3") else { return };
            if !matches!(doc.get(reference).as_ref(), Object::Stream(stream) if stream.dict.name(b"Subtype") == Some(b"OpenType")) {
                return;
            }
            (reference, false)
        };
        let index = *self.lookup.entry(stream).or_insert_with(|| {
            let index = self.plans.len();
            self.plans.push(Rewrite { stream, true_type, destinations: Vec::new() });
            index
        });
        let plan = &mut self.plans[index];
        plan.destinations.extend_from_slice(name_sites);
        if let Some(id) = descriptor.as_ref() {
            plan.destinations.push(Destination::Descriptor(id));
        }
    }

    fn discover(doc: &Document) -> Self {
        let mut inventory = Self::default();
        let mut pending = Vec::new();
        for (id, value) in doc.scan_objects() {
            let Object::Dict(font) = value.as_ref() else { continue };
            if font.name(b"Subtype") != Some(b"Type0") {
                inventory.record(doc, font, &[Destination::Font(id)]);
                continue;
            }
            let Some(source) = font.get(b"DescendantFonts") else { continue };
            let array = doc.resolve(source);
            match array.as_array().and_then(|items| items.first()) {
                Some(Object::Dict(child)) => {
                    let site = source.as_ref().map_or(Destination::Inline(id), Destination::IndirectArray);
                    inventory.record(doc, child, &[Destination::Composite(id), site]);
                }
                Some(Object::Ref(child)) => pending.push((id, *child)),
                _ => {}
            }
        }
        // Associate composite font names after simple-font discovery, so a parent
        // listed first still takes its child's existing program order.
        let mut by_font = HashMap::new();
        for (index, plan) in inventory.plans.iter().enumerate() {
            for site in &plan.destinations {
                if let Destination::Font(id) = site {
                    by_font.insert(*id, index);
                }
            }
        }
        for (parent, child) in pending {
            if let Some(&index) = by_font.get(&child) {
                inventory.plans[index].destinations.push(Destination::Composite(parent));
            }
        }
        inventory
    }
}

pub fn distinct(pdf: &[u8]) -> Result<Option<Vec<u8>>, PrintError> {
    distinct_within(pdf, &mut DecodeBudget::new(TOTAL_LIMIT, 0))
}

pub(crate) fn distinct_within(pdf: &[u8], budget: &mut DecodeBudget) -> Result<Option<Vec<u8>>, PrintError> {
    let mut doc = Document::open(Arc::new(pdf.to_vec()))?;
    let inventory = Inventory::discover(&doc);
    let mut rewritten = false;
    for (index, plan) in inventory.plans.into_iter().enumerate() {
        let source = doc.get(plan.stream);
        let Object::Stream(stream) = source.as_ref() else { continue };
        let Ok(decoded) = budget.decode_within(stream, PROGRAM_LIMIT) else { continue };
        let name = format!("BayaPDFPrint{}", index + 1);
        let Some(program) = renamed_sfnt(&decoded, &name) else { continue };
        let mut dictionary = stream.dict.clone();
        dictionary.remove(b"DL");
        if plan.true_type || dictionary.contains(b"Length1") {
            dictionary.set(b"Length1".to_vec(), Object::Int(program.len() as i64));
        }
        doc.set(plan.stream, Object::Stream(Stream::flate(dictionary, &program)));
        for site in plan.destinations {
            update_name(&mut doc, site, name.as_bytes())?;
        }
        rewritten = true;
    }
    if rewritten { Ok(Some(write_full(&doc, &SaveOptions::default())?)) } else { Ok(None) }
}

fn rename(dict: &mut Dict, field: &[u8], identity: &[u8]) {
    let prefix = match dict.name(field).and_then(|name| name.get(..7)) {
        Some([a, b, c, d, e, f, b'+']) if [a, b, c, d, e, f].into_iter().all(u8::is_ascii_uppercase) => {
            dict.name(field).and_then(|name| name.get(..7)).unwrap_or_default()
        }
        _ => &[],
    };
    let mut name = Vec::with_capacity(prefix.len() + identity.len());
    name.extend_from_slice(prefix);
    name.extend_from_slice(identity);
    dict.set(field.to_vec(), Object::Name(name));
}

fn update_name(doc: &mut Document, site: Destination, name: &[u8]) -> Result<(), PrintError> {
    fn font(dictionary: &mut Dict, name: &[u8]) {
        rename(dictionary, b"BaseFont", name);
        if let Some(Object::Dict(descriptor)) = dictionary.get_mut(b"FontDescriptor") {
            rename(descriptor, b"FontName", name);
        }
    }
    fn descendant(value: &mut Object, name: &[u8]) {
        if let Object::Array(items) = value
            && let Some(Object::Dict(child)) = items.first_mut()
        {
            font(child, name);
        }
    }
    match site {
        Destination::Font(id) => doc.update_dict(id, |dictionary| font(dictionary, name))?,
        Destination::Descriptor(id) => doc.update_dict(id, |dictionary| rename(dictionary, b"FontName", name))?,
        Destination::Composite(id) => doc.update_dict(id, |dictionary| rename(dictionary, b"BaseFont", name))?,
        Destination::Inline(id) => doc.update_dict(id, |dictionary| {
            if let Some(child) = dictionary.get_mut(b"DescendantFonts") {
                descendant(child, name);
            }
        })?,
        Destination::IndirectArray(id) => {
            let mut array = doc.get(id).as_ref().clone();
            descendant(&mut array, name);
            doc.set(id, array);
        }
    }
    Ok(())
}

fn word(input: &[u8], at: usize) -> Option<u16> {
    let [hi, lo] = *input.get(at..)?.first_chunk::<2>()?;
    Some(u16::from_be_bytes([hi, lo]))
}

fn long(input: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(*input.get(at..)?.first_chunk::<4>()?))
}

fn sum(input: &[u8]) -> u32 {
    let (words, tail) = input.as_chunks::<4>();
    let mut padded = [0u8; 4];
    padded[..tail.len()].copy_from_slice(tail);
    words.iter().fold(u32::from_be_bytes(padded), |total, &word| total.wrapping_add(u32::from_be_bytes(word)))
}

pub(crate) fn renamed_sfnt(original: &[u8], name: &str) -> Option<Vec<u8>> {
    match original.first_chunk::<4>()? {
        [0, 1, 0, 0] | b"true" | b"OTTO" => {}
        _ => return None,
    }
    let entries = usize::from(word(original, 4)?);
    if entries > 256 {
        return None;
    }
    let directory = original.get(12..12 + entries * 16)?;
    let mut name_slot = None;
    let mut head_offset = None;
    for (index, record) in directory.as_chunks::<16>().0.iter().enumerate() {
        match &record[..4] {
            b"name" => name_slot = Some(12 + index * 16),
            b"head" => head_offset = Some(usize::try_from(long(record, 8)?).ok()?),
            _ => {}
        }
    }
    let name_slot = name_slot?;
    let position = usize::try_from(long(original, name_slot + 8)?).ok()?;
    let size = usize::try_from(long(original, name_slot + 12)?).ok()?;
    let table = encode_names(original.get(position..)?.get(..size)?, name)?;
    let offset = original.len().next_multiple_of(4);
    let mut output = Vec::with_capacity(offset.checked_add(table.len())?);
    output.extend_from_slice(original);
    output.resize(offset, 0);
    let directory = output.get_mut(name_slot + 4..name_slot + 16)?;
    for (slot, field) in directory.as_chunks_mut::<4>().0.iter_mut().zip([sum(&table), u32::try_from(offset).ok()?, u32::try_from(table.len()).ok()?])
    {
        *slot = field.to_be_bytes();
    }
    output.extend_from_slice(&table);
    if let Some(offset) = head_offset {
        let range = offset.checked_add(8)?..offset.checked_add(12)?;
        output.get_mut(range.clone())?.fill(0);
        let checksum = 0xb1b0afba_u32.wrapping_sub(sum(&output));
        output.get_mut(range)?.copy_from_slice(&checksum.to_be_bytes());
    }
    Some(output)
}

struct StringPool {
    data: Vec<u8>,
    interned: HashMap<Vec<u8>, [u16; 2]>,
}

impl StringPool {
    fn place(&mut self, text: &[u8]) -> Option<[u16; 2]> {
        if let Some(&location) = self.interned.get(text) {
            return Some(location);
        }
        let result = [u16::try_from(text.len()).ok()?, u16::try_from(self.data.len()).ok()?];
        self.data.extend_from_slice(text);
        self.interned.insert(text.to_vec(), result);
        Some(result)
    }
}

fn encode_names(table: &[u8], name: &str) -> Option<Vec<u8>> {
    let format = word(table, 0)?;
    let count = usize::from(word(table, 2)?);
    let storage = usize::from(word(table, 4)?);
    let records_end = 6 + count * 12;
    let tags = match format {
        0 => 0,
        1 => usize::from(word(table, records_end)?),
        _ => return None,
    };
    let header_len = records_end + usize::from(format) * 2 + tags * 4;
    if header_len > storage {
        return None;
    }

    let read_original = |record: &[u8]| {
        let length = usize::from(word(record, record.len().checked_sub(4)?)?);
        let offset = usize::from(word(record, record.len().checked_sub(2)?)?);
        table.get(storage..)?.get(offset..)?.get(..length)
    };
    let unicode: Vec<_> = name.encode_utf16().flat_map(u16::to_be_bytes).collect();
    let mut pool = StringPool { data: Vec::new(), interned: HashMap::new() };
    let mut records = Vec::new();
    let offsets = |output: &mut Vec<u8>, words: [u16; 2]| {
        output.extend(words.into_iter().flat_map(u16::to_be_bytes));
    };

    for record in table.get(6..records_end)?.as_chunks::<12>().0 {
        let id = word(record, 6)?;
        let string = if IDENTITY.contains(&id) {
            match (word(record, 0)?, word(record, 2)?) {
                (0, _) | (3, 0 | 1 | 10) => Some(unicode.as_slice()),
                (1, _) if name.is_ascii() => Some(name.as_bytes()),
                _ => None,
            }
        } else {
            read_original(record)
        };
        if let Some(bytes) = string {
            records.extend_from_slice(&record[..8]);
            offsets(&mut records, pool.place(bytes)?);
        }
    }
    let count = u16::try_from(records.len() / 12).ok()?;
    if format == 1 {
        records.extend_from_slice(&u16::try_from(tags).ok()?.to_be_bytes());
        for tag in table.get(records_end + 2..header_len)?.as_chunks::<4>().0 {
            offsets(&mut records, pool.place(read_original(tag)?)?);
        }
    }
    let start = u16::try_from(6 + records.len()).ok()?;
    let mut output = Vec::with_capacity(usize::from(start) + pool.data.len());
    output.extend([format, count, start].into_iter().flat_map(u16::to_be_bytes));
    output.append(&mut records);
    output.append(&mut pool.data);
    Some(output)
}
