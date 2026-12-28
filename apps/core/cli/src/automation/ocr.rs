//! Local OCR. Pass a bounded raster on stdin, with no PDF paths or scripts on
//! the provider command line. Retained results belong to one document version.

pub(super) mod models;

use crate::pdf::Summary;
use lopdf::{
    Dictionary, Document, Object, ObjectId, Stream,
    content::{Content, Operation},
    dictionary,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    io::{Read, Seek, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

pub(crate) fn tools() -> Vec<Value> {
    let id = json!({"type":"integer","minimum":1});
    let text = json!({"type":"string"});
    let flag = json!({"type":"boolean"});
    let words = json!({"type":"array","maxItems":65536,"items":text});
    let mode = json!({"type":"string","enum":["searchable","editable"]});
    let mut detect = json!({"doc":id,"pages":{"type":"array","items":id,"minItems":1},"engine":text,"language":text,"model":text,
 "region":{"type":"array","items":{"type":"number"},"minItems":4,"maxItems":4},"dpi":{"type":"number","minimum":72,"maximum":600},
 "auto_rotate":flag,"binarize":flag,"denoise":flag,"deskew":flag,"force_ocr":flag,"skip_text_pages":flag,
 "strategy":{"type":"string","enum":["primary","confidence","rover"]}});
    let mut recognize = detect.clone();
    detect["retain_review"] = flag.clone();
    recognize["skip_text_files"] = flag.clone();
    recognize["output_mode"] = mode.clone();
    let mut batch = recognize.clone();
    for key in ["doc", "output_mode", "pages", "region"] {
        batch.as_object_mut().unwrap().remove(key);
    }
    batch["paths"] = json!({"type":"array","minItems":1,"items":text});
    batch["folder"] = text.clone();
    recognize["out"] = text.clone();
    let correction = json!({"type":"object","properties":{"page":id,"text":text,"word":id},"required":["page","text","word"],"additionalProperties":false});
    [
 ("ocr_engines","List available local text recognition providers.",Some("ocr.recognize"),true,json!([]),json!({})),
 ("ocr_status","Report the local provider version and model search locations.",Some("ocr.recognize"),true,json!([]),json!({})),
 ("ocr_dictionary","Read or edit the word list for a language.",Some("ocr.correct"),false,json!(["path"]),json!({"path":text,"add":words,"remove":words})),
 ("ocr_words","Locate words in a page image and report recognition confidence.",None,true,json!(["doc"]),detect),
 ("ocr_recognize","Add searchable text to a scan or create an editable PDF.",Some("ocr.recognize"),false,json!(["doc"]),recognize),
 ("ocr_recognize_files","Run local recognition on a series of PDFs.",Some("ocr.recognize_batch"),false,json!(["paths","folder"]),batch),
 ("ocr_review_apply","Apply corrections to a retained word list or discard it.",Some("ocr.correct"),false,json!(["doc","review"]),
 json!({"doc":id,"review":id,"discard":flag,"corrections":{"type":"array","items":correction,"maxItems":65536},"output_mode":mode,"out":text}))
 ].into_iter().map(|(name,description,command,read_only,required,properties)|json!({"name":name,"description":description,"command":command,"read_only":read_only,"input_schema":{"type":"object","properties":properties,"required":required,"additionalProperties":false}})).collect()
}

pub(crate) fn roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(path) = std::env::var_os("SKAF_MODELS") {
        roots.push(path.into())
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        roots.push(dir.join("models"));
        if let Some(base) = dir.parent() {
            roots.extend([
                base.join("Resources/models"),
                base.join("share/skaf/models"),
            ]);
        }
    }
    roots
}

fn program() -> Option<PathBuf> {
    let search = std::env::var_os("PATH")?;
    std::env::split_paths(&search)
        .filter(|p| p.is_absolute())
        .map(|p| p.join("tesseract"))
        .find(|p| p.is_file())
}
fn invoke(binary: &Path, options: &[&str], image: &[u8]) -> Result<String, String> {
    let mut source = tempfile::tempfile().map_err(|e| e.to_string())?;
    source
        .write_all(image)
        .and_then(|_| source.rewind())
        .map_err(|e| e.to_string())?;
    let mut destination = tempfile::tempfile().map_err(|e| e.to_string())?;
    let copy = destination.try_clone().map_err(|e| e.to_string())?;
    let mut child = Command::new(binary)
        .args(options)
        .stdin(source)
        .stdout(copy)
        .stderr(Stdio::null())
        .env("OMP_THREAD_LIMIT", "1")
        .spawn()
        .map_err(|e| e.to_string())?;
    let start = Instant::now();
    let limit = if image.is_empty() { 3 } else { 45 };
    loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            if !status.success() {
                return Err(format!("OCR provider failed ({status})"));
            }
            break;
        }
        if start.elapsed() > Duration::from_secs(limit)
            || destination.metadata().map_err(|e| e.to_string())?.len() > 8 * 1024 * 1024
        {
            let _ = child.kill();
            let _ = child.wait();
            return Err("OCR provider exceeded time or output limit".into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    destination.rewind().map_err(|e| e.to_string())?;
    let mut text = String::new();
    destination
        .take(8 * 1024 * 1024 + 1)
        .read_to_string(&mut text)
        .map_err(|e| e.to_string())?;
    if text.len() > 8 * 1024 * 1024 {
        return Err("OCR result too large".into());
    }
    Ok(text)
}
pub(crate) fn status(tool: &str) -> Value {
    let provider = program().and_then(|exe| {
        invoke(&exe, &["--version"], &[])
            .ok()
            .map(|s| (exe, s.lines().next().unwrap_or_default().to_owned()))
    });
    let installed = provider.is_some();
    let reason = "This build has no bundled recognition model.";
    if tool == "ocr_engines" {
        let mut tesseract = json!({"engine":"tesseract","name":"tesseract","label":null,"languages":["en"],"source":"program","runnable":installed});
        if !installed {
            tesseract["unavailable"] =
                json!("Tesseract was not found on the executable search path.");
        }
        return json!({"engines":[{"engine":"ocrs","name":"ocrs","label":null,"languages":["en"],"source":"built-in","runnable":false,"unavailable":reason},tesseract],"notes":[]});
    }
    let tesseract = if let Some((path, version)) = provider {
        json!({"available":true,"id":"tesseract","path":path,"version":version})
    } else {
        json!({"available":false,"id":"tesseract","unavailable":"Tesseract is unavailable."})
    };
    json!({"available":installed,"engines":[{"id":"ocrs","available":false,"unavailable":reason},tesseract],"search_dirs":roots(),"languages":if installed{json!([{"code":"en","name":"English"}])}else{json!([])}})
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DictionaryRequest {
    pub path: PathBuf,
    add: Option<Vec<String>>,
    remove: Option<Vec<String>>,
}
impl DictionaryRequest {
    pub(crate) fn update(
        self,
        existing: Option<&[u8]>,
    ) -> Result<(Value, Option<Vec<u8>>), String> {
        let name = self
            .path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|n| n.strip_prefix("ocr-dictionary-"))
            .and_then(|n| n.strip_suffix(".txt"))
            .ok_or("invalid OCR dictionary filename")?;
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        {
            return Err("invalid language identifier".into());
        }
        let modifying = self.add.is_some() || self.remove.is_some();
        if !modifying && existing.is_none() {
            return Err("dictionary file does not exist".into());
        }
        let parse = |s: &str| -> Result<String, String> {
            if s.trim().is_empty() || s.len() > 2048 || s.chars().any(char::is_control) {
                return Err("invalid dictionary entry".into());
            }
            Ok(s.trim().to_lowercase())
        };
        let mut words = BTreeSet::new();
        let previous =
            std::str::from_utf8(existing.unwrap_or_default()).map_err(|e| e.to_string())?;
        for line in previous.lines().filter(|line| !line.trim().is_empty()) {
            words.insert(parse(line)?);
        }
        for s in self.add.unwrap_or_default() {
            words.insert(parse(&s)?);
        }
        for s in self.remove.unwrap_or_default() {
            words.remove(&parse(&s)?);
        }
        if words.len() > 65536 {
            return Err("too many dictionary entries".into());
        }
        let bytes = modifying.then(|| {
            words
                .iter()
                .flat_map(|s| s.bytes().chain(std::iter::once(b'\n')))
                .collect()
        });
        Ok((json!({"count":words.len(),"words":words}), bytes))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Options {
    #[serde(rename = "doc")]
    _doc: Option<usize>,
    pub pages: Option<Vec<u32>>,
    dpi: Option<f32>,
    pub region: Option<[f32; 4]>,
    engine: Option<String>,
    model: Option<String>,
    language: Option<String>,
    strategy: Option<String>,
    binarize: Option<bool>,
    deskew: Option<bool>,
    denoise: Option<bool>,
    auto_rotate: Option<bool>,
    force_ocr: Option<bool>,
    skip_text_pages: Option<bool>,
    pub skip_text_files: Option<bool>,
    pub output_mode: Option<String>,
    pub out: Option<PathBuf>,
    pub retain_review: Option<bool>,
}
#[derive(Clone)]
pub(crate) struct Page {
    page: u32,
    words: Vec<Word>,
    skipped: bool,
}
#[derive(Clone)]
struct Word {
    text: String,
    rect: [f32; 4],
    confidence: f32,
}
#[derive(Clone)]
pub(crate) struct Recognition {
    pages: Vec<Page>,
}
pub(crate) struct Change {
    edits: Vec<(ObjectId, Dictionary, Dictionary)>,
}
impl Change {
    pub(crate) fn label(&self) -> &str {
        "Recognize text"
    }
    pub(crate) fn apply(&self, pdf: &mut Document, forward: bool) -> Result<(), String> {
        for (id, before, after) in &self.edits {
            *pdf.get_dictionary_mut(*id).map_err(|e| e.to_string())? =
                if forward { after } else { before }.clone();
        }
        Ok(())
    }
}
pub(crate) fn recognize(doc: &Document, options: &Options) -> Result<Recognition, String> {
    if options.model.is_some()
        || options
            .engine
            .as_deref()
            .is_some_and(|s| !matches!(s, "tesseract" | "auto"))
        || options.strategy.as_deref().is_some_and(|s| s != "primary")
        || [options.deskew, options.denoise, options.auto_rotate].contains(&Some(true))
    {
        return Err("selected OCR model, strategy or preprocessing is unavailable".into());
    }
    let dpi = options.dpi.unwrap_or(300.);
    if !(72.0..=600.0).contains(&dpi) {
        return Err("OCR resolution must be between 72 and 600 dpi".into());
    }
    let language = match options.language.as_deref().unwrap_or("en") {
        "en" | "eng" => "eng",
        s if s.len() == 3 && s.bytes().all(|b| b.is_ascii_alphabetic()) => s,
        _ => return Err("unsupported OCR language".into()),
    };
    let ids = doc.get_pages();
    let selected = options
        .pages
        .clone()
        .unwrap_or_else(|| ids.keys().copied().collect());
    if selected.is_empty() || selected.len() > 1000 {
        return Err("expected 1 to 1000 pages".into());
    }
    let mut pages = vec![];
    let mut total = 0;
    let mut seen = BTreeSet::new();
    let start = Instant::now();
    for number in selected {
        if !seen.insert(number) {
            continue;
        }
        let id = *ids.get(&number).ok_or("invalid OCR page")?;
        let skip = options.force_ocr != Some(true)
            && (options.skip_text_pages.unwrap_or(true) || options.skip_text_files == Some(true))
            && doc
                .extract_text(&[number])
                .is_ok_and(|s| !s.trim().is_empty());
        let mut page = Page {
            page: number,
            words: vec![],
            skipped: skip,
        };
        if skip {
            pages.push(page);
            continue;
        }
        if start.elapsed() > Duration::from_secs(180) {
            return Err("recognition time budget exceeded".into());
        }
        let exe = program().ok_or("Tesseract is unavailable")?;
        let (mut png, width, height) = crate::automation::recognition_image(doc, number, dpi)?;
        let [w, h] = Summary { document: doc }
            .dimensions(id)
            .ok_or("invalid page bounds")?;
        let (sx, sy) = (w / width as f32, h / height as f32);
        let mut offset = [0., 0.];
        if options.region.is_some() || options.binarize == Some(true) {
            let mut image = image::load_from_memory(&png).map_err(|e| e.to_string())?;
            if let Some([left, top, right, bottom]) = options.region {
                if !(left >= 0.
                    && top >= 0.
                    && right <= w
                    && bottom <= h
                    && left < right
                    && top < bottom)
                {
                    return Err("invalid OCR region".into());
                }
                offset = [left, top];
                image = image.crop_imm(
                    (left / sx) as u32,
                    (top / sy) as u32,
                    ((right - left) / sx).ceil() as u32,
                    ((bottom - top) / sy).ceil() as u32,
                );
            }
            if options.binarize == Some(true) {
                let mut gray = image.into_luma8();
                for v in gray.as_mut() {
                    *v = if *v >= 140 { 255 } else { 0 };
                }
                image = image::DynamicImage::ImageLuma8(gray);
            }
            png.clear();
            image
                .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
                .map_err(|e| e.to_string())?;
        }
        let data = invoke(
            &exe,
            &[
                "stdin",
                "stdout",
                "--dpi",
                &dpi.round().to_string(),
                "-l",
                language,
                "tsv",
            ],
            &png,
        )?;
        for line in data.lines().skip(1) {
            let parts = line.splitn(12, '\t').collect::<Vec<_>>();
            if parts.len() != 12 || parts[0] != "5" || parts[11].trim().is_empty() {
                continue;
            }
            let field = |i: usize| {
                parts[i]
                    .parse::<f32>()
                    .ok()
                    .filter(|n| n.is_finite())
                    .ok_or("malformed OCR word box")
            };
            total += 1;
            if total > 65536 {
                return Err("too many recognized words".into());
            }
            let rect = [
                field(6)? * sx + offset[0],
                field(7)? * sy + offset[1],
                field(8)? * sx,
                field(9)? * sy,
            ];
            page.words.push(Word {
                text: parts[11].trim().into(),
                rect,
                confidence: (field(10)? * 10.).round() / 10.,
            });
        }
        pages.push(page);
    }
    Ok(Recognition { pages })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Correction {
    page: u32,
    word: usize,
    text: String,
}
impl Recognition {
    pub(crate) fn skipped(&self) -> Vec<u32> {
        self.pages
            .iter()
            .filter(|p| p.skipped)
            .map(|p| p.page)
            .collect()
    }
    pub(crate) fn count(&self) -> usize {
        self.pages.iter().map(|p| p.words.len()).sum()
    }
    pub(crate) fn correct(&mut self, changes: Vec<Correction>) -> Result<(), String> {
        for change in &changes {
            if change.text.len() > 1024
                || !self
                    .pages
                    .iter()
                    .any(|p| p.page == change.page && (1..=p.words.len()).contains(&change.word))
            {
                return Err("invalid word correction".into());
            }
        }
        for change in changes {
            let page = self
                .pages
                .iter_mut()
                .find(|p| p.page == change.page)
                .ok_or("missing OCR page")?;
            page.words[change.word - 1].text = change.text;
        }
        Ok(())
    }
    pub(crate) fn report(&self, detail: bool) -> Value {
        let mut suspects = 0;
        let mut rows = vec![];
        for page in &self.pages {
            let mut row = json!({"page":page.page});
            if page.skipped {
                row["skipped"] = json!("Detected existing text on this page");
            }
            if detail || !page.skipped {
                row["already_on_page"] = json!(0);
            }
            if detail {
                let count = page.words.len();
                row["mean_confidence"] =
                    json!((count > 0).then(
                        || page.words.iter().map(|w| w.confidence).sum::<f32>() / count as f32
                    ));
                row["words"]=json!(page.words.iter().map(|w|{
                let low=w.confidence<80.;
                suspects+=usize::from(low);
                json!({"text":w.text,"box":w.rect,"confidence":w.confidence,"suspect":low,"source":"tesseract","band":if w.confidence>=90.{"high"}else if low{"low"}else{"medium"}})
            }).collect::<Vec<_>>());
            } else if !page.skipped {
                row["words"] = json!(page.words.len());
                row["text"] = json!(
                    page.words
                        .iter()
                        .map(|word| word.text.as_str())
                        .collect::<Vec<_>>()
                        .join(" ")
                );
            }
            rows.push(row);
        }
        let mut result = json!({"pages":rows,"words":self.count()});
        if detail {
            result["suspects"] = json!(suspects);
        }
        result
    }
    pub(crate) fn apply(
        &self,
        pdf: &mut Document,
        editable: bool,
    ) -> Result<Option<Change>, String> {
        let ids = pdf.get_pages();
        let mut edits = vec![];
        for page in &self.pages {
            if page.skipped || page.words.is_empty() {
                continue;
            }
            let id = ids[&page.page];
            let inspect = Summary { document: pdf };
            let [_, height] = inspect.dimensions(id).ok_or("invalid page size")?;
            let media = inspect
                .inherited(id, b"MediaBox")
                .and_then(|a| a.as_array().ok())
                .ok_or("missing page bounds")?;
            if media.len() != 4
                || media[0].as_float().ok() != Some(0.)
                || media[1].as_float().ok() != Some(0.)
                || inspect
                    .inherited(id, b"CropBox")
                    .is_some_and(|v| v.as_array().ok() != Some(media))
                || inspect
                    .inherited(id, b"Rotate")
                    .is_some_and(|v| v.as_i64().ok() != Some(0))
                || inspect
                    .inherited(id, b"UserUnit")
                    .is_some_and(|v| v.as_float().ok() != Some(1.))
            {
                return Err(
                    "placing OCR text requires an unrotated page with default coordinates".into(),
                );
            }
            let before = pdf.get_dictionary(id).map_err(|e| e.to_string())?.clone();
            let mut resources = inspect
                .inherited(id, b"Resources")
                .and_then(|d| d.as_dict().ok())
                .cloned()
                .unwrap_or_default();
            let mut fonts = resources
                .get_deref(b"Font", pdf)
                .and_then(Object::as_dict)
                .cloned()
                .unwrap_or_default();
            let name = (1..10000)
                .map(|n| format!("SkafOCR{n}"))
                .find(|name| !fonts.has(name.as_bytes()))
                .ok_or("too many fonts")?;
            fonts.set(name.as_bytes().to_vec(),dictionary!{"Type"=>"Font","Subtype"=>"Type1","BaseFont"=>"Helvetica","Encoding"=>"WinAnsiEncoding"});
            resources.set("Font", fonts);
            let mut ops = vec![
                Operation::new("q", vec![]),
                Operation::new("BT", vec![]),
                Operation::new("Tr", vec![if editable { 0.into() } else { 3.into() }]),
            ];
            for word in &page.words {
                if word.text.is_empty() {
                    continue;
                }
                if !word.text.is_ascii() {
                    return Err(
                        "this output requires a font covering the recognized characters".into(),
                    );
                }
                let [x, y, w, h] = word.rect;
                let size = h.max(1.);
                let scale = w / (word.text.len() as f32 * size * 0.52);
                ops.extend([
                    Operation::new("Tf", vec![name.as_str().into(), size.into()]),
                    Operation::new(
                        "Tm",
                        vec![
                            scale.into(),
                            0.into(),
                            0.into(),
                            1.into(),
                            x.into(),
                            (height - y - h).into(),
                        ],
                    ),
                    Operation::new("Tj", vec![Object::string_literal(word.text.as_bytes())]),
                ]);
            }
            ops.extend([Operation::new("ET", vec![]), Operation::new("Q", vec![])]);
            let mut after = before.clone();
            let mut streams = pdf.get_page_contents(id);
            let bytes = Content { operations: ops }
                .encode()
                .map_err(|e| e.to_string())?;
            if editable {
                if streams.len() != 1
                    || !crate::automation::pages::navigation::execute(
                        "page_images",
                        json!({"doc":1,"page":page.page}),
                        pdf,
                    )?
                    .get("count")
                    .is_some_and(|n| n == 1)
                {
                    return Err("editable output requires a single raster page".into());
                }
                // Only replace a full-page scan. Arbitrary graphics must survive.
                if !crate::automation::pages::edit::is_full_scan(pdf, id)? {
                    return Err("editable output requires a complete scan".into());
                }
                streams.clear();
            }
            streams.push(pdf.add_object(Stream::new(dictionary! {}, bytes)));
            after.set(
                "Contents",
                streams
                    .into_iter()
                    .map(Object::Reference)
                    .collect::<Vec<_>>(),
            );
            after.set("Resources", resources);
            edits.push((id, before, after));
        }
        let change = Change { edits };
        change.apply(pdf, true)?;
        Ok((!change.edits.is_empty()).then_some(change))
    }
}
