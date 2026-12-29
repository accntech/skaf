//! Generate only static file references. Local builds can use installed language packs.
use std::{
    env,
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    for name in ["SKAF_DOCS_LANGUAGE_DIR", "SKAF_DOCS_LANGUAGES", "CRAFT_I18N_DIR", "CRAFT_PROOF_EMBED", "CRAFT_I18N_REQUIRED"] {
        println!("cargo:rerun-if-env-changed={name}");
    }
    let source = env::var_os("SKAF_DOCS_LANGUAGE_DIR")
        .or_else(|| env::var_os("CRAFT_I18N_DIR"))
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .map(|path| if path.join("language-data").is_dir() { path.join("language-data") } else { path });
    let strict = env::var("CRAFT_I18N_REQUIRED").is_ok_and(|flag| flag.trim() == "1");
    let config = env::var("SKAF_DOCS_LANGUAGES").or_else(|_| env::var("CRAFT_PROOF_EMBED")).unwrap_or_default().to_ascii_lowercase();
    let langs: Vec<_> = config.split(',').map(str::trim).filter(|s| !s.is_empty()).collect();
    let mut generated = String::new();
    let mut included = Vec::new();
    let mut files =
        vec![("en-us", "en-us.dic", "EN_US_DIC"), ("en-us", "hyphenation.pat", "EN_US_PAT"), ("en-us", "LICENCE-SCOWL.txt", "SCOWL_NOTICE")];
    for (language, a, d) in [
        ("en-us", "EN_US_AFF", "EN_US_SPELLING"),
        ("en-gb", "EN_GB_AFF", "EN_GB_SPELLING"),
        ("en-ca", "EN_CA_AFF", "EN_CA_SPELLING"),
        ("en-au", "EN_AU_AFF", "EN_AU_SPELLING"),
    ] {
        files.extend([(language, "spelling.aff", a), (language, "spelling.dic", d)]);
    }
    for (lang, id) in [("de", "DE_PAT"), ("it", "IT_PAT"), ("pl", "PL_PAT"), ("pt", "PT_PAT")] {
        files.push((lang, "hyphenation.pat", id));
    }
    for (lang, file, id) in files {
        let wanted = lang.starts_with("en-") || langs.is_empty() || langs.contains(&"all") || langs.contains(&lang);
        let path = source.as_ref().map(|base| base.join(lang).join(file));
        let binary = id == "EN_US_DIC";
        let ty = if binary { "&[u8]" } else { "&str" };
        let mut value = String::from(if binary { "b\"\"" } else { "\"\"" });
        if wanted {
            if let Some(path) = path.as_deref() {
                println!("cargo:rerun-if-changed={}", path.display());
            }
            if let Some(path) = path.as_deref().filter(|path| path.is_file()) {
                let abs = path.canonicalize().map_err(|error| format!("Cannot read language data {} ({error})", path.display()))?;
                let include = if binary { "include_bytes" } else { "include_str" };
                value = format!("{include}!({abs:?})");
                if file != "LICENCE-SCOWL.txt" && !included.contains(&lang) {
                    included.push(lang);
                }
            } else if strict {
                return Err(format!("Required language file missing ({lang}/{file})").into());
            }
        }
        writeln!(generated, "pub const {id}: {ty} = {value};")?;
    }

    let mut notices = Vec::new();
    if let Some(root) = source {
        for &lang in &included {
            let folder = root.join(lang);
            println!("cargo:rerun-if-changed={}", folder.display());
            for file in fs::read_dir(&folder).map_err(|error| format!("Cannot read language data directory {} ({error})", folder.display()))? {
                let item = file?;
                let name = item.file_name().to_string_lossy().into_owned();
                let upper = name.to_ascii_uppercase();
                if !(upper.starts_with("LICENCE") || upper.starts_with("LICENSE")) || name == "LICENCE-SCOWL.txt" && lang == "en-us" {
                    continue;
                }
                if item.file_type()?.is_file() {
                    let path = item.path().canonicalize()?;
                    notices.push((format!("{lang} / {name}"), path));
                }
            }
        }
    }
    // The bundled word and division indexes provide US English even if
    // the build includes no external pattern or dictionary files.
    if !included.contains(&"en-us") {
        included.insert(0, "en-us");
    }
    writeln!(generated, "pub const LOCALES:&[&str]=&{included:?};")?;
    notices.sort_unstable();
    generated.push_str("pub const OPTIONAL_NOTICES:&[(&str,&str)]=&[");
    for (title, path) in notices {
        writeln!(generated, "({title:?}, include_str!({path:?})),")?;
    }
    generated.push_str("];");
    let out = env::var_os("OUT_DIR").ok_or("Cargo did not set OUT_DIR")?;
    fs::write(Path::new(&out).join("embedded.rs"), generated)?;
    Ok(())
}
