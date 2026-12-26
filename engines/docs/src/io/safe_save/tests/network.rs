use super::*;

#[derive(Clone, Copy, Default)]
enum SimulatedWrite {
    #[default]
    Complete,
    Interrupted,
    Concurrent,
    #[cfg(unix)]
    StagingUnavailable,
}

struct Share<'a> {
    destination: &'a Path,
    remote: bool,
    replace_existing: bool,
    create_folders: bool,
    remove_staging: bool,
    preserve_file: Option<&'static str>,
    next_write: SimulatedWrite,
    direct_writes: usize,
}

impl<'a> Share<'a> {
    fn limited(destination: &'a Path) -> Self {
        Self {
            destination,
            remote: true,
            replace_existing: false,
            create_folders: false,
            remove_staging: true,
            preserve_file: None,
            next_write: SimulatedWrite::Complete,
            direct_writes: 0,
        }
    }

    fn check_write(&self, output: &mut File) -> Result<(), WriteNewError> {
        match self.next_write {
            SimulatedWrite::Complete => Ok(()),
            SimulatedWrite::Interrupted => {
                output.write_all(b"partial").map_err(WriteNewError::Io)?;
                Err(WriteNewError::Io(io::Error::other("share connection lost during write")))
            }
            SimulatedWrite::Concurrent => {
                let overwritten = b"third-party content";
                output.write_all(overwritten).map_err(WriteNewError::Io)?;
                output.set_len(overwritten.len() as u64).map_err(WriteNewError::Io)?;
                Err(WriteNewError::ConcurrentChange(io::Error::other("concurrent writer")))
            }
            #[cfg(unix)]
            SimulatedWrite::StagingUnavailable => {
                // A separate writer can use a network share without following an advisory lock.
                fs::write(self.destination, b"new bytes from another writer").unwrap();
                Err(WriteNewError::BeforeWrite(io::Error::other("staged input could not be opened")))
            }
        }
    }
}

impl SaveOps for Share<'_> {
    fn rename(&self, source: &Path, target: &Path) -> io::Result<()> {
        if !self.replace_existing && target == self.destination && target.exists() {
            return Err(ErrorKind::PermissionDenied.into());
        }
        RealOps.rename(source, target)
    }

    fn create_dir(&self, path: &Path) -> io::Result<()> {
        if !self.create_folders {
            return Err(ErrorKind::PermissionDenied.into());
        }
        RealOps.create_dir(path)
    }

    fn remove_file(&self, path: &Path) -> io::Result<()> {
        if let Some(name) = path.file_name().and_then(|value| value.to_str())
            && (self.preserve_file == Some(name) || (!self.remove_staging && name.starts_with(".skaf-docs-save-")))
        {
            return Err(ErrorKind::PermissionDenied.into());
        }
        RealOps.remove_file(path)
    }

    fn remove_dir(&self, path: &Path) -> io::Result<()> {
        RealOps.remove_dir(path)
    }

    fn hard_link(&self, source: &Path, target: &Path) -> io::Result<()> {
        RealOps.hard_link(source, target)
    }

    fn restore_no_replace(&self, source: &Path, target: &Path) -> io::Result<()> {
        RealOps.restore_no_replace(source, target)
    }

    fn is_network_volume(&self, path: &Path) -> bool {
        self.remote && path == self.destination
    }

    fn verify_after_close(&self) -> bool {
        false
    }

    fn write_new(&mut self, staged: &Path, output: &mut File) -> Result<(), WriteNewError> {
        self.check_write(output)?;
        default_write_new(staged, output)
    }

    fn write_new_bytes(&mut self, bytes: &[u8], output: &mut File) -> Result<(), WriteNewError> {
        self.direct_writes += 1;
        self.check_write(output)?;
        default_write_new_bytes(bytes, output)
    }
}

fn policy(root: &Path) -> SavePolicy<'_> {
    SavePolicy { recovery_root: Some(root), conditional: false, fallback: FallbackPolicy::AllowInPlace }
}

fn save(path: &Path, bytes: &[u8], root: &Path, ops: &mut Share<'_>) -> io::Result<fs::Metadata> {
    write_checked_with_ops(path, bytes, policy(root), |_| Ok(()), ops)
}

fn entries(path: &Path) -> Vec<PathBuf> {
    fs::read_dir(path).unwrap().map(|entry| entry.unwrap().path()).collect()
}

#[test]
fn only_confirmed_network_destinations_may_fall_back_to_an_in_place_save() {
    let temp = tempfile::tempdir().unwrap();
    let target = temp.path().join("local.docx");
    let alias = temp.path().join("link.docx");
    let recovery = temp.path().join("recovery");
    fs::write(&target, b"local content").unwrap();
    fs::hard_link(&target, &alias).unwrap();
    let mut ops = Share::limited(&target);
    ops.remote = false;

    let error = save(&target, b"replacement", &recovery, &mut ops).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::PermissionDenied);
    assert_eq!(fs::read(&target).unwrap(), b"local content");
    assert_eq!(fs::read(alias).unwrap(), b"local content");
    assert_eq!(entries(temp.path()).len(), 2);
}

#[test]
fn network_volume_checks_recognize_unc_and_network_mount_types() {
    for path in [
        r"\\storage\docs\sitemap.docx",
        "//storage/docs/sitemap.docx",
        r"\\?\UNC\storage\docs\a.docx",
        r"\\?\Unc\storage\docs\a.docx",
        r"\??\UNC\storage\docs\a.docx",
        r"\\.\UNC\storage\docs\a.docx",
    ] {
        assert!(is_windows_network_path_str(path), "{path}");
    }
    for path in [
        r"\\?\C:\Work\a.docx",
        r"\\?\Volume{cc8b0348-7c4a-4bda-ad5d-52efe37b645c}\a.docx",
        r"\\?\GLOBALROOT\Device\HarddiskVolume3\a.docx",
        r"\\.\PhysicalDrive8",
        r"\??\C:\Work\a.docx",
        r"\\?",
    ] {
        assert!(!is_windows_network_path_str(path), "{path}");
    }

    let records = [
        (8, 11, "ext4 /dev/sdc1", false),
        (0, 72, "fuseblk /dev/sdc2", false),
        (0, 73, "fuse.rclone archive:", true),
        (0, 74, "fuse.gvfsd-fuse gvfsd-fuse", true),
        (0, 75, "cifs //storage/docs", true),
    ];
    let mount_table = records
        .iter()
        .enumerate()
        .map(|(index, (major, minor, fs, _))| format!("{} 21 {major}:{minor} / /mnt/disk-{index} rw - {fs} rw\n", index + 51))
        .collect::<String>();
    for (major, minor, _, shared) in records {
        assert_eq!(is_linux_network_fuse_mount(major, minor, &mount_table), shared);
    }
}

#[test]
fn recovery_paths_use_absolute_profile_configuration_and_refuse_missing_environment() {
    let explicit = if cfg!(windows) { r"D:\DocsProfile" } else { "/opt/docs-profile" };
    let root = persistent_recovery_root_with(|key| (key == "SKAF_DOCS_PROFILE_DIR").then(|| explicit.into()));
    assert_eq!(root, Some(Path::new(explicit).join("recovery")));
    assert_eq!(persistent_recovery_root_with(|_| None), None);
    assert_eq!(persistent_recovery_root_with(|_| Some("relative".into())), None);

    #[cfg(target_os = "macos")]
    {
        let root = persistent_recovery_root_with(|key| (key == "HOME").then(|| "/Users/ellis".into()));
        assert_eq!(root.as_deref(), Some(Path::new("/Users/ellis/Library/Application Support/Skaf Docs/recovery")));
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let root = persistent_recovery_root_with(|key| (key == "XDG_CONFIG_HOME").then(|| "/home/ellis/conf".into()));
        assert_eq!(root.as_deref(), Some(Path::new("/home/ellis/conf/skaf-docs/recovery")));
    }
    #[cfg(windows)]
    {
        let root = persistent_recovery_root_with(|key| (key == "LOCALAPPDATA").then(|| r"D:\Users\Ellis\AppData\Local".into()));
        assert_eq!(root.as_deref(), Some(Path::new(r"D:\Users\Ellis\AppData\Local\Skaf Docs\recovery")));
    }
}

#[test]
fn an_interrupted_network_write_restores_content_and_metadata_before_retry() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("draft.docx");
    let recovery = temp.path().join("recovery");
    let original = b"Verified original draft.";
    fs::write(&path, original).unwrap();
    let before = crate::io::file_stamp(&path).unwrap();

    let mut ops = Share::limited(&path);
    ops.next_write = SimulatedWrite::Interrupted;
    let error = save(&path, b"The proposed revision", &recovery, &mut ops).unwrap_err();
    assert!(error.to_string().contains("share connection lost"));
    assert_eq!(fs::read(&path).unwrap(), original);
    assert_eq!(crate::io::file_stamp(&path), Some(before));
    assert!(entries(&in_place_dir(&recovery)).is_empty());

    ops.next_write = SimulatedWrite::Complete;
    let final_bytes = b"Approved draft.";
    let stamp = save(&path, final_bytes, &recovery, &mut ops).unwrap();
    assert_eq!(stamp.len(), final_bytes.len() as u64);
    assert_eq!(fs::read(&path).unwrap(), final_bytes);
    assert!(entries(&in_place_dir(&recovery)).is_empty());
}

#[test]
fn backup_cleanup_never_leaves_a_completed_manifest_visible() {
    for pinned in ["backup.bin", "manifest.json"] {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("message.docx");
        let recovery = temp.path().join("recovery");
        fs::write(&path, b"previous body").unwrap();
        let mut ops = Share::limited(&path);
        ops.preserve_file = Some(pinned);

        save(&path, b"edited body", &recovery, &mut ops).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"edited body");
        let records = entries(&in_place_dir(&recovery));
        let [record] = records.as_slice() else { panic!("expected one incomplete cleanup, got {records:?}") };
        assert!(!record.join("manifest.json").exists());
        let remains = entries(record);
        let [file] = remains.as_slice() else { panic!("unexpected recovery files {remains:?}") };
        if pinned == "backup.bin" {
            assert_eq!(fs::read(file).unwrap(), b"previous body");
            assert_eq!(file.file_name().unwrap(), "backup.bin");
        } else {
            let name = file.file_name().unwrap().to_str().unwrap();
            assert!(name.starts_with("manifest-") && name.ends_with(".tmp"));
            assert!(!record.join("backup.bin").exists());
        }
    }
}

#[test]
fn repeated_saves_reuse_undeletable_staging_and_keep_both_copies_during_a_conflict() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("shared.docx");
    let recovery = temp.path().join("recovery");
    fs::write(&path, b"unreviewed").unwrap();
    let mut ops = Share::limited(&path);
    ops.remove_staging = false;

    let sibling_files = || entries(temp.path()).into_iter().filter(|item| *item != recovery).count();
    save(&path, b"revised once", &recovery, &mut ops).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"revised once");
    assert_eq!(ops.direct_writes, 0);
    assert_eq!(sibling_files(), 2);
    save(&path, b"revised twice", &recovery, &mut ops).unwrap();
    assert_eq!(ops.direct_writes, 1);
    assert_eq!(fs::read(&path).unwrap(), b"revised twice");
    assert_eq!(sibling_files(), 2);

    ops.next_write = SimulatedWrite::Concurrent;
    let error = save(&path, b"expected revision", &recovery, &mut ops).unwrap_err();
    assert!(error.to_string().contains("concurrent writer"));
    assert_eq!(ops.direct_writes, 2);
    assert_eq!(fs::read(&path).unwrap(), b"third-party content");
    let recovery_dirs = entries(&in_place_dir(&recovery));
    let [record] = recovery_dirs.as_slice() else { panic!("expected one recovery record") };
    assert_eq!(fs::read(record.join("backup.bin")).unwrap(), b"revised twice");
    assert_eq!(fs::read(record.join("staged.bin")).unwrap(), b"expected revision");
    let manifest: InPlaceBackupManifest = serde_json::from_slice(&fs::read(record.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest.destination, fs::canonicalize(&path).unwrap());
    assert_eq!(manifest.version, 1);

    let alias = temp.path().join("link.docx");
    fs::hard_link(&path, &alias).unwrap();
    ops.remove_staging = true;
    ops.replace_existing = true;
    ops.next_write = SimulatedWrite::Complete;
    save(&path, b"replacement inode", &recovery, &mut ops).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"replacement inode");
    assert_eq!(fs::read(alias).unwrap(), b"third-party content");
    assert_eq!(ops.direct_writes, 2);
    assert_eq!(sibling_files(), 2);
    clear_undeletable_in_place_dest(&path);
}

#[test]
fn externally_removed_staging_allows_recovery_to_clean_the_probe_directory() {
    let temp = tempfile::tempdir().unwrap();
    let destination = temp.path().join("main.docx");
    let staged = temp.path().join(".skaf-docs-save-staging.tmp");
    let probe = temp.path().join(".skaf-docs-save-backup-dir-probe.tmp");
    fs::write(&destination, b"stored rows").unwrap();
    fs::write(&staged, b"earlier attempt").unwrap();
    fs::create_dir(&probe).unwrap();
    for candidate in ["probe-1", "probe-2"] {
        fs::write(probe.join(candidate), candidate).unwrap();
    }
    record_undeletable_in_place_dest_with_dir(&destination, &staged, Some(probe.clone()));
    fs::remove_file(staged).unwrap();

    assert!(reusable_undeletable_in_place_record(&destination, &RealOps).is_none());
    assert!(!probe.exists());
    clear_undeletable_in_place_dest(&destination);
}

#[test]
fn oversized_private_backups_are_refused_without_copying_the_source() {
    let temp = tempfile::tempdir().unwrap();
    let destination = temp.path().join("large.docx");
    let recovery = temp.path().join("local/recovery");
    let mut large = File::create(&destination).unwrap();
    large.set_len(MAX_IN_PLACE_BACKUP_BYTES + 1).unwrap();
    let error = PrivateBackup::create_from(&mut large, &destination, Some(&recovery)).err().expect("over-limit file");
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
    assert!(error.to_string().contains("300 MiB"));
    assert!(!recovery.exists());
}

#[cfg(unix)]
#[test]
fn protected_network_writes_refuse_conditional_requests_and_return_lock_conflicts() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("shared.docx");
    let recovery = temp.path().join("recovery");
    fs::write(&path, b"unchanged").unwrap();
    let mut ops = Share::limited(&path);
    let mut request = policy(&recovery);
    request.conditional = true;
    let error = prepared(&path, b"unsafe edit").commit_with_ops(&path, request, &mut |_| Ok(()), &mut ops).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::PermissionDenied);
    assert!(error.to_string().contains("cannot exclude concurrent writers"));
    assert_eq!(fs::read(&path).unwrap(), b"unchanged");
    let lock = File::open(&path).unwrap();
    lock.lock().unwrap();
    let contender = File::open(&path).unwrap();
    assert_eq!(try_lock_bounded(&contender, &[0, 0]).unwrap_err().kind(), ErrorKind::WouldBlock);
    lock.unlock().unwrap();
    try_lock_bounded(&contender, &[]).unwrap();
}

#[cfg(unix)]
#[test]
fn save_stamp_is_captured_before_rechecking_contents_and_rejects_a_replaced_file() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("readback.docx");
    let old = b"saved content";
    let open = || OpenOptions::new().read(true).write(true).open(&path).unwrap();
    fs::write(&path, old).unwrap();
    let before = fs::metadata(&path).unwrap().modified().unwrap();
    let later = before - std::time::Duration::from_secs(300);
    let stamped = capture_protected_stamp(open(), &path, true, |file| {
        assert!(RegularId::read(&file.metadata()?)?.names(&path)?);
        file_equals_bytes(file, old).map_err(WriteNewError::into_io)?;
        file.set_modified(later)
    })
    .unwrap();
    assert_eq!(stamped.len(), old.len() as u64);
    assert_eq!(stamped.modified().unwrap(), before);
    let reject =
        capture_protected_stamp(open(), &path, true, |file| file_equals_bytes(file, b"unexpected").map_err(WriteNewError::into_io)).unwrap_err();
    assert!(reject.to_string().contains("modified concurrently"));

    let swapped = capture_protected_stamp(open(), &path, true, |file| {
        file_equals_bytes(file, old).map_err(WriteNewError::into_io)?;
        fs::rename(&path, temp.path().join("old.docx"))?;
        fs::write(&path, b"new file")
    })
    .unwrap_err();
    assert!(swapped.to_string().contains("replaced during in-place save"));
    assert_eq!(fs::read(&path).unwrap(), b"new file");
}

#[cfg(unix)]
#[test]
fn reuse_rejects_a_stale_destination_identity_before_creating_a_backup() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("shared.docx");
    let staged = temp.path().join(".skaf-docs-save-staging.tmp");
    let recovery = temp.path().join("recovery");
    fs::write(&path, b"first inode").unwrap();
    fs::write(&staged, b"leftover").unwrap();
    record_undeletable_in_place_dest_with_dir(&path, &staged, None);
    let mut ops = Share::limited(&path);
    ops.remove_staging = false;
    let cached = reusable_undeletable_in_place_record(&path, &ops).unwrap();

    fs::rename(&path, temp.path().join("first.docx")).unwrap();
    fs::write(&path, b"second inode").unwrap();
    let failed = overwrite_in_place_from_bytes(&path, b"must not overwrite", policy(&recovery), &cached, &mut |_| Ok(()), &mut ops);
    assert!(matches!(failed, Err(InPlaceBytesError::OpenFailed)));
    assert_eq!(fs::read(&path).unwrap(), b"second inode");
    assert!(!in_place_dir(&recovery).exists());
    clear_undeletable_in_place_dest(&path);
}

#[cfg(unix)]
#[test]
fn move_aside_retains_its_backup_when_the_original_file_is_locked() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("locked.docx");
    let original = b"first draft";
    fs::write(&path, original).unwrap();
    let holder = File::open(&path).unwrap();
    holder.lock().unwrap();
    let mut ops = Share::limited(&path);
    ops.create_folders = true;
    let policy = SavePolicy { fallback: FallbackPolicy::ReplaceOnly, conditional: true, recovery_root: None };
    let latest = b"edited draft";
    let metadata = prepared(&path, latest).commit_with_ops(&path, policy, &mut |_| Ok(()), &mut ops).unwrap();
    assert_eq!(metadata.len(), latest.len() as u64);
    assert_eq!(fs::read(&path).unwrap(), latest);
    let dir = entries(temp.path()).into_iter().find(|path| path.is_dir()).unwrap();
    assert_eq!(fs::read(dir.join("backup.orig")).unwrap(), original);
}

#[cfg(unix)]
#[test]
fn a_readonly_destination_can_be_moved_but_cannot_be_opened_for_an_in_place_save() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("read-only.docx");
    fs::write(&path, b"released snapshot").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o400)).unwrap();
    assert!(eligible_existing_regular_file(&path));
    let denied = open_protected_destination_handle(&path).unwrap_err();
    assert_eq!(denied.kind(), ErrorKind::PermissionDenied);
    assert!(denied.to_string().contains("read-only"));
}

#[cfg(unix)]
#[test]
fn private_backup_refuses_symlink_recovery_roots_and_creates_restrictive_folders() {
    use std::os::unix::fs::{MetadataExt, symlink};
    let temp = tempfile::tempdir().unwrap();
    let destination = temp.path().join("source.docx");
    let redirected = temp.path().join("redirected");
    let actual = temp.path().join("redirect-target");
    fs::write(&destination, b"private source").unwrap();
    fs::create_dir(&actual).unwrap();
    symlink(&actual, &redirected).unwrap();
    let mut source = File::open(&destination).unwrap();
    let error = PrivateBackup::create_from(&mut source, &destination, Some(&redirected)).err().expect("no symlinks");
    assert_eq!(error.kind(), ErrorKind::PermissionDenied);
    assert!(entries(&actual).is_empty());

    let root = temp.path().join("local").join("private");
    let copy = PrivateBackup::create_from(&mut source, &destination, Some(&root)).unwrap();
    for path in [&root, &in_place_dir(&root), &entries(&in_place_dir(&root))[0]] {
        assert_eq!(fs::metadata(path).unwrap().mode() & 0o077, 0);
    }
    copy.cleanup(&RealOps).unwrap();
    assert!(entries(&in_place_dir(&root)).is_empty());
}

#[test]
fn missing_staged_input_is_reported_before_destination_writes() {
    let area = tempfile::tempdir().unwrap();
    let target = area.path().join("destination.docx");
    fs::write(&target, b"previous contents").unwrap();
    let mut file = File::options().write(true).read(true).open(&target).unwrap();

    assert!(matches!(
        default_write_new(&area.path().join("missing.docx"), &mut file),
        Err(WriteNewError::BeforeWrite(error)) if error.kind() == ErrorKind::NotFound
    ));
    assert_eq!(fs::read(&target).unwrap(), b"previous contents");
}

#[cfg(unix)]
#[test]
fn a_preflight_failure_keeps_an_external_edit_without_restoring_the_backup() {
    let area = tempfile::tempdir().unwrap();
    let destination = area.path().join("shared.docx");
    let recovery = area.path().join("recovery");
    fs::write(&destination, b"initial bytes").unwrap();
    let mut ops = Share::limited(&destination);
    ops.next_write = SimulatedWrite::StagingUnavailable;

    let refused = save(&destination, b"unpublished edit", &recovery, &mut ops).unwrap_err();
    assert!(refused.to_string().contains("staged input could not be opened"));
    assert_eq!(fs::read(&destination).unwrap(), b"new bytes from another writer");
    assert!(entries(&in_place_dir(&recovery)).is_empty());
    assert_eq!(entries(area.path()).len(), 2);
}

#[cfg(unix)]
#[test]
fn retained_identity_rejects_links_and_replaced_stages_but_accepts_hard_links() {
    let root = tempfile::tempdir().unwrap();
    let dest = root.path().join("main.docx");
    let stage = root.path().join("temp");
    let alias = root.path().join("alias");
    let link = root.path().join("symbolic");
    fs::write(&dest, b"document").unwrap();
    fs::write(&stage, b"content").unwrap();
    let id = RegularId::read(&stage.symlink_metadata().unwrap()).unwrap();
    fs::hard_link(&stage, &alias).unwrap();
    std::os::unix::fs::symlink(&stage, &link).unwrap();
    assert!(id.names(&alias).unwrap());
    assert!(!id.names(&link).unwrap());
    assert!(RegularId::read(&root.path().metadata().unwrap()).is_err());
    record_undeletable_in_place_dest_with_dir(&dest, &stage, None);
    fs::remove_file(&stage).unwrap();
    fs::write(&stage, b"content").unwrap();
    assert!(!id.names(&stage).unwrap());
    assert!(reusable_undeletable_in_place_record(&dest, &RealOps).is_none());
    assert_eq!(fs::read(stage).unwrap(), b"content");
    clear_undeletable_in_place_dest(&dest);
}
