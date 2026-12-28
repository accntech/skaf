//! Microsoft Office automation.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use super::{CreateError, OfficeKind};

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

/// Keep the external automation identifiers independent of Skaf editor names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Application {
    Word,
    Excel,
    PowerPoint,
}

impl From<OfficeKind> for Application {
    fn from(editor: OfficeKind) -> Self {
        match editor {
            OfficeKind::Docs => Self::Word,
            OfficeKind::Sheets => Self::Excel,
            OfficeKind::Slides => Self::PowerPoint,
        }
    }
}

impl std::fmt::Display for Application {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(self, f)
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

#[test]
fn native_application_names_match_the_automation_scripts() {
    for (editor, name) in [(OfficeKind::Docs, "Word"), (OfficeKind::Sheets, "Excel"), (OfficeKind::Slides, "PowerPoint")] {
        assert_eq!(Application::from(editor).to_string(), name);
    }
}
