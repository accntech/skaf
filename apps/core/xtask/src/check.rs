use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;

const SHELL_PATH: &str = "editors/shell";

pub(super) fn run(root: &Path, full: bool, offline: bool) -> Result<()> {
    super::patches::prepare(root, offline, false)?;
    let mut metadata = cargo(
        root,
        &["metadata", "--locked", "--no-deps", "--format-version", "1"],
        offline,
    );
    let output = metadata.output().context("Cannot read Cargo metadata")?;
    if !output.status.success() {
        bail!(
            "Cargo metadata failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let metadata: Metadata = serde_json::from_slice(&output.stdout)?;
    metadata.check_layers(root)?;
    metadata.check_ranks()?;
    for (name, boundary) in [
        ("ui", Boundary::SharedUi),
        ("desktop-shell", Boundary::SharedUi),
        ("skaf-docs-ui", Boundary::DocsUi),
        ("skaf-docs", Boundary::Headless),
        ("skaf-sheets-engine", Boundary::Headless),
        ("skaf-slides-engine", Boundary::Headless),
    ] {
        metadata.check(root, name, boundary)?;
    }
    println!("Desktop package boundaries passed");

    if full {
        let workspaces = [
            "",
            "cli",
            "cli/verification",
            "cli/verification/prc",
            "xtask",
        ];
        for workspace in workspaces {
            check_cargo(&root.join(workspace), &["fmt", "--all", "--check"], offline)?;
        }
        for workspace in workspaces {
            check_cargo(
                &root.join(workspace),
                &[
                    "clippy",
                    "--locked",
                    "--workspace",
                    "--all-targets",
                    "--all-features",
                    "--",
                    "-D",
                    "warnings",
                ],
                offline,
            )?;
            check_cargo(
                &root.join(workspace),
                &["test", "--locked", "--workspace"],
                offline,
            )?;
        }
        super::native_word::check(root, offline)?;
    } else {
        let bootstrap = root.join("xtask");
        check_cargo(&bootstrap, &["fmt", "--all", "--check"], offline)?;
        check_cargo(&bootstrap, &["test", "--locked"], offline)?;
    }
    Ok(())
}

fn cargo(directory: &Path, args: &[&str], offline: bool) -> Command {
    let mut command = Command::new("cargo");
    command.current_dir(directory).args(args);
    if offline {
        command.env("CARGO_NET_OFFLINE", "true");
    }
    command
}

fn check_cargo(directory: &Path, args: &[&str], offline: bool) -> Result<()> {
    println!("cargo {} ({})", args.join(" "), directory.display());
    let status = cargo(directory, args, offline)
        .status()
        .context("Cannot start Cargo")?;
    if !status.success() {
        bail!(
            "cargo {} failed in {} ({status})",
            args.join(" "),
            directory.display()
        );
    }
    Ok(())
}

#[derive(Deserialize)]
struct Metadata {
    packages: Vec<Package>,
}

#[derive(Deserialize)]
struct Package {
    name: String,
    manifest_path: PathBuf,
    dependencies: Vec<Dependency>,
}

#[derive(Deserialize)]
struct Dependency {
    name: String,
    kind: Option<String>,
    path: Option<PathBuf>,
}

#[derive(Clone, Copy)]
enum Boundary {
    DocsUi,
    SharedUi,
    Headless,
}

impl Boundary {
    fn rejects(self, root: &Path, dependency: &Dependency) -> bool {
        match self {
            Self::DocsUi => {
                matches!(dependency.name.as_str(), "skaf-pdf" | "skaf-pdf-engine")
                    || dependency.path.as_ref().is_some_and(|path| {
                        path.starts_with(root.join("editors/pdf"))
                            || path.starts_with(root.join("engines/pdf"))
                    })
            }
            Self::SharedUi => dependency.path.as_ref().is_some_and(|path| {
                path.starts_with(root.join("engines")) || path.starts_with(root.join("editors"))
            }),
            Self::Headless => {
                matches!(dependency.name.as_str(), "ui" | "gpui")
                    || dependency.name.starts_with("gpui-")
                    || dependency.name.starts_with("gpui_")
            }
        }
    }
}

// A strict ordering for every workspace member, including optional and
// target-specific production dependencies. Use more ranks for the Office
// codecs than for the PDF stack so every edge must point downwards.
fn rank(name: &str) -> Result<u8> {
    Ok(match name {
        "confined-files" | "compound" | "code-pages" | "units" | "xml-tree" | "archive"
        | "font-pack" | "text-codecs" | "proof" | "skaf-search" | "model" | "geom" | "testkit"
        | "compare" | "office-formats" | "oracle" | "js" | "ui" | "platform" | "prc-render" => 0,
        "font-store" | "fonts" => 1,
        "document" | "office" | "opc" | "metafile" | "a11y" | "annot" | "render" | "xfa"
        | "organize" | "forms" | "ocr" | "preflight" | "print" => 2,
        "equations" | "drawing" | "layout" | "edit" | "measure" | "optimize" | "sign" | "xfdf"
        | "desktop-shell" => 3,
        "document-reader" | "page-render" | "pdf-export" | "audit" | "redact" => 4,
        "docx" | "flow" => 5,
        "docbin" | "odf" | "rtf" => 6,
        "formats" | "export" => 7,
        "skaf-docs-engine" | "skaf-sheets-engine" | "skaf-slides-engine" => 8,
        "skaf-docs" | "skaf-slides" => 9,
        "create" | "skaf-docs-ui" | "skaf-sheets" => 10,
        "skaf-pdf-engine" => 11,
        "desktop-control" => 12,
        "skaf-mcp" | "skaf-pdf" => 13,
        "skaf" => 14,
        _ => bail!("Assign a dependency rank to workspace package {name}"),
    })
}

impl Metadata {
    fn check_ranks(&self) -> Result<()> {
        let members = self
            .packages
            .iter()
            .map(|p| (p.manifest_path.as_path(), p))
            .collect::<std::collections::HashMap<_, _>>();
        for source in &self.packages {
            let level = rank(&source.name)?;
            for dependency in source
                .dependencies
                .iter()
                .filter(|dep| dep.kind.as_deref() != Some("dev"))
            {
                let Some(path) = &dependency.path else {
                    continue;
                };
                let Some(target) = members.get(path.join("Cargo.toml").as_path()) else {
                    continue;
                };
                let lower = rank(&target.name)?;
                ensure!(
                    level > lower,
                    "Workspace dependency must point to a lower rank: {} ({level}) -> {} ({lower})",
                    source.name,
                    target.name
                );
            }
        }
        Ok(())
    }

    fn check_layers(&self, root: &Path) -> Result<()> {
        let app = root.join("app");
        let mcp = root.join("mcp");
        let editors = root.join("editors");
        let engines = root.join("engines");
        let crates = root.join("crates");
        let shell = root.join(SHELL_PATH);
        let shared_ui = crates.join("ui");
        let is_desktop = |path: &Path| path.starts_with(&shared_ui) || path.starts_with(&editors);
        for package in &self.packages {
            for dependency in package
                .dependencies
                .iter()
                .filter(|dependency| dependency.kind.as_deref() != Some("dev"))
            {
                if !is_desktop(&package.manifest_path) && !package.manifest_path.starts_with(&app) {
                    ensure!(
                        !Boundary::Headless.rejects(root, dependency),
                        "Headless package boundary violated: {} -> {}",
                        package.name,
                        dependency.name
                    );
                }
                let Some(path) = dependency.path.as_deref() else {
                    continue;
                };
                // Entry points are leaves. Backends cannot depend
                // on editor packages, and engines cannot directly couple to another engine.
                let allowed = if package.manifest_path.starts_with(&engines)
                    || package.manifest_path.starts_with(&shared_ui)
                {
                    !path.starts_with(&app) && !is_desktop(path) && !path.starts_with(&engines)
                } else if package.manifest_path.starts_with(&crates)
                    || package.manifest_path.starts_with(&shell)
                {
                    !path.starts_with(&app)
                        && !path.starts_with(&editors)
                        && (is_desktop(&package.manifest_path) || !is_desktop(path))
                        && (!path.starts_with(&engines)
                            || matches!(package.name.as_str(), "skaf-docs" | "desktop-control"))
                } else {
                    !path.starts_with(&app)
                };
                ensure!(
                    allowed
                        && (!path.starts_with(&mcp) || package.manifest_path.starts_with(&app))
                        && (!package.manifest_path.starts_with(&mcp) || !is_desktop(path)),
                    "Desktop package boundary violated: {} -> {}",
                    package.name,
                    dependency.name
                );
            }
        }
        Ok(())
    }

    fn check(&self, root: &Path, name: &str, boundary: Boundary) -> Result<()> {
        let package = self
            .packages
            .iter()
            .find(|package| package.name == name)
            .with_context(|| format!("Cargo metadata is missing {name}"))?;
        self.visit(
            root,
            package,
            boundary,
            &mut HashSet::new(),
            &mut vec![name],
        )
    }

    fn visit<'a>(
        &'a self,
        root: &Path,
        package: &'a Package,
        boundary: Boundary,
        seen: &mut HashSet<&'a Path>,
        chain: &mut Vec<&'a str>,
    ) -> Result<()> {
        if !seen.insert(&package.manifest_path) {
            return Ok(());
        }
        // Include optional and target-specific declarations. Dev dependencies
        // can use GPUI for fixtures without putting it in production packages.
        for dependency in package
            .dependencies
            .iter()
            .filter(|dep| dep.kind.as_deref() != Some("dev"))
        {
            chain.push(&dependency.name);
            if boundary.rejects(root, dependency) {
                bail!("Desktop package boundary violated: {}", chain.join(" -> "));
            }
            if let Some(path) = &dependency.path {
                let manifest = path.join("Cargo.toml");
                if let Some(local) = self.packages.iter().find(|p| p.manifest_path == manifest) {
                    self.visit(root, local, boundary, seen, chain)?;
                }
            }
            chain.pop();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rejects_peer_and_upward_build_edges_and_unassigned_packages() {
        assert!(rank("unassigned").is_err());
        for (from, to, kind, allowed) in [
            ("fonts", "font-pack", "normal", true),
            ("fonts", "font-store", "normal", false),
            ("xml-tree", "docx", "build", false),
            ("xml-tree", "docx", "dev", true),
        ] {
            let metadata = Metadata {
                packages: vec![
                    Package {
                        name: from.into(),
                        manifest_path: PathBuf::from(from).join("Cargo.toml"),
                        dependencies: vec![Dependency {
                            name: to.into(),
                            kind: Some(kind.into()),
                            path: Some(to.into()),
                        }],
                    },
                    Package {
                        name: to.into(),
                        manifest_path: PathBuf::from(to).join("Cargo.toml"),
                        dependencies: vec![],
                    },
                ],
            };
            assert_eq!(metadata.check_ranks().is_ok(), allowed);
        }
    }

    #[test]
    fn checks_normal_build_and_optional_dependencies_between_layers() {
        let root = Path::new("workspace");
        for (source, target, kind, expected) in [
            ("crates/create", "editors/pdf", None, false),
            ("crates/create", "editors/pdf", Some("dev"), true),
            ("crates/create", "engines/pdf", None, false),
            ("crates/create", SHELL_PATH, None, false),
            (SHELL_PATH, "crates/ui", None, true),
            (SHELL_PATH, "editors/sheets", None, false),
            ("crates/ui", SHELL_PATH, None, false),
            ("crates/automation", "engines/pdf", None, false),
            ("engines/docs", "engines/pdf", Some("build"), false),
            ("engines/pdf", "crates/create", None, true),
            ("editors/pdf", "app", None, false),
            ("app", "editors/pdf", None, true),
            ("app", "mcp", None, true),
            ("editors/pdf", "mcp", None, false),
            ("mcp", "editors/pdf", None, false),
            ("crates/desktop-control", "engines/pdf", None, true),
            ("crates/desktop-control", "editors/pdf", None, false),
        ] {
            let metadata = Metadata {
                packages: vec![Package {
                    name: source.rsplit('/').next().unwrap_or(source).to_owned(),
                    manifest_path: root.join(source).join("Cargo.toml"),
                    dependencies: vec![Dependency {
                        name: target.to_owned(),
                        kind: kind.map(str::to_owned),
                        path: Some(root.join(target)),
                    }],
                }],
            };
            assert_eq!(
                metadata.check_layers(root).is_ok(),
                expected,
                "{source} -> {target}"
            );
        }
    }

    #[test]
    fn docs_ui_cannot_reach_the_pdf_host_or_engine_through_a_helper() -> Result<()> {
        let root = Path::new("/workspace");
        let helper = root.join("crates/helper");
        for (target, path) in [
            ("skaf-pdf", "editors/pdf"),
            ("skaf-pdf-engine", "engines/pdf"),
        ] {
            let metadata: Metadata = serde_json::from_value(json!({"packages": [
                {"name": "skaf-docs-ui", "manifest_path": root.join("editors/docs/Cargo.toml"),
                 "dependencies": [{"name":"helper", "path":helper}]},
                {"name": "helper", "manifest_path": helper.join("Cargo.toml"),
                 "dependencies": [{"name":target, "kind":"build", "path":root.join(path)}]}
            ]}))?;
            let error = metadata
                .check(root, "skaf-docs-ui", Boundary::DocsUi)
                .unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains(&format!("skaf-docs-ui -> helper -> {target}"))
            );
        }
        Ok(())
    }

    #[test]
    fn reports_transitive_boundaries_and_allows_dev_dependencies() -> Result<()> {
        let root = tempfile::tempdir()?;
        let package = |name, path: &Path, dependencies| {
            json!({
                "name": name, "manifest_path": path.join("Cargo.toml"), "dependencies": dependencies
            })
        };
        let dependency = |name, kind, path: Option<PathBuf>| {
            json!({
                "name": name, "kind": kind, "path": path
            })
        };
        let helper = root.path().join("crates/helper");
        let engine = root.path().join("engines/docs");
        let metadata: Metadata = serde_json::from_value(json!({"packages": [
            package("ui", &root.path().join("crates/ui"), vec![
                dependency("helper", "normal", Some(helper.clone())),
            ]),
            package("helper", &helper, vec![
                dependency("skaf-docs-engine", "build", Some(engine)),
                dependency("gpui-component", "normal", None),
            ]),
            package("skaf-docs", &root.path().join("crates/docs-controller"), vec![
                dependency("helper", "normal", Some(helper)),
            ]),
            package("skaf-sheets-engine", &root.path().join("engines/sheets"), vec![
                dependency("gpui", "dev", None),
            ]),
        ]}))?;
        let ui = metadata
            .check(root.path(), "ui", Boundary::SharedUi)
            .unwrap_err();
        assert!(ui.to_string().contains("ui -> helper -> skaf-docs-engine"));
        let headless = metadata
            .check(root.path(), "skaf-docs", Boundary::Headless)
            .unwrap_err();
        assert!(
            headless
                .to_string()
                .contains("skaf-docs -> helper -> gpui-component")
        );
        metadata.check(root.path(), "skaf-sheets-engine", Boundary::Headless)?;
        Ok(())
    }
}
