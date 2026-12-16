//! The folders automation may read and write.
//!
//! In addition to a script root, [`AutomationRoots`]
//! holds the two folders. Every path a tool reads is checked with [`Access::Read`] and every path
//! it writes with [`Access::Write`], in `Automation::resolve`, which all of them go through:
//!
//! - The path is made absolute against the working directory, then followed the way the file
//!   system reads it, one name at a time from the top, its links followed. A name is looked up
//!   only while the folder it is in is the root, inside it, or one of the root's own parent
//!   folders: a path that leaves those is refused before anything beyond is touched (looking up
//!   `/net/<host>` mounts it), and every such refusal reads the same, so it can't tell what exists
//!   out there. Inside the root, a name that doesn't exist yet ends the walk and the rest is taken
//!   as plain names (`..` below a missing folder is refused, and so is a link that leads nowhere).
//! - A path on another network share or in a device namespace (`\\host\share`, `\\.\pipe\x`)
//!   than the root's is refused by name, before anything is resolved: resolving it would contact
//!   the host.
//! - The result must lie inside the root, compared by whole canonical components (`/work2` isn't
//!   inside `/work`), with the drive letter compared without regard to case on Windows.
//! - Read and write access are separate: a root given alone grants only its own kind of access.
//!
//! Without roots nothing is checked. A path is checked, then opened: a process that can change the
//! folders in between (swapping in a link) can still win that race. The roots keep an agent to the
//! files it was given; they don't guard against other programs on the computer.

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

/// Read access or write access.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Read,
    Write,
}

/// The folders automation may read and write; a root left out grants no access of its kind.
#[derive(Debug)]
pub struct AutomationRoots {
    read: Option<Root>,
    write: Option<Root>,
}

#[derive(Debug)]
struct Root {
    /// The folder made absolute, links followed: what paths are compared with.
    resolved: PathBuf,
    /// The same without Windows' `\\?\` prefix, for people.
    shown: PathBuf,
}

impl Access {
    fn label(self) -> &'static str {
        if self == Self::Write { "write" } else { "read" }
    }
}
impl Root {
    fn open(path: &Path, access: Access) -> Result<Self, String> {
        let folder = path.canonicalize().and_then(|p| p.is_dir().then_some(p).ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotADirectory)));
        let resolved = folder.map_err(|e| format!("cannot open the automation {} root \x60{}\x60: {e}", access.label(), path.display()))?;
        let shown = display_path(&resolved);
        Ok(Self { resolved, shown })
    }
}
fn display_path(p: &Path) -> PathBuf {
    if cfg!(windows)
        && let Some(s) = p.to_str().and_then(|s| s.strip_prefix(r"\\?\"))
    {
        if let Some(share) = s.strip_prefix(r"UNC\") {
            return PathBuf::from(format!(r"\\{share}"));
        }
        return PathBuf::from(s);
    }
    p.to_owned()
}
impl AutomationRoots {
    pub fn new(read: Option<&Path>, write: Option<&Path>) -> Result<Option<Arc<Self>>, String> {
        let open = |folder: Option<&Path>, kind| folder.map(|path| Root::open(path, kind)).transpose();
        let roots = Self { read: open(read, Access::Read)?, write: open(write, Access::Write)? };
        Ok((roots.read.is_some() || roots.write.is_some()).then(|| Arc::new(roots)))
    }
    pub fn read_root(&self) -> Option<&Path> {
        Some(&self.read.as_ref()?.shown)
    }
    pub fn write_root(&self) -> Option<&Path> {
        Some(&self.write.as_ref()?.shown)
    }
    pub fn check(&self, path: &str, access: Access) -> Result<(), String> {
        self.check_path(path, path.as_ref(), access)
    }
    pub fn check_path(&self, shown: &str, target: &Path, access: Access) -> Result<(), String> {
        let root = if access == Access::Read { &self.read } else { &self.write };
        let kind = access.label();
        let root = root.as_ref().ok_or_else(|| format!("automation filesystem access is not granted: {kind} authority is absent: {shown}"))?;
        match resolve_under(shown, target, &root.resolved) {
            Ok(_) => Ok(()),
            Err(Some(reason)) => Err(reason),
            Err(None) => Err(format!("automation path rejected: outside the {kind} root {}: {shown}", root.shown.display())),
        }
    }
}
fn inside(path: &Path, root: &Path) -> bool {
    use std::path::Prefix::*;
    if path.starts_with(root) {
        return true;
    }
    let drive = |part: Option<Component<'_>>| match part {
        Some(Component::Prefix(p)) => match p.kind() {
            Disk(c) | VerbatimDisk(c) => Some(c.to_ascii_uppercase()),
            _ => None,
        },
        _ => None,
    };
    let (mut a, mut b) = (path.components(), root.components());
    matches!((drive(a.next()),drive(b.next())),(Some(x),Some(y)) if x==y) && a.as_path().starts_with(b.as_path())
}
pub(crate) fn foreign_share(path: &Path, root: &Path) -> bool {
    use std::path::Prefix::*;
    let key = |p: &Path| {
        let Component::Prefix(n) = p.components().next()? else { return None };
        let text = match n.kind() {
            Disk(_) | VerbatimDisk(_) => return None,
            UNC(a, b) | VerbatimUNC(a, b) => format!("unc/{}/{}", a.to_string_lossy(), b.to_string_lossy()),
            DeviceNS(v) => format!("device/{}", v.to_string_lossy()),
            Verbatim(v) => format!("verbatim/{}", v.to_string_lossy()),
        };
        Some(text.to_lowercase())
    };
    key(path).is_some_and(|requested| Some(requested) != key(root))
}
fn reserved(p: Component<'_>) -> bool {
    let Component::Normal(n) = p else { return false };
    let s = n.to_string_lossy();
    let stem = s.split(['.', ':']).next().unwrap_or_default().trim_end().to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CLOCK$" | "CONIN$" | "CONOUT$")
        || ["COM", "LPT"]
            .iter()
            .any(|prefix| matches!(stem.strip_prefix(prefix), Some("1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")))
}
/// Return the resolved prefix plus any missing normal components. Outside the
/// root, suppress the reason so a failure cannot disclose which files exist.
pub(super) fn resolve_under(shown: &str, input: &Path, root: &Path) -> Result<(PathBuf, bool), Option<String>> {
    use Component::*;
    use std::io::ErrorKind;
    let reject = |reason: &str| Some(format!("automation path rejected: {reason}: {shown}"));
    if input.as_os_str().is_empty() {
        return Err(Some("automation path rejected: path is empty".into()));
    }
    if cfg!(windows) && input.components().any(reserved) {
        return Err(reject("reserved device names are not allowed"));
    }
    let error = |e: std::io::Error| Some(format!("automation path rejected: cannot resolve {shown}: {e}"));
    let abs = std::path::absolute(input).map_err(error)?;
    if foreign_share(&abs, root) {
        return Err(None);
    }
    let mut at = PathBuf::new();
    let mut missing = false;
    for c in abs.components() {
        match c {
            Prefix(_) | RootDir if !missing => {
                at.push(c);
                continue;
            }
            CurDir => continue,
            ParentDir if !missing => {
                at.pop();
                continue;
            }
            Normal(n) => at.push(n),
            _ => return Err(reject("parent traversal below a folder that doesn't exist")),
        }
        if missing {
            continue;
        }
        match at.canonicalize() {
            Ok(real) if inside(&real, root) || inside(root, &real) => at = real,
            Ok(_) => return Err(None),
            Err(_) if !at.parent().is_some_and(|p| inside(p, root)) => return Err(None),
            Err(e) => match at.symlink_metadata() {
                Err(err) if err.kind() == ErrorKind::NotFound => missing = true,
                Ok(m) if m.file_type().is_symlink() => return Err(reject("a link that leads nowhere")),
                _ => return Err(error(e)),
            },
        }
    }
    if inside(&at, root) { Ok((at, missing)) } else { Err(None) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh folder holding `in` (read root), `out` (write root) and `outside`.
    fn folders(name: &str) -> (PathBuf, Arc<AutomationRoots>) {
        let base = std::env::temp_dir().join(format!("pc-file-access-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        for d in ["in/sub", "out", "outside", "in2"] {
            std::fs::create_dir_all(base.join(d)).unwrap();
        }
        std::fs::write(base.join("in/a.pdf"), "x").unwrap();
        std::fs::write(base.join("outside/secret.pdf"), "x").unwrap();
        let roots = AutomationRoots::new(Some(&base.join("in")), Some(&base.join("out"))).unwrap().unwrap();
        (base, roots)
    }

    fn s(p: PathBuf) -> String {
        p.to_string_lossy().into_owned()
    }

    #[test]
    fn paths_inside_the_roots_pass_and_others_dont() {
        let (base, roots) = folders("inside");
        assert_eq!(roots.check(&s(base.join("in/a.pdf")), Access::Read), Ok(()));
        assert_eq!(roots.check(&s(base.join("in")), Access::Read), Ok(()), "the root itself");
        assert_eq!(roots.check(&s(base.join("in/sub/new.pdf")), Access::Read), Ok(()), "missing files are checked by their folder");
        assert_eq!(roots.check(&s(base.join("out/new/deeper/x.png")), Access::Write), Ok(()), "and by their nearest folder");
        let e = roots.check(&s(base.join("outside/secret.pdf")), Access::Read).unwrap_err();
        assert!(e.starts_with("automation path rejected: outside the read root"), "{e}");
        // Read and write access are separate.
        let e = roots.check(&s(base.join("in/a.pdf")), Access::Write).unwrap_err();
        assert!(e.contains("outside the write root"), "{e}");
        assert!(roots.check(&s(base.join("out/x.png")), Access::Read).unwrap_err().contains("outside the read root"));
        let _ = std::fs::remove_dir_all(base);
    }

    /// #4003: another share or a device namespace is refused by name, with the same words as any
    /// other path outside the root, before anything is resolved (which would contact the host).
    #[cfg(windows)]
    #[test]
    fn other_shares_and_devices_are_refused_before_they_are_resolved() {
        let (base, roots) = folders("shares");
        for p in [
            r"\\.\pipe\baya-pdf-4003.pdf",
            r"\\?\GLOBALROOT\Device\Null",
            r"\\baya-pdf-no-such-host.invalid\share\a.pdf",
            "//baya-pdf-no-such-host.invalid/share/a.pdf",
            r"\\?\UNC\baya-pdf-no-such-host.invalid\share\a.pdf",
        ] {
            let e = roots.check(p, Access::Read).unwrap_err();
            assert!(e.starts_with("automation path rejected: outside the read root"), "{p}: {e}");
            let e = roots.check(p, Access::Write).unwrap_err();
            assert!(e.starts_with("automation path rejected: outside the write root"), "{p}: {e}");
        }
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn a_sibling_with_the_same_prefix_is_outside() {
        let (base, roots) = folders("prefix");
        std::fs::write(base.join("in2/b.pdf"), "x").unwrap();
        assert!(roots.check(&s(base.join("in2/b.pdf")), Access::Read).is_err(), "in2 is not inside in");
        assert!(roots.check(&format!("{}2/c.pdf", s(base.join("in"))), Access::Read).is_err());
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn parent_traversal_is_resolved_or_refused() {
        let (base, roots) = folders("dotdot");
        let sep = std::path::MAIN_SEPARATOR;
        let up = format!("{}{sep}..{sep}outside{sep}secret.pdf", s(base.join("in")));
        assert!(roots.check(&up, Access::Read).unwrap_err().contains("outside the read root"), "`..` out of the root");
        let back = format!("{}{sep}..{sep}a.pdf", s(base.join("in/sub")));
        assert_eq!(roots.check(&back, Access::Read), Ok(()), "`..` that stays inside");
        let missing = format!("{}{sep}nope{sep}..{sep}..{sep}outside{sep}x.pdf", s(base.join("out")));
        let e = roots.check(&missing, Access::Write).unwrap_err();
        // Windows resolves `..` by name first (so does opening the file there): then it's outside.
        assert!(e.contains("parent traversal below a folder that doesn't exist") || e.contains("outside the write root"), "{e}");
        let _ = std::fs::remove_dir_all(base);
    }

    /// Outside the root, the refusal comes before anything out there is looked up, so it can't
    /// tell whether a folder out there exists.
    #[test]
    fn paths_out_of_the_root_are_refused_alike_without_looking() {
        let (base, roots) = folders("follow");
        let sep = std::path::MAIN_SEPARATOR;
        let root = s(base.join("in"));
        let refusal = |p: &str| roots.check(p, Access::Read).unwrap_err().replace(p, "<path>");
        // Through a folder outside that exists, and through one that doesn't.
        let there = format!("{root}{sep}..{sep}outside{sep}..{sep}x.pdf");
        let missing = format!("{root}{sep}..{sep}nowhere{sep}..{sep}x.pdf");
        assert_eq!(refusal(&there), refusal(&missing));
        assert!(refusal(&missing).starts_with("automation path rejected: outside the read root"), "{}", refusal(&missing));
        // Out through a missing folder and back in. (Windows folds `..` by name when it makes a path
        // absolute, as it does when it opens one: that path is `in\a.pdf` there.)
        #[cfg(not(windows))]
        assert!(refusal(&format!("{root}/../nowhere/../in/a.pdf")).contains("outside the read root"));
        // A `\\?\` path is taken as written, `..` and all, so there the walk itself refuses it.
        #[cfg(windows)]
        {
            let verbatim = |rest: &str| format!(r"\\?\{root}\{rest}");
            assert_eq!(refusal(&verbatim(r"..\outside\..\x.pdf")), refusal(&verbatim(r"..\nowhere\..\x.pdf")));
            assert!(
                refusal(&verbatim(r"..\nowhere\x.pdf")).starts_with("automation path rejected: outside the read root"),
                "{}",
                refusal(&verbatim(r"..\nowhere\x.pdf"))
            );
        }
        let _ = std::fs::remove_dir_all(base);
    }

    /// The root can be named as it was given or as it resolves (`/var/…` and `/private/var/…` on
    /// macOS, where the temporary folder is reached through a link).
    #[test]
    fn a_root_may_be_named_as_given_or_as_resolved() {
        let (base, roots) = folders("given");
        let resolved = std::fs::canonicalize(base.join("in")).unwrap();
        assert_eq!(roots.check(&s(base.join("in/a.pdf")), Access::Read), Ok(()));
        assert_eq!(roots.check(&s(resolved.join("a.pdf")), Access::Read), Ok(()));
        let _ = std::fs::remove_dir_all(base);
    }

    /// A link beside the root, in one of its parent folders, is followed: to the root it leads in,
    /// anywhere else it leads out.
    #[cfg(unix)]
    #[test]
    fn links_beside_the_root_are_followed() {
        let (base, roots) = folders("beside");
        std::os::unix::fs::symlink(base.join("in"), base.join("to-in")).unwrap();
        std::os::unix::fs::symlink(base.join("outside"), base.join("to-outside")).unwrap();
        assert_eq!(roots.check(&s(base.join("to-in/a.pdf")), Access::Read), Ok(()));
        assert_eq!(roots.check(&s(base.join("to-in/sub/new.pdf")), Access::Read), Ok(()));
        assert!(roots.check(&s(base.join("to-outside/secret.pdf")), Access::Read).unwrap_err().contains("outside the read root"));
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn relative_paths_resolve_against_the_working_directory() {
        let (base, roots) = folders("relative");
        // The tests' working directory is the crate's folder: not inside the roots.
        assert!(roots.check("a.pdf", Access::Read).unwrap_err().contains("outside the read root"));
        assert!(roots.check("", Access::Read).unwrap_err().contains("path is empty"));
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn a_missing_root_is_an_error_and_none_is_no_confinement() {
        let (base, _) = folders("missing");
        let e = AutomationRoots::new(Some(&base.join("nope")), None).unwrap_err();
        assert!(e.starts_with("cannot open the automation read root"), "{e}");
        let e = AutomationRoots::new(None, Some(&base.join("in/a.pdf"))).unwrap_err();
        assert!(
            e.starts_with("cannot open the automation write root")
                && e.ends_with(&std::io::Error::from(std::io::ErrorKind::NotADirectory).to_string()),
            "{e}"
        );
        assert!(AutomationRoots::new(Some(Path::new("")), None).unwrap_err().starts_with("cannot open the automation read root ``"));
        assert!(AutomationRoots::new(None, None).unwrap().is_none());
        // One root alone grants only its own access.
        let read_only = AutomationRoots::new(Some(&base.join("in")), None).unwrap().unwrap();
        let e = read_only.check(&s(base.join("in/x.pdf")), Access::Write).unwrap_err();
        assert!(e.contains("write authority is absent"), "{e}");
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn links_are_followed_before_comparing() {
        let (base, roots) = folders("links");
        #[cfg(unix)]
        let made = |target: &Path, link: &Path| std::os::unix::fs::symlink(target, link).is_ok();
        #[cfg(windows)]
        let made = |target: &Path, link: &Path| {
            let made =
                if target.is_dir() { std::os::windows::fs::symlink_dir(target, link) } else { std::os::windows::fs::symlink_file(target, link) };
            made.is_ok()
        };
        #[cfg(not(any(unix, windows)))]
        let made = |_: &Path, _: &Path| false;
        // Windows needs Developer Mode or elevation to make links: nothing to test without them.
        if !made(&base.join("outside/secret.pdf"), &base.join("in/leak.pdf")) {
            eprintln!("skipped: symbolic links can't be made here");
            let _ = std::fs::remove_dir_all(base);
            return;
        }
        assert!(roots.check(&s(base.join("in/leak.pdf")), Access::Read).unwrap_err().contains("outside the read root"), "a file link out");
        assert!(made(&base.join("outside"), &base.join("out/away")));
        let e = roots.check(&s(base.join("out/away/new.png")), Access::Write).unwrap_err();
        assert!(e.contains("outside the write root"), "a folder link out: {e}");
        assert!(made(&base.join("outside/gone.pdf"), &base.join("out/dangling.png")));
        let e = roots.check(&s(base.join("out/dangling.png")), Access::Write).unwrap_err();
        assert!(e.contains("a link that leads nowhere"), "writing would create the file outside: {e}");
        // A link to a folder inside the root stays inside.
        assert!(made(&base.join("in/sub"), &base.join("in/alias")));
        assert_eq!(roots.check(&s(base.join("in/alias/x.pdf")), Access::Read), Ok(()));
        // A root given through a link is the folder it leads to.
        assert!(made(&base.join("in"), &base.join("in-link")));
        let linked = AutomationRoots::new(Some(&base.join("in-link")), None).unwrap().unwrap();
        assert_eq!(linked.check(&s(base.join("in/a.pdf")), Access::Read), Ok(()));
        let _ = std::fs::remove_dir_all(base);
    }

    #[cfg(windows)]
    #[test]
    fn windows_ignores_case_and_refuses_devices() {
        let (base, roots) = folders("case");
        let upper = s(base.join("IN/A.PDF"));
        assert_eq!(roots.check(&upper, Access::Read), Ok(()), "{upper}");
        assert_eq!(roots.check(&s(base.join("In/Sub/New.pdf")), Access::Read), Ok(()));
        let e = roots.check(&s(base.join("out/NUL")), Access::Write).unwrap_err();
        assert!(e.contains("reserved device names"), "{e}");
        assert!(roots.check(&s(base.join("out/com1.txt")), Access::Write).is_err());
        assert_eq!(roots.check(&s(base.join("out/console.txt")), Access::Write), Ok(()));
        let _ = std::fs::remove_dir_all(base);
    }

    /// #4003: canonical path components are compared as the file system gave them, with only the
    /// Windows drive letter matched ASCII case-insensitively, so a sibling whose name `to_lowercase`
    /// folds onto the root's (`K` U+212A → `k`) or a differently-cased canonical component is not
    /// taken as inside the root.
    #[test]
    fn canonical_components_are_compared_exactly() {
        let (base, _) = folders("canonical-exact");
        std::fs::create_dir_all(base.join("ink")).unwrap();
        let kelvin = base.join("in\u{212A}");
        std::fs::create_dir_all(&kelvin).unwrap();
        std::fs::write(kelvin.join("secret.pdf"), "x").unwrap();
        // U+212A folds to K. A case-insensitive volume stores both names as one directory, so
        // `check` would be asked to reject a path inside its own root. The component comparison
        // itself does not need that volume.
        let distinct = base.join("ink").canonicalize().ok() != kelvin.canonicalize().ok();
        if distinct {
            let roots = AutomationRoots::new(Some(&base.join("ink")), None).unwrap().unwrap();
            let e = roots.check(&s(kelvin.join("secret.pdf")), Access::Read).unwrap_err();
            assert!(e.starts_with("automation path rejected: outside the read root"), "{e}");
        }
        assert!(!inside(Path::new("/work/in\u{212A}/secret.pdf"), Path::new("/work/ink")));
        assert!(!inside(Path::new(r"\\?\C:\work\IN\a.pdf"), Path::new(r"\\?\C:\work\in")));
        #[cfg(windows)]
        {
            assert!(inside(Path::new(r"\\?\c:\work\in\a.pdf"), Path::new(r"\\?\C:\work\in")));
            assert!(inside(Path::new(r"c:\work\in\a.pdf"), Path::new(r"\\?\C:\work\in")));
            assert!(!inside(Path::new(r"\\?\D:\work\in\a.pdf"), Path::new(r"\\?\C:\work\in")));
        }
        let _ = std::fs::remove_dir_all(base);
    }

    /// Every file a tool reads or writes goes through `Automation::resolve`, which holds it to the
    /// roots. A function that reaches for the file system without resolving a path first would
    /// bypass them, so each use of `std::fs` or `File::open` must come after a `resolve` call in
    /// the same function (or be one of the helpers that only ever get a resolved path).
    #[test]
    fn tools_do_not_touch_the_file_system_without_resolving_the_path() {
        // Helpers that are only called with a resolved path. `doc_batch` (batch.rs) resolves its
        // inputs and out_dir, walks only inside them (skipping links) and resolves every
        // discovered file again before `process` reads it or `publish` writes it. `doc_bates_multi`
        // resolves its paths before checking output collisions and using the probe helpers.
        const RESOLVED_BY_CALLER: &[&str] = &[
            "write_atomic",
            "read_input",
            "read_input_bytes",
            "read_model",
            "read_review_sidecar",
            "process",
            "linked",
            "walk",
            "publish",
            "check_unique_outputs",
            "probe_files_for_resolved_outputs",
        ];
        let mut dirs = vec![Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
        let mut files = vec![];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    if path.file_name().is_some_and(|n| !n.to_string_lossy().starts_with("tests")) {
                        dirs.push(path);
                    }
                } else {
                    files.push(path);
                }
            }
        }
        let mut offenders = vec![];
        for path in files {
            if path.extension().is_none_or(|e| e != "rs")
                || path.file_name().is_some_and(|n| n == "file_access.rs" || n.to_string_lossy().starts_with("tests"))
            {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            // Inline test modules (which build their own fixtures) come last in each file. A
            // `#[cfg(test)]` on a `use` line or a `mod tests;` declaration doesn't start one.
            let code = text
                .match_indices("\n#[cfg(test)]\nmod ")
                .find(|(at, m)| text[at + m.len()..].lines().next().is_some_and(|l| l.trim_end().ends_with('{')))
                .map_or(text.as_str(), |(at, _)| &text[..at]);
            let lines: Vec<&str> = code.lines().collect();
            for (n, line) in lines.iter().enumerate() {
                let trimmed = line.trim_start();
                // A `use` line only names a helper; the call is checked where it is made.
                if trimmed.starts_with("//")
                    || trimmed.starts_with("use ")
                    || (trimmed.starts_with("pub") && trimmed.contains(" use "))
                    || !(trimmed.contains("std::fs")
                        || trimmed.contains("File::open")
                        || trimmed.contains("File::create")
                        || trimmed.contains("OpenOptions")
                        || trimmed.contains("read_input"))
                {
                    continue;
                }
                let start = (0..=n).rev().find(|&i| lines[i].trim_start().contains("fn ") && lines[i].trim_start().ends_with('{')).unwrap_or(0);
                let name = lines[start].split("fn ").nth(1).and_then(|r| r.split(['(', '<']).next()).unwrap_or("");
                if !RESOLVED_BY_CALLER.contains(&name) && !lines[start..=n].iter().any(|l| l.contains("resolve")) {
                    offenders.push(format!("{}:{}: in `{name}`: {}", path.display(), n + 1, trimmed));
                }
            }
        }
        assert!(offenders.is_empty(), "resolve the path with `self.resolve` first: {offenders:#?}");
    }
}
