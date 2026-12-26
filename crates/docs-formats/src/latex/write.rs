//! Emit a standalone article. Only fixed command names can reach a control
//! sequence. Text, destinations, mathematics and literal code use separate encoders.
use super::{
    APPLICATION_NAME, linear_to_latex,
    model::{FBlock, FTable, Flow, Fmt, Inline, Kind, Para},
};
use skaf_docs_reader_model::{Align, Rgb};
use std::fmt::Write;

pub fn escape_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    escaped(&mut out, text);
    out
}
fn escaped(out: &mut String, text: &str) {
    let mut line_start = true;
    for c in text.chars() {
        if c.is_control() && !matches!(c, '\t' | '\n') {
            continue;
        }
        match c {
            ' ' if out.ends_with(' ') || out.ends_with("\\space{}") => out.push_str("\\space{}"),
            '\n' => out.push_str("\\\\\n"),
            '\t' => out.push_str("\\quad{}"),
            '\u{a0}' => out.push('~'),
            '#' | '$' | '%' | '_' | '{' | '}' | '&' => {
                out.push('\\');
                out.push(c);
            }
            '\\' => out.push_str("\\textbackslash{}"),
            '^' => out.push_str("\\textasciicircum{}"),
            '~' => out.push_str("\\textasciitilde{}"),
            '|' => out.push_str("\\textbar{}"),
            '<' => out.push_str("\\textless{}"),
            '>' => out.push_str("\\textgreater{}"),
            '[' if line_start => out.push_str("{[}"),
            '-' | '\'' | '`' if out.ends_with(c) => {
                out.push_str("{}");
                out.push(c);
            }
            _ => out.push(c),
        }
        if c != ' ' {
            line_start = c == '\n';
        }
    }
}
fn destination(out: &mut String, value: &str) {
    for ch in value.chars().filter(|c| !c.is_control()) {
        match ch {
            '#' | '%' => {
                out.push('\\');
                out.push(ch);
            }
            '{' | '}' | '\\' | '^' | '$' => {
                let _ = write!(out, "\\%{:02X}", ch as u32);
            }
            _ => out.push(ch),
        }
    }
}
#[derive(Default)]
pub(super) struct Writer {
    pub(super) out: String,
    lists: Vec<bool>,
}

pub(super) fn article(flow: &Flow) -> String {
    let mut writer = Writer::default();
    let out = &mut writer.out;
    let _ = writeln!(out, "% Written by {APPLICATION_NAME}");
    out.push_str(
        r"\documentclass{article}
\usepackage[T1]{fontenc}
\usepackage[normalem]{ulem}
\usepackage[table]{xcolor}
\usepackage{amsmath}
\usepackage{amssymb}
\usepackage{multirow}
\usepackage{hyperref}
",
    );
    if !flow.meta.title.is_empty() || !flow.meta.author.is_empty() {
        out.push_str("\\hypersetup{pdftitle={");
        escaped(out, &flow.meta.title);
        out.push_str("}, pdfauthor={");
        escaped(out, &flow.meta.author);
        out.push_str("}}\n");
    }
    out.push_str("\\begin{document}\n");
    let mut code = false;
    for block in &flow.blocks {
        if let FBlock::Paragraph(para) = block
            && para.kind == Kind::Code
        {
            if !code {
                writer.end_lists(0);
                writer.out.push_str("\\begin{verbatim}\n");
                code = true;
            }
            let mut literal = para.text();
            literal.retain(|ch| !ch.is_control() || matches!(ch, '\t' | '\n'));
            let _ = writeln!(writer.out, "{}", literal.replace("\\end{verbatim}", "\\end {verbatim}").replace("^^", "^ ^ "));
            continue;
        }
        if code {
            writer.out.push_str("\\end{verbatim}\n\n");
            code = false;
        }
        match block {
            FBlock::Paragraph(para) => writer.paragraph(para),
            FBlock::Grid(t) => {
                writer.end_lists(0);
                writer.table(t);
            }
        }
    }
    writer.end_lists(0);
    if code {
        writer.out.push_str("\\end{verbatim}\n");
    }
    writer.out.push_str("\\end{document}\n");
    writer.out
}
impl Writer {
    fn end_lists(&mut self, keep: usize) {
        while self.lists.len() > keep {
            self.out.push_str(if self.lists.pop() == Some(true) { "\\end{enumerate}\n" } else { "\\end{itemize}\n" });
        }
    }
    fn paragraph(&mut self, p: &Para) {
        if let Some(list) = p.list {
            let depth = usize::from(list.level.min(8)) + 1;
            self.end_lists(depth);
            if self.lists.len() == depth && self.lists.last() != Some(&list.ordered) {
                self.end_lists(depth - 1);
            }
            while self.lists.len() < depth {
                self.lists.push(list.ordered);
                self.out.push_str(if list.ordered { "\\begin{enumerate}\n" } else { "\\begin{itemize}\n" });
            }
            self.out.push_str("\\item ");
        } else {
            self.end_lists(0);
        }
        if p.page_break {
            self.out.push_str("\\newpage\n");
        }
        if p.kind == Kind::Rule {
            self.out.push_str("\\hrule\n\n");
            return;
        }
        let env = match (p.kind, p.align) {
            (Kind::Quote, _) => Some("quote"),
            (Kind::Normal, Some(Align::Center)) => Some("center"),
            (Kind::Normal, Some(Align::Right)) => Some("flushright"),
            _ => None,
        };
        if let Some(name) = env {
            let _ = writeln!(self.out, "\\begin{{{name}}}");
        }
        let heading = match p.kind {
            Kind::Title => Some("title"),
            Kind::Heading(n) => Some(match n {
                0 | 1 => "section",
                2 => "subsection",
                3 => "subsubsection",
                4 => "paragraph",
                _ => "subparagraph",
            }),
            _ => None,
        };
        if let Some(name) = heading {
            self.out.push('\\');
            self.out.push_str(name);
            if name != "title" {
                self.out.push('*');
            }
            self.out.push('{');
        }
        self.runs(p);
        if heading.is_some() {
            self.out.push('}');
        }
        if p.kind == Kind::Title {
            self.out.push_str("\\maketitle");
        }
        if let Some(name) = env {
            let _ = write!(self.out, "\n\\end{{{name}}}");
        }
        self.out.push_str(if p.list.is_some() { "\n" } else { "\n\n" });
    }
    fn runs(&mut self, p: &Para) {
        for run in &p.inlines {
            match run {
                Inline::Text(t, f)
                | Inline::Field { result: t, fmt: f, .. }
                | Inline::Control { text: t, fmt: f, .. }
                | Inline::Ruby { base: t, fmt: f, .. } => self.styled(t, f),
                Inline::Anchor(key) => {
                    self.out.push_str("\\hypertarget{");
                    destination(&mut self.out, key);
                    self.out.push_str("}{}");
                }
                Inline::Image(pic) => self.picture(&pic.alt),
                Inline::Figure(_) => {}
                Inline::Equation { linear, display } => {
                    self.out.push_str(if *display { "\\[" } else { "$" });
                    self.out.push_str(&linear_to_latex(linear));
                    self.out.push_str(if *display { "\\]" } else { "$" });
                }
                _ => {}
            }
        }
    }
    fn styled(&mut self, t: &str, f: &Fmt) {
        let mut close = 0;
        if let Some(target) = f.link.as_deref().filter(|url| super::is_safe_href(url)) {
            if let Some(id) = target.strip_prefix('#') {
                self.out.push_str("\\hyperlink{");
                destination(&mut self.out, id);
            } else {
                self.out.push_str("\\href{");
                destination(&mut self.out, target);
            }
            self.out.push_str("}{");
            close += 1;
        }
        for (rgb, name) in [(f.background, "colorbox"), (f.color, "textcolor")] {
            if let Some(Rgb(r, g, b)) = rgb {
                let _ = write!(self.out, "\\{name}[HTML]{{{r:02X}{g:02X}{b:02X}}}{{");
                close += 1;
            }
        }
        for (flag, cmd) in [
            (f.bold, "textbf"),
            (f.italic, "textit"),
            (f.underline, "uline"),
            (f.strike, "sout"),
            (f.code, "texttt"),
            (f.sup, "textsuperscript"),
            (f.sub, "textsubscript"),
        ] {
            if flag {
                self.out.push('\\');
                self.out.push_str(cmd);
                self.out.push('{');
                close += 1;
            }
        }
        escaped(&mut self.out, t);
        self.out.extend(std::iter::repeat_n('}', close));
    }
    fn picture(&mut self, alt: &str) {
        self.out.push_str("\\textit{[Picture");
        if !alt.is_empty() {
            self.out.push_str(": ");
            escaped(&mut self.out, alt);
        }
        self.out.push_str("]}");
    }
    pub(super) fn table(&mut self, t: &FTable) {
        let count = t.cols().clamp(1, skaf_docs_reader_model::table::MAX_COLS);
        let border = if t.borderless { "" } else { "|" };
        let rule = if t.borderless { "" } else { "\\hline\n" };
        let column = |first: usize, n: usize| {
            if let Some(widths) = t.widths.get(first..first + n) {
                let width = widths.iter().sum::<f32>() - 12.;
                if width.is_finite() && width > 0. {
                    return format!("p{{{width}pt}}");
                }
            }
            "l".to_owned()
        };
        self.out.push_str("\\begin{tabular}{");
        self.out.push_str(border);
        for i in 0..count {
            if i > 0 && t.borderless {
                self.out.push(' ');
            }
            self.out.push_str(&column(i, 1));
            self.out.push_str(border);
        }
        self.out.push_str("}\n");
        self.out.push_str(rule);
        for row in &t.rows {
            let mut col = 0;
            for cell in row {
                if col >= count {
                    break;
                }
                if col > 0 {
                    self.out.push_str(" & ");
                }
                let span = (cell.colspan.max(1) as usize).min(count - col);
                if span > 1 {
                    let _ = write!(self.out, "\\multicolumn{{{span}}}{{{border}{}{border}}}{{", column(col, span));
                }
                if !cell.covered {
                    if cell.rowspan > 1 {
                        let _ = write!(self.out, "\\multirow{{{}}}{{*}}{{", cell.rowspan);
                    }
                    for (index, b) in cell.blocks.iter().enumerate() {
                        if index > 0 {
                            self.out.push(' ');
                        }
                        if let FBlock::Paragraph(p) = b {
                            self.runs(p);
                        }
                    }
                    if cell.rowspan > 1 {
                        self.out.push('}');
                    }
                }
                if span > 1 {
                    self.out.push('}');
                }
                col += span;
            }
            self.out.push_str(" \\\\\n");
            self.out.push_str(rule);
        }
        self.out.push_str("\\end{tabular}\n\n");
    }
}
