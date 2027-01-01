//! Search roots for the PDF font picker. Font files are inspected separately.
use std::{
    collections::HashSet,
    ffi::OsString,
    fs::{self, File},
    io::Read,
    path::{Component, Path, PathBuf},
};

use quick_xml::{Reader, XmlVersion, escape::resolve_xml_entity, events::Event};

const MAX_CONFIG_DEPTH: usize = 8;
const MAX_CONFIG_FILES: usize = 512;
const MAX_CONFIG_BYTES: u64 = 1 << 20;
const MAX_DIRECTORY_ENTRIES: usize = 16_384;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ConfigDirective {
    Include,
    FontDirectory,
}

struct ConfigEntry {
    directive: ConfigDirective,
    prefix: Option<String>,
    value: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Platform {
    Mac,
    Windows,
    Unix,
    Haiku,
    Unsupported,
}

pub(super) fn installed() -> Vec<PathBuf> {
    let platform = if cfg!(any(
        target_arch = "wasm32",
        target_os = "android",
        target_os = "ios",
        target_os = "tvos",
        target_os = "watchos",
        target_os = "visionos"
    )) {
        Platform::Unsupported
    } else if cfg!(target_os = "macos") {
        Platform::Mac
    } else if cfg!(windows) {
        Platform::Windows
    } else if cfg!(target_os = "haiku") {
        Platform::Haiku
    } else if cfg!(unix) {
        Platform::Unix
    } else {
        Platform::Unsupported
    };
    let settings = Settings::new(platform, Path::new("/"), |key| std::env::var_os(key));
    settings.roots()
}

struct Settings<'a> {
    platform: Platform,
    system: &'a Path,
    home: Option<PathBuf>,
    windows: Option<PathBuf>,
    app_data: Option<PathBuf>,
    data_home: Option<PathBuf>,
    config_home: Option<PathBuf>,
    data_dirs: Option<OsString>,
    config_name: PathBuf,
    config_path: Option<OsString>,
}

impl<'a> Settings<'a> {
    fn new(platform: Platform, system: &'a Path, env: impl Fn(&str) -> Option<OsString>) -> Self {
        let lookup = |key| env(key).filter(|value| !value.is_empty());
        let location = |key| lookup(key).map(PathBuf::from);
        let mut home = location("HOME");
        if platform == Platform::Windows {
            home = location("USERPROFILE").or(home);
        }
        let xdg_dir = |key, fallback| location(key).filter(|p| p.is_absolute()).or_else(|| home.as_ref().map(|p| p.join(fallback)));
        Self {
            platform,
            system,
            windows: location("WINDIR"),
            app_data: location("LOCALAPPDATA"),
            data_home: xdg_dir("XDG_DATA_HOME", ".local/share"),
            config_home: xdg_dir("XDG_CONFIG_HOME", ".config"),
            data_dirs: lookup("XDG_DATA_DIRS"),
            config_name: location("FONTCONFIG_FILE").unwrap_or_else(|| PathBuf::from("fonts.conf")),
            config_path: lookup("FONTCONFIG_PATH"),
            home,
        }
    }

    fn roots(&self) -> Vec<PathBuf> {
        let mut roots = Vec::new();
        let mut extend_system = |paths: &[&str]| roots.extend(paths.iter().map(|subdir| self.system.join(subdir)));
        match self.platform {
            Platform::Unsupported => return roots,
            Platform::Windows => {
                roots.push(self.windows.as_deref().unwrap_or_else(|| Path::new(r"C:\Windows")).join("Fonts"));
                roots.extend(self.app_data.as_ref().map(|dir| dir.join("Microsoft").join("Windows").join("Fonts")));
            }
            Platform::Mac => {
                extend_system(&["System/Library/Fonts", "Library/Fonts", "Network/Library/Fonts"]);
                roots.extend(self.home.as_ref().map(|dir| dir.join("Library/Fonts")));
                roots.push(self.system.join("System/Library/Assets"));
                for dir in ["System/Library/AssetsV2", "System/Library/AssetsV2/PreinstalledAssetsV2/InstallWithOs"] {
                    let mut catalogues: Vec<_> = fs::read_dir(self.system.join(dir))
                        .into_iter()
                        .flatten()
                        .filter_map(Result::ok)
                        .filter(|entry| entry.file_name().as_encoded_bytes().starts_with(b"com_apple_MobileAsset_Font"))
                        .map(|entry| entry.path())
                        .collect();
                    catalogues.sort_unstable();
                    roots.extend(catalogues);
                }
            }
            Platform::Haiku => {
                extend_system(&["boot/system/data/fonts", "boot/system/non-packaged/data/fonts"]);
                if let Some(home) = &self.home {
                    roots.push(home.join("config/data/fonts"));
                    roots.push(home.join("config/non-packaged/data/fonts"));
                }
            }
            Platform::Unix => {
                extend_system(&["usr/share/fonts", "usr/local/share/fonts", "run/host/fonts", "run/host/local-fonts", "run/host/user-fonts"]);
                if let Some(home) = &self.home {
                    roots.extend([home.join(".local/share/fonts"), home.join(".fonts")]);
                }
                roots.extend(self.data_home.as_ref().map(|dir| dir.join("fonts")));
                if let Some(dirs) = &self.data_dirs {
                    roots.extend(std::env::split_paths(dirs).filter(|dir| dir.is_absolute()).map(|dir| rooted(self.system, &dir).join("fonts")));
                }
                ConfigWalk::new(self, &mut roots).load();
            }
        }
        unique_roots(&mut roots, self.platform == Platform::Windows);
        roots
    }
}

fn rooted(root: &Path, absolute: &Path) -> PathBuf {
    let mut components = Vec::new();
    for component in absolute.components() {
        match component {
            Component::Normal(part) => components.push(part),
            Component::ParentDir => {
                components.pop();
            }
            _ => {}
        }
    }
    root.join(components.into_iter().collect::<PathBuf>())
}

fn identity(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

fn unique_roots(paths: &mut Vec<PathBuf>, ignore_case: bool) {
    let mut found = HashSet::with_capacity(paths.len());
    paths.retain(|path| {
        let key = identity(path);
        if ignore_case { found.insert(PathBuf::from(key.to_string_lossy().to_lowercase())) } else { found.insert(key) }
    });
}

struct ConfigWalk<'a, 'system> {
    settings: &'a Settings<'system>,
    roots: &'a mut Vec<PathBuf>,
    files: HashSet<PathBuf>,
    directories: HashSet<PathBuf>,
    directory_budget: usize,
}

impl<'a, 'system> ConfigWalk<'a, 'system> {
    fn new(settings: &'a Settings<'system>, roots: &'a mut Vec<PathBuf>) -> Self {
        Self { settings, roots, files: HashSet::new(), directories: HashSet::new(), directory_budget: MAX_DIRECTORY_ENTRIES }
    }

    fn load(mut self) {
        let system = self.settings.system;
        self.load_primary(system);
        if let Some(user) = &self.settings.config_home {
            let user = user.join("fontconfig");
            self.walk(user.join("fonts.conf"), system, 0, false);
            self.walk(user.join("conf.d"), system, 0, true);
        }
        if system.join(".flatpak-info").exists() {
            let host = system.join("run/host");
            self.walk(host.join("font-dirs.xml"), system, 0, false);
            self.walk(host.join("etc/fonts/fonts.conf"), &host, 0, false);
        }
    }

    fn load_primary(&mut self, system: &Path) {
        let name = &self.settings.config_name;
        if name.is_absolute() {
            self.walk(name.clone(), system, 0, false);
            return;
        }
        let mut search = self.settings.config_path.iter().flat_map(std::env::split_paths).peekable();
        while let Some(dir) = search.next() {
            let dir = if dir.as_os_str().is_empty() {
                if search.peek().is_none() {
                    continue;
                }
                PathBuf::from("/")
            } else {
                dir
            };
            if self.try_file(&dir.join(name), system, 0) {
                return;
            }
        }
        for fallback in ["etc/fonts", "usr/local/etc/fonts"] {
            if self.try_file(&system.join(fallback).join(name), system, 0) {
                break;
            }
        }
    }

    fn walk(&mut self, path: PathBuf, root: &Path, depth: usize, allow_folder: bool) {
        if depth > MAX_CONFIG_DEPTH || self.files.len() >= MAX_CONFIG_FILES {
            return;
        }
        if allow_folder && path.is_dir() {
            if self.directory_budget == 0 || !self.directories.insert(identity(&path)) {
                return;
            }
            let Ok(entries) = fs::read_dir(path) else { return };
            let mut configs = Vec::new();
            for entry in entries.take(self.directory_budget) {
                self.directory_budget -= 1;
                let Ok(entry) = entry else { continue };
                let name = entry.file_name();
                let name = name.as_encoded_bytes();
                if name.first().is_some_and(u8::is_ascii_digit) && name.ends_with(b".conf") {
                    configs.push(entry.path());
                }
            }
            configs.sort_unstable();
            for config in configs {
                if self.files.len() >= MAX_CONFIG_FILES {
                    break;
                }
                self.try_file(&config, root, depth);
            }
        } else {
            self.try_file(&path, root, depth);
        }
    }

    /// Select the first readable configuration, even if it cannot be parsed.
    fn try_file(&mut self, path: &Path, root: &Path, depth: usize) -> bool {
        if self.files.len() >= MAX_CONFIG_FILES || !path.is_file() {
            return false;
        }
        let Ok(file) = File::open(path) else { return false };
        if !self.files.insert(identity(path)) {
            return true;
        }
        if file.metadata().is_ok_and(|info| info.is_file() && info.len() <= MAX_CONFIG_BYTES) {
            let mut content = String::new();
            if file.take(MAX_CONFIG_BYTES + 1).read_to_string(&mut content).is_ok() && content.len() as u64 <= MAX_CONFIG_BYTES {
                self.parse(&content, path.parent().unwrap_or_else(|| Path::new("")), root, depth);
            }
        }
        true
    }

    fn parse(&mut self, source: &str, base: &Path, root: &Path, depth: usize) {
        let mut xml = Reader::from_str(source);
        let mut current: Option<ConfigEntry> = None;
        while let Ok(event) = xml.read_event() {
            match event {
                Event::Start(tag) => {
                    let directive = match tag.name().as_ref() {
                        "include" if current.is_none() => Some(ConfigDirective::Include),
                        "dir" | "remap-dir" if current.is_none() => Some(ConfigDirective::FontDirectory),
                        _ => None,
                    };
                    current = directive.map(|directive| {
                        let prefix = tag
                            .attributes()
                            .flatten()
                            .find(|a| a.key.as_ref() == "prefix")
                            .and_then(|a| a.normalized_value(XmlVersion::Implicit1_0).ok().map(|v| v.into_owned()));
                        ConfigEntry { directive, prefix, value: String::new() }
                    });
                }
                Event::Empty(_) => current = None,
                Event::End(_) => {
                    if let Some(entry) = current.take()
                        && let Some(path) = self.resolve(&entry, base, root)
                    {
                        match entry.directive {
                            ConfigDirective::Include => self.walk(path, root, depth + 1, true),
                            ConfigDirective::FontDirectory => self.roots.push(path),
                        }
                    }
                }
                Event::Text(text) => {
                    if let Some(entry) = &mut current {
                        entry.value.push_str(&text.xml10_content());
                    }
                }
                Event::CData(text) => {
                    if let Some(entry) = &mut current {
                        entry.value.push_str(&text.xml10_content());
                    }
                }
                Event::GeneralRef(entity) => {
                    if let Some(entry) = &mut current {
                        if let Ok(Some(character)) = entity.resolve_char_ref() {
                            entry.value.push(character);
                        } else if let Some(predefined) = resolve_xml_entity(entity.as_ref()) {
                            entry.value.push_str(predefined);
                        } else {
                            current = None;
                        }
                    }
                }
                Event::Eof => break,
                _ => {}
            }
        }
    }

    fn resolve(&self, entry: &ConfigEntry, base: &Path, root: &Path) -> Option<PathBuf> {
        let text = entry.value.trim();
        if text.is_empty() {
            return None;
        }
        let settings = self.settings;
        if let Some(suffix) = text.strip_prefix('~') {
            return Some(settings.home.as_ref()?.join(suffix.trim_start_matches('/')));
        }
        let path = Path::new(text);
        if path.is_absolute() {
            return Some(rooted(root, path));
        }
        let anchor = match entry.prefix.as_deref() {
            Some("xdg") if entry.directive == ConfigDirective::Include => settings.config_home.clone()?,
            Some("xdg") => settings.data_home.clone()?,
            Some("cwd" | "default") => std::env::current_dir().ok()?,
            _ => return Some(base.join(path)),
        };
        Some(anchor.join(path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(root: &Path, name: &str, source: &str) {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, source).unwrap();
    }

    #[test]
    fn native_directory_conventions_and_downloaded_mac_fonts() {
        let sandbox = tempfile::tempdir().unwrap();
        let system = sandbox.path();
        for catalogue in [
            "System/Library/AssetsV2/com_apple_MobileAsset_Font_Z",
            "System/Library/AssetsV2/com_apple_MobileAsset_Font_A",
            "System/Library/AssetsV2/PreinstalledAssetsV2/InstallWithOs/com_apple_MobileAsset_Font_C",
            "System/Library/AssetsV2/com_apple_MobileAsset_Dictionary",
        ] {
            fs::create_dir_all(system.join(catalogue)).unwrap();
        }
        let env = |key: &str| {
            let path = match key {
                "HOME" => "me",
                "WINDIR" => "Windows",
                "LOCALAPPDATA" => "app-data",
                _ => return None,
            };
            Some(system.join(path).into_os_string())
        };
        let expected = |paths: &[&str]| paths.iter().map(|path| system.join(path)).collect::<Vec<_>>();
        assert_eq!(
            Settings::new(Platform::Mac, system, env).roots(),
            expected(&[
                "System/Library/Fonts",
                "Library/Fonts",
                "Network/Library/Fonts",
                "me/Library/Fonts",
                "System/Library/Assets",
                "System/Library/AssetsV2/com_apple_MobileAsset_Font_A",
                "System/Library/AssetsV2/com_apple_MobileAsset_Font_Z",
                "System/Library/AssetsV2/PreinstalledAssetsV2/InstallWithOs/com_apple_MobileAsset_Font_C",
            ])
        );
        assert_eq!(Settings::new(Platform::Windows, system, env).roots(), expected(&["Windows/Fonts", "app-data/Microsoft/Windows/Fonts"]));
        assert_eq!(
            Settings::new(Platform::Haiku, system, env).roots(),
            expected(&["boot/system/data/fonts", "boot/system/non-packaged/data/fonts", "me/config/data/fonts", "me/config/non-packaged/data/fonts"])
        );
        assert!(Settings::new(Platform::Unsupported, system, env).roots().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn linux_search_honors_custom_xdg_and_flatpak_configuration_in_order() {
        let sandbox = tempfile::tempdir().unwrap();
        let system = sandbox.path();
        let env = |key: &str| match key {
            "HOME" => Some(system.join("home").into_os_string()),
            "XDG_DATA_HOME" => Some(system.join("data").into_os_string()),
            "XDG_CONFIG_HOME" => Some(system.join("settings").into_os_string()),
            "XDG_DATA_DIRS" => Some("ignore:/shared/assets:/usr/share".into()),
            "FONTCONFIG_PATH" => Some(std::env::join_paths([system.join("empty"), system.join("overrides")]).unwrap()),
            "FONTCONFIG_FILE" => Some("desktop.conf".into()),
            _ => None,
        };
        fixture(
            system,
            "overrides/desktop.conf",
            r#"<!DOCTYPE fontconfig SYSTEM "urn:local:fontconfig"><fontconfig>
            <dir>/fonts/boat&amp;anchor</dir>
            <include prefix="xdg">library.conf</include>
            <include>snippets</include>
            <dir prefix="xdg">extra-fonts</dir>
            </fontconfig>"#,
        );
        fixture(system, "settings/library.conf", r#"<fontconfig><dir>custom</dir><dir>~/personal</dir></fontconfig>"#);
        fixture(system, "overrides/snippets/90-end.conf", r#"<fontconfig><dir>/fonts/final</dir></fontconfig>"#);
        fixture(system, "overrides/snippets/02-begin.conf", r#"<fontconfig><dir>/fonts/first</dir></fontconfig>"#);
        fixture(system, "overrides/snippets/ignore.conf", r#"<fontconfig><dir>/bad</dir></fontconfig>"#);
        fixture(system, "settings/fontconfig/fonts.conf", r#"<fontconfig><dir>/fonts/user</dir></fontconfig>"#);
        fixture(system, ".flatpak-info", "[Instance]");
        fixture(system, "run/host/font-dirs.xml", r#"<fontconfig><remap-dir as-path="/original">/run/host/fonts</remap-dir></fontconfig>"#);
        fixture(system, "run/host/etc/fonts/fonts.conf", r#"<fontconfig><dir>/usr/share/vendor</dir></fontconfig>"#);
        let roots = Settings::new(Platform::Unix, system, env).roots();
        assert_eq!(
            roots,
            [
                "usr/share/fonts",
                "usr/local/share/fonts",
                "run/host/fonts",
                "run/host/local-fonts",
                "run/host/user-fonts",
                "home/.local/share/fonts",
                "home/.fonts",
                "data/fonts",
                "shared/assets/fonts",
                "fonts/boat&anchor",
                "settings/custom",
                "home/personal",
                "fonts/first",
                "fonts/final",
                "data/extra-fonts",
                "fonts/user",
                "run/host/usr/share/vendor",
            ]
            .map(|path| system.join(path))
        );
    }

    #[cfg(unix)]
    #[test]
    fn aliases_cycles_and_oversized_configs_do_not_add_roots() {
        use std::os::unix::fs::symlink;
        let sandbox = tempfile::tempdir().unwrap();
        let system = sandbox.path();
        fixture(
            system,
            "etc/fonts/fonts.conf",
            r#"<fontconfig>
            <!-- <dir>/bad-comment</dir> -->
            <include>same.conf</include><include>oversize.conf</include>
            <dir>/first</dir><dir>/linked-fonts</dir>
            <dir>/unknown-&unsupported;</dir>
            <dir>/fraction-&#xBC;</dir>
            </fontconfig>"#,
        );
        symlink("fonts.conf", system.join("etc/fonts/same.conf")).unwrap();
        fs::create_dir(system.join("first")).unwrap();
        symlink("first", system.join("linked-fonts")).unwrap();
        let oversized = system.join("etc/fonts/oversize.conf");
        fs::write(&oversized, "<fontconfig><dir>/oversize</dir></fontconfig>").unwrap();
        File::options().write(true).open(oversized).unwrap().set_len(MAX_CONFIG_BYTES + 1).unwrap();

        let roots = Settings::new(Platform::Unix, system, |_| None).roots();
        assert_eq!(&roots[5..], [system.join("first"), system.join("fraction-¼")]);
    }

    #[cfg(unix)]
    #[test]
    fn selecting_a_missing_absolute_config_skips_the_system_default() {
        let sandbox = tempfile::tempdir().unwrap();
        let system = sandbox.path();
        fixture(system, "etc/fonts/fonts.conf", "<fontconfig><dir>/default</dir></fontconfig>");
        let environment = |key: &str| (key == "FONTCONFIG_FILE").then(|| system.join("fonts-for-this-app.conf").into_os_string());
        let roots = Settings::new(Platform::Unix, system, environment).roots();
        assert!(!roots.contains(&system.join("default")));
    }
}
