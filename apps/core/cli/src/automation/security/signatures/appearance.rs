//! PDF widget appearances are included before the signing byte ranges are fixed.
use super::*;
use lopdf::Stream;
use std::fmt::Write as _;

fn display(value: &str) -> Result<String, String> {
    let encoding = lopdf::Encoding::SimpleEncoding(b"WinAnsiEncoding");
    if value.len() > 8192 || value.chars().any(char::is_control) {
        return Err("invalid signature appearance text".into());
    }
    let bytes = Document::encode_text(&encoding, value);
    if Document::decode_text(&encoding, &bytes).ok().as_deref() != Some(value) {
        return Err("signature appearance text needs Windows-1252 characters".into());
    }
    Ok(hex(&bytes))
}

pub(super) fn attach(
    pdf: &mut Document,
    widget: ObjectId,
    page: u32,
    rect: [f32; 4],
    args: &Sign,
    cert: &Value,
    read: impl Fn(&Path) -> Result<Vec<u8>, String>,
) -> Result<(), String> {
    let page_id = *pdf.get_pages().get(&page).ok_or("invalid signature page")?;
    let summary = crate::pdf::Summary { document: pdf };
    let [pw, ph] = summary
        .dimensions(page_id)
        .ok_or("invalid signature page geometry")?;
    if summary
        .inherited(page_id, b"Rotate")
        .and_then(|r| r.as_i64().ok())
        .unwrap_or(0)
        .rem_euclid(360)
        != 0
    {
        return Err("visible signatures require an unrotated page".into());
    }
    let [l, t, r, b] = rect;
    let (w, h) = (r - l, b - t);
    if !rect.iter().all(|v| v.is_finite())
        || w < 4.
        || h < 4.
        || l < 0.
        || t < 0.
        || r > pw
        || b > ph
    {
        return Err("signature rectangle must fit inside the page".into());
    }
    let mut appearance = std::collections::BTreeMap::<String, bool>::new();
    if let Some(v) = args.appearance.clone() {
        appearance = decode(v)?;
    }
    let mut labels = std::collections::BTreeMap::<String, String>::new();
    if let Some(v) = args.labels.clone() {
        labels = decode(v)?;
    }
    for (k, v) in &labels {
        if !matches!(
            k.as_str(),
            "signed_by" | "distinguished_name" | "reason" | "location" | "date"
        ) {
            return Err("invalid signature label".into());
        }
        display(v)?;
    }
    if appearance.keys().any(|k| {
        !matches!(
            k.as_str(),
            "name" | "labels" | "distinguished_name" | "reason" | "location" | "date"
        )
    }) {
        return Err("unknown appearance option".into());
    }
    let on = |key: &str, default| appearance.get(key).copied().unwrap_or(default);
    let name = cert["name"].as_str().unwrap_or_default();
    let date = chrono::Utc::now()
        .format("%Y-%m-%d %H:%M:%S UTC")
        .to_string();
    let mut lines = Vec::new();
    for (key, label, default, word, value) in [
        ("name", "signed_by", true, "Digitally signed by ", name),
        ("date", "date", true, "Date: ", date.as_str()),
        (
            "distinguished_name",
            "distinguished_name",
            false,
            "DN: ",
            cert["subject"].as_str().unwrap_or_default(),
        ),
        (
            "location",
            "location",
            false,
            "Location: ",
            args.location.as_deref().unwrap_or_default(),
        ),
        (
            "reason",
            "reason",
            false,
            "Reason: ",
            args.reason.as_deref().unwrap_or_default(),
        ),
    ] {
        if on(key, default) && !value.is_empty() {
            let prefix = if on("labels", true) {
                labels.get(label).map_or(word, String::as_str)
            } else {
                ""
            };
            lines.push(format!("{prefix}{value}"));
        }
    }
    let regular=pdf.add_object(dictionary!{"Type"=>"Font","Subtype"=>"Type1","BaseFont"=>"Helvetica","Encoding"=>"WinAnsiEncoding"});
    let italic=pdf.add_object(dictionary!{"Type"=>"Font","Subtype"=>"Type1","BaseFont"=>"Times-Italic","Encoding"=>"WinAnsiEncoding"});
    let mut resources = dictionary! {"Font"=>dictionary!{"Info"=>regular,"Mark"=>italic}};
    let mut drawing = String::from("q 0 g 0 G\n");
    let mut x = 2.;
    if let Some(graphic) = args.graphic.as_ref() {
        if !graphic.as_object().is_some_and(|o| o.len() == 1) {
            return Err("choose a single signature graphic".into());
        }
        let width = if lines.is_empty() { w - 4. } else { w * 0.42 };
        x = width + 3.;
        if let Some(text) = graphic["text"].as_str() {
            let size = (width / (text.chars().count().max(1) as f32 * 0.8)).min(h * 0.65);
            let _ = writeln!(
                drawing,
                "BT /Mark {size} Tf 2 {} Td <{}> Tj ET",
                (h - size) * 0.5,
                display(text)?
            );
        } else if let Some(path) = graphic["image"].as_str() {
            let bytes = read(Path::new(path))?;
            let mut decoder = image::ImageReader::new(std::io::Cursor::new(bytes))
                .with_guessed_format()
                .map_err(explain)?;
            if !matches!(
                decoder.format(),
                Some(image::ImageFormat::Jpeg | image::ImageFormat::Png)
            ) {
                return Err("expected a PNG or JPEG signature".into());
            }
            let mut limits = image::Limits::default();
            limits.max_image_width = Some(4096);
            limits.max_image_height = Some(4096);
            limits.max_alloc = Some(64 * 1024 * 1024);
            decoder.limits(limits);
            let pixels = decoder.decode().map_err(explain)?.into_rgba8();
            let (iw, ih) = pixels.dimensions();
            let scale = (width / iw as f32).min((h - 4.) / ih as f32);
            let rgb = pixels
                .pixels()
                .flat_map(|p| {
                    let alpha = u32::from(p[3]);
                    [p[0], p[1], p[2]]
                        .map(|v| ((u32::from(v) * alpha + 255 * (255 - alpha)) / 255) as u8)
                })
                .collect();
            let img=pdf.add_object(Stream::new(dictionary!{"Type"=>"XObject","Subtype"=>"Image","ColorSpace"=>"DeviceRGB","BitsPerComponent"=>8,"Width"=>iw as i64,"Height"=>ih as i64},rgb));
            resources.set("XObject", dictionary! {"Artwork"=>img});
            let _ = writeln!(
                drawing,
                "q {} 0 0 {} 2 {} cm /Artwork Do Q",
                iw as f32 * scale,
                ih as f32 * scale,
                (h - ih as f32 * scale) * 0.5
            );
        } else if let Some(strokes) = graphic.get("strokes") {
            let strokes: Vec<Vec<[f32; 2]>> = decode(strokes.clone())?;
            if strokes.is_empty() || strokes.iter().any(|s| s.len() < 2) {
                return Err("signature strokes require segments".into());
            }
            drawing.push_str("1 J 1 j 0.8 w\n");
            for segment in strokes {
                for (i, [sx, sy]) in segment.into_iter().enumerate() {
                    if !(0.0..=1.).contains(&sx) || !(0.0..=1.).contains(&sy) {
                        return Err("invalid signature point".into());
                    }
                    let _ = writeln!(
                        drawing,
                        "{} {} {}",
                        2. + sx * width,
                        2. + sy * (h - 4.),
                        if i == 0 { "m" } else { "l" }
                    );
                }
                drawing.push_str("S\n");
            }
        } else {
            return Err("unknown signature graphic".into());
        }
    }
    if !lines.is_empty() {
        let longest = lines.iter().map(|l| l.chars().count()).max().unwrap_or(1) as f32;
        let size = ((w - x - 2.) / (longest * 0.85))
            .min((h - 4.) / (lines.len() as f32 * 1.2))
            .min(14.);
        if size < 1. {
            return Err("signature rectangle too small for selected text".into());
        }
        let mut y = (h + size * 1.2 * lines.len() as f32) * 0.5 - size;
        for line in &lines {
            let _ = writeln!(
                drawing,
                "BT /Info {size} Tf {x} {y} Td <{}> Tj ET",
                display(line)?
            );
            y -= size * 1.2;
        }
    }
    drawing.push_str("Q\n");
    let image=pdf.add_object(Stream::new(dictionary!{"Type"=>"XObject","Subtype"=>"Form","BBox"=>vec![0.into(),0.into(),w.into(),h.into()],"Resources"=>resources},drawing.into_bytes()));
    let annotation = pdf.get_dictionary_mut(widget).map_err(explain)?;
    annotation.set("AP", dictionary! {"N"=>image});
    annotation.set(
        "Rect",
        vec![l.into(), (ph - b).into(), r.into(), (ph - t).into()],
    );
    Ok(())
}
