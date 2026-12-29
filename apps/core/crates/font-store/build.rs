use font_pack::{PackRoot, Provenance};
use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

#[path = "src/pack.rs"]
mod pack;
use pack::PackagedFont;

type Font<'a> = PackagedFont<&'a str, Vec<&'a str>, PathBuf>;

fn read_manifest<'a>(contents: &'a str, root: &PackRoot, web: bool) -> Result<Vec<Font<'a>>, String> {
    let mut fonts = Vec::new();
    for row in font_pack::faces(contents, Provenance::Optional) {
        let face = row?;
        if web && !face.scripts.iter().any(|script| matches!(*script, "Arab" | "Geor")) {
            continue;
        }
        let file = root.file(Path::new(face.file))?;
        if file.size > 50 * 1024 * 1024 {
            return Err(format!("font pack asset {} exceeds 50 MiB", face.file));
        }
        println!("cargo::rerun-if-changed={}", file.path.display());
        fonts.push(Font::bundled(face.family, face.style, face.scripts, file.path).with_index(face.index));
    }
    Ok(fonts)
}

fn emit_font_table(fonts: Vec<Font<'_>>) -> String {
    let mut rust = String::from("pub static FONT_PACK: &[PackagedFont] = &[\n");
    for font in fonts {
        let PackagedFont { face: pack::FaceName { family, style }, scripts, bytes: path, index } =
            font.map_asset(|p| p.to_string_lossy().into_owned());
        let _ = writeln!(
            rust,
            "PackagedFont::<&str, &[&str], &[u8]>::bundled({family:?}, {style:?}, &{scripts:?}, include_bytes!({path:?})).with_index({index:?}),"
        );
    }
    rust.push_str("];\n");
    rust
}

fn generate(directory: &Path, required: bool) -> Result<String, String> {
    let root = PackRoot::open(directory)?;
    let manifest = root.file(Path::new("fonts/manifest.txt"))?;
    println!("cargo::rerun-if-changed={}", manifest.path.display());
    let contents = manifest.read_manifest(1024 * 1024)?;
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
