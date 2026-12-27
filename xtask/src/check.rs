use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use serde::Deserialize;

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
    for (name, boundary) in [
        ("ui", Boundary::SharedUi),
        ("skaf-docs", Boundary::Headless),
        ("skaf-sheets", Boundary::Headless),
        ("skaf-slides", Boundary::Headless),
    ] {
        metadata.check(root, name, boundary)?;
    }
    println!("Desktop package boundaries passed");

    for (directory, args) in [
        ("xtask", &["fmt", "--all", "--check"][..]),
        ("xtask", &["test", "--locked"][..]),
    ] {
        check_cargo(&root.join(directory), args, offline)?;
    }
    if full {
        for (directory, args) in [
            ("", &["fmt", "--all", "--check"][..]),
            (
                "",
                &[
                    "clippy",
                    "--locked",
                    "--workspace",
                    "--all-targets",
                    "--all-features",
                    "--",
                    "-D",
                    "warnings",
                ][..],
            ),
            ("", &["test", "--locked", "--workspace"][..]),
            ("cli", &["test", "--locked", "--workspace"][..]),
            ("cli/verification", &["test", "--locked"][..]),
        ] {
            check_cargo(&root.join(directory), args, offline)?;
        }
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
    SharedUi,
    Headless,
}

impl Boundary {
    fn rejects(self, root: &Path, dependency: &Dependency) -> bool {
        match self {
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

impl Metadata {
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
            package("skaf-docs", &root.path().join("editors/docs"), vec![
                dependency("helper", "normal", Some(helper)),
            ]),
            package("skaf-sheets", &root.path().join("editors/sheets"), vec![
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
        metadata.check(root.path(), "skaf-sheets", Boundary::Headless)?;
        Ok(())
    }
}
