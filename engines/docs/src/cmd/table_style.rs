//! Edit table styles and apply the resulting style to the table at the caret.

use std::{collections::HashMap, sync::Arc};

use serde::Deserialize;
use serde_json::{Value, json};
use skaf_docs_model::Block;
use skaf_docs_model::props::{Align, Border, BorderStyle, Borders, Rgb, TextColor, Underline, VAlign};
use skaf_docs_model::styles::{PartFormat, Style, StyleKind, TablePart, TableStyleParts, TableStyleProps, is_normal_table_name};

use crate::{CmdError, CmdResult, CommandSpec, Session, p};

use TablePart as Part;

pub const PARTS: [(&str, TablePart); 23] = [
    ("wholeTable", Part::WholeTable),
    ("headerRow", Part::FirstRow),
    ("firstRow", Part::FirstRow),
    ("lastRow", Part::LastRow),
    ("totalRow", Part::LastRow),
    ("firstColumn", Part::FirstCol),
    ("firstCol", Part::FirstCol),
    ("lastColumn", Part::LastCol),
    ("lastCol", Part::LastCol),
    ("bandedRows", Part::Band1Horz),
    ("band1Horz", Part::Band1Horz),
    ("band2Horz", Part::Band2Horz),
    ("bandedColumns", Part::Band1Vert),
    ("band1Vert", Part::Band1Vert),
    ("band2Vert", Part::Band2Vert),
    ("neCell", Part::NeCell),
    ("nwCell", Part::NwCell),
    ("seCell", Part::SeCell),
    ("swCell", Part::SwCell),
    ("topRightCell", Part::NeCell),
    ("topLeftCell", Part::NwCell),
    ("bottomRightCell", Part::SeCell),
    ("bottomLeftCell", Part::SwCell),
];

pub fn part_named(name: &str) -> Option<TablePart> {
    PARTS.iter().find_map(|(label, part)| label.eq_ignore_ascii_case(name).then_some(*part))
}

macro_rules! parameters {
    ($identity:literal) => {
        concat!(
            "{", $identity,
            r#", "basedOn"?: string, "apply"?: bool, "bandSize"?: n (rows per band), "para"?: ParaProps, "part"?: part name, "parts"?: [Part with "part"], "<part>"?: Part for wholeTable, headerRow|firstRow, lastRow|totalRow, firstColumn|firstCol, lastColumn|lastCol, bandedRows|band1Horz, band2Horz, bandedColumns|band1Vert, band2Vert, nwCell, neCell, swCell, seCell}"#,
            r#" Part fields: "fill", "color", "borderColor" as RRGGBB or null, "font" as name or null, "size" and "borderWidth" in points, "bold" and "italic" as booleans, "underline" as boolean or style name, "align" and "vAlign" as names or null, "cellAlign" as one of nine cell alignments or null, and "borders" as boolean, null, an Edges object or a list of Edges objects."#,
            r#" Edges fields: "edges" as all, none, outside, inside, top, bottom, left, right, insideH or insideV, "style" as single, double, dotted, dashed, dotDash, thick, triple, wave or none, "width" in points, "color" as RRGGBB or null."#,
        )
    };
}

pub fn specs() -> Vec<CommandSpec> {
    type Handler = fn(&mut Session, &Value) -> CmdResult;
    let entries: [(&str, &str, Handler, &str); 3] = [
        ("table.newStyle", "Create table style", create, parameters!(r#""name": string"#)),
        ("table.modifyStyle", "Revise table style", modify, parameters!(r#""style"?: string, "name"?: string"#)),
        ("table.deleteStyle", "Remove table style", remove, r#"{"style"?: string (the current table's style by default)}"#),
    ];
    entries.into_iter().map(|(id, label, action, args)| CommandSpec::new(id, label, "Table Design › Table Styles", action).params(args)).collect()
}

fn lookup<'a>(session: &'a Session, name: &str) -> Option<&'a Style> {
    let mut by_name = None;
    for style in session.doc.styles.styles.iter().filter(|entry| entry.kind == StyleKind::Table) {
        if style.id == name {
            return Some(style);
        }
        if by_name.is_none() && style.name.eq_ignore_ascii_case(name) {
            by_name = Some(style);
        }
    }
    by_name
}

pub fn table_style_id(session: &Session, name: &str) -> Option<String> {
    lookup(session, name).map(|style| style.id.clone())
}

fn resolve_style<'a>(session: &'a Session, name: &str) -> Result<&'a Style, CmdError> {
    lookup(session, name).ok_or_else(|| CmdError::Params(format!("no table style `{name}`")))
}

pub(crate) fn check_normal_table_name(session: &Session, name: &str, id: Option<&str>) -> Result<(), CmdError> {
    if !is_normal_table_name(name) || id.and_then(|id| session.doc.styles.get(id)).is_some_and(Style::is_normal_table) {
        return Ok(());
    }
    Err(CmdError::Failed(format!("Choose a name other than `{name}`, which belongs to the built-in Normal Table style.")))
}

fn existing_id<'a>(session: &'a Session, args: &Value) -> Result<&'a str, CmdError> {
    if let Some(requested) = p::str(args, "style") {
        return Ok(&resolve_style(session, requested)?.id);
    }
    let caret = &session.sel.drag.end;
    let found = caret.path.cell().and_then(|(path, _, _)| session.doc.table(caret.story, &path)).and_then(|table| table.props.style.as_deref());
    found.ok_or_else(|| CmdError::Disabled("Place the cursor in a styled table.".into()))
}

fn style_for_create(session: &Session, args: &Value, name: &str) -> Result<Style, CmdError> {
    if name.is_empty() {
        return Err(CmdError::Params("Provide a nonempty name.".into()));
    }
    let sheet = &session.doc.styles;
    if sheet.find(name).is_some() {
        return Err(CmdError::Failed(format!("Choose a different style name. The name `{name}` already exists.")));
    }
    check_normal_table_name(session, name, None)?;
    let base = match p::str(args, "basedOn") {
        Some(label) => Some(resolve_style(session, label)?),
        None => lookup(session, "TableGrid").or_else(|| lookup(session, "TableNormal")),
    };
    let inherited = base.and_then(|parent| sheet.table_style(&parent.id)).map(|style| style.parts).unwrap_or_default();
    let bands = TableStyleParts {
        band_size: inherited.band_size.is_none().then_some(1),
        col_band_size: inherited.col_band_size.is_none().then_some(1),
        ..Default::default()
    };
    let mut style = Style {
        kind: StyleKind::Table,
        name: name.into(),
        id: sheet.new_id(name),
        based_on: base.map(|base| base.id.clone()),
        table: (bands.band_size.is_some() || bands.col_band_size.is_some()).then_some(bands),
        priority: Some(99),
        ..Default::default()
    };
    configure(&mut style, args)?;
    Ok(style)
}

fn permits_parent(session: &Session, child: &str, parent: &str) -> bool {
    let mut entries = HashMap::with_capacity(session.doc.styles.styles.len());
    for style in &session.doc.styles.styles {
        entries.entry(style.id.as_str()).or_insert(style.based_on.as_deref());
    }
    let mut current = parent;
    while current != child {
        match entries.remove(current).flatten() {
            Some(parent) => current = parent,
            None => return true,
        }
    }
    false
}

fn style_for_modify(session: &Session, args: &Value, rename: bool) -> Result<Style, CmdError> {
    let id = existing_id(session, args)?;
    let mut result = session.doc.styles.get(id).cloned().ok_or_else(|| CmdError::Params("The requested style was not found.".into()))?;
    if rename && let Some(name) = p::str(args, "name").map(str::trim).filter(|name| !name.is_empty()) {
        if session.doc.styles.name_taken(id, name) {
            return Err(CmdError::Failed(format!("Choose a different style name. The name `{name}` already exists.")));
        }
        check_normal_table_name(session, name, Some(id))?;
        result.name = name.to_owned();
    }
    if let Some(name) = p::str(args, "basedOn") {
        let parent = &resolve_style(session, name)?.id;
        if !permits_parent(session, id, parent) {
            return Err(CmdError::Params("Choose another style as the base.".into()));
        }
        result.based_on = Some(parent.clone());
    }
    configure(&mut result, args)?;
    Ok(result)
}

fn create(session: &mut Session, args: &Value) -> CmdResult {
    let style = style_for_create(session, args, p::req_str(args, "name")?.trim())?;
    save_style(session, style, p::bool(args, "apply").unwrap_or(true))
}

fn modify(session: &mut Session, args: &Value) -> CmdResult {
    let style = style_for_modify(session, args, true)?;
    save_style(session, style, p::bool(args, "apply").unwrap_or(false))
}

fn save_style(session: &mut Session, style: Style, apply: bool) -> CmdResult {
    let id = style.id.clone();
    Arc::make_mut(&mut session.doc.styles).upsert(style);
    session.dirty = true;
    if apply && let Some((path, _, _)) = session.sel.drag.end.path.cell() {
        let story = session.sel.drag.end.story;
        session.doc.table_mut(story, &path)?.props.style = Some(id.clone());
        super::table::touch_cells(session, &path)?;
    }
    Ok(json!({"id": id}))
}

pub fn preview(session: &Session, args: &Value) -> Option<TableStyleProps> {
    args.as_object()?;
    let style = if p::str(args, "style").is_some() {
        style_for_modify(session, args, false).ok()?
    } else {
        style_for_create(session, args, "\u{1}preview").ok()?
    };
    let id = style.id.clone();
    let mut working = session.doc.styles.as_ref().clone();
    working.upsert(style);
    working.table_style(&id)
}

fn remove(session: &mut Session, args: &Value) -> CmdResult {
    let id = existing_id(session, args)?.to_owned();
    delete(session, &id)
}

pub fn is_builtin_table_style(style: &Style) -> bool {
    style.builtin
        || ["TableGrid", "TableNormal"].iter().any(|id| style.id.eq_ignore_ascii_case(id))
        || ["Table Grid", "Normal Table", "Table Normal"].iter().any(|label| style.name.eq_ignore_ascii_case(label))
}

pub fn delete(session: &mut Session, id: &str) -> CmdResult {
    let sheet = &session.doc.styles;
    let index = sheet.styles.iter().position(|style| style.id == id).ok_or_else(|| CmdError::Params("The requested style was not found.".into()))?;
    let style = &sheet.styles[index];
    if style.kind != StyleKind::Table {
        return Err(CmdError::Params(format!("Choose a table style. `{}` names another kind of style.", style.name)));
    }
    if is_builtin_table_style(style) {
        return Err(CmdError::Failed(format!("The built-in table style `{}` cannot be deleted.", style.name)));
    }
    let sheet = Arc::make_mut(&mut session.doc.styles);
    let base = sheet.styles.remove(index);
    let mut rebased = Vec::new();
    for inheritor in &mut sheet.styles {
        if inheritor.based_on.as_deref() == Some(id) {
            fold_parent(inheritor, &base);
            rebased.push(inheritor.id.clone());
        }
    }

    let fallback = table_style_id(session, "TableGrid");
    let mut spaces = std::iter::once(&mut session.doc.body).chain(session.doc.parts.values_mut().map(|part| &mut part.blocks));
    let tables: usize = spaces.by_ref().map(|blocks| replace_styles(blocks, id, fallback.as_deref())).sum();
    session.dirty = true;
    Ok(json!({"deleted": id, "tables": tables, "rebased": rebased}))
}

fn fold_parent(child: &mut Style, parent: &Style) {
    let mut paragraph = parent.para.clone();
    paragraph.overlay(&child.para);
    child.para = paragraph;

    let mut character = parent.chr.clone();
    character.overlay(&child.chr);
    child.chr = character;
    if child.kind == StyleKind::Table {
        let mut regions = parent.table.clone().unwrap_or_default();
        if let Some(overrides) = &child.table {
            regions.overlay(overrides);
        }
        child.table = (regions != TableStyleParts::default()).then_some(regions);
    }
    child.based_on.clone_from(&parent.based_on);
}

const STYLE_REWRITE_DEPTH: usize = 32;

fn replace_styles(blocks: &mut [Arc<Block>], from: &str, to: Option<&str>) -> usize {
    let mut count = 0;
    for block in blocks {
        if let Some((replacement, changed)) = restyled(block, from, to, STYLE_REWRITE_DEPTH) {
            *block = replacement;
            count += changed;
        }
    }
    count
}

/// Visit each subtree once and only copy a table if its own style or a nested table changes.
fn restyled(block: &Arc<Block>, from: &str, to: Option<&str>, remaining: usize) -> Option<(Arc<Block>, usize)> {
    let original = block.as_table()?;
    let mut table = None;
    let mut count = 0;
    if original.props.style.as_deref() == Some(from) {
        let mut changed = original.clone();
        changed.props.style = to.map(str::to_owned);
        table = Some(changed);
        count += 1;
    }
    if remaining != 0 {
        for (r, row) in original.rows.iter().enumerate() {
            for (c, cell) in row.cells.iter().enumerate() {
                for (n, nested) in cell.blocks.iter().enumerate() {
                    if let Some((child, changed)) = restyled(nested, from, to, remaining - 1) {
                        table.get_or_insert_with(|| original.clone()).rows[r].cells[c].blocks[n] = child;
                        count += changed;
                    }
                }
            }
        }
    }
    table.map(|table| (Arc::new(Block::Grid(table)), count))
}

// Table-region properties use one catalogue for decoding and error reporting.
// Declaration order preserves the diagnostic when several fields lack a part.
macro_rules! region_fields {
    ($( $field:ident => $name:literal ),+ $(,)?) => {
        #[derive(Clone, Copy)]
        enum RegionField { $($field),+ }

        impl RegionField {
            const ALL: [Self; [$($name),+].len()] = [$(Self::$field),+];

            fn name(self) -> &'static str {
                match self { $(Self::$field => $name),+ }
            }
        }
    };
}

region_fields! {
    Fill => "fill",
    Font => "font",
    Size => "size",
    Bold => "bold",
    Italic => "italic",
    Underline => "underline",
    Color => "color",
    Align => "align",
    Vertical => "vAlign",
    CellAlign => "cellAlign",
    Borders => "borders",
    BorderColor => "borderColor",
    BorderWidth => "borderWidth",
}

struct RegionPatch<'a>([Option<&'a Value>; RegionField::ALL.len()]);

impl<'a> RegionPatch<'a> {
    fn read(args: &'a Value) -> Self {
        Self(RegionField::ALL.map(|field| args.get(field.name())))
    }

    fn get(&self, field: RegionField) -> Option<&'a Value> {
        self.0[field as usize]
    }

    fn unscoped(&self) -> Option<&'static str> {
        RegionField::ALL.into_iter().find(|&field| self.get(field).is_some()).map(RegionField::name)
    }

    fn name(&self, field: RegionField) -> Result<Option<Option<&'a str>>, CmdError> {
        match self.get(field) {
            None => Ok(None),
            Some(Value::Null) => Ok(Some(None)),
            Some(Value::String(text)) => Ok(Some(Some(text))),
            _ => Err(CmdError::Params(format!("`{key}` is a name or null", key = field.name()))),
        }
    }

    fn color(&self, field: RegionField) -> Result<Option<Rgb>, CmdError> {
        color(self.get(field), field.name())
    }
}

fn configure(style: &mut Style, args: &Value) -> Result<(), CmdError> {
    for (name, part) in PARTS {
        if let Some(raw) = args.get(name) {
            update(style, part, raw)?;
        }
    }
    if let Some(selected) = args.get("part") {
        let name = selected.as_str().ok_or_else(|| CmdError::Params("Name the part in `part`.".into()))?;
        update(style, named_region(name)?, args)?;
    } else if let Some(field) = RegionPatch::read(args).unscoped() {
        return Err(CmdError::Params(format!("`{field}` is a part field: give `part`, or put it in a part (`wholeTable`, `headerRow`…)")));
    }
    if let Some(children) = args.get("parts") {
        let children = children.as_array().ok_or_else(|| CmdError::Params("Supply the parts as a list in `parts`.".into()))?;
        for raw in children.iter().take(64) {
            let name = p::str(raw, "part").ok_or_else(|| CmdError::Params("Give a `part` name for each item in `parts`.".into()))?;
            update(style, named_region(name)?, raw)?;
        }
    }
    if let Some(bands) = args.get("bandSize") {
        let parts = style.table.get_or_insert_with(TableStyleParts::default);
        parts.band_size = bands.as_u64().map(|size| size.clamp(1, 1000) as u32);
        if *parts == TableStyleParts::default() {
            style.table = None;
        }
    }
    if let Some(paragraph) = p::props(args, "para")? {
        style.para.overlay(&paragraph);
        style.para.style = None;
        style.para.numbering = None;
    }
    Ok(())
}

#[test]
fn unscoped_style_patch_reports_the_first_accepted_key_in_schema_order() {
    let values = json!({"color":"050505","fill":null,"unknown":true});
    let patch = RegionPatch::read(&values);
    assert_eq!(patch.unscoped(), Some("fill"));
    assert_eq!(patch.get(RegionField::Fill), Some(&Value::Null));
    assert_eq!(patch.color(RegionField::Color).unwrap(), Some(Rgb(5, 5, 5)));
}

fn named_region(name: &str) -> Result<TablePart, CmdError> {
    part_named(name).ok_or_else(|| CmdError::Params(format!("no table style part `{name}`")))
}

fn update(style: &mut Style, part: TablePart, args: &Value) -> Result<(), CmdError> {
    args.as_object().ok_or_else(|| CmdError::Params("Supply each part as an object.".into()))?;
    let mut region = style.table_part(part);
    paint_region(&mut region, &RegionPatch::read(args))?;
    style.set_table_part(part, region);
    Ok(())
}

fn color(value: Option<&Value>, field: &str) -> Result<Option<Rgb>, CmdError> {
    let Some(raw) = value.filter(|value| !value.is_null()) else { return Ok(None) };
    let hex = raw.as_str().ok_or_else(|| CmdError::Params(format!("`{field}` is \"RRGGBB\" or null")))?;
    Rgb::parse(hex).map(Some).ok_or_else(|| CmdError::Params(format!("`{field}`: bad colour `{hex}`")))
}

pub fn set_edges(edges: &mut Borders, name: &str, line: Border) -> Result<(), CmdError> {
    let line = Some(line);
    match name {
        "all" => *edges = Borders { outer: [line, line, line, line], seams: [line, line] },
        "none" => *edges = Borders::all(Border::default()),
        "box" | "outside" => (edges.outer[0], edges.outer[3], edges.outer[2], edges.outer[1]) = (line, line, line, line),
        "inside" => (edges.seams[0], edges.seams[1]) = (line, line),
        "insideH" => edges.seams[0] = line,
        "insideV" => edges.seams[1] = line,
        "right" => edges.outer[1] = line,
        "left" => edges.outer[3] = line,
        "bottom" => edges.outer[2] = line,
        "top" => edges.outer[0] = line,
        _ => return Err(CmdError::Params(format!("unknown border edges `{name}`"))),
    }
    Ok(())
}

fn line_style(name: &str) -> Option<BorderStyle> {
    let lookup = [
        ("single", Some(BorderStyle::Single)),
        ("dotted", Some(BorderStyle::Dotted)),
        ("double", Some(BorderStyle::Double)),
        ("dotDash", Some(BorderStyle::DotDash)),
        ("dashed", Some(BorderStyle::Dashed)),
        ("triple", Some(BorderStyle::Triple)),
        ("thick", Some(BorderStyle::Thick)),
        ("wave", Some(BorderStyle::Wave)),
        ("none", Some(BorderStyle::None)),
    ];
    lookup.into_iter().find_map(|(label, style)| if label.eq_ignore_ascii_case(name) { style } else { None })
}

fn width(value: Option<&Value>) -> f32 {
    points(value).unwrap_or(0.5).clamp(0.25, 6.0)
}

fn points(value: Option<&Value>) -> Option<f32> {
    let points = value?.as_f64()? as f32;
    points.is_finite().then_some(points)
}

fn edit_edges(edges: &mut Borders, args: &Value) -> Result<(), CmdError> {
    let object = args
        .as_object()
        .ok_or_else(|| CmdError::Params("Use true, false, null, or an object with edges, style, width and color for `borders`.".into()))?;
    let style = match object.get("style") {
        None => BorderStyle::Single,
        Some(Value::String(name)) => line_style(name).ok_or_else(|| CmdError::Params(format!("unknown border style `{name}`")))?,
        Some(_) => return Err(CmdError::Params("Name the border style in `style`.".into())),
    };
    let line = if style == BorderStyle::None {
        Border::default()
    } else {
        Border { style, color: color(args.get("color"), "color")?, metrics: From::from((width(args.get("width")), 0.0)) }
    };
    let name = match object.get("edges") {
        Some(Value::String(name)) => name.as_str(),
        Some(_) => return Err(CmdError::Params("Name the border edges with `edges`.".into())),
        None => "all",
    };
    set_edges(edges, name, line)
}

/// Command spelling is case sensitive on the table toolbar. The style dialog
/// uses the same positions but also accepts a case-insensitive name.
pub const CELL_ALIGNS: [(&str, VAlign, Align); 9] = {
    let labels = ["topLeft", "topCenter", "topRight", "centerLeft", "center", "centerRight", "bottomLeft", "bottomCenter", "bottomRight"];
    let rows = [VAlign::Top, VAlign::Center, VAlign::Bottom];
    let columns = [Align::Left, Align::Center, Align::Right];
    let mut grid = [("", VAlign::Top, Align::Left); 9];
    let mut i = 0;
    while i < grid.len() {
        grid[i] = (labels[i], rows[i / 3], columns[i % 3]);
        i += 1;
    }
    grid
};

fn alignments(region: &mut PartFormat, args: &RegionPatch<'_>) -> Result<(), CmdError> {
    if let Some(h) = args.name(RegionField::Align)? {
        region.align = match h {
            None => None,
            Some("left" | "start") => Some(Align::Left),
            Some("right" | "end") => Some(Align::Right),
            Some("center") => Some(Align::Center),
            Some("justify" | "both") => Some(Align::Justify),
            Some(name) => return Err(CmdError::Params(format!("unknown alignment `{name}`"))),
        }
    }
    if let Some(v) = args.name(RegionField::Vertical)? {
        region.v_align = match v {
            None => None,
            Some("top") => Some(VAlign::Top),
            Some("middle" | "center") => Some(VAlign::Center),
            Some("bottom") => Some(VAlign::Bottom),
            Some(name) => return Err(CmdError::Params(format!("unknown vertical alignment `{name}`"))),
        }
    }
    if let Some(both) = args.name(RegionField::CellAlign)? {
        if let Some(name) = both {
            let Some((_, v, h)) = CELL_ALIGNS.iter().find(|(label, ..)| label.eq_ignore_ascii_case(name)) else {
                return Err(CmdError::Params(format!("unknown cell alignment `{name}`")));
            };
            (region.align, region.v_align) = (Some(*h), Some(*v));
        } else {
            (region.align, region.v_align) = (None, None);
        }
    }
    Ok(())
}

fn paint_region(region: &mut PartFormat, args: &RegionPatch<'_>) -> Result<(), CmdError> {
    use RegionField::{Bold, BorderColor, BorderWidth, Color, Fill, Italic, Size};
    if args.get(Fill).is_some() {
        region.fill = args.color(Fill)?;
    }
    let chr = &mut region.chr;
    if args.get(Color).is_some() {
        chr.color = args.color(Color)?.map(TextColor::explicit);
    }
    if let Some(bold) = args.get(Bold).and_then(Value::as_bool) {
        (chr.bold, chr.bold_cs) = (Some(bold), Some(bold));
    }
    if let Some(italic) = args.get(Italic).and_then(Value::as_bool) {
        (chr.italic, chr.italic_cs) = (Some(italic), Some(italic));
    }
    if let Some(underline) = args.get(RegionField::Underline) {
        chr.underline = match underline {
            Value::Null => None,
            Value::Bool(false) => Some(Underline::None),
            Value::Bool(true) => Some(Underline::Single),
            Value::String(_) => Some(Underline::deserialize(underline).map_err(|_| CmdError::Params(format!("unknown underline {underline}")))?),
            _ => return Err(CmdError::Params("Set `underline` to true, false or a style name.".into())),
        };
    }
    if let Some(size) = points(args.get(Size)) {
        let size = Some(size.clamp(1.0, 1638.0));
        (chr.size, chr.size_cs) = (size, size);
    }
    if let Some(font) = args.name(RegionField::Font)? {
        chr.font = font.map(str::trim).filter(|font| !font.is_empty()).map(|font| font.chars().take(256).collect());
    }
    alignments(region, args)?;
    if let Some(value) = args.get(RegionField::Borders) {
        region.borders = match value {
            Value::Null => None,
            Value::Bool(false) => Some(Borders::all(Border::default())),
            Value::Bool(true) => Some(Borders::all({
                let (value_width, value_color, mut stroke) = (width(args.get(BorderWidth)), args.color(BorderColor)?, Border::single(0.5));
                stroke.metrics.width = value_width;
                stroke.color = value_color;
                stroke
            })),
            Value::Array(entries) => {
                let mut borders = region.borders.unwrap_or_default();
                for entry in entries.iter().take(64) {
                    edit_edges(&mut borders, entry)?;
                }
                Some(borders)
            }
            raw => {
                let mut borders = region.borders.unwrap_or_default();
                edit_edges(&mut borders, raw)?;
                Some(borders)
            }
        };
    }
    Ok(())
}
