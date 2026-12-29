//! Failure injection around the save boundary. Each scenario owns its own
//! directory so retries and cleanup cannot accidentally affect another test.
use super::*;
use tempfile::tempdir;

mod network;

const STANDARD: SavePolicy<'static> = SavePolicy { conditional: false, fallback: FallbackPolicy::ReplaceOnly, recovery_root: None };
fn prepared(path: &Path, bytes: &[u8]) -> Temporary {
    let mut copy = Temporary::create(path, true).unwrap();
    stage_bytes(copy.file().unwrap(), bytes, None).unwrap();
    copy
}
fn names(root: &Path) -> Vec<PathBuf> {
    root.read_dir().unwrap().map(|e| e.unwrap().path()).collect()
}
fn failure() -> Error {
    ErrorKind::PermissionDenied.into()
}

#[test]
fn prepare_errors_discard_only_the_failing_transaction() {
    let root = tempdir().unwrap();
    let dest = root.path().join("draft");
    fs::write(&dest, b"first").unwrap();
    let one = prepared(&dest, b"second");
    let two = prepared(&dest, b"third");
    assert_ne!(one.path, two.path);
    for data in [&b""[..], b"part", b"whole file"] {
        let result = replace_with_ops(
            &dest,
            true,
            0,
            STANDARD,
            &mut |_| Ok(()),
            |f| {
                f.write_all(data)?;
                sync_file(f)?;
                Err(Error::other("encode failed"))
            },
            &mut RealOps,
        );
        assert_eq!(result.unwrap_err().to_string(), "encode failed");
        assert_eq!(fs::read(&dest).unwrap(), b"first");
        assert_eq!(names(root.path()).len(), 3);
    }
    for (version, want) in [(one, "second"), (two, "third")] {
        version.commit(&dest, &mut |_| Ok(())).unwrap();
        assert_eq!(fs::read_to_string(&dest).unwrap(), want);
    }
    assert_eq!(names(root.path()), [dest]);
}
#[test]
fn publication_isolated_from_hard_links_and_create_only_writers() {
    let folder = tempdir().unwrap();
    let path = folder.path().join("form");
    let alias = folder.path().join("saved");
    write_new(&path, b"one").unwrap();
    fs::hard_link(&path, &alias).unwrap();
    assert!(write_new(&path, b"bad").is_err());
    assert_eq!(fs::read(&path).unwrap(), b"one");
    publish_profile_bytes(&path, b"two").unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"two");
    assert_eq!(fs::read(alias).unwrap(), b"one");
    assert_eq!(names(folder.path()).len(), 2);
}
#[test]
fn exclusive_direct_creation_cleans_up_incomplete_output() {
    let folder = tempdir().unwrap();
    let dest = folder.path().join("user-choice");
    let error = create_directly(&dest, failure(), |file| {
        file.write_all(b"interrupted")?;
        Err(Error::other("cancel"))
    })
    .unwrap_err();
    assert_eq!(error.to_string(), "cancel");
    assert!(!dest.exists());
    let saved = create_directly(&dest, failure(), |f| stage_bytes(f, b"finished", None)).unwrap();
    assert_eq!(saved.len(), 8);
    let error = create_directly(&dest, failure(), |_| panic!("must not truncate")).unwrap_err();
    for keyword in ["left unchanged", "Save As", "this folder"] {
        assert!(error.to_string().contains(keyword));
    }
    assert_eq!(fs::read(dest).unwrap(), b"finished");
}
#[cfg(unix)]
#[test]
fn another_writer_cannot_lose_its_file_on_direct_save_cleanup() {
    let folder = tempdir().unwrap();
    let path = folder.path().join("report");
    let err = create_directly(&path, failure(), |stream| {
        stream.write_all(b"old")?;
        fs::remove_file(&path)?;
        fs::write(&path, b"other")?;
        Err(Error::other("late I/O failure"))
    })
    .unwrap_err();
    assert!(err.to_string().contains("cleanup"));
    assert_eq!(fs::read(path).unwrap(), b"other");
}
#[cfg(unix)]
#[test]
fn permissions_are_private_while_staged_and_inherited_at_publication() {
    use std::os::unix::fs::PermissionsExt;
    let folder = tempdir().unwrap();
    let dest = folder.path().join("restricted");
    let reference = folder.path().join("normal");
    fs::write(&reference, []).unwrap();
    let mode = |path: &Path| path.metadata().unwrap().permissions().mode() & 0o777;
    publish_profile_bytes(&dest, b"old").unwrap();
    assert_eq!(mode(&dest), mode(&reference));
    fs::set_permissions(&dest, Permissions::from_mode(0o640)).unwrap();
    let pending = prepared(&dest, b"in progress");
    assert_eq!(mode(&pending.path) & 0o077, 0);
    drop(pending);
    publish_profile_bytes(&dest, b"done").unwrap();
    assert_eq!(mode(&dest), 0o640);
    assert_eq!(fs::read(dest).unwrap(), b"done");
}
#[cfg(unix)]
#[test]
fn read_only_directory_prevents_both_truncation_and_creation() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempdir().unwrap();
    let prior = root.path().join("existing");
    let absent = root.path().join("new");
    fs::write(&prior, b"unchanged").unwrap();
    fs::set_permissions(root.path(), Permissions::from_mode(0o555)).unwrap();
    let denied = File::create_new(root.path().join("probe")).is_err();
    let first = publish_profile_bytes(&prior, b"forbidden");
    let second = publish_profile_bytes(&absent, b"forbidden");
    let bad = replace_with_ops(
        &prior,
        true,
        0,
        STANDARD,
        &mut |_| Ok(()),
        |f| {
            f.write_all(b"bad")?;
            Err(failure())
        },
        &mut RealOps,
    );
    fs::set_permissions(root.path(), Permissions::from_mode(0o700)).unwrap();
    if denied {
        for error in [first.unwrap_err(), second.unwrap_err(), bad.unwrap_err()] {
            assert_eq!(error.kind(), ErrorKind::PermissionDenied);
            assert!(error.to_string().contains("Save As"));
        }
        assert!(!absent.exists());
        assert_eq!(fs::read(prior).unwrap(), b"unchanged");
    }
}
#[test]
fn platform_errors_are_only_ignored_for_known_limitations() {
    let raw = Error::from_raw_os_error;
    for code in [5, 13, 28, 22, 25, 45] {
        let apple = matches!(code, 22 | 25 | 45) && cfg!(target_vendor = "apple");
        let mut retried = false;
        let res = or_plain_fsync(Err(raw(code)), || {
            retried = true;
            Ok(())
        });
        assert_eq!((retried, res.is_ok()), (apple, apple));
        if !apple {
            assert_eq!(res.unwrap_err().raw_os_error(), Some(code));
        }
    }
    or_plain_fsync(Ok(()), || panic!("duplicate flush")).unwrap();
    if cfg!(target_vendor = "apple") {
        assert_eq!(or_plain_fsync(Err(raw(45)), || Err(raw(5))).unwrap_err().raw_os_error(), Some(5));
    }
    keep_permissions(Err(ErrorKind::Unsupported.into())).unwrap();
    assert!(keep_permissions_on(true, Err(failure())).is_ok());
    assert!(keep_permissions_on(false, Err(failure())).is_err());
    if cfg!(any(target_os = "linux", target_os = "android")) {
        for errno in [95, 25] {
            keep_permissions(Err(raw(errno))).unwrap();
        }
        for errno in [13, 1, 22] {
            assert!(keep_permissions(Err(raw(errno))).is_err());
        }
    }
    #[cfg(unix)]
    {
        keep_permissions(Err(raw(libc::ENOTSUP))).unwrap();
        assert!(keep_permissions(Err(raw(libc::EACCES))).is_err());
    }
    assert_eq!(filter_kept_windows_attributes(u32::MAX), 6);
    assert_eq!(filter_kept_windows_attributes(0x21), 0);
}
#[test]
fn windows_readonly_gate_reports_validation_errors_first() {
    let file = tempfile::NamedTempFile::new().unwrap();
    let path = file.path();
    let mut mode = path.metadata().unwrap().permissions();
    check_writable_destination(true, Some(&mode), &mut || panic!()).unwrap();
    mode.set_readonly(true);
    check_writable_destination(false, Some(&mode), &mut || panic!()).unwrap();
    for conflict in [true, false] {
        let mut called = false;
        let err = check_writable_destination(true, Some(&mode), &mut || {
            called = true;
            if conflict { Err(ErrorKind::InvalidData.into()) } else { Ok(()) }
        })
        .unwrap_err();
        assert!(called);
        assert_eq!(err.kind(), if conflict { ErrorKind::InvalidData } else { ErrorKind::PermissionDenied });
    }
    #[cfg(windows)]
    {
        fs::write(path, b"old").unwrap();
        let original = path.metadata().unwrap().permissions();
        fs::set_permissions(path, mode).unwrap();
        let attempt = write(path, b"new");
        fs::set_permissions(path, original).unwrap();
        assert_eq!(attempt.unwrap_err().kind(), ErrorKind::PermissionDenied);
        assert_eq!(fs::read(path).unwrap(), b"old");
    }
}
#[test]
fn each_rename_retry_rechecks_the_destination() {
    let root = tempdir().unwrap();
    let from = root.path().join("incoming");
    let to = root.path().join("existing");
    fs::write(&to, b"old").unwrap();
    for reject in [true, false] {
        fs::write(&from, b"updated").unwrap();
        let attempts = std::cell::Cell::new(0);
        let mut checks = 0;
        let mut delays = vec![];
        let result = retry_rename_with(
            RenameAttempt { from: &from, to: &to, delays_ms: &[3, 5, 7], stop_if_vacant: true },
            |err| is_transient_rename_error(true, err),
            |a, b| {
                attempts.set(attempts.get() + 1);
                match attempts.get() {
                    1 => Err(failure()),
                    2 => Err(Error::from_raw_os_error(32)),
                    _ => fs::rename(a, b),
                }
            },
            |_| {
                checks += 1;
                if reject && checks > 1 { Err(Error::other("newer version")) } else { Ok(()) }
            },
            |n| delays.push(n),
        );
        if reject {
            assert!(result.is_err());
            assert_eq!((attempts.get(), checks), (1, 2));
            assert_eq!(delays, [3]);
            assert_eq!(fs::read(&to).unwrap(), b"old");
        } else {
            result.unwrap();
            assert_eq!((attempts.get(), checks), (3, 3));
            assert_eq!(delays, [3, 5]);
            assert_eq!(fs::read(&to).unwrap(), b"updated");
        }
    }
    for code in [32, 33] {
        let cause = Error::from_raw_os_error(code);
        assert!(!is_transient_rename_error(false, &cause));
        assert!(is_transient_rename_error(true, &cause));
    }
    assert!(!is_transient_rename_error(true, &Error::other("unrelated")));
}

// Emulate a share that permits exclusive moves but refuses to replace an
// existing name. All operations other than the selected fault hit real files.
#[derive(Default)]
struct Share {
    dest: PathBuf,
    vanish: bool,
    replace_on_retry: std::cell::Cell<bool>,
    block_install: bool,
    block_restore: bool,
    old_handle: Option<File>,
    links: std::cell::Cell<usize>,
}
impl SaveOps for Share {
    fn rename(&self, source: &Path, target: &Path) -> io::Result<()> {
        if self.dest == target && target.exists() {
            if self.vanish {
                fs::remove_file(target)?;
            }
            return Err(failure());
        }
        fs::rename(source, target)
    }
    fn rename_retry_delays_ms(&self) -> &'static [u64] {
        &[0]
    }
    fn is_retryable_rename_error(&self, cause: &Error) -> bool {
        self.vanish && cause.kind() == ErrorKind::PermissionDenied
    }
    fn restore_no_replace(&self, source: &Path, target: &Path) -> io::Result<()> {
        if self.dest == target {
            if self.replace_on_retry.take() {
                fs::rename(source, source.with_extension("moved"))?;
                fs::write(source, b"other file")?;
                return Err(failure());
            }
            let restoring = source.ends_with("backup.orig");
            if restoring && self.block_restore {
                return Err(failure());
            }
            if !restoring && self.block_install {
                return Err(ErrorKind::AlreadyExists.into());
            }
        }
        RealOps.restore_no_replace(source, target)?;
        if self.dest == target
            && let Some(mut handle) = self.old_handle.as_ref()
        {
            handle.rewind()?;
            handle.write_all(b"edit after move")?;
            handle.sync_all()?;
        }
        Ok(())
    }
    fn create_dir(&self, path: &Path) -> io::Result<()> {
        create_private_dir_mode(path)
    }
    fn remove_dir(&self, path: &Path) -> io::Result<()> {
        fs::remove_dir(path)
    }
    fn remove_file(&self, path: &Path) -> io::Result<()> {
        fs::remove_file(path)
    }
    fn hard_link(&self, a: &Path, b: &Path) -> io::Result<()> {
        self.links.set(self.links.get() + 1);
        fs::hard_link(a, b)
    }
}
fn share() -> (tempfile::TempDir, PathBuf, Share) {
    let folder = tempdir().unwrap();
    let dest = folder.path().join("letter.docx");
    fs::write(&dest, b"previous").unwrap();
    let ops = Share { dest: dest.clone(), ..Default::default() };
    (folder, dest, ops)
}
#[test]
fn disappearing_destination_keeps_the_refused_copy_and_allows_recovery() {
    let (_dir, path, mut ops) = share();
    ops.vanish = true;
    let pending = prepared(&path, b"staged");
    let copy = pending.path.clone();
    let refused = pending
        .commit_with_ops(&path, STANDARD, &mut |_| if path.is_file() { Ok(()) } else { Err(Error::other("document moved")) }, &mut ops)
        .unwrap_err();
    assert!(refused.to_string().contains("no longer in its folder"));
    assert_eq!(fs::read(copy).unwrap(), b"staged");
    let mut next = prepared(&path, b"again");
    let staging = next.path.clone();
    next.recover_vacant(&path, staging.metadata().unwrap(), failure(), &mut |_| Ok(()), &RealOps).unwrap();
    assert_eq!(fs::read(path).unwrap(), b"again");
    assert!(!staging.exists());
}
#[test]
fn encrypted_save_refuses_move_aside_ordinary_save_preserves_original_links() {
    let (dir, path, mut ops) = share();
    let other = dir.path().join("other");
    fs::hard_link(&path, &other).unwrap();
    let strict = SavePolicy { fallback: FallbackPolicy::AtomicOnly, ..STANDARD };
    assert_eq!(write_checked_with_ops(&path, b"secret", strict, |_| Ok(()), &mut ops).unwrap_err().kind(), ErrorKind::PermissionDenied);
    assert_eq!(names(dir.path()).len(), 2);
    assert_eq!(fs::read(&path).unwrap(), b"previous");
    let published = write_checked_with_ops(&path, b"valid", STANDARD, |_| Ok(()), &mut ops).unwrap();
    assert_eq!(published.len(), 5);
    assert_eq!(fs::read(&path).unwrap(), b"valid");
    assert_eq!(fs::read(other).unwrap(), b"previous");
    let entries = names(dir.path());
    #[cfg(unix)]
    {
        assert_eq!(entries.len(), 3);
        let backup = entries.iter().find(|p| p.is_dir()).unwrap().join("backup.orig");
        assert_eq!(fs::read(backup).unwrap(), b"previous");
    }
    #[cfg(windows)]
    assert_eq!(entries.len(), 2);
}
#[test]
fn changed_original_is_rechecked_after_the_move() {
    let (dir, path, mut ops) = share();
    let mut seen = false;
    let mut guard = |meta: Option<&Metadata>| {
        if let Some(old) = meta {
            assert_eq!(old.len(), 8);
            seen = true;
            Err(Error::other("prior version mismatch"))
        } else {
            Ok(())
        }
    };
    let error = prepared(&path, b"unexpected").commit_with_ops(&path, STANDARD, &mut guard, &mut ops).unwrap_err();
    assert!(seen && error.to_string().contains("prior version mismatch"));
    assert_eq!(names(dir.path()), std::slice::from_ref(&path));
    assert_eq!(fs::read(&path).unwrap(), b"previous");
}
#[test]
fn failed_install_restores_or_preserves_both_versions() {
    for blocked in [false, true] {
        let (dir, path, mut ops) = share();
        ops.block_install = true;
        ops.block_restore = blocked;
        let pending = prepared(&path, b"updated");
        let stage = pending.path.clone();
        let err = pending.commit_with_ops(&path, STANDARD, &mut |_| Ok(()), &mut ops).unwrap_err();
        let files = names(dir.path());
        if blocked {
            assert!(!path.exists());
            assert!(err.to_string().contains("restoring the previous file"));
            assert_eq!(fs::read(stage).unwrap(), b"updated");
            let backup = files.into_iter().find(|f| f.is_dir()).unwrap().join("backup.orig");
            assert_eq!(fs::read(backup).unwrap(), b"previous");
        } else {
            assert_eq!(err.kind(), ErrorKind::AlreadyExists);
            assert_eq!(files, std::slice::from_ref(&path));
            assert_eq!(fs::read(path).unwrap(), b"previous");
        }
    }
}
#[cfg(unix)]
#[test]
fn edit_through_a_second_handle_survives_the_commit() {
    let (dir, path, mut ops) = share();
    ops.old_handle = Some(OpenOptions::new().write(true).open(&path).unwrap());
    let meta = prepared(&path, b"final").commit_with_ops(&path, STANDARD, &mut |_| Ok(()), &mut ops).unwrap();
    assert_eq!(meta.len(), 5);
    assert_eq!(fs::read(&path).unwrap(), b"final");
    let folder = names(dir.path()).into_iter().find(|p| p.is_dir()).unwrap();
    assert_eq!(fs::read(folder.join("backup.orig")).unwrap(), b"edit after move");
}
#[cfg(any(target_os = "linux", target_vendor = "apple"))]
#[test]
fn exclusive_move_does_not_publish_through_a_link() {
    let (dir, src, ops) = share();
    let dst = dir.path().join("copy");
    no_replace_move_with(&src, &dst, &ops).unwrap();
    assert_eq!(ops.links.get(), 0);
    assert!(!src.exists());
    assert_eq!(fs::read(&dst).unwrap(), b"previous");
    fs::write(&src, b"again").unwrap();
    assert!(no_replace_move_with(&src, &dst, &ops).is_err());
    assert_eq!(fs::read(dst).unwrap(), b"previous");
    assert_eq!(fs::read(src).unwrap(), b"again");
}

#[cfg(unix)]
#[test]
fn pruning_retains_recent_versions_and_never_discards_unconfirmed_content() {
    use std::time::{Duration, SystemTime};
    let (dir, path, mut ops) = share();
    let create = |tag: &str, confirm: bool| {
        let home = dir.path().join(format!(".skaf-docs-save-backup-dir-{tag}-0.tmp"));
        fs::create_dir(&home).unwrap();
        let data = home.join("backup.orig");
        fs::write(&data, tag).unwrap();
        let when = SystemTime::now() - RETAINED_BACKUP_MAX_AGE - Duration::from_secs(600);
        let age = |target: &Path| File::open(target).unwrap().set_modified(when).unwrap();
        age(&data);
        if confirm {
            fs::write(home.join("committed"), fingerprint_file(&data).unwrap().encode()).unwrap();
        }
        age(&home);
        home
    };
    let stale = create("stale", true);
    let pending = create("pending", false);
    let changed = create("changed", true);
    fs::write(changed.join("backup.orig"), b"another editor").unwrap();
    for version in 1..=6 {
        write_checked_with_ops(&path, &[version], STANDARD, |_| Ok(()), &mut ops).unwrap();
    }
    assert!(!stale.exists());
    for keep in [&pending, &changed] {
        assert!(keep.join("backup.orig").is_file());
    }
    let retained = names(dir.path())
        .into_iter()
        .filter(|p| p.is_dir() && *p != pending && *p != changed)
        .map(|p| fs::read(p.join("backup.orig")).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(retained.len(), MAX_RETAINED_BACKUP_DIRS_PER_FOLDER);
    assert!(retained.iter().any(|entry| entry == &[5]));
    let probes = create("mixed", false);
    for leaf in ["probe-1", "probe-2"] {
        fs::write(probes.join(leaf), []).unwrap();
    }
    assert!(cleanup_backup_dir(&probes, &RealOps));
    assert!(!probes.exists());
}
#[test]
fn persisted_fingerprints_require_an_exact_timestamp_shape() {
    for stamp in ["none", "0:0", "1700000000:999999999"] {
        let valid = format!("7:0000000000000001:0000000000000002:{stamp}");
        assert_eq!(FileFingerprint::decode(&valid).unwrap().encode(), valid);
    }
    for label in ["", "0", "1:", "none:0", "0:1000000000", "3:-2", "a:0", "0:1:1", "18446744073709551615:1000000000"] {
        assert!(FileFingerprint::decode(&format!("2:1:f:{label}")).is_none(), "{label}");
    }
    #[cfg(unix)]
    assert!(FileFingerprint::decode("8:1:f:18446744073709551615:1").is_none());
}

#[test]
fn invalid_timestamp_never_authorizes_backup_removal() {
    let (dir, path, _) = share();
    let home = dir.path().join(".skaf-docs-save-backup-dir-bad-4.tmp");
    fs::create_dir(&home).unwrap();
    let original = home.join("backup.orig");
    fs::write(&original, b"prior bytes").unwrap();
    fs::write(home.join("committed"), "11:1:2:18446744073709551615:1000000000").unwrap();
    prune_retained_backup_dirs(&path, None, &RealOps);
    assert_eq!(fs::read(original).unwrap(), b"prior bytes");
}

#[cfg(unix)]
#[test]
fn substituted_stage_is_neither_published_nor_removed() {
    use std::os::unix::fs::symlink;
    for link in [true, false] {
        let (dir, path, _) = share();
        let staging = prepared(&path, b"draft");
        let displaced = dir.path().join("moved");
        let temp = staging.path.clone();
        let mut replace = |_: Option<&Metadata>| {
            fs::rename(&temp, &displaced)?;
            if link { symlink(&path, &temp) } else { fs::write(&temp, b"unexpected") }
        };
        assert!(staging.commit(&path, &mut replace).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"previous");
        assert_eq!(fs::read(displaced).unwrap(), b"draft");
        assert!(temp.symlink_metadata().is_ok());
    }
}

#[test]
#[cfg(unix)]
fn a_retry_cannot_install_a_substituted_file() {
    let (_root, dest, mut ops) = share();
    fs::remove_file(&dest).unwrap();
    ops.vanish = true;
    ops.replace_on_retry.set(true);
    let mut staging = prepared(&dest, b"pending");
    let source = staging.path.clone();
    staging.close_for_publication().unwrap();
    assert!(staging.publish_exclusive(&dest, &ops).is_err());
    drop(staging);
    assert!(!dest.exists());
    assert_eq!(fs::read(&source).unwrap(), b"other file");
    assert_eq!(fs::read(source.with_extension("moved")).unwrap(), b"pending");
}
