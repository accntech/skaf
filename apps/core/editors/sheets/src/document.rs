use anyhow::{Context as _, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use skaf_sheets_engine::{CellEdit, CellValue, WorkbookSession};
use skaf_slides_engine::{
    Presentation, PresentationEditor, ShapeBounds, SlideCommand, SlideCommandResult, SlideLayout,
};

use crate::recovery::{self, ViewState};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
};

pub(crate) const GRID_ROWS: u32 = 1_048_576;
pub(crate) const GRID_COLUMNS: u32 = 16_384;
pub(crate) const MAX_BYTES: u64 = 256 << 20;
const MAX_DRAFT_BYTES: usize = 8 << 20;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Kind {
    Workbook,
    Presentation,
}

#[derive(Clone)]
pub(crate) struct Source {
    pub(crate) kind: Kind,
    pub(crate) path: Option<PathBuf>,
    pub(crate) extension: &'static str,
}

impl Source {
    pub(crate) fn from_path(path: PathBuf) -> Option<Self> {
        let extension = extension(&path)?;
        let kind = match extension {
            "xlsx" | "xlsm" => Kind::Workbook,
            "pptx" => Kind::Presentation,
            _ => return None,
        };
        Some(Self {
            kind,
            path: Some(path),
            extension,
        })
    }

    pub(crate) fn title(&self) -> String {
        self.path.as_deref().and_then(Path::file_name).map_or_else(
            || format!("Untitled.{}", self.extension),
            |name| name.to_string_lossy().into_owned(),
        )
    }

    pub(crate) fn save_name(&self) -> String {
        let Some(stem) = self.path.as_deref().and_then(Path::file_stem) else {
            return self.title();
        };
        format!("{} copy.{}", stem.to_string_lossy(), self.extension)
    }

    pub(crate) fn recovery_path(path: &Path) -> bool {
        path.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case(recovery::EXTENSION))
    }

    pub(crate) fn load(mut self) -> Result<Loaded> {
        let (bytes, restored) = match self.path.as_deref() {
            Some(path) if Self::recovery_path(path) => {
                let (manifest, bytes) = recovery::open(path)?;
                self.kind = manifest.kind;
                self.extension = match (self.kind, manifest.extension.as_str()) {
                    (Kind::Workbook, "xlsx") => "xlsx",
                    (Kind::Workbook, "xlsm") => "xlsm",
                    (Kind::Presentation, "pptx") => "pptx",
                    _ => bail!("The recovery file has an unsupported document type."),
                };
                self.path = None;
                (bytes, Some(manifest))
            }
            Some(path) => (read_local(path, MAX_BYTES)?.into(), None),
            None => {
                let bytes = match self.kind {
                    Kind::Workbook => skaf_sheets_engine::new_workbook()?,
                    Kind::Presentation => skaf_slides_engine::new_presentation()?,
                };
                (bytes.into(), None)
            }
        };
        let (mut view, changes) = restored
            .map(|manifest| (Some(manifest.view), manifest.edits))
            .unwrap_or_default();
        let edits = Edits::open(self.kind, bytes.clone(), changes)?;
        let (index, origin) = view
            .as_ref()
            .map_or((0, (0, 0)), |view| (view.index, view.origin));
        ensure!(
            origin.0 < GRID_ROWS && origin.1 < GRID_COLUMNS,
            "The recovered cell position is invalid."
        );
        let contents = match &edits {
            Edits::Workbook(editor) => {
                ensure!(
                    editor.extension() == self.extension,
                    "This workbook's file name should end in .{}.",
                    editor.extension()
                );
                let names = editor.sheet_names().to_vec();
                ensure!(
                    index == 0 || index < names.len(),
                    "The recovered sheet is missing."
                );
                Contents::Workbook { names }
            }
            Edits::Slides(changes) => {
                let deck = changes.editor.presentation();
                ensure!(
                    index == 0 || index < deck.slides().len(),
                    "The recovered slide is missing."
                );
                Contents::Slides {
                    layout: slide_layout(&changes.editor, index)?,
                }
            }
        };
        if let Some(view) = &mut view {
            view.selection = view.selection.filter(|target| match (&edits, *target) {
                (Edits::Workbook(_), Target::Cell(sheet, row, column)) => {
                    sheet == index && row < GRID_ROWS && column < GRID_COLUMNS
                }
                (Edits::Slides(edits), Target::Paragraph(slide, paragraph)) => {
                    slide == index
                        && edits
                            .editor
                            .presentation()
                            .slides()
                            .get(slide)
                            .is_some_and(|slide| paragraph < slide.paragraphs.len())
                }
                (Edits::Slides(edits), Target::TextBox(slide, id)) => {
                    slide == index && edits.text_box_ids.contains_key(&(slide, id))
                }
                _ => false,
            });
            ensure!(
                view.draft.is_none() || view.selection.is_some(),
                "The recovery file contains an input draft without its original cell or paragraph."
            );
        }
        Ok(Loaded {
            source: self,
            opened: Opened {
                bytes,
                contents,
                edits,
            },
            view,
        })
    }
}

fn extension(path: &Path) -> Option<&'static str> {
    let suffix = path.extension()?;
    ["xlsx", "xlsm", "pptx"]
        .into_iter()
        .find(|ext| suffix.eq_ignore_ascii_case(ext))
}

pub(crate) enum Contents {
    Workbook { names: Vec<String> },
    Slides { layout: Option<SlideLayout> },
}

pub(crate) struct Opened {
    pub(crate) bytes: Arc<[u8]>,
    pub(crate) contents: Contents,
    pub(crate) edits: Edits,
}

pub(crate) struct Loaded {
    pub(crate) source: Source,
    pub(crate) opened: Opened,
    pub(crate) view: Option<ViewState>,
}

#[derive(Clone)]
pub(crate) enum Edits {
    Workbook(WorkbookSession),
    Slides(SlideEdits),
}

pub(crate) enum Projection {
    Workbook,
    Slide(Option<SlideLayout>),
}

impl Edits {
    fn open(kind: Kind, bytes: Arc<[u8]>, changes: Vec<(Target, DraftValue)>) -> Result<Self> {
        ensure!(changes.len() <= 16_384, "Too many recovered edits.");
        match kind {
            Kind::Workbook => {
                let mut workbook = WorkbookSession::open(bytes)?;
                let cells = changes
                    .iter()
                    .map(|(key, value)| {
                        if let Target::Cell(sheet, row, column) = *key {
                            Ok(CellEdit {
                                sheet,
                                row,
                                column,
                                value: value.cell_value()?,
                            })
                        } else {
                            bail!("The recovery contains an invalid workbook edit.")
                        }
                    })
                    .collect::<Result<Vec<_>>>()?;
                if !cells.is_empty() {
                    workbook.edit_cells(&cells)?;
                }
                Ok(Self::Workbook(workbook))
            }
            Kind::Presentation => {
                let mut staged = SlideEdits::new(PresentationEditor::open_shared(bytes)?, false);
                for (key, value) in changes.into_iter().collect::<BTreeMap<_, _>>() {
                    staged.stage(key, value)?;
                }
                Ok(Self::Slides(staged))
            }
        }
    }

    pub(crate) fn stage(&mut self, key: Target, value: DraftValue) -> Result<()> {
        match (self, key) {
            (Self::Workbook(workbook), Target::Cell(sheet, row, column)) => {
                workbook.edit_cell(sheet, row, column, value.cell_value()?)?;
            }
            (Self::Slides(changes), _) => changes.stage(key, value)?,
            _ => bail!("The change does not match the Office document."),
        }
        Ok(())
    }

    pub(crate) fn project(&self, index: usize) -> Result<Projection> {
        Ok(match self {
            Self::Workbook(_) => Projection::Workbook,
            Self::Slides(changes) => Projection::Slide(slide_layout(&changes.editor, index)?),
        })
    }

    pub(crate) fn changes(&self) -> Option<&Changes> {
        match self {
            Self::Slides(edits) => Some(&edits.changes),
            Self::Workbook(_) => None,
        }
    }

    pub(crate) fn presentation(&self) -> Option<&Presentation> {
        match self {
            Self::Slides(edits) => Some(edits.editor.presentation()),
            Self::Workbook(_) => None,
        }
    }

    pub(crate) fn slide_editor(&self) -> Option<&PresentationEditor<'static>> {
        match self {
            Self::Slides(edits) => Some(&edits.editor),
            Self::Workbook(_) => None,
        }
    }

    pub(crate) fn inserted_text_target(&self, slide: usize, shape: u32) -> Option<Target> {
        let Self::Slides(edits) = self else {
            return None;
        };
        edits.text_box_ids.iter().find_map(|(&(index, id), &key)| {
            (index == slide && key == shape).then_some(Target::TextBox(index, id))
        })
    }

    pub(crate) fn inserted_shape_id(&self, slide: usize, text_box: usize) -> Option<u32> {
        let Self::Slides(edits) = self else {
            return None;
        };
        edits.text_box_ids.get(&(slide, text_box)).copied()
    }

    pub(crate) fn apply_slide_command(
        self,
        command: SlideCommand,
    ) -> Result<(Self, SlideCommandResult)> {
        let Self::Slides(mut edits) = self else {
            bail!("Open a presentation first.");
        };
        let selection = edits.editor.execute(command)?;
        let editor = edits.editor.checkpoint()?;
        Ok((Self::Slides(SlideEdits::new(editor, true)), selection))
    }

    pub(crate) fn recovery_base<'a>(&'a self, original: &'a [u8]) -> &'a [u8] {
        match self {
            Self::Slides(edits) => edits.editor.base_bytes(),
            Self::Workbook(_) => original,
        }
    }

    pub(crate) fn snapshot_weight(&self) -> usize {
        match self {
            Self::Slides(edits) => {
                let draft: usize = edits
                    .changes
                    .0
                    .values()
                    .map(|value| value.weight() + 128)
                    .sum();
                draft.saturating_add(if edits.rebased {
                    edits.editor.base_bytes().len()
                } else {
                    0
                })
            }
            Self::Workbook(workbook) => workbook.snapshot_weight(),
        }
    }

    pub(crate) fn draft(&self) -> Vec<(Target, DraftValue)> {
        match self {
            Self::Workbook(workbook) => workbook
                .draft_cells()
                .filter(|edit| !workbook.is_merged_follower(edit.sheet, edit.row, edit.column))
                .map(|edit| {
                    (
                        Target::Cell(edit.sheet, edit.row, edit.column),
                        DraftValue::from_cell(edit.value),
                    )
                })
                .collect(),
            Self::Slides(edits) => edits
                .changes
                .0
                .iter()
                .map(|(target, value)| (*target, (**value).clone()))
                .collect(),
        }
    }

    pub(crate) fn encode(&self) -> Result<Vec<u8>> {
        match self {
            Self::Workbook(workbook) => Ok(workbook.save_bytes()?),
            Self::Slides(edits) => Ok(edits.editor.save_bytes()?),
        }
    }
}

fn slide_layout(editor: &PresentationEditor<'_>, index: usize) -> Result<Option<SlideLayout>> {
    if index < editor.presentation().slides().len() {
        Ok(Some(editor.slide_layout(index)?))
    } else {
        Ok(None)
    }
}

pub(crate) use skaf_sheets_engine::{CellKind, GridCell};

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(crate) enum DraftValue {
    Text(String),
    Number(f64),
    Boolean(bool),
    Blank,
    Geometry(Geometry),
    TextBox { bounds: Geometry, text: String },
    Formula(String),
}

impl DraftValue {
    pub(crate) fn parse_cell_editor(input: String, kind: CellKind) -> Result<Self> {
        match input.as_str() {
            "" => Ok(Self::Blank),
            text if text.starts_with('=') => Ok(Self::Formula(input)),
            text if text.starts_with('\'') => Ok(Self::Text(text[1..].to_owned())),
            _ => Self::parse(input, kind),
        }
    }

    pub(crate) fn parse(input: String, kind: CellKind) -> Result<Self> {
        match kind {
            CellKind::Text if input.is_empty() => Ok(Self::Blank),
            CellKind::Text => Ok(Self::Text(input)),
            CellKind::Number => Ok(Self::Number(
                input.trim().parse().context("Enter a valid number.")?,
            )),
            CellKind::Boolean if input.eq_ignore_ascii_case("true") => Ok(Self::Boolean(true)),
            CellKind::Boolean if input.eq_ignore_ascii_case("false") => Ok(Self::Boolean(false)),
            CellKind::Boolean => bail!("Enter TRUE or FALSE."),
        }
    }

    pub(crate) fn weight(&self) -> usize {
        match self {
            Self::Text(text) | Self::Formula(text) | Self::TextBox { text, .. } => text.len(),
            _ => 0,
        }
    }

    pub(crate) fn cell_value(&self) -> Result<CellValue<'_>> {
        Ok(match self {
            Self::Text(value) => CellValue::Text(value),
            Self::Formula(value) => CellValue::Formula(value),
            Self::Number(value) => CellValue::Number(*value),
            Self::Boolean(value) => CellValue::Boolean(*value),
            Self::Blank => CellValue::Blank,
            _ => bail!("The value is not a workbook cell."),
        })
    }

    pub(crate) fn from_cell(cell: CellValue<'_>) -> Self {
        match cell {
            CellValue::Text(value) => Self::Text(value.to_owned()),
            CellValue::Formula(value) => Self::Formula(value.to_owned()),
            CellValue::Number(value) => Self::Number(value),
            CellValue::Boolean(value) => Self::Boolean(value),
            CellValue::Blank => Self::Blank,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) enum Target {
    Cell(usize, u32, u32),
    Paragraph(usize, usize),
    Hidden(usize),
    TextBox(usize, usize),
    Shape(usize, u32),
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
pub(crate) struct Geometry {
    pub(crate) x: i64,
    pub(crate) y: i64,
    pub(crate) width: u64,
    pub(crate) height: u64,
}

impl From<ShapeBounds> for Geometry {
    fn from(bounds: ShapeBounds) -> Self {
        Self {
            x: bounds.x,
            y: bounds.y,
            width: bounds.width,
            height: bounds.height,
        }
    }
}

impl From<Geometry> for ShapeBounds {
    fn from(bounds: Geometry) -> Self {
        Self {
            x: bounds.x,
            y: bounds.y,
            width: bounds.width,
            height: bounds.height,
        }
    }
}

#[derive(Clone, Default)]
pub(crate) struct Changes(BTreeMap<Target, Arc<DraftValue>>);

impl Changes {
    pub(crate) fn get(&self, key: Target) -> Option<&DraftValue> {
        self.0.get(&key).map(Arc::as_ref)
    }

    pub(crate) fn text_boxes(&self, slide: usize) -> impl Iterator<Item = (usize, &str)> {
        self.0
            .range(Target::TextBox(slide, 0)..=Target::TextBox(slide, usize::MAX))
            .filter_map(|(key, value)| match (key, &**value) {
                (Target::TextBox(_, id), DraftValue::TextBox { text, .. }) => {
                    Some((*id, text.as_str()))
                }
                _ => None,
            })
    }

    fn check_size(&self) -> Result<()> {
        ensure!(
            self.0.len() <= 16_384
                && self
                    .0
                    .values()
                    .fold(0usize, |sum, value| sum.saturating_add(value.weight()))
                    <= MAX_DRAFT_BYTES,
            "Too many changes are staged."
        );
        Ok(())
    }
}

#[derive(Clone)]
pub(crate) struct SlideEdits {
    editor: PresentationEditor<'static>,
    rebased: bool,
    changes: Changes,
    text_box_ids: Arc<BTreeMap<(usize, usize), u32>>,
}

impl SlideEdits {
    fn new(editor: PresentationEditor<'static>, rebased: bool) -> Self {
        Self {
            editor,
            rebased,
            changes: Changes::default(),
            text_box_ids: Arc::default(),
        }
    }

    fn stage(&mut self, target: Target, value: DraftValue) -> Result<()> {
        let command = match (target, &value) {
            (Target::Paragraph(slide, paragraph), DraftValue::Text(text)) => {
                SlideCommand::SetParagraph {
                    slide,
                    paragraph,
                    text: text.clone(),
                }
            }
            (Target::Hidden(slide), DraftValue::Boolean(hidden)) => SlideCommand::SetHidden {
                slide,
                hidden: *hidden,
            },
            (Target::TextBox(slide, index), DraftValue::TextBox { bounds, text }) => {
                if let Some(&shape) = self.text_box_ids.get(&(slide, index)) {
                    SlideCommand::SetInsertedText {
                        slide,
                        shape,
                        text: text.clone(),
                    }
                } else {
                    SlideCommand::InsertTextBox {
                        slide,
                        bounds: (*bounds).into(),
                        text: text.clone(),
                    }
                }
            }
            (Target::Shape(slide, shape), DraftValue::Geometry(bounds)) => {
                SlideCommand::SetBounds {
                    slide,
                    shape,
                    bounds: (*bounds).into(),
                }
            }
            _ => bail!("The recovery contains an invalid presentation edit."),
        };
        let result = self.editor.execute(command)?;
        if let (Target::TextBox(slide, index), Some(shape)) = (target, result.shape) {
            Arc::make_mut(&mut self.text_box_ids).insert((slide, index), shape);
        }
        self.changes.0.insert(target, Arc::new(value));
        self.changes.check_size()
    }
}

fn directory(path: &Path) -> Result<(confined_files::Root, &Path)> {
    let name = path.file_name().context("Choose a file name.")?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    Ok((
        confined_files::Root::open(parent).map_err(anyhow::Error::msg)?,
        Path::new(name),
    ))
}

pub(crate) fn read_local(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let (root, name) = directory(path)?;
    Ok(root.read(name, limit).map_err(anyhow::Error::msg)?.1)
}

pub(crate) fn save_slide_export(mut path: PathBuf, format: &str, bytes: &[u8]) -> Result<PathBuf> {
    if path.extension().is_none() {
        path.set_extension(format);
    }
    ensure!(
        path.extension()
            .is_some_and(|value| value.eq_ignore_ascii_case(format)),
        "Use a .{format} extension for the export."
    );
    let (root, name) = directory(&path)?;
    root.save_bytes(name, bytes)
        .map_err(anyhow::Error::msg)
        .context("Could not save the export. Choose a new name if the file already exists.")?;
    Ok(path)
}

pub(crate) fn save_copy(mut path: PathBuf, source: &Source, edits: &Edits) -> Result<PathBuf> {
    if path.extension().is_none() {
        path.set_extension(source.extension);
    }
    ensure!(
        extension(&path) == Some(source.extension),
        "Save the copy with the .{} file extension.",
        source.extension
    );
    let (root, name) = directory(&path)?;
    let bytes = match (edits, name.to_str()) {
        (Edits::Workbook(workbook), Some(filename)) => workbook.save_bytes_for_filename(filename)?,
        _ => edits.encode()?,
    };
    ensure!(
        bytes.len() as u64 <= MAX_BYTES,
        "The edited file exceeds 256 MiB."
    );
    root.save_bytes(name, &bytes)
        .map_err(anyhow::Error::msg)
        .context("Could not save this copy. Choose a new name if the file already exists.")?;
    Ok(path)
}

pub(crate) fn address(input: &str) -> Option<(u32, u32)> {
    let input = input.trim();
    let input = input.strip_prefix('$').unwrap_or(input);
    let split = input.find(|ch: char| !ch.is_ascii_alphabetic())?;
    let (column, row) = input.split_at(split);
    let row = row.strip_prefix('$').unwrap_or(row);
    if column.is_empty()
        || column.len() > 3
        || row.len() > 7
        || !row.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let row = row.parse::<u32>().ok()?.checked_sub(1)?;
    let column = column.bytes().fold(0u32, |sum, byte| {
        sum * 26 + u32::from(byte.to_ascii_uppercase() - b'A' + 1)
    }) - 1;
    (row < GRID_ROWS && column < GRID_COLUMNS).then_some((row, column))
}

pub(crate) fn column_label(mut column: u32) -> String {
    let mut text = Vec::with_capacity(3);
    loop {
        text.push(char::from(b'A' + (column % 26) as u8));
        if column < 26 {
            break;
        }
        column = column / 26 - 1;
    }
    text.into_iter().rev().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use skaf_sheets_engine::WorkbookEditor;
    use std::fs;

    #[test]
    fn parses_absolute_excel_addresses() {
        assert_eq!(address(" A1 "), Some((0, 0)));
        assert_eq!(address("d24"), Some((23, 3)));
        assert_eq!(
            address("XFD1048576"),
            Some((GRID_ROWS - 1, GRID_COLUMNS - 1))
        );
        assert_eq!(column_label(16_383), "XFD");
        for invalid in ["A0", "1", "AA", "XFE1", "A1048577", "A.1", "A+1", "=A1"] {
            assert_eq!(address(invalid), None, "{invalid}");
        }
    }

    #[test]
    fn workbook_copy_is_exclusive_and_contains_the_staged_value() -> Result<()> {
        let source = Source {
            kind: Kind::Workbook,
            path: None,
            extension: "xlsx",
        };
        let bytes = skaf_sheets_engine::new_workbook()?;
        let temporary = tempfile::tempdir()?;
        let destination = temporary.path().join("Budget");
        let mut changes = Edits::open(Kind::Workbook, Arc::from(bytes.clone()), vec![])?;
        changes.stage(Target::Cell(0, 2, 3), DraftValue::Number(42.0))?;
        let saved = save_copy(destination.clone(), &source, &changes)?;
        assert_eq!(saved, destination.with_extension("xlsx"));
        let output = fs::read(&saved)?;
        let workbook = WorkbookEditor::open(&output)?;
        assert_eq!(workbook.read_cell(0, 2, 3)?.as_deref(), Some("42"));
        assert_eq!(
            workbook.read_grid(0, 1, 2, 3, 3)?,
            vec![
                vec![None, None, None],
                vec![None, Some("42".to_owned()), None],
                vec![None, None, None]
            ]
        );
        assert!(save_copy(destination, &source, &changes).is_err());
        assert_eq!(fs::read(&saved)?, output);
        assert_eq!(WorkbookEditor::open(&bytes)?.read_cell(0, 2, 3)?, None);
        Ok(())
    }

    #[test]
    fn prevents_saving_a_macro_workbook_with_an_xlsx_suffix() -> Result<()> {
        let source = Source {
            kind: Kind::Workbook,
            path: Some("Budget.xlsm".into()),
            extension: "xlsm",
        };
        let temporary = tempfile::tempdir()?;
        let destination = temporary.path().join("Budget.xlsx");
        let bytes = skaf_slides_engine::new_presentation()?;
        let empty = Edits::open(Kind::Presentation, bytes.into(), vec![])?;
        assert!(save_copy(destination.clone(), &source, &empty).is_err());
        assert!(!destination.exists());
        Ok(())
    }

    #[test]
    fn presentation_copy_reopens_with_edited_title_and_visibility() -> Result<()> {
        let source = Source {
            kind: Kind::Presentation,
            path: None,
            extension: "pptx",
        };
        let bytes = skaf_slides_engine::new_presentation()?;
        let temporary = tempfile::tempdir()?;
        let mut changes = Edits::open(Kind::Presentation, bytes.into(), vec![])?;
        changes.stage(
            Target::Paragraph(0, 0),
            DraftValue::Text("Progress update".into()),
        )?;
        changes.stage(Target::Hidden(0), DraftValue::Boolean(true))?;
        let saved = save_copy(temporary.path().join("Brief"), &source, &changes)?;
        let document = Presentation::open(&fs::read(saved)?)?;
        assert_eq!(document.slides()[0].paragraphs[0], "Progress update");
        assert!(document.slides()[0].hidden);
        Ok(())
    }

    #[test]
    fn presentation_rebase_preserves_deck_and_object_changes_in_recovery() -> Result<()> {
        use skaf_slides_engine::{Geometry, speaker_notes};

        let original = skaf_slides_engine::new_presentation()?;
        let mut edits = Edits::open(Kind::Presentation, original.clone().into(), vec![])?;
        edits.stage(
            Target::Paragraph(0, 0),
            DraftValue::Text("West Ridge".into()),
        )?;
        let bounds = ShapeBounds {
            x: 900_000,
            y: 2_000_000,
            width: 3_500_000,
            height: 2_000_000,
        };
        let (edits, inserted) = edits.apply_slide_command(SlideCommand::InsertShape {
            slide: 0,
            bounds,
            geometry: Geometry::Ellipse,
        })?;
        let shape = inserted.shape.context("Expected an inserted shape")?;
        let (edits, added) = edits.apply_slide_command(SlideCommand::Add {
            after: 0,
            layout: None,
        })?;
        assert_eq!(added.slide, 1);
        let (rebased, _) = edits.apply_slide_command(SlideCommand::SetNotes {
            slide: added.slide,
            text: "Check the ridge.".into(),
        })?;
        let recovered = Edits::open(
            Kind::Presentation,
            Arc::from(rebased.recovery_base(&original)),
            rebased.draft(),
        )?;
        let output = recovered.encode()?;
        let deck = Presentation::open(&output)?;
        assert_eq!(deck.slides().len(), 2);
        assert_eq!(deck.slides()[0].paragraphs[0], "West Ridge");
        assert_eq!(speaker_notes(&output, 1)?, "Check the ridge.");
        let layout = recovered
            .slide_editor()
            .context("Expected recovered slide editor")?
            .slide_layout(0)?;
        assert!(
            layout
                .shapes
                .iter()
                .any(|item| item.id == shape && item.bounds == bounds)
        );
        assert_eq!(Presentation::open(&original)?.slides().len(), 1);
        let png = skaf_slides_engine::DeckCraftPreview::open(&output)?.render_png(0, 320, 180)?;
        let folder = tempfile::tempdir()?;
        let exported = save_slide_export(folder.path().join("Slide 1"), "png", &png)?;
        assert_eq!(fs::read(&exported)?, png);
        assert!(save_slide_export(exported, "png", &png).is_err());
        Ok(())
    }
}
