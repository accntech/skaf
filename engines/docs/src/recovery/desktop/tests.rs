//! Exercises disk ownership, crash recovery, and the document-level protocol.
use super::*;
use crate::Session;
use serde_json::json;
use skaf_docs_model::StoryRef;
use tempfile::TempDir;

mod registrations;
mod sessions;

struct Sandbox(TempDir);

impl Sandbox {
    fn create() -> Self {
        Self(tempfile::tempdir().unwrap())
    }
    fn root(&self) -> PathBuf {
        self.0.path().join("records")
    }
    fn store(&self) -> Store {
        Store::new(self.root()).unwrap()
    }
    fn keys(&self) -> Vec<String> {
        let mut keys = records_under(&self.root()).unwrap().into_iter().map(|pair| pair.0).collect::<Vec<_>>();
        keys.sort();
        keys
    }
    fn session(&self) -> Session {
        let mut state = Session::new(Document::new());
        let path = self.root();
        state.enable_recovery(path.clone(), Arc::new(|| {})).unwrap_or_else(|err| panic!("recovery setup at {path:?} failed: {err:?}"));
        drain(&mut state);
        assert!(state.recovery_ready() && !state.recovery_busy());
        state
    }
    fn seed(&self, body: &str) -> String {
        let key = new_id().unwrap();
        self.store().save(draft(&key, body)).unwrap();
        key
    }
    fn expect_record(&self, key: &str) -> Store {
        let mut store = self.store();
        // A closed worker or a fork immediately before exec can still own a descriptor.
        eventually(|| {
            let _ = store.scan();
            store.inventory().iter().any(|item| item.id == key)
        });
        store
    }
}

fn eventually(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !ready() {
        assert!(Instant::now() < deadline, "worker failed to reach expected state");
        std::thread::sleep(Duration::from_millis(4));
    }
}

fn drain(app: &mut Session) {
    eventually(|| {
        app.recovery_tick();
        app.recovery_ready() && !app.recovery_busy()
    });
}
fn flush(app: &mut Session) {
    let now = Instant::now();
    app.recovery_docs().for_each(|task| task.slot.due = now);
    drain(app);
}
fn draft(id: &str, body: &str) -> Snapshot {
    let info = RecoveryInfo { id: id.to_string(), saved_at: "2025-04-21T18:42:00Z".into(), name: "draft.docx".into() };
    Snapshot::new(info, Document::from_text(body))
}
fn contents_for(store: &mut Store, id: &str) -> String {
    store.load(id).unwrap().document.plain_text(StoryRef::Body)
}
fn version(folder: &Path, generation: u64) -> PathBuf {
    folder.join(format!("snapshot-{generation:020}.json"))
}

#[test]
fn equation_limits_round_trip_without_losing_a_leaf() {
    for (preset, depth) in [("mat.2x2", 15), ("frac.stacked", 31)] {
        let home = Sandbox::create();
        let mut app = home.session();
        let structure = json!({"id":preset});
        app.run("document.setText", &json!({"text":""})).unwrap();
        for _ in 0..depth {
            app.run("equation.insertStructure", &structure).unwrap();
        }
        app.run("equation.insertSymbol", &json!({"char":"z"})).unwrap();
        let expected = app.doc.clone();
        assert!(app.run("equation.insertStructure", &structure).is_err());
        flush(&mut app);
        assert_eq!(app.recovery_error(), None);
        let folder = home.root().join(app.recovery_slot.id.as_ref().unwrap());
        let paths = Store::files(&folder).unwrap();
        assert_eq!(paths.len(), 1);
        assert_eq!(read_snapshot(&paths[0]).unwrap().document, expected);
    }
}

#[test]
fn native_depth_is_checked_after_the_snapshot_envelope() {
    use skaf_docs_model::{Block, Paragraph, table::Table};
    let home = Sandbox::create();
    let mut doc = Document::from_text("last cell");
    for _ in 0..24 {
        let mut grid = Table::new(1, 1, 96.);
        let tail = Arc::new(Block::Text(Paragraph::new()));
        grid.rows[0].cells[0].blocks = std::mem::take(&mut doc.body);
        doc.body.extend([Arc::new(Block::Grid(grid)), tail]);
    }
    let bytes = crate::io::save_bytes("tables.docx", &doc).unwrap();
    let imported = crate::io::open_bytes("tables.docx", &bytes).unwrap();
    assert!(crate::io::json_depth(&crate::io::save_bytes("tables.json", &imported).unwrap()) > 128);
    let mut app = home.session();
    app.set_document(imported.clone());
    app.dirty = true;
    flush(&mut app);
    assert_eq!(app.recovery_error(), None);
    let key = app.recovery_slot.id.clone().unwrap();
    drop(app);
    assert_eq!(home.expect_record(&key).load(&key).unwrap().document, imported);
    let malformed = home.root().join("bad");
    fs::write(&malformed, vec![b'['; crate::io::NATIVE_MAX_DEPTH + 2]).unwrap();
    assert!(read_snapshot(&malformed).is_err_and(|message| message.contains("nested more than")));
}

#[test]
fn old_media_byte_lists_are_still_decodable() {
    let profile = Sandbox::create();
    let key = profile.seed("art");
    let path = version(&profile.root().join(&key), 1);
    let mut record = read_snapshot(&path).unwrap();
    let data = vec![0u8, 255, 17, 239, 11, 149];
    let name = "media/old.png";
    record.document.media.insert(name.into(), Arc::new(data.clone()));
    let mut legacy = serde_json::to_value(&record).unwrap();
    let value = &mut legacy["document"]["media"][name];
    assert!(value.is_string());
    *value = json!(data);
    fs::write(path, serde_json::to_vec(&legacy).unwrap()).unwrap();
    assert_eq!(profile.expect_record(&key).load(&key).unwrap().document, record.document);
}

#[test]
fn unavailable_target_and_malformed_generation_preserve_an_older_copy() {
    let home = Sandbox::create();
    let key = home.seed("stable");
    let dir = home.root().join(&key);
    let original = version(&dir, 1);
    let saved = fs::read(&original).unwrap();
    let next = version(&dir, 2);
    {
        let mut writer = home.expect_record(&key);
        fs::create_dir(&next).unwrap();
        assert!(writer.save(draft(&key, "interrupted")).is_err());
        fs::remove_dir(&next).unwrap();
        assert_eq!(saved, fs::read(&original).unwrap());
        writer.save(draft(&key, "second")).unwrap();
    }
    fs::write(next, b"{").unwrap();
    let mut store = home.expect_record(&key);
    assert!(store.scan().is_err());
    assert_eq!(contents_for(&mut store, &key), "stable");
    store.save(draft(&key, "third")).unwrap();
    assert_eq!(saved, fs::read(original).unwrap());
    assert_eq!(Store::files(&dir).unwrap(), [version(&dir, 3), version(&dir, 1)]);
}

#[test]
fn quota_charges_only_successful_bytes() {
    let mut output = Limited { inner: Vec::new(), remaining: 3, exceeded: false };
    output.write_all(b"OK").unwrap();
    assert!(output.write_all(b"no").is_err());
    assert!(output.exceeded);
    assert_eq!(output.inner, b"OK");
    assert_eq!(output.remaining, 1);
}

#[test]
fn lossy_numbers_do_not_allocate_a_slot_or_replace_valid_content() {
    let home = Sandbox::create();
    let mut db = home.store();
    let id = new_id().unwrap();
    for i in 0..2 {
        let mut item = draft(&id, "broken");
        item.document.last_section.page_h = f32::NAN;
        assert!(db.save(item).unwrap_err().permanent);
        if i == 0 {
            assert!(home.keys().is_empty());
            db.save(draft(&id, "retained")).unwrap();
        } else {
            assert_eq!(contents_for(&mut db, &id), "retained");
            assert_eq!(Store::files(&home.root().join(&id)).unwrap().len(), 1);
        }
    }
}

#[test]
fn unpruned_versions_stop_at_discovery_limit() {
    let home = Sandbox::create();
    let key = home.seed("retained");
    let folder = home.root().join(&key);
    for n in 2..=MAX_FILES {
        fs::write(version(&folder, n as u64), b"[bad").unwrap();
    }
    let mut store = home.expect_record(&key);
    assert!(store.save(draft(&key, "overflow")).is_err());
    assert_eq!(Store::files(&folder).unwrap().len(), MAX_FILES);
    assert_eq!(contents_for(&mut store, &key), "retained");
}

#[test]
fn sweep_removes_only_dead_staging_areas() {
    let home = Sandbox::create();
    let id = home.seed("durable");
    let abandoned = home.root().join(new_id().unwrap());
    let temp = format!("pending-{}.tmp", new_id().unwrap());
    private_dir(&abandoned).unwrap();
    for target in [&abandoned, &home.root().join(&id)] {
        fs::write(target.join(&temp), b"delayed").unwrap();
    }
    let mut db = home.expect_record(&id);
    assert!(!abandoned.exists());
    assert!(!home.root().join(&id).join(temp).exists());
    assert_eq!(contents_for(&mut db, &id), "durable");
}

#[test]
fn only_one_profile_owner_can_delete_a_live_record() {
    let home = Sandbox::create();
    let id = home.seed("private");
    let mut owner = home.expect_record(&id);
    owner.load(&id).unwrap();
    let mut contender = home.store();
    contender.scan().unwrap();
    assert!(contender.inventory().is_empty());
    assert!(contender.discard(&id).is_err());
    drop(owner);
    eventually(|| contender.discard(&id).is_ok());
    assert!(home.keys().is_empty());
}

#[test]
fn path_components_are_rejected_before_directory_creation() {
    let home = Sandbox::create();
    let mut db = home.store();
    for id in ["../other", "", "/", "vvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvv"] {
        assert!(db.save(draft(id, "unsafe")).is_err());
        assert!(db.discard(id).is_err());
    }
    assert!(!home.0.path().join("other").exists());
    assert!(home.keys().is_empty());
}

#[cfg(unix)]
#[test]
fn replacing_an_owned_file_with_a_link_cannot_redirect_reads_or_deletes() {
    use std::os::unix::fs::symlink;
    for name in ["owner.lock", "snapshot-00000000000000000001.json"] {
        let home = Sandbox::create();
        let key = home.seed("secret");
        let mut db = home.expect_record(&key);
        let source = home.root().join(&key).join(name);
        let outside = home.0.path().join("protected");
        fs::rename(&source, &outside).unwrap();
        let bytes = fs::read(&outside).unwrap();
        symlink(&outside, &source).unwrap();
        assert!(db.load(&key).is_err());
        assert!(db.discard(&key).is_err());
        assert_eq!(fs::read(outside).unwrap(), bytes);
    }
}

#[test]
fn deletion_retries_only_transient_nonempty_directories() {
    use io::ErrorKind::{DirectoryNotEmpty, PermissionDenied};
    for (kind, failures, expected) in [(PermissionDenied, 4, 1), (DirectoryNotEmpty, 3, 4), (DirectoryNotEmpty, u32::MAX, REMOVE_RETRIES + 1)] {
        let mut attempts = 0;
        let outcome = remove_record_dir(Path::new("unused"), |_| {
            attempts += 1;
            if attempts > failures { Ok(()) } else { Err(kind.into()) }
        });
        assert_eq!(attempts, expected);
        assert_eq!(outcome.is_ok(), attempts > failures);
    }
}
