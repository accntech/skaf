//! Recover visible text evidence in a single pass over each text object.
use crate::{TextBlock, heading_levels};
use baya_pdf_fonts::pdf::Metrics;
use craft_pdf::cos::{
    Dict, Document, ObjRef, Object,
    content::{Matrix, Op},
};
#[cfg(test)]
use heading_levels::MAX_CHARS;
use std::{collections::HashMap, rc::Rc};
pub(crate) const MAX_KEPT_CHARS: usize = 256;
pub(crate) const HEADING_SIZE_RATIO: f64 = 1.15;
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Evidence {
    pub size: f64,
    pub bold: bool,
    pub lines: usize,
    pub chars: usize,
    pub letters: bool,
    pub text: String,
    pub extent: Option<[f64; 4]>,
}
impl Evidence {
    fn block(&self) -> TextBlock {
        TextBlock { size: self.size, bold: self.bold, lines: self.lines, chars: self.chars, letters: self.letters }
    }
}
pub(crate) fn body_size<'a>(items: impl IntoIterator<Item = &'a Evidence>) -> Option<f64> {
    heading_levels::dominant(items.into_iter().map(Evidence::block)).map(|v| v.0)
}
pub(crate) fn roles(items: &[Evidence]) -> Vec<&'static str> {
    let names = ["P", "H1", "H2", "H3", "H4", "H5", "H6"];
    heading_levels::levels(items.iter().map(Evidence::block)).into_iter().map(|n| names[usize::from(n.unwrap_or(0))]).collect()
}
#[derive(Clone, Default)]
struct Face {
    metrics: Option<Rc<Metrics>>,
    vertical: bool,
}
#[derive(Default)]
pub(crate) struct Fonts {
    cache: HashMap<ObjRef, Face>,
    reads: usize,
}
impl Fonts {
    fn load(&mut self, doc: &Document, item: &Object) -> Face {
        let key = item.as_ref();
        if let Some(face) = key.and_then(|key| self.cache.get(&key)) {
            return face.clone();
        }
        if self.reads == 256 {
            return Face::default();
        }
        self.reads += 1;
        let value = doc.resolve(item);
        let Some(font) = value.as_dict() else { return Face::default() };
        let field = |key: &[u8]| font.get(key).map(|v| doc.resolve(v));
        let vertical = field(b"Subtype").is_some_and(|v| v.as_name() == Some(b"Type0"))
            && match field(b"Encoding").as_deref() {
                Some(Object::Name(name)) => name.ends_with(b"-V"),
                Some(Object::Stream(s)) => s.dict.int(b"WMode") == Some(1),
                _ => false,
            };
        let face = Face { metrics: Some(Rc::new(Metrics::from_dict(doc, font))), vertical };
        if let Some(key) = key {
            self.cache.insert(key, face.clone());
        }
        face
    }
}
#[derive(Default)]
struct Block {
    result: Evidence,
    styles: HashMap<i64, [usize; 2]>,
    moved: bool,
    copied: usize,
    uncertain: bool,
}
impl Block {
    fn append(&mut self, text: &str) {
        for c in text.chars().take(MAX_KEPT_CHARS - self.copied) {
            self.copied += 1;
            self.result.text.push(c);
        }
    }
    fn finish(mut self) -> Evidence {
        let Some((units, [total, bold])) = self.styles.into_iter().max_by_key(|&(k, t)| (t[0], k)) else { return Evidence::default() };
        self.result.size = units as f64 / 2.;
        self.result.bold = bold > total / 2;
        if self.uncertain {
            self.result.extent = None;
        }
        self.result
    }
    fn point(&mut self, x: f64, y: f64) {
        if !x.is_finite() || !y.is_finite() {
            self.uncertain = true;
            return;
        }
        let bbox = self.result.extent.get_or_insert([x, y, x, y]);
        bbox[0] = x.min(bbox[0]);
        bbox[1] = y.min(bbox[1]);
        bbox[2] = x.max(bbox[2]);
        bbox[3] = y.max(bbox[3]);
    }
    fn visible(&mut self, state: &Pen, font: &Metrics, bytes: &[u8], edges: [f64; 2]) {
        let text = font.decode(bytes);
        let n = text.chars().filter(|c| !c.is_whitespace()).count();
        if n == 0 {
            return;
        }
        if self.result.lines == 0 {
            self.result.lines = 1;
        } else if self.moved {
            self.result.lines += 1;
            self.append(" ");
        }
        self.moved = false;
        self.result.letters |= text.chars().any(char::is_alphabetic);
        let [a, b, c, d, e, f] = state.cursor.then(&state.ctm).0;
        let scale = state.size.abs() * c.hypot(d);
        if !(0. < scale && scale <= 1e6) {
            return;
        }
        self.append(&text);
        self.result.chars += n;
        let votes = self.styles.entry((scale * 2.).round() as i64).or_default();
        votes[0] += n;
        if font.bold {
            votes[1] += n;
        }
        for offset in edges {
            let along = offset * state.scale;
            for rise in [state.rise, state.rise + state.size] {
                self.point(e + a * along + c * rise, f + b * along + d * rise);
            }
        }
    }
}
#[derive(Clone)]
struct Pen {
    ctm: Matrix,
    cursor: Matrix,
    origin: Matrix,
    face: Face,
    size: f64,
    leading: f64,
    rise: f64,
    scale: f64,
    word: f64,
    tracking: f64,
    hidden: bool,
}
impl Pen {
    fn initial() -> Self {
        Self {
            ctm: Matrix::IDENTITY,
            cursor: Matrix::IDENTITY,
            origin: Matrix::IDENTITY,
            face: Face::default(),
            size: 0.,
            leading: 0.,
            rise: 0.,
            scale: 1.,
            word: 0.,
            tracking: 0.,
            hidden: false,
        }
    }
    fn shift(&mut self, x: f64) {
        self.cursor = Matrix::translate(x, 0.).then(&self.cursor);
    }
    fn draw(&mut self, item: &Object, block: &mut Block) {
        if let Some(kern) = item.as_f64() {
            self.shift(-kern * self.size * self.scale / 1000.);
            return;
        }
        let Object::String(s) = item else { return };
        let Some(font) = &self.face.metrics else {
            block.uncertain = true;
            return;
        };
        let mut low = 0f64;
        let mut high = 0f64;
        let mut x = 0f64;
        block.uncertain |= self.face.vertical;
        for (code, len) in font.codes(&s.bytes) {
            let end = x + font.width(code) * self.size;
            low = low.min(x).min(end);
            high = high.max(x).max(end);
            x = end + self.tracking;
            if font.is_space(code, len) {
                x += self.word;
            }
            if !self.hidden {
                block.uncertain |= !font.width_declared(code) || font.text_of(code).is_none();
            }
        }
        if !self.hidden {
            block.uncertain |= !x.is_finite();
            block.visible(self, font, &s.bytes, [x.min(low), x.max(high)]);
        }
        self.shift(x * self.scale);
    }
    fn move_to(&mut self, m: Matrix, changed: bool, block: &mut Block) {
        self.origin = m;
        self.cursor = m;
        block.moved |= changed && block.result.lines > 0;
    }
    fn apply(&mut self, op: &Op, block: &mut Block) {
        match op.op.as_slice() {
            b"cm" => {
                if let Some(parts) = op.nums() {
                    self.ctm = Matrix(parts).then(&self.ctm)
                }
            }
            b"BT" => self.move_to(Matrix::IDENTITY, false, block),
            b"TL" | b"Ts" | b"Tc" | b"Tw" | b"Tz" | b"Tr" => {
                let Some(n) = op.num(0) else { return };
                match op.op.as_slice() {
                    b"TL" => self.leading = n,
                    b"Ts" => self.rise = n,
                    b"Tc" => self.tracking = n,
                    b"Tw" => self.word = n,
                    b"Tz" => self.scale = n * 0.01,
                    _ => self.hidden = n == 3. || n == 7.,
                }
            }
            b"Tm" => {
                if let Some(parts) = op.nums::<6>() {
                    self.move_to(Matrix(parts), parts[5] != self.origin.0[5], block)
                }
            }
            b"Td" | b"TD" => {
                if let Some([x, y]) = op.nums() {
                    if op.op == b"TD" {
                        self.leading = -y;
                    }
                    self.move_to(Matrix::translate(x, y).then(&self.origin), y != 0., block);
                }
            }
            b"T*" | b"'" | b"\"" | b"Tj" => {
                if op.op != b"Tj" {
                    self.move_to(Matrix::translate(0., -self.leading).then(&self.origin), true, block);
                }
                if op.op == b"\""
                    && let Some([word, tracking]) = op.nums::<2>()
                {
                    self.word = word;
                    self.tracking = tracking;
                }
                if op.op != b"T*"
                    && let Some(item @ Object::String(_)) = op.operands.last()
                {
                    self.draw(item, block);
                }
            }
            b"TJ" => {
                if let Some(Object::Array(items)) = op.operands.first() {
                    for item in items {
                        self.draw(item, block);
                    }
                }
            }
            _ => (),
        }
    }
}
pub(crate) fn evidence(doc: &Document, fonts: &mut Fonts, resources: &Dict, ops: &[Op], spans: &[(usize, usize)]) -> Vec<Evidence> {
    let mut named = HashMap::<&[u8], Face>::new();
    let mut saved = Vec::new();
    let mut overflow = 0;
    let mut pen = Pen::initial();
    let mut results = Vec::with_capacity(spans.len());
    let mut pos = 0;
    for &(start, end) in spans {
        let mut block = Block::default();
        while pos <= end && pos < ops.len() {
            if pos == start {
                block = Block::default();
            }
            let op = &ops[pos];
            pos += 1;
            match op.op.as_slice() {
                b"q" if saved.len() == 64 => overflow += 1,
                b"q" => saved.push(pen.clone()),
                b"Q" if overflow != 0 => overflow -= 1,
                b"Q" => {
                    if let Some(prev) = saved.pop() {
                        pen = prev;
                    }
                }
                b"Tf" => {
                    if let Some(size) = op.num(1) {
                        pen.size = size;
                    }
                    pen.face = op
                        .name(0)
                        .map(|key| named.entry(key).or_insert_with(|| resources.get(key).map(|v| fonts.load(doc, v)).unwrap_or_default()).clone())
                        .unwrap_or_default();
                }
                _ => pen.apply(op, &mut block),
            }
        }
        results.push(block.finish());
    }
    results
}
#[cfg(test)]
mod tests {
    use super::*;

    fn text(size: f64, chars: usize) -> Evidence {
        Evidence { size, bold: false, lines: 1, chars, letters: true, ..Evidence::default() }
    }

    fn bold(e: Evidence) -> Evidence {
        Evidence { bold: true, ..e }
    }

    #[test]
    fn a_line_larger_than_the_body_is_a_heading_and_body_text_is_not() {
        let objects = [text(20.0, 10), text(12.0, 400), text(12.0, 300)];
        assert_eq!(roles(&objects), ["H1", "P", "P"]);
    }

    #[test]
    fn the_body_is_the_size_with_the_most_characters_not_the_most_objects() {
        // Ten short 9 pt captions and three 12 pt body lines: the body lines hold more characters,
        // so 12 pt is the body. Counting objects would make 9 pt the body and the body lines headings.
        let mut objects = vec![text(12.0, 150); 3];
        objects.extend(std::iter::repeat_n(text(9.0, 5), 10));
        assert!(roles(&objects).iter().all(|r| *r == "P"));
    }

    #[test]
    fn bold_at_body_size_is_a_heading_only_where_the_body_is_not_bold() {
        let plain_body = [bold(text(12.0, 15)), text(12.0, 500)];
        assert_eq!(roles(&plain_body), ["H1", "P"]);
        let bold_body = [bold(text(12.0, 15)), bold(text(12.0, 500))];
        assert_eq!(roles(&bold_body), ["P", "P"]);
    }

    #[test]
    fn long_text_numbers_alone_and_four_lines_stay_paragraphs() {
        let long = text(20.0, MAX_CHARS + 1);
        let number = Evidence { letters: false, ..text(20.0, 2) };
        let four_lines = Evidence { lines: 4, ..text(20.0, 40) };
        let two_bold_lines = Evidence { lines: 3, ..bold(text(12.0, 40)) };
        assert_eq!(roles(&[long, number, four_lines, two_bold_lines, text(12.0, 2_000)]), ["P"; 5]);
    }

    #[test]
    fn levels_rank_styles_largest_first_and_never_skip_a_level() {
        // Styles: 24 pt, 18 pt, bold 12 pt. The first heading met is 18 pt, ranked second, which
        // would skip H1: it becomes H1, and the bold heading after it H2, not H3.
        let objects = [text(18.0, 10), bold(text(12.0, 10)), text(24.0, 10), text(18.0, 10), bold(text(12.0, 10)), text(12.0, 3_000)];
        assert_eq!(roles(&objects), ["H1", "H2", "H1", "H2", "H3", "P"]);
    }

    #[test]
    fn levels_stop_at_six() {
        let mut objects: Vec<Evidence> = (0..8).map(|i| text(40.0 - f64::from(i) * 2.0, 10)).collect();
        objects.push(text(12.0, 5_000));
        assert_eq!(roles(&objects), ["H1", "H2", "H3", "H4", "H5", "H6", "H6", "H6", "P"]);
    }

    #[test]
    fn a_document_without_text_has_only_paragraphs() {
        assert_eq!(roles(&[Evidence::default(), Evidence::default()]), ["P", "P"]);
        assert!(roles(&[]).is_empty());
    }

    /// The evidence for each `BT`..`ET` of `content`, drawn in Helvetica-Bold as `/F1`, a font
    /// with no widths whose name is no standard face as `/F2`, and one whose `/Widths` covers
    /// only `a` as `/F3`.
    fn walk(content: &[u8]) -> Vec<Evidence> {
        let doc = Document::new_empty();
        let mut resources = Dict::new();
        for (name, base, widths) in [("F1", "Helvetica-Bold", None), ("F2", "HouseFont", None), ("F3", "HouseFont", Some(500))] {
            let mut font = Dict::new();
            font.set(b"Type".to_vec(), Object::name("Font"));
            font.set(b"Subtype".to_vec(), Object::name("Type1"));
            font.set(b"BaseFont".to_vec(), Object::name(base));
            if let Some(w) = widths {
                font.set(b"FirstChar".to_vec(), Object::Int(97));
                font.set(b"Widths".to_vec(), Object::Array(vec![Object::Int(w)]));
            }
            resources.set(name.as_bytes().to_vec(), Object::Dict(font));
        }
        let ops = craft_pdf::cos::content::parse(content).ops;
        let at = |name: &[u8]| -> Vec<usize> { ops.iter().enumerate().filter(|(_, o)| o.op == name).map(|(i, _)| i).collect() };
        let spans: Vec<(usize, usize)> = at(b"BT").into_iter().zip(at(b"ET")).collect();
        evidence(&doc, &mut Fonts::default(), &resources, &ops, &spans)
    }

    #[test]
    fn size_comes_from_the_font_size_the_text_matrix_and_the_ctm() {
        let found = walk(
            b"q 2 0 0 2 0 0 cm BT /F1 1 Tf 9 0 0 9 10 10 Tm (Title) Tj ET Q BT /F1 12 Tf 10 50 Td (one) Tj T* (two) ' 0 -14 Td (three) Tj ET BT ET",
        );
        assert_eq!(found[0], Evidence { size: 18.0, bold: true, lines: 1, chars: 5, letters: true, ..found[0].clone() });
        assert_eq!(found[1], Evidence { size: 12.0, bold: true, lines: 3, chars: 11, letters: true, ..found[1].clone() });
        assert_eq!(found[0].text, "Title");
        // "Title" is 2.056 em wide in Helvetica-Bold, at 18 units from x 20.
        assert_eq!(rounded(found[0].extent), Some([20.0, 20.0, 57.008, 38.0]), "the run and one font size above it, through Tm and cm");
        assert_eq!(found[1].text, "one two three");
        assert_eq!(found[2], Evidence::default());
        assert_eq!(found.len(), 3);
    }

    #[test]
    fn text_rise_moves_the_extent() {
        // Ts is text space, so a 2x Tm doubles it; it outlives BT and is undone by Q.
        let found = walk(b"q BT /F1 10 Tf 2 0 0 2 72 760 Tm -180 Ts (Body) Tj ET BT /F1 10 Tf 1 0 0 1 72 760 Tm (Still) Tj ET Q BT /F1 10 Tf 1 0 0 1 72 760 Tm (Back) Tj ET");
        // Body, Still and Back are 2.5, 1.834 and 2.39 em wide in Helvetica-Bold.
        assert_eq!(rounded(found[0].extent), Some([72.0, 400.0, 122.0, 420.0]));
        assert_eq!(rounded(found[1].extent), Some([72.0, 580.0, 90.34, 590.0]));
        assert_eq!(rounded(found[2].extent), Some([72.0, 760.0, 95.9, 770.0]));
    }

    fn rounded(extent: Option<[f64; 4]>) -> Option<[f64; 4]> {
        extent.map(|p| p.map(|v| (v * 1000.0).round() / 1000.0))
    }

    #[test]
    fn the_extent_follows_the_run_in_any_direction_with_spacing() {
        // Turned to run down the page, "Body" reaches 30 units below its origin; one font size
        // up is to the right. Tc 1 adds 4, TJ -500 adds 6, and Tz 50 halves the whole run.
        let found = walk(b"q BT /F1 12 Tf 0 -1 1 0 72 760 Tm (Body) Tj ET BT /F1 12 Tf 1 Tc 50 Tz 1 0 0 1 72 700 Tm [(Bo) -500 (dy)] TJ ET Q");
        assert_eq!(rounded(found[0].extent), Some([72.0, 730.0, 84.0, 760.0]));
        assert_eq!(rounded(found[1].extent), Some([72.0, 700.0, 92.0, 712.0]));
    }

    #[test]
    fn text_in_widths_the_font_does_not_declare_has_no_extent() {
        let found = walk(b"BT /F2 10 Tf (a) Tj ET BT /F3 10 Tf (ab) Tj ET BT /F3 10 Tf (a) Tj ET BT /F1 10 Tf (a) Tj /F9 10 Tf (b) Tj ET");
        assert_eq!(found[0].extent, None, "no /Widths, and Helvetica only a guess");
        assert_eq!(found[1].extent, None, "b is past /Widths");
        assert_eq!(rounded(found[2].extent), Some([0.0, 0.0, 5.0, 10.0]), "a is in /Widths");
        assert_eq!(found[3].extent, None, "part of it has no font");
    }

    #[test]
    fn an_origin_past_f64_leaves_no_extent() {
        // Two translations near f64::MAX add up to infinity; the text is kept, its position is not.
        let far = format!("{}.0", "9".repeat(308));
        let found = walk(format!("q 1 0 0 1 {far} 0 cm BT /F1 10 Tf 1 0 0 1 {far} 0 Tm (far) Tj ET Q").as_bytes());
        assert_eq!((found[0].text.as_str(), found[0].extent), ("far", None));
    }

    #[test]
    fn line_moves_leading_invisible_text_and_absurd_sizes() {
        let found = walk(
            b"BT /F1 10 Tf 1 0 0 1 0 90 Tm (a) Tj 1 0 0 1 40 90 Tm (b) Tj 1 0 0 1 0 70 Tm (c) Tj ET               BT /F1 10 Tf 14 TL 0 0 Td (a) Tj 0 0 (b) \" 0 -12 TD (c) Tj T* (d) Tj ET               BT /F1 10 Tf 3 Tr (hidden) Tj 7 Tr (clip) Tj 0 Tr (shown) Tj ET               BT /F1 2000000 Tf (huge) Tj ET",
        );
        assert_eq!(found[0].lines, 2, "a Tm on the same baseline is not a new line");
        assert_eq!(found[1].lines, 4, "\" and TD each start a line, and T* uses TD's leading");
        assert_eq!(found[2].chars, 5, "render mode 3 and 7 text is not counted");
        assert_eq!(found[3], Evidence::default(), "a size past 1e6 is dropped");
    }

    /// The evidence for each `BT`..`ET` of `content` in two-byte Type 0 fonts declaring every
    /// width as 1000: `/H` and `/V` map their codes to Unicode and write horizontally and
    /// vertically, and `/U` has no Unicode mapping; with `/F1` as in [`walk`].
    fn walk_type0(content: &[u8]) -> Vec<Evidence> {
        let cmap = "begincmap 1 begincodespacerange <0000> <FFFF> endcodespacerange 1 beginbfrange <0020> <007E> <0020> endbfrange endcmap";
        let type0 = |encoding: &str, unicode: &str| {
            format!("<< /Type /Font /Subtype /Type0 /BaseFont /House /Encoding /{encoding} /DescendantFonts [2 0 R] {unicode} >>")
        };
        let doc = crate::tests::pdf(
            &[
                "<< /Type /Catalog >>".into(),
                "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /House /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /DW 1000 >>".into(),
                crate::tests::stream(cmap),
                type0("Identity-H", "/ToUnicode 3 0 R"),
                type0("Identity-V", "/ToUnicode 3 0 R"),
                type0("Identity-H", ""),
                "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold >>".into(),
            ],
            "",
        );
        let mut resources = Dict::new();
        for (name, n) in [("H", 4), ("V", 5), ("U", 6), ("F1", 7)] {
            resources.set(name.as_bytes().to_vec(), Object::Ref(ObjRef::new(n, 0)));
        }
        let ops = craft_pdf::cos::content::parse(content).ops;
        let at = |name: &[u8]| -> Vec<usize> { ops.iter().enumerate().filter(|(_, o)| o.op == name).map(|(i, _)| i).collect() };
        let spans: Vec<(usize, usize)> = at(b"BT").into_iter().zip(at(b"ET")).collect();
        evidence(&doc, &mut Fonts::default(), &resources, &ops, &spans)
    }

    #[test]
    fn text_in_glyphs_without_a_unicode_mapping_has_no_extent() {
        // A mapped header and, in the same object, unmapped glyphs further down the page: the
        // object reaches the body, though its text is only the header's.
        let found = walk_type0(b"BT /F1 12 Tf 72 760 Td (Header) Tj /U 12 Tf 0 -360 Td <00410042> Tj ET BT /H 12 Tf 72 760 Td <00410042> Tj ET");
        assert_eq!((found[0].text.as_str(), found[0].extent), ("Header", None));
        assert_eq!(rounded(found[1].extent), Some([72.0, 760.0, 96.0, 772.0]), "mapped Type 0 text keeps its extent");
    }

    #[test]
    fn text_after_invisible_vertical_text_has_no_extent() {
        // The invisible glyph moves the text 360 units down the page before "Body" is shown.
        let found = walk_type0(b"BT /V 360 Tf 3 Tr 72 760 Td <0041> Tj /F1 12 Tf 0 Tr (Body) Tj ET BT /F1 12 Tf 72 760 Td (Body) Tj ET");
        assert_eq!((found[0].text.as_str(), found[0].extent), ("Body", None));
        assert!(found[1].extent.is_some());
    }

    #[test]
    fn spacing_past_f64_leaves_no_extent() {
        // Tc and Tw near f64::MAX each overflow to infinity and cancel to NaN on the first space.
        let big = format!("1.0e{}", 999);
        let found =
            walk(format!("BT /F1 10 Tf {big} Tc -{big} Tw 72 760 Td ( Body) Tj ET BT /F1 10 Tf 0 Tc 0 Tw 72 760 Td ( Body) Tj ET").as_bytes());
        assert_eq!((found[0].text.as_str(), found[0].extent), (" Body", None));
        assert!(found[1].extent.is_some());
    }

    #[test]
    fn text_in_a_vertical_font_has_no_extent() {
        // Thirty glyphs at 12 run 360 units down the page in a vertical font, not along x.
        let glyphs = format!("<{}>", "0041".repeat(30));
        let found = walk_type0(format!("BT /V 12 Tf 72 760 Td {glyphs} Tj ET BT /H 12 Tf 72 760 Td {glyphs} Tj ET").as_bytes());
        assert_eq!((found[0].chars, found[0].extent), (30, None));
        assert_eq!(rounded(found[1].extent), Some([72.0, 760.0, 432.0, 772.0]));
    }
}
