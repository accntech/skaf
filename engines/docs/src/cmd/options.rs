//! Validate preference changes before applying them to the editing session.

use std::{
    ffi::OsString,
    path::{Component, Path, PathBuf},
};

use serde_json::{Value, json};
use skaf_docs_geom::{Region, Unit};
use skaf_docs_layout::display::FormattingMarks;

use crate::{CmdError, CmdResult, CommandSpec, Prefs, Session, p};

super::choice_parameter! {
    pub PANES, OPTION_PARAMS;
    "general", "display", "proofing", "save", "language", "accessibility", "advanced", "agents";
    r#"{"pane"?: ""#;
    r#"", "#,
    r#""author"?: string, "initials"?: string, "units"?: "inches|centimeters|millimeters|points|picas|auto", "region"?: string (such as pl-PL or auto), "#,
    r#""typingReplacesSelection"?: bool, "pasteAdjustsSpacing"?: bool, "insertKeyOvertype"?: bool, "overtype"?: bool, "#,
    r#""marks"?: {"tabs"?: bool, "spaces"?: bool, "paragraphs"?: bool, "hidden"?: bool}, "#,
    r#""checkSpelling"?: bool, "markGrammar"?: bool, "ignoreUppercase"?: bool, "ignoreNumbers"?: bool, "ignoreInternet"?: bool, "#,
    r#""dictionariesFolder"?: string (Hunspell dictionaries), "customDictionary"?: string (word list file), "#,
    r#""userTemplatesFolder"?: string (local), "defaultFileLocation"?: string (local fallback for Open and Save As), "#,
    r#""addWords"?: [string], "removeWords"?: [string]}. Use auto for the default file, folder, units or region. "#,
    "With settings, validates and applies them and returns the current preferences. With no settings, opens the specified pane.",
}
pub const MAX_INITIALS_CHARS: usize = 9;
pub const MAX_WORD_CHARS: usize = 64;
const PATH_LIMIT: usize = 4096;
const WORD_LIMIT: usize = 1000;

pub fn specs() -> Vec<CommandSpec> {
    let options = CommandSpec::new("file.options", "Editor preferences", "File", options).params(OPTION_PARAMS).pure();
    let overtype = CommandSpec::new("text.overtype", "Overtype", "File › Options › Advanced", |session, args| {
        let enabled = p::bool(args, "value").unwrap_or(!session.prefs.overtype);
        session.prefs.overtype = enabled;
        Ok(json!({"value": enabled}))
    })
    .params(r#"{"value"?: bool (invert the current state if omitted)}"#)
    .pure();
    vec![options, overtype]
}

fn supplied<'a>(request: &'a Value, key: &str) -> Option<&'a Value> {
    request.get(key).filter(|value| !value.is_null())
}

fn read<'a, T>(request: &'a Value, key: &str, parse: impl FnOnce(&'a Value) -> Result<T, CmdError>) -> Result<Option<T>, CmdError> {
    supplied(request, key).map(parse).transpose()
}

fn string<'a>(request: &'a Value, key: &str, description: &str) -> Result<Option<&'a str>, CmdError> {
    supplied(request, key).map(|value| value.as_str().ok_or_else(|| CmdError::Params(format!("`{key}` must be {description}")))).transpose()
}

fn boolean(request: &Value, key: &str) -> Result<Option<bool>, CmdError> {
    read(request, key, |value| value.as_bool().ok_or_else(|| CmdError::Params(format!("`{key}` must be true or false"))))
}

fn defaults(input: &str) -> bool {
    input.is_empty() || input.eq_ignore_ascii_case("auto")
}

fn words<'a>(request: &'a Value, key: &str) -> Result<Vec<&'a str>, CmdError> {
    read(request, key, |value| {
        let array = value.as_array().ok_or_else(|| CmdError::Params(format!("`{key}` must be a list of words")))?;
        if array.len() > WORD_LIMIT {
            return Err(CmdError::Params(format!("`{key}` takes at most {WORD_LIMIT} words")));
        }
        array
            .iter()
            .map(|item| {
                let word = item.as_str().ok_or_else(|| CmdError::Params(format!("`{key}` must be a list of words")))?.trim();
                let bad_character = word.chars().take(MAX_WORD_CHARS + 1).any(|ch| ch.is_whitespace() || ch.is_control());
                if word.is_empty() || word.chars().nth(MAX_WORD_CHARS).is_some() || bad_character {
                    return Err(CmdError::Params(format!("`{key}` entries must be single words of at most {MAX_WORD_CHARS} characters")));
                }
                Ok(word)
            })
            .collect()
    })
    .map(Option::unwrap_or_default)
}

const TOGGLES: [(&str, fn(&mut Prefs) -> &mut bool); 8] = [
    ("typingReplacesSelection", |prefs| &mut prefs.typing_replaces_selection),
    ("pasteAdjustsSpacing", |prefs| &mut prefs.paste_adjusts_spacing),
    ("insertKeyOvertype", |prefs| &mut prefs.insert_key_overtype),
    ("overtype", |prefs| &mut prefs.overtype),
    ("markGrammar", |prefs| &mut prefs.mark_grammar),
    ("ignoreUppercase", |prefs| &mut prefs.ignore_uppercase),
    ("ignoreNumbers", |prefs| &mut prefs.ignore_numbers),
    ("ignoreInternet", |prefs| &mut prefs.ignore_internet),
];

fn marks(request: &Value, previous: FormattingMarks) -> Result<Option<FormattingMarks>, CmdError> {
    read(request, "marks", |value| {
        if !value.is_object() {
            return Err(CmdError::Params("Map marks to Boolean values in `marks`.".into()));
        }
        let tabs = boolean(value, "tabs")?;
        let spaces = boolean(value, "spaces")?;
        let paragraphs = boolean(value, "paragraphs")?;
        let hidden = boolean(value, "hidden")?;
        let changed = [tabs, spaces, paragraphs, hidden].into_iter().any(|setting| setting.is_some());
        Ok(changed.then(|| {
            FormattingMarks::new(
                tabs.unwrap_or(previous.tabs()),
                spaces.unwrap_or(previous.spaces()),
                paragraphs.unwrap_or(previous.paragraphs()),
                hidden.unwrap_or(previous.hidden()),
            )
        }))
    })
    .map(Option::flatten)
}

fn unit(value: &Value) -> Result<Option<Unit>, CmdError> {
    match value.as_str() {
        Some("auto") => Ok(None),
        Some("inches") => Ok(Some(Unit::Inches)),
        Some("centimeters") => Ok(Some(Unit::Centimeters)),
        Some("millimeters") => Ok(Some(Unit::Millimeters)),
        Some("points") => Ok(Some(Unit::Points)),
        Some("picas") => Ok(Some(Unit::Picas)),
        _ => Err(CmdError::Params("Choose inches, centimeters, millimeters, points, picas or auto for `units`.".into())),
    }
}

fn region(tag: &str) -> Option<String> {
    if defaults(tag.trim()) {
        return None;
    }
    let Region { language, territory, .. } = Region::from_tag(tag);
    Some(if territory.is_empty() { language } else { format!("{language}-{territory}") })
}

fn options(session: &mut Session, request: &Value) -> CmdResult {
    let pane = p::str(request, "pane").unwrap_or(PANES[0]);
    if !PANES.contains(&pane) {
        return Err(CmdError::Params(format!("unknown pane `{pane:.64}`; one of {}", PANES.join(", "))));
    }

    let mut toggles = [None; TOGGLES.len()];
    for (slot, (key, _)) in toggles.iter_mut().zip(TOGGLES) {
        *slot = boolean(request, key)?;
    }
    let marks = marks(request, session.prefs.marks)?;
    let proofing = boolean(request, "checkSpelling")?;
    let add = words(request, "addWords")?;
    let remove = words(request, "removeWords")?;
    let remove_owned: Vec<_> = remove.iter().map(|&word| word.to_owned()).collect();
    let author = string(request, "author", "a string")?
        .map(|name| {
            super::protect::check_user_name(session)?;
            super::file::normalize_author(name)
        })
        .transpose()?;
    let initials = string(request, "initials", "a string")?
        .map(|name| name.trim().chars().filter(|ch| !ch.is_control()).take(MAX_INITIALS_CHARS).collect::<String>());
    let units = read(request, "units", unit)?;
    let locality = string(request, "region", "a locale tag like pl-PL, or auto")?.map(region);

    let dictionaries = select_path(request, "dictionariesFolder", Location::Folder { local: false })?;
    let templates = select_path(request, "userTemplatesFolder", Location::Folder { local: true })?;
    let files = select_path(request, "defaultFileLocation", Location::Folder { local: true })?;
    let dictionary = select_path(request, "customDictionary", Location::Dictionary)?;
    let loaded = dictionary.as_ref().map(|path| Dictionary::prepare(session, path.as_deref())).transpose()?;

    let supplied_settings = author.is_some()
        || initials.is_some()
        || units.is_some()
        || locality.is_some()
        || dictionaries.is_some()
        || templates.is_some()
        || files.is_some()
        || dictionary.is_some()
        || marks.is_some()
        || proofing.is_some()
        || toggles.iter().any(Option::is_some)
        || !add.is_empty()
        || !remove.is_empty();

    let proofing_prefs = session.prefs.spelling();
    let refresh_layout = dictionaries.is_some()
        || dictionary.is_some()
        || marks.is_some_and(|value| value != session.prefs.marks)
        || proofing.is_some_and(|value| value != session.view.proofing)
        || !add.is_empty()
        || !remove.is_empty();

    if let Some(name) = author {
        session.author = name;
    }
    if let Some(value) = initials {
        session.initials = value;
    }
    if let Some(value) = marks {
        session.prefs.marks = value;
    }
    if let Some(value) = proofing {
        session.view.proofing = value;
        session.prefs.check_spelling = value;
    }
    for ((_, field), requested) in TOGGLES.into_iter().zip(toggles) {
        if let Some(value) = requested {
            *field(&mut session.prefs) = value;
        }
    }
    if let Some(value) = units {
        session.prefs.units = value;
    }
    if let Some(value) = locality {
        session.prefs.region = value;
    }
    if let Some(value) = templates {
        session.prefs.user_templates_folder = value;
    }
    if let Some(value) = files {
        session.prefs.default_file_location = value;
    }
    if let Some(value) = dictionaries {
        use_dictionaries_folder(value.as_deref());
        session.prefs.dictionaries_folder = value;
    }
    if let Some((setting, loaded)) = dictionary.zip(loaded) {
        loaded.apply(session);
        session.prefs.custom_dictionary = setting;
    }
    for word in &add {
        skaf_docs_proof::add_word(word);
    }
    for word in &remove {
        skaf_docs_proof::remove_word(word);
    }
    if !add.is_empty() || !remove.is_empty() {
        session.persist_user_dictionary(&remove_owned);
    }
    if refresh_layout || session.prefs.spelling() != proofing_prefs {
        session.relayout();
    }
    if !supplied_settings {
        session.push_ui_request(json!({"open": "options", "pane": pane}));
    }

    let mut response = current(session);
    response["opened"] = Value::Bool(!supplied_settings);
    Ok(response)
}

pub fn current(session: &Session) -> Value {
    let preferences = &session.prefs;
    let active_region = session.region();
    let dictionaries: Vec<_> = skaf_docs_proof::installed_dictionaries()
        .into_iter()
        .map(|(language, path)| json!({"language": language.tag(), "file": path.as_deref().map(Path::to_string_lossy)}))
        .collect();
    let mut value = json!({
        "author": session.author,
        "initials": session.user_initials(),
        "units": session.units(),
        "unitsFromRegion": preferences.units.is_none(),
        "region": {
            "language": active_region.language,
            "territory": active_region.territory,
            "paper": active_region.paper().0,
            "decimal": active_region.decimal().to_string()
        },
        "regionFromSystem": preferences.region.is_none(),
        "marks": preferences.marks,
        "checkSpelling": session.view.proofing,
        "dictionary": skaf_docs_proof::user_dictionary(),
        "customDictionary": preferences.custom_dictionary,
        "dictionariesFolder": preferences.dictionaries_folder,
        "userTemplatesFolder": preferences.user_templates_folder,
        "defaultFileLocation": preferences.default_file_location,
        "dictionaries": dictionaries
    });
    let flags = [
        ("typingReplacesSelection", preferences.typing_replaces_selection),
        ("pasteAdjustsSpacing", preferences.paste_adjusts_spacing),
        ("insertKeyOvertype", preferences.insert_key_overtype),
        ("overtype", preferences.overtype),
        ("markGrammar", preferences.mark_grammar),
        ("ignoreUppercase", preferences.ignore_uppercase),
        ("ignoreNumbers", preferences.ignore_numbers),
        ("ignoreInternet", preferences.ignore_internet),
    ];
    if let Some(result) = value.as_object_mut() {
        result.extend(flags.map(|(key, enabled)| (key.to_owned(), Value::Bool(enabled))));
    }
    value
}

struct Dictionary {
    path: Option<PathBuf>,
    words: Vec<String>,
}

impl Dictionary {
    fn prepare(session: &Session, setting: Option<&str>) -> Result<Self, CmdError> {
        let path = setting.map(PathBuf::from).or_else(|| session.default_user_dict_path.clone());
        let words = path
            .as_deref()
            .filter(|path| setting.is_some() || path.exists())
            .map(crate::custom_dict::read_custom_dictionary_words_checked)
            .transpose()
            .map_err(CmdError::Failed)?
            .unwrap_or_default();
        Ok(Self { path, words })
    }

    fn apply(self, session: &mut Session) {
        if self.path != session.user_dict_path {
            crate::custom_dict::clear_user_dictionary();
            for word in self.words {
                skaf_docs_proof::add_word(&word);
            }
            session.user_dict_path = self.path;
        }
    }
}

fn select_home(home: Option<OsString>, profile: Option<OsString>) -> Option<PathBuf> {
    let candidates = if cfg!(windows) { [profile, home] } else { [home, profile] };
    candidates.into_iter().flatten().find(|value| !value.is_empty()).map(PathBuf::from)
}

fn expand(key: &str, entered: &str, home: Option<&Path>) -> Result<PathBuf, CmdError> {
    let tilde = entered.strip_prefix("~/").or_else(|| if cfg!(windows) { entered.strip_prefix(r"~\") } else { None });
    let Some(suffix) = tilde else { return Ok(PathBuf::from(entered)) };
    let root = home.ok_or_else(|| CmdError::Params(format!("`{key}`: cannot expand home because HOME or USERPROFILE is not set")))?;
    let tail = Path::new(suffix);
    if matches!(tail.components().next(), Some(Component::Prefix(_) | Component::RootDir)) {
        return Err(CmdError::Params(format!("`{key}`: {entered:?} must be relative to the home folder")));
    }
    Ok(root.join(tail))
}

#[derive(Clone, Copy)]
enum Location {
    Folder { local: bool },
    Dictionary,
}

impl Location {
    fn description(self) -> &'static str {
        match self {
            Self::Folder { .. } => "a folder path, or auto",
            Self::Dictionary => "a file path, or auto",
        }
    }

    fn resolve(self, key: &str, entered: &str, home: Option<&Path>) -> Result<Option<String>, CmdError> {
        let entered = entered.trim();
        if defaults(entered) {
            return Ok(None);
        }
        if entered.chars().nth(PATH_LIMIT).is_some() || entered.chars().any(char::is_control) {
            let what = match self {
                Self::Folder { .. } => "folder",
                Self::Dictionary => "file",
            };
            return Err(CmdError::Params(format!("`{key}` isn't a {what} path")));
        }
        let path = expand(key, entered, home)?;
        let name = path.to_string_lossy();
        if matches!(self, Self::Folder { local: true }) && [entered, &name].into_iter().any(super::templates::is_network_path) {
            return Err(CmdError::Params(format!("Choose a local folder for `{key}` instead of a network folder.")));
        }
        if !path.is_absolute() {
            return Err(CmdError::Params(format!("`{key}`: {entered:?} isn't a full path")));
        }
        match self {
            Self::Folder { .. } => {
                crate::file_access::check_read(&name).map_err(CmdError::Failed)?;
                if !path.is_dir() {
                    return Err(CmdError::Failed(format!("The folder at {} was not found.", path.display())));
                }
            }
            Self::Dictionary => {
                use crate::io::FileCheckKind::{Directory, Symlink};
                crate::io::check_regular_file_setting(&path, crate::custom_dict::MAX_CUSTOM_FILE_BYTES, key).map_err(|err| {
                    if matches!(err.kind, Directory | Symlink) { CmdError::Params(err.detail) } else { CmdError::Failed(err.detail) }
                })?;
            }
        }
        Ok(Some(name.into_owned()))
    }
}

fn select_path(request: &Value, name: &str, location: Location) -> Result<Option<Option<String>>, CmdError> {
    let Some(input) = string(request, name, location.description())? else { return Ok(None) };
    let home = select_home(std::env::var_os("HOME"), std::env::var_os("USERPROFILE"));
    location.resolve(name, input, home.as_deref()).map(Some)
}

/// Change which directory is searched first when loading Hunspell dictionaries.
pub fn use_dictionaries_folder(folder: Option<&str>) {
    let path = folder.map(std::path::Path::new);
    let folder = path.map(std::path::Path::to_path_buf);
    skaf_docs_proof::set_dictionaries_folder(folder);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home(value: &str) -> Option<OsString> {
        Some(OsString::from(value))
    }

    #[test]
    fn home_directory_obeys_platform_order_and_ignores_empty_values() {
        let vars = ["/users/jules", "D:\\Profiles\\Jules"];
        let preferred = usize::from(cfg!(windows));
        assert_eq!(select_home(home(vars[0]), home(vars[1])), Some(PathBuf::from(vars[preferred])));
        assert_eq!(select_home(home(""), home(vars[1])), Some(PathBuf::from(vars[1])));
        assert_eq!(select_home(home(vars[0]), home("")), Some(PathBuf::from(vars[0])));
        assert_eq!(select_home(home(""), None), None);
        assert_eq!(select_home(None, None), None);
    }

    #[test]
    fn home_relative_path_needs_an_available_home_directory() {
        let root = Path::new("/account");
        let pref = "dictionariesFolder";
        for (entered, expected) in [("~/glossaries", "/account/glossaries"), ("/elsewhere", "/elsewhere")] {
            assert_eq!(expand(pref, entered, Some(root)).unwrap(), PathBuf::from(expected));
        }
        let reason = expand(pref, "~/glossaries", None).unwrap_err().to_string();
        assert!(reason.contains("cannot expand"), "{reason}");
        assert!(expand(pref, "~//absolute", Some(root)).is_err());
    }

    #[test]
    fn custom_dictionary_uses_the_same_home_expansion() -> Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let target = root.path().join("words.dic");
        std::fs::write(&target, "about\n")?;
        let setting = "customDictionary";
        let absolute = Some(target.to_string_lossy().into_owned());
        let resolve = |input, home| Location::Dictionary.resolve(setting, input, home);
        assert_eq!(resolve("~/words.dic", Some(root.path())).unwrap(), absolute);
        assert!(resolve("~/words.dic", None).unwrap_err().to_string().contains("cannot expand"));
        let backslash = resolve(r"~\words.dic", Some(root.path()));
        if cfg!(windows) {
            assert_eq!(backslash.unwrap(), absolute);
            let drive = resolve(r"~\D:\words.dic", Some(root.path())).unwrap_err();
            assert!(drive.to_string().contains("relative to the home folder"));
        } else {
            assert!(backslash.unwrap_err().to_string().contains("isn't a full path"));
        }
        root.close()?;
        Ok(())
    }
}
