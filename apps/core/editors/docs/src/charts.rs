//! Skaf's editable view of imported Excel-backed charts and native 3D chart parts.
//! The original parts stay immutable while editing. Undo restores the model, and only
//! a temporary copy receives the matching cache and workbook when saving a DOCX.
use crate::{
    CmdError, Session,
    doc::{
        Document, InlineObject, Rgb,
        chart::{
            ChartSeries, ChartSpec, ChartType, LegendPos, MAX_CELLS, MAX_POINTS, MAX_SERIES,
            MAX_TEXT,
        },
        graphic::{Embedded, EmbeddedRef, Graphic, GraphicKind},
    },
};
use anyhow::{Context, Result, ensure};
use skaf_docs_engine::{
    CmdResult, CommandSpec,
    cmd::{chart, objects},
};
use std::{borrow::Cow, collections::BTreeMap, sync::Arc};

mod depth;
#[cfg(test)]
mod tests;
mod workbook;
mod xml;

const MANIFEST: &str = crate::doc::interop::EMBEDDED_PARTS;
const EDIT_DATA: &str = "chart.editData";
type Parts = BTreeMap<String, Arc<Vec<u8>>>;

struct Source<'a> {
    path: &'a str,
    markup: &'a str,
    workbook: Option<(&'a str, &'a [u8])>,
}

impl<'a> Source<'a> {
    fn read(parts: &'a Parts, graphic: &'a Graphic) -> Result<Self> {
        let source = graphic.source.as_ref().context("No chart source")?;
        let path = source
            .refs
            .iter()
            .find(|r| !r.external() && r.kind.ends_with("/chart"))
            .context("Missing chart part")?
            .target();
        let markup = std::str::from_utf8(parts.get(path).context("Missing chart")?)?;
        ensure!(markup.len() <= 16 * 1024 * 1024, "Oversized chart");
        let tree = xml::parse(markup)?;
        let workbook = if let Some(external) = xml::child(tree.root_element(), "externalData") {
            let id = xml::attr(external, "id").context("No Excel reference")?;
            let manifest = std::str::from_utf8(parts.get(MANIFEST).context("No embedded parts")?)?;
            let target = manifest
                .lines()
                .find_map(|line| {
                    let fields = line.split('\t').collect::<Vec<_>>();
                    match fields.as_slice() {
                        ["R", p, r, kind, part, "I"]
                            if *p == path
                                && *r == id
                                && kind.ends_with("/package")
                                && part.to_ascii_lowercase().ends_with(".xlsx") =>
                        {
                            Some(*part)
                        }
                        _ => None,
                    }
                })
                .context("Missing embedded Excel workbook")?;
            Some((
                target,
                parts.get(target).context("Missing workbook")?.as_slice(),
            ))
        } else {
            None
        };
        Ok(Self {
            path,
            markup,
            workbook,
        })
    }

    fn model(&self) -> Result<ChartSpec> {
        let book = self
            .workbook
            .map(|(_, bytes)| workbook::Book::open(bytes))
            .transpose()?;
        Ok(xml::spec(self.markup, book.as_ref(), None)?.0)
    }

    fn update(&self, spec: &ChartSpec) -> Result<Option<(Vec<u8>, Vec<u8>)>> {
        let (_, bytes) = self.workbook.context("Missing embedded workbook")?;
        let book = workbook::Book::open(bytes)?;
        let (original, edits, cells) = xml::spec(self.markup, Some(&book), Some(spec))?;
        ensure!(
            original.kind == spec.kind && original.three_d == spec.three_d,
            "Keep the imported chart type."
        );
        if edits.is_empty() {
            return Ok(None);
        }
        let chart = xml::apply(self.markup, edits)?;
        xml::parse(&chart)?;
        let workbook = if cells.is_empty() {
            bytes.to_vec()
        } else {
            book.write(bytes, cells)?
        };
        Ok(Some((chart.into_bytes(), workbook)))
    }
}

pub(super) fn load(doc: &mut Document) {
    let parts = doc.passthrough.clone();
    let theme = doc.settings.theme_colors.clone();
    let mut budget = 256 * 1024 * 1024usize;
    fn imported(o: &InlineObject) -> bool {
        matches!(o, InlineObject::Graphic { graphic, .. }
            if graphic.kind == GraphicKind::Chart && graphic.source.is_some() && graphic.chart.is_none())
    }
    doc.fill_objects(&imported, &mut |o| {
        let InlineObject::Graphic { graphic, .. } = o else {
            return;
        };
        let Ok(source) = Source::read(&parts, graphic) else {
            return;
        };
        let cost = source.markup.len() + source.workbook.map_or(0, |(_, b)| b.len()) + 65536;
        let Some(left) = budget.checked_sub(cost) else {
            return;
        };
        budget = left;
        let Ok(model) = source.model() else { return };
        let redraw = model.three_d || graphic.items.is_empty();
        let literal = source.workbook.is_none();
        // Regenerate only our own literal 3D charts. Other programs may include
        // formatting or axis information that the chart model cannot reproduce.
        if literal && depth::part(&model).ok().as_deref() != Some(source.markup.as_bytes()) {
            return;
        }
        let g = Arc::make_mut(graphic);
        if literal {
            g.source = None;
        }
        g.chart = Some(Arc::new(model));
        if redraw {
            chart::redraw(o, &theme);
        }
    });
}

fn selected(s: &Session) -> Option<Arc<Graphic>> {
    match skaf_docs_engine::cmd::objects::selected(s)? {
        (_, InlineObject::Graphic { graphic, .. })
            if graphic.chart.is_some() && graphic.source.is_some() =>
        {
            Some(graphic)
        }
        _ => None,
    }
}

pub(super) fn install(commands: &mut Vec<CommandSpec>) {
    for cmd in &mut *commands {
        match cmd.id {
            EDIT_DATA => cmd.run = edit_data,
            "chart.type" | "chart.title" | "chart.legend" | "chart.dataLabels" => {
                cmd.enabled = can_edit_design;
            }
            _ => {}
        }
    }
    commands.push(
        CommandSpec::new(
            "chart.colors",
            "Chart Colors",
            "Chart Design › Style",
            set_colors,
        )
        .params(r##"{"colors": ["#RRGGBB"]} (empty for document theme colors)"##)
        .when(can_set_colors),
    );
}

fn can_edit_design(s: &Session) -> Option<&'static str> {
    if selected(s).is_some() {
        Some("This chart keeps its original Excel design.")
    } else if chart::selected_chart(s).is_none() {
        Some("Select an editable chart.")
    } else {
        None
    }
}

fn can_set_colors(s: &Session) -> Option<&'static str> {
    can_edit_design(s).or_else(|| match chart::selected_chart(s)?.kind {
        ChartType::Pie | ChartType::Doughnut => {
            Some("Pie and doughnut slice colors are set per point.")
        }
        ChartType::Scatter => Some("Scatter charts use their original marker colors."),
        _ => None,
    })
}

/// Palette colors apply to existing series in order and repeat as needed.
fn set_colors(s: &mut Session, params: &serde_json::Value) -> CmdResult {
    let invalid = || CmdError::Params("Colors must be a list of RGB hex colors.".into());
    let colors = params
        .get("colors")
        .and_then(serde_json::Value::as_array)
        .filter(|colors| colors.len() <= MAX_SERIES)
        .ok_or_else(invalid)?
        .iter()
        .map(|value| value.as_str().and_then(Rgb::parse).ok_or_else(invalid))
        .collect::<Result<Vec<_>, _>>()?;
    let Some((pos, InlineObject::Graphic { graphic, .. })) = objects::selected(s) else {
        return Err(CmdError::Disabled("Select an editable chart.".into()));
    };
    let model = graphic
        .chart
        .as_deref()
        .ok_or_else(|| CmdError::Disabled("Select an editable chart.".into()))?;
    let mut next = model.clone();
    for (index, series) in next.series.iter_mut().enumerate() {
        series.fill = index
            .checked_rem(colors.len())
            .map(|color_index| colors[color_index]);
        if series.fill.is_some() {
            series.no_fill = false;
        }
    }
    if next == *model {
        return Ok(serde_json::json!({"chart": model}));
    }
    let next = Arc::new(next);
    let theme = s.doc.settings.theme_colors.clone();
    objects::edit_obj(s, &pos, |obj| {
        if let InlineObject::Graphic { graphic, .. } = obj {
            Arc::make_mut(graphic).chart = Some(next.clone());
            chart::redraw(obj, &theme);
        }
    })?;
    Ok(serde_json::json!({"chart": next.as_ref()}))
}

/// Render grid values in a temporary document without opening the embedded workbook on
/// each keystroke. Apply still validates formulas and workbook ranges in the live command.
pub fn preview_chart_data(
    session: &mut Session,
    params: &serde_json::Value,
) -> Option<(Document, crate::Selection, Arc<crate::layout::DocLayout>)> {
    if !session.also_selected.is_empty() {
        return None;
    }
    let run = chart::specs().into_iter().find(|c| c.id == EDIT_DATA)?.run;
    session.preview_layout_with(|copy| {
        copy.run_prepared_edit(EDIT_DATA, params, |copy| run(copy, params))
    })
}

fn edit_data(s: &mut Session, v: &serde_json::Value) -> CmdResult {
    let cmd = chart::specs()
        .into_iter()
        .find(|c| c.id == EDIT_DATA)
        .ok_or_else(|| CmdError::Failed("Missing chart command".into()))?;
    if selected(s).is_some() {
        // Validate the engine's exact normalized draft before changing the live selection,
        // revision or history, even when a caller bypasses the visual grid.
        let mut draft = Session::new(s.doc.clone());
        draft.sel = s.sel.clone();
        draft.also_selected = s.also_selected.clone();
        (cmd.run)(&mut draft, v)?;
        let g = selected(&draft).ok_or_else(|| CmdError::Failed("Chart source missing".into()))?;
        Source::read(&s.doc.passthrough, &g)
            .and_then(|src| src.update(g.chart.as_deref().context("Missing chart data")?))
            .map_err(|e| CmdError::Params(e.to_string()))?;
    }
    (cmd.run)(s, v)
}

pub(super) fn for_write(mut output: Cow<'_, Document>) -> Result<Cow<'_, Document>> {
    fn needs(o: &InlineObject) -> bool {
        matches!(o,InlineObject::Graphic{graphic,..} if graphic.chart.as_ref().is_some_and(|c|c.three_d || graphic.source.is_some()))
    }
    let mut any = false;
    output.objects_in_reading_order(&mut |o| any |= needs(o));
    if !any
        && !output.parts.keys().any(|id| {
            let story = crate::doc::StoryRef::part(*id);
            output.para_paths(story).into_iter().any(|path| {
                output
                    .para(story, &path)
                    .is_some_and(|p| p.objects.iter().any(needs))
            })
        })
    {
        return Ok(output);
    }
    let doc = output.to_mut();
    let original = doc.passthrough.clone();
    let mut parts = original.clone();
    let mut manifest = original
        .get(MANIFEST)
        .map(|m| String::from_utf8(m.as_ref().clone()))
        .transpose()?
        .unwrap_or_default();
    let mut seq = 0;
    let mut reused = std::collections::HashSet::new();
    let mut fresh = |ext: &str| {
        loop {
            seq += 1;
            let dir = if ext == "xlsx" {
                "embeddings"
            } else {
                "charts"
            };
            let path = format!("word/{dir}/skaf{seq}.{ext}");
            if !original.contains_key(&path) {
                break path;
            }
        }
    };
    let mut convert = |obj: &mut InlineObject| -> Result<()> {
        let InlineObject::Graphic { graphic, .. } = obj else {
            return Ok(());
        };
        let g = Arc::make_mut(graphic);
        let spec = g.chart.take().context("Missing chart")?;
        if g.source.is_some() {
            let src = Source::read(&original, g)?;
            if let Some((xml, workbook)) = src.update(&spec)? {
                let (book, _) = src.workbook.context("No workbook")?;
                // Copies of a chart can share an original part. Give an edited copy
                // independent chart and workbook relationships, retaining style parts.
                let chart_path = fresh("xml");
                let book_path = fresh("xlsx");
                let raw = std::str::from_utf8(original.get(MANIFEST).context("Missing manifest")?)?;
                for line in raw.lines() {
                    let mut fields = line.split('\t').collect::<Vec<_>>();
                    if fields.len() < 3 || (fields[1] != src.path && fields[1] != book) {
                        continue;
                    }
                    fields[1] = if fields[1] == book {
                        &book_path
                    } else {
                        &chart_path
                    };
                    if fields.len() == 6 && fields[4] == book && fields[5] == "I" {
                        fields[4] = &book_path;
                    }
                    manifest.push_str(&fields.join("\t"));
                    manifest.push('\n');
                }
                let old_path = src.path.to_owned();
                let source = Arc::make_mut(g.source.as_mut().context("Missing source")?);
                for r in &mut source.refs {
                    if r.target() == &old_path {
                        *r.target_mut() = chart_path.clone();
                    }
                }
                parts.insert(chart_path, Arc::new(xml));
                parts.insert(book_path, Arc::new(workbook));
            }
        } else {
            let bytes = depth::part(&spec)?;
            if let Some((path, _)) = original.iter().find(|(k, data)| {
                k.starts_with("word/charts/skaf")
                    && k.ends_with(".xml")
                    && !reused.contains(k.as_str())
                    && data.as_slice() == bytes
            }) {
                reused.insert(path.clone());
                g.source = Some(Arc::new(depth::source(path.clone())));
                return Ok(());
            }
            let path = fresh("xml");
            manifest.push_str(&format!(
                "P\t{path}\tapplication/vnd.openxmlformats-officedocument.drawingml.chart+xml\n"
            ));
            parts.insert(path.clone(), Arc::new(bytes));
            g.source = Some(Arc::new(depth::source(path)));
        }
        Ok(())
    };
    let mut result = Ok(());
    doc.fill_objects(&needs, &mut |o| {
        if result.is_ok() {
            result = convert(o)
        }
    });
    result?;
    ensure!(
        manifest.lines().filter(|l| l.starts_with("P\t")).count() <= 4096,
        "Too many embedded parts."
    );
    parts.insert(MANIFEST.into(), Arc::new(manifest.into_bytes()));
    doc.passthrough = parts;
    Ok(output)
}
