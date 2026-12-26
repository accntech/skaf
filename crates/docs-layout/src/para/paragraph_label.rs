use super::super::{
    bidi::visual_order,
    chars::caps_char,
    model::{Label, LabelRun, undrawable_bullet},
};
use super::*;
use skaf_docs_model::{Document, numbering::Level, symbol_fonts};

fn picture(doc: &Document, level: &Level) -> Option<(u32, [f32; 2])> {
    let id = level.picture?;
    let asset = doc.numbering.bullets.get(&id)?;
    let data = doc.media.get(asset.media.as_ref()?)?;
    if asset.size.iter().any(|n| !(0.01..=1584.).contains(n)) {
        return None;
    }
    let limit = skaf_docs_geom::MAX_DECODED_BYTES;
    let valid = skaf_docs_geom::picture::probe(data).is_ok_and(|image| image.fits(limit))
        || skaf_docs_metafile::size(data).is_ok_and(|(w, h)| w > 0. && h > 0. && w.is_finite() && h.is_finite());
    valid.then_some((id, asset.size))
}

pub(super) fn shape(cx: &Settings, engine: &mut Builder, empty_style: u32) -> Option<Label> {
    let (value, level) = cx.env.label.as_ref()?;
    if cx.env.joined
        || (engine.clusters.iter().any(|c| c.kind == ClKind::PageBreak)
            && engine.clusters.iter().all(|c| matches!(c.kind, ClKind::PageBreak | ClKind::Marker)))
    {
        return None;
    }
    let mut rc = cx.run(&cx.p.mark.clone().overlaid(&level.chr));
    Arc::make_mut(&mut rc).kern = 0.;
    let fallback = undrawable_bullet(engine.db, value, level, &rc).then(|| {
        let number = cx.resolved.numbering.map_or(0, |reference| usize::from(reference.level()));
        skaf_docs_model::numbering::default_bullet(number).to_string()
    });
    let text = fallback.as_ref().unwrap_or(value);
    let order = if cx.resolved.bidi { bidi_levels(text, true) } else { Vec::new() };
    let first_cluster = engine.clusters.len();
    let first_glyph = engine.glyphs.len();
    let direction = if order.is_empty() { Dir::Guess } else { Dir::Own(&order) };
    engine.shape_around(text, 0, &rc, None, direction, Default::default());
    let clusters = engine.clusters.split_off(first_cluster);
    let mut result = Label {
        picture: None,
        text: symbol_fonts::map_text(&rc.font, text),
        x: 0.,
        width: 0.,
        ascent: 0.,
        style: empty_style,
        glyphs: Vec::new(),
        runs: Vec::new(),
        font_notice: engine.merge_font_notices(clusters.iter().map(|c| c.font_notice)),
    };
    let visual;
    let indices: Box<dyn Iterator<Item = usize>> = if order.is_empty() {
        Box::new(0..clusters.len())
    } else {
        let levels: Vec<u8> = clusters.iter().map(|c| order.get(c.start).copied().unwrap_or(1)).collect();
        visual = visual_order(&levels);
        Box::new(visual.iter().copied())
    };
    for index in indices {
        let Some(cluster) = clusters.get(index) else { continue };
        result.style = cluster.style;
        if let Some(st) = engine.formats.records.get(cluster.style as usize) {
            result.ascent = result.ascent.max(st.ascent + st.shift.max(0.));
        }
        let begin = result.glyphs.len();
        let x = result.width;
        if let Some(points) = engine.glyphs.get(cluster.g0 as usize..cluster.g1 as usize) {
            result.glyphs.extend(points.iter().map(|g| g.shifted(x)));
        }
        let read = text.get(cluster.start..cluster.end).unwrap_or_default();
        let chars = read.chars().map(|ch| caps_char(&rc, symbol_fonts::symbol_char(&rc.font, ch).unwrap_or(ch)));
        let end = result.glyphs.len();
        if let Some(run) = result.runs.last_mut().filter(|run| run.style == cluster.style) {
            run.text.extend(chars);
            run.glyphs.end = end;
        } else {
            result.runs.push(LabelRun { style: cluster.style, text: chars.collect(), glyphs: begin..end });
        }
        result.width += cluster.adv;
    }
    engine.glyphs.truncate(first_glyph);
    if let Some((id, [w, h])) = picture(cx.env.doc, level) {
        (result.picture, result.width, result.ascent) = (Some(id), w, h);
    }
    Some(result)
}
