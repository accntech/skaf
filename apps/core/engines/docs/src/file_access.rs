//! Automation capabilities for document commands.
//!
//! Path checks enforce the command policy. Native reads and publication use
//! the directory handles captured with the grant, even if the path is replaced.
use std::{
    cell::RefCell,
    ffi::OsStr,
    fs,
    io::{self, ErrorKind},
    path::{Component, Path, PathBuf},
    sync::{Arc, OnceLock},
};

#[derive(Debug, PartialEq, Eq, Copy, Clone)]
pub enum Access {
    Read,
    Write,
}

impl Access {
    fn label(self) -> &'static str {
        match self {
            Self::Write => "write",
            Self::Read => "read",
        }
    }
}

#[derive(Debug)]
struct Directory {
    physical: PathBuf,
    #[cfg(not(target_arch = "wasm32"))]
    root: confined_files::Root,
    #[cfg(windows)]
    display: PathBuf,
}

impl Directory {
    fn require(path: &Path, kind: Access) -> Result<Self, String> {
        let describe = |err: io::Error| format!("cannot open the automation {} root `{}`: {err}", kind.label(), path.display());
        let physical = path.canonicalize().map_err(describe)?;
        if !fs::metadata(&physical).map_err(describe)?.is_dir() {
            return Err(describe(ErrorKind::NotADirectory.into()));
        }
        #[cfg(windows)]
        let display = {
            let full = physical.to_string_lossy();
            match full.strip_prefix(r"\\?\") {
                Some(name) => match name.strip_prefix(r"UNC\") {
                    Some(remote) => PathBuf::from(format!(r"\\{remote}")),
                    None => PathBuf::from(name),
                },
                None => physical.clone(),
            }
        };
        Ok(Self {
            #[cfg(not(target_arch = "wasm32"))]
            root: confined_files::Root::open(&physical)?,
            physical,
            #[cfg(windows)]
            display,
        })
    }

    fn visible(&self) -> &Path {
        #[cfg(windows)]
        {
            &self.display
        }
        #[cfg(not(windows))]
        {
            &self.physical
        }
    }
}

#[derive(Debug, Default)]
pub struct AutomationRoots {
    source: Option<Directory>,
    destination: Option<Directory>,
}

impl AutomationRoots {
    pub fn new(read: Option<&Path>, write: Option<&Path>) -> Result<Option<Arc<Self>>, String> {
        let make = |path: Option<&Path>, access| path.map(|p| Directory::require(p, access)).transpose();
        match (read, write) {
            (None, None) => Ok(None),
            _ => Ok(Some(Arc::new(Self { source: make(read, Access::Read)?, destination: make(write, Access::Write)? }))),
        }
    }

    /// Deny both capabilities, including when root initialization failed.
    pub fn none() -> Arc<Self> {
        // Grants belong to the requesting scope, including a deny-all scope.
        Arc::default()
    }
    pub fn read_root(&self) -> Option<&Path> {
        self.source.as_ref().map(Directory::visible)
    }
    pub fn write_root(&self) -> Option<&Path> {
        self.destination.as_ref().map(Directory::visible)
    }

    pub fn check(&self, path: &str, access: Access) -> Result<(), String> {
        self.resolve(path, access).map(drop)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn binding(&self, path: &Path, access: Access) -> Result<(&confined_files::Root, PathBuf), String> {
        let raw = path.to_str().ok_or("automation path rejected: invalid filename encoding")?;
        let (base, target) = self.resolve(raw, access)?;
        let relative = target.strip_prefix(&base.physical).map_err(|_| "automation path rejected: outside root")?;
        Ok((&base.root, if relative.as_os_str().is_empty() { PathBuf::from(".") } else { relative.to_owned() }))
    }

    fn resolve(&self, path: &str, access: Access) -> Result<(&Directory, PathBuf), String> {
        let kind = access.label();
        let grant = match access {
            Access::Write => &self.destination,
            Access::Read => &self.source,
        };
        let base = grant.as_ref().ok_or_else(|| format!("automation filesystem access is not granted: {kind} authority is absent: {path}"))?;
        let absolute = absolute_name(path)?;
        let target = physical_path(&absolute, path)?;
        if target.starts_with(&base.physical)
            && (access == Access::Read || publication_path(&absolute, path, |p| p.canonicalize())?.starts_with(&base.physical))
        {
            return Ok((base, target));
        }
        Err(format!("automation path rejected: outside the {kind} root {}: {path}", base.visible().display()))
    }
}

type Grants = Arc<AutomationRoots>;
static DEFAULT: OnceLock<Grants> = OnceLock::new();

#[derive(Default)]
enum Override {
    #[default]
    Inherit,
    Local(Option<Grants>),
}

thread_local! {
    static ACTIVE: RefCell<Override> = const { RefCell::new(Override::Inherit) };
}

pub fn confine_process(roots: Grants) -> bool {
    // Only the thread whose initializer runs installs a process policy.
    let mut installed = false;
    DEFAULT.get_or_init(|| {
        installed = true;
        roots
    });
    installed
}

fn scoped<T>(rules: Option<Grants>, run: impl FnOnce() -> T) -> T {
    struct Guard<'a>(&'a RefCell<Override>, Override);
    impl Drop for Guard<'_> {
        fn drop(&mut self) {
            self.0.replace(std::mem::take(&mut self.1));
        }
    }
    ACTIVE.with(|cell| {
        let _guard = Guard(cell, cell.replace(Override::Local(rules)));
        run()
    })
}

pub fn confine<T>(roots: Option<&Grants>, run: impl FnOnce() -> T) -> T {
    if let Some(selected) = roots { scoped(Some(Arc::clone(selected)), run) } else { run() }
}
pub fn unconfined<T>(run: impl FnOnce() -> T) -> T {
    scoped(None, run)
}

fn consult<T>(read: impl FnOnce(Option<&Grants>) -> T) -> T {
    ACTIVE.with_borrow(|scope| {
        read(match scope {
            Override::Local(value) => value.as_ref(),
            Override::Inherit => DEFAULT.get(),
        })
    })
}
pub fn current() -> Option<Grants> {
    consult(|value| value.cloned())
}

fn authorize(name: &str, access: Access) -> Result<(), String> {
    consult(|rules| match rules {
        None => Ok(()),
        Some(grant) => grant.check(name, access),
    })
}

pub fn check_read(path: &str) -> Result<(), String> {
    authorize(path, Access::Read)
}
pub fn check_write(path: &str) -> Result<(), String> {
    authorize(path, Access::Write)
}

fn invalid(name: &str, error: io::Error) -> String {
    format!("automation path rejected: cannot resolve {name}: {error}")
}

fn absolute_name(name: &str) -> Result<PathBuf, String> {
    if name.is_empty() {
        return Err("Cannot authorize this operation because the path is empty".into());
    }
    if cfg!(windows)
        && Path::new(name).components().any(|part| match part {
            Component::Normal(word) => {
                let name = word.to_string_lossy();
                is_device_name(&name) || name.contains(':') || name.ends_with([' ', '.'])
            }
            _ => false,
        })
    {
        return Err(format!("automation path rejected: reserved device names are not allowed: {name}"));
    }
    std::path::absolute(name).map_err(|e| invalid(name, e))
}

/// Resolve the longest existing prefix, keeping the missing suffix borrowed.
/// Never turn permission failures or dangling links into new file names.
fn physical_path(absolute: &Path, raw: &str) -> Result<PathBuf, String> {
    for candidate in absolute.ancestors() {
        match candidate.canonicalize() {
            Ok(mut result) => {
                if candidate != absolute {
                    let suffix = absolute.strip_prefix(candidate).map_err(|_| invalid(raw, ErrorKind::InvalidInput.into()))?;
                    result.push(suffix);
                }
                return Ok(result);
            }
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(invalid(raw, e)),
            Err(e) => match candidate.symlink_metadata() {
                Ok(meta) if meta.is_symlink() => return Err(format!("automation path rejected: a link that leads nowhere: {raw}")),
                Ok(_) => return Err(invalid(raw, e)),
                Err(failure) if failure.kind() != ErrorKind::NotFound => return Err(invalid(raw, failure)),
                Err(_) => {}
            },
        }
        if candidate.file_name().is_none() {
            return Err(match candidate.components().next_back() {
                Some(Component::ParentDir) => format!("automation path rejected: parent traversal below a folder that doesn't exist: {raw}"),
                _ => invalid(raw, ErrorKind::NotFound.into()),
            });
        }
    }
    Err(invalid(raw, ErrorKind::NotFound.into()))
}

fn publication_path(absolute: &Path, raw: &str, normalize: impl FnOnce(&Path) -> io::Result<PathBuf>) -> Result<PathBuf, String> {
    let Some((parent, leaf)) = absolute.parent().zip(absolute.file_name()) else {
        return Err(format!("automation path rejected: not a file name: {raw}"));
    };
    let directory = physical_path(parent, raw)?;
    let local = directory.join(leaf);
    // Canonical spelling is useful for short names and normalized Unicode.
    // A symlink has to be checked under its own name, even when its target exists.
    if let Ok(info) = local.symlink_metadata()
        && !info.is_symlink()
        && let Ok(actual) = normalize(&local)
        && verified_alias(&directory, leaf, &info, &actual, cfg!(any(unix, windows)))
    {
        return Ok(actual);
    }
    Ok(local)
}

fn verified_alias(folder: &Path, name: &OsStr, before: &fs::Metadata, alias: &Path, has_ids: bool) -> bool {
    if alias.parent() != Some(folder) {
        return false;
    }
    let Ok(after) = alias.symlink_metadata() else { return false };
    if before.is_symlink() || after.is_symlink() {
        return false;
    }
    if !has_ids && !alias.file_name().is_some_and(|v| v.to_string_lossy().to_lowercase() == name.to_string_lossy().to_lowercase()) {
        return false;
    }
    #[cfg(unix)]
    {
        unix_key(before) == unix_key(&after)
    }
    #[cfg(windows)]
    {
        matches!((win_key(&folder.join(name),false),win_key(alias,false)),(Ok(a),Ok(b)) if a==b)
    }
    #[cfg(not(any(unix, windows)))]
    {
        true
    }
}

#[cfg(unix)]
fn unix_key(meta: &fs::Metadata) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt as _;
    (meta.dev(), meta.ino())
}

#[cfg(windows)]
fn win_key(path: &Path, follow: bool) -> io::Result<(u64, u64)> {
    use std::os::windows::fs::OpenOptionsExt;
    let flags = if follow { 0x0200_0000 } else { 0x0220_0000 };
    let handle = fs::File::options().custom_flags(flags).access_mode(0).open(path)?;
    let stat = winapi_util::file::information(winapi_util::HandleRef::from_file(&handle))?;
    Ok((stat.volume_serial_number(), stat.file_index()))
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn file_identity(path: &Path) -> io::Result<(u64, u64)> {
    #[cfg(windows)]
    {
        win_key(path, true)
    }
    #[cfg(unix)]
    {
        Ok(unix_key(&path.metadata()?))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        Err(ErrorKind::Unsupported.into())
    }
}

fn is_device_name(component: &str) -> bool {
    let stem = component.split([':', '.']).next().unwrap_or_default().trim_end_matches(' ');
    if ["nul", "aux", "con", "clock$", "prn", "conout$", "conin$"].iter().any(|id| stem.eq_ignore_ascii_case(id)) {
        return true;
    }
    stem.split_at_checked(3).is_some_and(|(group, n)| {
        (group.eq_ignore_ascii_case("com") || group.eq_ignore_ascii_case("lpt"))
            && (matches!(n, "¹" | "²" | "³") || matches!(n.as_bytes(), [b'1'..=b'9']))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(p: &Path) -> &str {
        p.to_str().unwrap()
    }

    #[cfg(not(target_arch = "wasm32"))]
    mod disk {
        use super::*;
        struct Area {
            scratch: tempfile::TempDir,
            rules: Grants,
        }
        impl Area {
            fn setup() -> Self {
                let scratch = tempfile::tempdir().unwrap();
                let root = scratch.path();
                for dir in ["source/book", "source1", "publish", "other"] {
                    fs::create_dir_all(root.join(dir)).unwrap();
                }
                for file in ["source/a", "publish/a", "other/a", "source1/a"] {
                    fs::write(root.join(file), file).unwrap();
                }
                let rules = AutomationRoots::new(Some(&root.join("source")), Some(&root.join("publish"))).unwrap().unwrap();
                Self { scratch, rules }
            }
            fn at(&self, name: &str) -> PathBuf {
                self.scratch.path().join(name)
            }
            fn ask(&self, op: Access, name: &str) -> Result<(), String> {
                self.rules.check(text(&self.at(name)), op)
            }
        }

        #[test]
        fn authorize_existing_and_planned_entries_by_component() {
            let area = Area::setup();
            for (op, allowed, denied) in [
                (
                    Access::Read,
                    ["source", "source/a", "source/book/../a", "source/book/new"],
                    ["source1/a", "source1/future", "publish/a", "source/../other/a"],
                ),
                (
                    Access::Write,
                    ["publish", "publish/a", "publish/nested/new/a", "publish/./new"],
                    ["source/a", "other/a", "publish/../source/a", "publish/new/../../other/a"],
                ),
            ] {
                for name in allowed {
                    assert_eq!(area.ask(op, name), Ok(()), "{name}");
                }
                for name in denied {
                    assert!(area.ask(op, name).is_err(), "{name}");
                }
            }
            assert!(area.rules.check("", Access::Read).unwrap_err().contains("path is empty"));
            assert!(area.rules.check("relative.docx", Access::Write).is_err());
            assert!(area.ask(Access::Read, "source/a/child").is_err());
        }

        #[test]
        fn absent_permissions_are_distinct_from_inheritance() {
            let area = Area::setup();
            assert!(AutomationRoots::new(None, None).unwrap().is_none());
            for bad in [area.at("other/a"), area.at("absent"), PathBuf::new()] {
                for read in [true, false] {
                    let refused = AutomationRoots::new(read.then_some(bad.as_path()), (!read).then_some(bad.as_path())).unwrap_err();
                    assert!(refused.starts_with("cannot open the automation"));
                    if bad.is_file() {
                        assert!(refused.ends_with(&io::Error::from(ErrorKind::NotADirectory).to_string()));
                    }
                }
            }
            let dir = area.at("source");
            let read = AutomationRoots::new(Some(&dir), None).unwrap().unwrap();
            assert!(read.check(text(&dir), Access::Write).unwrap_err().contains("write authority is absent"));
            let write = AutomationRoots::new(None, Some(&dir)).unwrap().unwrap();
            assert!(write.check(text(&dir), Access::Read).unwrap_err().contains("read authority is absent"));
            assert!(AutomationRoots::none().check(text(&dir), Access::Read).is_err());
            assert!(read.write_root().is_none() && write.read_root().is_none());
            assert_eq!(write.write_root(), read.read_root());
        }

        #[cfg(any(unix, windows))]
        fn link(target: &Path, entry: &Path) -> io::Result<()> {
            #[cfg(unix)]
            {
                std::os::unix::fs::symlink(target, entry)
            }
            #[cfg(windows)]
            {
                if target.is_dir() { std::os::windows::fs::symlink_dir(target, entry) } else { std::os::windows::fs::symlink_file(target, entry) }
            }
        }
        #[cfg(any(unix, windows))]
        #[test]
        fn check_target_and_publication_location_independently() {
            let a = Area::setup();
            if let Err(e) = link(&a.at("other/a"), &a.at("source/leak")) {
                if cfg!(windows) {
                    return;
                }
                panic!("symlink error {e}");
            }
            assert!(a.ask(Access::Read, "source/leak").is_err());
            for (target, entry) in [
                ("source", "alias"),
                ("source/book", "source/b"),
                ("other", "publish/escape"),
                ("other/absent", "publish/dangling"),
                ("publish/a", "other/in"),
                ("publish", "other/folder"),
                ("publish/a", "publish/link"),
            ] {
                link(&a.at(target), &a.at(entry)).unwrap();
            }
            assert!(a.ask(Access::Read, "source/b/next").is_ok());
            let through = AutomationRoots::new(Some(&a.at("alias")), None).unwrap().unwrap();
            assert!(through.check(text(&a.at("source/a")), Access::Read).is_ok());
            assert!(a.ask(Access::Write, "publish/dangling").unwrap_err().contains("link that leads nowhere"));
            for name in ["other/in", "publish/escape/nested/draft", "publish/dangling/more"] {
                assert!(a.ask(Access::Write, name).is_err());
            }
            for name in ["publish/link", "other/folder/new"] {
                assert!(a.ask(Access::Write, name).is_ok());
            }
            assert_eq!(file_identity(&a.at("publish/a")).unwrap(), file_identity(&a.at("publish/link")).unwrap());
        }

        #[test]
        fn alias_requires_identity_and_parent_even_for_hard_links() {
            let a = Area::setup();
            let src = a.at("source/a").canonicalize().unwrap();
            let dest = a.at("publish/a").canonicalize().unwrap();
            let again = |other: &Path| publication_path(&src, text(&src), |_| Ok(other.to_owned())).unwrap();
            assert_eq!(again(&src), src);
            assert_eq!(again(&dest), src);
            let hard = dest.with_file_name("same-data");
            fs::hard_link(&src, &hard).unwrap();
            assert_eq!(again(&hard), src);
            let parent = src.parent().unwrap();
            let letter = parent.join("über");
            fs::create_dir(&letter).unwrap();
            let canon = letter.canonicalize().unwrap();
            let info = canon.symlink_metadata().unwrap();
            let uppercase = canon.file_name().unwrap().to_string_lossy().to_uppercase();
            assert!(verified_alias(parent, OsStr::new(&uppercase), &info, &canon, false));
            assert!(!verified_alias(parent, OsStr::new("unrelated"), &info, &canon, false));
            #[cfg(unix)]
            for form in ["ÜBER", "u\u{308}ber"] {
                assert!(verified_alias(parent, OsStr::new(form), &info, &canon, true));
            }
            let lower = parent.join("k");
            let other = parent.join("K");
            fs::create_dir(&lower).unwrap();
            if fs::create_dir(&other).is_ok() {
                assert_ne!(publication_path(&other, text(&other), |_| lower.canonicalize()).unwrap(), lower);
            }
        }

        #[cfg(any(unix, windows))]
        #[test]
        fn entry_swapped_between_metadata_and_normalization() {
            let a = Area::setup();
            let root = a.at("publish").canonicalize().unwrap();
            let parent = root.parent().unwrap();
            let path = parent.join("PUBLISH");
            if fs::create_dir(&path).is_err() {
                return;
            }
            let info = path.symlink_metadata().unwrap();
            fs::remove_dir(&path).unwrap();
            if link(&root, &path).is_ok() {
                assert!(!verified_alias(parent, OsStr::new("PUBLISH"), &info, &root, true))
            }
        }

        #[cfg(windows)]
        #[test]
        fn windows_uses_disk_spelling_and_filters_devices() {
            use std::os::windows::process::CommandExt;
            let area = Area::setup();
            for name in ["SOURCE/A", "Source/bOOk/New"] {
                assert!(area.ask(Access::Read, name).is_ok());
            }
            for name in ["PUBLISH", "PUBLISH/future", "publish/console.ini"] {
                assert!(area.ask(Access::Write, name).is_ok());
            }
            for name in ["publish/COM¹.txt", "publish/nul", "publish/com1.ini"] {
                assert!(area.ask(Access::Write, name).unwrap_err().contains("reserved device names"));
            }
            let dir = area.at("long path to documents");
            fs::create_dir(&dir).unwrap();
            let rules = AutomationRoots::new(None, Some(&dir)).unwrap().unwrap();
            let output = std::process::Command::new("cmd")
                .current_dir(area.scratch.path())
                .raw_arg(r#"/D /C for %G in ("long path to documents") do @echo %~sG"#)
                .output()
                .unwrap();
            let short = String::from_utf8_lossy(&output.stdout);
            if output.status.success() && !short.trim().is_empty() {
                assert!(rules.check(text(&area.at(short.trim())), Access::Write).is_ok());
            }
        }
        #[cfg(windows)]
        #[test]
        fn distinct_windows_case_sensitive_siblings() {
            let disk = tempfile::tempdir().unwrap();
            let status = std::process::Command::new("fsutil").args(["file", "setCaseSensitiveInfo"]).arg(disk.path()).arg("enable").output();
            if !status.is_ok_and(|s| s.status.success()) {
                assert!(std::env::var_os("CI").is_none());
                return;
            }
            let a = disk.path().join("book");
            let b = disk.path().join("BOOK");
            fs::create_dir(&a).unwrap();
            let rules = AutomationRoots::new(Some(&a), Some(&a)).unwrap().unwrap();
            assert!(rules.check(text(&b.join("new")), Access::Write).is_err());
            fs::create_dir(&b).unwrap();
            fs::write(b.join("data"), "test").unwrap();
            assert!(rules.check(text(&b.join("data")), Access::Read).is_err());
            let before = b.symlink_metadata().unwrap();
            fs::remove_file(b.join("data")).unwrap();
            fs::remove_dir(&b).unwrap();
            if link(&a, &b).is_ok() {
                assert!(!verified_alias(&disk.path().canonicalize().unwrap(), OsStr::new("BOOK"), &before, &a.canonicalize().unwrap(), true));
            }
        }
    }

    #[test]
    fn scope_is_local_even_during_unwinding() {
        let blocked = AutomationRoots::none();
        assert!(current().is_none());
        let fail = std::panic::catch_unwind(|| {
            confine(Some(&blocked), || {
                assert!(confine(None, || check_read("test")).is_err());
                assert!(unconfined(|| check_write("test")).is_ok());
                assert!(check_write("test").is_err());
                assert!(std::thread::spawn(|| current().is_none()).join().unwrap());
                panic!("unwind test");
            })
        });
        assert!(fail.is_err() && current().is_none());
        assert_eq!(Arc::strong_count(&blocked), 1);
    }

    #[test]
    fn component_spelling_and_reserved_names() {
        let base = Path::new("/one/A");
        for p in ["/one/a/b", "/ONE/A/b", "/one/AA"] {
            assert!(!Path::new(p).starts_with(base));
        }
        assert!(Path::new("/one/A/b").starts_with(base));
        assert!(!Path::new("/ink").starts_with("/inK"));
        #[cfg(windows)]
        assert!(Path::new(r"d:\one\A\b").starts_with(r"D:\one\A"));
        for word in ["aux", "con", "clock$", "conout$", "conin$", "PrN", "NUL ", "LPT9", "com1", "COM¹", "LpT²", "COM³"] {
            for suffix in ["", ".docx", ":x"] {
                assert!(is_device_name(&format!("{word}{suffix}")));
            }
        }
        for regular in ["a.docx", "com10", "COM0", "lpt", "console:x", "com¹0", "LPT¹x", "com⁴", "nul-x", "例文"] {
            assert!(!is_device_name(regular));
        }
    }

    #[test]
    fn commands_do_not_touch_the_file_system_themselves() {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut remaining = vec![base.clone()];
        let mut violations = Vec::new();
        let mut coverage = [false; 2];
        while let Some(dir) = remaining.pop() {
            for child in dir.read_dir().unwrap() {
                let entry = child.unwrap();
                let path = entry.path();
                let rel = path.strip_prefix(&base).unwrap();
                if path.file_name().is_some_and(|n| n.to_string_lossy().starts_with("tests"))
                    || rel.starts_with("io")
                    || ["file_access.rs", "io.rs", "recovery/desktop.rs", "recovery/desktop/disk.rs"].iter().any(|allowed| rel == Path::new(allowed))
                {
                    continue;
                }
                if entry.file_type().unwrap().is_dir() {
                    remaining.push(path);
                    continue;
                }
                if path.extension() != Some(OsStr::new("rs")) {
                    continue;
                }
                coverage[0] |= rel == Path::new("print.rs");
                coverage[1] |= rel == Path::new("cmd/file.rs");
                let contents = fs::read_to_string(&path).unwrap();
                let mut test_only = false;
                for (i, line) in contents.lines().enumerate() {
                    let src = line.trim();
                    if src.is_empty() || src.starts_with("//") {
                        continue;
                    }
                    if test_only && src.starts_with("mod ") && src.ends_with('{') {
                        break;
                    }
                    test_only = src == "#[cfg(test)]";
                    if ["std::fs", "File::create", "File::open", "OpenOptions"].iter().any(|key| src.contains(key)) {
                        violations.push((rel.to_owned(), i + 1));
                    }
                }
            }
        }
        assert_eq!(coverage, [true, true]);
        assert!(violations.is_empty(), "{violations:?}");
    }
}
