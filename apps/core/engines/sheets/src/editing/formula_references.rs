use std::ops::Range;

use gridcraft_engine::formula::{
    Anchor, Expr, RefKind, Reference, SheetSel,
    lexer::{Tok, Token, tokenize},
    parse, print,
};

use super::Coord;

#[derive(Clone, Debug)]
pub struct FormulaReference {
    pub span: Range<usize>,
    pub syntax: FormulaReferenceSyntax,
}

#[derive(Clone, Debug)]
pub struct FormulaReferenceSyntax(Expr);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormulaReferenceKind {
    Cells,
    Rows,
    Columns,
}

impl FormulaReferenceSyntax {
    pub fn direct(&self) -> Option<(Option<&str>, Coord, Coord, FormulaReferenceKind)> {
        let Expr::Ref(reference) = &self.0 else {
            return None;
        };
        let sheet = match &reference.sheet {
            SheetSel::Current => None,
            SheetSel::Named(name) => Some(name.as_str()),
            SheetSel::Span(..) => return None,
        };
        let kind = match reference.kind {
            RefKind::Cell(_) | RefKind::Range(..) => FormulaReferenceKind::Cells,
            RefKind::Rows(..) => FormulaReferenceKind::Rows,
            RefKind::Cols(..) => FormulaReferenceKind::Columns,
        };
        let range = reference.range();
        Some((
            sheet,
            (range.start.row, range.start.col),
            (range.end.row, range.end.col),
            kind,
        ))
    }

    pub fn name(&self) -> Option<&str> {
        match &self.0 {
            Expr::Name(name) => Some(name),
            _ => None,
        }
    }

    /// Change the addressed cells while preserving the qualifier and absolute address markers.
    pub fn relocate(&self, first: Coord, last: Coord) -> Option<String> {
        let Expr::Ref(reference) = &self.0 else {
            return None;
        };
        let at = |original: Anchor, (row, col)| Anchor {
            row,
            col,
            ..original
        };
        let oriented = |reverse, low, high| if reverse { (high, low) } else { (low, high) };
        let kind = match reference.kind {
            RefKind::Cell(anchor) if first == last => RefKind::Cell(at(anchor, first)),
            RefKind::Cell(anchor) => RefKind::Range(at(anchor, first), at(anchor, last)),
            RefKind::Range(a, b) => {
                let (r1, r2) = oriented(a.row > b.row, first.0, last.0);
                let (c1, c2) = oriented(a.col > b.col, first.1, last.1);
                RefKind::Range(at(a, (r1, c1)), at(b, (r2, c2)))
            }
            RefKind::Rows(a, a_fixed, b, b_fixed) => {
                let (a, b) = oriented(a > b, first.0, last.0);
                RefKind::Rows(a, a_fixed, b, b_fixed)
            }
            RefKind::Cols(a, a_fixed, b, b_fixed) => {
                let (a, b) = oriented(a > b, first.1, last.1);
                RefKind::Cols(a, a_fixed, b, b_fixed)
            }
        };
        Some(print(&Expr::Ref(Reference {
            sheet: reference.sheet.clone(),
            kind,
        })))
    }
}

/// Direct references and names in an Excel formula draft, with UTF-8 byte spans.
/// Tokenizing the draft keeps text literals and structured references out of the
/// range finder and lets it work even while the user is still typing an expression.
pub fn formula_reference_spans(draft: &str) -> Vec<FormulaReference> {
    use Tok::{Colon, Number, Sheet, Space, Struct, Word};
    let Some(formula) = draft.strip_prefix('=') else {
        return Vec::new();
    };
    if formula.len() > 8192 {
        return Vec::new();
    }
    let Ok(tokens) = tokenize(formula) else {
        return Vec::new();
    };
    let tokens = tokens
        .into_iter()
        .filter(|token| token.tok != Space)
        .collect::<Vec<_>>();
    let endpoint = |index| {
        let mut index = index;
        if matches!(tokens.get(index), Some(Token { tok: Sheet(..), .. })) {
            index += 1;
        }
        matches!(
            tokens.get(index),
            Some(Token {
                tok: Word(_) | Number(_),
                ..
            })
        )
        .then_some(index)
    };
    let mut references = Vec::new();
    let mut index = 0;
    while index < tokens.len() {
        let Some(first) = endpoint(index) else {
            index += 1;
            continue;
        };
        let last = if matches!(tokens.get(first + 1), Some(Token { tok: Colon, .. })) {
            endpoint(first + 2).unwrap_or(first)
        } else {
            first
        };
        let start = tokens[index].start;
        let end = tokens[last].end;
        let structured = matches!(tokens.get(last + 1), Some(Token { tok: Struct(_), .. }))
            || index
                .checked_sub(1)
                .and_then(|previous| tokens.get(previous))
                .is_some_and(|previous| previous.end == start && matches!(previous.tok, Struct(_)));
        if !structured
            && let Ok(syntax @ (Expr::Ref(_) | Expr::Name(_))) = parse(&formula[start..end])
        {
            references.push(FormulaReference {
                span: start + 1..end + 1,
                syntax: FormulaReferenceSyntax(syntax),
            });
        }
        index = last + 1;
    }
    references
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_typed_references_and_names_without_marking_literals_functions_or_tables() {
        let draft = r#"=SUM($B$2:C3,'My Sheet'!$D4,A1,"A7",Budget,Table1[Amount],$3:5,$B:D)+"#;
        let spans = formula_reference_spans(draft);
        let tokens = spans
            .iter()
            .map(|reference| &draft[reference.span.clone()])
            .collect::<Vec<_>>();
        assert_eq!(
            tokens,
            ["$B$2:C3", "'My Sheet'!$D4", "A1", "Budget", "$3:5", "$B:D"]
        );
        assert_eq!(spans[3].syntax.name(), Some("Budget"));
        assert_eq!(
            spans[4].syntax.direct().unwrap().3,
            FormulaReferenceKind::Rows
        );
        assert_eq!(
            spans[5].syntax.direct().unwrap().3,
            FormulaReferenceKind::Columns
        );
        assert_eq!(
            spans[1].syntax.relocate((5, 4), (5, 4)).as_deref(),
            Some("'My Sheet'!$E6")
        );
        assert_eq!(
            spans[0].syntax.relocate((1, 2), (3, 3)).as_deref(),
            Some("$C$2:D4")
        );
    }
}
