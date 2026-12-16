//! `ocr_models`: list the OCR model add-ons found under a folder or the default roots.

use baya_pdf_engine::ocr::addons::{DiscoveryNote, OcrModel, VerifyBudget, default_roots, discover_ocr_models_within};

use std::path::PathBuf;

use super::{Args, Automation, Result, Value, file_access, json};

impl Automation {
    pub(crate) fn ocr_models(&self, a: &Args) -> Result<Value> {
        self.ocr_models_with(a, default_roots())
    }
    pub(crate) fn resolve_roots(&self, roots: Vec<PathBuf>) -> (Vec<PathBuf>, usize) {
        let mut accepted = Vec::with_capacity(roots.len());
        for raw in &roots {
            if let Some(path) = raw.to_str()
                && let Ok(valid) = self.resolve_for(path, file_access::Access::Read, true)
            {
                accepted.push(valid)
            }
        }
        let denied = roots.len() - accepted.len();
        (accepted, denied)
    }
    fn ocr_models_with(&self, a: &Args, defaults: Vec<PathBuf>) -> Result<Value> {
        let mut budget = (a.opt_bool("verify")? != Some(false)).then(VerifyBudget::default);
        let (roots, denied) = if let Some(path) = a.opt_str("folder")? {
            (vec![self.resolve_for(path, file_access::Access::Read, true)?], 0)
        } else {
            let (mut paths, rejected) = self.resolve_roots(defaults);
            paths.retain(|p| p.is_dir());
            (paths, rejected)
        };
        let listing = discover_ocr_models_within(&roots, |path| self.readable(path));
        let mut rows = Vec::with_capacity(listing.models.len());
        for model in &listing.models {
            rows.push(self.model_json(model, budget.as_mut()))
        }
        let (mut duplicates, mut notes) = (vec![], vec![]);
        for item in listing.notes {
            if let DiscoveryNote::Shadowed { name, kept, ignored } = item {
                duplicates.push(json!({"shadowed_by":kept.to_string_lossy(),"folder":ignored.to_string_lossy(),"name":name}))
            } else {
                notes.push(item.to_string())
            }
        }
        let visible: Vec<_> = roots.iter().filter_map(|r| self.readable(r).then(|| r.to_str()).flatten()).collect();
        Ok(json!({"models":rows,"roots":visible,"outside":denied.saturating_add(listing.outside),"notes":notes,"shadowed":duplicates}))
    }
    fn model_json(&self, m: &OcrModel, budget: Option<&mut VerifyBudget>) -> Value {
        let count = m.listed_files().count();
        let problem = if count == 0 {
            Some(String::from("the add-on lists no SHA-256 digests"))
        } else if let Some(pool) = budget {
            m.verify_within(pool, |p| self.readable(p)).err().map(|e| e.to_string())
        } else {
            Some(String::from("verification was not requested"))
        };
        let mut row = json!({"name":m.name,"label":m.label(),"version":m.version(),"licence":m.licence(),"engine":m.engine,"languages":m.languages(),"root":m.root.to_string_lossy(),"folder":m.folder.to_string_lossy(),"verified":problem.is_none(),"listed_files":count});
        if let Some(detail) = problem {
            row["unverified"] = Value::String(detail)
        }
        row
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    /// A relative default root is read inside the automation root, not the working folder, and a
    /// default root outside it is counted, not named.
    #[test]
    fn relative_default_roots_are_read_inside_the_automation_root() {
        let base = std::env::temp_dir().join(format!("baya-pdf-ocr-models-roots-{}", std::process::id()));
        let (dir, outside) = (base.join("in"), base.join("out"));
        let addon = dir.join("rel-addons-root").join("one");
        std::fs::create_dir_all(&addon).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(addon.join("baya-pdf-ocr-model.txt"), "name = one\nengine = ocrs\n").unwrap();
        let a = Automation::new().with_root(&dir).unwrap();
        let defaults = vec![PathBuf::from("rel-addons-root"), outside.clone(), PathBuf::from("no-such-root")];
        let out = a.ocr_models_with(&Args(&json!({})), defaults).unwrap();
        assert!(out["notes"].as_array().unwrap().is_empty(), "a missing default root is not reported: {out}");
        assert_eq!(out["models"][0]["name"], "one", "{out}");
        assert_eq!(out["outside"], 1, "{out}");
        let roots = out["roots"].as_array().unwrap();
        assert_eq!(roots.len(), 1, "{out}");
        assert!(roots[0].as_str().unwrap().starts_with(&*a.root.as_ref().unwrap().to_string_lossy()), "{out}");
        let _ = std::fs::remove_dir_all(&base);
    }
}
