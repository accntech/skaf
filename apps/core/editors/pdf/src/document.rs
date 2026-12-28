//! Desktop file dialogs and persistence for Skaf sessions.
use anyhow::{Context, Result, ensure};
use skaf_pdf_engine::{DocId, Edit, Session, input};
use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
};
use tempfile::NamedTempFile;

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
    save_with(session, id, path, |bytes| write_file(path, bytes, true))
}

pub(crate) fn save_selected(
    session: &mut Session,
    id: DocId,
    path: &Path,
    replacement: Option<skaf_docs::SaveReplacement>,
) -> Result<()> {
    save_with(session, id, path, |bytes| match replacement {
        Some(replacement) => replacement.publish(path, bytes),
        None => write_file(path, bytes, false),
    })
}

fn save_with(
    session: &mut Session,
    id: DocId,
    path: &Path,
    publish: impl FnOnce(&[u8]) -> Result<()>,
) -> Result<()> {
    let bytes = session.save_bytes(id)?;
    session.check_save(id, &bytes)?;
    session.check_tab_save_destination(id, path)?;
    publish(bytes.as_slice())?;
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

/// Group only consecutive forward pages. Repetition, gaps and reverse order
/// are meaningful in both the organizer and Combine.
pub(crate) fn page_runs(
    pages: impl IntoIterator<Item = usize>,
) -> impl Iterator<Item = (usize, usize)> {
    let mut pages = pages.into_iter().peekable();
    std::iter::from_fn(move || {
        let first = pages.next()?;
        let mut last = first;
        while last
            .checked_add(1)
            .is_some_and(|next| pages.next_if_eq(&next).is_some())
        {
            last += 1;
        }
        Some((first, last))
    })
}

pub(crate) fn range_text(
    pages: impl IntoIterator<Item = usize>,
    page_number: impl Fn(usize) -> String,
) -> String {
    let mut parts = Vec::new();
    for (first, last) in page_runs(pages) {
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
    use crate::preferences::Preferences;
    use std::fs;

    #[test]
    fn page_runs_preserve_duplicates_gaps_and_direction() {
        assert_eq!(
            page_runs([2, 3, 3, 1, 0, 1, 4]).collect::<Vec<_>>(),
            [(2, 3), (3, 3), (1, 1), (0, 1), (4, 4)]
        );
        assert_eq!(page_runs([]).next(), None);
    }

    #[test]
    fn saves_and_loads_skaf_preferences() {
        let path = Preferences::config_dir()
            .unwrap()
            .join("skaf/preferences.json");
        let mut preferences = Preferences {
            follow_system: false,
            dark: true,
            ..Default::default()
        };
        preferences.set_comment_author("Jordan").unwrap();
        assert!(path.is_file());
        let saved = Preferences::load();
        assert!(saved.dark && !saved.follow_system);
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
        let id = app.open_new("Example.pdf", app.create_blank(612., 792., 2)?)?;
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
        let mut app = session();
        let bytes = app.create_blank(612., 792., 1)?;
        fs::write(&path, bytes.as_slice())?;
        let name = Some(path.to_string_lossy().into_owned());
        let id = app.open("Example.pdf", name.clone(), bytes.clone(), None)?;
        let other = app.open("Example.pdf", name, bytes.clone(), None)?;
        assert!(save(&mut app, id, &path).is_err());
        assert_eq!(fs::read(&path)?, bytes.as_slice());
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
        use skaf_pdf_engine::{NewAnnotation, Shape, Style};
        let mut app = session();
        let bytes = app.create_blank(612., 792., 6)?;
        let original = app.open("Example.pdf", None, bytes, None)?;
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
        let id = app.open_new("Example.pdf", app.create_blank(612., 792., 6)?)?;
        let name = "Observation".to_owned();
        app.apply(
            id,
            Edit::AddField {
                page: 0,
                rect: [72., 72., 252., 96.],
                kind: skaf_pdf_engine::NewField::Text { multiline: false },
                name: Some(name.clone()),
            },
        )?;
        app.apply(
            id,
            Edit::SetFieldValue {
                name,
                value: skaf_pdf_engine::FieldValue::Text("Fresh snow on the summit".into()),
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
        use skaf_pdf_engine::{HeaderFooter, Protection, Watermark};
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
