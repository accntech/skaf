use gridcraft_engine::formula::{quote_sheet, same_name};
use xml_tree::{El, Node};

use crate::Error;

pub(super) fn validate(
    name: &str,
    others: impl Iterator<Item = impl AsRef<str>>,
) -> Result<(), Error> {
    if name.trim().is_empty() {
        return Err(Error::Edit("Enter a worksheet name."));
    }
    if name.chars().count() > 31 {
        return Err(Error::Edit(
            "Use 31 characters or fewer for a worksheet name.",
        ));
    }
    if name.contains(['/', '\\', '?', '*', ':', '[', ']'])
        || name
            .chars()
            .any(|c| c.is_control() || !xml_tree::is_xml_char(c))
    {
        return Err(Error::Edit(
            "Worksheet names cannot contain / \\ ? * : [ ] or control characters.",
        ));
    }
    if name.starts_with('\'') || name.ends_with('\'') {
        return Err(Error::Edit(
            "A worksheet name cannot start or end with an apostrophe.",
        ));
    }
    if same_name(name, "History") {
        return Err(Error::Edit("History is a reserved worksheet name."));
    }
    if others
        .into_iter()
        .any(|other| same_name(name, other.as_ref()))
    {
        return Err(Error::Edit("A worksheet with that name already exists."));
    }
    Ok(())
}

pub(super) fn rewrite_reference(source: &str, names: &[(&str, &str)]) -> Option<String> {
    use gridcraft_engine::formula::lexer::{Tok, tokenize};

    if names.is_empty() || !source.contains('!') {
        return None;
    }
    let lookup = |value: &str| {
        names
            .iter()
            .find(|(old, _)| same_name(old, value))
            .map(|(_, new)| *new)
    };
    let body = source.strip_prefix('=').unwrap_or(source);
    let tokens = tokenize(body).ok()?;
    let offset = source.len() - body.len();
    let mut output = String::new();
    let mut written = 0;
    for (index, token) in tokens.iter().enumerate() {
        let Tok::Sheet(first, last) = &token.tok else {
            continue;
        };
        // An adjacent [workbook] token identifies an external reference.
        if index > 0
            && tokens[index - 1].end == token.start
            && matches!(tokens[index - 1].tok, Tok::Struct(_))
        {
            continue;
        }
        let new_first = lookup(first);
        let new_last = last.as_deref().and_then(lookup);
        if new_first.is_none() && new_last.is_none() {
            continue;
        }
        output.push_str(&source[written..offset + token.start]);
        let first = new_first.unwrap_or(first);
        if let Some(last) = last {
            let last = new_last.unwrap_or(last);
            output.push('\'');
            output.push_str(&first.replace('\'', "''"));
            output.push(':');
            output.push_str(&last.replace('\'', "''"));
            output.push('\'');
        } else {
            output.push_str(&quote_sheet(first));
        }
        output.push('!');
        written = offset + token.end;
    }
    if written == 0 {
        return None;
    }
    output.push_str(&source[written..]);
    Some(output)
}

pub(super) fn rewrite_elements(element: &mut El, names: &[(&str, &str)]) -> bool {
    let mut changed = false;
    match element.local() {
        "f"
        | "formula"
        | "formula1"
        | "formula2"
        | "definedName"
        | "calculatedColumnFormula"
        | "totalsRowFormula" => {
            if let Some(value) = rewrite_reference(&element.text(), names) {
                element.children = vec![Node::Text(value)];
                changed = true;
            }
        }
        "hyperlink" if !element.attrs.iter().any(|(key, _)| key.ends_with(":id")) => {
            if let Some(value) = element.attr("location").and_then(|value| {
                let body = value.strip_prefix('#').unwrap_or(value);
                rewrite_reference(body, names)
                    .map(|output| format!("{}{output}", &value[..value.len() - body.len()]))
            }) {
                element.set_attr("location", value);
                changed = true;
            }
        }
        "cameraTool" => {
            if let Some(value) = element
                .attr("cellRange")
                .and_then(|value| rewrite_reference(value, names))
            {
                element.set_attr("cellRange", value);
                changed = true;
            }
        }
        "worksheetSource" if !element.attrs.iter().any(|(key, _)| key.ends_with(":id")) => {
            if let Some((_, new)) = element
                .attr("sheet")
                .and_then(|name| names.iter().find(|(old, _)| same_name(name, old)))
            {
                element.set_attr("sheet", *new);
                changed = true;
            }
        }
        _ => {}
    }
    for child in element.elements_mut() {
        changed |= rewrite_elements(child, names);
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::rewrite_reference;

    #[test]
    fn rename_only_rewrites_local_sheet_qualifiers() {
        assert_eq!(
            rewrite_reference(
                r#"=SUM(Old!$A$1,'Old:Other'!B2,[1]Old!A1,'[2]Old'!A1,"Old!A1",#REF!)"#,
                &[("Old", "O'Brien"), ("Other", "Old"), ("REF", "Example")],
            )
            .as_deref(),
            Some(r#"=SUM('O''Brien'!$A$1,'O''Brien:Old'!B2,[1]Old!A1,'[2]Old'!A1,"Old!A1",#REF!)"#)
        );
    }
}
