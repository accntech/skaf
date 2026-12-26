//! Bind optional, locally provided fonts into the binary. Only manifest
//! entries below the configured root may appear in generated include_bytes!.
use std::{
    env,
    fmt::Write as _,
    fs,
    io::Read as _,
    path::{Path, PathBuf},
};
#[path = "src/manifest.rs"]
mod catalog;
#[path = "src/cjk_scripts.rs"]
mod cjk_scripts;

fn manifest(dir: &Path, path: &Path, wasm: bool, strict: bool) -> Result<String, String> {
    use cjk_scripts::*;
    let explain = |e: std::io::Error| format!("{}: {e}", path.display());
    let root = dir.canonicalize().map_err(explain)?;
    let file = path.canonicalize().map_err(explain)?;
    if !file.starts_with(&root) || !file.is_file() {
        return Err("font manifest lies outside the configured directory".into());
    }
    let mut text = String::new();
    fs::File::open(file).map_err(explain)?.take(4 * 1024 * 1024 + 1).read_to_string(&mut text).map_err(explain)?;
    if text.len() > 4 * 1024 * 1024 {
        return Err("font manifest exceeds 4 MiB".into());
    }
    let mut code = String::new();
    let mut hans = false;
    for row in catalog::faces(&text) {
        let record = row?;
        let tags = &record.scripts;
        if wasm
            && !(record.family == "BIZ UDPGothic" && record.style == "Regular")
            && !["Arab", "Telu", "Hebr", "Thai", "Deva"].iter().any(|script| has_script_tag(tags, script))
        {
            continue;
        }
        let face = root.join(record.file).canonicalize().map_err(explain)?;
        if !face.starts_with(&root) || !face.is_file() || face.to_str().is_none_or(|name| name.contains(['\r', '\n'])) {
            return Err(format!("invalid font path {:?}", record.file));
        }
        println!("cargo::rerun-if-changed={}", face.display());
        if tags.iter().any(|tag| is_cjk_script(tag)) {
            match cjk_size_decision(record.family, face.metadata().map_err(explain)?.len(), wasm, strict) {
                CjkSizeDecision::Skip => continue,
                CjkSizeDecision::Reject => return Err(format!("{} exceeds its allowed CJK size", record.file)),
                CjkSizeDecision::Embed => {}
            }
        }
        hans |= has_script_tag(tags, "Hans");
        let _ = writeln!(
            code,
            "EmbeddedFace {{ family: {:?}, style: {:?}, scripts: &{:?}, bytes: include_bytes!({:?}), index: {}, role: {:?} }},",
            record.family, record.style, tags, face, record.index, record.role
        );
    }
    if strict && !hans {
        return Err("required font list has no Hans face".into());
    }
    Ok(code)
}
fn fonts(root: &Path, required: bool) -> Result<String, String> {
    let wasm = env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("wasm32");
    let mut rows = String::new();
    for (filename, extra) in [("manifest.txt", false), ("simplified-chinese-manifest.txt", true)] {
        if wasm && extra {
            continue;
        }
        let path = root.join("fonts").join(filename);
        println!("cargo::rerun-if-changed={}", path.display());
        if extra && !required && !path.exists() {
            continue;
        }
        match manifest(root, &path, wasm, extra && required) {
            Ok(text) => rows.push_str(&text),
            Err(e) if extra && !required => println!("cargo::warning=omitting optional fonts: {e}"),
            Err(e) => return Err(e),
        }
    }
    Ok(rows)
}
fn main() {
    for var in ["CRAFT_FONTS_DIR", "CRAFT_FONTS_REQUIRED"] {
        println!("cargo::rerun-if-env-changed={var}")
    }
    let required = env::var_os("CRAFT_FONTS_REQUIRED").is_some();
    let input = match env::var_os("CRAFT_FONTS_DIR") {
        Some(root) => fonts(Path::new(&root), required),
        None if required => Err("CRAFT_FONTS_DIR is required".to_owned()),
        None => Ok(String::new()),
    };
    let rows = input.unwrap_or_else(|e| {
        let severity = if required { "error" } else { "warning" };
        println!("cargo::{severity}={e}");
        String::new()
    });
    let src = format!("pub static CRAFT_FONTS: &[EmbeddedFace] = &[\n{rows}];\n");
    let dest = PathBuf::from(env::var_os("OUT_DIR").unwrap_or_default()).join("craft_fonts.rs");
    if let Err(e) = fs::write(&dest, src) {
        println!("cargo::error={} {e}", dest.display())
    }
}

#[cfg(test)]
mod manifest_tests {
    use super::*;

    /// Regression test: a required native-font manifest must declare at least one Hans face, while optional
    /// input accepts another script and a missing asset still fails.
    #[test]
    fn required_native_manifest_rejects_non_hans_faces_after_parsing() {
        let root = std::env::temp_dir().join(format!("skaf-required-hans-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("face.ttf"), b"synthetic manifest fixture").unwrap();
        let path = root.join("manifest.txt");
        let line = |scripts: &str| format!("Fixture | Regular | face.ttf | {scripts} | OFL-1.1 | OFL.txt | 00 | fixture\n");
        for scripts in ["Hant,Latn", "Hans-HK,Latn", "Latn"] {
            std::fs::write(&path, line(scripts)).unwrap();
            assert!(manifest(&root, &path, false, true).unwrap_err().contains("no Hans face"), "{scripts}");
            assert!(manifest(&root, &path, false, false).unwrap().contains("EmbeddedFace {"), "optional input stays usable");
        }
        std::fs::write(&path, line("Latn, Hans")).unwrap();
        assert!(manifest(&root, &path, false, true).unwrap().contains("EmbeddedFace {"));
        std::fs::remove_file(root.join("face.ttf")).unwrap();
        assert!(manifest(&root, &path, false, true).is_err(), "a missing Hans asset cannot satisfy required input");
        std::fs::remove_dir_all(root).unwrap();
    }
}
