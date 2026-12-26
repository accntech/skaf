use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

#[path = "src/pack.rs"]
mod pack;
use pack::PackagedFont;

type Font<'a> = PackagedFont<&'a str, Vec<&'a str>, PathBuf>;

// Reject path escapes before emitting any metadata or include_bytes! calls.
// In particular, a manifest entry may point through a symbolic link.
fn asset(root: &Path, name: &str, limit: u64) -> Result<PathBuf, String> {
    let path = root.join(name).canonicalize().map_err(|e| e.to_string())?;
    if !path.starts_with(root) || path.to_str().is_none_or(|s| s.contains(['\n', '\r'])) {
        return Err("invalid asset path in font pack".into());
    }
    let info = path.metadata().map_err(|e| e.to_string())?;
    if !info.is_file() || info.len() > limit {
        return Err("expected a size-limited regular file in the font pack".into());
    }
    Ok(path)
}

fn read_manifest<'a>(contents: &'a str, directory: &Path, web: bool) -> Result<Vec<Font<'a>>, String> {
    let mut fonts = Vec::new();
    for row in contents.lines().map(str::trim) {
        if row.is_empty() || row.starts_with('#') {
            continue;
        }
        let mut fields = row.split(" | ").map(str::trim);
        let [Some(family), Some(style), Some(file), Some(scripts)] = std::array::from_fn(|_| fields.next()) else {
            return Err(format!("malformed manifest line: {row}"));
        };
        let scripts: Vec<_> = scripts.split(',').map(str::trim).collect();
        if web && !scripts.iter().any(|script| matches!(*script, "Arab" | "Geor")) {
            continue;
        }
        let path = asset(directory, file, 50 * 1024 * 1024)?;
        println!("cargo::rerun-if-changed={}", path.display());
        fonts.push(Font::bundled(family, style, scripts, path));
    }
    Ok(fonts)
}

fn emit_font_table(fonts: Vec<Font<'_>>) -> String {
    let mut rust = String::from("pub static FONT_PACK: &[PackagedFont] = &[\n");
    for font in fonts {
        let PackagedFont { face: pack::FaceName { family, style }, scripts, bytes: path } =
            font.map_asset(|p| p.into_os_string().into_string().expect("validated UTF-8 path"));
        let _ = writeln!(rust, "PackagedFont::bundled({family:?}, {style:?}, &{scripts:?}, include_bytes!({path:?})),");
    }
    rust.push_str("];\n");
    rust
}

fn generate(directory: &Path, required: bool) -> Result<String, String> {
    let root = directory.canonicalize().map_err(|e| e.to_string())?;
    let manifest = asset(&root, "fonts/manifest.txt", 1024 * 1024)?;
    println!("cargo::rerun-if-changed={}", manifest.display());
    let contents = fs::read_to_string(&manifest).map_err(|err| format!("{}: {err}", manifest.display()))?;
    let web = env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("wasm32");
    let fonts = read_manifest(&contents, &root, web)?;
    if required && !web {
        for script in ["Jpan", "Hans"] {
            if !fonts.iter().any(|font| font.scripts.contains(&script)) {
                return Err(format!("no {script} font in fonts/manifest.txt"));
            }
        }
    }
    Ok(emit_font_table(fonts))
}

fn main() {
    println!("cargo::rerun-if-env-changed=CRAFT_FONTS_DIR");
    println!("cargo::rerun-if-env-changed=CRAFT_FONTS_REQUIRED");
    let required = env::var_os("CRAFT_FONTS_REQUIRED").is_some();
    let source = env::var_os("CRAFT_FONTS_DIR").and_then(|value| {
        let directory = PathBuf::from(value);
        match generate(&directory, required) {
            Ok(table) => Some(table),
            Err(err) => {
                let location = directory.display().to_string().replace(['\n', '\r'], " ");
                let err = err.replace(['\n', '\r'], " ");
                if required {
                    println!("cargo::error=CRAFT_FONTS_DIR={location}: {err}");
                } else {
                    println!("cargo::warning=building without craft-fonts: CRAFT_FONTS_DIR={location}: {err}");
                }
                None
            }
        }
    });
    let path = PathBuf::from(env::var_os("OUT_DIR").unwrap_or_default()).join("font_pack.rs");
    if let Err(err) = fs::write(&path, source.unwrap_or_else(|| emit_font_table(Vec::new()))) {
        println!("cargo::error=writing {}: {err}", path.display());
    }
}
