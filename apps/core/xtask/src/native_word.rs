//! Verify the local Word codecs used by the default builds.

use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, ensure};
use regex::Regex;
use serde::Deserialize;

const READERS: &[(&str, &str)] = &[
    ("document-reader", "crates/document/reader"),
    ("docbin", "crates/docbin"),
    ("docx", "crates/docx"),
];

fn cargo(root: &Path, subcommand: &str, offline: bool) -> Command {
    let mut command = Command::new("cargo");
    command.current_dir(root).args([subcommand, "--locked"]);
    if offline {
        command.arg("--offline");
    }
    command
}

fn run(command: &mut Command) -> Result<()> {
    let status = command
        .status()
        .with_context(|| format!("Could not start {command:?}"))?;
    ensure!(status.success(), "{command:?} exited with {status}");
    Ok(())
}

fn tree(root: &Path, selection: &[&str], edges: &str, offline: bool) -> Result<String> {
    let mut command = cargo(root, "tree", offline);
    command
        .args(selection)
        .args(["--edges", edges, "--prefix", "none", "--format", "{p}"]);
    let result = command
        .output()
        .with_context(|| format!("Could not start {command:?}"))?;
    ensure!(
        result.status.success(),
        "{command:?} exited with {}:\n{}",
        result.status,
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout).context("Cargo dependency tree was not UTF-8")
}

fn verify_sources(root: &Path, deps: &str, label: &str, required: &[(&str, &str)]) -> Result<()> {
    // A fork can retain the registry package name. Check its repository as well.
    let upstream_git = Regex::new(concat!(
        r"(?i)\((?:git\+)?(?:https?|ssh|git)://(?:[^/@\s]+@)?github\.com(?::\d+)?/",
        r"storytold/(?:craft-libs|wordcraft)(?:\.git)?[/?#)]",
    ))?;
    let mut missing: BTreeSet<_> = required.iter().map(|(name, _)| *name).collect();
    for line in deps.lines() {
        let line = line.strip_suffix(" (*)").unwrap_or(line);
        let name = line.split_whitespace().next().unwrap_or_default();
        ensure!(
            !matches!(name, "craft" | "wordcraft")
                && !name.starts_with("craft-")
                && !upstream_git.is_match(line),
            "Unexpected dependency in {label}: {line}"
        );
        if let Some((_, path)) = required.iter().find(|(package, _)| *package == name) {
            let expected = root.join(path);
            let actual = line
                .split_once(" (")
                .and_then(|(_, source)| source.strip_suffix(')'))
                .map(Path::new);
            ensure!(
                actual.is_some_and(|actual| {
                    actual == expected
                        || actual
                            .canonicalize()
                            .ok()
                            .zip(expected.canonicalize().ok())
                            .is_some_and(|(actual, expected)| actual == expected)
                }),
                "Unexpected codec source in {label}: {line}. Expected {}",
                expected.display()
            );
            missing.remove(name);
        }
    }
    ensure!(
        missing.is_empty(),
        "Missing local codecs in {label}: {}",
        missing.into_iter().collect::<Vec<_>>().join(", ")
    );
    Ok(())
}

fn verify_lockfile(input: &str) -> Result<()> {
    #[derive(Deserialize)]
    struct Lockfile {
        package: Vec<Package>,
    }

    #[derive(Deserialize)]
    struct Package {
        name: String,
    }

    // The lockfile includes optional dependencies that are absent from the default tree.
    let lockfile: Lockfile = toml::from_str(input).context("Could not parse Cargo.lock")?;
    for package in lockfile.package {
        ensure!(
            !matches!(package.name.as_str(), "craft-doc-binary" | "craft-docx"),
            "Removed Word codec is still locked: {}",
            package.name
        );
    }
    Ok(())
}

pub fn check(root: &Path, offline: bool) -> Result<()> {
    let root = root
        .canonicalize()
        .with_context(|| format!("Could not resolve {}", root.display()))?;
    let root = root.as_path();
    let lockfile = root.join("Cargo.lock");
    verify_lockfile(
        &fs::read_to_string(&lockfile)
            .with_context(|| format!("Could not read {}", lockfile.display()))?,
    )?;
    let mut host_readers = READERS.to_vec();
    host_readers.push(("pdf-export", "crates/pdf-export"));
    let host = [
        "-p",
        "skaf-docs",
        "-p",
        "skaf-docs-engine",
        "-p",
        "archive",
        "-p",
        "compound",
        "-p",
        "docbin",
        "-p",
        "document",
        "-p",
        "docx",
        "-p",
        "drawing",
        "-p",
        "equations",
        "-p",
        "flow",
        "-p",
        "font-store",
        "-p",
        "formats",
        "-p",
        "layout",
        "-p",
        "metafile",
        "-p",
        "odf",
        "-p",
        "office",
        "-p",
        "opc",
        "-p",
        "page-render",
        "-p",
        "pdf-export",
        "-p",
        "proof",
        "-p",
        "rtf",
        "-p",
        "units",
        "-p",
        "xml-tree",
        "-p",
        "export",
        "-p",
        "code-pages",
        "-p",
        "text-codecs",
    ];
    verify_sources(
        root,
        &tree(root, &host, "normal,build,dev", offline)?,
        "Docs host build and test dependencies",
        &host_readers,
    )?;
    println!("Docs host build and test dependency check passed");

    for (package, target) in [
        ("skaf-docs", None),
        ("skaf-docs-engine", None),
        ("skaf-docs-engine", Some("wasm32-unknown-unknown")),
    ] {
        let mut selection = vec!["-p", package];
        if let Some(target) = target {
            selection.extend(["--target", target]);
        }
        let label = format!("{package} ({})", target.unwrap_or("host"));
        verify_sources(
            root,
            &tree(root, &selection, "normal", offline)?,
            &label,
            READERS,
        )?;
        run(cargo(root, "check", offline).args(selection))?;
        println!("{label} uses only local Word codecs");
    }

    // The export crate uses the local DOCX package writer, without a binary Word reader.
    let mut export_readers: Vec<_> = READERS
        .iter()
        .copied()
        .filter(|(name, _)| *name != "docbin")
        .collect();
    export_readers.extend([
        ("archive", "crates/archive"),
        ("xml-tree", "crates/xml-tree"),
    ]);
    verify_sources(
        root,
        &tree(root, &["-p", "export"], "normal,dev", offline)?,
        "export",
        &export_readers,
    )?;
    println!("export uses local document converters");

    for selection in [
        &["-p", "export", "--lib"][..],
        &["-p", "docbin", "-p", "docx", "--lib"],
        &["-p", "docx", "--test", "it"],
    ] {
        run(cargo(root, "test", offline).args(selection))?;
    }
    println!("Local Word codec unit and DOCX integration tests passed");
    check_corpora(root, offline)
}

fn enabled(variable: &str) -> bool {
    env::var_os(variable).is_some_and(|value| !value.is_empty())
}

fn corpus_test(root: &Path, selection: &[&str], names: &[&str], offline: bool) -> Command {
    let mut command = cargo(root, "test", offline);
    command
        .args(selection)
        .args(["--", "--ignored", "--exact"])
        .args(names);
    command
}

fn check_corpora(root: &Path, offline: bool) -> Result<()> {
    const FORMATS: &[&str] = &["-p", "skaf-docs", "--test", "formats"];
    for (variable, selection, names) in [
        (
            "SKAF_DOCBIN_CORPUS",
            &["-p", "docbin", "--lib"][..],
            &["tests::native_build_opens_the_supported_poi_corpus"][..],
        ),
        (
            "SKAF_DOCBIN_EXTENDED_CORPUS",
            &["-p", "docbin", "--test", "import"],
            &["binary_documents_and_damaged_inputs"],
        ),
        (
            "SKAF_DOCX_EXTENDED_CORPUS",
            FORMATS,
            &["additional_word_features_survive_save_as"],
        ),
    ] {
        if enabled(variable) {
            run(&mut corpus_test(root, selection, names, offline))?;
        }
    }
    if enabled("SKAF_WORD_INPUT") {
        // Exercise a real edit and save in a temporary directory.
        let output = tempfile::Builder::new()
            .prefix("skaf-word-edit-")
            .tempdir()?;
        run(corpus_test(
            root,
            &["-p", "skaf-docs", "--test", "word_interop"],
            &["generate_word_interop_outputs"],
            offline,
        )
        .env("SKAF_WORD_OUTPUT", output.path()))?;
    }
    if enabled("SKAF_DOCX_CORPUS") {
        run(&mut corpus_test(
            root,
            FORMATS,
            &["external_docx_edits_survive_save_as"],
            offline,
        ))?;
    }
    if enabled("SKAF_WORD_CORPUS") {
        run(&mut corpus_test(
            root,
            FORMATS,
            &[
                "external_office_packages_preserve_all_bytes",
                "external_office_packages_editable_copies",
            ],
            offline,
        ))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requires_the_exact_local_codec_path() {
        let root = Path::new("workspace with spaces");
        let packages = [("archive", "crates/archive")];
        let local = "archive v0.1.0";
        let expected = root.join(packages[0].1);
        let line = format!("{local} ({})", expected.display());
        verify_sources(root, &line, "export", &packages).unwrap();
        verify_sources(root, &format!("{line} (*)"), "export", &packages).unwrap();

        for rejected in [
            String::new(),
            format!("{local} (other/archive)"),
            local.into(),
            format!("{line}\ncraft-markdown v0.1.0"),
            format!("{line}\ncraft-zip v0.1.0 ({})", expected.display()),
        ] {
            assert!(
                verify_sources(root, &rejected, "export", &packages).is_err(),
                "{rejected}"
            );
        }
    }

    #[test]
    fn rejects_original_git_sources_even_under_other_package_names() {
        let root = Path::new(".");
        for rejected in [
            "craft v0.1.0",
            "wordcraft v0.2.0",
            "krilla v0.8.2 (https://github.com/storytold/craft-libs?rev=a#b)",
            "renderer v1.0.0 (ssh://git@github.com/StoryTold/WordCraft.git#abc)",
            "helper v1.0.0 (git+https://github.com/storytold/craft-libs?branch=x)",
        ] {
            assert!(
                verify_sources(root, rejected, "test", &[]).is_err(),
                "{rejected}"
            );
        }

        for allowed in [
            "krilla v0.8.2",
            "helper v1.0.0 (https://github.com/another/craft-libs)",
            "helper v1.0.0 (https://github.com/storytold/wordcraft-tools)",
            "skaf-docs v0.1.0 (/local/storytold/wordcraft)",
        ] {
            verify_sources(root, allowed, "test", &[]).unwrap();
        }
    }

    #[test]
    fn rejects_retired_codecs_even_if_only_in_the_lockfile() {
        verify_lockfile("[[package]]\nname = 'docx'\n").unwrap();
        for retired in ["craft-doc-binary", "craft-docx"] {
            let lock = format!("[[package]]\nname = \"{retired}\"\n");
            assert!(verify_lockfile(&lock).is_err(), "{retired}");
        }
    }
}
