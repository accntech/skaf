//! Compare authored files with a Git archive without extracting upstream sources.
use crate::{renderer, root};
use anyhow::{Context, Result, ensure};
use regex::Regex;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeSet, HashMap},
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use walkdir::WalkDir;

const UPSTREAM: &str = "b28a7e4f52e6f4cc1f3f7e4fd0884a89f85b4035";
const REVIEWED: &str = "78ec6cad61afcdc532f02a57e9daeacf211c363b96d72433870b5d1bf71fa5e6";
type Feature = (&'static str, String);

fn is_source(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|ext| ext.to_str()),
        Some("rs" | "js" | "ts" | "py" | "toml" | "tsx" | "jsx" | "mjs")
    )
}

fn authored() -> Result<Vec<PathBuf>> {
    let mut paths = vec![
        root().join("Cargo.toml"),
        renderer::directory().join(renderer::CODEC),
    ];
    for folder in ["src", "examples", "tests", "verification"] {
        let entries = WalkDir::new(root().join(folder))
            .into_iter()
            .filter_entry(|entry| entry.file_name() != "target");
        for entry in entries {
            let entry = entry?;
            ensure!(
                !entry.path_is_symlink(),
                "Unexpected source link {}",
                entry.path().display()
            );
            if entry.file_type().is_file() && is_source(entry.path()) {
                paths.push(entry.into_path());
            }
        }
    }
    Ok(paths)
}

fn features(bytes: &[u8], quoted: &Regex, mut emit: impl FnMut(Feature)) {
    emit(("file", crate::hex(&Sha256::digest(bytes))));
    let text = String::from_utf8_lossy(bytes);
    let lines: Vec<_> = text
        .lines()
        .map(str::trim)
        .filter(|line| line.chars().any(|c| c == '_' || c.is_alphanumeric()))
        .collect();
    for (length, kind) in [(6, "6 lines"), (9, "9 lines")] {
        for part in lines.windows(length) {
            emit((kind, part.join("\n")));
        }
    }
    for capture in quoted.captures_iter(&text) {
        if capture[1].split_whitespace().take(5).count() == 5 {
            emit(("literal", capture[1].to_owned()));
        }
    }
}

// Preserve the reviewed array encoding, including spaces after commas. A change
// in local evidence must fail even if the number of matches stays constant.
fn fingerprint(hits: &BTreeSet<Feature>) -> Result<String> {
    let mut rows = Vec::new();
    for (kind, text) in hits {
        let value = if matches!(*kind, "6 lines" | "9 lines") {
            let lines = text
                .split('\n')
                .map(serde_json::to_string)
                .collect::<Result<Vec<_>, _>>()?;
            format!("[{}]", lines.join(", "))
        } else {
            serde_json::to_string(text)?
        };
        rows.push(format!(r#"["{kind}", {value}]"#));
    }
    Ok(crate::hex(&Sha256::digest(format!(
        "[{}]",
        rows.join(", ")
    ))))
}

fn scan(reader: impl Read, mut check: impl FnMut(&[u8])) -> Result<usize> {
    let mut archive = tar::Archive::new(reader);
    let mut count = 0;
    for entry in archive.entries()? {
        let mut entry = entry?;
        let path = entry.path()?;
        if !entry.header().entry_type().is_file() || path.starts_with("vendor") || !is_source(&path)
        {
            continue;
        }
        let mut data = Vec::new();
        entry.read_to_end(&mut data)?;
        check(&data);
        count += 1;
    }
    // Git may still be writing padding after the final tar header.
    io::copy(&mut archive.into_inner(), &mut io::sink())?;
    Ok(count)
}

pub fn compare(repo: &Path) -> Result<()> {
    let quoted = Regex::new(r#""([^"\n]{25,})""#)?;
    let paths = authored()?;
    let mut local: HashMap<Feature, BTreeSet<&Path>> = HashMap::new();
    for path in &paths {
        let name = path.strip_prefix(root())?;
        features(&fs::read(path)?, &quoted, |feature| {
            local.entry(feature).or_default().insert(name);
        });
    }
    let mut git = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["archive", UPSTREAM])
        .stdout(Stdio::piped())
        .spawn()?;
    let output = git.stdout.take().context("Missing archive stream")?;
    let mut hits = BTreeSet::new();
    let result = scan(output, |bytes| {
        features(bytes, &quoted, |feature| {
            if let Some((key, _)) = local.get_key_value(&feature) {
                hits.insert(key.clone());
            }
        })
    });
    let status = git.wait()?;
    let scanned = result?;
    ensure!(status.success() && scanned > 0, "Upstream scan incomplete");
    let mut shared = json!({});
    for kind in ["file", "6 lines", "9 lines", "literal"] {
        shared[kind] = json!(hits.iter().filter(|(k, _)| *k == kind).count());
    }
    println!(
        "{}",
        json!({"revision":UPSTREAM,"authored":paths.len(),"upstream":scanned,"shared":shared})
    );
    // Print only local paths and evidence. Never export the reference text.
    for key in &hits {
        let evidence: String = format!("{key:?}").chars().take(300).collect();
        println!("{:?} {evidence}", local[key]);
    }
    let actual = fingerprint(&hits)?;
    println!("Reviewed overlap fingerprint {actual}");
    ensure!(
        actual == REVIEWED,
        "Overlaps changed and require source review"
    );
    Ok(())
}
