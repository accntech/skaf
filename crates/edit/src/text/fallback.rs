use super::HashSet;
use super::interp::{Shown, Ts};
use super::lines::page_dict;
use super::{
    Dict, Document, EditError, EmbeddedFace, GlyphError, HashMap, Metrics, Object, Op, PdfString, Stream, TextLine, japanese_glyph_from, parse,
};

/// One run a rewrite shows: bytes drawn in one generated font. `spacing` set (a variation
/// selector's run) shows at that character spacing: its empty glyph advances nothing, and the
/// spacing in force must not add to it either.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Type3Run {
    pub(super) name: String,
    pub(super) bytes: Vec<u8>,
    pub(super) spacing: Option<f64>,
}

use crate::added::Family;
use craft_pdf::cos::DecodeBudget;
use baya_pdf_fonts::GlyphOutline;
use std::io::Write;
pub(super) fn is_variation_selector(c: char) -> bool {
    ('\u{fe00}'..='\u{fe0f}').contains(&c)
}
pub(crate) fn needs_type3(text: &str) -> bool {
    text.chars().filter(|c| *c != '\t').any(|c| baya_pdf_fonts::win_ansi_byte(c).is_none())
}
pub(super) fn is_type3_fallback(font: &Dict) -> bool {
    matches!(font.name(b"Name"), Some(b"PCJapanese" | b"PCHebrew" | b"PCLatin" | b"PCThai")) && font.name(b"Subtype") == Some(b"Type3")
}
/// Conservatively retain everything if an indirect resource is malformed or the shared
/// read budget runs out. A font can still be in use from a nested form or a glyph procedure.
fn referenced(doc: &Document, page: &Dict, res: &Dict) -> Option<HashSet<Vec<u8>>> {
    let mut budget = DecodeBudget::page();
    let mut names = HashSet::new();
    let mut visited = HashSet::new();
    let mut read = |item: &Object| -> Option<()> {
        if let Some(id) = item.as_ref()
            && !visited.insert(id)
        {
            return Some(());
        }
        let raw = doc.resolve(item);
        let Object::Stream(s) = &*raw else { return None };
        let bytes = budget.decode_strict(doc, s).ok()?;
        let parsed = parse(&bytes);
        if parsed.skipped != 0 {
            return None;
        }
        for op in parsed.ops {
            if op.is("Tf") {
                names.insert(op.name(0)?.to_vec());
            }
        }
        Some(())
    };
    if let Some(content) = page.get(b"Contents") {
        if let Some(array) = doc.resolve(content).as_array() {
            for stream in array {
                read(stream)?
            }
        } else {
            read(content)?
        }
    }
    let mut todo = vec![];
    let mut forms = HashSet::new();
    if let Some(xobjs) = res.get(b"XObject") {
        todo.push(doc.dict(xobjs)?)
    }
    while let Some(table) = todo.pop() {
        for (_, item) in table.iter() {
            let id = item.as_ref()?;
            if !forms.insert(id) {
                continue;
            }
            if forms.len() > 4096 {
                return None;
            }
            let obj = doc.get(id);
            let Object::Stream(stream) = &*obj else { return None };
            if stream.dict.name(b"Subtype") != Some(b"Form") {
                continue;
            }
            if let Some(local) = stream.dict.get(b"Resources") {
                if let Some(child) = doc.dict(local)?.get(b"XObject") {
                    todo.push(doc.dict(child)?)
                }
            } else {
                read(item)?
            }
        }
    }
    for (_, font) in doc.dict(res.get(b"Font")?)?.iter() {
        let dict = doc.dict(font)?;
        if dict.name(b"Subtype") != Some(b"Type3") || dict.contains(b"Resources") || is_type3_fallback(&dict) {
            continue;
        }
        let Some(procs) = dict.get(b"CharProcs") else { continue };
        for (_, path) in doc.dict(procs)?.iter() {
            read(path)?
        }
    }
    Some(names)
}
pub(super) fn drop_unused_fallback_fonts(doc: &mut Document, page: usize) {
    let Ok(leaf) = page_dict(doc, page) else { return };
    let Some(Object::Dict(raw)) = leaf.dict.get(b"Resources") else { return };
    let Some(mut fonts) = raw.get(b"Font").and_then(|o| doc.dict(o)) else { return };
    let mut generated = vec![];
    for (name, value) in fonts.iter() {
        if doc.resolve(value).as_dict().is_some_and(is_type3_fallback) {
            generated.push(name.clone())
        }
    }
    if generated.is_empty() {
        return;
    }
    let Some(used) = referenced(doc, &leaf.dict, raw) else { return };
    let count = fonts.len();
    for k in generated {
        if !used.contains(&k) {
            fonts.remove(&k);
        }
    }
    if count != fonts.len() {
        let mut resources = raw.clone();
        resources.set(b"Font".to_vec(), Object::Dict(fonts));
        let _ = doc.update_dict(leaf.obj, |d| d.set(b"Resources".to_vec(), Object::Dict(resources)));
    }
}
pub(super) fn continues_font(line: &TextLine, next: &Shown) -> bool {
    next.edited.is_some_and(|id| line.edited == Some(id)) || same_font(line, &next.font, &next.base_font, next.face.as_deref())
}
pub(super) fn adopt_source_font(line: &mut TextLine, next: &Shown) {
    if line.edited.is_none() || !line.font.starts_with("PCEd") || next.font.starts_with(b"PCEd") {
        return;
    }
    line.font.clear();
    line.font.push_str(&String::from_utf8_lossy(&next.font));
    line.face.clone_from(&next.face);
    line.base_font.clone_from(&next.base_font)
}
pub(crate) fn same_font(line: &TextLine, font: &[u8], base: &str, face: Option<&str>) -> bool {
    font == line.font.as_bytes() || face.is_some_and(|name| Some(name) == line.face.as_deref()) || same_base_font(base, &line.base_font)
}
pub(super) fn same_paint(line: &TextLine, next: &Ts) -> bool {
    let old = &line.origin.state;
    match (old.render_mode, next.render_mode) {
        (1, 1) | (2, 2) => old.line_width == next.line_width && old.line_cap == next.line_cap && old.stroke == next.stroke && old.dash == next.dash,
        (0..=2, 0..=2) => old.render_mode == next.render_mode,
        _ => true,
    }
}
pub(crate) fn same_base_font(a: &str, b: &str) -> bool {
    let left = strip_subset_tag(a);
    !left.is_empty() && strip_subset_tag(b) == left
}
pub fn strip_subset_tag(name: &str) -> &str {
    match name.split_once('+') {
        Some((prefix, base)) if prefix.len() == 6 && prefix.as_bytes().iter().all(u8::is_ascii_uppercase) => base,
        _ => name,
    }
}
pub(crate) fn source_family(base: &str) -> Family {
    let s = base.to_ascii_lowercase();
    let contains = |words: &[&str]| words.iter().any(|&word| s.contains(word));
    match () {
        _ if contains(&["mono", "courier", "lucida console", "menlo", "consolas", "monaco"]) => Family::Courier,
        _ if !s.contains("sans") && contains(&["times", "georgia", "cambria", "roman", "garamond", "mincho", "serif", "palatino"]) => Family::Times,
        _ => Family::Helvetica,
    }
}
pub(crate) const MAX_TYPE3_GLYPHS: usize = 240;

/// The generated fonts for one replacement: one per run of at most `max_glyphs` unique characters,
/// in order of first appearance.
#[derive(Clone)]
pub(crate) struct Type3Fallback {
    /// The family its glyphs come from ("Shippori Mincho").
    pub(crate) family: &'static str,
    /// The fonts' resource names in order; the first is `PCJp` (`PCLat` for the bundled Latin
    /// face, `PCHe` for Hebrew text).
    pub(crate) names: Vec<String>,
    /// Every unique character with its advance (em), in order of first appearance.
    pub(super) widths: Vec<(char, f64)>,
    /// Where each character is shown: the index of its font in `names`, and its code there.
    pub(crate) codes: HashMap<char, (usize, u8)>,
}

/// One glyph of a generated font: its code there, its character, its glyph procedure and advance.
pub(crate) struct Type3Glyph {
    pub(crate) code: u8,
    pub(crate) ch: char,
    pub(crate) path: Vec<u8>,
    pub(crate) width: f64,
}

fn number(x: f64) -> String {
    let mut s = format!("{x:.4}");
    while s.ends_with('0') {
        s.pop();
    }
    if s.ends_with('.') {
        s.pop();
    }
    s
}
fn outline(glyph: &GlyphOutline, offset: f64, width: f64) -> Vec<u8> {
    let [x, y, r, t] = if glyph.contours.is_empty() { [0.; 4] } else { glyph.bbox };
    let bbox = [((x + offset) * 1000.).floor(), (y * 1000.).floor(), ((r + offset) * 1000.).ceil(), (t * 1000.).ceil()];
    let mut buf = format!("{} 0 {} d1\n", number(width * 1000.), bbox.map(number).join(" ")).into_bytes();
    for contour in glyph.contours.iter().filter(|v| !v.is_empty()) {
        for (i, pt) in contour.iter().enumerate() {
            let cmd = if i == 0 { "m" } else { "l" };
            let _ = writeln!(&mut buf, "{} {} {cmd}", number((pt[0] + offset) * 1000.), number(pt[1] * 1000.));
        }
        buf.extend_from_slice(b"h\n")
    }
    buf.extend_from_slice(b"f\n");
    buf
}
pub(crate) fn glyph_path(glyph: &GlyphOutline) -> Vec<u8> {
    outline(glyph, 0., glyph.width)
}
pub(crate) fn type3_glyph(face: &EmbeddedFace, ch: char) -> Result<Option<(Vec<u8>, f64)>, EditError> {
    let shape = match japanese_glyph_from(face, ch) {
        Ok(glyph) => glyph,
        Err(GlyphError::Missing) => return Ok(None),
        Err(GlyphError::NoFont) => return Err(no_japanese_font()),
        Err(GlyphError::TooComplex) => {
            return Err(EditError::Invalid(format!("the {} fallback glyph U+{:04X} is too complex", face.family, ch as u32)));
        }
    };
    let ink = shape.bbox[2] - shape.bbox[0];
    let (dx, width) = if matches!(ch as u32,0x370..=0x52f|0x1f00..=0x1fff) && !shape.contours.is_empty() && ink > 0. && ink < shape.width {
        (0.05 - shape.bbox[0], ink + 0.1)
    } else {
        (0., shape.width)
    };
    Ok(Some((outline(&shape, dx, width), width)))
}
fn japanese(c: char) -> bool {
    matches!(c as u32,0x3000..=0x30ff|0x3400..=0x4dbf|0x4e00..=0x9fff|0xf900..=0xfaff|0xff00..=0xffef)
}
fn absent(script: &str) -> EditError {
    EditError::Invalid(format!(
        "this text needs Baya PDF's {script} fallback font. Install a Baya PDF release with this font or set CRAFT_FONTS_DIR when building."
    ))
}
pub(super) fn no_japanese_font() -> EditError {
    absent("Japanese")
}
pub(crate) fn no_fallback_font(text: &str) -> EditError {
    if !text.chars().any(japanese)
        && let Some(c) = text.chars().find(|&c| !c.is_whitespace() && baya_pdf_fonts::win_ansi_byte(c).is_none())
    {
        return EditError::Invalid(format!(
            "the paragraph's font has no glyph for {c} (U+{:04X}). Use Load font to choose a font that covers it or set CRAFT_FONTS_DIR when building Baya PDF.",
            c as u32
        ));
    }
    no_japanese_font()
}
pub(crate) fn no_glyph_for(face: &EmbeddedFace, ch: char) -> EditError {
    if japanese(ch) && baya_pdf_fonts::document_japanese_font().is_none() {
        return no_japanese_font();
    }
    EditError::Invalid(format!(
        "the {} fallback font has no glyph for {ch} (U+{:04X}), and no fallback face covers the text. Use Load font to choose a different font or set CRAFT_FONTS_DIR when building Baya PDF.",
        face.family, ch as u32
    ))
}
pub(crate) fn fallback_face<'a>(
    faces: &[&'a EmbeddedFace],
    chars: &[char],
    covers: impl Fn(&EmbeddedFace, char) -> bool,
) -> Option<&'a EmbeddedFace> {
    for &face in faces {
        if !chars.iter().any(|&c| !covers(face, c)) {
            return Some(face);
        }
    }
    faces.first().copied()
}
pub(crate) fn type3_faces(text: &str, family: Family, bold: bool) -> Result<(Vec<&'static EmbeddedFace>, bool), EditError> {
    let mut available = vec![];
    let hebrew = text.chars().any(crate::bidi::is_hebrew);
    if hebrew {
        if text.chars().any(crate::bidi::is_hebrew_mark) {
            return Err(EditError::Invalid("Hebrew points (niqqud) can't be written into a PDF yet; type the text without them".into()));
        }
        available.push(baya_pdf_fonts::document_hebrew_font(bold).ok_or_else(|| absent("Hebrew"))?);
    }
    available.extend(baya_pdf_fonts::document_japanese_fonts_for_style(family == Family::Times, bold));
    available.extend(baya_pdf_fonts::document_latin_fonts(bold));
    Ok((available, hebrew))
}
pub(super) fn type3_font(
    doc: &mut Document,
    fonts: &mut Dict,
    text: &str,
    family: Family,
    bold: bool,
    max: usize,
) -> Result<Type3Fallback, EditError> {
    let (faces, hebrew) = type3_faces(text, family, bold)?;
    let mut seen = HashSet::new();
    let unique: Vec<_> = text.chars().filter(|c| seen.insert(*c)).collect();
    let chars: Vec<_> = unique.iter().copied().filter(|&c| !is_variation_selector(c)).collect();
    if chars.is_empty() {
        return Err(EditError::Invalid("replacement text is empty".into()));
    }
    let primary = if hebrew { faces.first().copied() } else { fallback_face(&faces, &chars, |f, c| japanese_glyph_from(f, c).is_ok()) }
        .ok_or_else(|| no_fallback_font(text))?;
    let group = max.clamp(1, MAX_TYPE3_GLYPHS);
    let mut glyphs = Vec::with_capacity(unique.len());
    for (i, ch) in unique.into_iter().enumerate() {
        let (path, width) = if is_variation_selector(ch) {
            (b"0 0 0 0 0 0 d1\n".to_vec(), 0.)
        } else {
            let mut item = type3_glyph(primary, ch)?;
            if hebrew {
                for face in faces.iter().skip(1) {
                    if item.is_some() {
                        break;
                    }
                    item = type3_glyph(face, ch)?
                }
            }
            item.ok_or_else(|| no_glyph_for(primary, ch))?
        };
        glyphs.push(Type3Glyph { ch, width, path, code: (1 + i % group) as u8 })
    }
    Ok(write_type3_glyphs(doc, fonts, primary, hebrew, glyphs, group))
}

fn raw_stream(doc: &mut Document, data: Vec<u8>) -> Object {
    let mut dict = Dict::new();
    dict.set(b"Length".to_vec(), data.len() as i64);
    Object::Ref(doc.add(Object::Stream(Stream::from_raw(dict, data))))
}
/// Shared one-byte Type 3 writer for both the page editor and added text.
fn dictionary(doc: &mut Document, name: &str, glyphs: impl ExactSizeIterator<Item = Type3Glyph>) -> Dict {
    use Object::{Array, Int, Real};
    let count = glyphs.len();
    let mut widths = Vec::with_capacity(count);
    let mut names = vec![Int(1)];
    let mut procs = Dict::new();
    let mut unicode =
        b"/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CMapType 2 def\n1 begincodespacerange\n<01> <FF>\nendcodespacerange\n"
            .to_vec();
    for (i, glyph) in glyphs.enumerate() {
        if i % 100 == 0 {
            let _ = writeln!(&mut unicode, "{} beginbfchar", (count - i).min(100));
        }
        let code = glyph.code;
        let label = format!("g{code:02X}");
        names.push(Object::name(&label));
        procs.set(label.into_bytes(), raw_stream(doc, glyph.path));
        widths.push(Real((1000. * glyph.width).round()));
        let _ = write!(&mut unicode, "<{code:02X}> <");
        for unit in glyph.ch.encode_utf16(&mut [0; 2]) {
            let _ = write!(&mut unicode, "{unit:04X}");
        }
        unicode.extend_from_slice(b">\n");
        if i % 100 == 99 || i + 1 == count {
            unicode.extend_from_slice(b"endbfchar\n")
        }
    }
    unicode.extend_from_slice(b"endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
    let mut encoding = Dict::new();
    encoding.set(b"Differences".to_vec(), Array(names));
    encoding.set(b"Type".to_vec(), Object::name("Encoding"));
    let mut font = Dict::new();
    for (k, val) in [
        ("Type", Object::name("Font")),
        ("Subtype", Object::name("Type3")),
        ("Name", Object::name(name)),
        ("FontMatrix", Array(vec![Real(0.001), Int(0), Int(0), Real(0.001), Int(0), Int(0)])),
        ("FontBBox", Array([0, -300, 1000, 1000].into_iter().map(Int).collect())),
        ("Widths", Array(widths)),
        ("FirstChar", Int(1)),
        ("LastChar", Int(count as i64)),
        ("Encoding", Object::Dict(encoding)),
        ("ToUnicode", raw_stream(doc, unicode)),
        ("CharProcs", Object::Dict(procs)),
    ] {
        font.set(k.as_bytes().to_vec(), val)
    }
    font
}
pub(crate) fn type3_font_dict(doc: &mut Document, glyphs: &[(char, Vec<u8>, f64)]) -> Result<Dict, EditError> {
    if glyphs.len() > 255 {
        return Err(EditError::Invalid("too many unique characters for one font".into()));
    }
    let entries =
        glyphs.iter().enumerate().map(|(i, (ch, path, width))| Type3Glyph { code: (i + 1) as u8, ch: *ch, path: path.clone(), width: *width });
    Ok(dictionary(doc, "PCFallback", entries))
}
pub(crate) fn unique_font_name(fonts: &Dict, base: &str) -> String {
    if !fonts.contains(base.as_bytes()) {
        return base.into();
    }
    let mut n = 1;
    loop {
        let name = format!("{base}{n}");
        if !fonts.contains(name.as_bytes()) {
            return name;
        }
        n += 1
    }
}
pub(super) fn add_type3_font(doc: &mut Document, fonts: &mut Dict, face: &EmbeddedFace, hebrew: bool, glyphs: Vec<Type3Glyph>) -> String {
    let (label, prefix) = match (hebrew, face.family) {
        (true, _) => ("PCHebrew", "PCHe"),
        (false, "Inter") => ("PCLatin", "PCLat"),
        _ => ("PCJapanese", "PCJp"),
    };
    let mut font = dictionary(doc, label, glyphs.into_iter());
    let mut info = Dict::new();
    let postscript = format!("{}-{}", face.family, face.style).replace(' ', "");
    for (k, v) in [
        ("Type", Object::name("FontDescriptor")),
        ("FontName", Object::name(&postscript)),
        ("FontFamily", Object::String(PdfString::literal(face.family.as_bytes().to_vec()))),
        ("Flags", Object::Int(if face.family.contains("Mincho") { 6 } else { 4 })),
        ("ItalicAngle", Object::Int(0)),
    ] {
        info.set(k.as_bytes().to_vec(), v)
    }
    let id = doc.add(Object::Dict(info));
    font.set(b"FontDescriptor".to_vec(), Object::Ref(id));
    let name = unique_font_name(fonts, prefix);
    fonts.set(name.as_bytes().to_vec(), Object::Dict(font));
    name
}
pub(crate) fn write_type3_glyphs(
    doc: &mut Document,
    fonts: &mut Dict,
    face: &EmbeddedFace,
    hebrew: bool,
    glyphs: Vec<Type3Glyph>,
    per_font: usize,
) -> Type3Fallback {
    let capacity = per_font.clamp(1, MAX_TYPE3_GLYPHS);
    let mut output = Type3Fallback {
        family: face.family,
        widths: Vec::with_capacity(glyphs.len()),
        codes: HashMap::with_capacity(glyphs.len()),
        names: Vec::with_capacity(glyphs.len().div_ceil(capacity)),
    };
    let mut pending = Vec::with_capacity(capacity);
    let count = glyphs.len();
    for (i, g) in glyphs.into_iter().enumerate() {
        output.widths.push((g.ch, g.width));
        output.codes.insert(g.ch, (i / capacity, g.code));
        pending.push(g);
        if pending.len() == capacity || i + 1 == count {
            output.names.push(add_type3_font(doc, fonts, face, hebrew, std::mem::take(&mut pending)));
        }
    }
    output
}
pub(super) fn type3_encode(font: &Type3Fallback, text: &str) -> Option<Vec<Type3Run>> {
    let mut output: Vec<Type3Run> = vec![];
    let mut current = None;
    for c in text.chars() {
        let &(index, code) = font.codes.get(&c)?;
        let special = is_variation_selector(c);
        if !special
            && current == Some(index)
            && let Some(last) = output.last_mut()
        {
            last.bytes.push(code);
            continue;
        }
        let name = font.names.get(index)?.clone();
        output.push(Type3Run { name, bytes: vec![code], spacing: special.then_some(0.) });
        current = (!special).then_some(index);
    }
    Some(output)
}
pub(super) fn source_fallback_runs<'a>(mut text: &'a str, chars: Option<&'a HashSet<char>>) -> impl Iterator<Item = (bool, &'a str)> + 'a {
    let supports = move |c: char| chars.is_some_and(|s| s.contains(&c));
    std::iter::from_fn(move || {
        let mut iter = text.chars();
        let own = supports(iter.next()?);
        let count = text.len() - iter.as_str().len();
        let stop = iter.as_str().find(|c| supports(c) != own).map_or(text.len(), |n| n + count);
        let (run, next) = text.split_at(stop);
        text = next;
        Some((own, run))
    })
}
fn program(doc: &Document, d: &Dict, base: &str) -> Option<Vec<u8>> {
    if strip_subset_tag(base) != base {
        return None;
    }
    let data = baya_pdf_fonts::pdf::embedded_sfnt(doc, d)?;
    baya_pdf_fonts::embedding::validate(&data).ok()?;
    Some(data)
}
pub(crate) fn source_program(doc: &Document, fonts: &Dict, name: &str) -> Option<Vec<u8>> {
    let dict = doc.dict(fonts.get(name.as_bytes())?)?;
    program(doc, &dict, &Metrics::from_dict(doc, &dict).base_font)
}
pub(super) fn source_program_completes(doc: &Document, fonts: &Dict, line: &TextLine, text: &str) -> bool {
    let Some(d) = fonts.get(line.font.as_bytes()).and_then(|obj| doc.dict(obj)) else { return false };
    let metrics = Metrics::from_dict(doc, &d);
    let mut checked = HashSet::new();
    let mut absent = String::new();
    for c in text.chars().filter(|c| !c.is_whitespace() && checked.insert(*c)) {
        if metrics.encode(c.encode_utf8(&mut [0; 4])).is_none() {
            absent.push(c)
        }
    }
    !absent.is_empty() && program(doc, &d, &metrics.base_font).is_some_and(|bytes| baya_pdf_fonts::embedding::covers(&bytes, &absent))
}
pub(crate) fn source_encodes(m: &Metrics, text: &str) -> bool {
    for s in text.split(' ') {
        if m.encode(s).is_none() {
            return false;
        }
    }
    true
}
#[cfg(test)]
thread_local! {
    /// How often [`source_space`] ran on this thread, for the test that pins it out of per-character loops.
    pub(crate) static SOURCE_SPACE_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(crate) fn source_space(doc: &Document, fonts: &Dict, m: &Metrics) -> f64 {
    #[cfg(test)]
    SOURCE_SPACE_CALLS.with(|n| n.set(n.get().saturating_add(1)));
    fn measure(m: &Metrics) -> Option<f64> {
        let bytes = m.encode(" ")?;
        Some(m.codes(&bytes).into_iter().map(|(code, _)| m.width(code)).sum())
    }
    if let Some(x) = measure(m) {
        return x;
    }
    let family = m.base_font.rsplit('+').next();
    fonts
        .iter()
        .find_map(|(_, value)| {
            let other = Metrics::from_dict(doc, doc.resolve(value).as_dict()?);
            if other.base_font.rsplit('+').next() != family {
                return None;
            }
            measure(&other)
        })
        .unwrap_or(0.33)
}
fn advance(m: &Metrics, encoded: &[u8], size: f64, cs: f64, ws: f64) -> f64 {
    let mut length = 0.;
    for (code, width) in m.codes(encoded) {
        let extra = if ws != 0. && m.is_space(code, width) { ws } else { 0. };
        length += m.width(code) * size + cs + extra;
    }
    length
}
pub(crate) fn source_width(m: &Metrics, text: &str, size: f64, space: f64, cs: f64, ws: f64) -> f64 {
    if let Some(data) = m.encode(text) {
        return advance(m, &data, size, cs, ws);
    }
    let mut total = 0.;
    let mut gaps = 0;
    for (i, word) in text.split(' ').enumerate() {
        gaps = i;
        if let Some(data) = m.encode(word) {
            total += advance(m, &data, size, cs, 0.)
        }
    }
    total + (space * size + cs + ws) * gaps as f64
}
#[cfg(test)]
thread_local! {
    static SOURCE_CHARACTER_MEASUREMENTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
/// Returns the number of source-character measurements on this thread and resets the counter.
pub(crate) fn take_source_character_measurements() -> usize {
    SOURCE_CHARACTER_MEASUREMENTS.with(|count| count.replace(0))
}

pub(super) fn source_character_advance(m: &Metrics, ch: char, size: f64, cs: f64) -> Option<f64> {
    #[cfg(test)]
    SOURCE_CHARACTER_MEASUREMENTS.with(|n| n.set(n.get().saturating_add(1)));
    let encoded = m.encode(ch.encode_utf8(&mut [0; 4]))?;
    Some(advance(m, &encoded, size, cs, 0.))
}
pub(crate) fn source_show(m: &Metrics, text: &str, size: f64, space: f64, cs: f64, ws: f64) -> Result<Vec<Op>, EditError> {
    let show = |data| Op::new("Tj", vec![Object::String(PdfString::literal(data))]);
    if let Some(encoded) = m.encode(text) {
        return Ok(vec![show(encoded)]);
    }
    let shift = (space + (cs + ws) / size) * -1000.;
    if !shift.is_finite() {
        return Err(EditError::Invalid("the source font's space advance is invalid".into()));
    }
    let mut ops = vec![];
    let marked = text.bytes().any(|b| b != b' ');
    if marked {
        let logical = if m.visual_order { crate::bidi::to_logical(&crate::indic::to_logical(text)) } else { crate::bidi::to_logical(text) };
        let mut tags = Dict::new();
        tags.set(b"ActualText".to_vec(), Object::String(PdfString::text(&logical)));
        ops.push(Op::new("BDC", vec![Object::name("Span"), Object::Dict(tags)]))
    }
    for (i, s) in text.split(' ').enumerate() {
        if i != 0 {
            ops.push(Op::new("TJ", vec![Object::Array(vec![craft_pdf::cos::content::num(shift)])]))
        }
        if !s.is_empty() {
            let encoded = m.encode(s).ok_or_else(|| EditError::Invalid("the source font cannot show the replacement text".into()))?;
            ops.push(show(encoded))
        }
    }
    if marked {
        ops.push(Op::new("EMC", vec![]))
    }
    Ok(ops)
}
pub(super) fn source_runs(m: &Metrics, text: &str) -> Vec<(bool, String)> {
    let mut runs = vec![];
    let mut current = None;
    let mut start = 0;
    let mut byte = 0;
    for word in text.split(' ') {
        if !word.is_empty() {
            let source = m.encode(word).is_some();
            if let Some(prev) = current
                && source != prev
            {
                let end = byte - 1;
                runs.push((prev, text[start..end].into()));
                start = end
            }
            current = Some(source)
        }
        byte += word.len() + 1
    }
    if let Some(own) = current {
        runs.push((own, text[start..].into()))
    }
    runs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variation_selectors_show_an_empty_glyph_at_zero_spacing() {
        assert!(is_variation_selector('\u{FE0F}'));
        assert!(!is_variation_selector('\u{27A1}'));
        let fallback = Type3Fallback {
            family: "Inter",
            names: vec!["PCLat".into()],
            widths: vec![('1', 0.556), ('\u{FE0F}', 0.0)],
            codes: [('1', (0, 1)), ('\u{FE0F}', (0, 2))].into_iter().collect(),
        };
        let runs = type3_encode(&fallback, "1\u{FE0F}").expect("the selector after a drawn base is kept, not an error");
        assert_eq!(runs.len(), 2, "the selector forms its own run");
        assert_eq!(runs[0], Type3Run { name: "PCLat".into(), bytes: vec![1], spacing: None });
        assert_eq!(runs[1], Type3Run { name: "PCLat".into(), bytes: vec![2], spacing: Some(0.0) }, "the selector draws at spacing zero");
        let runs = type3_encode(&fallback, "\u{FE0F}").expect("a lone selector keeps its empty glyph rather than failing");
        assert_eq!(runs, vec![Type3Run { name: "PCLat".into(), bytes: vec![2], spacing: Some(0.0) }]);
    }
}
