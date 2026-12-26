use super::{
    Automation, Path, PathBuf,
    error::{Result, failed},
    file_access::{self, Access},
};
pub(crate) use skaf_pdf_engine::input::read as read_input_bytes;
impl Automation {
    pub(crate) fn resolve(&self, path: &str, write: bool) -> Result<PathBuf> {
        match write {
            true => self.resolve_for(path, Access::Write, true),
            false => self.resolve_for(path, Access::Read, false),
        }
    }
    pub(crate) fn resolve_for(&self, path: &str, access: Access, may_be_missing: bool) -> Result<PathBuf> {
        let target = if let Some(root) = &self.root {
            let deny = || failed(format!("{path} is outside the allowed directory {}", root.display()));
            let joined = lexical(&root.join(path)).ok_or_else(deny)?;
            let (file, absent) = file_access::resolve_under(path, &joined, root).map_err(|_| deny())?;
            if absent && !may_be_missing {
                return Err(failed(format!("{path} not found (looked for {}, --root {})", joined.display(), root.display())));
            }
            file
        } else {
            PathBuf::from(path)
        };
        self.check_roots(path, &target, access).map(|()| target)
    }
    pub(crate) fn check_roots(&self, path: &str, target: &Path, access: Access) -> Result<()> {
        if let Some(policy) = self.roots.as_deref() {
            policy.check_path(path, target, access).map_err(failed)?
        }
        Ok(())
    }
}
pub(crate) fn lexical(path: &Path) -> Option<PathBuf> {
    use std::path::Component::*;
    path.components().try_fold(PathBuf::new(), |mut buf, c| {
        match c {
            CurDir => {}
            ParentDir => {
                if !buf.pop() {
                    return None;
                }
            }
            _ => buf.push(c),
        }
        Some(buf)
    })
}
pub(crate) fn child(dir: &Path, name: &str) -> PathBuf {
    let mut clean = name.replace(|c: char| c.is_control() || "/\\:".contains(c), "_");
    if clean.trim_matches('.').is_empty() {
        clean.insert(0, '_')
    }
    let mut file = dir.to_owned();
    file.push(clean);
    file
}
pub(crate) fn unused(dir: &Path, stem: &str) -> Result<PathBuf> {
    for n in 1..10_000 {
        let file = if n == 1 { format!("{stem}.pdf") } else { format!("{stem} ({n}).pdf") };
        let p = child(dir, &file);
        match p.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(p),
            _ => continue,
        }
    }
    Err(failed(format!("{}: no unused output name available for {stem}", dir.display())))
}
pub(crate) fn read_input(path: &Path) -> Result<Vec<u8>> {
    let show = path.display();
    read_input_bytes(path).map_err(|reason| failed(format!("{show}: {reason}")))
}
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let show = path.display();
    if path.is_dir() {
        return Err(failed(format!("{show}: is a folder, not a file")));
    }
    if path.file_name().is_none() {
        return Err(failed(format!("{show}: not a file path")));
    }
    if let Some(dir) = path.parent()
        && !dir.as_os_str().is_empty()
    {
        std::fs::create_dir_all(dir).map_err(|err| failed(format!("{}: {err}", dir.display())))?
    }
    skaf_docs_engine::io::write_export(path, bytes).map_err(failed)
}
#[cfg(test)]
mod unused_name_tests {
    use super::{unused, write_atomic};
    #[test]
    fn publishing_creates_parents_and_replaces_only_the_named_file() -> std::result::Result<(), Box<dyn std::error::Error>> {
        let output = tempfile::tempdir()?;
        let dest = output.path().join("child/report.pdf");
        write_atomic(&dest, b"draft")?;
        let previous = output.path().join("previous");
        std::fs::hard_link(&dest, &previous)?;
        write_atomic(&dest, b"new")?;
        assert_eq!(std::fs::read(&previous)?, b"draft");
        assert_eq!(std::fs::read(&dest)?, b"new");
        assert!(write_atomic(output.path(), b"").is_err());
        assert_eq!(std::fs::read_dir(output.path().join("child"))?.count(), 1);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn publishing_follows_relative_links_and_preserves_permissions() -> std::result::Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let output = tempfile::tempdir()?;
        let link = output.path().join("current");
        let target = output.path().join("report");
        symlink("report", &link)?;
        write_atomic(&link, b"first")?;
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600))?;
        write_atomic(&link, b"second")?;
        assert!(link.is_symlink());
        assert_eq!(std::fs::read(&target)?, b"second");
        assert_eq!(target.metadata()?.permissions().mode() & 0o777, 0o600);
        let cycle = output.path().join("cycle");
        symlink("cycle", &cycle)?;
        assert!(write_atomic(&cycle, b"").is_err());
        assert!(cycle.is_symlink());
        Ok(())
    }

    /// With every numbered name taken, there is no name to write to: an error, never the taken
    /// first name (a separate conversion wrote over it).
    #[test]
    fn no_unused_name_is_an_error_not_a_taken_name() {
        let dir = std::env::temp_dir().join(format!("pc-unused-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.pdf"), "keep").unwrap();
        assert_eq!(unused(&dir, "a").unwrap(), dir.join("a (2).pdf"));
        for n in 2..10_000 {
            std::fs::write(dir.join(format!("a ({n}).pdf")), "").unwrap();
        }
        assert!(unused(&dir, "a").is_err());
        assert_eq!(std::fs::read_to_string(dir.join("a.pdf")).unwrap(), "keep");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A link that leads nowhere is an entry all the same: writing there would replace it, so the
    /// next name is the unused one.
    #[test]
    fn a_dangling_link_takes_its_name() {
        let dir = std::env::temp_dir().join(format!("pc-unused-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(dir.join("nowhere.pdf"), dir.join("a.pdf")).is_ok();
        // A junction, which Windows makes without Developer Mode or elevation; its separators
        // rebuilt as `\` (cmd reads `/x` as a switch).
        #[cfg(windows)]
        let linked = {
            let (link, target): (std::path::PathBuf, std::path::PathBuf) =
                (dir.join("a.pdf").components().collect(), dir.join("nowhere").components().collect());
            std::process::Command::new("cmd").arg("/C").arg("mklink").arg("/J").arg(link).arg(target).output().is_ok_and(|o| o.status.success())
        };
        #[cfg(not(any(unix, windows)))]
        let linked = false;
        if !linked {
            eprintln!("skipped: symbolic links can't be made here");
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        assert_eq!(unused(&dir, "a").unwrap(), dir.join("a (2).pdf"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
