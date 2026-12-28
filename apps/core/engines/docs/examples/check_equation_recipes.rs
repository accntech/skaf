//! Compare the evaluated equation picker with a previous catalog_snapshot on stdin.
//! Run this on saved Skaf JSON. No source from the reference project is executed.
use serde::Deserialize;
use skaf_docs_engine::math_gallery::{Recipe, templates};
use std::io::{self, Read};

#[derive(Deserialize)]
struct Snapshot {
    #[serde(rename = "STRUCTURES")]
    entries: Vec<[String; 3]>,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    const MAX: u64 = 4 * 1024 * 1024;
    let mut bytes = Vec::new();
    io::stdin().lock().take(MAX + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX {
        return Err("snapshot exceeds four MiB".into());
    }
    let Snapshot { entries } = serde_json::from_slice(&bytes)?;
    let mut current = templates();
    let mut changes = 0;
    for [id, label, linear] in &entries {
        let item = current.next().ok_or("removed equation preset")?;
        if item.id != id || item.label != label || linear.len() > 4096 {
            return Err(format!("invalid or reordered preset at {}", item.id).into());
        }
        let baseline = Recipe { linear, limits: item.recipe.limits };
        if baseline.nodes() != item.nodes() {
            return Err(format!("different equation tree for {}", item.id).into());
        }
        changes += usize::from(item.recipe.linear != linear);
    }
    if current.next().is_some() {
        return Err("added equation preset".into());
    }
    println!("{} presets with identical trees, {} changed inputs", entries.len(), changes);
    Ok(())
}
