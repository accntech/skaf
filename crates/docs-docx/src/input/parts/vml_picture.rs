//! Embedded legacy pictures use ratios or signed fixed-point adjustments.
use super::{El, InlineObject, drawing::Context};
use skaf_docs_model::{para::Float, picfx::PicFx};

fn ratio(token: &str) -> Option<f64> {
    let token = token.trim();
    if token.len() > 96 {
        return None;
    }
    let (number, divisor) = if let Some(value) = token.strip_suffix('f') {
        (value, 65536.)
    } else if let Some(value) = token.strip_suffix('%') {
        (value, 100.)
    } else {
        (token, 1.)
    };
    let value = number.parse::<f64>().ok()? / divisor;
    value.is_finite().then_some(value)
}

pub(super) fn import(node: &El, cx: &mut Context<'_, '_>, float: Float, (w, h): (f32, f32), alt: Option<&str>) -> Option<Option<InlineObject>> {
    if node.elements().next().is_some()
        || node.attrs.iter().any(|(key, _)| {
            !matches!(
                key.as_str(),
                "id" | "r:id"
                    | "o:relid"
                    | "r:href"
                    | "r:link"
                    | "o:title"
                    | "gain"
                    | "blacklevel"
                    | "croptop"
                    | "cropleft"
                    | "cropright"
                    | "cropbottom"
            )
        })
    {
        return None;
    }
    let embed = node.attr("r:id").or_else(|| node.attr("id")).or_else(|| node.attr("o:relid"));
    let id = embed.or_else(|| node.attr("r:href")).or_else(|| node.attr("r:link"))?;
    let mut crop = [0.; 4];
    for (edge, key) in crop.iter_mut().zip(["cropleft", "croptop", "cropright", "cropbottom"]) {
        if let Some(raw) = node.attr(key) {
            let value = ratio(raw)?;
            if !(0.0..=1.0).contains(&value) {
                return None;
            }
            *edge = value as f32;
        }
    }
    let fx = PicFx::from_vml(node.attr("gain").and_then(ratio).unwrap_or(1.), node.attr("blacklevel").and_then(ratio).unwrap_or(0.));
    let alt = alt.or_else(|| node.attr("o:title")).unwrap_or_default();
    if alt.len() > 16384 {
        return None;
    }
    let Some(path) = cx.cache.image_target(cx.pkg, cx.rels, cx.doc, id, embed.is_none()) else { return Some(None) };
    let media = cx.cache.load_image(cx.pkg, path, cx.doc)?;
    Some(Some(InlineObject::Image { media, w, h, alt: alt.to_owned(), float, crop, fx, ole: None }))
}
