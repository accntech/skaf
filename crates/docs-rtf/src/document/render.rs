use crate::{MAX_COLORS, MAX_FONTS, date_words, esc, esc_font, iso_to_dttm, push_esc};
use skaf_docs_reader_model::{
    Align, Block, CharProps, Document, InlineObject, Paragraph, Rgb, SectionProps, Table, TextColor,
    numbering::{Counters, Level, LevelSuffix, NumberingIndex},
    para::{Anchor, NoteKind, ShapeKind, Wrap},
    props::{HeightRule, LineSpacing, Underline, VAlign, VMerge},
    section::{NumFormat, SectionStart},
};
use std::{
    collections::{HashMap, HashSet},
    fmt::Write,
};

const MAX_DEPTH: usize = 64;
const MAX_MEDIA_BYTES: usize = 128 * 1024 * 1024;

pub fn export(document: &Document) -> String {
    export_with_generator(document, super::GENERATOR)
}

pub fn export_with_generator(document: &Document, generator: &str) -> String {
    let mut writer = Writer::new(document);
    writer.body();
    let prefix = writer.prefix(generator);
    let mut bytes = writer.out.into_bytes();
    bytes.extend_from_slice(prefix.as_bytes());
    bytes.rotate_right(prefix.len());
    bytes.extend_from_slice(b"}\n");
    String::from_utf8(bytes).unwrap_or_default()
}

struct Dictionary<T> {
    entries: Vec<T>,
    lookup: HashMap<T, u32>,
    limit: usize,
    offset: u32,
}

impl<T: Eq + std::hash::Hash + Clone> Dictionary<T> {
    fn new(limit: usize, offset: u32) -> Self {
        Self { entries: Vec::new(), lookup: HashMap::new(), limit, offset }
    }

    fn add(&mut self, value: T) -> u32 {
        if let Some(&index) = self.lookup.get(&value) {
            return index;
        }
        if self.entries.len() >= self.limit {
            return 0;
        }
        let index = self.entries.len() as u32 + self.offset;
        self.entries.push(value.clone());
        self.lookup.insert(value, index);
        index
    }
}

struct Writer<'a> {
    doc: &'a Document,
    out: String,
    fonts: Dictionary<String>,
    colors: Dictionary<Rgb>,
    author: Dictionary<String>,
    story_stack: Vec<u32>,
    comment_written: HashSet<u32>,
    numbers: NumberingIndex<'a>,
    counters: Counters,
    media_sent: usize,
}

fn twips(value: f32) -> i32 {
    (value.clamp(-1584., 1584.) * 20.0).round() as i32
}

fn alignment(value: Align) -> &'static str {
    match value {
        Align::Center => r"\qc",
        Align::Right => r"\qr",
        Align::Justify => r"\qj",
        Align::Distribute => r"\qd",
        _ => r"\ql",
    }
}

fn rgb_value(color: Rgb) -> u32 {
    u32::from(color.0) | (u32::from(color.1) << 8) | (u32::from(color.2) << 16)
}

impl<'a> Writer<'a> {
    fn new(doc: &'a Document) -> Self {
        let mut fonts = Dictionary::new(MAX_FONTS, 0);
        fonts.add(doc.styles.resolve_char(None, &CharProps::default()).font);
        let mut author = Dictionary::new(4096, 0);
        author.add("Unknown".to_owned());
        Self {
            doc,
            out: String::new(),
            fonts,
            colors: Dictionary::new(MAX_COLORS - 1, 1),
            author,
            story_stack: Vec::new(),
            comment_written: HashSet::new(),
            numbers: NumberingIndex::new(&doc.numbering),
            counters: Counters::default(),
            media_sent: 0,
        }
    }

    fn prefix(&self, generator: &str) -> String {
        let mut text = String::from("{\\rtf1\\ansi\\ansicpg1252\\deff0\\uc1");
        if self.doc.settings.even_odd_headers {
            text.push_str(r"\facingp");
        }
        let _ = write!(text, r"\deftab{}{{\*\generator {};}}{{\fonttbl", twips(self.doc.settings.default_tab), esc_font(generator));
        for (i, name) in self.fonts.entries.iter().enumerate() {
            let family = skaf_docs_reader_model::font_kind::GenericFamily::of(name);
            let _ = write!(text, r"{{\f{i}\f{} {};}}", family.name(), esc_font(name));
        }
        text.push_str("}{\\colortbl;");
        for Rgb(r, g, b) in &self.colors.entries {
            let _ = write!(text, r"\red{r}\green{g}\blue{b};");
        }
        text.push_str("}{\\stylesheet{\\s0 Normal;}");
        for i in 1..=9 {
            let _ = write!(text, r"{{\s{i}\sbasedon0\outlinelevel{} Heading {i};}}", i - 1);
        }
        text.push_str(r"{\s10\sbasedon0 Title;}{\s11\sbasedon0 Quote;}{\s12\sbasedon0 Code;}}");
        if self.author.entries.len() > 1 {
            text.push_str(r"{\*\revtbl");
            for author in &self.author.entries {
                let _ = write!(text, "{{{};}}", esc_font(author));
            }
            text.push('}');
        }
        let core = &self.doc.core;
        text.push_str(r"{\info");
        for (word, value) in [
            ("title", &core.title),
            ("author", &core.creator),
            ("subject", &core.subject),
            ("keywords", &core.keywords),
            ("doccomm", &core.description),
            ("category", &core.category),
            ("operator", &core.last_modified_by),
        ] {
            if !value.is_empty() {
                let _ = write!(text, r"{{\{word} {}}}", esc(value));
            }
        }
        for (word, value) in [("creatim", &core.created), ("revtim", &core.modified)] {
            if let Some(date) = date_words(value) {
                let _ = write!(text, r"{{\{word}{date}}}");
            }
        }
        text.push('}');
        self.list_tables(&mut text);
        text.push('\n');
        text
    }

    fn list_tables(&self, output: &mut String) {
        if self.doc.numbering.nums.is_empty() {
            return;
        }
        output.push_str(r"{\*\listtable");
        for list in self.doc.numbering.abstracts.iter().take(4096) {
            let _ = write!(output, r"{{\list\listtemplateid{}", list.id);
            if list.levels.len() == 1 {
                output.push_str(r"\listsimple1");
            }
            for level in list.levels.iter().take(9) {
                encode_level(output, level);
            }
            let _ = write!(output, r"{{\listname {};}}\listid{}}}", esc_font(list.name.as_deref().unwrap_or_default()), list.id);
        }
        output.push_str(r"}{\*\listoverridetable");
        for list in self.doc.numbering.nums.iter().take(4096) {
            let count = list.start_overrides.len().min(9);
            let _ = write!(output, r"{{\listoverride\listid{}\listoverridecount{count}", list.abstract_id);
            for &(_, start) in list.start_overrides.iter().take(9) {
                let _ = write!(output, r"{{\lfolevel\listoverridestartat\levelstartat{start}}}");
            }
            let _ = write!(output, r"\ls{}}}", list.id);
        }
        output.push('}');
    }

    fn body(&mut self) {
        let mut begin = 0;
        for (end, section) in self.doc.sections() {
            if begin > 0 {
                self.out.push_str("\\sect\n");
                self.counters.section_break(&self.doc.numbering);
            }
            self.section(section);
            let limit = end.saturating_add(1).min(self.doc.body.len());
            if let Some(blocks) = self.doc.body.get(begin..limit) {
                self.blocks(blocks, 0, 0);
            }
            begin = limit;
        }
    }

    fn section(&mut self, page: &SectionProps) {
        self.out.push_str(r"\sectd");
        let start = match page.start {
            SectionStart::Continuous => r"\sbknone",
            SectionStart::NextPage => r"\sbkpage",
            SectionStart::NextColumn => r"\sbkcol",
            SectionStart::EvenPage => r"\sbkeven",
            SectionStart::OddPage => r"\sbkodd",
        };
        self.out.push_str(start);
        if page.landscape {
            self.out.push_str(r"\lndscpsxn");
        }
        for (word, value) in [
            ("pgwsxn", page.page_w),
            ("pghsxn", page.page_h),
            ("marglsxn", page.margin_left),
            ("margrsxn", page.margin_right),
            ("margtsxn", page.margin_top),
            ("margbsxn", page.margin_bottom),
            ("headery", page.header),
            ("footery", page.footer),
            ("guttersxn", page.gutter),
        ] {
            let _ = write!(self.out, r"\{word}{}", twips(value));
        }
        if page.title_page {
            self.out.push_str(r"\titlepg");
        }
        if page.rtl {
            self.out.push_str(r"\rtlsect");
        }
        if page.columns.count > 1 {
            let _ = write!(self.out, r"\cols{}\colsx{}", page.columns.count.min(45), twips(page.columns.space));
        }
        if page.columns.separator {
            self.out.push_str(r"\linebetcol");
        }
        let page_number_format = match page.page_num_format {
            NumFormat::UpperRoman => r"\pgnucrm",
            NumFormat::LowerRoman => r"\pgnlcrm",
            NumFormat::UpperLetter => r"\pgnucltr",
            NumFormat::LowerLetter => r"\pgnlcltr",
            _ => "",
        };
        self.out.push_str(page_number_format);
        for (i, (width, gap)) in page.columns.widths.iter().take(45).enumerate() {
            let _ = write!(self.out, r"\colno{}\colw{}\colsr{}", i + 1, twips(*width), twips(*gap));
        }
        if let Some(number) = page.page_num_start {
            let _ = write!(self.out, r"\pgnrestart\pgnstarts{number}");
        }
        for (command, part) in [
            ("header", page.headers.default),
            ("headerf", page.headers.first),
            ("headerl", page.headers.even),
            ("footer", page.footers.default),
            ("footerf", page.footers.first),
            ("footerl", page.footers.even),
        ] {
            if let Some(id) = part {
                let _ = write!(self.out, r"{{\{command} ");
                self.part(id, 1);
                self.out.push('}');
            }
        }
        self.out.push('\n');
    }

    fn part(&mut self, id: u32, depth: usize) {
        if depth < MAX_DEPTH
            && !self.story_stack.contains(&id)
            && let Some(part) = self.doc.parts.get(&id)
        {
            self.story_stack.push(id);
            let counters = std::mem::take(&mut self.counters);
            self.blocks(&part.blocks, depth, 0);
            self.counters = counters;
            self.story_stack.pop();
        }
    }

    fn blocks(&mut self, blocks: &[std::sync::Arc<Block>], depth: usize, table_level: usize) {
        if depth >= MAX_DEPTH {
            return;
        }
        let mut prior_table = false;
        for block in blocks {
            match block.as_ref() {
                Block::Text(para) => {
                    self.paragraph(para, depth, table_level);
                    prior_table = false;
                }
                Block::Grid(table) if table_level < super::MAX_TABLE_DEPTH => {
                    if prior_table {
                        self.paragraph(&Paragraph::new(), depth, table_level);
                    }
                    self.table(table, depth, table_level + 1);
                    prior_table = true;
                }
                Block::Grid(table) => {
                    for row in &table.rows {
                        for cell in &row.cells {
                            self.blocks(&cell.blocks, depth + 1, table_level);
                        }
                    }
                    prior_table = false;
                }
            }
        }
    }

    fn table(&mut self, table: &Table, depth: usize, table_level: usize) {
        let nested = table_level > 1;
        for row in &table.rows {
            if !nested {
                self.row_properties(table, row);
                self.out.push('\n');
            }
            for cell in &row.cells {
                self.blocks(&cell.blocks, depth + 1, table_level);
                if nested {
                    let _ = writeln!(self.out, r"\itap{table_level}\nestcell{{\nonesttables\par}}");
                } else {
                    self.out.push_str("\\cell\n");
                }
            }
            if nested {
                self.out.push_str(r"{\*\nesttableprops");
                self.row_properties(table, row);
                let _ = writeln!(self.out, r"\itap{table_level}\nestrow}}");
            } else {
                self.out.push_str("\\row\n");
            }
        }
    }

    fn row_properties(&mut self, table: &Table, row: &skaf_docs_reader_model::Row) {
        let _ = write!(self.out, r"\trowd\trleft{}", twips(table.props.indent.unwrap_or_default()));
        if table.props.bidi_visual {
            self.out.push_str(r"\taprtl");
        }
        if row.props.header {
            self.out.push_str(r"\trhdr");
        }
        if row.props.cant_split {
            self.out.push_str(r"\trkeep");
        }
        if let Some(height) = row.props.height {
            let sign = if row.props.height_rule == HeightRule::Exact { -1 } else { 1 };
            let _ = write!(self.out, r"\trrh{}", twips(height) * sign);
        }
        let mut edge = 0.0;
        let mut start = 0usize;
        for cell in &row.cells {
            let end = start.saturating_add(cell.props.span.max(1) as usize);
            let w = table.grid.get(start..end).map(|span| span.iter().sum()).or(cell.props.width).unwrap_or(72.0);
            edge += w.clamp(0.05, 1584.0);
            match cell.props.vmerge {
                VMerge::Restart => self.out.push_str(r"\clvmgf"),
                VMerge::Continue => self.out.push_str(r"\clvmrg"),
                _ => {}
            }
            match cell.props.valign {
                Some(VAlign::Center) => self.out.push_str(r"\clvertalc"),
                Some(VAlign::Bottom) => self.out.push_str(r"\clvertalb"),
                _ => {}
            }
            if let Some(borders) = cell.props.borders.or(table.props.borders) {
                super::borders::write(&mut self.out, borders, "cl", &mut |rgb| self.colors.add(rgb));
            }
            if let Some(color) = cell.props.shading {
                let _ = write!(self.out, r"\clcbpat{}", self.colors.add(color));
            }
            let _ = write!(self.out, r"\cellx{}", twips(edge));
            start = end;
        }
    }

    fn paragraph(&mut self, para: &Paragraph, depth: usize, table_level: usize) {
        let props = self.doc.styles.resolve_para(&para.props);
        self.out.push_str(r"\pard");
        if table_level > 0 {
            let _ = write!(self.out, r"\intbl\itap{table_level}");
        }
        if let Some(level) = props.outline_level.filter(|n| *n < 9) {
            let _ = write!(self.out, r"\s{}\outlinelevel{level}", level + 1);
        } else {
            match props.style.as_str() {
                "Title" => self.out.push_str(r"\s10"),
                "Quote" => self.out.push_str(r"\s11"),
                "Code" => self.out.push_str(r"\s12"),
                _ => {}
            }
        }
        if props.align != Align::Left {
            self.out.push_str(alignment(props.align));
        }
        for (word, value) in
            [("li", props.indent_left), ("ri", props.indent_right), ("fi", props.indent_first), ("sb", props.space_before), ("sa", props.space_after)]
        {
            if value != 0. {
                let _ = write!(self.out, r"\{word}{}", twips(value));
            }
        }
        if let Some(value) = para.props.line_spacing {
            let (space, multiple) = match value {
                LineSpacing::Physical { length: size, exact: true } => (-twips(size), 0),
                LineSpacing::Physical { length: size, exact: false } => (twips(size), 0),
                LineSpacing::Multiple(size) => ((size.clamp(0.0, 132.0) * 240.0).round() as i32, 1),
            };
            let _ = write!(self.out, r"\sl{space}\slmult{multiple}");
        }
        if let Some(borders) = para.props.borders {
            super::borders::write(&mut self.out, borders, "", &mut |rgb| self.colors.add(rgb));
        }
        if props.keep_lines {
            self.out.push_str(r"\keep");
        }
        if props.keep_next {
            self.out.push_str(r"\keepn");
        }
        if props.page_break_before {
            self.out.push_str(r"\pagebb");
        }
        if props.bidi {
            self.out.push_str(r"\rtlpar");
        }
        let list = para.props.numbering;
        if let Some(list) = list {
            let _ = write!(self.out, r"\ls{}\ilvl{}", list.num(), list.level().min(8));
        }
        let change = para
            .props
            .fmt_change
            .as_deref()
            .and_then(|change| self.doc.revisions.get(change.edit.revision as usize).map(|revision| (change, revision)));
        if let Some((_, revision)) = change {
            let author = self.author.add(revision.author.clone());
            let _ = write!(self.out, r"\prauth{author}");
            if let Some(date) = iso_to_dttm(revision.instant()) {
                let _ = write!(self.out, r"\prdate{}", date as i32);
            }
        }
        self.out.push(' ');
        if let Some((change, _)) = change {
            self.out.push_str(r"{\*\oldpprops\pard");
            self.old_paragraph(&change.edit.previous);
            self.out.push('}');
        }
        if let Some(list) = list
            && let Some((label, level)) = self.counters.next_label_indexed(&self.numbers, list.num(), list.level())
        {
            let _ = write!(
                self.out,
                r"{{\listtext {}{}}}",
                esc(&label),
                match level.suffix {
                    LevelSuffix::Tab => r"\tab ",
                    LevelSuffix::Space => " ",
                    _ => "",
                }
            );
        }
        let mut items = para.objects.iter();
        for (span, properties) in para.run_ranges() {
            let Some(text) = para.text.get(span) else { continue };
            let mut runs = text.split(skaf_docs_reader_model::para::OBJ);
            if let Some(start) = runs.next() {
                self.run(start, para.props.style.as_deref(), properties);
            }
            for next in runs {
                if let Some(object) = items.next() {
                    self.object(object, depth);
                }
                self.run(next, para.props.style.as_deref(), properties);
            }
        }
        if table_level == 0 && para.section.is_some() {
            self.out.push('\n');
        } else if para.mark.ins.is_some() || para.mark.del.is_some() {
            self.out.push('{');
            self.tracked(&para.mark);
            self.out.push_str("\\par}\n");
        } else {
            self.out.push_str("\\par\n");
        }
    }

    fn old_paragraph(&mut self, original: &skaf_docs_reader_model::ParaProps) {
        if let Some(align) = original.align {
            self.out.push_str(alignment(align));
        }
        if let Some(rtl) = original.bidi {
            self.out.push_str(if rtl { r"\rtlpar" } else { r"\ltrpar" });
        }
        for (word, points) in [
            ("li", original.indent_left),
            ("ri", original.indent_right),
            ("fi", original.indent_first),
            ("sb", original.space_before),
            ("sa", original.space_after),
        ] {
            if let Some(value) = points {
                let _ = write!(self.out, r"\{word}{}", twips(value));
            }
        }
        if let Some(vertical) = original.line_spacing {
            let (space, multiple) = match vertical {
                LineSpacing::Physical { length: size, exact: true } => (-twips(size), 0),
                LineSpacing::Physical { length: size, exact: false } => (twips(size), 0),
                LineSpacing::Multiple(size) => ((size.clamp(0.0, 132.0) * 240.0).round() as i32, 1),
            };
            let _ = write!(self.out, r"\sl{space}\slmult{multiple}");
        }
        if let Some(widows) = original.widow_control {
            self.out.push_str(if widows { r"\widctlpar" } else { r"\nowidctlpar" });
        }
        if let Some(list) = original.numbering {
            let _ = write!(self.out, r"\ls{}\ilvl{}", list.num(), list.level());
        }
        if let Some(borders) = original.borders {
            super::borders::write(&mut self.out, borders, "", &mut |rgb| self.colors.add(rgb));
        }
    }

    fn run(&mut self, text: &str, style: Option<&str>, input: &CharProps) {
        if text.is_empty() {
            return;
        }
        let props = self.doc.styles.resolve_char(style, input);
        self.out.push('{');
        self.tracked(input);
        if let Some(change) = input.fmt_change.as_deref()
            && let Some(revision) = self.doc.revisions.get(change.edit.revision as usize)
        {
            let author = self.author.add(revision.author.clone());
            let _ = write!(self.out, r"{{\*\oldcprops\plain\crauth{author}");
            if let Some(date) = iso_to_dttm(revision.instant()) {
                let _ = write!(self.out, r"\crdate{}", date as i32);
            }
            let old = self.doc.styles.resolve_char(style, &change.edit.previous);
            self.character(old);
            self.out.push('}');
        }
        self.character(props);
        self.out.push(' ');
        if let Some(link) = input.link.as_deref().filter(|value| skaf_docs_reader_model::link::is_safe_href(value)) {
            let target = if let Some(bookmark) = link.strip_prefix('#') {
                format!(r#"HYPERLINK \l "{}""#, bookmark.replace('\\', "\\\\").replace('"', "%22"))
            } else {
                format!(r#"HYPERLINK "{}""#, link.replace('\\', "\\\\").replace('"', "%22"))
            };
            self.field(&target, text, false);
        } else {
            push_esc(&mut self.out, text);
        }
        self.out.push('}');
    }

    fn tracked(&mut self, input: &CharProps) {
        if let Some(rev) = input.ins.and_then(|id| self.doc.revisions.get(id as usize)) {
            let author = self.author.add(rev.author.clone());
            let _ = write!(self.out, r"\revised\revauth{author}");
            if let Some(date) = iso_to_dttm(rev.instant()) {
                let _ = write!(self.out, r"\revdttm{}", date as i32);
            }
        }
        if let Some(rev) = input.del.and_then(|id| self.doc.revisions.get(id as usize)) {
            let author = self.author.add(rev.author.clone());
            let _ = write!(self.out, r"\deleted\revauthdel{author}");
            if let Some(date) = iso_to_dttm(rev.instant()) {
                let _ = write!(self.out, r"\revdttmdel{}", date as i32);
            }
        }
    }

    fn character(&mut self, props: skaf_docs_reader_model::resolve::ResolvedChar) {
        let _ = write!(self.out, r"\f{}\fs{}", self.fonts.add(props.font), (props.size.clamp(0.5, 1638.) * 2.).round() as i32);
        if props.bold {
            self.out.push_str(r"\b");
        }
        if props.italic {
            self.out.push_str(r"\i");
        }
        if props.strike || props.double_strike {
            self.out.push_str(r"\strike");
        }
        if props.hidden {
            self.out.push_str(r"\v");
        }
        if props.caps {
            self.out.push_str(r"\caps");
        }
        if props.small_caps {
            self.out.push_str(r"\scaps");
        }
        if props.rtl {
            self.out.push_str(r"\rtlch");
        }
        self.out.push_str(match props.underline {
            Underline::None => "",
            Underline::Words => r"\ulw",
            Underline::Double => r"\uldb",
            Underline::Dotted => r"\uld",
            Underline::Dash | Underline::DashHeavy => r"\uldash",
            Underline::Wave => r"\ulwave",
            _ => r"\ul",
        });
        self.out.push_str(match props.vert_align {
            skaf_docs_reader_model::props::VertAlign::Baseline => "",
            skaf_docs_reader_model::props::VertAlign::Superscript => r"\super",
            skaf_docs_reader_model::props::VertAlign::Subscript => r"\sub",
        });
        if let Some(color) = props.shading.or(props.highlight) {
            let _ = write!(self.out, r"\chcbpat{}", self.colors.add(color));
        }
        if let TextColor(Some(color)) = props.color {
            let _ = write!(self.out, r"\cf{}", self.colors.add(color));
        }
    }

    fn field(&mut self, instr: &str, result: &str, locked: bool) {
        self.out.push_str(r"{\field");
        if locked {
            self.out.push_str(r"\fldlock");
        }
        let _ = write!(self.out, r"{{\*\fldinst {}}}{{\fldrslt {}}}}}", esc(instr), esc(result));
    }

    fn object(&mut self, obj: &InlineObject, depth: usize) {
        if depth >= MAX_DEPTH {
            return;
        }
        match obj {
            InlineObject::Image { media, w, h, alt, float, .. } if !float.hidden => {
                self.picture(media, *w, *h, alt);
            }
            InlineObject::Field { instr, result, locked, .. } => self.field(instr, result, *locked),
            InlineObject::BookmarkStart { name } => {
                let _ = write!(self.out, r"{{\*\bkmkstart {}}}", esc(name));
            }
            InlineObject::BookmarkEnd { name } => {
                let _ = write!(self.out, r"{{\*\bkmkend {}}}", esc(name));
            }
            InlineObject::NoteRef { kind, id, .. } => {
                if self.story_stack.last() == Some(id) {
                    self.out.push_str(r"{\super\chftn}");
                } else if !self.story_stack.contains(id) && self.doc.parts.contains_key(id) {
                    self.out.push_str(r"{\super\chftn}{\footnote");
                    if *kind == NoteKind::Endnote {
                        self.out.push_str(r"\ftnalt");
                    }
                    self.out.push(' ');
                    self.part(*id, depth + 1);
                    self.out.push('}');
                }
            }
            InlineObject::CommentStart { id } => {
                let _ = write!(self.out, r"{{\*\atrfstart {id}}}");
            }
            InlineObject::CommentEnd { id } => {
                let _ = write!(self.out, r"{{\*\atrfend {id}}}");
                if self.comment_written.insert(*id)
                    && let Some(comment) = self.doc.comments.get(id)
                {
                    let _ = write!(
                        self.out,
                        r"{{\*\atnid {}}}{{\*\atnauthor {}}}\chatn{{\*\annotation{{\*\atnref {id}}}",
                        esc(&comment.initials),
                        esc(&comment.author)
                    );
                    if let Some(date) = date_words(&comment.date) {
                        let _ = write!(self.out, r"{{\*\atndate {date}}}");
                    }
                    self.part(comment.part, depth + 1);
                    self.out.push('}');
                }
            }
            InlineObject::Group { children, float, .. } if !float.hidden => {
                for child in children {
                    self.object(&child.obj, depth + 1);
                }
            }
            InlineObject::Shape { kind, w, h, fill, stroke, stroke_width, float, story, .. } if !float.hidden => {
                if float.wrap == Wrap::Inline {
                    if let Some(id) = story {
                        self.part(*id, depth + 1);
                    }
                    return;
                }
                let shape = match kind {
                    ShapeKind::RoundedRectangle => 2,
                    ShapeKind::Ellipse => 3,
                    ShapeKind::Diamond => 4,
                    ShapeKind::Triangle => 5,
                    ShapeKind::RightTriangle => 6,
                    ShapeKind::Line => 20,
                    ShapeKind::Arrow => 13,
                    _ if story.is_some() => 202,
                    _ => 1,
                };
                let h_anchor = match float.h_rel {
                    Anchor::Page => r"\shpbxpage",
                    Anchor::Margin => r"\shpbxmargin",
                    _ => r"\shpbxcolumn",
                };
                let v_anchor = match float.v_rel {
                    Anchor::Page => r"\shpbypage",
                    Anchor::Margin => r"\shpbymargin",
                    _ => r"\shpbypara",
                };
                let wrap = match float.wrap {
                    Wrap::TopAndBottom => 1,
                    Wrap::Square => 2,
                    Wrap::Tight => 4,
                    Wrap::Through => 5,
                    _ => 3,
                };
                let _ = write!(
                    self.out,
                    r"{{\shp\shpleft{}\shptop{}\shpright{}\shpbottom{}{h_anchor}{v_anchor}\shpwr{wrap}\shpfblwtxt{}{{\*\shpinst",
                    twips(float.x),
                    twips(float.y),
                    twips(float.x + w),
                    twips(float.y + h),
                    u8::from(float.wrap == Wrap::BehindText)
                );
                self.shape_prop("shapeType", shape);
                if float.flip_h {
                    self.shape_prop("fFlipH", 1);
                }
                if float.flip_v {
                    self.shape_prop("fFlipV", 1);
                }
                if float.rot.is_finite() && float.rot != 0. {
                    self.shape_prop("rotation", ((float.rot % 360.) * 65536.).round() as i32);
                }
                match fill {
                    Some(skaf_docs_reader_model::fill::Fill::Flat(skaf_docs_reader_model::wordart::ColorOpacity { color, transparency })) => {
                        self.shape_prop("fillColor", rgb_value(*color));
                        if transparency.is_finite() && *transparency > 0. {
                            let opacity = (100. - transparency.min(100.)) * (65536. / 100.);
                            self.shape_prop("fillOpacity", opacity.round() as u32);
                        }
                    }
                    _ => self.shape_prop("fFilled", 0),
                }
                if let Some(color) = stroke {
                    self.shape_prop("lineColor", rgb_value(*color));
                    self.shape_prop("lineWidth", (stroke_width.clamp(0., 96.) * 12700.).round() as u32);
                } else {
                    self.shape_prop("fLine", 0);
                }
                if let Some(id) = story {
                    self.out.push_str(r"{\shptxt ");
                    self.part(*id, depth + 1);
                    self.out.push('}');
                }
                self.out.push_str("}}");
            }
            InlineObject::Equation { linear, .. } => push_esc(&mut self.out, linear),
            _ => {}
        }
    }

    fn shape_prop(&mut self, name: &str, value: impl std::fmt::Display) {
        let _ = write!(self.out, r"{{\sp{{\sn {name}}}{{\sv {value}}}}}");
    }

    fn picture(&mut self, media: &str, w: f32, h: f32, alt: &str) {
        let Some(bytes) = self.doc.media.get(media) else { return };
        if bytes.len() > MAX_MEDIA_BYTES.saturating_sub(self.media_sent) {
            return;
        }
        let mut converted = Vec::new();
        let (word, data) = match image::guess_format(bytes) {
            Ok(image::ImageFormat::Png) => (r"\pngblip", bytes.as_slice()),
            Ok(image::ImageFormat::Jpeg) => (r"\jpegblip", bytes.as_slice()),
            Ok(format) => {
                let mut reader = image::ImageReader::with_format(std::io::Cursor::new(bytes.as_slice()), format);
                let mut limits = image::Limits::default();
                limits.max_image_width = Some(8192);
                limits.max_image_height = Some(8192);
                limits.max_alloc = Some(96 * 1024 * 1024);
                reader.limits(limits);
                let Ok(picture) = reader.decode() else { return };
                if picture.write_to(&mut std::io::Cursor::new(&mut converted), image::ImageFormat::Png).is_err() {
                    return;
                }
                (r"\pngblip", converted.as_slice())
            }
            _ if media.ends_with(".emf") => (r"\emfblip", bytes.as_slice()),
            _ if media.ends_with(".wmf") => (r"\wmetafile8", bytes.as_slice()),
            _ => return,
        };
        if data.len() > MAX_MEDIA_BYTES.saturating_sub(self.media_sent) {
            return;
        }
        self.media_sent += data.len();
        let _ = write!(self.out, r"{{\pict{word}\picwgoal{}\pichgoal{}", twips(w), twips(h));
        if !alt.is_empty() {
            let _ = write!(self.out, r"{{\*\picprop{{\sp{{\sn wzDescription}}{{\sv {}}}}}}}", esc(alt));
        }
        self.out.push('\n');
        const HEX: &[u8; 16] = b"0123456789abcdef";
        for &b in data {
            self.out.push(HEX[(b >> 4) as usize] as char);
            self.out.push(HEX[(b & 15) as usize] as char);
        }
        self.out.push('}');
    }
}

fn encode_level(out: &mut String, level: &Level) {
    let format = match level.format {
        NumFormat::UpperRoman => 1,
        NumFormat::LowerRoman => 2,
        NumFormat::UpperLetter => 3,
        NumFormat::LowerLetter => 4,
        NumFormat::Ordinal => 5,
        NumFormat::CardinalText => 6,
        NumFormat::OrdinalText => 7,
        NumFormat::DecimalZero => 22,
        NumFormat::Bullet => 23,
        NumFormat::None => 255,
        _ => 0,
    };
    let suffix = match level.suffix {
        LevelSuffix::Space => 1,
        LevelSuffix::Nothing => 2,
        _ => 0,
    };
    let align = match level.align {
        Align::Center => 1,
        Align::Right => 2,
        _ => 0,
    };
    let _ = write!(out, r"{{\listlevel\levelnfc{format}\leveljc{align}\levelfollow{suffix}\levelstartat{}", level.start);
    let mut pattern = Vec::new();
    let mut placeholders = Vec::new();
    let mut chars = level.text.chars().peekable();
    while pattern.len() < 126
        && let Some(ch) = chars.next()
    {
        if ch == '%'
            && let Some(digit) = chars.peek().and_then(|n| n.to_digit(10)).filter(|n| (1..=9).contains(n))
        {
            placeholders.push(pattern.len() + 1);
            pattern.push((digit - 1) as u16);
            chars.next();
        } else {
            pattern.extend_from_slice(ch.encode_utf16(&mut [0; 2]));
        }
    }
    let _ = write!(out, r"{{\leveltext\'{:02x}", pattern.len());
    for unit in pattern {
        match unit {
            0..=8 => {
                let _ = write!(out, r"\'{unit:02x}");
            }
            _ => {
                let _ = write!(out, r"\u{}?", unit as i16);
            }
        }
    }
    out.push_str(r";}{\levelnumbers");
    for pos in placeholders {
        let _ = write!(out, r"\'{pos:02x}");
    }
    let _ = write!(out, r";}}\fi{}\li{}}}", twips(-level.hanging), twips(level.indent));
}
