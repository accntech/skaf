//! `ocr_engines`, and the `engine`, `model` and `language` arguments the recognize tools share.

use std::path::PathBuf;

#[cfg(not(target_arch = "wasm32"))]
use baya_pdf_engine::ocr::addons::default_roots;
use baya_pdf_engine::ocr::{EngineChoice, OcrSettings, addon_manifest, engines, languages};

use super::{Args, Automation, Path, Result, ToolError, Value, file_access, json};

/// The web build reads no add-on folders.
#[cfg(target_arch = "wasm32")]
fn default_roots() -> Vec<PathBuf> {
    Vec::new()
}

#[cfg(target_arch = "wasm32")]
impl Automation {
    /// The web build has no add-on roots to resolve (`ocr_models`, which resolves them, is
    /// native only).
    pub(crate) fn resolve_roots(&self, roots: Vec<PathBuf>) -> (Vec<PathBuf>, usize) {
        (Vec::new(), roots.len())
    }
}

impl Automation {
    pub(crate) fn ocr_engines(&self) -> Result<Value> {
        self.ocr_engines_with(default_roots())
    }
    fn ocr_engines_with(&self, defaults: Vec<PathBuf>) -> Result<Value> {
        let (folders, denied) = self.resolve_roots(defaults);
        let inventory = engines::engine_list_within(&Default::default(), Some(&folders), &|path| self.readable(path));
        let mut rows = Vec::with_capacity(inventory.entries.len());
        for item in inventory.entries {
            let mut row = json!({"engine":item.engine,"name":item.name,"label":item.label,"source":item.source.name(),"runnable":item.runnable(),"languages":item.languages});
            if let Some(reason) = item.why_not {
                row["unavailable"] = json!(reason)
            }
            if let Some(dir) = item.folder {
                row["folder"] = json!(dir.to_string_lossy())
            }
            rows.push(row)
        }
        Ok(json!({"outside":denied.saturating_add(inventory.outside),"notes":inventory.notes,"engines":rows}))
    }
    pub(crate) fn addon_roots(&self) -> (Vec<PathBuf>, usize) {
        self.resolve_roots(default_roots())
    }
    pub(crate) fn readable(&self, path: &Path) -> bool {
        path.to_str().is_some_and(|s| self.resolve_for(s, file_access::Access::Read, true).is_ok())
    }
    pub(crate) fn ocr_engine_args(&self, a: &Args, settings: &mut OcrSettings) -> Result<()> {
        let mut choice = settings.engine;
        let mut named = None;
        if let Some(raw) = a.opt_str("engine")? {
            let key = raw.trim();
            if key.eq_ignore_ascii_case("ocrs") {
                choice = EngineChoice::Ocrs;
            } else if key.eq_ignore_ascii_case("tesseract") {
                choice = EngineChoice::Tesseract;
            } else if ["auto", "automatic", "ensemble"].iter().any(|alias| alias.eq_ignore_ascii_case(key)) {
                choice = EngineChoice::Auto;
            } else {
                named = Some(addon_manifest::checked_name(key).map_err(|e| {
                    ToolError::InvalidArgs(format!("unsupported engine {raw:?}: not ocrs, tesseract or auto, and not an add-on name ({e})"))
                })?)
            }
        }
        set_engine(a, settings, choice, named)
    }
}
// Commit settings together so a rejected model or language cannot change the fallback engine.
fn set_engine(a: &Args, settings: &mut OcrSettings, engine: EngineChoice, named: Option<String>) -> Result<()> {
    let model = if let Some(raw) = a.opt_str("model")? {
        let key =
            addon_manifest::checked_name(raw.trim()).map_err(|e| ToolError::InvalidArgs(format!("model {raw:?} is not an add-on name ({e})")))?;
        if let Some(other) = named
            && other != key
        {
            return Err(ToolError::InvalidArgs(format!("engine names the add-on {other:?} but model names {key:?}")));
        }
        Some(key)
    } else {
        named
    };
    if let Some(input) = a.opt_str("language")? {
        let codes = languages::parse_set(input).map_err(ToolError::InvalidArgs)?;
        if model.is_none() {
            let missing = engines::unread_languages(input, engine, None).map_err(ToolError::InvalidArgs)?;
            if !missing.is_empty() {
                return Err(ToolError::InvalidArgs(format!(
                    "unsupported language {} for engine {} (supported: {})",
                    missing.join(", "),
                    engine.name(),
                    engines::offered_languages(engine, None).join(", ")
                )));
            }
        }
        settings.language = codes.join("+");
    }
    settings.engine = engine;
    settings.model = model;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A relative default root is read inside the automation root, not the working folder, and a
    /// default root outside it is counted, not read.
    #[test]
    fn relative_default_roots_are_listed_inside_the_automation_root() {
        let base = std::env::temp_dir().join(format!("baya-pdf-ocr-engines-roots-{}", std::process::id()));
        let (dir, outside) = (base.join("in"), base.join("out"));
        let addon = dir.join("rel-engines-root").join("one");
        std::fs::create_dir_all(&addon).unwrap();
        std::fs::create_dir_all(outside.join("two")).unwrap();
        std::fs::write(addon.join("baya-pdf-ocr-model.txt"), "name = one\nengine = ocrs\n").unwrap();
        std::fs::write(outside.join("two").join("baya-pdf-ocr-model.txt"), "name = two\nengine = ocrs\n").unwrap();
        let a = Automation::new().with_root(&dir).unwrap();
        let out = a.ocr_engines_with(vec![PathBuf::from("rel-engines-root"), outside.clone()]).unwrap();
        let names: Vec<&str> = out["engines"].as_array().unwrap().iter().filter_map(|e| e["name"].as_str()).collect();
        assert!(names.contains(&"one") && !names.contains(&"two"), "{out}");
        assert_eq!(out["outside"], 1, "{out}");
        let _ = std::fs::remove_dir_all(&base);
    }
}
