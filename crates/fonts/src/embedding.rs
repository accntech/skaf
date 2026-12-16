//! Check font permissions and prepare a PDF Type 0 resource before touching the document.
use craft_pdf::cos::{Dict, Document, ObjRef, Object};
use craft_pdf::fonts::wire::{self, CidMapping, FontDescriptorSpec, build_cid_encoding_cmap, build_to_unicode_cmap, font_program_stream};
use skrifa::{
    FontRef, GlyphId, MetadataProvider,
    instance::{LocationRef, Size},
    raw::TableProvider,
    string::StringId,
};
use std::collections::{BTreeMap, HashMap};
const MAX_CIDS: usize = 65534;
const MAX_PROGRAM_DECODES: usize = 16;
const MAX_NAME_BYTES: usize = 1024 * 1024;

pub fn face_key(name: &str) -> String {
    let plain = name.rsplit_once('+').map_or(name, |(_, n)| n);
    plain.bytes().filter(u8::is_ascii_alphanumeric).map(|b| char::from(b.to_ascii_lowercase())).collect()
}
pub fn matching_faces(name: &str) -> Vec<&'static crate::EmbeddedFace> {
    let wanted = face_key(name);
    crate::CRAFT_FONTS.iter().filter(|face| wanted == face_key(face.family) || wanted == face_key(&face.name())).collect()
}
pub fn covers(bytes: &[u8], text: &str) -> bool {
    let Ok(font) = FontRef::new(bytes) else { return false };
    let map = font.charmap();
    text.chars().all(|ch| matches!(ch, '\r' | '\n') || map.map(ch).is_some_and(|id| id.to_u32() > 0))
}

fn checked(data: &[u8]) -> Result<FontRef<'_>, String> {
    if data.len() > 16 * 1024 * 1024 {
        return Err("the selected font exceeds 16 MiB".into());
    }
    let font = FontRef::new(data).map_err(|_| "a standalone TrueType or OpenType font is required")?;
    if font.fvar().is_ok() {
        return Err("select a static instance of this variable font before embedding".into());
    }
    let outlines = font.glyf().is_ok() || font.cff().is_ok();
    if !outlines || font.hhea().is_err() || font.hmtx().is_err() || font.head().is_err() {
        return Err("font outline or advance tables are missing".into());
    }
    if let Ok(table) = font.os2() {
        let flags = table.fs_type();
        // Editable takes precedence over read-only bits. We always embed whole programs.
        if flags & 0x0200 != 0 || (flags & 0x08 == 0 && flags & 0x06 != 0) {
            return Err("this font's embedding permissions prohibit editable outline embedding".into());
        }
    }
    let info = font.metrics(Size::unscaled(), LocationRef::default());
    let mut count = 0;
    for (_, glyph) in font.charmap().mappings() {
        count += 1;
        if count > MAX_CIDS {
            return Err("too many Unicode mappings for one PDF font".into());
        }
        if glyph.to_u32() >= u32::from(info.glyph_count) {
            return Err("a Unicode entry points outside the font".into());
        }
    }
    if count == 0 || info.units_per_em == 0 {
        return Err("empty Unicode map or zero units per em".into());
    }
    Ok(font)
}
pub fn validate(bytes: &[u8]) -> Result<(), String> {
    checked(bytes).map(drop)
}

fn label(font: &FontRef<'_>, id: StringId) -> Option<String> {
    let mut records = font.localized_strings(id);
    let first = records.next()?;
    let chosen = if first.language() == Some("en") { first } else { records.find(|name| name.language() == Some("en")).unwrap_or(first) };
    let text = chosen.to_string();
    (1..=128).contains(&text.len()).then_some(text)
}
fn family_name(font: &FontRef<'_>) -> Result<String, String> {
    label(font, StringId::FAMILY_NAME).ok_or_else(|| "the font has no family name".into())
}
pub fn names(bytes: &[u8]) -> Result<(String, String), String> {
    let font = checked(bytes)?;
    let family = family_name(&font)?;
    let ps = label(&font, StringId::POSTSCRIPT_NAME).unwrap_or_else(|| family.replace(' ', ""));
    Ok((family, ps))
}

fn any_name_record(font: &FontRef<'_>, ids: &[StringId], found: impl Fn(&str) -> bool) -> Option<bool> {
    let mut allowance = MAX_NAME_BYTES;
    for &tag in ids {
        for record in font.localized_strings(tag) {
            let value = record.to_string();
            allowance = allowance.checked_sub(value.len().max(1))?;
            if found(&value) {
                return Some(true);
            }
        }
    }
    Some(false)
}
pub fn validate_document_input(bytes: &[u8]) -> Result<(), String> {
    let font = checked(bytes)?;
    let key = face_key(&family_name(&font)?);
    let excluded = ["sourcehan", "sourceserif", "sourcesans", "notosanscjk", "notoserifcjk"];
    if excluded.into_iter().any(|prefix| key.starts_with(prefix)) {
        return Err("this font family is excluded by the project's asset policy".into());
    }
    let attribution = [StringId::COPYRIGHT_NOTICE, StringId::MANUFACTURER];
    if any_name_record(&font, &attribution, |value| value.as_bytes().windows(5).any(|w| w.eq_ignore_ascii_case(b"adobe"))) != Some(false) {
        return Err("Adobe-authored font assets are excluded by the project's asset policy".into());
    }
    let approved = ["SIL OPEN FONT", "SIL Open Font", "Apache License", "Ubuntu Font Licence", "Bitstream Vera", "MIT License"];
    if any_name_record(&font, &[StringId::LICENSE_DESCRIPTION], |value| approved.iter().any(|phrase| value.contains(phrase))) != Some(true) {
        return Err("select an openly licensed font whose name table declares its licence (OFL, Apache, Ubuntu, Bitstream Vera or MIT)".into());
    }
    Ok(())
}

/// Cache only candidates that can be font programs. Keep scans of unrelated
/// document objects independent of the number of fonts already installed.
struct ProgramMatch<'a> {
    target: &'a [u8],
    seen: HashMap<ObjRef, bool>,
    decodes: usize,
}
impl<'a> ProgramMatch<'a> {
    fn new(target: &'a [u8]) -> Self {
        Self { target, seen: HashMap::new(), decodes: 0 }
    }
    fn matches(&mut self, doc: &Document, key: ObjRef, value: &Object) -> bool {
        if let Some(&hit) = self.seen.get(&key) {
            return hit;
        }
        let Object::Stream(stream) = value else { return false };
        if self.decodes >= MAX_PROGRAM_DECODES || !stream.dict.contains(b"PCFullFont") {
            return false;
        }
        let length = stream.dict.get(b"Length1").and_then(|v| doc.resolve(v).as_int()).and_then(|n| usize::try_from(n).ok());
        if length != Some(self.target.len()) {
            return false;
        }
        self.decodes += 1;
        let same = stream.decoded_within(self.target.len()).is_ok_and(|data| self.target == data.as_slice());
        self.seen.insert(key, same);
        same
    }
}
struct Installed {
    key: String,
    top: Dict,
    child: Dict,
    program: ObjRef,
}
fn installed<'a>(doc: &'a Document, fonts: &'a Dict) -> impl Iterator<Item = Installed> + 'a {
    fonts.iter().filter(|(k, _)| k.starts_with(b"PCFull")).take(256).filter_map(move |(k, v)| {
        let key = std::str::from_utf8(k).ok()?.to_owned();
        let top = doc.dict(v)?;
        let descendants = doc.resolve(top.get(b"DescendantFonts")?);
        let child = doc.dict(descendants.as_array()?.first()?)?;
        let spec = doc.dict(child.get(b"FontDescriptor")?)?;
        let program = [b"FontFile2", b"FontFile3"].into_iter().find_map(|kind| spec.get(kind)?.as_ref())?;
        Some(Installed { key, top, child, program })
    })
}
fn existing_program(doc: &Document, fonts: &Dict, matcher: &mut ProgramMatch<'_>) -> Option<Object> {
    for entry in installed(doc, fonts) {
        if matcher.matches(doc, entry.program, &doc.get(entry.program)) {
            return Some(Object::Ref(entry.program));
        }
    }
    for (key, value) in doc.scan_objects().take(8192) {
        if matcher.matches(doc, key, &value) {
            return Some(Object::Ref(key));
        }
        if matcher.decodes >= MAX_PROGRAM_DECODES {
            break;
        }
    }
    None
}
fn same_stream(doc: &Document, source: Option<&Object>, wanted: &[u8]) -> bool {
    let Some(value) = source else { return false };
    let resolved = doc.resolve(value);
    let Object::Stream(s) = resolved.as_ref() else { return false };
    s.decoded_within(wanted.len()).is_ok_and(|decoded| decoded == wanted)
}
pub fn embed(doc: &mut Document, fonts: &mut Dict, bytes: &[u8], family: &str) -> Result<String, String> {
    let font = checked(bytes)?;
    let pairs: Vec<_> = font
        .charmap()
        .mappings()
        .filter_map(|(code, glyph)| {
            let scalar = char::from_u32(code)?;
            (glyph.to_u32() != 0).then(|| (scalar.to_string(), glyph))
        })
        .collect();
    install(doc, fonts, bytes, font, family, &pairs)
}
pub fn embed_mapping(doc: &mut Document, fonts: &mut Dict, bytes: &[u8], family: &str, mappings: &[(String, GlyphId)]) -> Result<String, String> {
    install(doc, fonts, bytes, checked(bytes)?, family, mappings)
}
fn install(
    doc: &mut Document,
    fonts: &mut Dict,
    bytes: &[u8],
    font: FontRef<'_>,
    family: &str,
    pairs: &[(String, GlyphId)],
) -> Result<String, String> {
    let name: String = family.chars().filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-')).take(129).collect();
    if name.is_empty() || name.len() > 128 || family.len() > 4096 {
        return Err("the font family name is invalid".into());
    }
    let mut budget = 32usize << 20;
    if pairs.len() > MAX_CIDS {
        return Err("shaped font mapping exceeds its budget".into());
    }
    let cff = font.glyf().is_err();
    let info = font.metrics(Size::unscaled(), LocationRef::default());
    let bounds = info.bounds.ok_or("font has no outline bounds")?;
    let factor = 1000. / f64::from(info.units_per_em);
    let scaled = |n: f32| f64::from(n) * factor;
    let metrics = font.glyph_metrics(Size::unscaled(), LocationRef::default());
    let mut entries = Vec::with_capacity(pairs.len());
    for (cid, (text, id)) in (1u16..).zip(pairs) {
        if text.len() > budget.min(4096) {
            return Err("shaped font mapping exceeds its budget".into());
        }
        budget -= text.len();
        let glyph = u16::try_from(id.to_u32()).map_err(|_| "font glyph limit")?;
        if glyph == 0 || glyph >= info.glyph_count {
            return Err("font contains an unavailable shaped glyph".into());
        }
        let width = scaled(metrics.advance_width(*id).unwrap_or_default());
        if !(0.0..=16000.).contains(&width) {
            return Err("font contains an invalid advance".into());
        }
        entries.push(CidMapping { cid, glyph, width, unicode: text });
    }
    let unicode = build_to_unicode_cmap(&entries).into_bytes();
    let encoding = cff.then(|| build_cid_encoding_cmap(&entries).into_bytes());
    let mut ids = Vec::new();
    if !cff {
        ids.reserve((entries.len() + 1) * 2);
        ids.extend_from_slice(&[0, 0]);
        for item in &entries {
            ids.extend_from_slice(&item.glyph.to_be_bytes());
        }
    }
    let mut matcher = ProgramMatch::new(bytes);
    for resource in installed(doc, fonts) {
        if resource.top.name(b"BaseFont") != Some(name.as_bytes()) {
            continue;
        }
        let map = if cff { resource.top.get(b"Encoding") } else { resource.child.get(b"CIDToGIDMap") };
        if same_stream(doc, map, encoding.as_deref().unwrap_or(&ids))
            && same_stream(doc, resource.top.get(b"ToUnicode"), &unicode)
            && matcher.matches(doc, resource.program, &doc.get(resource.program))
        {
            return Ok(resource.key);
        }
    }
    let key =
        (0..=fonts.iter().count()).map(|index| format!("PCFull{index}")).find(|id| !fonts.contains(id.as_bytes())).ok_or("font resource limit")?;
    let mut advances = BTreeMap::new();
    let mut widths = Vec::new();
    if cff {
        advances.extend(entries.iter().map(|m| (m.glyph, m.width)));
    } else {
        widths.extend(entries.iter().map(|m| Object::Real(m.width)));
    }
    let program = existing_program(doc, fonts, &mut matcher).unwrap_or_else(|| font_program_stream(doc, bytes, cff));
    let descriptor = wire::build_font_descriptor(&FontDescriptorSpec {
        font_name: &name,
        family,
        program,
        cff,
        bbox: [bounds.x_min, bounds.y_min, bounds.x_max, bounds.y_max].map(scaled),
        ascent: scaled(info.ascent),
        descent: scaled(info.descent),
        cap_height: scaled(info.cap_height.unwrap_or(info.ascent)),
        italic_angle: f64::from(info.italic_angle),
    });
    let details = Object::Ref(doc.add(Object::Dict(descriptor)));
    let child = wire::build_cid_font_dict(doc, &name, details, cff, advances, ids, widths);
    let link = Object::Ref(doc.add(Object::Dict(child)));
    let composite = wire::build_type0_font_dict(doc, &name, link, encoding, unicode);
    let reference = doc.add(Object::Dict(composite));
    fonts.set(key.as_bytes().to_vec(), Object::Ref(reference));
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::Metrics;
    use craft_pdf::cos::Stream;
    use craft_pdf::fonts::wire::{build_cid_font_dict, build_font_descriptor, build_type0_font_dict};

    /// Offset of a table in an sfnt, from its table directory.
    fn table(bytes: &[u8], tag: &[u8; 4]) -> usize {
        let count = usize::from(u16::from_be_bytes([bytes[4], bytes[5]]));
        (0..count)
            .map(|i| 12 + 16 * i)
            .find(|&r| &bytes[r..r + 4] == tag)
            .map(|r| u32::from_be_bytes(bytes[r + 8..r + 12].try_into().unwrap()) as usize)
            .unwrap()
    }

    /// The bundled Inter with its OS/2 `fsType` replaced.
    fn inter_with_fs_type(fs_type: u16) -> Vec<u8> {
        let mut bytes = include_bytes!("../../../assets/fonts/Inter-Regular.ttf").to_vec();
        let os2 = table(&bytes, b"OS/2");
        bytes[os2 + 8..os2 + 10].copy_from_slice(&fs_type.to_be_bytes());
        bytes
    }

    #[test]
    fn several_embedding_bits_resolve_to_the_least_restrictive() {
        // The TeX Gyre faces: Preview & Print and Editable.
        assert!(validate(&inter_with_fs_type(0x000C)).is_ok());
        assert!(validate(&inter_with_fs_type(0x000A)).is_ok(), "Editable over Restricted");
        assert!(validate(&inter_with_fs_type(0x0000)).is_ok(), "Installable");
        assert!(validate(&inter_with_fs_type(0x0008)).is_ok());
        assert!(validate(&inter_with_fs_type(0x0108)).is_ok(), "no subsetting: the full program is embedded anyway");
        for refused in [0x0002, 0x0004, 0x0006, 0x0208, 0x0200] {
            assert!(validate(&inter_with_fs_type(refused)).is_err(), "{refused:#06x}");
        }
    }

    #[test]
    fn full_unicode_embedding_keeps_outlines_advances_and_roundtrip_codes() {
        let bytes = include_bytes!("../../../assets/fonts/Inter-Regular.ttf");
        let mut doc = Document::new_empty();
        let mut fonts = Dict::new();
        let name = embed(&mut doc, &mut fonts, bytes, "Inter").unwrap();
        let font = doc.dict(fonts.get(name.as_bytes()).unwrap()).unwrap();
        let m = Metrics::from_dict(&doc, &font);
        let text = "Aé ΩЖ €";
        let codes = m.encode(text).unwrap();
        assert_eq!(m.decode(&codes), text);
        assert_eq!(crate::pdf::embedded_sfnt(&doc, &font).unwrap(), bytes);
        let sfnt = FontRef::new(bytes).unwrap();
        for (ch, (code, _)) in text.chars().zip(m.codes(&codes)) {
            let gid = sfnt.charmap().map(ch).unwrap();
            let w = sfnt.glyph_metrics(Size::unscaled(), LocationRef::default()).advance_width(gid).unwrap() as f64
                / f64::from(sfnt.metrics(Size::unscaled(), LocationRef::default()).units_per_em);
            assert!((m.width(code) - w).abs() < 1e-8);
        }
        let before = doc.object_numbers().len();
        assert!(embed(&mut doc, &mut fonts, b"broken font", "Broken").is_err());
        assert!(embed_mapping(&mut doc, &mut fonts, bytes, "Inter", &[("X".into(), skrifa::GlyphId::new(65_535))]).is_err());
        assert_eq!(doc.object_numbers().len(), before);
        let programs = || doc.scan_objects().filter(|(_, o)| matches!(o.as_ref(), Object::Stream(s) if s.dict.get(b"PCFullFont").is_some())).count();
        assert_eq!(programs(), 1);
        let mut second = Dict::new();
        embed(&mut doc, &mut second, bytes, "Inter").unwrap();
        assert_eq!(doc.scan_objects().filter(|(_, o)| matches!(o.as_ref(), Object::Stream(s) if s.dict.get(b"PCFullFont").is_some())).count(), 1);
        assert_eq!(face_key("ABCDEF+Droid-Sans-Fallback"), face_key("Droid Sans Fallback"));
    }

    #[test]
    fn licence_policy_reads_name_records_one_at_a_time() {
        use skrifa::string::StringId;
        let bytes = include_bytes!("../../../assets/fonts/Inter-Regular.ttf");
        assert!(validate_document_input(bytes).is_ok(), "an OFL font passes");
        let face = FontRef::new(bytes).unwrap();
        assert_eq!(any_name_record(&face, &[StringId::LICENSE_DESCRIPTION], |t| t.contains("SIL Open Font")), Some(true));
        assert_eq!(any_name_record(&face, &[StringId::LICENSE_DESCRIPTION], |_| false), Some(false));
        assert_eq!(any_name_record(&face, &[], |_| true), Some(false), "no ids, no records");
    }

    #[test]
    fn embedding_the_same_text_again_reuses_its_resource_and_program() {
        let bytes = include_bytes!("../../../assets/fonts/Inter-Regular.ttf");
        let face = FontRef::new(bytes).unwrap();
        let glyph = |c| face.charmap().map(c).unwrap();
        let programs = |doc: &Document| {
            doc.scan_objects().filter(|(_, o)| matches!(o.as_ref(), Object::Stream(s) if s.dict.get(b"PCFullFont").is_some())).count()
        };
        // Objects before the program push it past the first 8192 that the document-wide search reads.
        let mut doc = Document::new_empty();
        for _ in 0..9000 {
            doc.add(Object::Null);
        }
        let mut fonts = Dict::new();
        let full = embed(&mut doc, &mut fonts, bytes, "Inter").unwrap();
        let objects = doc.scan_objects().count();
        assert_eq!(embed(&mut doc, &mut fonts, bytes, "Inter").unwrap(), full, "the same embedding is the same resource");
        let shaped = [("fi".to_string(), glyph('f')), ("é".to_string(), glyph('é'))];
        let first = embed_mapping(&mut doc, &mut fonts, bytes, "Inter", &shaped).unwrap();
        assert_ne!(first, full, "another mapping is another resource");
        assert_eq!(embed_mapping(&mut doc, &mut fonts, bytes, "Inter", &shaped).unwrap(), first);
        assert_eq!(embed_mapping(&mut doc, &mut fonts, bytes, "Inter", &shaped[..1]).map(|r| r != first), Ok(true), "a different mapping");
        assert_eq!(programs(&doc), 1, "one program for every mapping");
        assert_eq!(fonts.iter().count(), 3);
        assert!(doc.scan_objects().count() > objects);
        // Another writer may have compressed the streams since; the page still recognises them.
        for (r, o) in doc.scan_objects().collect::<Vec<_>>() {
            if let Object::Stream(st) = o.as_ref()
                && st.dict.get(b"Filter").is_none()
            {
                let data = st.decoded().unwrap();
                doc.set(r, Object::Stream(Stream::flate(st.dict.clone(), &data)));
            }
        }
        let objects = doc.scan_objects().count();
        assert_eq!(embed(&mut doc, &mut fonts, bytes, "Inter").unwrap(), full);
        assert_eq!(embed_mapping(&mut doc, &mut fonts, bytes, "Inter", &shaped).unwrap(), first);
        assert_eq!(doc.scan_objects().count(), objects, "nothing new is written");
        // A different program under the same name is not taken for this one.
        let other = include_bytes!("../../../assets/fonts/Inter-Medium.ttf");
        let mut more = fonts.clone();
        let medium = embed(&mut doc, &mut more, other, "Inter").unwrap();
        assert!(!fonts.contains(medium.as_bytes()), "{medium} is new");
        assert_eq!(programs(&doc), 2);
    }

    #[test]
    fn the_program_search_decodes_each_candidate_once_and_few_in_all() {
        let bytes = b"the program".as_slice();
        let decoy = |doc: &mut Document| {
            let mut d = Dict::new();
            d.set(b"PCFullFont".to_vec(), Object::Bool(true));
            d.set(b"Length1".to_vec(), Object::Int(bytes.len() as i64));
            doc.add(Object::Stream(Stream::flate(d, &[0; 4096])))
        };
        let resource = |doc: &mut Document, program: ObjRef| {
            let mut descriptor = Dict::new();
            descriptor.set(b"FontFile2".to_vec(), Object::Ref(program));
            let mut cid = Dict::new();
            cid.set(b"FontDescriptor".to_vec(), Object::Dict(descriptor));
            let mut top = Dict::new();
            top.set(b"DescendantFonts".to_vec(), Object::Array(vec![Object::Dict(cid)]));
            doc.add(Object::Dict(top))
        };
        // 200 resources sharing one decoy program decode it once.
        let mut doc = Document::new_empty();
        let shared = decoy(&mut doc);
        let mut fonts = Dict::new();
        for i in 0..200 {
            let r = resource(&mut doc, shared);
            fonts.set(format!("PCFull{i}").into_bytes(), Object::Ref(r));
        }
        let mut programs = ProgramMatch::new(bytes);
        assert_eq!(existing_program(&doc, &fonts, &mut programs), None);
        assert_eq!(programs.decodes, 1);
        // 100 distinct decoys decode a bounded number of times.
        let mut doc = Document::new_empty();
        let mut fonts = Dict::new();
        for i in 0..100 {
            let program = decoy(&mut doc);
            let r = resource(&mut doc, program);
            fonts.set(format!("PCFull{i}").into_bytes(), Object::Ref(r));
        }
        let mut programs = ProgramMatch::new(bytes);
        assert_eq!(existing_program(&doc, &fonts, &mut programs), None);
        assert_eq!(programs.decodes, MAX_PROGRAM_DECODES);
    }

    #[test]
    fn the_full_program_is_written_compressed_and_another_page_reuses_it() {
        let bytes = include_bytes!("../../../assets/fonts/Inter-Regular.ttf");
        let mut doc = Document::new_empty();
        let mut first = Dict::new();
        embed(&mut doc, &mut first, bytes, "Inter").unwrap();
        let program = || {
            doc.scan_objects()
                .find_map(|(_, o)| match o.as_ref() {
                    Object::Stream(s) if s.dict.get(b"PCFullFont").is_some() => Some(s.clone()),
                    _ => None,
                })
                .unwrap()
        };
        let stream = program();
        assert_eq!(stream.dict.name(b"Filter"), Some(b"FlateDecode".as_slice()));
        assert!(stream.raw.len() < bytes.len(), "{} of {} bytes", stream.raw.len(), bytes.len());
        assert_eq!(stream.decoded().unwrap(), bytes);
        // Another page's resources don't have it, so it is found among the document's objects.
        let objects = doc.scan_objects().count();
        let mut second = Dict::new();
        embed(&mut doc, &mut second, bytes, "Inter").unwrap();
        let programs = doc.scan_objects().filter(|(_, o)| matches!(o.as_ref(), Object::Stream(s) if s.dict.get(b"PCFullFont").is_some())).count();
        assert_eq!(programs, 1, "one program for both pages");
        assert!(doc.scan_objects().count() > objects, "the second page gets its own resource");
    }

    #[test]
    fn custom_cmap_wire_builders_round_trip_through_metrics_across_chunks_and_surrogates() {
        let mut doc = Document::new_empty();
        let mut cff_widths = std::collections::BTreeMap::new();
        let mut entries: Vec<(u16, u16, f64, String)> =
            vec![(1, 301, 512.0, "A".into()), (2, 302, 625.0, "é".into()), (3, 303, 750.0, "fi".into()), (4, 304, 880.0, "𠀋".into())];
        // Exceed the 100-entry CMap chunk size so multi-block begincidchar/beginbfchar output is exercised.
        for i in 5..=125u16 {
            let ch = char::from_u32(0x4E00 + u32::from(i)).unwrap();
            entries.push((i, 300 + i, 500.0 + f64::from(i), ch.to_string()));
        }
        for &(_, glyph, width, _) in &entries {
            cff_widths.insert(glyph, width);
        }
        let cid_mappings: Vec<_> = entries
            .iter()
            .map(|(cid, glyph, width, unicode)| CidMapping { cid: *cid, glyph: *glyph, width: *width, unicode: unicode.as_str() })
            .collect();
        let cid_encoding = build_cid_encoding_cmap(&cid_mappings);
        let to_unicode = build_to_unicode_cmap(&cid_mappings);
        let program = font_program_stream(&mut doc, b"OTTO", true);
        let descriptor = build_font_descriptor(&FontDescriptorSpec {
            font_name: "CustomCffTest",
            family: "CustomCffTest",
            italic_angle: 0.0,
            ascent: 800.0,
            descent: -200.0,
            cap_height: 700.0,
            bbox: [0.0, -200.0, 1000.0, 800.0],
            cff: true,
            program,
        });
        let desc = Object::Ref(doc.add(Object::Dict(descriptor)));
        let cid = build_cid_font_dict(&mut doc, "CustomCffTest", desc, true, cff_widths, Vec::new(), Vec::new());
        let descendant = Object::Ref(doc.add(Object::Dict(cid)));
        let top = build_type0_font_dict(&mut doc, "CustomCffTest", descendant, Some(cid_encoding.into_bytes()), to_unicode.into_bytes());

        let m = Metrics::from_dict(&doc, &top);
        for &(cid_code, glyph, width, ref expected) in &entries {
            let code = u32::from(cid_code);
            let bytes = cid_code.to_be_bytes();
            assert_eq!(m.decode(&bytes), *expected, "cid {cid_code} ToUnicode");
            assert_eq!(m.cid(code), u32::from(glyph), "cid {cid_code} PCGlyphs mapping");
            assert!((m.width(code) - width / 1000.0).abs() < 1e-8, "cid {cid_code} width");
        }
    }
}
