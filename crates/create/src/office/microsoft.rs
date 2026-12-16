//! Microsoft Office automation.

use std::fmt;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use super::CreateError;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as platform;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as platform;

#[cfg(target_os = "macos")]
pub(super) use macos::Batch;
#[cfg(windows)]
#[derive(Default)]
pub(super) struct Batch;

static AUTOMATION: Mutex<()> = Mutex::new(());

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Application {
    Word,
    Excel,
    PowerPoint,
}

impl Application {
    pub(super) fn for_extension(extension: &str) -> Option<Self> {
        match extension {
            "doc" | "docx" | "docm" | "dot" | "dotx" | "dotm" | "odt" | "ott" | "rtf" => Some(Self::Word),
            "xls" | "xlsx" | "xlsm" | "xlt" | "xltx" | "xltm" | "ods" | "ots" => Some(Self::Excel),
            "ppt" | "pptx" | "pptm" | "pot" | "potx" | "potm" | "pps" | "ppsx" | "ppsm" | "odp" | "otp" => Some(Self::PowerPoint),
            _ => None,
        }
    }
}

impl fmt::Display for Application {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

/// `None` means the application for this document is absent.
pub(super) fn convert(
    app: Application,
    extension: &str,
    name: &str,
    bytes: &[u8],
    timeout: Duration,
    batch: Option<&mut Batch>,
) -> Result<Option<Vec<u8>>, CreateError> {
    let _lock = AUTOMATION.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let error = |message| CreateError::Office(format!("{name}: Microsoft {app} {message}"));
    #[cfg(target_os = "macos")]
    return platform::convert(app, extension, bytes, timeout, &error, batch);
    #[cfg(windows)]
    {
        let _ = batch;
        platform::convert(app, extension, bytes, timeout, &error)
    }
}

fn log_message(path: &Path) -> String {
    fn read(path: &Path) -> std::io::Result<String> {
        const CAP: u64 = 8192;
        let mut file = File::open(path)?;
        file.seek(SeekFrom::Start(file.metadata()?.len().saturating_sub(CAP)))?;
        let mut bytes = Vec::new();
        file.take(CAP).read_to_end(&mut bytes)?;
        Ok(String::from_utf8_lossy(&bytes).trim().to_owned())
    }
    read(path).unwrap_or_default()
}

#[cfg(test)]
#[test]
fn every_office_extension_has_a_native_application() {
    for extension in super::OFFICE_EXTENSIONS {
        assert!(Application::for_extension(extension).is_some(), "{extension}");
    }
    assert_eq!(Application::for_extension("dotx"), Some(Application::Word));
    assert_eq!(Application::for_extension("xltm"), Some(Application::Excel));
    assert_eq!(Application::for_extension("ppsx"), Some(Application::PowerPoint));
}
