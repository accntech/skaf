//! Append cell formats without rewriting the source workbook's style definitions.
use std::collections::{HashMap, HashSet};

use xml_tree::{El, Local, Node};

use super::{
    qualified,
    style::{
        BorderEdge, BorderStyle, CUSTOM_NUMBER_FORMAT_START, CellStyle, HorizontalAlign,
        VerticalAlign, builtin_num_fmt,
    },
};
use crate::Error;

pub(super) const STYLES_TYPE: &str =
    "application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml";
const TABLE_ORDER: &[&str] = &[
    "numFmts",
    "fonts",
    "fills",
    "borders",
    "cellStyleXfs",
    "cellXfs",
    "cellStyles",
    "dxfs",
    "tableStyles",
    "colors",
    "extLst",
];

pub(super) fn starter_styles(namespace: &str) -> El {
    let pattern =
        |kind| El::new("fill").with_child(El::new("patternFill").with_attr("patternType", kind));
    let xf = El::new("xf")
        .with_attr("numFmtId", 0)
        .with_attr("fontId", 0)
        .with_attr("fillId", 0)
        .with_attr("borderId", 0);
    El::new("styleSheet")
        .with_attr("xmlns", namespace)
        .with_child(
            El::new("fonts").with_attr("count", 1).with_child(
                El::new("font")
                    .with_child(El::new("sz").with_attr("val", 11))
                    .with_child(El::new("name").with_attr("val", "Calibri")),
            ),
        )
        .with_child(
            El::new("fills")
                .with_attr("count", 2)
                .with_child(pattern("none"))
                .with_child(pattern("gray125")),
        )
        .with_child(
            El::new("borders")
                .with_attr("count", 1)
                .with_child(El::new("border")),
        )
        .with_child(
            El::new("cellStyleXfs")
                .with_attr("count", 1)
                .with_child(xf.clone()),
        )
        .with_child(
            El::new("cellXfs")
                .with_attr("count", 1)
                .with_child(xf.with_attr("xfId", 0)),
        )
        .with_child(
            El::new("cellStyles").with_attr("count", 1).with_child(
                El::new("cellStyle")
                    .with_attr("name", "Normal")
                    .with_attr("xfId", 0)
                    .with_attr("builtinId", 0),
            ),
        )
}

pub(super) fn validate(base: &CellStyle, next: &CellStyle) -> Result<(), Error> {
    if next.num_fmt != base.num_fmt || next.num_fmt_id != base.num_fmt_id {
        let valid = match next.num_fmt.as_deref() {
            Some(code) if next.num_fmt_id >= CUSTOM_NUMBER_FORMAT_START => {
                CellStyle::valid_number_format(code)
            }
            code => builtin_num_fmt(next.num_fmt_id).is_some_and(|builtin| code == Some(builtin)),
        };
        if !valid {
            return Err(Error::Edit("Enter a valid number format code."));
        }
    }
    if next.font.family != base.font.family
        && next.font.family.as_ref().is_some_and(|family| {
            family.is_empty()
                || family.chars().count() > 255
                || !family.chars().all(xml_tree::is_xml_char)
        })
    {
        return Err(Error::Edit("Enter a valid font family."));
    }
    if next.font.size_pt != base.font.size_pt
        && next
            .font
            .size_pt
            .is_some_and(|size| !(1. ..=409.).contains(&size))
    {
        return Err(Error::Edit("Choose a font size from 1 to 409 points."));
    }
    if next.alignment.orientation.xlsx_rotation().is_none() {
        return Err(Error::Edit("Choose an angle from -90 to 90 degrees."));
    }
    Ok(())
}

struct Table {
    source: Vec<El>,
    added: Vec<El>,
    ids: HashMap<Vec<u8>, u32>,
    item: &'static str,
}

impl Table {
    fn new(root: &El, group: &str, item: &'static str) -> Self {
        let source: Vec<_> = root
            .child(Local(group))
            .into_iter()
            .flat_map(|group| group.children(Local(item)))
            .cloned()
            .collect();
        let ids = source
            .iter()
            .enumerate()
            .map(|(id, element)| (opc::encode_xml(element), id as u32))
            .collect();
        Self {
            source,
            added: Vec::new(),
            ids,
            item,
        }
    }

    fn get(&self, owner: &El, attribute: &str) -> El {
        let index = owner
            .attr(attribute)
            .and_then(|id| id.parse().ok())
            .unwrap_or(0);
        self.source
            .get(index)
            .cloned()
            .unwrap_or_else(|| El::new(qualified(owner, self.item)))
    }

    fn append(&mut self, element: El) -> u32 {
        let next = (self.source.len() + self.added.len()) as u32;
        *self
            .ids
            .entry(opc::encode_xml(&element))
            .or_insert_with(|| {
                self.added.push(element);
                next
            })
    }

    fn finish(self, root: &mut El, group: &'static str) {
        if self.added.is_empty() {
            return;
        }
        if root.child(Local(group)).is_none() {
            let order = |name| TABLE_ORDER.iter().position(|&entry| entry == name);
            let index = root
                .children
                .iter()
                .position(|node| matches!(node, Node::El(el) if order(el.local()) > order(group)))
                .unwrap_or(root.children.len());
            root.children
                .insert(index, El::new(qualified(root, group)).into());
        }
        if let Some(table) = root.child_mut(Local(group)) {
            table.set_attr("count", self.source.len() + self.added.len());
            table
                .children
                .extend(self.added.into_iter().map(Node::from));
        }
    }
}

pub(super) struct StyleWriter {
    root: El,
    number_formats: Table,
    format_ids: HashMap<String, u32>,
    used_format_ids: HashSet<u32>,
    next_format_id: u32,
    fonts: Table,
    fills: Table,
    borders: Table,
    xfs: Table,
}

impl StyleWriter {
    pub(super) fn new(root: El) -> Self {
        let number_formats = Table::new(&root, "numFmts", "numFmt");
        let mut format_ids = HashMap::new();
        let mut used_format_ids = HashSet::new();
        for format in &number_formats.source {
            if let Some(id) = format.attr("numFmtId").and_then(|value| value.parse::<u32>().ok()) {
                used_format_ids.insert(id);
                if let Some(code) = format.attr("formatCode") {
                    format_ids.entry(code.to_owned()).or_insert(id);
                }
            }
        }
        for group in ["cellStyleXfs", "cellXfs"] {
            used_format_ids.extend(root.child(Local(group)).into_iter().flat_map(|table| {
                table.children(Local("xf"))
                    .filter_map(|xf| xf.attr("numFmtId")?.parse::<u32>().ok())
            }));
        }
        Self {
            number_formats,
            format_ids,
            used_format_ids,
            next_format_id: CUSTOM_NUMBER_FORMAT_START,
            fonts: Table::new(&root, "fonts", "font"),
            fills: Table::new(&root, "fills", "fill"),
            borders: Table::new(&root, "borders", "border"),
            xfs: Table::new(&root, "cellXfs", "xf"),
            root,
        }
    }

    fn number_format_id(&mut self, style: &CellStyle) -> u32 {
        if style.num_fmt_id < CUSTOM_NUMBER_FORMAT_START {
            return style.num_fmt_id;
        }
        let code = style.number_format_code();
        if let Some(&id) = self.format_ids.get(code) {
            return id;
        }
        while self.used_format_ids.contains(&self.next_format_id) {
            self.next_format_id += 1;
        }
        let id = self.next_format_id;
        self.next_format_id += 1;
        self.format_ids.insert(code.to_owned(), id);
        self.number_formats.append(
            El::new(qualified(&self.root, "numFmt"))
                .with_attr("numFmtId", id)
                .with_attr("formatCode", code),
        );
        id
    }

    pub(super) fn apply(&mut self, id: u32, base: &CellStyle, next: &CellStyle) -> u32 {
        let mut xf = self
            .xfs
            .source
            .get(id as usize)
            .cloned()
            .or_else(|| self.xfs.source.first().cloned())
            .unwrap_or_else(|| El::new(qualified(&self.root, "xf")));
        if base.num_fmt != next.num_fmt || base.num_fmt_id != next.num_fmt_id {
            xf.set_attr("numFmtId", self.number_format_id(next));
            xf.set_attr("applyNumberFormat", 1);
        }
        if base.font != next.font {
            let mut font = self.fonts.get(&xf, "fontId");
            if base.font.family != next.font.family {
                update_child(&mut font, "scheme", false, |_| {});
                update_child(&mut font, "name", next.font.family.is_some(), |field| {
                    field.set_attr("val", next.font.family.as_deref().unwrap_or_default());
                });
            }
            if base.font.size_pt != next.font.size_pt {
                update_child(&mut font, "sz", next.font.size_pt.is_some(), |field| {
                    field.set_attr("val", next.font.size_pt.unwrap_or_default());
                });
            }
            for (name, was, enabled) in [
                ("b", base.font.bold, next.font.bold),
                ("i", base.font.italic, next.font.italic),
                ("u", base.font.underline, next.font.underline),
                ("strike", base.font.strike, next.font.strike),
            ] {
                if was != enabled {
                    update_child(&mut font, name, enabled, |field| {
                        field.remove_attr("val");
                    });
                }
            }
            if base.font.color != next.font.color {
                update_child(&mut font, "color", next.font.color.is_some(), |field| {
                    field
                        .attrs
                        .retain(|(name, _)| name == "xmlns" || name.starts_with("xmlns:"));
                    field.set_attr("rgb", argb(next.font.color.unwrap_or_default()));
                });
            }
            xf.set_attr("fontId", self.fonts.append(font));
            xf.set_attr("applyFont", 1);
        }
        if base.fill != next.fill {
            let mut fill = El::new(qualified(&xf, "fill"));
            let mut pattern = El::new(qualified(&fill, "patternFill"));
            if let Some(color) = next.fill {
                pattern.set_attr("patternType", "solid");
                pattern.children.push(
                    El::new(qualified(&pattern, "fgColor"))
                        .with_attr("rgb", argb(color))
                        .into(),
                );
                pattern.children.push(
                    El::new(qualified(&pattern, "bgColor"))
                        .with_attr("indexed", 64)
                        .into(),
                );
            } else {
                pattern.set_attr("patternType", "none");
            }
            fill.children.push(pattern.into());
            xf.set_attr("fillId", self.fills.append(fill));
            xf.set_attr("applyFill", 1);
        }
        if base.borders != next.borders {
            let mut border = self.borders.get(&xf, "borderId");
            for (name, was, edge) in [
                ("left", base.borders.left, next.borders.left),
                ("right", base.borders.right, next.borders.right),
                ("top", base.borders.top, next.borders.top),
                ("bottom", base.borders.bottom, next.borders.bottom),
            ] {
                if was != edge {
                    update_child(&mut border, name, true, |field| write_edge(field, edge));
                }
            }
            xf.set_attr("borderId", self.borders.append(border));
            xf.set_attr("applyBorder", 1);
        }
        if base.alignment != next.alignment {
            let a = next.alignment;
            let b = base.alignment;
            if matches!(xf.attr("applyAlignment"), Some("0" | "false")) {
                update_child(&mut xf, "alignment", false, |_| {});
            }
            update_child(&mut xf, "alignment", true, |field| {
                if a.horizontal != b.horizontal {
                    field.set_attr(
                        "horizontal",
                        match a.horizontal {
                            HorizontalAlign::General => "general",
                            HorizontalAlign::Left => "left",
                            HorizontalAlign::Center => "center",
                            HorizontalAlign::Right => "right",
                            HorizontalAlign::Fill => "fill",
                            HorizontalAlign::Justify => "justify",
                            HorizontalAlign::CenterContinuous => "centerContinuous",
                            HorizontalAlign::Distributed => "distributed",
                        },
                    );
                }
                if a.vertical != b.vertical {
                    field.set_attr(
                        "vertical",
                        match a.vertical {
                            VerticalAlign::Top => "top",
                            VerticalAlign::Center => "center",
                            VerticalAlign::Bottom => "bottom",
                            VerticalAlign::Justify => "justify",
                            VerticalAlign::Distributed => "distributed",
                        },
                    );
                }
                if a.wrap_text != b.wrap_text {
                    field.set_attr("wrapText", u8::from(a.wrap_text));
                }
                if a.indent != b.indent {
                    field.set_attr("indent", a.indent);
                }
                if a.orientation != b.orientation
                    && let Some(rotation) = a.orientation.xlsx_rotation()
                {
                    field.set_attr("textRotation", rotation);
                }
            });
            xf.set_attr("applyAlignment", 1);
        }
        self.xfs.append(xf)
    }

    pub(super) fn finish(mut self) -> Vec<u8> {
        self.number_formats.finish(&mut self.root, "numFmts");
        self.fonts.finish(&mut self.root, "fonts");
        self.fills.finish(&mut self.root, "fills");
        self.borders.finish(&mut self.root, "borders");
        self.xfs.finish(&mut self.root, "cellXfs");
        opc::encode_xml(&self.root)
    }

    pub(super) fn add_filter_colors(&mut self, colors: &[(bool, u32)]) {
        let mut table = Table::new(&self.root, "dxfs", "dxf");
        for &(fill, rgb) in colors {
            let mut format = El::new(qualified(&self.root, "dxf"));
            let entry = if fill {
                El::new(qualified(&format, "fill")).with_child(
                    El::new(qualified(&format, "patternFill")).with_attr("patternType", "solid")
                        .with_child(El::new(qualified(&format, "fgColor")).with_attr("rgb", argb(rgb)))
                        .with_child(El::new(qualified(&format, "bgColor")).with_attr("indexed", 64)),
                )
            } else {
                El::new(qualified(&format, "font")).with_child(El::new(qualified(&format, "color")).with_attr("rgb", argb(rgb)))
            };
            format.push(entry);
            table.append(format);
        }
        table.finish(&mut self.root, "dxfs");
    }
}

fn argb(color: u32) -> String {
    format!("FF{:06X}", color & 0xffffff)
}

fn update_child(parent: &mut El, name: &str, present: bool, update: impl FnOnce(&mut El)) {
    if present {
        if let Some(child) = parent.child_mut(Local(name)) {
            update(child);
        } else {
            let mut child = El::new(qualified(parent, name));
            update(&mut child);
            let border_order = [
                "start",
                "end",
                "left",
                "right",
                "top",
                "bottom",
                "diagonal",
                "vertical",
                "horizontal",
            ];
            let edge_position = |name| border_order.iter().position(|&part| part == name);
            let index = parent
                .children
                .iter()
                .position(|node| {
                    matches!(node, Node::El(el)
                if el.is(Local("extLst")) || (name == "alignment" && el.is(Local("protection")))
                || (parent.is(Local("border")) && edge_position(el.local()) > edge_position(name)))
                })
                .unwrap_or(parent.children.len());
            parent.children.insert(index, child.into());
        }
    } else {
        parent
            .children
            .retain(|node| !matches!(node, Node::El(el) if el.is(Local(name))));
    }
}

fn write_edge(field: &mut El, edge: Option<BorderEdge>) {
    let Some(edge) = edge else {
        field.remove_attr("style");
        update_child(field, "color", false, |_| {});
        return;
    };
    field.set_attr(
        "style",
        match edge.style {
            BorderStyle::Hair => "hair",
            BorderStyle::Thin => "thin",
            BorderStyle::Medium => "medium",
            BorderStyle::Thick => "thick",
            BorderStyle::Double => "double",
            BorderStyle::Dotted => "dotted",
            BorderStyle::Dashed => "dashed",
            BorderStyle::MediumDashed => "mediumDashed",
            BorderStyle::DashDot => "dashDot",
            BorderStyle::MediumDashDot => "mediumDashDot",
            BorderStyle::DashDotDot => "dashDotDot",
            BorderStyle::MediumDashDotDot => "mediumDashDotDot",
            BorderStyle::SlantDashDot => "slantDashDot",
        },
    );
    update_child(field, "color", edge.color.is_some(), |color| {
        color
            .attrs
            .retain(|(name, _)| name == "xmlns" || name.starts_with("xmlns:"));
        color.set_attr("rgb", argb(edge.color.unwrap_or_default()));
    });
}
