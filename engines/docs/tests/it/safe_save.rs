//! Exercise the public save commands against files and directories owned by each test.
use serde_json::json;
use skaf_docs_engine::{Session, io};
use skaf_docs_model::{Document, StoryRef};
use std::{
    collections::BTreeSet,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
};
use tempfile::TempDir;

const SOURCE: &str = "An unsigned agreement";
const EDIT: &str = "An unsigned agreement\nThe reviewer added a correction.";
const SIBLING: &[u8] = b"Sibling data with a trailing newline.\n";

struct SaveCase {
    folder: TempDir,
    source: PathBuf,
    original_bytes: Vec<u8>,
    session: Session,
}

impl SaveCase {
    fn new(filename: &str) -> Self {
        let folder = tempfile::tempdir().expect("allocate a private directory");
        let source = folder.path().join(filename);
        let original_bytes = io::save_bytes(filename, &Document::from_text(SOURCE)).expect("encode the source document");
        fs::write(&source, &original_bytes).expect("create the source");
        let mut session = Session::new(Document::from_text(EDIT));
        session.path = Some(source.clone());
        session.dirty = true;
        Self { folder, source, original_bytes, session }
    }

    fn sibling(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    fn check_entries(&self, expected: &[&str]) {
        let names: BTreeSet<_> = fs::read_dir(self.folder.path()).unwrap().map(|entry| entry.unwrap().file_name()).collect();
        assert_eq!(names, expected.iter().copied().map(OsString::from).collect::<BTreeSet<_>>());
    }

    fn check_original(&self) {
        assert_eq!(fs::read(&self.source).unwrap(), self.original_bytes);
        assert_eq!(io::open_path(&self.source).unwrap().plain_text(StoryRef::Body), SOURCE);
    }

    fn replace_source(&self) {
        io::save_path(&self.source, &self.session.doc).expect("save over the current document");
        check_edited_file(&self.source);
    }

    fn attempt_blocked_copy(&mut self, destination: &Path) {
        let before = self.session.doc.clone();
        let depth = self.session.undo_depth();
        let selection = self.session.sel.clone();
        assert!(self.session.run("file.saveAs", &json!({ "path": destination })).is_err());
        assert!(self.session.dirty);
        assert_eq!(self.session.path.as_deref(), Some(self.source.as_path()));
        assert_eq!(self.session.doc, before);
        assert_eq!(self.session.undo_depth(), depth);
        assert_eq!(self.session.sel.drag.end, selection.drag.end);
        assert_eq!(self.session.sel.drag.start, selection.drag.start);
        self.check_original();
    }
}

fn check_edited_file(path: &Path) {
    let restored = io::open_path(path).expect("replacement is a readable document");
    assert_eq!(restored.plain_text(StoryRef::Body), EDIT);
}

#[test]
fn an_existing_temporary_file_is_not_overwritten_or_removed() {
    let case = SaveCase::new("contract.docx");
    let sibling = case.sibling("contract.docx.tmp");
    fs::write(&sibling, SIBLING).unwrap();
    case.replace_source();
    assert_eq!(fs::read(sibling).unwrap(), SIBLING);
    case.check_entries(&["contract.docx", "contract.docx.tmp"]);
}

#[test]
fn an_existing_temporary_directory_does_not_block_a_save() {
    let case = SaveCase::new("contract.docx");
    let sibling = case.sibling("contract.docx.tmp");
    fs::create_dir(&sibling).unwrap();
    let note = sibling.join("keep.txt");
    fs::write(&note, SIBLING).unwrap();
    case.replace_source();
    assert!(sibling.is_dir());
    assert_eq!(fs::read(note).unwrap(), SIBLING);
    assert_eq!(fs::read_dir(sibling).unwrap().count(), 1);
    case.check_entries(&["contract.docx", "contract.docx.tmp"]);
}

#[cfg(unix)]
#[test]
fn temporary_links_cannot_redirect_a_save_into_the_original_or_a_neighbour() {
    for link_to in ["contract.docx", "existing.txt", "absent.txt"] {
        let case = SaveCase::new("contract.docx");
        let existing = case.sibling("existing.txt");
        fs::write(&existing, SIBLING).unwrap();
        let link = case.sibling("contract.docx.tmp");
        let target = case.sibling(link_to);
        std::os::unix::fs::symlink(&target, &link).unwrap();

        case.replace_source();
        assert!(fs::symlink_metadata(&case.source).unwrap().file_type().is_file());
        assert_eq!(fs::read_link(&link).unwrap(), target, "link to {link_to}");
        assert_eq!(fs::read(&existing).unwrap(), SIBLING);
        assert!(!case.sibling("absent.txt").exists());
        case.check_entries(&["contract.docx", "contract.docx.tmp", "existing.txt"]);
    }
}

#[test]
fn failed_save_as_keeps_original_dirty_session_and_destination() {
    let mut case = SaveCase::new("original.docx");
    let destination = case.sibling("blocked.docx");
    fs::create_dir(&destination).unwrap();
    let placeholder = destination.join("keep.txt");
    fs::write(&placeholder, SIBLING).unwrap();

    case.attempt_blocked_copy(&destination);
    assert_eq!(fs::read(placeholder).unwrap(), SIBLING);
    assert_eq!(fs::read_dir(destination).unwrap().count(), 1);
    case.check_entries(&["original.docx", "blocked.docx"]);
}

#[test]
fn successful_save_as_keeps_original_and_updates_session_only_after_saving() {
    let mut case = SaveCase::new("original.docx");
    let target = case.sibling("copy.docx");
    assert!(case.session.dirty && !target.exists());
    case.session.run("file.saveAs", &json!({ "path": target })).expect("create a document at the new path");

    check_edited_file(&target);
    case.check_original();
    assert_eq!(case.session.path.as_deref(), Some(target.as_path()));
    assert!(!case.session.dirty);
    case.check_entries(&["original.docx", "copy.docx"]);
}

#[test]
fn missing_parent_keeps_original_and_session_unchanged() {
    let mut case = SaveCase::new("original.docx");
    let parent = case.sibling("missing");
    case.attempt_blocked_copy(&parent.join("copy.docx"));
    assert!(!parent.exists());
    case.check_entries(&["original.docx"]);
}

#[test]
fn encrypted_save_reopens_only_with_password_and_leaves_neighbours_alone() {
    const PASSWORD: &str = "synthetic-test-password";
    let case = SaveCase::new("contract.docx");
    let sibling = case.sibling("contract.docx.tmp");
    fs::write(&sibling, SIBLING).unwrap();
    io::save_path_with(&case.source, &case.session.doc, Some(PASSWORD), &io::ExportOptions::default()).unwrap();

    assert!(io::needs_password(&io::open_path(&case.source).unwrap_err()));
    assert!(io::open_path_with(&case.source, Some("incorrect-test-password")).is_err());
    let (restored, encrypted) = io::open_path_with(&case.source, Some(PASSWORD)).unwrap();
    assert!(encrypted);
    assert_eq!(restored.plain_text(StoryRef::Body), EDIT);
    assert_eq!(fs::read(sibling).unwrap(), SIBLING);
    case.check_entries(&["contract.docx", "contract.docx.tmp"]);
}

#[cfg(unix)]
#[test]
fn replacement_keeps_existing_unix_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let case = SaveCase::new("contract.docx");
    fs::set_permissions(&case.source, fs::Permissions::from_mode(0o600)).unwrap();
    case.replace_source();
    assert_eq!(fs::metadata(&case.source).unwrap().permissions().mode() & 0o777, 0o600);
    case.check_entries(&["contract.docx"]);
}
