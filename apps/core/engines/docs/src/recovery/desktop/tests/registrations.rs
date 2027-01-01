use super::*;

struct Backup {
    folder: PathBuf,
    source: PathBuf,
    data: InPlaceBackupManifest,
}
fn office(body: &str) -> Vec<u8> {
    crate::io::save_bytes("case.docx", &Document::from_text(body)).unwrap()
}
impl Backup {
    fn create(home: &Sandbox, expires: Option<u64>) -> Self {
        let key = new_id().unwrap();
        let folder = in_place_dir(&home.root()).join(&key);
        private_dir(&folder).unwrap();
        let external_backup = expires.map(|_| home.0.path().join(format!(".skaf-docs-save-backup-dir-{key}.tmp")).join("backup.orig"));
        let source = external_backup.clone().unwrap_or_else(|| folder.join("backup.bin"));
        private_dir(source.parent().unwrap()).unwrap();
        fs::write(&source, office("initial")).unwrap();
        let data = InPlaceBackupManifest {
            id: key,
            destination: home.0.path().join("case.docx"),
            version: 1,
            name: "case.docx".into(),
            saved_at: "2026-01-01".into(),
            routine_retention: expires.is_some(),
            expires_at_unix_secs: expires,
            backup_fingerprint: external_backup.as_ref().map(|path| crate::io::backup_file_fingerprint(path).unwrap()),
            external_backup,
        };
        write_in_place_manifest(&folder, &data).unwrap();
        Self { folder, source, data }
    }
    fn key(&self) -> &str {
        &self.data.id
    }
    fn staged(&self) -> PathBuf {
        self.folder.join("staged.bin")
    }
    fn read(&self) -> InPlaceBackupManifest {
        read_in_place_manifest(&self.folder.join("manifest.json"), self.key()).unwrap()
    }
    fn reclaim(&self, store: &mut Store) -> Result<(), String> {
        store.discard_in_place_dir_checked(self.key(), &self.folder, true, self.data.backup_fingerprint.as_deref())
    }
}

#[test]
fn recovering_and_declining_interrupted_saves_release_both_files() {
    for load in [true, false] {
        let home = Sandbox::create();
        let case = Backup::create(&home, None);
        fs::write(case.staged(), office("incomplete")).unwrap();
        let mut app = home.session();
        assert_eq!(app.recovery_documents()[0].name, case.data.name);
        if load {
            app.run("file.recover", &json!({"restore":case.key()})).unwrap();
            drain(&mut app);
            assert_eq!(app.doc.plain_text(StoryRef::Body), "initial");
            assert!(app.recovery_documents().is_empty());
            app.discard_recovery_copy();
            app.finish_recovery();
        } else {
            app.run("file.recover", &json!({"discard":case.key()})).unwrap();
            drain(&mut app);
        }
        assert!(!case.folder.exists());
    }
}

#[test]
fn out_of_space_does_not_lose_either_side_of_an_interrupted_save() {
    let home = Sandbox::create();
    let case = Backup::create(&home, None);
    fs::write(case.staged(), office("later")).unwrap();
    let id = case.key();
    let mut store = home.expect_record(id);
    assert_eq!(contents_for(&mut store, id), "initial");
    let other = home.root().join(new_id().unwrap());
    private_dir(&other).unwrap();
    File::create(version(&other, 1)).unwrap().set_len(DISK_BUDGET).unwrap();
    assert!(store.save(draft(id, "edited")).unwrap_err().permanent);
    assert!(store.locks.contains_key(&(LockKind::InPlace, id.into())));
    assert!(!store.locks.contains_key(&(LockKind::Snapshot, id.into())));
    assert!(case.source.exists() && case.staged().exists());
    fs::remove_dir_all(other).unwrap();
    store.save(draft(id, "edited")).unwrap();
    assert!(!case.folder.exists());
    assert!(store.locks.contains_key(&(LockKind::Snapshot, id.into())));
    assert!(!store.locks.contains_key(&(LockKind::InPlace, id.into())));
    let inventory = store.inventory();
    assert_eq!(inventory.len(), 2);
    let promoted = &inventory.iter().find(|row| row.id != id).unwrap().id;
    drop(store);
    let mut reopened = home.expect_record(promoted);
    assert_eq!(contents_for(&mut reopened, promoted), "later");
    assert_eq!(contents_for(&mut reopened, id), "edited");
    reopened.discard(id).unwrap();
    assert_eq!(reopened.inventory()[0].id, *promoted);
    reopened.discard(promoted).unwrap();
    assert!(reopened.inventory().is_empty());
}

#[test]
fn backup_bytes_have_a_separate_cap_from_json() {
    let home = Sandbox::create();
    let item = Backup::create(&home, None);
    let file = File::create(&item.source).unwrap();
    let mut store = home.store();
    for length in [260 << 20, 300 << 20, (300 << 20) + 1] {
        file.set_len(length).unwrap();
        let within = length <= 300 << 20;
        assert_eq!(store.scan().is_ok(), within);
        assert_eq!(store.inventory().len(), usize::from(within));
    }
}

#[test]
fn discovery_distinguishes_busy_locks_from_corrupt_lock_paths() {
    for global in [true, false] {
        let home = Sandbox::create();
        let item = Backup::create(&home, None);
        let path = if global { home.root().join("in-place.lock") } else { item.folder.join("owner.lock") };
        let mut db = home.store();
        let held = disk::lock(&path, 1).unwrap();
        db.scan().unwrap();
        assert!(db.inventory().is_empty());
        drop(held);
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(db.scan().is_err());
    }
}

#[test]
fn expiry_and_manual_reclamation_skip_files_with_late_edits() {
    for expires in [1, u64::MAX] {
        let home = Sandbox::create();
        let item = Backup::create(&home, Some(expires));
        let mut db = home.store();
        if expires != 1 {
            db.scan().unwrap();
            assert_eq!(db.retained_backup_count(), 1);
        }
        let new = office("someone edited this");
        fs::write(&item.source, &new).unwrap();
        let marker = item.source.parent().unwrap().join("committed");
        fs::write(&marker, []).unwrap();
        if expires == 1 {
            assert!(matches!(
                cleanup_external_backup(&item.source, true, item.data.backup_fingerprint.as_deref()).unwrap(),
                ExternalBackupCleanup::PreservedModified
            ));
            db.scan().unwrap();
        } else {
            item.reclaim(&mut db).unwrap();
        }
        assert_eq!(db.retained_backup_count(), 0);
        assert_eq!(db.inventory()[0].id, item.key());
        assert!(!marker.exists());
        assert!(item.read().expires_at_unix_secs.is_none() && !item.read().routine_retention);
        assert_eq!(fs::read(&item.source).unwrap(), new);
        assert_eq!(contents_for(&mut db, item.key()), "someone edited this");
        db.discard(item.key()).unwrap();
        assert!(!item.folder.exists() && !item.source.parent().unwrap().exists());
    }
}

#[test]
fn startup_reaps_stale_entries_and_reclaim_rescans_before_deleting() {
    let home = Sandbox::create();
    let expired = Backup::create(&home, Some(1));
    let stale = Backup::create(&home, Some(u64::MAX));
    fs::remove_file(&stale.source).unwrap();
    let mut active = Backup::create(&home, Some(u64::MAX));
    active.data.backup_fingerprint = None;
    write_in_place_manifest(&active.folder, &active.data).unwrap();
    let mut app = home.session();
    assert!(!expired.folder.exists() && !expired.source.parent().unwrap().exists());
    assert!(!stale.folder.exists());
    assert!(app.recovery_documents().is_empty());
    assert_eq!(app.recovery_retained_backup_count(), 1);
    let fresh = Backup::create(&home, Some(u64::MAX));
    let revised = Backup::create(&home, Some(u64::MAX));
    fs::write(&revised.source, office("changed")).unwrap();
    app.run("file.recover", &json!({"reclaimBackups":true})).unwrap();
    drain(&mut app);
    for deleted in [active, fresh] {
        assert!(!deleted.folder.exists() && !deleted.source.parent().unwrap().exists());
    }
    assert_eq!(app.recovery_retained_backup_count(), 0);
    assert_eq!(app.recovery_documents()[0].id, revised.key());
    app.run("file.recover", &json!({"discard":revised.key()})).unwrap();
    drain(&mut app);
    assert!(app.recovery_documents().is_empty() && !revised.folder.exists());
}

#[test]
fn pending_refresh_survives_a_busy_command() {
    let home = Sandbox::create();
    let mut worker = Recovery::start(home.root(), Arc::new(|| {})).unwrap();
    let consume = |w: &mut Recovery| {
        let event = w.receive(true).unwrap();
        w.apply(event);
    };
    consume(&mut worker);
    worker.refresh().unwrap();
    worker.request_refresh();
    assert!(worker.refresh().is_err() && worker.refresh_deferred());
    consume(&mut worker);
    let late = Backup::create(&home, None);
    worker.tick(std::iter::empty(), Instant::now()).unwrap();
    assert!(!worker.refresh_deferred());
    consume(&mut worker);
    assert_eq!(worker.documents[0].id, late.key());
}

#[test]
fn fatal_scan_stops_reclamation_but_one_bad_record_does_not() {
    for fatal in [true, false] {
        let home = Sandbox::create();
        let item = Backup::create(&home, Some(u64::MAX));
        let mut store = home.store();
        store.scan().unwrap();
        assert_eq!(store.retained_backup_count(), 1);
        if fatal {
            let root = in_place_dir(&home.root());
            fs::rename(&root, home.0.path().join("saved")).unwrap();
            fs::write(root, []).unwrap();
        } else {
            let other = home.root().join(home.seed("example"));
            fs::write(version(&other, 1), b"[").unwrap();
        }
        let cause = store.reclaim_retained_backups().unwrap_err();
        assert!(cause.contains(if fatal { "not a directory" } else { "could not be read" }));
        assert_eq!(item.source.exists(), fatal);
        assert_eq!(store.retained_backup_count(), usize::from(fatal));
    }
}

#[test]
fn a_partial_manifest_write_is_rolled_back() {
    let home = Sandbox::create();
    let item = Backup::create(&home, Some(u64::MAX));
    let mut change = item.read();
    change.routine_retention = false;
    let err = write_in_place_manifest_with(&item.folder, &change, |out, b| {
        out.write_all(&b[..10])?;
        Err(io::Error::other("no space"))
    })
    .unwrap_err();
    assert!(err.to_string().contains("no space"));
    assert!(item.read().routine_retention);
    assert_eq!(item.read().backup_fingerprint, item.data.backup_fingerprint);
    assert!(fs::read_dir(&item.folder).unwrap().all(|e| !is_pending_in_place_manifest(&e.unwrap().file_name())));
}

#[cfg(unix)]
#[test]
fn demotion_requires_a_durable_update() {
    use std::os::unix::fs::PermissionsExt;
    let home = Sandbox::create();
    let item = Backup::create(&home, Some(u64::MAX));
    let mut store = home.store();
    store.scan().unwrap();
    fs::write(&item.source, office("late edit")).unwrap();
    let old = fs::metadata(&item.folder).unwrap().permissions();
    fs::set_permissions(&item.folder, fs::Permissions::from_mode(0o500)).unwrap();
    let probe = item.folder.join("write-test");
    let blocked = File::create(&probe).is_err();
    let scan = store.scan();
    let reclaim = item.reclaim(&mut store);
    fs::set_permissions(&item.folder, old).unwrap();
    if blocked {
        assert!(scan.is_err() && reclaim.is_err());
        assert!(item.read().routine_retention);
    } else {
        unlink(&probe).unwrap();
    }
    store.scan().unwrap();
    assert_eq!(store.retained_backup_count(), 0);
    assert!(!item.read().routine_retention);
}

#[test]
fn unknown_external_locations_are_never_a_cleanup_target() {
    let home = Sandbox::create();
    let mut item = Backup::create(&home, Some(1));
    let unrelated = home.0.path().join("backup.orig");
    fs::write(&unrelated, b"not ours").unwrap();
    item.data.external_backup = Some(unrelated.clone());
    write_in_place_manifest(&item.folder, &item.data).unwrap();
    assert!(home.store().reclaim_retained_backups().is_err());
    assert_eq!(fs::read(unrelated).unwrap(), b"not ours");
}

#[test]
fn missing_manifest_does_not_authorize_deletion() {
    let home = Sandbox::create();
    let item = Backup::create(&home, None);
    fs::remove_file(item.folder.join("manifest.json")).unwrap();
    let bytes = fs::read(&item.source).unwrap();
    assert!(home.store().reclaim_retained_backups().is_err());
    assert_eq!(fs::read(item.source).unwrap(), bytes);
}
