use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

use lopdf::{Dictionary, Document, ObjectId, Stream, content::Content};
use serde::Deserialize;
use serde_json::{Value, json};

const DECODE_LIMIT: usize = 16 * 1024 * 1024;
const RESPONSE_LIMIT: usize = 64 * 1024 * 1024;

pub(crate) fn names() -> &'static [&'static str] {
    &[
        "text_extract",
        "text_find",
        "text_lines",
        "text_paragraphs",
        "text_styles",
        "text_word_count",
    ]
}

pub(crate) fn tools() -> Vec<Value> {
    let page = json!({"type":"integer","minimum":1});
    let pages = json!({"type":"array","minItems":1,"items":page});
    let flag = json!({"type":"boolean"});
    let mut export = tool(
        "doc_export_text",
        "Write selected pages as UTF-8 text separated by form feeds.",
        "export.text",
        &["doc", "path"],
        json!({"doc":page,"pages":pages,"path":{"type":"string"}}),
    );
    export["read_only"] = json!(false);
    let mut styles = tool(
        "text_styles",
        "Count the source lines and pages by text style.",
        "",
        &["doc"],
        json!({"doc":page}),
    );
    styles["command"] = Value::Null;
    vec![
        export,
        styles,
        tool(
            "text_extract",
            "Extract text from selected pages, optionally as HTML or within a rectangle.",
            "edit.column_select",
            &["doc"],
            json!({"doc":page,"pages":pages,"format":{"type":"string","enum":["text","html"]},
                "rect":{"type":"array","items":{"type":"number"},"maxItems":4,"minItems":4}}),
        ),
        tool(
            "text_find",
            "Search page text without regard to case or consecutive whitespace.",
            "edit.find",
            &["doc", "query"],
            json!({"doc":page,"query":{"type":"string","minLength":1},"start_page":page,
                "limit":page,"skip":{"type":"integer","minimum":0},"stop_at_limit":flag}),
        ),
        tool(
            "text_lines",
            "List positioned source text lines on a supported page.",
            "edit.edit_text",
            &["doc", "page"],
            json!({"doc":page,"page":page}),
        ),
        tool(
            "text_paragraphs",
            "Describe the text paragraph on a supported page.",
            "edit.edit_text",
            &["doc", "page"],
            json!({"doc":page,"page":page}),
        ),
        tool(
            "text_word_count",
            "Count words and characters across the requested pages.",
            "file.word_count",
            &["doc"],
            json!({"doc":page,"pages":pages,"exclude_code":flag,"exclude_tables":flag,"exclude_images":flag}),
        ),
    ]
}

fn tool(
    name: &str,
    description: &str,
    command: &str,
    required: &[&str],
    properties: Value,
) -> Value {
    json!({"name":name,"description":description,"command":command,"read_only":true,"input_schema":{
        "type":"object","additionalProperties":false,"required":required,"properties":properties}})
}

pub(crate) fn execute(name: &str, args: Value, pdf: &Document) -> Result<Value, String> {
    match name {
        "text_extract" => extract(pdf, decode(args)?),
        "text_word_count" => count(pdf, decode(args)?),
        "text_find" => find(pdf, decode(args)?),
        "text_lines" => text_lines(pdf, decode::<Page>(args)?.page),
        "text_paragraphs" => paragraphs(pdf, decode::<Page>(args)?.page),
        "text_styles" => {
            let _: NoOptions = decode(args)?;
            styles(pdf)
        }
        _ => Err(format!("unknown text tool {name:?}")),
    }
}

pub(crate) fn export(args: Value, pdf: &Document) -> Result<(PathBuf, Vec<u8>, Value), String> {
    let args: Export = decode(args)?;
    let selected = page_selection(pdf, args.pages)?;
    let mut output = Vec::new();
    for (index, &page) in selected.iter().enumerate() {
        let text = read_text(pdf, page)?;
        let body = text.trim_end().as_bytes();
        if output.len() + body.len() + 2 > RESPONSE_LIMIT {
            return Err(String::from("text export exceeds 64 MiB"));
        }
        if index != 0 {
            output.push(0x0c);
        }
        output.extend_from_slice(body);
        output.push(b'\n');
    }
    let result = json!({"bytes":output.len(),"pages":selected.len()});
    Ok((args.path, output, result))
}

fn decode<T: serde::de::DeserializeOwned>(args: Value) -> Result<T, String> {
    let mut args = args
        .as_object()
        .cloned()
        .ok_or_else(|| String::from("expected argument object"))?;
    args.remove("doc");
    serde_json::from_value(Value::Object(args)).map_err(|error| error.to_string())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Extract {
    pages: Option<Vec<u32>>,
    format: Option<Format>,
    rect: Option<[f32; 4]>,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Format {
    Text,
    Html,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Count {
    pages: Option<Vec<u32>>,
    #[serde(default)]
    exclude_code: bool,
    #[serde(default)]
    exclude_tables: bool,
    #[serde(default)]
    exclude_images: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Find {
    query: String,
    start_page: Option<u32>,
    limit: Option<usize>,
    #[serde(default)]
    skip: usize,
    #[serde(default)]
    stop_at_limit: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    page: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NoOptions {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Export {
    path: PathBuf,
    pages: Option<Vec<u32>>,
}

#[derive(Default)]
struct Style {
    lines: usize,
    pages: usize,
    last_page: u32,
    sample: String,
}

fn styles(pdf: &Document) -> Result<Value, String> {
    let mut grouped: BTreeMap<(u32, &'static str), Style> = BTreeMap::new();
    for (page, id) in pdf.get_pages().into_iter().take(5000) {
        for line in source_lines(pdf, id, false, Layout::Style)? {
            let text = line.text.trim();
            if text.is_empty() {
                continue;
            }
            let style = grouped.entry((line.size.to_bits(), line.font)).or_default();
            style.lines += 1;
            if style.last_page != page {
                style.pages += 1;
                style.last_page = page;
            }
            if style.sample.is_empty() {
                style.sample = text.to_owned();
            }
        }
    }
    let styles: Vec<_> = grouped
        .into_iter()
        .rev()
        .map(|((size, font), style)| {
            json!({"bold":font.contains("Bold"),"font":font,"italic":font.contains("Italic") || font.contains("Oblique"),"lines":style.lines,
            "pages":style.pages,"sample":style.sample,"size":f32::from_bits(size)})
        })
        .collect();
    Ok(json!({"styles":styles}))
}

fn single_paragraph(pdf: &Document, page: u32) -> Result<(ObjectId, Option<Line>), String> {
    let page_id = *pdf
        .get_pages()
        .get(&page)
        .ok_or_else(|| format!("page {page} does not exist"))?;
    let mut lines = courier_lines(pdf, page_id, false)?;
    if lines.len() > 1 {
        return Err(String::from(
            "paragraph grouping for multiple lines is unavailable",
        ));
    }
    Ok((page_id, lines.pop()))
}

fn paragraphs(pdf: &Document, page: u32) -> Result<Value, String> {
    let (_, line) = single_paragraph(pdf, page)?;
    let paragraphs: Vec<_> = line.into_iter().map(|line| {
        let rect = line.editor_rect();
        json!({"paragraph":1,"text":line.text.trim(),"editor_text":line.text,"rect":rect,"font":"Courier",
            "size":line.size,"lines":[1],"rows":[[1]]})
    }).collect();
    Ok(json!({"page":page,"count":paragraphs.len(),"paragraphs":paragraphs}))
}

fn text_lines(pdf: &Document, page: u32) -> Result<Value, String> {
    let id = *pdf
        .get_pages()
        .get(&page)
        .ok_or_else(|| format!("page {page} does not exist"))?;
    let lines: Vec<_> = courier_lines(pdf,id,false)?.into_iter().enumerate().map(|(index,line)| {
        json!({"line":index+1,"text":line.text,"rect":line.editor_rect(),"size":line.size,"font":"Courier"})
    }).collect();
    Ok(json!({"page":page,"count":lines.len(),"lines":lines}))
}

pub(crate) fn suppress_paragraph(pdf: &mut Document, page: u32, index: u32) -> Result<(), String> {
    let (page_id, line) = single_paragraph(pdf, page)?;
    let line = line
        .filter(|_| index == 1)
        .ok_or_else(|| format!("no paragraph {index} on page {page}"))?;
    let bytes = pdf
        .get_page_content_with_limit(page_id, DECODE_LIMIT)
        .map_err(|error| error.to_string())?;
    let mut content = Content::decode(&bytes).map_err(|error| error.to_string())?;
    content.operations.remove(line.operation);
    let contents = pdf.add_object(Stream::new(
        Dictionary::new(),
        content.encode().map_err(|error| error.to_string())?,
    ));
    pdf.get_dictionary_mut(page_id)
        .map_err(|error| error.to_string())?
        .set("Contents", contents);
    Ok(())
}

fn page_selection(pdf: &Document, selection: Option<Vec<u32>>) -> Result<Vec<u32>, String> {
    let pages = pdf.get_pages();
    let selected = selection.unwrap_or_else(|| pages.keys().copied().collect());
    if selected.is_empty() {
        return Err(String::from("at least one page is required"));
    }
    if let Some(invalid) = selected.iter().find(|page| !pages.contains_key(page)) {
        return Err(format!("page {invalid} does not exist"));
    }
    Ok(selected)
}

pub(crate) fn read_text(pdf: &Document, page: u32) -> Result<String, String> {
    pdf.extract_text_with_limit(&[page], DECODE_LIMIT)
        .map(|text| text.trim_end_matches('\n').to_owned())
        .map_err(|error| format!("page {page}: {error}"))
}

fn extract(pdf: &Document, args: Extract) -> Result<Value, String> {
    let html = matches!(args.format, Some(Format::Html));
    if args.rect.is_some_and(|[x0, y0, x1, y1]| x0 > x1 || y0 > y1) {
        return Err(String::from(
            "rect must be ordered from the upper left to the lower right",
        ));
    }
    let pages = pdf.get_pages();
    let mut output = Vec::new();
    let mut bytes = 0;
    let mut html_bytes = 0;
    for page in page_selection(pdf, args.pages)? {
        let value = if html || args.rect.is_some() {
            let lines = courier_lines(pdf, pages[&page], false)?;
            let mut text = Vec::new();
            let mut formatted = String::new();
            for line in lines {
                let selected = line.in_rect(args.rect);
                if !selected.is_empty() {
                    if html {
                        use std::fmt::Write as _;
                        let escaped = selected
                            .replace('&', "&amp;")
                            .replace('<', "&lt;")
                            .replace('>', "&gt;");
                        let _ = writeln!(
                            formatted,
                            "<p style=\"margin:0\"><span style=\"font-family:'Courier';font-size:{}pt\">{escaped}</span></p>",
                            line.size
                        );
                    }
                    text.push(selected);
                }
            }
            html_bytes += formatted.len();
            if html_bytes > RESPONSE_LIMIT / 2 {
                return Err(String::from("formatted response exceeds 32 MiB"));
            }
            if html {
                json!({"page":page,"text":text.join("\n"),"html":formatted,"styles_incomplete":false})
            } else {
                json!({"page":page,"text":text.join("\n")})
            }
        } else {
            json!({"page":page,"text":read_text(pdf,page)?})
        };
        bytes += value.to_string().len() + 1;
        if bytes > RESPONSE_LIMIT {
            return Err(String::from("text response exceeds 64 MiB"));
        }
        output.push(value);
    }
    let mut result = json!({"pages":output});
    if html {
        result["html_truncated"] = json!(false);
    }
    Ok(result)
}

#[derive(Default)]
struct Counts {
    words: usize,
    characters: usize,
    nonspaces: usize,
}

impl Counts {
    fn of(text: &str) -> Self {
        let mut previous_was_word = false;
        let mut chars = text.chars().peekable();
        let mut result = Self::default();
        while let Some(ch) = chars.next() {
            result.characters += 1;
            result.nonspaces += usize::from(!ch.is_whitespace());
            let is_word = ch.is_alphanumeric();
            if is_word && !previous_was_word {
                result.words += 1;
            }
            previous_was_word = is_word
                || matches!(ch, '\'' | '’')
                    && previous_was_word
                    && chars.peek().is_some_and(|next| next.is_alphanumeric());
        }
        result
    }

    fn json(&self) -> Value {
        json!({"words":self.words,"characters":self.characters,"characters_without_spaces":self.nonspaces})
    }
}

fn count(pdf: &Document, args: Count) -> Result<Value, String> {
    let tagged = pdf
        .catalog()
        .is_ok_and(|catalog| catalog.has(b"StructTreeRoot"));
    if tagged && (args.exclude_code || args.exclude_tables || args.exclude_images) {
        return Err(String::from(
            "structural exclusions for tagged PDFs are unavailable",
        ));
    }
    let pages = pdf.get_pages();
    let selected: BTreeSet<_> = page_selection(pdf, args.pages)?.into_iter().collect();
    let mut output = Vec::new();
    let mut total = Counts::default();
    let mut without = 0;
    for page in selected {
        let text = if args.exclude_images {
            courier_lines(pdf, pages[&page], true)?
                .into_iter()
                .map(|line| line.text)
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            read_text(pdf, page)?
        };
        let counts = Counts::of(&text);
        without += usize::from(text.trim().is_empty());
        total.words += counts.words;
        total.characters += counts.characters;
        total.nonspaces += counts.nonspaces;
        output.push(json!({"page":page,"counts":counts.json()}));
    }
    Ok(
        json!({"pages":output,"total":total.json(),"pages_without_text":without,
        "unclassified_structure":args.exclude_code || args.exclude_tables}),
    )
}

struct Line {
    operation: usize,
    text: String,
    font: &'static str,
    x: f32,
    baseline: f32,
    size: f32,
}

impl Line {
    fn editor_rect(&self) -> [f32; 4] {
        let [left, _, right, _] = self.rect(0, self.text.len());
        [
            left,
            self.baseline - 0.9 * self.size,
            right,
            self.baseline + 0.25 * self.size,
        ]
    }

    fn rect(&self, start: usize, end: usize) -> [f32; 4] {
        let advance = self.size * 0.6;
        [
            self.x + advance * start as f32,
            self.baseline - self.size * 0.8,
            self.x + advance * end as f32,
            self.baseline + self.size * 0.2,
        ]
    }

    fn in_rect(&self, rect: Option<[f32; 4]>) -> String {
        let Some([x0, y0, x1, y1]) = rect else {
            return self.text.clone();
        };
        self.text
            .chars()
            .enumerate()
            .filter_map(|(index, ch)| {
                let [l, t, r, b] = self.rect(index, index + 1);
                ((x0..=x1).contains(&((l + r) / 2.0)) && (y0..=y1).contains(&((t + b) / 2.0)))
                    .then_some(ch)
            })
            .collect()
    }
}

fn courier_lines(
    pdf: &Document,
    page: ObjectId,
    exclude_hidden: bool,
) -> Result<Vec<Line>, String> {
    source_lines(pdf, page, exclude_hidden, Layout::Geometry)
}

#[derive(Clone, Copy)]
enum Layout {
    Geometry,
    Style,
}

fn source_lines(
    pdf: &Document,
    page: ObjectId,
    exclude_hidden: bool,
    layout: Layout,
) -> Result<Vec<Line>, String> {
    let metadata = crate::pdf::Summary { document: pdf };
    let unsupported = || {
        String::from(match layout {
            Layout::Geometry => "text geometry only supports untransformed ASCII Courier text",
            Layout::Style => {
                "text styles only support untransformed ASCII text with a standard font"
            }
        })
    };
    let rotation = metadata
        .inherited(page, b"Rotate")
        .and_then(|angle| angle.as_i64().ok())
        .unwrap_or(0);
    let unit = metadata
        .inherited(page, b"UserUnit")
        .and_then(|size| size.as_float().ok())
        .unwrap_or(1.0);
    let media = metadata
        .inherited(page, b"MediaBox")
        .and_then(|box_| box_.as_array().ok())
        .ok_or_else(unsupported)?;
    let [_, _, _, top] = media
        .iter()
        .map(|n| n.as_float())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| unsupported())?
        .try_into()
        .map_err(|_| unsupported())?;
    let left = media[0].as_float().map_err(|_| unsupported())?;
    if rotation.rem_euclid(360) != 0
        || unit != 1.0
        || metadata.inherited(page, b"CropBox").is_some()
    {
        return Err(unsupported());
    }
    let content = pdf
        .get_page_content_with_limit(page, DECODE_LIMIT)
        .map_err(|err| err.to_string())?;
    let operations = Content::decode(&content)
        .map_err(|err| err.to_string())?
        .operations;
    let fonts = pdf.get_page_fonts(page).map_err(|err| err.to_string())?;
    let mut lines: Vec<Line> = Vec::new();
    let mut baselines = BTreeSet::new();
    let (mut x, mut y, mut size, mut leading) = (0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32);
    let mut current_font = None;
    let mut hidden = false;
    for (operation, op) in operations.into_iter().enumerate() {
        let number = |index: usize| {
            op.operands
                .get(index)
                .and_then(|value| value.as_float().ok())
                .filter(|v| v.is_finite())
                .ok_or_else(unsupported)
        };
        match op.operator.as_str() {
            "BT" => {
                x = 0.0;
                y = 0.0;
            }
            "ET" => {}
            "Tf" => {
                let font = op.operands.first().and_then(|name| name.as_name().ok());
                current_font = font
                    .and_then(|name| fonts.get(name))
                    .filter(|font| {
                        !font.has(b"Encoding") && !font.has(b"ToUnicode") && !font.has(b"Widths")
                    })
                    .and_then(|font| {
                        standard_font(font.get(b"BaseFont").ok()?.as_name().ok()?, layout)
                    });
                size = number(1)?;
            }
            "Tm" => {
                if number(0)? != 1.0 || number(1)? != 0.0 || number(2)? != 0.0 || number(3)? != 1.0
                {
                    return Err(unsupported());
                }
                x = number(4)?;
                y = number(5)?;
            }
            "Td" | "TD" => {
                x += number(0)?;
                let vertical = number(1)?;
                y += vertical;
                if op.operator == "TD" {
                    leading = -vertical;
                }
            }
            "TL" => leading = number(0)?,
            "T*" => y -= leading,
            "Tr" if number(0)? == 0.0 => hidden = false,
            "Tr" if number(0)? == 3.0 && exclude_hidden => hidden = true,
            "Tj" => {
                if hidden {
                    continue;
                }
                let font = current_font
                    .filter(|_| size > 0.0)
                    .ok_or_else(unsupported)?;
                let data = op
                    .operands
                    .first()
                    .and_then(|text| text.as_str().ok())
                    .ok_or_else(unsupported)?;
                if data.iter().any(|b| !matches!(b, 32..=126)) {
                    return Err(unsupported());
                }
                // A second text run on the same baseline requires advancing the text matrix.
                let baseline = top - y;
                if !baseline.is_finite()
                    || !x.is_finite()
                    || !top.is_finite()
                    || !left.is_finite()
                    || !baselines.insert(if baseline == 0.0 {
                        0
                    } else {
                        baseline.to_bits()
                    })
                {
                    return Err(unsupported());
                }
                let text = String::from_utf8(data.to_vec()).map_err(|_| unsupported())?;
                lines.push(Line {
                    operation,
                    text,
                    font,
                    x: x - left,
                    baseline,
                    size,
                });
            }
            _ => return Err(unsupported()),
        }
    }
    lines.sort_by(|a, b| a.baseline.total_cmp(&b.baseline));
    Ok(lines)
}

fn standard_font(name: &[u8], layout: Layout) -> Option<&'static str> {
    if name == b"Courier" {
        return Some("Courier");
    }
    if matches!(layout, Layout::Geometry) {
        return None;
    }
    [
        "Courier-Bold",
        "Courier-Oblique",
        "Courier-BoldOblique",
        "Helvetica",
        "Helvetica-Bold",
        "Helvetica-Oblique",
        "Helvetica-BoldOblique",
        "Times-Roman",
        "Times-Bold",
        "Times-Italic",
        "Times-BoldItalic",
    ]
    .into_iter()
    .find(|font| font.as_bytes() == name)
}

fn find(pdf: &Document, args: Find) -> Result<Value, String> {
    let pattern = normalized(&args.query).0;
    if args.query.is_empty() {
        return Err(String::from("query must not be empty"));
    }
    let start = args.start_page.unwrap_or(1);
    let limit = args.limit.unwrap_or(500);
    if start == 0 || limit == 0 {
        return Err(String::from("start_page and limit must be positive"));
    }
    let mut matches = Vec::new();
    let mut warnings = Vec::new();
    let mut warning_count = 0;
    let mut bytes = 0;
    let mut next = None;
    let mut stopped = false;
    if !pattern.is_empty() {
        'pages: for (page, id) in pdf.get_pages().range(start..) {
            let mut seen = 0;
            let skipped = if *page == start { args.skip } else { 0 };
            let lines = match courier_lines(pdf, *id, false) {
                Ok(lines) => lines,
                Err(error) => {
                    warning_count += 1;
                    if warnings.len() < 100 {
                        warnings.push(json!({"page":page,"error":error,"error_truncated":false}));
                    }
                    continue;
                }
            };
            for line in lines {
                let (haystack, positions) = normalized(&line.text);
                for (offset, _) in haystack.match_indices(&pattern) {
                    if seen < skipped {
                        seen += 1;
                        continue;
                    }
                    if matches.len() == limit {
                        next = Some(json!({"start_page":page,"skip":seen}));
                        break 'pages;
                    }
                    let from = positions[offset];
                    let to = positions[offset + pattern.len() - 1] + 1;
                    let hit = json!({"page":page,"text":&line.text[from..to],"rects":[line.rect(from,to)]});
                    bytes += hit.to_string().len() + 1;
                    if bytes > RESPONSE_LIMIT {
                        next = Some(json!({"start_page":page,"skip":seen}));
                        break 'pages;
                    }
                    matches.push(hit);
                    seen += 1;
                    if args.stop_at_limit && matches.len() == limit {
                        next = Some(json!({"start_page":page,"skip":seen}));
                        stopped = true;
                        break 'pages;
                    }
                }
            }
        }
    }
    let complete = next.is_none() && warning_count == 0;
    let mut result = json!({"query":args.query,"count":matches.len(),"matches":matches,"complete":complete,
        "warnings":warnings,"warning_count":warning_count,"warnings_truncated":warning_count>warnings.len()});
    if let Some(next) = next {
        result["next"] = next;
    }
    if stopped {
        result["stopped_at_limit"] = json!(true);
    }
    Ok(result)
}

fn normalized(text: &str) -> (String, Vec<usize>) {
    let mut output = String::new();
    let mut positions = Vec::new();
    let mut whitespace = None;
    for (index, ch) in text.char_indices() {
        if ch.is_whitespace() {
            if !output.is_empty() {
                whitespace.get_or_insert(index);
            }
            continue;
        }
        if let Some(index) = whitespace.take() {
            output.push(' ');
            positions.push(index);
        }
        for lower in ch.to_lowercase() {
            output.push(lower);
            positions.extend(std::iter::repeat_n(index, lower.len_utf8()));
        }
    }
    (output, positions)
}
