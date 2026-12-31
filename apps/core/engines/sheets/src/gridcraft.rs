//! Typed boundary for the pinned GridCraft engine. Desktop UI and document
//! storage stay behind Skaf's own interfaces.
use std::sync::OnceLock;

use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub struct FunctionHelp {
    pub name: String,
    pub category: String,
    pub signature: String,
    pub description: String,
}

/// Query the headless engine's function catalog without opening a workbook
/// or evaluating user input.
pub fn function_library() -> Result<&'static [FunctionHelp], &'static str> {
    static CATALOG: OnceLock<Result<Vec<FunctionHelp>, String>> = OnceLock::new();
    CATALOG
        .get_or_init(|| {
            let mut engine = gridcraft_engine::Session::new();
            let result = engine
                .execute_headless("formulas.functions", serde_json::json!({}))
                .map_err(|err| err.to_string())?;
            serde_json::from_value(result).map_err(|err| err.to_string())
        })
        .as_deref()
        .map_err(String::as_str)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_function_help_from_the_pinned_headless_engine() {
        let entries = function_library().unwrap();
        assert!(entries.len() > 500);
        for name in ["SUM", "XLOOKUP", "FILTER", "LAMBDA"] {
            let entry = entries.iter().find(|entry| entry.name == name).unwrap();
            assert!(entry.signature.contains(name));
            assert!(!entry.description.is_empty());
        }
    }
}
