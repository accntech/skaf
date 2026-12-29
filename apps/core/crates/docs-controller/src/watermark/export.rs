//! Word's Watermark dialog looks for named VML pictures. Convert only the marked
//! header drawings after Skaf Docs has assigned drawing IDs and image relationships.
use super::{Document, PicFx, SYNTHETIC_TITLE, TITLE, existing_picture};
use anyhow::{Context, Result, ensure};
use roxmltree::{Document as Xml, Node, ParsingOptions};
use std::{
    fmt::Write as _,
    io::{Cursor, Read, Write},
};
use zip::{ZipWriter, write::SimpleFileOptions};

const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const WP: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const DECORATIVE: &str = "http://schemas.microsoft.com/office/drawing/2017/decorative";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

pub(crate) fn for_word(doc: &Document, bytes: Vec<u8>) -> Result<Vec<u8>> {
    if existing_picture(doc).is_none() {
        return Ok(bytes);
    }
    let mut package = archive::open_zip(bytes, archive::OFFICE_MAX_ZIP_ENTRIES)?;
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    for i in 0..package.len() {
        let mut part = package.by_index(i)?;
        let name = part.name()?.into_owned();
        if name.starts_with("word/header") && name.ends_with(".xml") {
            let mut xml = String::new();
            part.read_to_string(&mut xml)?;
            if let Some(rewritten) = header(&xml)? {
                out.start_file(name, SimpleFileOptions::default())?;
                out.write_all(rewritten.as_bytes())?;
                continue;
            }
            drop(part);
            part = package.by_index(i)?;
        }
        out.raw_copy_file(part)?;
    }
    Ok(out.finish()?.into_inner())
}

fn header(xml: &str) -> Result<Option<String>> {
    if !xml.contains(TITLE) {
        return Ok(None);
    }
    let tree = Xml::parse_with_options(
        xml,
        ParsingOptions {
            nodes_limit: 600_000,
            ..Default::default()
        },
    )?;
    let mut output = String::new();
    let mut start = 0;
    for drawing in tree
        .descendants()
        .filter(|n| n.has_tag_name((W, "drawing")))
    {
        let Some(anchor) = drawing.children().find(|n| n.has_tag_name((WP, "anchor"))) else {
            continue;
        };
        let Some(props) = anchor.children().find(|n| n.has_tag_name((WP, "docPr"))) else {
            continue;
        };
        let Some(title @ (TITLE | SYNTHETIC_TITLE)) = props.attribute("title") else {
            continue;
        };
        if !supported(anchor, props)
            || !props.descendants().any(|n| {
                n.has_tag_name((DECORATIVE, "decorative")) && n.attribute("val") == Some("1")
            })
        {
            continue;
        }
        let range = drawing.range();
        ensure!(range.start >= start, "Nested watermark drawings");
        output.push_str(&xml[start..range.start]);
        output.push_str(&picture(anchor, props, title)?);
        start = range.end;
    }
    if start == 0 {
        return Ok(None);
    }
    output.push_str(&xml[start..]);
    Ok(Some(output))
}

// Preserve the original drawing when a custom Picture Format edit cannot
// be expressed in the watermark representation understood by both editors.
fn supported(anchor: Node<'_, '_>, props: Node<'_, '_>) -> bool {
    let centered = |tag| {
        anchor.children().any(|p| {
            p.has_tag_name((WP, tag))
                && matches!(p.attribute("relativeFrom"), Some("page" | "margin"))
                && p.children()
                    .any(|n| n.has_tag_name((WP, "align")) && n.text() == Some("center"))
        })
    };
    anchor.attribute("behindDoc") == Some("1")
        && !matches!(props.attribute("hidden"), Some("1" | "true"))
        && centered("positionH")
        && centered("positionV")
        && !anchor.descendants().any(|n| {
            n.tag_name().namespace() == Some(A)
                && matches!(
                    n.tag_name().name(),
                    "hlinkClick" | "alphaModFix" | "effectLst"
                )
        })
}

// Word's built-in picture shape, including the coordinates used for the outline.
const PICTURE_TYPE: &str = concat!(
    r#"<v:shapetype id="_x0000_t75" coordsize="21600,21600" o:spt="75" o:preferrelative="t" path="m@4@5l@4@11@9@11@9@5xe" filled="f" stroked="f"><v:stroke joinstyle="miter"/><v:formulas>"#,
    r#"<v:f eqn="if lineDrawn pixelLineWidth 0"/><v:f eqn="sum @0 1 0"/><v:f eqn="sum 0 0 @1"/><v:f eqn="prod @2 1 2"/>"#,
    r#"<v:f eqn="prod @3 21600 pixelWidth"/><v:f eqn="prod @3 21600 pixelHeight"/><v:f eqn="sum @0 0 1"/><v:f eqn="prod @6 1 2"/>"#,
    r#"<v:f eqn="prod @7 21600 pixelWidth"/><v:f eqn="sum @8 21600 0"/><v:f eqn="prod @7 21600 pixelHeight"/><v:f eqn="sum @10 21600 0"/>"#,
    r#"</v:formulas><v:path o:extrusionok="f" gradientshapeok="t" o:connecttype="rect"/><o:lock v:ext="edit" aspectratio="t"/></v:shapetype>"#
);

fn picture(anchor: Node<'_, '_>, props: Node<'_, '_>, title: &str) -> Result<String> {
    let id = props
        .attribute("id")
        .context("Missing watermark ID")?
        .parse::<u32>()?;
    let spid = 1024 + u64::from(id);
    let extent = anchor
        .children()
        .find(|n| n.has_tag_name((WP, "extent")))
        .context("Missing watermark size")?;
    let points = |key| -> Result<f64> {
        Ok(extent
            .attribute(key)
            .context("Missing watermark dimension")?
            .parse::<u32>()? as f64
            / 12700.0)
    };
    let (width, height) = (points("cx")?, points("cy")?);
    let relative = |tag| match anchor
        .children()
        .find(|n| n.has_tag_name((WP, tag)))
        .and_then(|n| n.attribute("relativeFrom"))
    {
        Some("margin") => "margin",
        _ => "page",
    };
    let (horizontal, vertical) = (relative("positionH"), relative("positionV"));
    let blip = anchor
        .descendants()
        .find(|n| n.has_tag_name((A, "blip")))
        .context("Missing watermark image")?;
    let rid = blip
        .attribute((REL, "embed"))
        .context("Missing watermark relationship")?;
    ensure!(
        rid.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c)),
        "Invalid watermark relationship"
    );
    let mut effects = String::new();
    if let Some(lum) = blip.children().find(|n| n.has_tag_name((A, "lum"))) {
        let fx = PicFx::new(
            lum.attribute("bright").unwrap_or("0").parse()?,
            lum.attribute("contrast").unwrap_or("0").parse()?,
            0,
        );
        let (gain, black) = fx.to_vml();
        effects = format!(
            r#" gain="{}f" blacklevel="{}f""#,
            (gain * 65536.).round() as i32,
            (black * 65536.).round() as i32
        );
    }
    // The label distinguishes a page-only anchor from an existing header, even
    // when another image in that header shares the same media relationship.
    let alt = props
        .attribute("descr")
        .filter(|s| !s.is_empty())
        .unwrap_or(title)
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('"', "&quot;");
    let mut style = format!(
        "position:absolute;margin-left:0;margin-top:0;width:{width:.5}pt;height:{height:.5}pt;z-index:-251654144;mso-position-horizontal:center;mso-position-horizontal-relative:{horizontal};mso-position-vertical:center;mso-position-vertical-relative:{vertical}"
    );
    if let Some(rect) = anchor
        .descendants()
        .find(|n| n.has_tag_name((A, "srcRect")))
    {
        for (key, side) in [("l", "left"), ("t", "top"), ("r", "right"), ("b", "bottom")] {
            if let Some(value) = rect.attribute(key) {
                let fraction = f64::from(value.parse::<i32>()?) / 100_000.;
                write!(effects, r#" crop{side}="{fraction:.5}""#)?;
            }
        }
    }
    if let Some(transform) = anchor.descendants().find(|n| n.has_tag_name((A, "xfrm"))) {
        if let Some(rot) = transform.attribute("rot") {
            let angle = f64::from(rot.parse::<i32>()?) / 60_000.;
            write!(style, ";rotation:{angle:.6}")?;
        }
        let flip = match (transform.attribute("flipH"), transform.attribute("flipV")) {
            (Some("1"), Some("1")) => "xy",
            (Some("1"), _) => "x",
            (_, Some("1")) => "y",
            _ => "",
        };
        if !flip.is_empty() {
            write!(style, ";flip:{flip}")?;
        }
    }
    Ok(format!(
        r##"<w:pict xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office" xmlns:w10="urn:schemas-microsoft-com:office:word">{PICTURE_TYPE}<v:shape id="WordPictureWatermark{id}" o:spid="_x0000_s{spid}" type="#_x0000_t75" alt="{alt}" style="{style}" o:allowincell="f"><v:imagedata r:id="{rid}" o:title=""{effects}/><o:lock v:ext="edit" rotation="t" cropping="t" verticies="t" grouping="t"/><w10:wrap anchorx="page" anchory="page"/></v:shape></w:pict>"##
    ))
}
