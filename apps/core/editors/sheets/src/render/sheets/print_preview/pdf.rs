//! Vector PDF output from the same worksheet page bands used by Preview.
use std::{collections::HashMap, sync::Arc};

use anyhow::{Result, anyhow};
use font_store::{FontDb, FontFace};
use krilla::{
    Document,
    color::rgb,
    geom::{Path, PathBuilder, Point, Rect, Size},
    page::PageSettings,
    paint::{Fill, FillRule},
    surface::Surface,
    text::{Font, GlyphId, KrillaGlyph},
};
use skaf_sheets_engine::{FontStyle, HorizontalAlign};

use super::{PIXELS_PER_INCH, Preview, column_label, header_sections, header_variant, span};

const POINTS_PER_INCH: f64 = 72.;
const POINTS_PER_PIXEL: f64 = POINTS_PER_INCH / PIXELS_PER_INCH;

impl Preview {
    pub(super) fn pdf_bytes(&self) -> Result<Vec<u8>> {
        let mut pdf = Document::new();
        let paper = Size::from_wh(
            (self.paper.0 * POINTS_PER_INCH) as f32,
            (self.paper.1 * POINTS_PER_INCH) as f32,
        )
        .ok_or_else(|| anyhow!("The worksheet paper size is invalid."))?;
        let margins = self.setup.margins;
        let width = (self.paper.0 * POINTS_PER_INCH) as f32;
        let height = (self.paper.1 * POINTS_PER_INCH) as f32;
        let left = (margins.left * POINTS_PER_INCH) as f32;
        let top = (margins.top * POINTS_PER_INCH) as f32;
        let print_width = width - ((margins.left + margins.right) * POINTS_PER_INCH) as f32;
        let print_height = height - ((margins.top + margins.bottom) * POINTS_PER_INCH) as f32;
        let scale = (self.scale * POINTS_PER_PIXEL) as f32;
        let headings = self.setup.print_headings;
        let heading_width = if headings { 32. * scale } else { 0. };
        let heading_height = if headings { 18. * scale } else { 0. };
        let layout = self.book.sheet_layout(self.sheet);
        let name = self
            .book
            .sheet_names()
            .get(self.sheet)
            .map_or("", String::as_str);
        let mut fonts = Fonts::default();
        let default = FontStyle::default();
        for (index, page) in self.pages.iter().enumerate() {
            let mut pdf_page = pdf.start_page_with(PageSettings::new(paper));
            let mut surface = pdf_page.surface();
            let grid = shape(left, top, print_width, print_height)
                .ok_or_else(|| anyhow!("The worksheet print margins are invalid."))?;
            surface.push_clip_path(&grid, &FillRule::NonZero);
            let body = (|| -> Result<()> {
                if headings {
                    for column in &page.columns {
                        fonts.draw(
                            &mut surface,
                            &column_label(column.number),
                            &default,
                            HorizontalAlign::Left,
                            9. * scale,
                            0x555555,
                            [
                                left + heading_width + column.start as f32 * scale,
                                top,
                                column.size as f32 * scale,
                                heading_height,
                            ],
                        )?;
                    }
                    for row in &page.rows {
                        fonts.draw(
                            &mut surface,
                            &(row.number + 1).to_string(),
                            &default,
                            HorizontalAlign::Left,
                            9. * scale,
                            0x555555,
                            [
                                left,
                                top + heading_height + row.start as f32 * scale,
                                heading_width,
                                row.size as f32 * scale,
                            ],
                        )?;
                    }
                }
                for row in &page.rows {
                    for column in &page.columns {
                        let merge =
                            layout.and_then(|layout| layout.merge_at(row.number, column.number));
                        if merge.is_some_and(|m| {
                            (row.number, column.number) != (m.first_row, m.first_col)
                        }) {
                            continue;
                        }
                        let (cell_width, cell_height) =
                            merge.map_or((column.size, row.size), |m| {
                                (
                                    span(column, &page.columns, m.last_col),
                                    span(row, &page.rows, m.last_row),
                                )
                            });
                        let x = left + heading_width + column.start as f32 * scale;
                        let y = top + heading_height + row.start as f32 * scale;
                        let w = cell_width as f32 * scale;
                        let h = cell_height as f32 * scale;
                        let style =
                            self.book
                                .resolved_cell_style(self.sheet, row.number, column.number);
                        if let Some(fill) = style.and_then(|style| style.fill) {
                            block(&mut surface, fill, [x, y, w, h]);
                        }
                        if self.setup.print_gridlines {
                            block(&mut surface, 0xd5d5d5, [x + w - 0.35, y, 0.35, h]);
                            block(&mut surface, 0xd5d5d5, [x, y + h - 0.35, w, 0.35]);
                        }
                        if let Some(style) = style {
                            for (edge, horizontal, final_edge) in [
                                (style.borders.top, true, false),
                                (style.borders.bottom, true, true),
                                (style.borders.left, false, false),
                                (style.borders.right, false, true),
                            ] {
                                if let Some(edge) = edge {
                                    use skaf_sheets_engine::BorderStyle;
                                    let thickness = scale
                                        * match edge.style {
                                            BorderStyle::Hair => 0.5,
                                            BorderStyle::Medium | BorderStyle::Double => 2.,
                                            BorderStyle::Thick => 3.,
                                            _ => 1.,
                                        };
                                    let bounds = if horizontal {
                                        [
                                            x,
                                            if final_edge { y + h - thickness } else { y },
                                            w,
                                            thickness,
                                        ]
                                    } else {
                                        [
                                            if final_edge { x + w - thickness } else { x },
                                            y,
                                            thickness,
                                            h,
                                        ]
                                    };
                                    block(&mut surface, edge.color.unwrap_or(0x171717), bounds);
                                }
                            }
                        }
                        if let Some(value) =
                            self.book
                                .formatted_cell(self.sheet, row.number, column.number)?
                        {
                            let font = style.map_or(&default, |style| &style.font);
                            let align = style
                                .map_or(HorizontalAlign::Left, |style| style.alignment.horizontal);
                            fonts.draw(
                                &mut surface,
                                &value.text,
                                font,
                                align,
                                font.size_pt.unwrap_or(9.) * self.scale as f32,
                                font.color.unwrap_or(0x171717),
                                [x + scale, y, w - 2. * scale, h],
                            )?;
                        }
                    }
                }
                Ok(())
            })();
            surface.pop();
            body?;
            let header = header_variant(&self.header_footer, index);
            let header_left = if self.header_footer.align_with_margins {
                left
            } else {
                18.
            };
            let header_width = if self.header_footer.align_with_margins {
                print_width
            } else {
                width - 36.
            };
            let header_scale = if self.header_footer.scale_with_document {
                self.scale as f32
            } else {
                1.
            };
            for (contents, y) in [
                (&header.header, (margins.header * POINTS_PER_INCH) as f32),
                (
                    &header.footer,
                    height - (margins.footer * POINTS_PER_INCH) as f32 - 10.5 * header_scale,
                ),
            ] {
                let sections = header_sections(contents, name, index + 1, self.pages.len());
                let column = header_width / 3.;
                for (index, (text, align)) in sections
                    .iter()
                    .zip([
                        HorizontalAlign::Left,
                        HorizontalAlign::Center,
                        HorizontalAlign::Right,
                    ])
                    .enumerate()
                {
                    fonts.draw(
                        &mut surface,
                        text,
                        &default,
                        align,
                        9. * header_scale,
                        0x171717,
                        [
                            header_left + column * index as f32,
                            y,
                            column,
                            12. * header_scale,
                        ],
                    )?;
                }
            }
            surface.finish();
            pdf_page.finish();
        }
        pdf.finish()
            .map_err(|error| anyhow!("Could not create the worksheet PDF. {error:?}"))
    }
}

fn shape(x: f32, y: f32, w: f32, h: f32) -> Option<Path> {
    let rect = Rect::from_xywh(x, y, w, h)?;
    let mut path = PathBuilder::new();
    path.push_rect(rect);
    path.finish()
}

fn ink(value: u32) -> Fill {
    Fill {
        paint: rgb::Color::new((value >> 16) as u8, (value >> 8) as u8, value as u8).into(),
        ..Default::default()
    }
}

fn block(surface: &mut Surface, color: u32, [x, y, width, height]: [f32; 4]) {
    if let Some(path) = shape(x, y, width, height) {
        surface.set_fill(Some(ink(color)));
        surface.draw_path(&path);
    }
}

#[derive(Default)]
struct Fonts(HashMap<(String, Option<&'static str>), (Arc<FontFace>, Font)>);

impl Fonts {
    #[allow(clippy::too_many_arguments)]
    fn draw(
        &mut self,
        surface: &mut Surface,
        text: &str,
        style: &FontStyle,
        align: HorizontalAlign,
        size: f32,
        color: u32,
        [x, y, width, height]: [f32; 4],
    ) -> Result<()> {
        let first_line = text.lines().next().unwrap_or("");
        let text = &first_line[..first_line.floor_char_boundary(first_line.len().min(4096))];
        if text.is_empty() || !size.is_finite() || size <= 0. {
            return Ok(());
        }
        let Some(clip) = shape(x, y, width, height) else {
            return Ok(());
        };
        let key = (
            style
                .family
                .clone()
                .unwrap_or_else(|| font_store::FALLBACK_FAMILY.to_owned()),
            match (style.bold, style.italic) {
                (false, false) => None,
                (true, false) => Some("Bold"),
                (false, true) => Some("Italic"),
                (true, true) => Some("Bold Italic"),
            },
        );
        use std::collections::hash_map::Entry;
        let (face, font) = match self.0.entry(key) {
            Entry::Occupied(slot) => slot.into_mut(),
            Entry::Vacant(slot) => {
                let (name, weight) = slot.key();
                let mut face = FontDb::global().face(name, weight.unwrap_or("Regular"));
                let font = Font::new(face.data().to_vec().into(), face.index())
                    .or_else(|| {
                        face = FontDb::global().face(font_store::FALLBACK_FAMILY, "Regular");
                        Font::new(face.data().to_vec().into(), face.index())
                    })
                    .ok_or_else(|| anyhow!("Could not load a worksheet font for PDF output."))?;
                slot.insert((face, font))
            }
        };
        let shaped = font_store::shape(face, text, &[], |character| character);
        let mut starts: Vec<_> = shaped.iter().map(|glyph| glyph.cluster).collect();
        starts.push(text.len());
        starts.sort_unstable();
        starts.dedup();
        let unit = face.units_per_em().max(1.) as f32;
        let mut advance = 0.;
        let glyphs: Vec<_> = shaped
            .iter()
            .map(|glyph| {
                advance += glyph.x_advance as f32 / unit;
                let end = starts
                    .get(starts.partition_point(|&start| start <= glyph.cluster))
                    .copied()
                    .unwrap_or(text.len());
                KrillaGlyph::new(
                    GlyphId::new(glyph.gid),
                    glyph.x_advance as f32 / unit,
                    glyph.offset[0] as f32 / unit,
                    glyph.offset[1] as f32 / unit,
                    0.,
                    glyph.cluster..end,
                    None,
                )
            })
            .collect();
        let left = x + match align {
            HorizontalAlign::Right => (width - advance * size).max(0.),
            HorizontalAlign::Center => ((width - advance * size) / 2.).max(0.),
            _ => 0.,
        };
        let baseline = y + (height + size * 0.56) / 2.;
        surface.push_clip_path(&clip, &FillRule::NonZero);
        surface.set_fill(Some(ink(color)));
        surface.draw_glyphs(
            Point::from_xy(left, baseline),
            &glyphs,
            font.clone(),
            text,
            size,
            false,
        );
        surface.pop();
        Ok(())
    }
}
