use std::collections::HashSet;
use std::fmt::Write;
use std::path::Path;
use std::process::Command;

use anyhow::{Result, bail, ensure};
use serde::Deserialize;

#[derive(Deserialize)]
struct Snapshot {
    commands: Vec<[String; 3]>,
}

// The family describes the object a macro acts on, independent of the UI tab.
fn family(command: &str) -> Result<&'static str> {
    Ok(match command.split('.').next().unwrap_or_default() {
        "addins" => "Extension management",
        "arrange" => "Object placement",
        "canvas" => "Drawing surface",
        "caret" => "Cursor motion",
        "chart" => "Chart data and appearance",
        "defaults" => "Session preferences",
        "design" => "Document appearance",
        "developer" => "Form fields",
        "document" => "Document contents",
        "draw" => "Pen strokes",
        "edit" => "Editing operations",
        "equation" => "Math notation",
        "fields" => "Dynamic content",
        "file" => "Document files",
        "font" => "Typeface settings",
        "format" => "Character styling",
        "hf" => "Page margins and numbering",
        "insert" => "New content",
        "layout" => "Page geometry",
        "link" => "Link targets",
        "list" => "List items",
        "mailings" => "Recipient data",
        "object" => "Embedded objects",
        "outline" => "Heading hierarchy",
        "para" => "Paragraph settings",
        "picture" => "Image adjustments",
        "proof" => "Writing checks",
        "qrCode" => "QR codes",
        "readAloud" => "Spoken text",
        "references" => "Sources and indexes",
        "review" => "Editorial review",
        "select" => "Selection range",
        "shape" => "Shape appearance",
        "smartArt" => "Diagram elements",
        "styles" => "Named styles",
        "table" => "Rows and cells",
        "text" => "Text input",
        "tools" => "Editor services",
        "view" => "Display settings",
        "wordArt" => "Decorative text",

        _ => bail!("Unknown command family for {command}"),
    })
}

type Action<'a> = (&'a str, &'a str, &'a str);

// Host capabilities without a command handler remain visible in parity().
const UNAVAILABLE: &[Action] = &[
    ("tools.dictate", "Home", "Transcribe speech"),
    ("addins.get", "Insert", "Browse extensions"),
    ("insert.onlinePicture", "Insert", "Find an image on the web"),
    ("insert.model3d", "Insert", "Import a 3D object"),
    ("insert.screenshot", "Insert", "Capture a window"),
    ("insert.video", "Insert", "Embed a web video"),
    ("insert.inkEquation", "Insert", "Write a formula by hand"),
    (
        "draw.inkToMath",
        "Draw",
        "Recognize a handwritten expression",
    ),
    ("review.translate", "Review", "Translate selected text"),
    (
        "review.blockAuthors",
        "Review",
        "Restrict simultaneous editing",
    ),
    ("view.readLayout", "Reading", "Arrange the reading window"),
];

// Additional entry points and parameter-specific actions.
const VARIANTS: &[Action] = &[
    ("file.properties", "View", "Inspect document metadata"),
    ("file.accessibility", "File", "Run accessibility inspection"),
    ("table.draw", "Table Layout", "Sketch cell boundaries"),
    ("insert.canvas", "Draw", "Start a drawing surface"),
    (
        "insert.crossReference",
        "References",
        "Link to another document location",
    ),
    ("review.newComment", "Insert", "Annotate selection"),
    (
        "insert.editHeader",
        "Header & Footer",
        "Move into the page header",
    ),
    (
        "insert.editFooter",
        "Header & Footer",
        "Move into the page footer",
    ),
    ("insert.equation", "Equation", "Start a formula"),
    (
        "insert.inkEquation",
        "Equation",
        "Open the handwriting panel",
    ),
    ("review.language", "Tools", "Choose a dictionary language"),
    ("review.deleteComment", "Review", "Clear every comment"),
    (
        "review.deleteComment",
        "Review",
        "Clear resolved discussions",
    ),
    ("equation.inputFormat", "Equation", "Use UnicodeMath input"),
    ("equation.inputFormat", "Equation", "Use LaTeX input"),
    ("shape.fill", "Shape Format", "Apply a color gradient"),
    ("equation.insertStructure", "Equation", "Insert a fraction"),
    (
        "equation.insertStructure",
        "Equation",
        "Insert a subscript or superscript",
    ),
    ("equation.insertStructure", "Equation", "Insert a root"),
    ("equation.insertStructure", "Equation", "Insert an integral"),
    (
        "equation.insertStructure",
        "Equation",
        "Insert a sum or product",
    ),
    ("equation.insertStructure", "Equation", "Insert delimiters"),
    (
        "equation.insertStructure",
        "Equation",
        "Insert a named function",
    ),
    (
        "equation.insertStructure",
        "Equation",
        "Insert a math accent",
    ),
    (
        "equation.insertStructure",
        "Equation",
        "Insert a limit or logarithm",
    ),
    ("equation.insertStructure", "Equation", "Insert an operator"),
    ("equation.insertStructure", "Equation", "Insert a matrix"),
];

fn directory(commands: &[[String; 3]]) -> Result<String> {
    let mut known = HashSet::new();
    let mut rows = Vec::new();
    let actions = commands
        .iter()
        .map(|[id, location, name]| (id.as_str(), location.as_str(), name.as_str()))
        .chain(UNAVAILABLE.iter().copied());
    for (id, location, name) in actions {
        ensure!(
            known.insert(id),
            "Duplicate command or stale host capability: {id}"
        );
        rows.push(row(id, location, name)?);
    }
    for &(id, location, name) in VARIANTS {
        ensure!(
            known.contains(id),
            "Missing handler or host capability for {id}"
        );
        rows.push(row(id, location, name)?);
    }
    rows.sort_unstable();
    let mut result = String::new();
    for (tab, group, name, id) in rows {
        writeln!(result, "{tab}|{group}|{name}|{id}")?;
    }
    Ok(result)
}

fn row<'a>(
    id: &'a str,
    location: &'a str,
    name: &'a str,
) -> Result<(&'a str, &'static str, &'a str, &'a str)> {
    let tab = location.split_once(" › ").map_or(location, |(tab, _)| tab);
    let group = family(id)?;
    for field in [tab, group, name, id] {
        ensure!(
            !field.trim().is_empty()
                && !field.contains([
                    '|', '\n', '\r', '\u{b}', '\u{c}', '\u{1c}', '\u{1d}', '\u{1e}', '\u{85}',
                    '\u{2028}', '\u{2029}'
                ]),
            "Invalid catalog field for {id:?}"
        );
    }
    Ok((tab, group, name, id))
}

pub(super) fn generate(root: &Path, check: bool) -> Result<()> {
    let json = super::output(Command::new("cargo").current_dir(root).args([
        "run",
        "--offline",
        "--locked",
        "--quiet",
        "-p",
        "skaf-docs-engine",
        "--example",
        "catalog_snapshot",
    ]))?;
    let snapshot: Snapshot = serde_json::from_str(&json)?;
    let data = directory(&snapshot.commands)?;
    super::write(
        &root.join("engines/docs/src/catalog.txt"),
        data.as_bytes(),
        check,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_validates_records_before_serializing() {
        assert_eq!(
            row("text.test", "Home › Edit", "Type").unwrap(),
            ("Home", "Text input", "Type", "text.test")
        );
        for label in ["", "a|b", "a\nb", "a\rb", "a\u{2028}b"] {
            assert!(row("text.test", "Home", label).is_err());
        }
        assert!(row("unknown.test", "Home", "Type").is_err());
        let duplicate = ["insert.model3d", "Home", "Insert"].map(String::from);
        assert!(
            directory(&[duplicate])
                .unwrap_err()
                .to_string()
                .contains("Duplicate")
        );
        assert!(
            directory(&[])
                .unwrap_err()
                .to_string()
                .contains("Missing handler")
        );
    }
}
