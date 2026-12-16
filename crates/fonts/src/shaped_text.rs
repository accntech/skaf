//! Write shaped text as Type 3 PDF glyphs with a lossless Unicode map.

use std::{
    collections::{
        HashMap,
        hash_map::{Entry, RandomState},
    },
    hash::{BuildHasher, Hash, Hasher},
    io::Write,
    ops::Range,
};

use craft_pdf::cos::{Dict, Document, ObjRef, Object, PdfString, Stream};

use crate::{GlyphError, GlyphOutline, ShapedCluster, ShapedScript, latin_has, literal, shape_latin, shape_thai, shaped_glyph};

pub const GLYPHS_PER_FONT: usize = 240;

pub fn is_thai(c: char) -> bool {
    ('\u{0e00}'..='\u{0e7f}').contains(&c)
}

pub fn joins_previous(c: char) -> bool {
    matches!(c, '\u{0e31}' | '\u{0e33}'..='\u{0e3a}' | '\u{0e47}'..='\u{0e4e}')
}

pub fn thai_message(error: GlyphError, text: &str) -> String {
    match error {
        GlyphError::Missing => format!("the Thai font can't show \"{text}\""),
        GlyphError::TooComplex => "the Thai glyphs are too complex; use shorter text".into(),
        GlyphError::NoFont => concat!(
            "Thai text needs a Thai font, and this build has none; rebuild with CRAFT_FONTS_DIR ",
            "pointing to a craft-fonts checkout with a Thai face"
        )
        .into(),
    }
}

pub fn latin_fallback(c: char) -> bool {
    if is_thai(c) || matches!(c, '\r' | '\n') || crate::win_ansi_encodable(c) {
        return false;
    }
    latin_has(c)
}

pub fn latin_message(error: GlyphError, text: &str) -> String {
    if error == GlyphError::TooComplex {
        format!("the bundled Inter face's glyphs for \"{text}\" are too complex")
    } else {
        format!("the bundled Inter face can't show \"{text}\"")
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Piece {
    Latin(String),
    Shaped(Vec<ShapedCluster>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Run {
    Standard,
    Thai,
    Inter,
}

fn classify(ch: char, thai: bool, inter: bool) -> Run {
    if thai && is_thai(ch) {
        Run::Thai
    } else if inter && latin_fallback(ch) {
        Run::Inter
    } else {
        Run::Standard
    }
}

fn push_span(spans: &mut Vec<(Run, Range<usize>)>, kind: Run, range: Range<usize>) {
    if range.is_empty() {
        return;
    }
    if let Some((prior, extent)) = spans.last_mut()
        && *prior == kind
        && extent.end == range.start
    {
        extent.end = range.end;
    } else {
        spans.push((kind, range));
    }
}

/// Partition in UTF-8 byte space so shaped segments can borrow the original
/// line and a combining mark can extend its run back to the preceding letter.
pub fn fallback_pieces(line: &str, thai: bool, latin: bool) -> Result<Vec<Piece>, GlyphError> {
    let mut spans: Vec<(Run, Range<usize>)> = Vec::new();
    let mut previous: Option<(usize, char, Run)> = None;
    for (start, ch) in line.char_indices() {
        let kind = classify(ch, thai, latin);
        let mut from = start;
        if kind == Run::Inter
            && matches!(ch, '\u{0300}'..='\u{036f}')
            && let Some((offset, base, Run::Standard)) = previous
            && !matches!(base, '\r' | '\n')
            && latin_has(base)
        {
            if let Some((_, range)) = spans.last_mut() {
                range.end = offset;
                if range.start == range.end {
                    spans.pop();
                }
            }
            from = offset;
        }
        push_span(&mut spans, kind, from..start + ch.len_utf8());
        previous = Some((start, ch, kind));
    }
    spans
        .into_iter()
        .map(|(kind, span)| {
            let input = &line[span];
            match kind {
                Run::Standard => Ok(Piece::Latin(input.into())),
                Run::Thai => shape_thai(input).map(Piece::Shaped),
                Run::Inter => shape_latin(input).map(Piece::Shaped),
            }
        })
        .collect()
}

pub fn fallback_width(text: &str, size: f64, thai: bool, latin: bool, measure: impl Fn(&str, f64) -> f64) -> f64 {
    if text.chars().all(|ch| classify(ch, thai, latin) == Run::Standard) {
        return measure(text, size);
    }
    fallback_pieces(text, thai, latin).map_or_else(|_| measure(text, size), |pieces| pieces_width(&pieces, size, 0.0, &measure))
}

pub fn thai_pieces(line: &str) -> Result<Vec<Piece>, GlyphError> {
    fallback_pieces(line, true, false)
}

pub fn thai_width(text: &str, size: f64, measure: impl Fn(&str, f64) -> f64) -> f64 {
    fallback_width(text, size, true, false, measure)
}

pub fn pieces_width(pieces: &[Piece], size: f64, spacing: f64, measure: impl Fn(&str, f64) -> f64) -> f64 {
    let mut width = 0.0;
    for piece in pieces {
        width += match piece {
            Piece::Latin(text) => measure(text, size),
            Piece::Shaped(run) => run.iter().map(|item| item.advance * size + spacing).sum(),
        };
    }
    width
}

pub fn clusters<'a>(lines: impl IntoIterator<Item = &'a [Piece]>) -> impl Iterator<Item = &'a ShapedCluster> {
    lines.into_iter().flatten().filter_map(|piece| if let Piece::Shaped(run) = piece { Some(run.as_slice()) } else { None }).flatten()
}

fn fingerprint(state: &RandomState, cluster: &ShapedCluster) -> u64 {
    let mut hash = state.build_hasher();
    cluster.script.hash(&mut hash);
    cluster.text.hash(&mut hash);
    cluster.advance.to_bits().hash(&mut hash);
    for &(id, [x, y]) in &cluster.glyphs {
        (id, x.to_bits(), y.to_bits()).hash(&mut hash);
    }
    hash.finish()
}

fn identical(a: &ShapedCluster, b: &ShapedCluster) -> bool {
    a.script == b.script
        && a.text == b.text
        && a.advance.to_bits() == b.advance.to_bits()
        && a.glyphs.len() == b.glyphs.len()
        && a.glyphs.iter().zip(&b.glyphs).all(|(&(a, [ax, ay]), &(b, [bx, by]))| (a, ax.to_bits(), ay.to_bits()) == (b, bx.to_bits(), by.to_bits()))
}

#[derive(Default)]
pub struct ShapedFonts {
    seed: RandomState,
    table: HashMap<u64, Vec<usize>>,
    unique: Vec<ShapedCluster>,
    resources: Vec<String>,
}

impl ShapedFonts {
    pub fn new<'a>(
        clusters: impl IntoIterator<Item = &'a ShapedCluster>,
        outline: impl Fn(ShapedScript, u32) -> Result<GlyphOutline, GlyphError>,
        taken: &Dict,
        fonts: &mut Dict,
        prefix: &str,
        store: &mut dyn FnMut(Object) -> Object,
    ) -> Result<Self, (GlyphError, &'a ShapedCluster)> {
        let mut inventory = Self::default();
        let mut outlines = HashMap::new();
        let mut operations = 0usize;
        for cluster in clusters {
            let stamp = fingerprint(&inventory.seed, cluster);
            let bucket = inventory.table.entry(stamp).or_default();
            if bucket.iter().any(|&index| identical(&inventory.unique[index], cluster)) {
                continue;
            }
            if !cluster.advance.is_finite() || inventory.unique.len() == super::shaping::MAX_ROW_GLYPHS {
                return Err((GlyphError::TooComplex, cluster));
            }

            // Read every glyph before publishing resources. Count every use in
            // the output, including outlines already present in the cache.
            for &(id, delta) in &cluster.glyphs {
                if delta.iter().any(|coordinate| !coordinate.is_finite()) {
                    return Err((GlyphError::Missing, cluster));
                }
                let ink: &GlyphOutline = match outlines.entry((cluster.script, id)) {
                    Entry::Occupied(slot) => slot.into_mut(),
                    Entry::Vacant(slot) => slot.insert(outline(cluster.script, id).map_err(|error| (error, cluster))?),
                };
                let points = ink.contours.iter().map(Vec::len).sum::<usize>();
                operations = operations.saturating_add(points).saturating_add(1);
                if operations > 4_000_000 {
                    return Err((GlyphError::TooComplex, cluster));
                }
            }
            bucket.push(inventory.unique.len());
            inventory.unique.push(cluster.clone());
        }

        for (batch, glyphs) in inventory.unique.chunks(GLYPHS_PER_FONT).enumerate() {
            let selected: Vec<_> = glyphs.iter().collect();
            let definition = type3_font(&selected, &outlines, store);
            let resource = store(Object::Dict(definition));
            let label = format!("{prefix}{}", resource.as_ref().map_or(batch + 1, |id| id.num as usize));
            let mut name = label.clone();
            let mut disambiguation = 0;
            while taken.contains(name.as_bytes()) || fonts.contains(name.as_bytes()) {
                disambiguation += 1;
                name = format!("{label}_{disambiguation}");
            }
            fonts.set(name.as_bytes().to_vec(), resource);
            inventory.resources.push(name);
        }
        Ok(inventory)
    }

    fn entry(&self, cluster: &ShapedCluster) -> Option<(usize, u8, &str)> {
        let hash = fingerprint(&self.seed, cluster);
        let &index = self.table.get(&hash)?.iter().find(|&&i| identical(&self.unique[i], cluster))?;
        let (slot, code) = (index / GLYPHS_PER_FONT, (index % GLYPHS_PER_FONT + 1) as u8);
        Some((slot, code, self.resources.get(slot)?.as_str()))
    }

    pub fn code(&self, cluster: &ShapedCluster) -> Option<(&str, u8)> {
        self.entry(cluster).map(|(_, byte, name)| (name, byte))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn show(
        &self,
        output: &mut Vec<u8>,
        clusters: &[ShapedCluster],
        mut pen: f64,
        y: f64,
        size: f64,
        spacing: f64,
        word_spacing: f64,
        current: &mut Option<usize>,
    ) -> f64 {
        let mut rendered_y = None;
        for cluster in clusters {
            let Some((font, value, name)) = self.entry(cluster) else { continue };
            if *current != Some(font) {
                text_font(output, name, size);
                *current = Some(font);
            }
            let baseline = rendered_y.get_or_insert_with(|| n(y));
            let _ = write!(output, "1 0 0 1 {} {baseline} Tm ", n(pen));
            output.extend(literal(&[value]));
            output.extend_from_slice(b" Tj\n");
            pen += cluster.advance * size + spacing + if cluster.text == " " { word_spacing } else { 0.0 };
        }
        pen
    }

    #[allow(clippy::too_many_arguments)]
    pub fn show_line(
        &self,
        output: &mut Vec<u8>,
        pieces: &[Piece],
        mut x: f64,
        y: f64,
        size: f64,
        standard: &str,
        encode: impl Fn(&str) -> Vec<u8>,
        measure: impl Fn(&str) -> f64,
        current: &mut Option<usize>,
    ) {
        for item in pieces {
            match item {
                Piece::Shaped(run) => x = self.show(output, run, x, y, size, 0.0, 0.0, current),
                Piece::Latin(text) => {
                    if current.take().is_some() {
                        text_font(output, standard, size);
                    }
                    let _ = write!(output, "1 0 0 1 {} {} Tm ", n(x), n(y));
                    output.extend(literal(&encode(text)));
                    output.extend_from_slice(b" Tj\n");
                    x += measure(text);
                }
            }
        }
    }
}

fn text_font(output: &mut Vec<u8>, name: &str, size: f64) {
    let _ = write!(output, "/{name} {} Tf ", n(size));
}

fn plain(line: &str) -> Vec<Piece> {
    vec![Piece::Latin(line.to_owned())]
}

pub fn appearance_lines(lines: &[String], fonts: &mut Dict) -> (Vec<Vec<Piece>>, ShapedFonts) {
    fallback_appearance_lines(lines, true, false, fonts)
}

pub fn fallback_appearance_lines(lines: &[String], thai: bool, latin: bool, fonts: &mut Dict) -> (Vec<Vec<Piece>>, ShapedFonts) {
    let pieces: Vec<_> = lines
        .iter()
        .map(|line| match line.is_empty() {
            true => plain(line),
            false => fallback_pieces(line, thai, latin).unwrap_or_else(|_| plain(line)),
        })
        .collect();
    let result = ShapedFonts::new(
        clusters(pieces.iter().map(Vec::as_slice)),
        shaped_glyph,
        &Dict::new(),
        fonts,
        if thai { "PCTh" } else { "PCLa" },
        &mut |item| item,
    );
    match result {
        Ok(resources) => (pieces, resources),
        Err(_) => (lines.iter().map(|line| plain(line)).collect(), ShapedFonts::default()),
    }
}

pub fn thai_reach(line: &str) -> Option<[f64; 2]> {
    let pieces = thai_pieces(line).ok()?;
    let mut cache = HashMap::new();
    let mut limits: Option<[f64; 2]> = None;
    for cluster in clusters([pieces.as_slice()]) {
        for &(id, [_, vertical]) in &cluster.glyphs {
            let ink = match cache.entry((cluster.script, id)) {
                Entry::Occupied(slot) => slot.into_mut(),
                Entry::Vacant(slot) => slot.insert(shaped_glyph(cluster.script, id).ok()?),
            };
            if !ink.contours.is_empty() {
                let [_, bottom, _, top] = ink.bbox;
                let [first, last] = limits.get_or_insert([bottom + vertical, top + vertical]);
                *first = first.min(bottom + vertical);
                *last = last.max(top + vertical);
            }
        }
    }
    limits
}

pub fn first_undrawable(input: &str) -> Option<char> {
    input.split(['\r', '\n']).find_map(first_undrawable_in_line)
}

pub fn first_undrawable_in_line(line: &str) -> Option<char> {
    let supported = !line.chars().any(is_thai) || thai_pieces(line).is_ok();
    line.chars().find(|&ch| if is_thai(ch) { !supported } else { !crate::win_ansi_encodable(ch) })
}

pub fn thai_refusal(input: &str) -> Option<String> {
    input.split(['\r', '\n']).find_map(
        |line| {
            if line.chars().any(is_thai) { thai_pieces(line).err().map(|error| thai_message(error, line)) } else { None }
        },
    )
}

pub fn add_type3_font(doc: &mut Document, run: &[&ShapedCluster], outlines: &HashMap<(ShapedScript, u32), GlyphOutline>) -> ObjRef {
    let font = type3_font(run, outlines, &mut |object| Object::Ref(doc.add(object)));
    doc.add(font)
}

fn union(outer: &mut [f64; 4], bounds: [f64; 4]) {
    for axis in 0..2 {
        outer[axis] = outer[axis].min(bounds[axis]);
        outer[axis + 2] = outer[axis + 2].max(bounds[axis + 2]);
    }
}

fn char_proc(cluster: &ShapedCluster, outlines: &HashMap<(ShapedScript, u32), GlyphOutline>) -> ([f64; 4], Vec<u8>) {
    let mut bounds = None;
    for &(id, [dx, dy]) in &cluster.glyphs {
        if let Some(outline) = outlines.get(&(cluster.script, id)).filter(|outline| !outline.contours.is_empty()) {
            let [l, b, r, t] = outline.bbox;
            let ink = [l + dx, b + dy, r + dx, t + dy];
            union(bounds.get_or_insert(ink), ink);
        }
    }
    let bounds = bounds.map_or([0.0; 4], |[l, b, r, t]| [(1000.0 * l).floor(), (1000.0 * b).floor(), (1000.0 * r).ceil(), (1000.0 * t).ceil()]);
    let [left, bottom, right, top] = bounds;
    let mut output = Vec::new();
    let _ = writeln!(output, "{} 0 {} {} {} {} d1", n(cluster.advance * 1000.0), n(left), n(bottom), n(right), n(top));
    let mut any = false;
    for &(id, [dx, dy]) in &cluster.glyphs {
        let Some(outline) = outlines.get(&(cluster.script, id)) else { continue };
        for contour in &outline.contours {
            let mut symbol = "m";
            for &[x, y] in contour {
                let _ = writeln!(output, "{} {} {symbol}", n((x + dx) * 1000.0), n((y + dy) * 1000.0));
                symbol = "l";
            }
            output.extend_from_slice(b"h\n");
            any = true;
        }
    }
    if any {
        output.extend_from_slice(b"f\n");
    }
    (bounds, output)
}

fn unicode_cmap(run: &[&ShapedCluster]) -> Stream {
    let mut bytes =
        b"/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CMapType 2 def\n1 begincodespacerange\n<01> <FF>\nendcodespacerange\n"
            .to_vec();
    let mappings: Vec<_> = run.iter().enumerate().filter(|(_, cluster)| !cluster.text.is_empty()).collect();
    for block in mappings.chunks(100) {
        let _ = writeln!(bytes, "{} beginbfchar", block.len());
        for &(index, cluster) in block {
            let _ = write!(bytes, "<{:02X}> <", index + 1);
            for unit in cluster.text.encode_utf16() {
                let _ = write!(bytes, "{unit:04X}");
            }
            bytes.extend_from_slice(b">\n");
        }
        bytes.extend_from_slice(b"endbfchar\n");
    }
    bytes.extend_from_slice(b"endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
    Stream::flate(Dict::new(), &bytes)
}

fn type3_font(run: &[&ShapedCluster], outlines: &HashMap<(ShapedScript, u32), GlyphOutline>, store: &mut dyn FnMut(Object) -> Object) -> Dict {
    let mut procedures = Dict::new();
    let mut names = vec![Object::Int(1)];
    let mut widths = Vec::with_capacity(run.len());
    let mut bounds = [0.0; 4];
    for (index, cluster) in run.iter().enumerate() {
        let glyph = format!("g{:02X}", index + 1);
        let (bbox, raw) = char_proc(cluster, outlines);
        union(&mut bounds, bbox);
        procedures.set(glyph.as_bytes().to_vec(), store(Object::Stream(Stream::flate(Dict::new(), &raw))));
        names.push(Object::name(&glyph));
        widths.push(Object::Real((1000.0 * cluster.advance).round()));
    }
    let unicode = store(Object::Stream(unicode_cmap(run)));
    let family = match run.split_first() {
        Some((first, rest)) if rest.iter().all(|glyph| glyph.script == first.script) => first.script.font().map_or_else(
            || match first.script {
                ShapedScript::Arabic => "Arabic",
                ShapedScript::Hebrew => "Hebrew",
                ShapedScript::Thai => "Thai",
                ShapedScript::Latin => "Inter",
            },
            |face| face.family,
        ),
        _ => "Baya PDF Shaped Text",
    };
    let descriptor = [
        (b"Type".to_vec(), Object::name("FontDescriptor")),
        (b"FontName".to_vec(), Object::name(&family.replace(' ', ""))),
        (b"FontFamily".to_vec(), Object::String(PdfString::literal(family.as_bytes().to_vec()))),
        (b"Flags".to_vec(), Object::Int(4)),
        (b"ItalicAngle".to_vec(), Object::Int(0)),
    ]
    .into_iter()
    .collect();
    let encoding = [(b"Type".to_vec(), Object::name("Encoding")), (b"Differences".to_vec(), Object::Array(names))].into_iter().collect();
    [
        (b"Type".to_vec(), Object::name("Font")),
        (b"Subtype".to_vec(), Object::name("Type3")),
        (b"FontDescriptor".to_vec(), store(Object::Dict(descriptor))),
        (b"FontBBox".to_vec(), Object::Array(bounds.into_iter().map(Object::Real).collect())),
        (b"FontMatrix".to_vec(), Object::Array([Object::Real(0.001), 0.into(), 0.into(), Object::Real(0.001), 0.into(), 0.into()].into())),
        (b"FirstChar".to_vec(), Object::Int(1)),
        (b"LastChar".to_vec(), Object::Int(run.len() as i64)),
        (b"Widths".to_vec(), Object::Array(widths)),
        (b"Encoding".to_vec(), Object::Dict(encoding)),
        (b"CharProcs".to_vec(), Object::Dict(procedures)),
        (b"ToUnicode".to_vec(), unicode),
    ]
    .into_iter()
    .collect()
}

pub fn store_streams(doc: &mut Document, dict: &mut Dict) {
    fn lift(doc: &mut Document, value: &mut Object, depth: usize) {
        if depth > 8 {
            return;
        }
        match value {
            Object::Array(values) => {
                for item in values {
                    lift(doc, item, depth + 1);
                }
            }
            Object::Dict(child) => rewrite(doc, child, depth + 1),
            Object::Stream(stream) => {
                rewrite(doc, &mut stream.dict, depth + 1);
                let object = std::mem::replace(value, Object::Null);
                *value = Object::Ref(doc.add(object));
            }
            _ => {}
        }
    }
    fn rewrite(doc: &mut Document, dict: &mut Dict, depth: usize) {
        let names: Vec<_> = dict
            .iter()
            .filter_map(|(name, value)| match value {
                Object::Array(_) | Object::Dict(_) | Object::Stream(_) => Some(name.clone()),
                _ => None,
            })
            .collect();
        for name in names {
            if let Some(value) = dict.get_mut(&name) {
                lift(doc, value, depth);
            }
        }
    }
    rewrite(doc, dict, 0);
}

fn n(value: f64) -> String {
    if value.abs() < 0.0005 {
        return String::from("0");
    }
    let mut fixed = format!("{value:.3}");
    fixed.truncate(fixed.trim_end_matches('0').trim_end_matches('.').len());
    fixed
}
#[cfg(test)]
mod tests {
    use super::*;

    fn boxed(width: f64) -> GlyphOutline {
        GlyphOutline { contours: vec![vec![[0.0, -0.4], [width, -0.4], [width, 1.1], [0.0, 1.1]]], width, bbox: [0.0, -0.4, width, 1.1] }
    }

    fn cluster(text: &str, id: u32) -> ShapedCluster {
        ShapedCluster { script: ShapedScript::Thai, glyphs: vec![(id, [0.0, 0.0])], advance: 0.5, text: text.into() }
    }

    #[test]
    fn appearance_fonts_keep_their_streams_until_stored_then_refer_to_them() {
        let clusters = [cluster("น้ำ", 1), cluster("ก", 2), cluster("น้ำ", 1)];
        let mut fonts = Dict::new();
        let made = ShapedFonts::new(&clusters, |_, _| Ok(boxed(0.5)), &Dict::new(), &mut fonts, "PCTh", &mut |o| o).unwrap();
        assert_eq!(made.code(&clusters[0]), Some(("PCTh1", 1)));
        assert_eq!(made.code(&clusters[1]), Some(("PCTh1", 2)), "a repeated cluster is one glyph");
        let mut line = Vec::new();
        let pieces = [Piece::Latin("a".into()), Piece::Shaped(clusters[..1].to_vec()), Piece::Latin("b".into())];
        made.show_line(&mut line, &pieces, 0.0, 0.0, 10.0, "Helv", |s| s.as_bytes().to_vec(), |_| 1.0, &mut None);
        let shown = String::from_utf8_lossy(&line).into_owned();
        assert_eq!(shown, "1 0 0 1 0 0 Tm (a) Tj\n/PCTh1 10 Tf 1 0 0 1 1 0 Tm (\u{1}) Tj\n/Helv 10 Tf 1 0 0 1 6 0 Tm (b) Tj\n");
        let mut out = Vec::new();
        let mut current = None;
        let pen = made.show(&mut out, &clusters, 10.0, 20.0, 10.0, 0.0, 0.0, &mut current);
        assert_eq!(pen, 25.0);
        assert_eq!(String::from_utf8_lossy(&out).matches(" Tf").count(), 1, "one font selection for one font");
        let mut doc = Document::new_empty();
        let mut res = Dict::new();
        res.set(b"Font".to_vec(), Object::Dict(fonts));
        store_streams(&mut doc, &mut res);
        let font = res.get(b"Font").and_then(Object::as_dict).and_then(|f| f.get(b"PCTh1")).and_then(Object::as_dict).unwrap();
        assert!(matches!(font.get(b"ToUnicode"), Some(Object::Ref(_))));
        let procs = font.get(b"CharProcs").and_then(Object::as_dict).unwrap();
        assert!(procs.iter().count() == 2 && procs.iter().all(|(_, v)| matches!(v, Object::Ref(_))));
    }

    #[test]
    fn a_missing_glyph_names_its_cluster_and_writes_nothing() {
        let clusters = [cluster("ก", 2)];
        let mut fonts = Dict::new();
        let mut stored = 0;
        let made = ShapedFonts::new(&clusters, |_, _| Err(GlyphError::Missing), &Dict::new(), &mut fonts, "PCTh", &mut |o| {
            stored += 1;
            o
        });
        assert!(matches!(made, Err((GlyphError::Missing, c)) if c.text == "ก"));
        assert_eq!((stored, fonts.iter().count()), (0, 0));
    }

    /// #6822: Greek, and the Latin and Cyrillic letters WinAnsiEncoding lacks, are shaped with the
    /// bundled Inter face, which every build has; what WinAnsi holds stays the standard font's.
    #[test]
    fn letters_the_standard_fonts_lack_are_shaped_with_the_bundled_face() {
        assert!(latin_fallback('Γ') && latin_fallback('ř') && latin_fallback('ж'));
        assert!(!latin_fallback('é') && !latin_fallback('a') && !latin_fallback('\n') && !latin_fallback('北') && !latin_fallback('ก'));
        // Text WinAnsi holds is one piece for the standard font, measured by it.
        assert_eq!(fallback_pieces("Café (±)", false, true).unwrap(), [Piece::Latin("Café (±)".into())]);
        assert_eq!(fallback_width("Café", 10.0, false, true, |s, size| s.chars().count() as f64 * size), 40.0);
        // Greek words, with the standard font's space between them.
        let pieces = fallback_pieces("Γειά σου", false, true).unwrap();
        assert!(
            matches!(&pieces[..], [Piece::Shaped(a), Piece::Latin(sp), Piece::Shaped(b)] if sp == " " && a.len() == 4 && b.len() == 3),
            "{pieces:?}"
        );
        let text: String = clusters([pieces.as_slice()]).map(|c| c.text.as_str()).collect();
        assert_eq!(text, "Γειάσου", "each character copies once");
        assert!(clusters([pieces.as_slice()]).all(|c| c.script == ShapedScript::Latin && c.advance > 0.0));
        assert!(fallback_width("Γειά", 10.0, false, true, |_, _| 0.0) > 0.0);
        // Mixed: the Latin stays the standard font's.
        let mixed = fallback_pieces("Name: Γειά ok", false, true).unwrap();
        assert!(matches!(&mixed[..], [Piece::Latin(a), Piece::Shaped(_), Piece::Latin(b)] if a == "Name: " && b == " ok"), "{mixed:?}");
        // A combining accent the standard font lacks takes its letter with it.
        let accent = fallback_pieces("Cafe\u{301}!", false, true).unwrap();
        assert!(
            matches!(&accent[..], [Piece::Latin(a), Piece::Shaped(c), Piece::Latin(b)] if a == "Caf" && b == "!" && c.iter().map(|c| c.text.as_str()).collect::<String>() == "e\u{301}"),
            "{accent:?}"
        );
        // Without `latin`, nothing changes.
        assert_eq!(fallback_pieces("Γειά", false, false).unwrap(), [Piece::Latin("Γειά".into())]);
        // The fonts are built under PCLa names, and a character no face here has stays `?`.
        let mut fonts = Dict::new();
        let (lines, shaped) = fallback_appearance_lines(&["Γειά 北".to_string()], false, true, &mut fonts);
        assert!(fonts.iter().any(|(k, _)| k.starts_with(b"PCLa")));
        assert!(matches!(&lines[0][..], [Piece::Shaped(c), Piece::Latin(rest)] if shaped.code(&c[0]).is_some() && rest == " 北"), "{lines:?}");
        assert_eq!(first_undrawable_in_line(" 北"), Some('北'));
    }

    #[test]
    fn thai_runs_are_shaped_and_the_rest_left_to_the_standard_font() {
        assert_eq!(thai_pieces("Hello").unwrap(), [Piece::Latin("Hello".into())]);
        assert!(joins_previous('\u{0E49}') && joins_previous('\u{0E33}') && !joins_previous('ก') && !joins_previous('a'));
        assert_eq!((first_undrawable("Café\nпривет"), thai_refusal("Café"), thai_reach("Hg")), (Some('п'), None, None));
        if crate::document_thai_font().is_none() {
            assert_eq!(thai_pieces("น้ำ 1"), Err(GlyphError::NoFont));
            assert!(thai_message(GlyphError::NoFont, "").contains("this build has none"));
            assert_eq!(thai_width("น้ำ", 10.0, |s, size| s.chars().count() as f64 * size), 30.0, "measured by the standard font");
            assert_eq!(first_undrawable("ok\nชื่อ น้ำ"), Some('ช'));
            assert!(thai_refusal("ok\nน้ำ").is_some_and(|m| m.contains("CRAFT_FONTS_DIR")));
            return;
        }
        assert_eq!((first_undrawable("ชื่อ: น้ำ\nOK"), thai_refusal("ชื่อ: น้ำ")), (None, None));
        assert_eq!(first_undrawable("น้ำ ☃"), Some('☃'));
        // Stacked marks reach above the em box's 0.9, a descender below its 0.3.
        let [_, top] = thai_reach("น้ำ").unwrap();
        let [bottom, _] = thai_reach("ฎู").unwrap();
        assert!(top > 0.95 && bottom < -0.35, "{top} {bottom}");
        let pieces = thai_pieces("ชื่อ: บุญฤทธิ์ 12").unwrap();
        assert!(matches!(&pieces[..], [Piece::Shaped(_), Piece::Latin(a), Piece::Shaped(_), Piece::Latin(b)] if a == ": " && b == " 12"));
        let text: String = clusters([pieces.as_slice()]).map(|c| c.text.as_str()).collect();
        assert_eq!(text, "ชื่อบุญฤทธิ์");
        assert!(thai_width("น้ำ", 10.0, |_, _| 0.0) > 0.0);
    }
}
