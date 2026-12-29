//! Keep profile I/O separate from input validation and history policy.
use super::Preferences;
use crate::document::write_file;
use anyhow::{Context, Result};
use std::{
    fs,
    path::{Path, PathBuf},
};

const PROFILE_DIRECTORY: &str = "skaf";
const PREFERENCES_FILE: &str = "preferences.json";

impl Preferences {
    pub fn set_comment_author(&mut self, name: &str) -> Result<()> {
        let name = Self::validate_author(name)?;
        let mut updated = self.clone();
        updated.comment_author = name.into();
        updated.persist()?;
        self.comment_author = updated.comment_author;
        Ok(())
    }

    #[cfg(not(test))]
    pub(crate) fn config_dir() -> Option<PathBuf> {
        dirs::config_dir()
    }

    #[cfg(test)]
    pub(crate) fn config_dir() -> Option<PathBuf> {
        // UI tests dispatch real commands. Keep their preferences off the user's profile.
        thread_local! {
            static DIR: tempfile::TempDir = tempfile::tempdir().unwrap();
        }
        Some(DIR.with(|dir| dir.path().to_path_buf()))
    }

    pub fn load() -> Self {
        let mut prefs = Self::profile_dir()
            .and_then(|dir| fs::read(dir.join(PREFERENCES_FILE)).ok())
            .and_then(|data| serde_json::from_slice::<Self>(&data).ok())
            .unwrap_or_default();
        prefs.panel_widths.normalize();
        prefs.prune_history();
        prefs
    }

    pub fn persist(&self) -> Result<()> {
        let path = Self::profile_dir()
            .context("No settings directory")?
            .join(PREFERENCES_FILE);
        fs::create_dir_all(path.parent().context("Invalid settings path")?)?;
        write_file(&path, &serde_json::to_vec_pretty(self)?, true)
    }

    fn profile_dir() -> Option<PathBuf> {
        Self::config_dir().map(|dir| dir.join(PROFILE_DIRECTORY))
    }

    pub(crate) fn load_custom_dictionary() -> Option<PathBuf> {
        let dir = Self::profile_dir()?;
        if let Err(error) = fs::create_dir_all(&dir) {
            eprintln!("Could not create the Skaf profile directory. {error}");
            return None;
        }
        let path = dir.join(skaf_docs::Session::USER_DICT_FILE);
        if let Err(error) = skaf_docs::load_custom_dictionary(&path) {
            eprintln!("Could not load the custom dictionary. {error}");
        }
        Some(path)
    }

    pub fn remember(&mut self, path: &Path) {
        if !self.remember_recent {
            return;
        }
        self.recent.retain(|p| p != path);
        self.recent.insert(0, path.into());
        self.prune_history();
        if let Err(error) = self.persist() {
            eprintln!("Could not update recent documents. {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_or_corrupt_profile_follows_system_but_legacy_dark_is_explicit() {
        let path = Preferences::profile_dir().unwrap().join(PREFERENCES_FILE);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let _ = fs::remove_file(&path);
        assert!(Preferences::load().follow_system);
        fs::write(&path, b"{").unwrap();
        assert!(Preferences::load().follow_system);
        fs::write(&path, br#"{"dark":true,"recent_limit":0}"#).unwrap();
        let saved = Preferences::load();
        assert!(saved.dark && !saved.follow_system);
        assert_eq!(saved.recent_limit, 1);
        assert_eq!(saved.saving.dpi, 144);
    }

    #[test]
    fn panel_widths_persist_and_invalid_sizes_are_clamped_on_load() {
        let mut prefs = Preferences::default();
        prefs.panel_widths.navigation = Some(272.);
        prefs.panel_widths.inspector = Some(318.);
        prefs.persist().unwrap();
        assert_eq!(Preferences::load().panel_widths, prefs.panel_widths);
        prefs.panel_widths.navigation = Some(-40.);
        prefs.panel_widths.inspector = Some(1_000.);
        prefs.persist().unwrap();
        let loaded = Preferences::load();
        assert_eq!(loaded.panel_widths.navigation, Some(160.));
        assert_eq!(loaded.panel_widths.inspector, Some(480.));
    }

    #[test]
    fn profile_persists_recent_order_and_only_valid_author_changes() {
        let mut prefs = Preferences {
            recent_limit: 2,
            ..Default::default()
        };
        for name in ["old", "a", "b", "a"] {
            prefs.remember(Path::new(name));
        }
        assert_eq!(
            Preferences::load().recent,
            [PathBuf::from("a"), PathBuf::from("b")]
        );
        assert_eq!(prefs.annotation_author(), "User");
        prefs.set_comment_author("  Ada  ").unwrap();
        assert!(prefs.set_comment_author("A\nB").is_err());
        assert_eq!(Preferences::load().annotation_author(), "Ada");
        assert_eq!(prefs.annotation_author(), "Ada");
        prefs.remember_recent = false;
        prefs.prune_history();
        prefs.remember(Path::new("private"));
        assert!(prefs.recent.is_empty());
    }
}
