use std::collections::{BTreeMap, BTreeSet};

use lopdf::content::Content;
use lopdf::{
    Dictionary, Document, Object, ObjectId, Stream, decode_text_string, dictionary, text_string,
};
use quick_xml::{
    NsReader, Writer,
    events::{BytesStart, Event},
    name::ResolveResult,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const MAX_OBJECTS: usize = 200_000;
const MAX_STREAM: usize = 16 * 1024 * 1024;
const MAX_XMP: usize = 2 * 1024 * 1024;
const ARCHIVE_NS: &str = "http://www.aiim.org/pdfa/ns/id/";
const RDF_NS: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";

pub(crate) fn tools() -> Vec<Value> {
    [
        ("pdfa_verify","Inspect supported PDF/A-2b and PDF/A-3b requirements.",true),
        ("pdfa_convert","Apply supported PDF/A metadata and structural repairs.",false),
    ].into_iter().map(|(name,description,read_only)|json!({"name":name,"description":description,"read_only":read_only,
        "command":"standards.pdfa","input_schema":{"type":"object","additionalProperties":false,"required":["doc"],
        "properties":{"doc":{"type":"integer","minimum":1},"level":{"type":"string","enum":["2b","3b"]}}}
    })).collect()
}

#[derive(Clone, Copy, Deserialize, Default)]
enum Level {
    #[default]
    #[serde(rename = "2b")]
    TwoB,
    #[serde(rename = "3b")]
    ThreeB,
}
impl Level {
    fn part(self) -> u8 {
        match self {
            Self::TwoB => 2,
            Self::ThreeB => 3,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::TwoB => "PDF/A-2b",
            Self::ThreeB => "PDF/A-3b",
        }
    }
    fn edit_label(self) -> &'static str {
        match self {
            Self::TwoB => "Save as PDF/A-2b",
            Self::ThreeB => "Save as PDF/A-3b",
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    #[serde(rename = "doc")]
    _doc: usize,
    #[serde(default)]
    level: Level,
}

#[derive(Serialize)]
struct Issue {
    clause: &'static str,
    fixable: bool,
    message: String,
    page: Option<u32>,
}
impl Issue {
    fn new(
        clause: &'static str,
        fixable: bool,
        message: impl Into<String>,
        page: Option<u32>,
    ) -> Self {
        Self {
            clause,
            fixable,
            message: message.into(),
            page,
        }
    }
}

struct Update {
    id: ObjectId,
    before: Option<Object>,
    after: Option<Object>,
}

#[derive(Clone, PartialEq)]
struct FileHeader {
    version: String,
    binary: Vec<u8>,
    id: Option<Object>,
}
impl FileHeader {
    fn get(pdf: &Document) -> Self {
        Self {
            version: pdf.version.clone(),
            binary: pdf.binary_mark.clone(),
            id: pdf.trailer.get(b"ID").ok().cloned(),
        }
    }
    fn set(&self, pdf: &mut Document) {
        pdf.version.clone_from(&self.version);
        pdf.binary_mark.clone_from(&self.binary);
        if let Some(id) = &self.id {
            pdf.trailer.set("ID", id.clone());
        } else {
            pdf.trailer.remove(b"ID");
        }
    }
}

pub(crate) struct Change {
    level: Level,
    updates: Vec<Update>,
    before: FileHeader,
    after: FileHeader,
}
impl Change {
    pub(crate) fn label(&self) -> &str {
        self.level.edit_label()
    }

    pub(crate) fn apply(&self, pdf: &mut Document, forward: bool) -> Result<(), String> {
        for update in &self.updates {
            let object = if forward {
                &update.after
            } else {
                &update.before
            };
            if let Some(object) = object {
                pdf.objects.insert(update.id, object.clone());
                pdf.max_id = pdf.max_id.max(update.id.0);
            } else {
                pdf.objects.remove(&update.id);
            }
        }
        if forward {
            self.after.set(pdf);
        } else {
            self.before.set(pdf);
        }
        Ok(())
    }
}

fn error(error: impl std::fmt::Display) -> String {
    error.to_string()
}

pub(crate) fn verify(pdf: &Document, source: Option<&[u8]>, args: Value) -> Result<Value, String> {
    let args: Args = serde_json::from_value(args).map_err(error)?;
    verify_level(pdf, source, args.level)
}

pub(crate) fn convert(pdf: &mut Document, args: Value) -> Result<(Value, Option<Change>), String> {
    let args: Args = serde_json::from_value(args).map_err(error)?;
    let level = args.level;
    if pdf.is_encrypted() {
        return Err("open an unencrypted copy before applying archival changes".into());
    }
    if pdf
        .objects
        .values()
        .any(|value| value.as_dict().is_ok_and(|dict| dict.has(b"ByteRange")))
    {
        return Err("archival conversion would invalidate a document signature".into());
    }
    let mut working = pdf.clone();
    let mark = FileHeader::get(&working);
    if mark.version.starts_with("1.") && mark.version.as_str() < "1.7" {
        working.version = String::from("1.7");
    }
    working.binary_mark = vec![0xD0, 0xD1, 0xD2, 0xD3];
    if !valid_id(&working) {
        let id = uuid::Uuid::new_v4();
        let value = Object::String(id.as_bytes().to_vec(), lopdf::StringFormat::Hexadecimal);
        working.trailer.set("ID", vec![value.clone(), value]);
    }
    rewrite_metadata(&mut working, level)?;
    if !color_usage(&working).cmyk
        && !output_intents(&working)?
            .iter()
            .any(|intent| intent.valid && intent.archive)
    {
        add_output_intent(&mut working)?;
    }
    repair_objects(&mut working)?;
    let result = verify_level(&working, None, level)?;
    let ids: BTreeSet<_> = pdf
        .objects
        .keys()
        .chain(working.objects.keys())
        .copied()
        .collect();
    let updates: Vec<_> = ids
        .into_iter()
        .filter_map(|id| {
            let old = pdf.objects.get(&id);
            let new = working.objects.get(&id);
            (old != new).then(|| Update {
                id,
                before: old.cloned(),
                after: new.cloned(),
            })
        })
        .collect();
    let before = FileHeader::get(pdf);
    let after = FileHeader::get(&working);
    let change = (!updates.is_empty() || before != after).then_some(Change {
        level,
        updates,
        before,
        after,
    });
    *pdf = working;
    Ok((result, change))
}

fn verify_level(pdf: &Document, source: Option<&[u8]>, level: Level) -> Result<Value, String> {
    let catalog = pdf.catalog().map_err(error)?;
    let mut issues = Vec::new();
    let parsed = crate::pdf::Summary::inspect(pdf, "PDF/A", 0).ok();
    let identified = parsed.as_ref().and_then(|info| info["pdfa"].as_str());
    let metadata = catalog
        .get(b"Metadata")
        .ok()
        .and_then(|value| resolve(pdf, value))
        .and_then(|value| value.as_stream().ok());
    if metadata.is_none() {
        issues.push(Issue::new(
            "6.6.2.1",
            true,
            "The catalog does not have an XMP metadata stream.",
            None,
        ));
    } else if identified != Some(level.name()) {
        issues.push(Issue::new(
            "6.6.4",
            true,
            format!("The XMP identification does not declare {}.", level.name()),
            None,
        ));
    }
    if let Some(meta) = metadata
        && (meta.dict.get(b"Type").and_then(Object::as_name).ok() != Some(b"Metadata")
            || meta.dict.get(b"Subtype").and_then(Object::as_name).ok() != Some(b"XML"))
    {
        issues.push(Issue::new(
            "6.6.2.1",
            true,
            "The metadata stream type or subtype is invalid.",
            None,
        ));
    }
    let valid_binary = source.map_or_else(
        || pdf.binary_mark.len() >= 4 && pdf.binary_mark.iter().all(|&b| b >= 128),
        has_binary_comment,
    );
    if !valid_binary {
        issues.push(Issue::new(
            "6.1.2",
            true,
            "The header is missing its four-byte binary comment.",
            None,
        ));
    }
    if pdf.version.as_str() > "1.7"
        || catalog
            .get(b"Version")
            .and_then(Object::as_name)
            .ok()
            .is_some_and(|version| version > b"1.7")
    {
        issues.push(Issue::new(
            "6.1.2",
            false,
            "The file declares a PDF version newer than 1.7.",
            None,
        ));
    }
    if !valid_id(pdf) {
        issues.push(Issue::new(
            "6.1.3",
            true,
            "The trailer does not contain a valid file identifier pair.",
            None,
        ));
    }
    if pdf.is_encrypted() || pdf.was_encrypted() {
        issues.push(Issue::new(
            "6.1.3",
            false,
            "The source PDF is encrypted.",
            None,
        ));
    }

    let intents = output_intents(pdf)?;
    for intent in intents
        .iter()
        .filter(|intent| intent.archive && !intent.valid)
    {
        issues.push(Issue::new(
            "6.2.3",
            true,
            format!(
                "The {} output intent does not contain a valid ICC profile.",
                intent.name
            ),
            None,
        ));
    }
    let usage = color_usage(pdf);
    if usage.device && !intents.iter().any(|intent| intent.archive && intent.valid) {
        issues.push(Issue::new(
            "6.2.3",
            !usage.cmyk,
            "Device color is used without a valid PDF/A output intent.",
            None,
        ));
    }
    if usage.cmyk
        && !intents
            .iter()
            .any(|intent| intent.archive && intent.valid && intent.components == 4)
    {
        issues.push(Issue::new(
            "6.2.4.3",
            false,
            "DeviceCMYK needs a suitable CMYK output intent.",
            None,
        ));
    }
    if usage.incomplete {
        issues.push(Issue::new(
            "6.2.3",
            false,
            "Some artwork could not be inspected for device color usage.",
            None,
        ));
    }
    for font in unembedded_fonts(pdf)? {
        issues.push(Issue::new(
            "6.2.11.4",
            false,
            format!("The font program for {font} is not embedded."),
            None,
        ));
    }
    verify_objects(pdf, level, &mut issues)?;
    if issues.is_empty() {
        issues.push(Issue::new("validation-coverage",false,
            format!("The supported structural checks passed. Full {} conformance still requires a PDF/A validator.",level.name()),None));
    }
    Ok(json!({"compliant":false,"declared":{"pdfa":identified,
        "pdfua":parsed.as_ref().and_then(|info|info.get("pdfua")).cloned().unwrap_or(Value::Null),
        "output_intents":intents.into_iter().map(|intent|intent.name).collect::<Vec<_>>()},
        "issues":issues,"level":level.name()}))
}

fn has_binary_comment(source: &[u8]) -> bool {
    let mut lines = source
        .split(|&byte| byte == b'\r' || byte == b'\n')
        .filter(|line| !line.is_empty());
    let Some(head) = lines.next() else {
        return false;
    };
    if !head.starts_with(b"%PDF-") {
        return false;
    }
    lines
        .next()
        .and_then(|line| line.strip_prefix(b"%"))
        .is_some_and(|body| body.len() >= 4 && body.iter().all(|&byte| byte >= 128))
}

fn valid_id(pdf: &Document) -> bool {
    pdf.trailer
        .get(b"ID")
        .ok()
        .and_then(|value| resolve(pdf, value))
        .and_then(|value| value.as_array().ok())
        .is_some_and(|items| {
            items.len() == 2
                && items
                    .iter()
                    .all(|value| value.as_str().is_ok_and(|bytes| !bytes.is_empty()))
        })
}

fn resolve<'a>(pdf: &'a Document, object: &'a Object) -> Option<&'a Object> {
    pdf.dereference(object).ok().map(|(_, object)| object)
}
fn lookup<'a>(pdf: &'a Document, dict: &'a Dictionary, key: &[u8]) -> Option<&'a Object> {
    resolve(pdf, dict.get(key).ok()?)
}
fn dictionary_at<'a>(
    pdf: &'a Document,
    dict: &'a Dictionary,
    key: &[u8],
) -> Option<&'a Dictionary> {
    lookup(pdf, dict, key)?.as_dict().ok()
}

struct Intent {
    name: String,
    archive: bool,
    valid: bool,
    components: i64,
}
fn output_intents(pdf: &Document) -> Result<Vec<Intent>, String> {
    let catalog = pdf.catalog().map_err(error)?;
    let Some(items) = lookup(pdf, catalog, b"OutputIntents") else {
        return Ok(Vec::new());
    };
    let resolved = items.as_array().map_err(error)?;
    if resolved.len() > 1024 {
        return Err("too many output intents".into());
    }
    let mut output = Vec::new();
    for item in resolved {
        let Some(dict) = resolve(pdf, item).and_then(|value| value.as_dict().ok()) else {
            continue;
        };
        let name = lookup(pdf, dict, b"OutputConditionIdentifier")
            .and_then(|value| decode_text_string(value).ok())
            .unwrap_or_else(|| String::from("(unnamed)"));
        let archive = dict.get(b"S").and_then(Object::as_name).ok() == Some(b"GTS_PDFA1");
        let profile =
            lookup(pdf, dict, b"DestOutputProfile").and_then(|value| value.as_stream().ok());
        let components = profile
            .and_then(|value| value.dict.get(b"N").and_then(Object::as_i64).ok())
            .unwrap_or(0);
        let valid = profile
            .and_then(|profile| profile.get_plain_content_with_limit(MAX_STREAM).ok())
            .is_some_and(|bytes| valid_profile(&bytes, components));
        output.push(Intent {
            name,
            archive,
            valid,
            components,
        });
    }
    Ok(output)
}

fn valid_profile(bytes: &[u8], components: i64) -> bool {
    let be = |offset: usize| {
        bytes
            .get(offset..offset + 4)
            .and_then(|slice| slice.try_into().ok())
            .map(u32::from_be_bytes)
    };
    if bytes.get(36..40) != Some(b"acsp") {
        return false;
    }
    let color = match components {
        1 => b"GRAY",
        3 => b"RGB ",
        4 => b"CMYK",
        _ => return false,
    };
    if bytes.get(16..20) != Some(color) {
        return false;
    }
    let size = be(0).unwrap_or(0) as usize;
    if size < 132 || size > bytes.len() {
        return false;
    }
    let tags = be(128).unwrap_or(u32::MAX) as usize;
    if tags == 0 || tags > 4096 || 132 + tags * 12 > size {
        return false;
    }
    (0..tags).all(|index| {
        let offset = 132 + index * 12;
        let begin = be(offset + 4).unwrap_or(u32::MAX) as usize;
        let length = be(offset + 8).unwrap_or(u32::MAX) as usize;
        begin >= 132 + tags * 12
            && begin.is_multiple_of(4)
            && begin.checked_add(length).is_some_and(|end| end <= size)
    })
}

fn add_output_intent(pdf: &mut Document) -> Result<(), String> {
    let bytes = srgb_profile();
    if !valid_profile(&bytes, 3) {
        return Err("generated ICC profile failed the structural check".into());
    }
    let profile = pdf.add_object(Stream::new(
        dictionary! {"N"=>3,"Alternate"=>"DeviceRGB"},
        bytes,
    ));
    let id=pdf.add_object(dictionary!{"Type"=>"OutputIntent","S"=>"GTS_PDFA1",
        "OutputConditionIdentifier"=>text_string("sRGB IEC61966-2.1"),"Info"=>text_string("sRGB IEC61966-2.1"),
        "DestOutputProfile"=>profile});
    let mut intents = lookup(pdf, pdf.catalog().map_err(error)?, b"OutputIntents")
        .and_then(|value| value.as_array().ok())
        .cloned()
        .unwrap_or_default();
    intents.retain(|value| {
        !resolve(pdf, value)
            .and_then(|value| value.as_dict().ok())
            .is_some_and(|dict| dict.get(b"S").and_then(Object::as_name).ok() == Some(b"GTS_PDFA1"))
    });
    intents.push(Object::Reference(id));
    pdf.catalog_mut()
        .map_err(error)?
        .set("OutputIntents", intents);
    Ok(())
}

fn rewrite_metadata(pdf: &mut Document, level: Level) -> Result<(), String> {
    let catalog = pdf.catalog().map_err(error)?;
    let mut metadata = lookup(pdf, catalog, b"Metadata")
        .map(|value| value.as_stream().map_err(error))
        .transpose()?
        .cloned();
    let contents = if let Some(stream) = &metadata {
        let source = stream
            .get_plain_content_with_limit(MAX_XMP)
            .map_err(error)?;
        if source.is_empty() {
            fresh_xmp(pdf, level)
        } else {
            patch_xmp(&source, level)?
        }
    } else {
        fresh_xmp(pdf, level)
    };
    let mut stream = metadata
        .take()
        .unwrap_or_else(|| Stream::new(dictionary! {}, Vec::new()));
    stream.dict.set("Type", "Metadata");
    stream.dict.set("Subtype", "XML");
    stream.set_plain_content(contents);
    let id = pdf.add_object(stream);
    pdf.catalog_mut().map_err(error)?.set("Metadata", id);
    Ok(())
}

fn patch_xmp(bytes: &[u8], level: Level) -> Result<Vec<u8>, String> {
    let source = std::str::from_utf8(bytes)
        .map_err(error)?
        .trim_start_matches('\u{feff}');
    let mut reader = NsReader::from_str(source);
    let mut writer = Writer::new(Vec::new());
    let mut inserted = false;
    let mut skip = 0usize;
    let mut depth = 0usize;
    loop {
        let event = reader.read_event().map_err(error)?;
        let empty = matches!(&event, Event::Empty(_));
        match event {
            Event::Start(node) | Event::Empty(node) => {
                if !empty {
                    depth += 1;
                }
                if depth > 128 {
                    return Err("XMP exceeds the XML nesting limit".into());
                }
                if skip > 0 {
                    if !empty {
                        skip += 1;
                    }
                    continue;
                }
                let (namespace, local) = reader.resolver().resolve_element(node.name());
                if matches!(namespace,ResolveResult::Bound(ns) if ns.as_ref()==ARCHIVE_NS) {
                    skip = usize::from(!empty);
                    continue;
                }
                let rdf = matches!(namespace,ResolveResult::Bound(ns) if ns.as_ref()==RDF_NS)
                    && local.as_ref() == "RDF";
                let mut output = node.clone();
                output.clear_attributes();
                for attribute in node.attributes() {
                    let attribute = attribute.map_err(error)?;
                    let (namespace, _) = reader.resolver().resolve_attribute(attribute.key);
                    if !matches!(namespace,ResolveResult::Bound(ns) if ns.as_ref()==ARCHIVE_NS) {
                        output.push_attribute(attribute);
                    }
                }
                if empty && rdf && !inserted {
                    let end = output.to_end().into_owned();
                    writer.write_event(Event::Start(output)).map_err(error)?;
                    append_identification(&mut writer, level)?;
                    writer.write_event(Event::End(end)).map_err(error)?;
                    inserted = true;
                } else {
                    writer
                        .write_event(if empty {
                            Event::Empty(output)
                        } else {
                            Event::Start(output)
                        })
                        .map_err(error)?;
                    if !empty && rdf && !inserted {
                        append_identification(&mut writer, level)?;
                        inserted = true;
                    }
                }
            }
            Event::End(node) => {
                depth = depth.checked_sub(1).ok_or("unexpected XMP closing tag")?;
                if skip > 0 {
                    skip -= 1;
                } else {
                    writer.write_event(Event::End(node)).map_err(error)?;
                }
            }
            Event::DocType(_) => {
                return Err("XMP document type declarations are unsupported".into());
            }
            Event::Eof => break,
            event if skip == 0 => writer.write_event(event).map_err(error)?,
            _ => {}
        }
    }
    if depth != 0 || skip != 0 || !inserted {
        return Err("metadata has no complete RDF container".into());
    }
    Ok(writer.into_inner())
}

fn append_identification(writer: &mut Writer<Vec<u8>>, level: Level) -> Result<(), String> {
    let mut node = BytesStart::new("rdf:Description");
    let part = level.part().to_string();
    node.push_attribute(("xmlns:rdf", RDF_NS));
    node.push_attribute(("xmlns:pdfaid", ARCHIVE_NS));
    node.push_attribute(("rdf:about", ""));
    node.push_attribute(("pdfaid:part", part.as_str()));
    node.push_attribute(("pdfaid:conformance", "B"));
    writer.write_event(Event::Empty(node)).map_err(error)?;
    Ok(())
}

fn fresh_xmp(pdf: &Document, level: Level) -> Vec<u8> {
    use std::fmt::Write as _;
    let xml = |value: &str| {
        value.chars().filter(|&ch|matches!(ch,'\x09'|'\x0a'|'\x0d'|'\u{20}'..='\u{d7ff}'|'\u{e000}'..='\u{fffd}'|'\u{10000}'..='\u{10ffff}'))
        .collect::<String>().replace('&',"&amp;").replace('<',"&lt;").replace('>',"&gt;")
    };
    let mut output = format!(
        r#"<?xpacket begin="﻿" id="W5M0MpCehiHzreSzNTczkc9d"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/">
<rdf:RDF xmlns:rdf="{RDF_NS}">
<rdf:Description rdf:about="" xmlns:pdfaid="{ARCHIVE_NS}" pdfaid:part="{}" pdfaid:conformance="B"/>
<rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:pdf="http://ns.adobe.com/pdf/1.3/" xmlns:xmp="http://ns.adobe.com/xap/1.0/">
"#,
        level.part()
    );
    if let Some(info) = dictionary_at(pdf, &pdf.trailer, b"Info") {
        let metadata =
            |key| lookup(pdf, info, key).and_then(|value| decode_text_string(value).ok());
        for (key, tag) in [(b"Title".as_slice(), "title"), (b"Subject", "description")] {
            if let Some(value) = metadata(key) {
                let value = xml(&value);
                let _ = writeln!(
                    output,
                    r#"<dc:{tag}><rdf:Alt><rdf:li xml:lang="x-default">{value}</rdf:li></rdf:Alt></dc:{tag}>"#
                );
            }
        }
        if let Some(author) = metadata(b"Author") {
            let _ = writeln!(
                output,
                "<dc:creator><rdf:Seq><rdf:li>{}</rdf:li></rdf:Seq></dc:creator>",
                xml(&author)
            );
        }
        for (key, tag) in [
            (b"Producer".as_slice(), "pdf:Producer"),
            (b"Keywords", "pdf:Keywords"),
            (b"Creator", "xmp:CreatorTool"),
        ] {
            if let Some(value) = metadata(key) {
                let _ = writeln!(output, "<{tag}>{}</{tag}>", xml(&value));
            }
        }
    }
    output.push_str("</rdf:Description>\n</rdf:RDF>\n</x:xmpmeta>\n<?xpacket end=\"w\"?>\n");
    output.into_bytes()
}

#[derive(Default)]
struct ColorUsage {
    device: bool,
    cmyk: bool,
    incomplete: bool,
}

fn color_usage(pdf: &Document) -> ColorUsage {
    let mut usage = ColorUsage::default();
    let mut scan = |bytes: Result<Vec<u8>, lopdf::Error>| {
        if let Ok(bytes) = bytes
            && let Ok(content) = Content::decode(&bytes)
        {
            for operation in content.operations {
                if matches!(
                    operation.operator.as_str(),
                    "g" | "G" | "rg" | "RG" | "k" | "K"
                ) {
                    usage.device = true;
                }
                if matches!(operation.operator.as_str(), "k" | "K") {
                    usage.cmyk = true;
                }
                if matches!(operation.operator.as_str(), "cs" | "CS") {
                    let name = operation
                        .operands
                        .first()
                        .and_then(|value| value.as_name().ok());
                    usage.device |=
                        matches!(name, Some(b"DeviceGray" | b"DeviceRGB" | b"DeviceCMYK"));
                    usage.cmyk |= name == Some(b"DeviceCMYK");
                }
            }
        } else {
            usage.incomplete = true;
        }
    };
    for page in pdf.get_pages().into_values() {
        scan(pdf.get_page_content_with_limit(page, MAX_STREAM));
    }
    for value in pdf.objects.values() {
        if let Ok(stream) = value.as_stream()
            && stream.dict.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Form")
        {
            scan(stream.get_plain_content_with_limit(MAX_STREAM));
        }
    }
    for value in pdf.objects.values() {
        if let Ok(stream) = value.as_stream()
            && stream.dict.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Image")
        {
            let name =
                lookup(pdf, &stream.dict, b"ColorSpace").and_then(|value| value.as_name().ok());
            usage.device |= matches!(name, Some(b"DeviceGray" | b"DeviceRGB" | b"DeviceCMYK"));
            usage.cmyk |= name == Some(b"DeviceCMYK");
        }
    }
    usage
}

fn unembedded_fonts(pdf: &Document) -> Result<BTreeSet<String>, String> {
    let mut fonts = BTreeMap::new();
    for page in pdf.get_pages().into_values() {
        for (_, font) in pdf.get_page_fonts(page).map_err(error)? {
            let name = font
                .get(b"BaseFont")
                .and_then(Object::as_name)
                .ok()
                .unwrap_or(b"(unnamed)");
            fonts.insert(name.to_vec(), font);
        }
    }
    for value in pdf.objects.values() {
        let Ok(font) = value.as_dict() else {
            continue;
        };
        if font.get(b"Type").and_then(Object::as_name).ok() == Some(b"Font") {
            let name = font
                .get(b"BaseFont")
                .and_then(Object::as_name)
                .ok()
                .unwrap_or(b"(unnamed)");
            fonts.entry(name.to_vec()).or_insert(font);
        }
    }
    let mut result = BTreeSet::new();
    for (name, font) in fonts {
        if font.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Type3") {
            continue;
        }
        let found = dictionary_at(pdf, font, b"FontDescriptor")
            .or_else(|| {
                let child = lookup(pdf, font, b"DescendantFonts")?
                    .as_array()
                    .ok()?
                    .first()?;
                dictionary_at(pdf, resolve(pdf, child)?.as_dict().ok()?, b"FontDescriptor")
            })
            .is_some_and(|desc| {
                [b"FontFile".as_slice(), b"FontFile2", b"FontFile3"]
                    .iter()
                    .any(|key| {
                        lookup(pdf, desc, key).is_some_and(|value| value.as_stream().is_ok())
                    })
            });
        if !found {
            result.insert(String::from_utf8_lossy(&name).into_owned());
        }
    }
    Ok(result)
}

fn forbidden(dict: &Dictionary) -> bool {
    matches!(
        dict.get(b"S").and_then(Object::as_name).ok(),
        Some(
            b"JavaScript"
                | b"Launch"
                | b"Sound"
                | b"Movie"
                | b"ResetForm"
                | b"ImportData"
                | b"Hide"
                | b"Rendition"
                | b"Trans"
                | b"GoTo3DView"
        )
    )
}

fn annotation_flags(flags: i64) -> i64 {
    (flags | 4) & !(1 | 2 | 32)
}

fn verify_objects(pdf: &Document, level: Level, issues: &mut Vec<Issue>) -> Result<(), String> {
    if pdf.objects.len() > MAX_OBJECTS {
        return Err("document exceeds the PDF/A object inspection budget".into());
    }
    for (page, id) in pdf.get_pages() {
        for annotation in pdf.get_page_annotations(id).map_err(error)? {
            let subtype = annotation.get(b"Subtype").and_then(Object::as_name).ok();
            if !matches!(subtype, Some(b"Popup" | b"Link")) {
                let flags = annotation.get(b"F").and_then(Object::as_i64).unwrap_or(0);
                if flags != annotation_flags(flags) {
                    issues.push(Issue::new(
                        "6.3.2",
                        true,
                        "Annotation flags hide output or omit the print flag.",
                        Some(page),
                    ));
                }
            }
            if matches!(
                subtype,
                Some(b"Movie" | b"Sound" | b"3D" | b"Screen" | b"RichMedia")
            ) {
                issues.push(Issue::new(
                    "6.3.1",
                    false,
                    "A multimedia or interactive annotation requires separate removal.",
                    Some(page),
                ));
            }
        }
    }
    for value in pdf.objects.values() {
        let dict = match value {
            Object::Dictionary(dict) => dict,
            Object::Stream(stream) => &stream.dict,
            _ => continue,
        };
        if forbidden(dict) {
            issues.push(Issue::new(
                "6.5.1",
                true,
                "The document contains a disallowed action.",
                None,
            ));
        }
        if dict.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Image")
            && dict.get(b"Interpolate").and_then(Object::as_bool).ok() == Some(true)
        {
            issues.push(Issue::new(
                "6.2.8",
                true,
                "An image explicitly enables interpolation.",
                None,
            ));
        }
        if dict.has(b"EF")
            && matches!(level, Level::ThreeB)
            && dict
                .get(b"AFRelationship")
                .and_then(Object::as_name)
                .ok()
                .is_none()
        {
            issues.push(Issue::new(
                "6.8",
                false,
                "An embedded file lacks an associated-file relationship.",
                None,
            ));
        }
        if dict.has(b"EF") && matches!(level, Level::TwoB) {
            issues.push(Issue::new(
                "6.8",
                false,
                "An embedded file has not been validated as an allowed PDF/A-2 attachment.",
                None,
            ));
        }
    }
    let catalog = pdf.catalog().map_err(error)?;
    if dictionary_at(pdf, catalog, b"Names").is_some_and(|names| names.has(b"JavaScript")) {
        issues.push(Issue::new(
            "6.5.1",
            true,
            "A document-level JavaScript name tree is present.",
            None,
        ));
    }
    if dictionary_at(pdf, catalog, b"AcroForm").is_some_and(|forms| forms.has(b"XFA")) {
        issues.push(Issue::new(
            "6.4",
            false,
            "The document has an XFA form.",
            None,
        ));
    }
    Ok(())
}

fn repair_objects(pdf: &mut Document) -> Result<(), String> {
    if pdf.objects.len() > MAX_OBJECTS {
        return Err("document exceeds the PDF/A object edit budget".into());
    }
    let forbidden_ids: BTreeSet<_> = pdf
        .objects
        .iter()
        .filter_map(|(&id, value)| value.as_dict().ok().is_some_and(forbidden).then_some(id))
        .collect();
    for object in pdf.objects.values_mut() {
        repair_value(object, &forbidden_ids, 0)?;
    }
    let catalog = pdf.catalog().map_err(error)?;
    let mut names = lookup(pdf, catalog, b"Names")
        .and_then(|value| value.as_dict().ok())
        .cloned();
    if let Some(names) = names.as_mut()
        && names.remove(b"JavaScript").is_some()
    {
        pdf.catalog_mut()
            .map_err(error)?
            .set("Names", names.clone());
    }
    let pages = pdf.get_pages();
    for page in pages.into_values() {
        let annotation_objects = lookup(pdf, pdf.get_dictionary(page).map_err(error)?, b"Annots")
            .and_then(|value| value.as_array().ok())
            .cloned()
            .unwrap_or_default();
        let mut updated = Vec::new();
        let mut direct_change = false;
        for mut object in annotation_objects {
            let id = object.as_reference().ok();
            let before = resolve(pdf, &object).and_then(|value| value.as_dict().ok());
            if let Some(before) = before
                && !matches!(
                    before.get(b"Subtype").and_then(Object::as_name).ok(),
                    Some(b"Popup" | b"Link")
                )
            {
                let flags = before.get(b"F").and_then(Object::as_i64).unwrap_or(0);
                let after = annotation_flags(flags);
                if flags != after {
                    if let Some(id) = id {
                        pdf.get_dictionary_mut(id).map_err(error)?.set("F", after);
                    } else if let Ok(dictionary) = object.as_dict_mut() {
                        dictionary.set("F", after);
                        direct_change = true;
                    }
                }
            }
            updated.push(object);
        }
        if direct_change {
            pdf.get_dictionary_mut(page)
                .map_err(error)?
                .set("Annots", updated);
        }
    }
    Ok(())
}

fn repair_value(
    value: &mut Object,
    known: &BTreeSet<ObjectId>,
    depth: usize,
) -> Result<(), String> {
    if depth > 128 {
        return Err("nested object exceeds the PDF/A edit limit".into());
    }
    match value {
        Object::Array(items) => {
            for item in items {
                repair_value(item, known, depth + 1)?;
            }
        }
        Object::Dictionary(dict) => repair_dict(dict, known, depth)?,
        Object::Stream(stream) => repair_dict(&mut stream.dict, known, depth)?,
        _ => {}
    }
    Ok(())
}

fn repair_dict(
    dict: &mut Dictionary,
    known: &BTreeSet<ObjectId>,
    depth: usize,
) -> Result<(), String> {
    if forbidden(dict) {
        *dict = Dictionary::new();
        return Ok(());
    }
    if dict.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Image")
        && dict.get(b"Interpolate").and_then(Object::as_bool).ok() == Some(true)
    {
        dict.set("Interpolate", false);
    }
    for key in [b"A".as_slice(), b"OpenAction", b"Next"] {
        if let Ok(value) = dict.get(key)
            && is_forbidden_reference(value, known)
        {
            dict.remove(key);
        }
    }
    if let Ok(child) = dict.get_mut(b"AA").and_then(Object::as_dict_mut) {
        let remove: Vec<_> = child
            .iter()
            .filter_map(|(key, value)| is_forbidden_reference(value, known).then_some(key.clone()))
            .collect();
        for key in remove {
            child.remove(&key);
        }
    }
    for (_, object) in dict.iter_mut() {
        repair_value(object, known, depth + 1)?;
    }
    Ok(())
}

fn is_forbidden_reference(object: &Object, known: &BTreeSet<ObjectId>) -> bool {
    object
        .as_reference()
        .ok()
        .is_some_and(|id| known.contains(&id))
        || object.as_dict().is_ok_and(forbidden)
}

// ICC matrix/TRC profile serialized from the sRGB transfer function and D50-adapted
// sRGB primaries. References: https://registry.color.org/rgb-registry/srgb and
// https://www.color.org/icc-1_specification/
fn srgb_profile() -> Vec<u8> {
    fn fixed(value: f64) -> [u8; 4] {
        ((value * 65536.).round() as i32).to_be_bytes()
    }
    fn xyz(values: [f64; 3]) -> Vec<u8> {
        let mut output = b"XYZ \0\0\0\0".to_vec();
        for value in values {
            output.extend_from_slice(&fixed(value));
        }
        output
    }
    fn text_type(text: &str) -> Vec<u8> {
        let mut output = b"text\0\0\0\0".to_vec();
        output.extend_from_slice(text.as_bytes());
        output.push(0);
        output
    }
    fn description(text: &str) -> Vec<u8> {
        let mut output = b"desc\0\0\0\0".to_vec();
        output.extend_from_slice(&((text.len() + 1) as u32).to_be_bytes());
        output.extend_from_slice(text.as_bytes());
        output.push(0);
        output.extend_from_slice(&[0; 78]);
        output
    }
    let name = "sRGB IEC61966-2.1";
    let mut curve = b"curv\0\0\0\0".to_vec();
    const SAMPLES: u32 = 1024;
    curve.extend_from_slice(&SAMPLES.to_be_bytes());
    for point in 0..SAMPLES {
        let signal = f64::from(point) / f64::from(SAMPLES - 1);
        let linear = if signal <= 0.04045 {
            signal / 12.92
        } else {
            ((signal + 0.055) / 1.055).powf(2.4)
        };
        curve.extend_from_slice(&((linear * 65535.).round() as u16).to_be_bytes());
    }
    let white = [0.9642, 1.0, 0.8249];
    let tags = [
        (*b"desc", description(name)),
        (
            *b"cprt",
            text_type("Generated from the IEC sRGB color encoding"),
        ),
        (*b"wtpt", xyz(white)),
        (*b"bkpt", xyz([0.0, 0.0, 0.0])),
        (*b"rXYZ", xyz([0.4360747, 0.2225045, 0.0139322])),
        (*b"gXYZ", xyz([0.3850649, 0.7168786, 0.0971045])),
        (*b"bXYZ", xyz([0.1430804, 0.0606169, 0.7141733])),
        (*b"rTRC", curve.clone()),
        (*b"gTRC", curve.clone()),
        (*b"bTRC", curve),
    ];
    let mut bytes = vec![0; 132 + tags.len() * 12];
    bytes[8..12].copy_from_slice(&[2, 0x10, 0, 0]);
    bytes[12..16].copy_from_slice(b"mntr");
    bytes[16..20].copy_from_slice(b"RGB ");
    bytes[20..24].copy_from_slice(b"XYZ ");
    for (i, value) in [2000_u16, 1, 1, 0, 0, 0].into_iter().enumerate() {
        bytes[24 + i * 2..26 + i * 2].copy_from_slice(&value.to_be_bytes());
    }
    bytes[36..40].copy_from_slice(b"acsp");
    bytes[64..68].copy_from_slice(&1_u32.to_be_bytes());
    for (i, value) in white.into_iter().enumerate() {
        bytes[68 + i * 4..72 + i * 4].copy_from_slice(&fixed(value));
    }
    bytes[128..132].copy_from_slice(&(tags.len() as u32).to_be_bytes());
    for (index, (tag, data)) in tags.into_iter().enumerate() {
        let base = 132 + index * 12;
        let offset = bytes.len();
        bytes[base..base + 4].copy_from_slice(&tag);
        bytes[base + 4..base + 8].copy_from_slice(&(offset as u32).to_be_bytes());
        bytes[base + 8..base + 12].copy_from_slice(&(data.len() as u32).to_be_bytes());
        bytes.extend_from_slice(&data);
        bytes.resize(bytes.len().next_multiple_of(4), 0);
    }
    let size = bytes.len() as u32;
    bytes[0..4].copy_from_slice(&size.to_be_bytes());
    bytes
}
