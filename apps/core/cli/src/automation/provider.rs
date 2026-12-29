//! Resolve optional host executables before switching to a private working directory.
//! Never use a document's directory or a relative PATH entry to find a provider.
use std::{
    env,
    ffi::OsStr,
    path::{Path, PathBuf},
};

pub(super) fn tesseract() -> Option<PathBuf> {
    program("SKAF_TESSERACT", "tesseract")
}

pub(super) fn openssl() -> Result<PathBuf, String> {
    program("SKAF_OPENSSL", "openssl").ok_or_else(|| {
        "OpenSSL is unavailable. Set SKAF_OPENSSL to an absolute executable path.".to_owned()
    })
}

fn program(key: &str, name: &str) -> Option<PathBuf> {
    let selected = env::var_os(key);
    let search = env::var_os("PATH").unwrap_or_default();
    resolve(selected.as_deref(), &search, name)
}

fn resolve(selected: Option<&OsStr>, search: &OsStr, name: &str) -> Option<PathBuf> {
    if let Some(path) = selected {
        let path = Path::new(path);
        return (path.is_absolute() && executable(path)).then(|| path.to_owned());
    }
    let file = format!("{name}{}", env::consts::EXE_SUFFIX);
    env::split_paths(search)
        .filter(|path| path.is_absolute())
        .map(|directory| directory.join(&file))
        .find(|path| executable(path))
}

fn executable(path: &Path) -> bool {
    let Ok(metadata) = path.metadata() else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        path.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_overrides_do_not_fall_back_to_path() -> std::io::Result<()> {
        let file = env::current_exe()?;
        let dir = file
            .parent()
            .ok_or_else(|| std::io::Error::other("missing executable directory"))?;
        let search = env::join_paths([Path::new("."), dir]).map_err(std::io::Error::other)?;
        let name = file
            .file_stem()
            .and_then(OsStr::to_str)
            .ok_or_else(|| std::io::Error::other("missing name"))?;
        assert_eq!(resolve(None, &search, name).as_ref(), Some(&file));
        assert_eq!(
            resolve(Some(file.as_os_str()), OsStr::new(""), name).as_ref(),
            Some(&file)
        );
        assert!(resolve(Some(OsStr::new("relative")), &search, name).is_none());
        assert!(resolve(Some(dir.as_os_str()), &search, name).is_none());
        assert!(resolve(None, OsStr::new("."), name).is_none());
        Ok(())
    }
}
