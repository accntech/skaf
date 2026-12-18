//! Desktop file dialogs and persistence for Baya PDF sessions.
use anyhow::{Context, Result, ensure};
use baya_pdf_engine::{DocId, Edit, Session, input};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
};
use tempfile::NamedTempFile;

pub const EXAMPLE: &str = "Alpine Field Notes.pdf";
pub const GUIDE: &[u8] = include_bytes!("../assets/Alpine Field Notes.pdf");
const PREFERENCES_FILE: &str = "baya-pdf/preferences.json";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Startup {
    #[default]
    Sample,
    Home,
    Restore,
    New,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub startup: Startup,
    pub open_tabs: Vec<PathBuf>,
    pub remember_recent: bool,
    pub recent_limit: usize,
    pub reading: crate::reading::Settings,
    pub editing: crate::editing::Settings,
    pub saving: crate::saving::Settings,
    pub reduce_motion: bool,
    pub increase_contrast: bool,
    pub crosshair: Option<bool>,
    pub canvas_color: Option<u32>,
    pub recovery_minutes: u8,
    pub recent: Vec<PathBuf>,
    pub dark: bool,
    // Older profiles only stored the explicit dark-mode flag.
    #[serde(default)]
    pub follow_system: bool,
    #[serde(default)]
    pub themes: crate::ui::appearance::Themes,
    #[serde(default)]
    pub comment_author: String,
    #[serde(default)]
    pub(super) combine: crate::combine::Options,
    #[serde(default)]
    pub(super) alignment: crate::alignment::Settings,
    #[serde(default)]
    pub(super) printing: crate::dialogs::PrintDefaults,
    pub(super) last_printer: Option<String>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            startup: Startup::Sample,
            open_tabs: vec![],
            remember_recent: true,
            recent_limit: 12,
            reading: Default::default(),
            editing: Default::default(),
            saving: Default::default(),
            reduce_motion: false,
            increase_contrast: false,
            crosshair: None,
            canvas_color: None,
            recovery_minutes: 0,
            recent: vec![],
            dark: false,
            follow_system: false,
            themes: Default::default(),
            comment_author: String::new(),
            combine: Default::default(),
            alignment: Default::default(),
            printing: Default::default(),
            last_printer: None,
        }
    }
}

impl Preferences {
    pub fn clear_history(&mut self) {
        self.recent.clear();
        self.open_tabs.clear();
        self.reading.clear_history();
    }

    pub fn prune_history(&mut self) {
        self.recent_limit = self.recent_limit.clamp(1, 100);
        if !self.remember_recent {
            self.clear_history();
            if self.startup == Startup::Restore {
                self.startup = Startup::Home;
            }
            return;
        }
        self.recent.truncate(self.recent_limit);
        self.open_tabs.retain(|p| self.recent.contains(p));
        self.reading.prune_history(&self.recent);
    }

    pub fn annotation_author(&self) -> &str {
        let name = self.comment_author.trim();
        if name.is_empty() { "User" } else { name }
    }

    pub fn validate_author(name: &str) -> Result<&str> {
        let name = name.trim();
        ensure!(
            name.chars().count() <= 100 && !name.chars().any(char::is_control),
            "Use a name of up to 100 characters on one line."
        );
        Ok(name)
    }

    pub fn set_comment_author(&mut self, name: &str) -> Result<()> {
        let name = Self::validate_author(name)?;
        let mut updated = self.clone();
        updated.comment_author = name.into();
        updated.persist()?;
        self.comment_author = updated.comment_author;
        Ok(())
    }

    #[cfg(not(test))]
    pub(crate) fn config_dir() -> Option<PathBuf> {
        dirs::config_dir()
    }

    #[cfg(test)]
    pub(crate) fn config_dir() -> Option<PathBuf> {
        // UI tests dispatch real commands. Keep their preferences off the user's profile.
        thread_local! {
            static DIR: tempfile::TempDir = tempfile::tempdir().unwrap();
        }
        Some(DIR.with(|dir| dir.path().to_path_buf()))
    }

    pub fn load() -> Self {
        let mut prefs = Self::config_dir()
            .and_then(|dir| fs::read(dir.join(PREFERENCES_FILE)).ok())
            .and_then(|data| serde_json::from_slice(&data).ok())
            .unwrap_or_else(|| Self {
                follow_system: true,
                ..Self::default()
            });
        prefs.prune_history();
        prefs
    }

    pub fn persist(&self) -> Result<()> {
        let path = Self::config_dir()
            .context("No settings directory")?
            .join(PREFERENCES_FILE);
        fs::create_dir_all(path.parent().context("Invalid settings path")?)?;
        write_file(&path, &serde_json::to_vec_pretty(self)?, true)
    }

    pub fn remember(&mut self, path: &Path) {
        if !self.remember_recent {
            return;
        }
        self.recent.retain(|p| p != path);
        self.recent.insert(0, path.into());
        self.prune_history();
        if let Err(error) = self.persist() {
            eprintln!("Could not update recent documents. {error}");
        }
    }
}

pub fn write_file(path: &Path, bytes: &[u8], overwrite: bool) -> Result<()> {
    let parent = path.parent().context("Choose a file name")?;
    let mut file = NamedTempFile::new_in(parent)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    if overwrite {
        if let Ok(meta) = path.metadata() {
            ensure!(
                !meta.permissions().readonly(),
                "This file is read-only. Choose Save as instead."
            );
            file.as_file().set_permissions(meta.permissions())?;
        }
        file.persist(path)?;
    } else {
        file.persist_noclobber(path)?;
    }
    Ok(())
}

pub fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

/// Attachment filenames come from the PDF and may use another platform's separators.
pub fn attachment_name(raw: &str) -> String {
    let leaf = raw
        .rsplit(['/', '\\', ':'])
        .next()
        .unwrap_or_default()
        .trim();
    if matches!(leaf, "" | "." | "..") || leaf.contains(char::is_control) {
        "attachment".into()
    } else {
        leaf.into()
    }
}

pub fn session() -> Session {
    Session::new()
}

pub fn save(session: &mut Session, id: DocId, path: &Path) -> Result<()> {
    let bytes = session.save_bytes(id)?;
    session.check_save(id, &bytes)?;
    session.check_tab_save_destination(id, path)?;
    write_file(path, bytes.as_slice(), true)?;
    session.mark_saved(id, bytes, Some(path.to_string_lossy().into_owned()))?;
    Ok(())
}

pub fn pages(input: &str, count: usize) -> Result<Vec<usize>> {
    let number = |value: &str| -> Result<usize> {
        let n: usize = value
            .trim()
            .parse()
            .context("Enter page numbers, for example 1, 3-5")?;
        ensure!(
            (1..=count).contains(&n),
            "Choose pages between 1 and {count}."
        );
        Ok(n - 1)
    };
    let mut result = vec![];
    for part in input.split(',') {
        let (first, last) = part.split_once('-').unwrap_or((part, part));
        let (first, last) = (number(first)?, number(last)?);
        ensure!(first <= last, "Enter each range in ascending order.");
        ensure!(
            result.len() + (last - first) < 100_000,
            "Too many pages in this selection."
        );
        result.extend(first..=last);
    }
    Ok(result)
}

pub(crate) fn range_text(
    pages: impl IntoIterator<Item = usize>,
    page_number: impl Fn(usize) -> String,
) -> String {
    let mut pages = pages.into_iter().peekable();
    let mut parts = Vec::new();
    while let Some(first) = pages.next() {
        let mut last = first;
        while pages.next_if_eq(&(last + 1)).is_some() {
            last += 1;
        }
        let start = page_number(first + 1);
        parts.push(if first == last {
            start
        } else {
            format!("{start}-{}", page_number(last + 1))
        });
    }
    parts.join(", ")
}

pub fn insert_files(
    session: &mut Session,
    id: DocId,
    after: usize,
    files: Vec<PathBuf>,
) -> Result<()> {
    let bytes = if let [path] = files.as_slice() {
        let data = Arc::new(input::read(path)?);
        session.insert_source(id, &name(path), &data)?.1
    } else {
        session.combine_files(files.iter().map(|path| (name(path), path)))?
    };
    session.apply(
        id,
        Edit::InsertPagesFrom {
            name: "Pages.pdf".into(),
            bytes,
            pages: None,
            at: after + 1,
            field_conflicts: Default::default(),
        },
    )?;
    Ok(())
}

pub fn size_label(bytes: usize) -> String {
    match bytes {
        0..=1023 => format!("{bytes} B"),
        1024..=1_048_575 => format!("{:.1} KB", bytes as f64 / 1024.),
        _ => format!("{:.2} MB", bytes as f64 / 1_048_576.),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_and_loads_baya_pdf_preferences() {
        let path = Preferences::config_dir()
            .unwrap()
            .join("baya-pdf/preferences.json");
        let mut preferences = Preferences {
            dark: true,
            ..Default::default()
        };
        preferences.set_comment_author("Jordan").unwrap();
        assert!(path.is_file());
        let saved = Preferences::load();
        assert!(saved.dark);
        assert_eq!(saved.comment_author, "Jordan");
    }

    #[test]
    fn attachment_names_are_single_file_names() {
        assert_eq!(attachment_name(r"..\foo/..\report.pdf"), "report.pdf");
        for name in ["..", "folder/", "a/.", "a\0b", " "] {
            assert_eq!(attachment_name(name), "attachment");
        }
    }

    #[test]
    fn explicit_page_order_and_invalid_ranges() {
        assert_eq!(pages("4, 1-2", 5).unwrap(), [3, 0, 1]);
        for s in ["0", "1-", "2-1", "4,6", ""] {
            assert!(pages(s, 5).is_err());
        }
    }

    #[test]
    fn original_stays_intact_until_save_and_external_changes_survive() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("example.pdf");
        let mut app = session();
        let id = app.open(EXAMPLE, None, Arc::new(GUIDE.to_vec()), None)?;
        let n = app.get(id).unwrap().info.pages.len();
        app.apply(id, Edit::DeletePages { pages: vec![0] })?;
        app.undo(id)?;
        assert_eq!(app.get(id).unwrap().info.pages.len(), n);
        app.redo(id)?;
        save(&mut app, id, &path)?;
        assert!(!app.get(id).unwrap().dirty);
        let mut check = session();
        let reopened = check.open("saved.pdf", None, Arc::new(fs::read(&path)?), None)?;
        assert_eq!(check.get(reopened).unwrap().info.pages.len(), n - 1);
        save(&mut app, id, &path)?;
        fs::write(&path, b"newer version")?;
        assert!(save(&mut app, id, &path).is_err());
        assert_eq!(fs::read(&path)?, b"newer version");
        Ok(())
    }

    #[test]
    fn saving_to_another_open_tab_is_refused_even_if_both_are_current() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("example.pdf");
        fs::write(&path, GUIDE)?;
        let mut app = session();
        let name = Some(path.to_string_lossy().into_owned());
        let id = app.open(EXAMPLE, name.clone(), Arc::new(GUIDE.to_vec()), None)?;
        let other = app.open(EXAMPLE, name, Arc::new(GUIDE.to_vec()), None)?;
        assert!(save(&mut app, id, &path).is_err());
        assert_eq!(fs::read(&path)?, GUIDE);
        app.close(other);
        save(&mut app, id, &path)
    }

    #[test]
    fn comment_identity_is_independent_of_app_name() {
        let mut prefs = Preferences::default();
        assert_eq!(prefs.annotation_author(), "User");
        prefs.comment_author = "  Alice  ".to_owned();
        assert_eq!(prefs.annotation_author(), "Alice");
        prefs.comment_author = "   ".to_owned();
        assert_eq!(prefs.annotation_author(), "User");
    }
    #[test]
    fn extracted_pages_and_annotations_round_trip() -> Result<()> {
        use baya_pdf_engine::{NewAnnotation, Shape, Style};
        let mut app = session();
        let original = app.open(EXAMPLE, None, Arc::new(GUIDE.to_vec()), None)?;
        let bytes = app.extract(original, &pages("2-3, 5", 6)?)?;
        let id = app.open_new("Excerpt.pdf", bytes)?;
        let shape = Shape::Note {
            at: [90., 500.],
            icon: Default::default(),
        };
        app.apply(
            id,
            Edit::AddAnnotation(NewAnnotation {
                page: 0,
                style: Style::default_for(&shape),
                shape,
                contents: "Review this section".into(),
                author: Preferences::default().annotation_author().into(),
            }),
        )?;
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("Excerpt.pdf");
        save(&mut app, id, &path)?;
        let reopened = app.open("Excerpt.pdf", None, Arc::new(fs::read(path)?), None)?;
        let info = &app.get(reopened).unwrap().info;
        assert_eq!(info.pages.len(), 3);
        assert!(
            info.annotations
                .iter()
                .any(|a| a.page == 0 && a.contents.as_deref() == Some("Review this section"))
        );
        assert!(!app.get(original).unwrap().dirty);
        Ok(())
    }

    #[test]
    fn fill_then_flatten_preserves_pages_and_allows_undo() -> Result<()> {
        let mut app = session();
        let id = app.open(EXAMPLE, None, Arc::new(GUIDE.to_vec()), None)?;
        let name = app.get(id).unwrap().info.fields[0].name.clone();
        app.apply(
            id,
            Edit::SetFieldValue {
                name,
                value: baya_pdf_engine::FieldValue::Text("Fresh snow on the summit".into()),
            },
        )?;
        app.apply(
            id,
            Edit::Flatten {
                comments: true,
                fields: true,
            },
        )?;
        let bytes = app.save_bytes(id)?;
        app.check_save(id, &bytes)?;
        let flat = app.open("Flat.pdf", None, bytes, None)?;
        let info = &app.get(flat).unwrap().info;
        assert_eq!(info.pages.len(), 6);
        assert!(info.fields.is_empty());
        app.undo(id)?;
        let field = &app.get(id).unwrap().info.fields[0];
        assert_eq!(field.value.as_deref(), Some("Fresh snow on the summit"));
        Ok(())
    }

    #[test]
    fn stamped_and_protected_document_requires_password() -> Result<()> {
        use baya_pdf_engine::{HeaderFooter, Protection, Watermark};
        let mut app = session();
        let blank = app.create_blank(612., 792., 2)?;
        let id = app.open_new("Blank.pdf", blank)?;
        let mut settings = HeaderFooter::default();
        settings.text[4] = "<<1>>".into();
        app.apply(
            id,
            Edit::AddHeaderFooter {
                pages: vec![0, 1],
                settings,
                replace: false,
            },
        )?;
        app.apply(
            id,
            Edit::AddWatermark {
                pages: vec![0, 1],
                settings: Watermark {
                    text: "DRAFT".into(),
                    ..Default::default()
                },
                replace: false,
                file: None,
            },
        )?;
        app.apply(
            id,
            Edit::AddAttachment {
                name: "note.txt".into(),
                bytes: b"Sample".to_vec(),
                description: None,
                mime: None,
            },
        )?;
        app.apply(
            id,
            Edit::Protect(Protection {
                open_password: Some("example-only".into()),
                ..Default::default()
            }),
        )?;
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("Protected.pdf");
        assert!(app.get(id).unwrap().security_pending());
        save(&mut app, id, &path)?;
        assert!(!app.get(id).unwrap().security_pending());
        let bytes = Arc::new(fs::read(path)?);
        let mut reopened = session();
        assert!(
            reopened
                .open("Private.pdf", None, bytes.clone(), None)
                .is_err()
        );
        let id = reopened.open("Private.pdf", None, bytes, Some("example-only"))?;
        let doc = reopened.get(id).unwrap();
        assert_eq!(doc.info.pages.len(), 2);
        assert_eq!(doc.info.attachments[0].name, "note.txt");
        assert!(doc.security_summary().is_some());
        reopened.apply(id, Edit::RemoveProtection)?;
        assert!(reopened.get(id).unwrap().security_pending());
        reopened.undo(id)?;
        assert!(!reopened.get(id).unwrap().security_pending());
        Ok(())
    }
}
