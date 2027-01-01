//! Compare public commands and wire schemas against the pinned executable.
use crate::{baseline::Baseline, checked, compare_sources, digest, renderer, repo_root, root, run};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};
use walkdir::WalkDir;

const REGISTRY: &str = "registry+https://github.com/rust-lang/crates.io-index";

// Scan for project-specific provenance. The CLI itself exposes automation
// commands, and ordinary dependency notices use the word "platform".
pub(crate) const DESKTOP_MARKERS: &[&str] = &[
    "artcraft",
    "pdfcraft",
    "storytold/",
    "craft-libs",
    "skaf-engine",
    "skaf_engine",
    "skaf-pdf-engine",
    "skaf_pdf_engine",
    "skaf-automation",
    "skaf_automation",
    "skaf-platform",
    "skaf_platform",
];

pub fn build_candidate(target: &str, release: bool) -> Result<PathBuf> {
    // Cargo's encoded separator preserves checkout paths containing spaces.
    let mut flags: Vec<String> = match env::var("CARGO_ENCODED_RUSTFLAGS") {
        Ok(flags) => flags
            .split('\x1f')
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect(),
        Err(_) => env::var("RUSTFLAGS")
            .unwrap_or_default()
            .split_whitespace()
            .map(String::from)
            .collect(),
    };
    let home = env::home_dir().context("No home directory")?;
    for (source, logical) in [
        (home.as_path(), "/build/home"),
        (repo_root(), "/build/source"),
        // Preserve the logical source path used by the qualification build.
        (root(), "/build/source/cli"),
    ] {
        flags.push(format!(
            "--remap-path-prefix={}={logical}",
            source.display()
        ));
    }
    let mut command = Command::new("cargo");
    command
        .current_dir(root())
        .env("CARGO_ENCODED_RUSTFLAGS", flags.join("\x1f"))
        .args([
            "build",
            "--profile",
            if release { "release" } else { "dev" },
            "--target",
            target,
            "--locked",
            "--offline",
            "--manifest-path",
        ])
        .arg(root().join("Cargo.toml"))
        .arg("--message-format=json-render-diagnostics");
    if !release {
        command.env("CARGO_PROFILE_DEV_DEBUG", "0");
    }
    let mut binaries = Vec::new();
    for line in checked(&mut command, 1800)?.lines() {
        let entry: Value = serde_json::from_str(line)?;
        if entry["reason"] == "compiler-artifact"
            && entry["target"]["name"] == "skaf-cli"
            && entry["target"]["kind"]
                .as_array()
                .is_some_and(|kinds| kinds.iter().any(|k| k == "bin"))
            && let Some(path) = entry["executable"].as_str()
        {
            binaries.push(PathBuf::from(path));
        }
    }
    ensure!(
        binaries.len() == 1,
        "Expected one executable from the standalone manifest"
    );
    Ok(binaries[0].canonicalize()?)
}

fn verify_identity(
    reference: &Path,
    candidate: &Path,
    target: &str,
    baseline: &str,
    build: impl FnOnce() -> Result<PathBuf>,
) -> Result<Value> {
    let original = digest(reference)?;
    ensure!(
        original == baseline,
        "Reference digest differs from the recorded baseline"
    );
    let supplied = digest(candidate)?;
    ensure!(
        supplied != original,
        "Reference and candidate have identical contents"
    );
    ensure!(
        supplied == digest(build()?)?,
        "Candidate does not match the locked release build for this target"
    );
    Ok(
        json!({"target":target,"reference_sha256":original,"candidate_sha256":supplied,"lockfile_sha256": digest(root().join("Cargo.lock"))?}),
    )
}

pub fn help_commands(executable: &Path) -> Result<BTreeSet<String>> {
    help_commands_for(executable, "skaf-cli")
}

fn help_commands_for(executable: &Path, name: &str) -> Result<BTreeSet<String>> {
    let output = run(Command::new(executable).arg("--help"))?;
    let commands: BTreeSet<_> = output
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let (program, command) = (words.next()?, words.next()?);
            (program == name && !command.starts_with('-')).then(|| command.to_owned())
        })
        .collect();
    ensure!(!commands.is_empty(), "Empty CLI help inventory");
    Ok(commands)
}

fn wire_schema(schema: &mut Value) -> Result<()> {
    let Some(fields) = schema.as_object_mut() else {
        return Ok(());
    };
    fields.retain(|k, _| !matches!(k.as_str(), "description" | "$comment" | "examples"));
    for (key, value) in fields {
        match key.as_str() {
            "properties" | "patternProperties" | "$defs" | "dependentSchemas" => {
                for subschema in value
                    .as_object_mut()
                    .context("Expected schema properties")?
                    .values_mut()
                {
                    wire_schema(subschema)?;
                }
            }
            "allOf" | "anyOf" | "oneOf" | "prefixItems" => {
                for subschema in value
                    .as_array_mut()
                    .context("Expected list of subschemas")?
                {
                    wire_schema(subschema)?;
                }
            }
            "items" | "additionalProperties" | "not" | "if" | "then" | "else" | "contains" => {
                wire_schema(value)?
            }
            "required" => {
                let fields = value.as_array_mut().context("Expected required fields")?;
                ensure!(
                    fields.iter().all(Value::is_string),
                    "Invalid required field"
                );
                fields.sort_by(|a, b| a.as_str().cmp(&b.as_str()));
            }
            _ => {}
        }
    }
    Ok(())
}

fn entries(path: &Path) -> Result<Vec<Value>> {
    Ok(serde_json::from_str(
        &run(Command::new(path).arg("tools"))?,
    )?)
}

fn index(entries: &[Value]) -> Result<BTreeMap<String, Value>> {
    let mut tools = BTreeMap::new();
    for entry in entries {
        let name = entry["name"].as_str().context("Missing tool name")?;
        let mut schema = entry.get("input_schema").context("Missing schema")?.clone();
        wire_schema(&mut schema)?;
        let command = entry.get("command").context("Missing command")?;
        let read_only = entry["read_only"].as_bool().context("Missing read_only")?;
        let contract = json!({"input_schema":schema,"command":command,"read_only":read_only});
        ensure!(
            tools.insert(name.to_owned(), contract).is_none(),
            "duplicate tool {name}"
        );
    }
    ensure!(!tools.is_empty(), "Empty registry");
    Ok(tools)
}

#[cfg(unix)]
pub fn registry(executable: &Path) -> Result<BTreeMap<String, Value>> {
    index(&entries(executable)?)
}

pub fn source_inventory() -> Result<Value> {
    let mut files = vec![
        root().join("Cargo.toml"),
        root().join("Cargo.lock"),
        renderer::directory().join(renderer::CODEC),
    ];
    for folder in ["src", "tests", "examples"] {
        for entry in WalkDir::new(root().join(folder))
            .follow_root_links(false)
            .sort_by_file_name()
        {
            let entry = entry?;
            ensure!(
                !entry.path_is_symlink(),
                "Unexpected source link {}",
                entry.path().display()
            );
            if entry.file_type().is_file()
                && matches!(
                    entry.path().extension().and_then(|ext| ext.to_str()),
                    Some("rs" | "js" | "py" | "ttf" | "json")
                )
            {
                files.push(entry.into_path());
            }
        }
    }
    let mut hashes = BTreeMap::new();
    let mut findings = Vec::new();
    for path in files {
        let relative = path
            .strip_prefix(root())?
            .to_str()
            .context("Invalid source filename")?
            .replace(std::path::MAIN_SEPARATOR, "/");
        ensure!(
            !path.is_symlink() && path.canonicalize()?.starts_with(root()),
            "Unexpected source link {relative}"
        );
        let mut bytes = fs::read(&path)?;
        hashes.insert(relative.clone(), digest(&path)?);
        bytes.make_ascii_lowercase();
        let contents = String::from_utf8_lossy(&bytes);
        for marker in DESKTOP_MARKERS {
            if contents.contains(marker) {
                findings.push(format!("{relative} contains {marker}"));
            }
        }
    }
    Ok(json!({"sha256":hashes,"findings":findings}))
}

pub fn dependency_check(target: &str) -> Result<Value> {
    let lock: toml::Value = toml::from_str(&fs::read_to_string(root().join("Cargo.lock"))?)?;
    let packages = lock["package"].as_array().context("Invalid lockfile")?;
    let manifest = root().join("Cargo.toml");
    let metadata: Value = serde_json::from_str(&run(Command::new("cargo")
        .current_dir(root())
        .args([
            "metadata",
            "--locked",
            "--offline",
            "--format-version=1",
            "--manifest-path",
        ])
        .arg(&manifest))?)?;
    let local: Vec<_> = metadata["packages"]
        .as_array()
        .context("Missing metadata packages")?
        .iter()
        .filter(|p| p["source"].is_null() && p["id"] != metadata["resolve"]["root"])
        .collect();
    ensure!(
        local.len() == 1,
        "Expected exactly one reviewed local dependency"
    );
    let tree_hash = renderer::verify_manifest(local[0])?;
    let mut unexpected = BTreeSet::new();
    for package in packages {
        let name = package["name"].as_str().context("Missing package name")?;
        let version = package["version"].as_str().context("Missing version")?;
        let source = package.get("source").and_then(toml::Value::as_str);
        if source.is_none()
            && (name == "skaf-cli" || (name == "pdfcer-3d" && version == renderer::VERSION))
        {
            continue;
        }
        let checksum = package
            .get("checksum")
            .and_then(toml::Value::as_str)
            .unwrap_or_default();
        if source != Some(REGISTRY)
            || checksum.len() != 64
            || !checksum.bytes().all(|b| b.is_ascii_hexdigit())
        {
            unexpected.insert(format!("{name} {version} ({})", source.unwrap_or("local")));
        }
    }
    let tree = run(Command::new("cargo")
        .current_dir(root())
        .args(["tree", "--locked", "--offline", "--manifest-path"])
        .arg(manifest)
        .args([
            "--target",
            target,
            "--edges",
            "normal,build,dev",
            "--prefix",
            "none",
            "--format",
            "{p}",
        ]))?;
    for line in tree.lines() {
        let lower = line.to_ascii_lowercase();
        if matches!(
            lower.split_whitespace().next(),
            Some("automation" | "platform")
        ) || DESKTOP_MARKERS.iter().any(|m| lower.contains(m))
        {
            unexpected.insert(line.to_owned());
        }
    }
    Ok(
        json!({"target":target,"renderer_tree_sha256":tree_hash,"lockfile_dependencies":packages.len()-1,"unexpected_sources":unexpected}),
    )
}

pub fn verify(
    reference: &Path,
    candidate: &Path,
    upstream: &Path,
    upstream_source: &Path,
    target: &str,
) -> Result<Value> {
    let baseline = Baseline::load()?;
    ensure!(
        baseline.target == target,
        "Target does not match the approved baseline"
    );
    let identity = verify_identity(
        reference,
        candidate,
        target,
        &baseline.reference_sha256,
        || build_candidate(target, true),
    )?;
    let original_commands = help_commands(reference)?;
    let candidate_commands = help_commands(candidate)?;
    ensure!(
        original_commands == baseline.reviewed_commands,
        "Regression reference commands changed"
    );
    let original = index(&entries(reference)?)?;
    let supplied = entries(candidate)?;
    let current = index(&supplied)?;
    let mut reviewed = baseline.tools()?;
    for tool in reviewed.values_mut() {
        wire_schema(
            tool.get_mut("input_schema")
                .context("Missing reviewed schema")?,
        )?;
    }
    ensure!(
        current == reviewed && original == reviewed,
        "CLI tools differ from the approved contract"
    );

    ensure!(
        digest(upstream)? == baseline.upstream_sha256,
        "Unrecognized upstream comparison executable"
    );
    let upstream_commands = help_commands_for(upstream, "pdfcraft-cli")?;
    ensure!(
        upstream_commands
            == baseline
                .reviewed_commands
                .union(&baseline.upstream_only_commands)
                .cloned()
                .collect(),
        "Unexpected upstream command differences"
    );
    let upstream_entries = entries(upstream)?;
    let mut upstream_tools = index(&upstream_entries)?;
    for name in &baseline.skaf_author_defaults {
        let author = upstream_tools
            .get_mut(name)
            .and_then(|tool| tool.pointer_mut("/input_schema/properties/author"))
            .and_then(Value::as_object_mut)
            .with_context(|| format!("Missing upstream author schema for {name}"))?;
        ensure!(
            author.insert("default".to_owned(), json!("User")).is_none(),
            "Upstream author default changed for {name}"
        );
    }
    ensure!(
        upstream_tools == reviewed,
        "Unexpected upstream schema differences"
    );
    compare_sources::compare(upstream_source)?;
    ensure!(
        digest(upstream)? == baseline.upstream_sha256,
        "Upstream executable changed during verification"
    );
    let descriptions: BTreeSet<_> = upstream_entries
        .iter()
        .map(|entry| {
            entry["description"]
                .as_str()
                .map(str::trim)
                .context("Missing description")
        })
        .collect::<Result<_>>()?;
    let mut repeated = BTreeSet::new();
    for entry in &supplied {
        if descriptions.contains(
            entry["description"]
                .as_str()
                .context("Missing description")?
                .trim(),
        ) {
            repeated.insert(entry["name"].as_str().context("Missing tool name")?);
        }
    }
    let sources = source_inventory()?;
    let missing_commands: Vec<_> = original_commands.difference(&candidate_commands).collect();
    let extra_commands: Vec<_> = candidate_commands.difference(&original_commands).collect();
    let missing_tools: Vec<_> = original
        .keys()
        .filter(|name| !current.contains_key(*name))
        .collect();
    let extra_tools: Vec<_> = current
        .keys()
        .filter(|name| !original.contains_key(*name))
        .collect();
    let changed: Vec<_> = original
        .keys()
        .filter(|name| {
            current
                .get(*name)
                .is_some_and(|value| *value != original[*name])
        })
        .collect();
    let dependencies = dependency_check(target)?;
    ensure!(
        digest(candidate)? == identity["candidate_sha256"]
            && digest(reference)? == identity["reference_sha256"],
        "Executable changed during verification"
    );
    println!(
        "Commands: {} missing, {} extra",
        missing_commands.len(),
        extra_commands.len()
    );
    println!(
        "Tools: {}/{}, {} extra, {} changed contracts",
        current.len(),
        original.len(),
        extra_tools.len(),
        changed.len()
    );
    println!(
        "Dependencies for {target}: {} unexpected sources",
        dependencies["unexpected_sources"]
            .as_array()
            .context("Missing sources")?
            .len()
    );
    println!(
        "First-party files: {}, {} markers, {} identical tool descriptions",
        sources["sha256"]
            .as_object()
            .context("Missing inventory")?
            .len(),
        sources["findings"]
            .as_array()
            .context("Missing findings")?
            .len(),
        repeated.len()
    );
    Ok(
        json!({"identity":identity,"baseline":baseline.identity(),"provenance":baseline.provenance(),"source_inventory":sources,"repeated_tool_descriptions":repeated,
        "candidate_tools":current.keys().collect::<Vec<_>>(),"reference_commands":original_commands,
        "missing_commands":missing_commands,"extra_commands":extra_commands,"reference_tool_count":original.len(),
        "candidate_tool_count":current.len(),"missing_tools":missing_tools,"extra_tools":extra_tools,
        "changed_tool_contracts":changed,"dependencies":dependencies}),
    )
}

pub fn passed(report: &Value) -> bool {
    [
        "missing_commands",
        "extra_commands",
        "missing_tools",
        "extra_tools",
        "changed_tool_contracts",
        "repeated_tool_descriptions",
    ]
    .iter()
    .map(|key| &report[*key])
    .chain([
        &report["dependencies"]["unexpected_sources"],
        &report["source_inventory"]["findings"],
    ])
    .all(|value| value.as_array().is_some_and(Vec::is_empty))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(original: &[u8], supplied: &[u8]) -> Result<Value> {
        let temp = tempfile::tempdir()?;
        let reference = temp.path().join("reference");
        let candidate = temp.path().join("candidate");
        let built = temp.path().join("built");
        fs::write(&reference, b"fixture reference")?;
        let expected = digest(&reference)?;
        fs::write(&reference, original)?;
        fs::write(&candidate, supplied)?;
        fs::write(&built, b"independent build")?;
        let identity = verify_identity(&reference, &candidate, "fixture", &expected, || {
            Ok(built.clone())
        })?;
        assert_eq!(identity["candidate_sha256"], digest(&built)?);
        Ok(identity)
    }

    #[test]
    fn reference_copy_is_rejected_even_under_a_different_path() {
        let err = fixture(b"fixture reference", b"fixture reference").unwrap_err();
        assert!(err.to_string().contains("identical"));
    }

    #[test]
    fn unrelated_build_is_rejected() {
        let err = fixture(b"fixture reference", b"unrelated executable").unwrap_err();
        assert!(err.to_string().contains("locked release"));
    }

    #[test]
    fn changed_reference_is_rejected() {
        let err = fixture(b"replaced reference", b"independent build").unwrap_err();
        assert!(err.to_string().contains("baseline"));
    }

    #[test]
    fn package_digest_tracks_the_built_file() -> Result<()> {
        let result = fixture(b"fixture reference", b"independent build")?;
        assert_eq!(result["target"], "fixture");
        Ok(())
    }

    #[test]
    fn description_as_a_property_is_a_wire_field() -> Result<()> {
        let mut schema = json!({"description":"prose", "properties":{"description":{"type":"string", "$comment":"ignored"}},
            "oneOf":[{"required":["z","a"],"examples":[]}],"const":{"description":"literal"}});
        wire_schema(&mut schema)?;
        assert_eq!(
            schema,
            json!({"properties":{"description":{"type":"string"}},"oneOf":[{"required":["a","z"]}],"const":{"description":"literal"}})
        );
        Ok(())
    }

    #[test]
    fn duplicate_ids_are_not_collapsed_into_a_set() {
        let entry = json!({"name":"same","read_only":true,"command":null,"input_schema":{}});
        let err = index(&[entry.clone(), entry]).unwrap_err();
        assert!(err.to_string().contains("duplicate"));
    }
}
