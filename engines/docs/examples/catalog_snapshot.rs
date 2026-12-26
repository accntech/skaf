//! Emit evaluated catalog values for the provenance and compatibility checks.
//! Never compile code from a reference checkout.
use serde_json::json;
use skaf_docs_engine::{catalog, cmd, math_gallery};
use std::io;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let registry = cmd::registry();
    let commands: Vec<_> = registry.all().iter().map(|c| [c.id, c.location, c.label]).collect();
    let templates: Vec<_> = math_gallery::templates().map(|t| [t.id, t.label, t.recipe.linear]).collect();
    let snapshot = json!({
        "commands":commands,
        "CATALOG":catalog::CATALOG.lines().collect::<Vec<_>>(),
        "HEADLESS":catalog::HEADLESS.lines().collect::<Vec<_>>(),
        "STRUCTURES":templates,
        "SYMBOL_SETS":math_gallery::SYMBOL_SETS,
        "BUILT_INS":math_gallery::BUILT_INS,
        "coverage":catalog::parity(&registry)
    });
    serde_json::to_writer(io::stdout().lock(), &snapshot)?;
    Ok(())
}
