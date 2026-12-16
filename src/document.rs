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

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Preferences {
    pub recent: Vec<PathBuf>,
    pub dark: bool,
    #[serde(default)]
    pub comment_author: String,
    #[serde(default)]
    pub(super) combine: crate::combine::Options,
    #[serde(default)]
    pub(super) alignment: crate::alignment::Settings,
}

impl Preferences {
    pub fn annotation_author(&self) -> &str {
        let name = self.comment_author.trim();
        if name.is_empty() { "User" } else { name }
    }

    pub fn set_comment_author(&mut self, name: &str) -> Result<()> {
        let name = name.trim();
        ensure!(
            name.chars().count() <= 100 && !name.chars().any(char::is_control),
            "Use a name of up to 100 characters on one line."
        );
        let mut updated = self.clone();
        updated.comment_author = name.into();
        updated.persist()?;
        self.comment_author = updated.comment_author;
        Ok(())
    }

    #[cfg(not(test))]
    fn config_dir() -> Option<PathBuf> {
        dirs::config_dir()
    }

    #[cfg(test)]
    fn config_dir() -> Option<PathBuf> {
        // UI tests dispatch real commands. Keep their preferences off the user's profile.
        thread_local! {
            static DIR: tempfile::TempDir = tempfile::tempdir().unwrap();
        }
        Some(DIR.with(|dir| dir.path().to_path_buf()))
    }

    pub fn load() -> Self {
        Self::config_dir()
            .and_then(|dir| {
                match fs::read(dir.join(PREFERENCES_FILE)) {
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        fs::read(dir.join("PDFox/preferences.json"))
                    }
                    result => result,
                }
                .ok()
            })
            .and_then(|data| serde_json::from_slice(&data).ok())
            .unwrap_or_default()
    }

    pub fn persist(&self) -> Result<()> {
        let path = Self::config_dir()
            .context("No settings directory")?
            .join(PREFERENCES_FILE);
        fs::create_dir_all(path.parent().context("Invalid settings path")?)?;
        write_file(&path, &serde_json::to_vec_pretty(self)?, true)
    }

    pub fn remember(&mut self, path: &Path) {
        self.recent.retain(|p| p != path);
        self.recent.insert(0, path.into());
        self.recent.truncate(12);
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
    let doc = session.get(id).context("The document was closed")?;
    if path.exists() {
        let dest = path.canonicalize()?;
        for other in session.docs() {
            if other
                .path
                .as_deref()
                .and_then(|p| fs::canonicalize(p).ok())
                .as_ref()
                == Some(&dest)
            {
                ensure!(
                    id == other.id,
                    "This file is open in another tab. Save under a different name."
                );
                ensure!(
                    doc.matches_saved_file(&dest)?,
                    "The file changed on disk. Use Save as to keep both versions."
                );
            }
        }
    }
    let bytes = session.save_bytes(id)?;
    session.check_save(id, &bytes)?;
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
    fn loads_legacy_preferences_until_baya_pdf_saves_them() {
        let config = Preferences::config_dir().unwrap();
        let legacy = config.join("PDFox/preferences.json");
        fs::create_dir_all(legacy.parent().unwrap()).unwrap();
        let json = br#"{"recent":[],"dark":true,"comment_author":"Riley"}"#;
        fs::write(&legacy, json).unwrap();

        let mut preferences = Preferences::load();
        assert!(preferences.dark);
        assert_eq!(preferences.comment_author, "Riley");
        preferences.set_comment_author("Jordan").unwrap();

        assert_eq!(Preferences::load().comment_author, "Jordan");
        assert_eq!(fs::read(legacy).unwrap(), json);
        assert!(config.join(PREFERENCES_FILE).is_file());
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
