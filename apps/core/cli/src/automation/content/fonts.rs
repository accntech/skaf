use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
    io::{self, Read},
    path::{Component, Path, PathBuf},
};

#[cfg(unix)]
use cap_std::fs::OpenOptionsExt;
use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
use lopdf::{
    Dictionary, Document, Object, ObjectId, Stream,
    content::{Content, Operation},
    dictionary,
};
use serde::Deserialize;
use serde_json::{Value, json};
use skrifa::{
    FontRef, MetadataProvider,
    raw::{TableProvider, types::NameId},
};

use crate::automation::filesystem::Root;

const MAX_FONT_BYTES: u64 = 16 * 1024 * 1024;
const MAX_SCAN_BYTES: u64 = 128 * 1024 * 1024;
const MAX_SCAN_ENTRIES: usize = 50_000;
const IMPORTED: &[u8] = b"SkafStandaloneFullFace";

pub(crate) fn names() -> &'static [&'static str] {
    &[
        "text_fonts",
        "text_font_files",
        "text_font_import",
        "text_prepare",
        "text_script",
    ]
}

pub(crate) fn tools() -> Vec<Value> {
    let p = json!({"type":"integer","minimum":1});
    let page = json!({"doc":p,"page":p});
    vec![
        tool(
            "text_fonts",
            "List validated embedded faces used by a page.",
            true,
            &["doc", "page"],
            page.clone(),
        ),
        tool(
            "text_font_files",
            "Find openly licensed embeddable font files in local folders.",
            true,
            &[],
            json!({"directories":{"type":"array","items":{"type":"string"},"maxItems":16}}),
        ),
        tool(
            "text_font_import",
            "Embed a full openly licensed font in a PDF page.",
            false,
            &["doc", "page", "path"],
            json!({"doc":p,"page":p,"path":{"type":"string"}}),
        ),
        tool(
            "text_prepare",
            "Make supported grouped text directly editable.",
            false,
            &["doc", "page"],
            page,
        ),
        tool(
            "text_script",
            "Toggle script characters within an editable paragraph.",
            false,
            &["doc", "page", "paragraph", "script"],
            json!({"doc":p,"page":p,"paragraph":p,"script":{"type":"string","enum":["superscript","subscript"]},
                "range":{"type":"array","items":{"type":"integer","minimum":0},"minItems":2,"maxItems":2}}),
        ),
    ]
}

fn tool(
    name: &str,
    description: &str,
    read_only: bool,
    required: &[&str],
    properties: Value,
) -> Value {
    json!({"name":name,"description":description,"read_only":read_only,"command":"edit.edit_text",
      "input_schema":{"type":"object","additionalProperties":false,"required":required,"properties":properties}})
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Search {
    directories: Option<Vec<PathBuf>>,
}

pub(crate) fn discover(args: Value, root: Option<&Root>) -> Result<Value, String> {
    let args: Search = serde_json::from_value(args).map_err(|e| e.to_string())?;
    let dirs = args.directories.unwrap_or_else(|| {
        if let Some(root) = root {
            return vec![root.display_path().to_owned()];
        }
        #[cfg(target_os = "macos")]
        let mut paths = vec![
            PathBuf::from("/Library/Fonts"),
            PathBuf::from("/System/Library/Fonts"),
        ];
        #[cfg(not(target_os = "macos"))]
        let mut paths = vec![
            PathBuf::from("/usr/share/fonts"),
            PathBuf::from("/usr/local/share/fonts"),
        ];
        if let Some(home) = std::env::var_os("HOME") {
            #[cfg(target_os = "macos")]
            paths.push(PathBuf::from(home).join("Library/Fonts"));
            #[cfg(not(target_os = "macos"))]
            paths.push(PathBuf::from(home).join(".local/share/fonts"));
        }
        paths
    });
    if dirs.len() > 16 {
        return Err("scan at most 16 font directories".into());
    }
    let mut state = Scan {
        remaining_entries: MAX_SCAN_ENTRIES,
        remaining_bytes: MAX_SCAN_BYTES,
        output: BTreeMap::new(),
    };
    for path in dirs {
        if let Some((dir, display)) = open_search(root, &path)? {
            state.visit(&dir, &display, 0);
        }
    }
    Ok(json!({"fonts":state.output.into_values().collect::<Vec<_>>()}))
}

fn open_search(root: Option<&Root>, path: &Path) -> Result<Option<(Dir, PathBuf)>, String> {
    if let Some(root) = root {
        let (mut base, relative) = root.scanner_base(path)?;
        let mut display = root.display_path().to_path_buf();
        for part in relative.components() {
            match part {
                Component::Normal(name) => {
                    let Ok(next) = open_directory(&base, name) else {
                        return Ok(None);
                    };
                    base = next;
                    display.push(name);
                }
                Component::CurDir => {}
                _ => {
                    return Err(format!(
                        "{} is outside the allowed directory {}",
                        path.display(),
                        root.display_path().display()
                    ));
                }
            }
        }
        Ok(Some((base, display)))
    } else {
        let Ok(canonical) = path.canonicalize() else {
            return Ok(None);
        };
        let Ok(dir) = Dir::open_ambient_dir(&canonical, ambient_authority()) else {
            return Ok(None);
        };
        Ok(Some((dir, canonical)))
    }
}

fn open_directory(dir: &Dir, name: &OsStr) -> io::Result<Dir> {
    #[cfg(unix)]
    {
        let mut opts = OpenOptions::new();
        opts.read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_NONBLOCK);
        dir.open_with(name, &opts)
            .map(|f| Dir::from_std_file(f.into_std()))
    }
    #[cfg(not(unix))]
    {
        if !dir.symlink_metadata(name)?.is_dir() {
            return Err(io::Error::from(io::ErrorKind::NotADirectory));
        }
        dir.open_dir(name)
    }
}

struct Scan {
    remaining_entries: usize,
    remaining_bytes: u64,
    output: BTreeMap<PathBuf, Value>,
}

impl Scan {
    fn visit(&mut self, dir: &Dir, path: &Path, depth: usize) {
        if depth > 5 || self.remaining_entries == 0 || self.remaining_bytes == 0 {
            return;
        }
        let Ok(entries) = dir.entries() else {
            return;
        };
        let mut entries: Vec<_> = entries
            .take(self.remaining_entries)
            .filter_map(Result::ok)
            .collect();
        self.remaining_entries -= entries.len();
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let name = entry.file_name();
            let path = path.join(&name);
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                if let Ok(nested) = open_directory(dir, &name) {
                    self.visit(&nested, &path, depth + 1);
                }
            } else if kind.is_file()
                && path
                    .extension()
                    .and_then(OsStr::to_str)
                    .is_some_and(|extension| {
                        extension.eq_ignore_ascii_case("ttf")
                            || extension.eq_ignore_ascii_case("otf")
                    })
            {
                self.inspect(dir, &name, path);
            }
        }
    }

    fn inspect(&mut self, dir: &Dir, name: &OsStr, path: PathBuf) {
        if self.remaining_bytes == 0 || self.output.contains_key(&path) {
            return;
        }
        let mut opts = OpenOptions::new();
        opts.read(true);
        #[cfg(unix)]
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        let Ok(file) = dir.open_with(name, &opts) else {
            return;
        };
        let limit = MAX_FONT_BYTES.min(self.remaining_bytes);
        if !file
            .metadata()
            .is_ok_and(|info| info.is_file() && info.len() <= limit)
        {
            return;
        }
        let mut data = Vec::new();
        let read = file.take(limit + 1).read_to_end(&mut data);
        self.remaining_bytes = self.remaining_bytes.saturating_sub(data.len() as u64);
        if read.is_err() || data.len() as u64 > limit {
            return;
        }
        if let Ok(face) = Face::open(&data, true) {
            self.output.insert(
                path.clone(),
                json!({"font":face.name,"family":face.family,"path":path}),
            );
        }
    }
}

struct Face<'a> {
    font: FontRef<'a>,
    name: String,
    family: String,
}

impl<'a> Face<'a> {
    fn open(bytes: &'a [u8], open_license: bool) -> Result<Self, String> {
        if bytes.len() as u64 > MAX_FONT_BYTES
            || !matches!(bytes.get(..4), Some(b"\0\x01\0\0" | b"OTTO"))
        {
            return Err("expected one TrueType or OpenType font face".into());
        }
        let font = FontRef::new(bytes).map_err(|error| error.to_string())?;
        let name_str = |id| {
            font.localized_strings(id)
                .english_or_first()
                .map(|entry| entry.to_string())
        };
        let name = name_str(NameId::POSTSCRIPT_NAME)
            .filter(|x| {
                !x.is_empty()
                    && x.len() <= 127
                    && x.bytes()
                        .all(|ch| (33..=126).contains(&ch) && !b"()<>[]{}%/#".contains(&ch))
            })
            .ok_or("font has no usable PostScript name")?;
        let family = name_str(NameId::FAMILY_NAME)
            .filter(|x| !x.trim().is_empty())
            .ok_or("font has no family name")?;
        let metrics = font.metrics(
            skrifa::instance::Size::unscaled(),
            skrifa::instance::LocationRef::default(),
        );
        if metrics.glyph_count == 0
            || metrics.units_per_em == 0
            || font.charmap().mappings().next().is_none()
        {
            return Err("font has no usable glyph metrics or Unicode mappings".into());
        }
        if open_license {
            let rights = font
                .os2()
                .map_err(|_| "font has no OS/2 embedding flags")?
                .fs_type();
            if rights & 0x0202 != 0 || rights & 0x000c == 0x0004 {
                return Err("font licence does not allow an editable embedded face".into());
            }
            let licence = name_str(NameId::LICENSE_DESCRIPTION)
                .unwrap_or_default()
                .to_lowercase();
            let approved = [
                "sil open font license",
                "apache license",
                "ubuntu font licence",
                "ubuntu font license",
                "bitstream vera",
                "mit license",
            ];
            if !approved.iter().any(|word| licence.contains(word)) {
                return Err("font does not declare a supported open licence".into());
            }
            if font.fvar().is_ok() {
                return Err("variable font files are unsupported".into());
            }
        }
        Ok(Self { font, name, family })
    }
}

pub(crate) struct Change {
    label: &'static str,
    max: u32,
    objects: Vec<(ObjectId, Option<Object>, Option<Object>)>,
}

impl Change {
    pub(crate) fn label(&self) -> &str {
        self.label
    }
    pub(crate) fn is_empty(&self) -> bool {
        self.objects.is_empty()
    }
    pub(crate) fn apply(&self, pdf: &mut Document, forward: bool) -> Result<(), String> {
        for (id, before, after) in &self.objects {
            if let Some(value) = if forward { after } else { before } {
                pdf.objects.insert(*id, value.clone());
            } else {
                pdf.objects.remove(id);
            }
        }
        pdf.max_id = pdf.max_id.max(self.max);
        Ok(())
    }
}

fn page(pdf: &Document, args: &Value) -> Result<ObjectId, String> {
    let page = args["page"]
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .ok_or("invalid page number")?;
    pdf.get_pages()
        .get(&page)
        .copied()
        .ok_or_else(|| format!("page {page} does not exist"))
}

fn resources(pdf: &Document, id: ObjectId) -> Result<Dictionary, String> {
    crate::pdf::Summary { document: pdf }
        .inherited(id, b"Resources")
        .map_or_else(
            || Ok(Dictionary::new()),
            |object| object.as_dict().cloned().map_err(|e| e.to_string()),
        )
}

fn dict(pdf: &Document, parent: &Dictionary, key: &[u8]) -> Result<Dictionary, String> {
    match parent.get_deref(key, pdf) {
        Ok(value) => value.as_dict().cloned().map_err(|e| e.to_string()),
        Err(lopdf::Error::DictKey(_)) => Ok(Dictionary::new()),
        Err(error) => Err(error.to_string()),
    }
}

pub(crate) fn query(name: &str, pdf: &Document, args: Value) -> Result<Value, String> {
    if name != "text_fonts" {
        return Err(format!("unknown font query {name}"));
    }
    let page = page(pdf, &args)?;
    let resource = resources(pdf, page)?;
    let fonts = dict(pdf, &resource, b"Font")?;
    let mut output = Vec::new();
    for (resource, object) in fonts.iter() {
        let Ok(font) = pdf.dereference(object).and_then(|(_, font)| font.as_dict()) else {
            continue;
        };
        let descriptor = if font.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Type0") {
            font.get_deref(b"DescendantFonts", pdf)
                .and_then(Object::as_array)
                .ok()
                .and_then(|values| values.first())
                .and_then(|value| pdf.dereference(value).ok()?.1.as_dict().ok())
        } else {
            Some(font)
        };
        let Some(descriptor) =
            descriptor.and_then(|dict| dict.get_deref(b"FontDescriptor", pdf).ok()?.as_dict().ok())
        else {
            continue;
        };
        let Some(bytes) = [b"FontFile2".as_slice(), b"FontFile3"]
            .into_iter()
            .find_map(|key| {
                descriptor
                    .get_deref(key, pdf)
                    .ok()?
                    .as_stream()
                    .ok()?
                    .get_plain_content_with_limit(MAX_FONT_BYTES as usize)
                    .ok()
            })
        else {
            continue;
        };
        let Ok(face) = Face::open(&bytes, false) else {
            continue;
        };
        let full = font
            .get(IMPORTED)
            .and_then(Object::as_bool)
            .unwrap_or(false);
        output.push(json!({"resource":String::from_utf8_lossy(resource),"font":face.name,"full_face":full,"preview_only":false}));
    }
    output.sort_by(|a, b| a["resource"].as_str().cmp(&b["resource"].as_str()));
    Ok(json!({"fonts":output}))
}

pub(crate) fn change(
    name: &str,
    pdf: &mut Document,
    args: Value,
    read: impl Fn(&Path) -> Result<Vec<u8>, String>,
) -> Result<(Value, Change), String> {
    let id = page(pdf, &args)?;
    let mut draft = pdf.clone();
    let (result, label) = match name {
        "text_font_import" => (
            import(
                &mut draft,
                id,
                Path::new(args["path"].as_str().ok_or("missing font path")?),
                read,
            )?,
            "Load document font",
        ),
        "text_prepare" => (prepare(&mut draft, id)?, "Prepare grouped text"),
        "text_script" => (script(&mut draft, id, &args)?, "Edit text"),
        _ => return Err(format!("unknown font edit {name}")),
    };
    let keys: BTreeSet<_> = pdf
        .objects
        .keys()
        .chain(draft.objects.keys())
        .copied()
        .collect();
    let change = Change {
        label,
        max: draft.max_id,
        objects: keys
            .into_iter()
            .filter_map(|id| {
                let before = pdf.objects.get(&id);
                let after = draft.objects.get(&id);
                (before != after).then(|| (id, before.cloned(), after.cloned()))
            })
            .collect(),
    };
    change.apply(pdf, true)?;
    Ok((result, change))
}

fn import(
    pdf: &mut Document,
    page: ObjectId,
    path: &Path,
    read: impl Fn(&Path) -> Result<Vec<u8>, String>,
) -> Result<Value, String> {
    let bytes = read(path)?;
    let face = Face::open(&bytes, true)?;
    if face.font.glyf().is_err() {
        return Err("this tool embeds TrueType-outline OpenType faces".into());
    }
    let mut resources = resources(pdf, page)?;
    let mut fonts = dict(pdf, &resources, b"Font")?;
    if fonts.iter().any(|(_, object)| {
        pdf.dereference(object)
            .ok()
            .and_then(|(_, font)| font.as_dict().ok())
            .is_some_and(|font| {
                font.has(IMPORTED)
                    && font.get(b"BaseFont").and_then(Object::as_name).ok()
                        == Some(face.name.as_bytes())
            })
    }) {
        return Ok(json!({}));
    }
    let name = (0..4096)
        .map(|n| format!("SkafFullFont{n}"))
        .find(|key| !fonts.has(key.as_bytes()))
        .ok_or("font resource limit reached")?;
    let size = skrifa::instance::Size::new(1000.0);
    let location = skrifa::instance::LocationRef::default();
    let metrics = face.font.metrics(size, location);
    let glyphs = face.font.glyph_metrics(size, location);
    let widths = (0..metrics.glyph_count)
        .map(|glyph| {
            Object::Integer(
                glyphs
                    .advance_width(skrifa::GlyphId::new(u32::from(glyph)))
                    .unwrap_or(0.0)
                    .round() as i64,
            )
        })
        .collect::<Vec<_>>();
    let bbox = metrics.bounds.ok_or("font has no bounding box")?;
    let cmap = unicode_map(&face.font)?;
    let face_name = face.name;
    let mut program = Stream::new(dictionary! {"Length1"=>bytes.len() as i64}, bytes);
    program.compress().map_err(|error| error.to_string())?;
    let program = pdf.add_object(program);
    let bbox = vec![
        bbox.x_min.into(),
        bbox.y_min.into(),
        bbox.x_max.into(),
        bbox.y_max.into(),
    ];
    let flags = 32
        + if metrics.is_monospace { 1 } else { 0 }
        + if metrics.italic_angle != 0.0 { 64 } else { 0 };
    let descriptor=pdf.add_object(dictionary!{"Type"=>"FontDescriptor","FontName"=>Object::Name(face_name.as_bytes().to_vec()),
        "Flags"=>flags,"FontBBox"=>Object::Array(bbox),"ItalicAngle"=>metrics.italic_angle,"Ascent"=>metrics.ascent,
        "Descent"=>metrics.descent,"CapHeight"=>metrics.cap_height.unwrap_or(metrics.ascent),"StemV"=>80,"FontFile2"=>program});
    let descendant=pdf.add_object(dictionary!{"Type"=>"Font","Subtype"=>"CIDFontType2","BaseFont"=>Object::Name(face_name.as_bytes().to_vec()),
        "CIDSystemInfo"=>dictionary!{"Registry"=>Object::string_literal("Adobe"),"Ordering"=>Object::string_literal("Identity"),"Supplement"=>0},
        "FontDescriptor"=>descriptor,"CIDToGIDMap"=>"Identity","W"=>vec![0.into(),Object::Array(widths)]});
    let map = pdf.add_object(Stream::new(dictionary! {}, cmap));
    let font=pdf.add_object(dictionary!{"Type"=>"Font","Subtype"=>"Type0","BaseFont"=>Object::Name(face_name.as_bytes().to_vec()),
        "Encoding"=>"Identity-H","DescendantFonts"=>vec![Object::Reference(descendant)],"ToUnicode"=>map,IMPORTED=>true});
    fonts.set(name.as_bytes(), font);
    resources.set("Font", fonts);
    pdf.get_dictionary_mut(page)
        .map_err(|e| e.to_string())?
        .set("Resources", resources);
    Ok(json!({"font":face_name,"resource":name}))
}

fn unicode_map(font: &FontRef<'_>) -> Result<Vec<u8>, String> {
    use std::fmt::Write as _;
    let mut maps = BTreeMap::new();
    for (code, glyph) in font.charmap().mappings() {
        if let Some(ch) = char::from_u32(code) {
            let id = u16::try_from(glyph.to_u32()).map_err(|_| "invalid glyph ID")?;
            maps.entry(id).or_insert(ch);
        }
    }
    let mut cmap = String::from(
        "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n/CMapName /SkafFullUnicode def\n/CMapType 2 def\n1 begincodespacerange\n<0000> <ffff>\nendcodespacerange\n",
    );
    let mappings: Vec<_> = maps.into_iter().collect();
    for chunk in mappings.chunks(100) {
        let _ = writeln!(cmap, "{} beginbfchar", chunk.len());
        for (glyph, ch) in chunk {
            let _ = write!(cmap, "<{glyph:04x}> <");
            for code in ch.encode_utf16(&mut [0u16; 2]) {
                let _ = write!(cmap, "{code:04x}");
            }
            cmap.push_str(">\n");
        }
        cmap.push_str("endbfchar\n");
    }
    cmap.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
    Ok(cmap.into_bytes())
}

const PAGE_BYTES: usize = 16 * 1024 * 1024;

type Vector = [f32; 2];

fn operators(pdf: &Document, page: ObjectId) -> Result<Vec<Operation>, String> {
    let bytes = pdf
        .get_page_content_with_limit(page, PAGE_BYTES)
        .map_err(|e| e.to_string())?;
    Content::decode(&bytes)
        .map(|content| content.operations)
        .map_err(|e| e.to_string())
}

fn store_operators(
    pdf: &mut Document,
    page: ObjectId,
    resources: Dictionary,
    operations: Vec<Operation>,
) -> Result<(), String> {
    let data = Content { operations }.encode().map_err(|e| e.to_string())?;
    let stream = pdf.add_object(Stream::new(dictionary! {}, data));
    let target = pdf.get_dictionary_mut(page).map_err(|e| e.to_string())?;
    target.set("Contents", stream);
    target.set("Resources", resources);
    Ok(())
}

fn translation(op: &Operation) -> Option<Vector> {
    let [a, b, c, d, x, y] = numeric::<6>(&op.operands)?;
    if [a, b, c, d] != [1., 0., 0., 1.] {
        return None;
    }
    Some([x, y])
}

fn numeric<const N: usize>(args: &[Object]) -> Option<[f32; N]> {
    let slice: &[Object; N] = args.try_into().ok()?;
    let mut output = [0.; N];
    for (slot, arg) in output.iter_mut().zip(slice) {
        *slot = arg.as_float().ok().filter(|v| v.is_finite())?;
    }
    Some(output)
}

struct TextRow {
    font: Vec<u8>,
    size: f32,
    at: Vector,
    text: String,
    winansi: bool,
}

impl TextRow {
    fn from_ops(ops: &[Operation], pdf: &Document, fonts: &Dictionary) -> Option<Self> {
        let [begin, font, at, text, end] = ops else {
            return None;
        };
        if begin.operator != "BT"
            || end.operator != "ET"
            || font.operator != "Tf"
            || text.operator != "Tj"
        {
            return None;
        }
        let name = font.operands.first()?.as_name().ok()?;
        let font_object = fonts.get_deref(name, pdf).ok()?.as_dict().ok()?;
        if !is_courier(font_object) {
            return None;
        }
        let winansi = font_object.get(b"Encoding").is_ok();
        let size = font
            .operands
            .get(1)?
            .as_float()
            .ok()
            .filter(|s| (0.01..=500.).contains(s))?;
        let origin = match at.operator.as_str() {
            "Td" => numeric::<2>(&at.operands)?,
            "Tm" => translation(at)?,
            _ => return None,
        };
        let raw = text.operands.first()?.as_str().ok()?;
        let text = if winansi {
            Document::decode_text(&lopdf::Encoding::SimpleEncoding(b"WinAnsiEncoding"), raw).ok()?
        } else {
            if !raw.iter().all(|b| matches!(b, 32..=126)) {
                return None;
            }
            std::str::from_utf8(raw).ok()?.to_owned()
        };
        Some(Self {
            font: name.to_vec(),
            size,
            at: origin,
            text,
            winansi,
        })
    }

    fn operations(&self) -> Result<Vec<Operation>, String> {
        let encoding = lopdf::Encoding::SimpleEncoding(b"WinAnsiEncoding");
        let bytes = if self.winansi {
            let bytes = Document::encode_text(&encoding, &self.text);
            if Document::decode_text(&encoding, &bytes).ok().as_deref() != Some(&self.text) {
                return Err("the paragraph font has no glyph for the requested script".into());
            }
            bytes
        } else {
            self.text.as_bytes().to_vec()
        };
        Ok(vec![
            Operation::new("BT", vec![]),
            Operation::new(
                "Tf",
                vec![Object::Name(self.font.clone()), self.size.into()],
            ),
            Operation::new("Td", vec![self.at[0].into(), self.at[1].into()]),
            Operation::new("Tj", vec![Object::string_literal(bytes)]),
            Operation::new("ET", vec![]),
        ])
    }
}

fn is_courier(font: &Dictionary) -> bool {
    font.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Type1")
        && font.get(b"BaseFont").and_then(Object::as_name).ok() == Some(b"Courier")
        && !font.has(b"ToUnicode")
        && !font.has(b"Widths")
        && font
            .get(b"Encoding")
            .map_or(true, |obj| obj.as_name().ok() == Some(b"WinAnsiEncoding"))
}

fn register_resource(fonts: &mut Dictionary, value: Object, base: &str) -> Result<Vec<u8>, String> {
    if let Some((name, _)) = fonts.iter().find(|(_, font)| **font == value) {
        return Ok(name.clone());
    }
    let name = (0..4096)
        .map(|n| format!("{base}{n}").into_bytes())
        .find(|name| !fonts.has(name))
        .ok_or("font resource limit reached")?;
    fonts.set(name.clone(), value);
    Ok(name)
}

fn prepare(pdf: &mut Document, page: ObjectId) -> Result<Value, String> {
    if pdf
        .get_dictionary(page)
        .map_err(|e| e.to_string())?
        .has(b"StructParents")
    {
        return Err("tagged pages cannot be prepared by this tool".into());
    }
    let mut res = resources(pdf, page)?;
    let mut fonts = dict(pdf, &res, b"Font")?;
    let xobjects = dict(pdf, &res, b"XObject")?;
    let source = operators(pdf, page)?;
    let mut output = Vec::new();
    let mut refused = Vec::new();
    let mut prepared = 0usize;
    let mut index = 0;
    while index < source.len() {
        let left = &source[index..];
        if left.len() >= 5 && TextRow::from_ops(&left[..5], pdf, &fonts).is_some() {
            output.extend_from_slice(&left[..5]);
            index += 5;
            continue;
        }
        let (draw, delta, count) = match left {
            [push, transform, op, pop, ..]
                if push.operator == "q"
                    && transform.operator == "cm"
                    && op.operator == "Do"
                    && pop.operator == "Q" =>
            {
                (op, translation(transform), 4)
            }
            [push, op, pop, ..]
                if push.operator == "q" && op.operator == "Do" && pop.operator == "Q" =>
            {
                (op, Some([0., 0.]), 3)
            }
            [op, ..] if op.operator == "Do" => (op, Some([0., 0.]), 1),
            _ => {
                return Err("page contains unsupported graphics state outside grouped text".into());
            }
        };
        let name = draw
            .operands
            .first()
            .and_then(|op| op.as_name().ok())
            .ok_or("invalid grouped resource name")?;
        match flatten_form(pdf, &xobjects, name, delta, &mut fonts) {
            Ok(operations) => {
                output.extend(operations);
                prepared += 1;
            }
            Err(reason) => {
                refused.push(format!("{}: {reason}", String::from_utf8_lossy(name)));
                output.extend_from_slice(&left[..count]);
            }
        }
        index += count;
    }
    if prepared == 0 {
        if refused.is_empty() {
            return Err("No editable grouped text was found on this page".into());
        }
        return Err(refused.join("; "));
    }
    res.set("Font", fonts);
    store_operators(pdf, page, res, output)?;
    Ok(json!({"prepared_groups":prepared,"repaired_fonts":0,"refused_groups":refused}))
}

fn flatten_form(
    pdf: &Document,
    xobjects: &Dictionary,
    name: &[u8],
    placement: Option<Vector>,
    fonts: &mut Dictionary,
) -> Result<Vec<Operation>, String> {
    let [dx, dy] = placement.ok_or("placement applies more than a translation")?;
    let form = xobjects
        .get_deref(name, pdf)
        .and_then(Object::as_stream)
        .map_err(|e| e.to_string())?;
    if form.dict.get(b"Subtype").and_then(Object::as_name).ok() != Some(b"Form")
        || [
            b"Group".as_slice(),
            b"StructParent",
            b"StructParents",
            b"OC",
            b"Ref",
            b"Metadata",
        ]
        .iter()
        .any(|key| form.dict.has(key))
    {
        return Err("unsupported form transparency, tagging or other draw state".into());
    }
    let [mx, my] = match form.dict.get(b"Matrix") {
        Ok(value) => translation(&Operation::new(
            "cm",
            value.as_array().map_err(|e| e.to_string())?.clone(),
        ))
        .ok_or("form matrix applies more than a translation")?,
        Err(_) => [0., 0.],
    };
    let bbox = form
        .dict
        .get_deref(b"BBox", pdf)
        .and_then(Object::as_array)
        .map_err(|e| e.to_string())?;
    let [low_x, low_y, high_x, high_y] = numeric::<4>(bbox).ok_or("invalid form bounds")?;
    let form_resources = dict(pdf, &form.dict, b"Resources")?;
    let form_fonts = dict(pdf, &form_resources, b"Font")?;
    let data = form
        .get_plain_content_with_limit(PAGE_BYTES)
        .map_err(|e| e.to_string())?;
    let body = Content::decode(&data)
        .map_err(|e| e.to_string())?
        .operations;
    if body.is_empty() || body.len() % 5 != 0 {
        return Err("the form is not made up of simple text rows".into());
    }
    let mut rows = Vec::new();
    for ops in body.as_chunks::<5>().0 {
        let row = TextRow::from_ops(ops, pdf, &form_fonts)
            .ok_or("the form contains unsupported text operators or faces")?;
        let [x, y] = row.at;
        if x - row.size * 0.1 < low_x
            || x + row.size * (0.6 * row.text.chars().count() as f32 + 0.1) > high_x
            || y - row.size * 0.3 < low_y
            || y + row.size > high_y
        {
            return Err("text overlaps the form clip".into());
        }
        rows.push(row);
    }
    let mut output = Vec::new();
    for mut row in rows {
        let value = form_fonts
            .get(&row.font)
            .map_err(|e| e.to_string())?
            .clone();
        row.font = register_resource(fonts, value, "SkafPreparedFont")?;
        row.at[0] += dx + mx;
        row.at[1] += dy + my;
        output.extend(row.operations()?);
    }
    Ok(output)
}

fn script(pdf: &mut Document, page: ObjectId, args: &Value) -> Result<Value, String> {
    let kind = args["script"].as_str().ok_or("missing script type")?;
    // Unicode 14 compatibility decompositions through U+20FF, in code point order.
    // Keep lowercase Latin, digits and math signs. Exclude the ordinal indicators.
    let (normal, raised) = match kind {
        "superscript" => (
            "231hjrwylsxabdegkmoptuvcfz0i456789+−=()n",
            "²³¹ʰʲʳʷʸˡˢˣᵃᵇᵈᵉᵍᵏᵐᵒᵖᵗᵘᵛᶜᶠᶻ⁰ⁱ⁴⁵⁶⁷⁸⁹⁺⁻⁼⁽⁾ⁿ",
        ),
        "subscript" => (
            "iruv0123456789+−=()aeoxhklmnpst",
            "ᵢᵣᵤᵥ₀₁₂₃₄₅₆₇₈₉₊₋₌₍₎ₐₑₒₓₕₖₗₘₙₚₛₜ",
        ),
        _ => return Err("invalid script selection".into()),
    };
    let paragraph = args["paragraph"]
        .as_u64()
        .and_then(|v| usize::try_from(v).ok())
        .and_then(|v| v.checked_sub(1))
        .ok_or("invalid paragraph index")?;
    let mut content = operators(pdf, page)?;
    let mut res = resources(pdf, page)?;
    let mut fonts = dict(pdf, &res, b"Font")?;
    if content.len() % 5 != 0
        || content
            .as_chunks::<5>()
            .0
            .iter()
            .any(|ops| TextRow::from_ops(ops, pdf, &fonts).is_none())
    {
        return Err("source text script requires simple Courier rows".into());
    }
    let mut rows: Vec<_> = content
        .as_chunks::<5>()
        .0
        .iter()
        .enumerate()
        .filter_map(|(i, ops)| TextRow::from_ops(ops, pdf, &fonts).map(|row| (i, row)))
        .collect();
    rows.sort_by(|(_, a), (_, b)| {
        b.at[1]
            .total_cmp(&a.at[1])
            .then(a.at[0].total_cmp(&b.at[0]))
    });
    if rows
        .windows(2)
        .any(|rows| (rows[0].1.at[1] - rows[1].1.at[1]).abs() < 1.8 * rows[0].1.size)
    {
        return Err("grouped paragraphs are unsupported by this script editor".into());
    }
    let (index, row) = rows
        .get_mut(paragraph)
        .ok_or("no such editable paragraph")?;
    let [from, to]: [usize; 2] = args
        .get("range")
        .cloned()
        .map(serde_json::from_value)
        .transpose()
        .map_err(|e| e.to_string())?
        .unwrap_or([0, row.text.len()]);
    let selected = row
        .text
        .get(from..to)
        .ok_or("script byte range is outside UTF-8 character boundaries")?;
    let (source, target) = if selected.chars().any(|ch| normal.contains(ch)) {
        (normal, raised)
    } else {
        (raised, normal)
    };
    let lookup: std::collections::BTreeMap<_, _> = source.chars().zip(target.chars()).collect();
    let translated: String = selected
        .chars()
        .map(|c| lookup.get(&c).copied().unwrap_or(c))
        .collect();
    if translated == selected {
        return Err("the selection has no characters that can take this script".into());
    }
    if !row.winansi && !translated.is_ascii() {
        let mut resource = fonts
            .get_deref(&row.font, pdf)
            .and_then(Object::as_dict)
            .map_err(|e| e.to_string())?
            .clone();
        resource.set("Encoding", "WinAnsiEncoding");
        row.font = register_resource(&mut fonts, Object::Dictionary(resource), "SkafScriptFont")?;
        row.winansi = true;
    }
    row.text.replace_range(from..to, &translated);
    content.splice(*index * 5..*index * 5 + 5, row.operations()?);
    res.set("Font", fonts);
    store_operators(pdf, page, res, content)?;
    Ok(json!({"paragraph":{"font":"Courier","lines":1,"text":row.text},"script":kind}))
}
