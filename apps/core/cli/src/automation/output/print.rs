use std::collections::{BTreeMap, BTreeSet};

use lopdf::{Dictionary, Document, Object, ObjectId, Stream, dictionary};
use serde_json::{Value, json};

const SHEET_LIMIT: usize = 4096;

pub(crate) fn tool() -> Value {
    let text = json!({"type":"string"});
    let boolean = json!({"type":"boolean"});
    let number = json!({"type":"number"});
    let choose = |items: &[&str]| json!({"type":"string","enum":items});
    json!({"name":"doc_print","description":"Prepare print sheets for a PDF file or a selected local queue.","command":null,"read_only":false,
    "input_schema":{"type":"object","additionalProperties":false,"required":["doc"],"properties":{
        "doc":{"type":"integer","minimum":1},"path":text,"printer":text,
        "area":{"type":"array","items":number,"minItems":4,"maxItems":4},
        "as_image":boolean,"auto_rotate":boolean,"binding":choose(&["left","right"]),
        "black_only":boolean,"black_point_compensation":boolean,"booklet_subset":choose(&["both","front","back"]),
        "border":boolean,"collate":boolean,"color_management":choose(&["printer","app"]),"color_profile":text,
        "cols":{"type":"integer","minimum":1,"maximum":99},"rows":{"type":"integer","minimum":1,"maximum":99},
        "comments_forms":choose(&["document","document-and-markups","document-and-stamps","form-fields-only"]),
        "copies":{"type":"integer","minimum":1,"maximum":999},"creep":{"type":"number","minimum":0,"maximum":10},"cut_marks":boolean,
        "dpi":{"type":"number","minimum":72,"maximum":600},"duplex":choose(&["off","long-edge","short-edge","printer"]),
        "grayscale":boolean,"layout":choose(&["fit","actual","shrink","custom","multiple","booklet","poster"]),
        "marks":{"type":"array","items":choose(&["all","trim","bleed","registration","color_bars","page_info"])},
        "marks_weight":{"type":"number","minimum":0.1,"maximum":4},"options":{"type":"object","additionalProperties":text},
        "order":choose(&["horizontal","horizontal-reversed","vertical","vertical-reversed","cut-stack"]),
        "orientation":choose(&["auto","portrait","landscape"]),"overlap":{"type":"number","minimum":0},
        "pages":text,"paper":text,"per_sheet":{"type":"integer","minimum":1,"maximum":256},
        "rendering_intent":choose(&["perceptual","relative","saturation","absolute"]),"reverse":boolean,
        "scale":{"type":"number","exclusiveMinimum":0},"subset":choose(&["all","odd","even"])
    }}})
}

fn show(error: impl std::fmt::Display) -> String {
    error.to_string()
}

fn option<'a>(args: &'a Value, key: &str, default: &'a str) -> &'a str {
    args[key].as_str().unwrap_or(default)
}

pub(crate) fn print(
    mut source: Document,
    args: Value,
    name: &str,
    icc: Option<Vec<u8>>,
) -> Result<(Vec<u8>, Value), String> {
    let raster = args["as_image"] == true || args["black_only"] == true || icc.is_some();
    let layout = option(&args, "layout", "fit");
    prepare_source(
        &mut source,
        option(&args, "comments_forms", "document-and-markups"),
    )?;
    let selection = pages(&source, &args)?;
    if selection.is_empty() {
        return Err("no pages to print".into());
    }
    printing_marks(&mut source, &args, name, layout, raster)?;
    if args["grayscale"] == true && !raster {
        crate::automation::output::press::change(
            "doc_convert_colours",
            &mut source,
            name,
            json!({"doc":1,"to":"gray","images":true}),
        )?;
    }
    let base = paper(option(&args, "paper", "Letter"))?;
    let mut output = Document::with_version("1.7");
    let tree = output.new_object_id();
    let pool: BTreeSet<_> = selection.iter().copied().collect();
    let order: Vec<_> = pool.into_iter().collect();
    let printed = if raster {
        raster_forms(&mut output, &source, &order, &args, icc.as_deref())?
    } else {
        let ids = crate::pdf::assembly::transfer_pages(&mut output, &source, &order, tree)?;
        let mut printed = BTreeMap::new();
        let mut total_content = 0usize;
        for (number, id) in order.into_iter().zip(ids) {
            let dictionary = output.get_dictionary(id).map_err(show)?;
            let resources = dictionary
                .get(b"Resources")
                .cloned()
                .unwrap_or_else(|_| Object::Dictionary(Dictionary::new()));
            let bounds = dictionary
                .get_deref(b"CropBox", &output)
                .and_then(Object::as_array)
                .map_err(show)?;
            let [left, bottom, right, top] = numbers(bounds)?;
            let user_unit = dictionary
                .get(b"UserUnit")
                .and_then(Object::as_float)
                .unwrap_or(1.);
            let rotation = dictionary
                .get(b"Rotate")
                .and_then(Object::as_i64)
                .unwrap_or(0)
                .rem_euclid(360);
            let w = right - left;
            let h = top - bottom;
            if w <= 0.
                || h <= 0.
                || w > 14_400.
                || h > 14_400.
                || !(0.01..=100.).contains(&user_unit)
            {
                return Err("unsupported printed page dimensions".into());
            }
            let ([w, h], matrix) = match rotation {
                0 => ([w, h], [1., 0., 0., 1., -left, -bottom]),
                90 => ([h, w], [0., -1., 1., 0., -bottom, right]),
                180 => ([w, h], [-1., 0., 0., -1., right, top]),
                270 => ([h, w], [0., 1., -1., 0., top, -left]),
                _ => return Err("unsupported printed page rotation".into()),
            };
            let [a, b, c, d, e, f] = matrix.map(|value| value * user_unit);
            let [w, h] = [w * user_unit, h * user_unit];
            let contents = page_bytes(&output, id, 64 * 1024 * 1024 - total_content)?;
            total_content += contents.len();
            let mut body = format!("q {a} {b} {c} {d} {e} {f} cm\n").into_bytes();
            body.extend(contents);
            body.extend_from_slice(b"\nQ\n");
            let form = output.add_object(Stream::new(
                dictionary! {"Type"=>"XObject","Subtype"=>"Form","FormType"=>1,
                "BBox"=>vec![0.into(),0.into(),w.into(),h.into()],"Resources"=>resources},
                body,
            ));
            output.objects.remove(&id);
            printed.insert(
                number,
                Printed {
                    id: form,
                    width: w,
                    height: h,
                },
            );
        }
        printed
    };
    let args = PrintArgs {
        value: &args,
        paper: base,
    };
    let pages = match layout {
        "multiple" => multiple(&mut output, tree, &printed, &selection, &args)?,
        "booklet" => booklet(&mut output, tree, &printed, &selection, &args)?,
        "poster" => poster(&mut output, tree, &printed, &selection, &args)?,
        "fit" | "actual" | "shrink" | "custom" => {
            single(&mut output, tree, &printed, &selection, &args, layout)?
        }
        _ => return Err("unsupported print layout".into()),
    };
    let sheets = pages.len();
    output.set_object(tree,dictionary!{"Type"=>"Pages","Kids"=>pages.into_iter().map(Object::Reference).collect::<Vec<_>>(),"Count"=>sheets as i64});
    let catalog = output.add_object(dictionary! {"Type"=>"Catalog","Pages"=>tree});
    output.trailer.set("Root", catalog);
    output.prune_objects();
    output.compress();
    let mut bytes = Vec::new();
    output.save_to(&mut bytes).map_err(show)?;
    let report = json!({"pages":selection.len(),"sheets":sheets,"bytes":bytes.len()});
    Ok((bytes, report))
}

fn prepare_source(pdf: &mut Document, comments: &str) -> Result<(), String> {
    if pdf.catalog().map_err(show)?.has(b"OCProperties") {
        return Err("layered page printing is unsupported".into());
    }
    let want_fields = comments != "document";
    let want_markups = matches!(comments, "document-and-markups" | "document-and-stamps");
    if !matches!(
        comments,
        "document" | "document-and-markups" | "document-and-stamps" | "form-fields-only"
    ) {
        return Err("unsupported printing annotation filter".into());
    }
    for page in pdf.get_pages().into_values() {
        let dict = pdf.get_dictionary(page).map_err(show)?;
        let annotations = dict
            .get_deref(b"Annots", pdf)
            .ok()
            .and_then(|o| o.as_array().ok())
            .cloned()
            .unwrap_or_default();
        let mut retained = Vec::new();
        for object in annotations {
            let annotation = pdf
                .dereference(&object)
                .and_then(|(_, o)| o.as_dict())
                .map_err(show)?;
            let Ok(kind) = annotation.get(b"Subtype").and_then(Object::as_name) else {
                continue;
            };
            if (want_fields && kind == b"Widget")
                || (want_markups
                    && kind != b"Widget"
                    && (comments != "document-and-stamps" || kind == b"Stamp"))
            {
                retained.push(object);
            }
        }
        let dict = pdf.get_dictionary_mut(page).map_err(show)?;
        dict.remove(b"StructParents");
        if !retained.is_empty() {
            dict.set("Annots", retained);
        } else {
            dict.remove(b"Annots");
        }
        if comments == "form-fields-only" {
            dict.remove(b"Contents");
        }
    }
    let catalog = pdf.catalog_mut().map_err(show)?;
    for key in [
        b"StructTreeRoot".as_slice(),
        b"MarkInfo",
        b"Dests",
        b"Names",
    ] {
        catalog.remove(key);
    }
    if want_fields || want_markups {
        crate::automation::forms::flatten::change(
            "doc_flatten",
            pdf,
            json!({"doc":1,"fields":want_fields,"comments":want_markups}),
        )?;
    }
    for page in pdf.get_pages().into_values() {
        pdf.get_dictionary_mut(page)
            .map_err(show)?
            .remove(b"Annots");
    }
    pdf.catalog_mut().map_err(show)?.remove(b"AcroForm");
    Ok(())
}

fn page_bytes(pdf: &Document, page: ObjectId, limit: usize) -> Result<Vec<u8>, String> {
    let dictionary = pdf.get_dictionary(page).map_err(show)?;
    let references = match dictionary.get(b"Contents") {
        Ok(value) => match pdf.dereference(value).map_err(show)?.1 {
            Object::Stream(_) => vec![value],
            Object::Array(values) => values.iter().collect(),
            Object::Null => Vec::new(),
            _ => return Err("invalid printed page contents".into()),
        },
        Err(_) => Vec::new(),
    };
    let mut out = Vec::new();
    for reference in references {
        let stream = pdf
            .dereference(reference)
            .and_then(|(_, o)| o.as_stream())
            .map_err(show)?;
        let cap = limit
            .checked_sub(out.len() + 1)
            .ok_or("print content exceeds 64 MiB")?;
        out.extend(stream.get_plain_content_with_limit(cap).map_err(show)?);
        out.push(b'\n');
    }
    Ok(out)
}

fn numbers(values: &[Object]) -> Result<[f32; 4], String> {
    if values.len() != 4 {
        return Err("invalid print page box".into());
    }
    let mut output = [0.; 4];
    for (slot, value) in output.iter_mut().zip(values) {
        *slot = value.as_float().map_err(show)?;
    }
    if output.iter().any(|v| !v.is_finite()) {
        return Err("invalid print box coordinate".into());
    }
    Ok(output)
}

fn pages(pdf: &Document, args: &Value) -> Result<Vec<u32>, String> {
    let count = u32::try_from(pdf.get_pages().len()).map_err(show)?;
    let mut pages = Vec::new();
    if let Some(expression) = args["pages"].as_str() {
        let labels = crate::pdf::Summary::inspect(pdf, "print", 0)?["page_labels"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let resolve = |item: &str| -> Result<u32, String> {
            let item = item.trim();
            let found = labels
                .iter()
                .position(|label| label.as_str() == Some(item))
                .map(|index| index as u32 + 1);
            let number = found
                .or_else(|| {
                    item.strip_prefix('(')
                        .and_then(|v| v.strip_suffix(')'))
                        .unwrap_or(item)
                        .parse()
                        .ok()
                })
                .ok_or_else(|| format!("unknown page {item:?}"))?;
            if !(1..=count).contains(&number) {
                return Err(format!("page {number} is out of range (1–{count})"));
            }
            Ok(number)
        };
        for field in expression.split(',').map(str::trim) {
            if let Ok(only) = resolve(field) {
                pages.push(only);
                continue;
            }
            let (from, to) = field
                .split_once('-')
                .ok_or_else(|| format!("invalid print range {field:?}"))?;
            let a = resolve(from)?;
            let b = if to.trim().is_empty() {
                count
            } else {
                resolve(to)?
            };
            if a > b {
                return Err(format!("reversed print range {field:?}"));
            }
            pages.extend(a..=b);
            if pages.len() > SHEET_LIMIT {
                return Err("print page selection too large".into());
            }
        }
    } else {
        pages.extend(1..=count);
    }
    pages.retain(|page| match option(args, "subset", "all") {
        "odd" => page % 2 == 1,
        "even" => page % 2 == 0,
        _ => true,
    });
    if args["reverse"] == true {
        pages.reverse();
    }
    if pages.len() > SHEET_LIMIT {
        return Err("print page selection too large".into());
    }
    Ok(pages)
}

fn paper(name: &str) -> Result<[f32; 2], String> {
    let key = name.trim().to_ascii_lowercase();
    let known = match key.as_str() {
        "letter" | "us letter" => Some([612., 792.]),
        "legal" | "us legal" => Some([612., 1008.]),
        "tabloid" | "ledger" => Some([792., 1224.]),
        "arch a" => Some([648., 864.]),
        "arch b" => Some([864., 1296.]),
        "arch c" => Some([1296., 1728.]),
        "arch d" => Some([1728., 2592.]),
        "arch e1" => Some([2160., 3024.]),
        "arch e" => Some([2592., 3456.]),
        "ansi c" => Some([1224., 1584.]),
        "ansi d" => Some([1584., 2448.]),
        "ansi e" => Some([2448., 3168.]),
        "a0" => Some([2383.94, 3370.39]),
        "a1" => Some([1683.78, 2383.94]),
        "a2" => Some([1190.55, 1683.78]),
        "a3" => Some([841.89, 1190.55]),
        "a4" => Some([595.28, 841.89]),
        "a5" => Some([419.53, 595.28]),
        "a6" => Some([297.64, 419.53]),
        "us #10 envelope" | "#10 envelope" => Some([297., 684.]),
        _ => None,
    };
    if let Some(found) = known {
        return Ok(found);
    }
    let (name, factor) = ["in", "mm", "cm", "pt"]
        .iter()
        .zip([72., 72. / 25.4, 72. / 2.54, 1.])
        .find_map(|(unit, factor)| key.strip_suffix(unit).map(|value| (value, factor)))
        .ok_or_else(|| format!("unknown paper size {name:?}"))?;
    let (w, h) = name
        .split_once(['x', '×'])
        .ok_or("paper dimensions must be width x height")?;
    let w = w.trim().parse::<f32>().map_err(show)? * factor;
    let h = h.trim().parse::<f32>().map_err(show)? * factor;
    if !(72.0..=14_400.).contains(&w) || !(72.0..=14_400.).contains(&h) {
        return Err("paper sides must be between 1 and 200 inches".into());
    }
    Ok([w, h])
}

struct Printed {
    id: ObjectId,
    width: f32,
    height: f32,
}
struct PrintArgs<'a> {
    value: &'a Value,
    paper: [f32; 2],
}

impl PrintArgs<'_> {
    fn sheet(&self, auto_landscape: bool) -> [f32; 2] {
        let [a, b] = self.paper;
        let long = a.max(b);
        let short = a.min(b);
        match option(self.value, "orientation", "auto") {
            "landscape" => [long, short],
            "portrait" => [short, long],
            _ if auto_landscape => [long, short],
            _ => [short, long],
        }
    }
    fn scale(&self, default: f32) -> Result<f32, String> {
        let scale = self.value["scale"]
            .as_f64()
            .map_or(default, |n| n as f32 / 100.);
        if !(0.0001..=100.).contains(&scale) {
            return Err("print percentage is outside supported bounds".into());
        }
        Ok(scale)
    }
}

struct Sheet {
    area: [f32; 2],
    draws: String,
    forms: Dictionary,
}

impl Sheet {
    fn new(area: [f32; 2]) -> Self {
        Self {
            area,
            draws: String::new(),
            forms: Dictionary::new(),
        }
    }
    fn place(
        &mut self,
        page: &Printed,
        cell: [f32; 4],
        region: [f32; 4],
        (mode, scale): (&str, f32),
        rotate: bool,
        border: bool,
    ) {
        use std::fmt::Write as _;
        let [x, y, w, h] = cell;
        let [sx, sy, sw, sh] = region;
        let rotation = rotate && (w / sh).min(h / sw) > (w / sw).min(h / sh);
        let (width, height) = if rotation { (sh, sw) } else { (sw, sh) };
        let fit = (w / width).min(h / height);
        let factor = match mode {
            "actual" => 1.,
            "shrink" => fit.min(1.),
            "custom" => scale,
            _ => fit,
        };
        let x0 = x + (w - width * factor) * 0.5;
        let y0 = y + (h - height * factor) * 0.5;
        let name = format!("PrintPage{}", page.id.0);
        self.forms.set(name.as_bytes(), page.id);
        let _ = writeln!(self.draws, "q {x:.6} {y:.6} {w:.6} {h:.6} re W n");
        if rotation {
            let e = x0 - sy * factor;
            let f = y0 + (sx + sw) * factor;
            let _ = writeln!(
                self.draws,
                "0 {negative:.7} {factor:.7} 0 {e:.6} {f:.6} cm",
                negative = -factor
            );
        } else {
            let e = x0 - sx * factor;
            let f = y0 - sy * factor;
            let _ = writeln!(self.draws, "{factor:.7} 0 0 {factor:.7} {e:.6} {f:.6} cm");
        }
        let _ = writeln!(
            self.draws,
            "{sx:.6} {sy:.6} {sw:.6} {sh:.6} re W n /{name} Do Q"
        );
        if border {
            let _ = writeln!(
                self.draws,
                "q 0 G 0.25 w {x0:.6} {y0:.6} {:.6} {:.6} re S Q",
                width * factor,
                height * factor
            );
        }
    }
    fn finish(self, pdf: &mut Document, tree: ObjectId) -> ObjectId {
        let stream = pdf.add_object(Stream::new(Dictionary::new(), self.draws.into_bytes()));
        pdf.add_object(dictionary!{"Type"=>"Page","Parent"=>tree,"MediaBox"=>vec![0.into(),0.into(),self.area[0].into(),self.area[1].into()],
            "Resources"=>dictionary!{"XObject"=>self.forms},"Contents"=>stream})
    }
}

fn single(
    pdf: &mut Document,
    tree: ObjectId,
    printed: &BTreeMap<u32, Printed>,
    selection: &[u32],
    args: &PrintArgs<'_>,
    layout: &str,
) -> Result<Vec<ObjectId>, String> {
    let area: Option<[f32; 4]> = args
        .value
        .get("area")
        .cloned()
        .map(serde_json::from_value)
        .transpose()
        .map_err(show)?;
    if area.is_some() && selection.len() != 1 {
        return Err("print area requires exactly one selected page".into());
    }
    let scale = args.scale(1.)?;
    let mut pages = Vec::new();
    for number in selection {
        let page = &printed[number];
        let region = if let Some([left, top, right, bottom]) = area {
            if left < 0.
                || top < 0.
                || right > page.width
                || bottom > page.height
                || left >= right
                || top >= bottom
                || [left, top, right, bottom]
                    .iter()
                    .any(|value| !value.is_finite())
            {
                return Err("print area is outside the selected page".into());
            }
            [left, page.height - bottom, right - left, bottom - top]
        } else {
            [0., 0., page.width, page.height]
        };
        let [w, h] = args.sheet(region[2] > region[3]);
        let margin = if matches!(layout, "fit" | "shrink") {
            18.
        } else {
            0.
        };
        let mut sheet = Sheet::new([w, h]);
        sheet.place(
            page,
            [margin, margin, w - 2. * margin, h - 2. * margin],
            region,
            (layout, scale),
            args.value["auto_rotate"] == true,
            false,
        );
        pages.push(sheet.finish(pdf, tree));
    }
    Ok(pages)
}

fn multiple(
    pdf: &mut Document,
    tree: ObjectId,
    printed: &BTreeMap<u32, Printed>,
    selection: &[u32],
    args: &PrintArgs<'_>,
) -> Result<Vec<ObjectId>, String> {
    if args.value.get("area").is_some() {
        return Err("print area is unavailable for multiple pages per sheet".into());
    }
    let pair = match (
        args.value["cols"].as_u64(),
        args.value["rows"].as_u64(),
        args.value["per_sheet"].as_u64(),
    ) {
        (Some(cols), Some(rows), None) if (1..=99).contains(&cols) && (1..=99).contains(&rows) => {
            (cols as usize, rows as usize, false)
        }
        (None, None, count) => match count.unwrap_or(2) {
            2 => (2, 1, true),
            4 => (2, 2, false),
            6 => (3, 2, true),
            9 => (3, 3, false),
            16 => (4, 4, false),
            _ => {
                return Err(
                    "per_sheet must be 2, 4, 6, 9 or 16; use cols and rows for a custom grid"
                        .into(),
                );
            }
        },
        _ => return Err("use per_sheet or both cols and rows".into()),
    };
    let (columns, rows, landscape) = pair;
    let [w, h] = args.sheet(landscape);
    let gap = 6.0;
    let outer = 18.0;
    let cw = (w - 2. * outer - gap * (columns - 1) as f32) / columns as f32;
    let ch = (h - 2. * outer - gap * (rows - 1) as f32) / rows as f32;
    if cw <= 0. || ch <= 0. {
        return Err("the print grid cannot fit on the selected paper".into());
    }
    let order = option(args.value, "order", "horizontal");
    if order == "cut-stack" && !matches!(option(args.value, "duplex", "off"), "off") {
        return Err("cut-stack printing requires duplex off".into());
    }
    let capacity = columns * rows;
    let sheets = selection.len().div_ceil(capacity);
    let mut result = Vec::new();
    for index in 0..sheets {
        let mut sheet = Sheet::new([w, h]);
        for slot in 0..capacity {
            let selected = if order == "cut-stack" {
                slot * sheets + index
            } else {
                index * capacity + slot
            };
            let Some(number) = selection.get(selected) else {
                continue;
            };
            let (column, row) = match order {
                "vertical" => (slot / rows, slot % rows),
                "vertical-reversed" => (columns - 1 - slot / rows, slot % rows),
                "horizontal-reversed" => (columns - 1 - slot % columns, slot / columns),
                _ => (slot % columns, slot / columns),
            };
            let x = outer + column as f32 * (cw + gap);
            let y = h - outer - ch - row as f32 * (ch + gap);
            let page = &printed[number];
            sheet.place(
                page,
                [x, y, cw, ch],
                [0., 0., page.width, page.height],
                ("fit", 1.),
                args.value["auto_rotate"] == true,
                args.value["border"] == true,
            );
        }
        result.push(sheet.finish(pdf, tree));
    }
    Ok(result)
}

fn booklet(
    pdf: &mut Document,
    tree: ObjectId,
    printed: &BTreeMap<u32, Printed>,
    selection: &[u32],
    args: &PrintArgs<'_>,
) -> Result<Vec<ObjectId>, String> {
    if args.value.get("area").is_some() {
        return Err("print area is unavailable for booklets".into());
    }
    let count = selection.len().next_multiple_of(4);
    let [w, h] = args.sheet(true);
    let right = option(args.value, "binding", "left") == "right";
    let subset = option(args.value, "booklet_subset", "both");
    let creep = args.value["creep"].as_f64().unwrap_or(0.) as f32;
    if !(0.0..=10.).contains(&creep) {
        return Err("booklet creep must be between 0 and 10 points".into());
    }
    let mut result = Vec::new();
    for sheet_num in 0..count / 4 {
        let (front, back) = (
            [count - 1 - sheet_num * 2, sheet_num * 2],
            [sheet_num * 2 + 1, count - 2 - sheet_num * 2],
        );
        for (face, mut pair) in [("front", front), ("back", back)] {
            if subset != "both" && subset != face {
                continue;
            }
            if right {
                pair.reverse();
            }
            let mut sheet = Sheet::new([w, h]);
            for (slot, index) in pair.into_iter().enumerate() {
                let Some(page) = selection.get(index).map(|n| &printed[n]) else {
                    continue;
                };
                let shift = creep * sheet_num as f32;
                let x = if slot == 0 {
                    18. + shift
                } else {
                    w * 0.5 - shift
                };
                sheet.place(
                    page,
                    [x, 18., w * 0.5 - 18., h - 36.],
                    [0., 0., page.width, page.height],
                    ("fit", 1.),
                    false,
                    false,
                );
            }
            result.push(sheet.finish(pdf, tree));
        }
    }
    Ok(result)
}

fn poster(
    pdf: &mut Document,
    tree: ObjectId,
    printed: &BTreeMap<u32, Printed>,
    selection: &[u32],
    args: &PrintArgs<'_>,
) -> Result<Vec<ObjectId>, String> {
    use std::fmt::Write as _;
    if args.value.get("area").is_some() {
        return Err("print area is unavailable for poster tiling".into());
    }
    let scale = args.scale(1.)?;
    let overlap = args.value["overlap"].as_f64().unwrap_or(0.) as f32;
    let mut result = Vec::new();
    for number in selection {
        let page = &printed[number];
        let [w, h] = args.sheet(page.width > page.height);
        let (cw, ch) = (w - 36., h - 36.);
        if overlap < 0. || overlap >= cw.min(ch) {
            return Err("poster overlap exceeds an available tile side".into());
        }
        let (dx, dy) = (cw - overlap, ch - overlap);
        let columns = ((page.width * scale - overlap) / dx).ceil().max(1.) as usize;
        let rows = ((page.height * scale - overlap) / dy).ceil().max(1.) as usize;
        if columns
            .checked_mul(rows)
            .and_then(|n| n.checked_add(result.len()))
            .is_none_or(|n| n > SHEET_LIMIT)
        {
            return Err("poster layout exceeds 4096 sheets".into());
        }
        for row in 0..rows {
            for column in 0..columns {
                let sx = column as f32 * dx / scale;
                let sy = page.height - (row as f32 * dy + ch) / scale;
                let mut sheet = Sheet::new([w, h]);
                sheet.place(
                    page,
                    [18., 18., cw, ch],
                    [sx, sy, cw / scale, ch / scale],
                    ("custom", scale),
                    false,
                    false,
                );
                if args.value["cut_marks"] != false {
                    let x = w - 18.;
                    let y = h - 18.;
                    let _ = writeln!(
                        sheet.draws,
                        "q 0 G 0.5 w 2 18 m 16 18 l S 18 2 m 18 16 l S                         2 {y} m 16 {y} l S 18 {} m 18 {} l S                         {} 18 m {} 18 l S {x} 2 m {x} 16 l S                         {} {y} m {} {y} l S {x} {} m {x} {} l S Q",
                        y + 2.,
                        h - 2.,
                        x + 2.,
                        w - 2.,
                        x + 2.,
                        w - 2.,
                        y + 2.,
                        h - 2.
                    );
                }
                result.push(sheet.finish(pdf, tree));
            }
        }
    }
    Ok(result)
}

fn printing_marks(
    pdf: &mut Document,
    args: &Value,
    name: &str,
    layout: &str,
    raster: bool,
) -> Result<(), String> {
    let Some(value) = args.get("marks") else {
        return Ok(());
    };
    let marks: Vec<String> = serde_json::from_value(value.clone()).map_err(show)?;
    if marks.is_empty() {
        return Ok(());
    }
    if raster
        || args.get("area").is_some()
        || !matches!(layout, "fit" | "actual" | "shrink" | "custom")
    {
        return Err("marks require vector output with one whole page per sheet".into());
    }
    let choices = ["trim", "bleed", "registration", "color_bars", "page_info"];
    if marks
        .iter()
        .any(|m| m != "all" && !choices.contains(&m.as_str()))
    {
        return Err("invalid printer mark".into());
    }
    let mut options = json!({"doc":1, "replace":true, "line_weight":args["marks_weight"]});
    for key in choices {
        options[key] = json!(marks.iter().any(|m| m == "all" || m == key));
    }
    crate::automation::output::press::change("doc_printer_marks", pdf, name, options)?;
    Ok(())
}

fn raster_forms(
    output: &mut Document,
    source: &Document,
    order: &[u32],
    args: &Value,
    icc: Option<&[u8]>,
) -> Result<BTreeMap<u32, Printed>, String> {
    use moxcms::{ColorProfile, Layout, RenderingIntent, TransformOptions};
    let dpi = args["dpi"].as_f64().unwrap_or(300.) as f32;
    if !(72.0..=600.).contains(&dpi) {
        return Err("print dpi must be between 72 and 600".into());
    }
    let mut space = Object::Name(b"DeviceRGB".to_vec());
    let mut channels = 3;
    let conversion = if let Some(bytes) = icc {
        let dest = ColorProfile::new_from_slice(bytes).map_err(show)?;
        let layout = match bytes.get(16..20) {
            Some(b"RGB ") => Layout::Rgb,
            Some(b"GRAY") => {
                channels = 1;
                Layout::Gray
            }
            _ => return Err("expected a gray or RGB output profile".into()),
        };
        let intent = match option(args, "rendering_intent", "relative") {
            "relative" => RenderingIntent::RelativeColorimetric,
            "absolute" => RenderingIntent::AbsoluteColorimetric,
            "saturation" => RenderingIntent::Saturation,
            "perceptual" => RenderingIntent::Perceptual,
            _ => return Err("invalid rendering intent".into()),
        };
        let profile = output.add_object(Stream::new(
            dictionary! {"N"=>channels as i64},
            bytes.to_vec(),
        ));
        space = Object::Array(vec!["ICCBased".into(), profile.into()]);
        let mut source = ColorProfile::new_srgb();
        if args["black_point_compensation"] == true
            && intent != RenderingIntent::AbsoluteColorimetric
        {
            compensate_black_point(&mut source, &dest, layout)?;
        }
        Some(
            source
                .create_transform_8bit(
                    Layout::Rgb,
                    &dest,
                    layout,
                    TransformOptions {
                        rendering_intent: intent,
                        ..Default::default()
                    },
                )
                .map_err(show)?,
        )
    } else {
        None
    };
    // Never import page resources or the original content into a raster print.
    let mut material = source.clone();
    let data = crate::automation::document::assembly::encode(&mut material)?;
    let pdf = hayro::hayro_syntax::Pdf::new(std::sync::Arc::new(data))
        .map_err(|e| format!("print source: {e:?}"))?;
    let cache = hayro::RenderCache::new();
    let mut forms = BTreeMap::new();
    let mut remaining = 64_000_000u64;
    for &number in order {
        let page = pdf
            .pages()
            .get(number as usize - 1)
            .ok_or("unknown print page")?;
        let (width, height) = page.render_dimensions();
        let image = crate::pdf::rasterize(page, dpi, &cache)?;
        let (w, h) = (i64::from(image.width()), i64::from(image.height()));
        remaining = remaining
            .checked_sub((w * h) as u64)
            .ok_or("raster print exceeds the combined pixel limit")?;
        let mut rgb = Vec::with_capacity((w * h * 3) as usize);
        for rgba in image.data_as_u8_slice().as_chunks::<4>().0 {
            if args["black_only"] == true || args["grayscale"] == true {
                let y = (u32::from(rgba[0]) * 299
                    + u32::from(rgba[1]) * 587
                    + u32::from(rgba[2]) * 114
                    + 500)
                    / 1000;
                let v = if args["black_only"] == true {
                    if y >= 128 { 255 } else { 0 }
                } else {
                    y as u8
                };
                rgb.extend_from_slice(&[v; 3]);
            } else {
                rgb.extend_from_slice(&rgba[..3]);
            }
        }
        if let Some(transform) = &conversion {
            let mut dst = vec![0u8; (w * h) as usize * channels];
            transform.transform(&rgb, &mut dst).map_err(show)?;
            rgb = dst;
        }
        let mut bitmap = Stream::new(
            dictionary! {"Type"=>"XObject","Subtype"=>"Image","Width"=>w,"Height"=>h,
            "BitsPerComponent"=>8,"ColorSpace"=>space.clone()},
            rgb,
        );
        bitmap.compress().map_err(show)?;
        let id = output.add_object(bitmap);
        let form=output.add_object(Stream::new(dictionary!{"Type"=>"XObject","Subtype"=>"Form","FormType"=>1,
             "BBox"=>vec![0.into(),0.into(),width.into(),height.into()],"Resources"=>dictionary!{"XObject"=>dictionary!{"SheetImage"=>id}}},
             format!("q {width} 0 0 {height} 0 0 cm /SheetImage Do Q\n").into_bytes()));
        forms.insert(
            number,
            Printed {
                id: form,
                width,
                height,
            },
        );
    }
    Ok(forms)
}

fn compensate_black_point(
    source: &mut moxcms::ColorProfile,
    destination: &moxcms::ColorProfile,
    layout: moxcms::Layout,
) -> Result<(), String> {
    use moxcms::{Layout, RenderingIntent, ToneReprCurve, TransformOptions};

    // Measure the destination's black and white in linear RGB. Its perceptual
    // tables may already map shadows, so take the relative colorimetric path.
    let mut linear = source.clone();
    let identity = ToneReprCurve::Parametric(vec![1.]);
    linear.red_trc = Some(identity.clone());
    linear.green_trc = Some(identity.clone());
    linear.blue_trc = Some(identity);
    linear.cicp = None;
    let measure = destination
        .create_transform_f32(
            layout,
            &linear,
            Layout::Rgb,
            TransformOptions {
                rendering_intent: RenderingIntent::RelativeColorimetric,
                ..Default::default()
            },
        )
        .map_err(show)?;
    let device_levels = [0., 0., 0., 1., 1., 1.];
    let levels = if layout == Layout::Gray {
        &[0., 1.][..]
    } else {
        &device_levels[..]
    };
    let mut measured = [0.; 6];
    measure.transform(levels, &mut measured).map_err(show)?;
    let luminance = |r: f32, g: f32, b: f32| {
        r * source.red_colorant.y as f32
            + g * source.green_colorant.y as f32
            + b * source.blue_colorant.y as f32
    };
    let [r, g, b, white_r, white_g, white_b] = measured;
    let black = luminance(r, g, b);
    let white = luminance(white_r, white_g, white_b);
    if !black.is_finite() || !white.is_finite() || black < 0. || white <= black {
        return Err("invalid black or white point in output profile".into());
    }
    let lift = black / white;
    if lift < 1. / f32::from(u16::MAX) {
        return Ok(());
    }

    // The input raster is 8-bit sRGB. Fold the linear-light adjustment into
    // its tone curves so mapping the shadows adds no intermediate quantization.
    const STEPS: u16 = 4096;
    source.cicp = None;
    for curve in [
        &mut source.red_trc,
        &mut source.green_trc,
        &mut source.blue_trc,
    ]
    .into_iter()
    .flatten()
    {
        let evaluator = curve.make_linear_evaluator().map_err(show)?;
        let samples = (0..=STEPS)
            .map(|step| {
                let light = evaluator.evaluate_value(f32::from(step) / f32::from(STEPS));
                ((lift + (1. - lift) * light) * f32::from(u16::MAX)).round() as u16
            })
            .collect();
        *curve = ToneReprCurve::Lut(samples);
    }
    Ok(())
}
