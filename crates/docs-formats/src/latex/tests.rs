use super::{
    model::{FBlock, Flow, Fmt, Inline, Kind, Para},
    parse, write,
};
use skaf_docs_model::SectionProps;

fn paragraphs(flow: &Flow) -> impl Iterator<Item = &Para> {
    flow.blocks.iter().filter_map(|block| match block {
        FBlock::Paragraph(p) => Some(p.as_ref()),
        _ => None,
    })
}

#[test]
fn section_structure_and_control_spaces() {
    let input = r"\title{Field notes}\author{Rosa \and Ana}
\begin{document}\maketitle
\part{Cliffs}\section*{Birds}
\ref{one\  two} and \textbf{three}\par
\begin{enumerate}\item First\begin{itemize}\item Café\end{itemize}\end{enumerate}
\end{document}ignored";
    let parsed = parse(input);
    let rows = paragraphs(&parsed).collect::<Vec<_>>();
    assert_eq!(
        rows.iter().map(|p| p.text()).collect::<Vec<_>>(),
        ["Field notes", "Rosa Ana", "Cliffs", "Birds", "one two and three", "First", "Café"]
    );
    assert_eq!((rows[2].kind, rows[3].kind), (Kind::Heading(1), Kind::Heading(2)));
    assert!(matches!(rows[4].inlines.last(),Some(Inline::Text(t,f)) if t=="three" && f.bold));
    assert_eq!(rows[5].list.map(|list| (list.level, list.ordered)), Some((0, true)));
    assert_eq!(rows[6].list.map(|list| (list.level, list.ordered)), Some((1, false)));
}

#[test]
fn table_keeps_equations_spans_and_escaped_separators() -> Result<(), String> {
    let src = r"\begin{tabular}{*{3}{p{18pt}}}
    \multirow{2}{*}{A\&B} & \multicolumn{2}{c}{\textbf{C}} \\*[2pt]
    & $t^3$ & right\\
    \end{tabular}";
    let mut flow = parse(src);
    for _ in 0..2 {
        let [FBlock::Grid(table)] = flow.blocks.as_slice() else { return Err("expected a single table".into()) };
        assert_eq!(table.widths, [30.; 3]);
        assert!(table.borderless);
        assert_eq!(table.rows[0][0].text(), "A&B");
        assert!(table.rows[1][0].covered);
        assert_eq!(table.rows[0][1].colspan, 2);
        assert!(matches!(&table.rows[1][1].blocks[0],FBlock::Paragraph(p) if matches!(&p.inlines[0],Inline::Equation{linear,..} if linear=="t^3")));
        flow = parse(&write::article(&flow));
    }
    Ok(())
}

#[test]
fn literal_text_cannot_terminate_the_code_block_or_supply_a_link() {
    let mut literal = Para::new(Kind::Code);
    literal.push_text("\\end{verba\u{7}tim}^^^5c", &Fmt::default());
    let mut body = Para::default();
    for url in ["java\nscript:run", "file:///etc/hosts", r"https://example.org/\input{x}"] {
        body.push_text("visible", &Fmt { link: Some(url.into()), ..Fmt::default() });
    }
    let output = write::article(&Flow { blocks: vec![FBlock::paragraph(literal), FBlock::paragraph(body)], ..Flow::default() });
    assert_eq!(output.matches("\\end{verbatim}").count(), 1);
    assert_eq!(output.matches("visible").count(), 3);
    assert_eq!(output.matches("\\href").count(), 1);
    for bad in ["^^", "script:", "file:", "\\input"] {
        assert!(!output.contains(bad), "{bad}");
    }
}

#[test]
fn extension_dispatch_applies_the_requested_sheet() -> Result<(), String> {
    let page = SectionProps { page_w: 411., page_h: 672., ..SectionProps::default() };
    for extension in [".Tex", "LATEX", "ltx"] {
        let doc = crate::import_on(extension, b"Sheet", &page).ok_or("unregistered extension")??;
        assert_eq!((doc.last_section.page_w, doc.last_section.page_h), (411., 672.));
    }
    Ok(())
}

#[test]
fn nested_braces_and_column_repeats_stop_at_structural_limits() {
    let spec = format!("{}c{}", "*{999}{".repeat(1000), "}".repeat(1000));
    let input = format!(r"\begin{{tabular}}{{{spec}}}{}inside{}\\\end{{tabular}}", r"\multicolumn{1}{c}{".repeat(1000), "}".repeat(1000));
    assert!(matches!(parse(&input).blocks.first(),Some(FBlock::Grid(t)) if t.rows.len()==1 && t.rows[0][0].text().contains("inside")));
}

#[test]
fn bookmark_limit_resets_when_visible_text_advances() {
    let mut source = String::new();
    for number in 0..1000 {
        source.push_str(&format!("\\label{{L{number}}} "));
    }
    source.push_str(r"A\label{another}B");
    let doc = parse(&source);
    let anchors = paragraphs(&doc)
        .flat_map(|p| &p.inlines)
        .filter_map(|run| match run {
            Inline::Anchor(id) => Some(id.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(anchors.len(), 65);
    assert_eq!(&anchors[63..], ["L63", "another"]);
}

#[test]
fn bookmarks_preserve_word_separation() {
    for value in [r"left\label{x} right", r"left \label{x} right", r"left\label{x} \label{y} right", r"left \label{x}right"] {
        assert_eq!(paragraphs(&parse(value)).map(Para::text).collect::<Vec<_>>(), ["left right"], "{value}");
    }
}
