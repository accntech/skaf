use super::*;
use craft_pdf::cos::ObjRef;
use baya_pdf_fonts::pdf::{ExistingThaiRun, LegacyThaiFont};
pub(super) enum ThaiFace {
    Outline,
    Existing(String),
    Program(String),
}
#[derive(Default)]
pub(super) struct Thai {
    pub special: HashMap<String, ThaiFace>,
    legacy: BTreeMap<String, Rc<Legacy>>,
    aliases: HashMap<ObjRef, Rc<Legacy>>,
}
struct Legacy {
    font: Option<LegacyThaiFont>,
    style: (bool, bool),
    metrics: Metrics,
    space: f64,
}
pub(super) fn is_thai(c: char) -> bool {
    matches!(c, '\u{e00}'..='\u{e7f}')
}
fn family(name: &str) -> &str {
    name.rsplit('+').next().unwrap_or(name)
}
fn appearance(doc: &Document, font: &Dict, m: &Metrics) -> (bool, bool) {
    let child = font.get(b"DescendantFonts").and_then(|kids| doc.resolve(kids).as_array()?.first().and_then(|d| doc.dict(d)));
    let sloped = child
        .as_ref()
        .unwrap_or(font)
        .get(b"FontDescriptor")
        .and_then(|o| doc.dict(o))
        .and_then(|desc| doc.resolve(desc.get(b"ItalicAngle")?).as_f64())
        .is_some_and(|angle| angle.is_finite() && angle.abs() > 0.1);
    let base = m.base_font.to_ascii_lowercase();
    (m.bold, sloped || base.contains("italic") || base.contains("oblique"))
}
fn covers(data: &[u8], body: &str) -> bool {
    !body.split(row_break).any(|line| !embedding::covers(data, line))
}
fn program(doc: &Document, font: &Dict, body: &str) -> Option<Vec<u8>> {
    let raw = baya_pdf_fonts::pdf::embedded_sfnt(doc, font)?;
    embedding::validate(&raw).ok()?;
    covers(&raw, body).then_some(raw)
}
fn candidates(doc: &Document, fonts: &Dict, name: &str, base: &str) -> Vec<(String, Dict)> {
    let Some(source) = fonts.get(name.as_bytes()).and_then(|v| doc.dict(v)) else { return vec![] };
    let key = embedding::face_key(base);
    let target = appearance(doc, &source, &Metrics::from_dict(doc, &source));
    let mut out = vec![(name.to_owned(), source)];
    for (id, value) in fonts.iter() {
        if out.len() > 128 {
            break;
        }
        if id.as_slice() == name.as_bytes() {
            continue;
        }
        let Some(font) = doc.dict(value) else { continue };
        let metrics = Metrics::from_dict(doc, &font);
        if key == embedding::face_key(&metrics.base_font) && target == appearance(doc, &font, &metrics) {
            out.push((String::from_utf8_lossy(id).into_owned(), font))
        }
    }
    out
}
fn bundled_font(doc: &Document, fonts: &Dict, line: &TextLine, body: &str, choice: &str, chosen: bool) -> Result<bool, EditError> {
    let Some(face) = baya_pdf_fonts::document_thai_font() else {
        if !chosen {
            return Ok(false);
        }
        return Err(EditError::Invalid(format!(
            "the bundled Thai font ({choice}) is not in this build, which has no craft-fonts Thai face; load a complete Thai font or choose one the page lists"
        )));
    };
    if chosen {
        if !covers(face.bytes, body) {
            if let Some(missing) = body.chars().find(|&ch| !row_break(ch) && !embedding::covers(face.bytes, ch.encode_utf8(&mut [0; 4]))) {
                return Err(EditError::Invalid(format!(
                    "{} has no glyph for {missing} (U+{:04X}); choose a font that covers the text",
                    face.family,
                    u32::from(missing)
                )));
            }
            return Err(EditError::Invalid(format!(
                "{} cannot show every character in this selection; choose a font that covers the text",
                face.family
            )));
        }
        return Ok(true);
    }
    if !embedding::matching_faces(&line.base_font).into_iter().any(|entry| std::ptr::eq(face, entry)) || !covers(face.bytes, body) {
        return Ok(false);
    }
    let style = fonts
        .get(line.font.as_bytes())
        .and_then(|item| doc.dict(item))
        .map_or((line.bold, line.italic), |font| appearance(doc, &font, &Metrics::from_dict(doc, &font)));
    if style != (false, false) {
        return Ok(false);
    }
    for (_, font) in candidates(doc, fonts, &line.font, &line.base_font) {
        if let Some(raw) = program(doc, &font, body)
            && shaping::has_thai_layout(&raw)
            && body.split(row_break).all(|s| shaping::shape(&raw, s).is_ok())
        {
            return Ok(false);
        }
    }
    Ok(true)
}
impl Thai {
    fn remember(&mut self, doc: &Document, fonts: &Dict, key: &str, value: &Object, group: &str, budget: &mut DecodeBudget) {
        if self.legacy.contains_key(key) {
            return;
        }
        if let Some(cached) = value.as_ref().and_then(|id| self.aliases.get(&id)) {
            if embedding::face_key(&cached.metrics.base_font) == group {
                self.legacy.insert(key.into(), cached.clone());
            }
            return;
        }
        let Some(font) = doc.dict(value) else { return };
        if let Some(name) = font.name(b"BaseFont")
            && embedding::face_key(&String::from_utf8_lossy(name)) != group
        {
            return;
        }
        let metrics = Metrics::from_dict_within(doc, &font, budget);
        if embedding::face_key(&metrics.base_font) != group || metrics.past_allowance {
            return;
        }
        let space = source_space(doc, fonts, &metrics);
        let style = appearance(doc, &font, &metrics);
        let data = LegacyThaiFont::from_pdf(doc, &font, space, budget).ok().flatten();
        let shared = Rc::new(Legacy { font: data, style, metrics, space });
        if let Some(id) = value.as_ref() {
            self.aliases.insert(id, shared.clone());
        }
        self.legacy.insert(key.into(), shared);
    }
    fn supports(&self, group: &str) -> bool {
        self.legacy.values().any(|old| old.font.is_some() && embedding::face_key(&old.metrics.base_font) == group)
    }
    pub fn select(
        &mut self,
        doc: &Document,
        fonts: &Dict,
        line: &TextLine,
        (requested, choice): (Option<&str>, &str),
        span: &str,
        budget: &mut DecodeBudget,
    ) -> Result<Option<ThaiFace>, EditError> {
        if (requested.is_none() || requested == Some(choice)) && bundled_font(doc, fonts, line, span, choice, requested.is_some())? {
            return Ok(Some(ThaiFace::Outline));
        }
        let id = requested.unwrap_or(&line.font);
        let Some(primary) = fonts.get(id.as_bytes()) else { return Ok(None) };
        let chosen = requested.and_then(|_| doc.dict(primary)).map(|font| Metrics::from_dict(doc, &font).base_font);
        let base = chosen.as_deref().unwrap_or(&line.base_font);
        if !family(base).starts_with("THSarabunPSK") {
            return Ok(None);
        }
        let group = embedding::face_key(base);
        self.remember(doc, fonts, id, primary, &group, budget);
        for (raw, value) in fonts.iter() {
            if self.legacy.len() >= 128 || budget.refused() > 0 {
                break;
            }
            self.remember(doc, fonts, &String::from_utf8_lossy(raw), value, &group, budget)
        }
        if budget.refused() != 0 {
            return Err(EditError::Invalid(format!(
                "the page's {} subsets need more than 64 MiB of font data for one edit; choose a replacement font for this text",
                family(base)
            )));
        }
        if !self.supports(&group) {
            return Ok(None);
        }
        for row in span.split(row_break).filter(|s| !s.is_empty()) {
            if let Err(issue) = self.in_place(id, row) {
                for (name, f) in candidates(doc, fonts, id, base) {
                    if let Some(data) = program(doc, &f, span)
                        && span.split(row_break).filter(|s| !s.is_empty()).all(|s| shaping::shape(&data, s).is_ok())
                    {
                        return Ok(Some(ThaiFace::Program(name)));
                    }
                }
                return Err(issue);
            }
        }
        Ok(Some(ThaiFace::Existing(id.into())))
    }
}
pub(super) enum Encoding {
    Existing(Vec<(String, Vec<u8>)>),
    Outline,
    Program(Vec<u8>, String),
}
pub(super) struct Shaped {
    pub run: ShapedRun,
    pub encoding: Encoding,
}
fn empty() -> ShapedRun {
    ShapedRun { advance: 0., glyphs: vec![] }
}
fn outlines(text: &str) -> Result<Shaped, EditError> {
    if text.len() > 262144 || text.contains(row_break) {
        return Err(error("shape one bounded text row at a time"));
    }
    let mut run = empty();
    let clusters =
        baya_pdf_fonts::shape_thai(text).map_err(|cause| EditError::Invalid(format!("the matching Thai font cannot shape this text ({cause:?})")))?;
    for cluster in clusters {
        let mut body = cluster.text;
        if run.glyphs.len() + cluster.glyphs.len() > 65534 {
            return Err(error("shaped row exceeds its geometry budget"));
        }
        for (glyph, [x, y]) in cluster.glyphs {
            run.glyphs.push(ShapedGlyph { position: [x + run.advance, y], id: glyph.into(), text: std::mem::take(&mut body) })
        }
        run.advance += cluster.advance
    }
    if !run.advance.is_finite() {
        return Err(error("shaped row exceeds its geometry budget"));
    }
    Ok(Shaped { run, encoding: Encoding::Outline })
}
fn subset<'a>(fonts: &[(&'a str, &Legacy)], text: &str) -> Result<(&'a str, ExistingThaiRun), String> {
    let mut reason = None;
    for (name, program) in fonts.iter().filter_map(|(name, font)| Some((*name, font.font.as_ref()?))) {
        match program.shape(text) {
            Ok(shaped) => return Ok((name, shaped)),
            Err(e) => {
                reason.get_or_insert(e);
            }
        }
    }
    Err(reason.filter(|v| !v.is_empty()).unwrap_or_else(|| "its source glyph program is incomplete".into()))
}
fn local(c: char) -> bool {
    matches!(u32::from(c),0xe01..=0xe5b|0xf700..=0xf71a)
}
fn attached(c: char) -> bool {
    matches!(u32::from(c),0xe31|0xe33..=0xe3a|0xe47..=0xe4e|0xf700..=0xf71a)
}

impl Thai {
    fn in_place(&self, primary: &str, mut text: &str) -> Result<Shaped, EditError> {
        let limit = || error("the Thai source row exceeds its shaping budget");
        if text.len() > 262144 {
            return Err(limit());
        }
        let source = self.legacy.get(primary).ok_or_else(|| error("the Thai source face is missing"))?;
        let base = &source.metrics.base_font;
        let key = embedding::face_key(base);
        let mut fonts = vec![(primary, source.as_ref())];
        for (name, face) in &self.legacy {
            if name != primary && face.style == source.style && embedding::face_key(&face.metrics.base_font) == key {
                fonts.push((name.as_str(), face.as_ref()))
            }
        }
        let mut run = empty();
        let mut codes = vec![];
        while let Some(ch) = text.chars().next() {
            if local(ch) {
                let n = text.find(|c| !local(c)).unwrap_or(text.len());
                let (segment, rest) = text.split_at(n);
                text = rest;
                let mut append = |font: &str, piece: ExistingThaiRun| -> Result<(), EditError> {
                    if run.glyphs.len() + piece.shaped.glyphs.len() > 65534 {
                        return Err(limit());
                    }
                    for (mut g, code) in piece.shaped.glyphs.into_iter().zip(piece.codes) {
                        g.position[0] += run.advance;
                        codes.push((font.to_owned(), code));
                        run.glyphs.push(g)
                    }
                    run.advance += piece.shaped.advance;
                    Ok(())
                };
                if let Ok((font, shaped)) = subset(&fonts, segment) {
                    append(font, shaped)?
                } else {
                    let mut start = 0;
                    for edge in segment.char_indices().skip(1).filter_map(|(i, c)| (!attached(c)).then_some(i)).chain([segment.len()]) {
                        let (font,shaped)=subset(&fonts,&segment[start..edge]).map_err(|reason|EditError::Invalid(format!("{base} cannot keep this edit in the original face: {reason}; load the complete original font or explicitly choose a replacement")))?;
                        append(font, shaped)?;
                        start = edge;
                    }
                }
            } else {
                let (value, rest) = text.split_at(ch.len_utf8());
                text = rest;
                let mut gap = None;
                let mut chosen = None;
                for &(id, face) in &fonts {
                    let Some(code) = face.metrics.encode(value) else { continue };
                    let Some(&(cid, _)) = face.metrics.codes(&code).first() else { continue };
                    let width = face.metrics.width(cid);
                    gap.get_or_insert(width);
                    if face.metrics.has_outline(cid) != Some(false) {
                        chosen = Some((id, code, width));
                        break;
                    }
                }
                let (font, code, width) = match chosen {
                    Some(hit) => hit,
                    None if ch == ' ' => (primary, vec![], gap.unwrap_or(source.space)),
                    None => {
                        return Err(EditError::Invalid(format!(
                            "{base} has no source glyph for {ch} (U+{:04X}); load the complete original face or explicitly select a replacement",
                            u32::from(ch)
                        )));
                    }
                };
                codes.push((font.to_owned(), code));
                run.glyphs.push(ShapedGlyph { id: Default::default(), text: value.into(), position: [run.advance, 0.] });
                run.advance += width;
            }
            if !run.advance.is_finite() || run.glyphs.len() > 65534 {
                return Err(limit());
            }
        }
        Ok(Shaped { run, encoding: Encoding::Existing(codes) })
    }
    pub fn shape(&self, doc: &Document, fonts: &Dict, name: &str, text: &str) -> Result<Option<Shaped>, EditError> {
        let selected = match self.special.get(name) {
            Some(ThaiFace::Outline) => return outlines(text).map(Some),
            Some(ThaiFace::Program(key)) => Some(key.as_str()),
            _ => None,
        };
        if selected.is_none() && !shaping::required(text) {
            return Ok(None);
        }
        let key = selected.unwrap_or(name);
        let source = fonts.get(key.as_bytes()).and_then(|entry| doc.dict(entry)).ok_or_else(|| {
            error(if selected.is_some() { "the complete font resource is missing" } else { "the shaped text has no font resource" })
        })?;
        let family_name = Metrics::from_dict(doc, &source).base_font;
        let mut failure = None;
        let options = if selected.is_some() {
            vec![(key.to_owned(), source)]
        } else {
            if family(&family_name).starts_with("THSarabunPSK") && text.chars().any(is_thai) && self.supports(&embedding::face_key(&family_name)) {
                match self.in_place(key, text) {
                    Ok(run) => return Ok(Some(run)),
                    Err(e) => failure = Some(e),
                }
            }
            candidates(doc, fonts, key, &family_name)
        };
        for (_, font) in options {
            if let Some(bytes) = program(doc, &font, text)
                && let Ok(run) = shaping::shape(&bytes, text)
            {
                return Ok(Some(Shaped { run, encoding: Encoding::Program(bytes, family_name) }));
            }
        }
        if let Some(e) = failure {
            return Err(e);
        }
        if selected.is_some() {
            return Err(EditError::Invalid(format!("{family_name} cannot shape this text with its own layout; choose a font that covers it")));
        }
        let suggestion = baya_pdf_fonts::document_thai_font()
            .filter(|_| text.chars().any(is_thai))
            .map(|font| format!("; or select {} in the document-font menu to replace it", font.family))
            .unwrap_or_default();
        Err(EditError::Invalid(format!(
            "complex text in {} needs its complete source TrueType/OpenType font; use Load font to keep it{suggestion}",
            family(&family_name)
        )))
    }
}
