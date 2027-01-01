//! Collect notices for native build dependencies and bundled assets.

mod components;

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::LazyLock;

use anyhow::{Context, Result, bail, ensure};
use regex::Regex;
use serde::Deserialize;

static NOTICE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)^(?:unlicen[cs]e|licen[cs]es?|copying|copyright|notices?|authors|third.party|",
        r"patents|attribution|acknowledg(?:e)?ments?|contributors)(?:$|[._-])"
    ))
    .expect("valid notice filename pattern")
});

static TREE_GIT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\(https?://.+#([0-9a-f]{8})\)").expect("valid Cargo tree Git source pattern")
});

#[derive(Deserialize)]
struct Metadata {
    packages: Vec<Package>,
    workspace_members: HashSet<String>,
}

#[derive(Deserialize)]
struct Package {
    id: String,
    name: String,
    version: String,
    source: Option<String>,
    manifest_path: PathBuf,
    license: Option<String>,
    license_file: Option<PathBuf>,
    repository: Option<String>,
}

impl Package {
    fn directory(&self) -> Result<&Path> {
        self.manifest_path
            .parent()
            .with_context(|| format!("invalid manifest path for {}", self.name))
    }

    fn source(&self) -> &str {
        self.source.as_deref().unwrap_or_default()
    }

    fn git_revision(&self) -> Option<&str> {
        self.source()
            .strip_prefix("git+")?
            .rsplit_once('#')?
            .1
            .get(..8)
    }
}

fn run(root: &Path, program: &str, args: &[&str]) -> Result<String> {
    let output = Command::new(program)
        .args(args)
        .current_dir(root)
        .stderr(Stdio::inherit())
        .output()
        .with_context(|| format!("running {program} {}", args.join(" ")))?;
    ensure!(
        output.status.success(),
        "{program} {} exited with {}",
        args.join(" "),
        output.status
    );
    String::from_utf8(output.stdout).with_context(|| format!("decoding {program} output"))
}

fn dependencies(root: &Path) -> Result<Vec<Package>> {
    let host = run(root, "rustc", &["--print", "host-tuple"])?;
    let host = host.trim();
    let metadata = run(
        root,
        "cargo",
        &[
            "metadata",
            "--locked",
            "--format-version",
            "1",
            "--filter-platform",
            host,
        ],
    )?;
    // Cargo metadata also resolves dev dependencies. Use the native build tree
    // to select the packages needed at build time or runtime.
    let tree = run(
        root,
        "cargo",
        &[
            "tree",
            "--locked",
            "--workspace",
            "--target",
            host,
            "--edges",
            "normal,build",
            "--prefix",
            "none",
            "--format",
            "{p}",
        ],
    )?;
    select_dependencies(
        serde_json::from_str(&metadata).context("parsing Cargo metadata")?,
        &tree,
    )
}

fn select_dependencies(metadata: Metadata, tree: &str) -> Result<Vec<Package>> {
    let mut built = HashMap::new();
    for line in tree.lines().map(str::trim).filter(|line| !line.is_empty()) {
        let (name, rest) = line
            .split_once(char::is_whitespace)
            .with_context(|| format!("invalid Cargo tree entry {line:?}"))?;
        let mut rest = rest.trim_start().splitn(2, char::is_whitespace);
        let version = rest
            .next()
            .and_then(|version| version.strip_prefix('v'))
            .with_context(|| format!("missing version in Cargo tree entry {line:?}"))?;
        let revision = rest
            .next()
            .and_then(|source| TREE_GIT.captures(source.trim_start()))
            .and_then(|captures| captures.get(1))
            .map(|revision| revision.as_str());
        built.insert(
            (
                name.to_owned(),
                version.to_owned(),
                revision.map(str::to_owned),
            ),
            false,
        );
    }

    // A Git release and a registry crate can share a name and version.
    // Distinguish the Git revision and reject any remaining ambiguity.
    let mut selected = Vec::new();
    for package in metadata.packages {
        let lookup = (
            package.name.clone(),
            package.version.clone(),
            package.git_revision().map(str::to_owned),
        );
        if let Some(matched) = built.get_mut(&lookup) {
            ensure!(
                !std::mem::replace(matched, true),
                "ambiguous Cargo package {} {}",
                package.name,
                package.version
            );
            // Vendored path dependencies have no source, but remain third-party.
            if !metadata.workspace_members.contains(&package.id) {
                selected.push(package);
            }
        }
    }
    ensure!(
        built.into_values().all(|matched| matched),
        "Cargo tree and metadata disagree"
    );
    Ok(selected)
}

fn notices_in(
    directory: &Path,
    cache: &mut HashMap<PathBuf, Vec<PathBuf>>,
) -> Result<Vec<PathBuf>> {
    if let Some(paths) = cache.get(directory) {
        return Ok(paths.clone());
    }
    let mut notices = Vec::new();
    for entry in fs::read_dir(directory)
        .with_context(|| format!("listing notices in {}", directory.display()))?
    {
        let entry = entry?;
        let path = entry.path();
        if NOTICE.is_match(&entry.file_name().to_string_lossy()) && path.is_file() {
            notices.push(path);
        }
    }
    notices.sort_unstable();
    cache.insert(directory.to_path_buf(), notices.clone());
    Ok(notices)
}

// These notices are outside the crate's top-level license files.
fn extra_notices(name: &str, directory: &Path) -> &'static [&'static str] {
    match name {
        "aws-lc-sys" => &["aws-lc/LICENSE", "aws-lc/third_party/fiat/LICENSE"],
        "craft-prc" => &["../../licenses/prc-rs/LICENSE.txt"],
        "epaint_default_fonts" => &[
            "fonts/Hack-Regular.txt",
            "fonts/OFL.txt",
            "fonts/UFL.txt",
            "fonts/egui-icons.txt",
            "fonts/emoji-icon-font-mit-license.txt",
        ],
        // The local parser delegates predefined maps to official Hayro,
        // which has its own entry and asset license in the distribution.
        "hayro-cmap" if directory.ends_with("vendor/compat/cmap") => &[],
        "hayro-cmap" | "hayro-jpeg2000" => &["assets/LICENSE.txt"],
        "hayro-interpret" => &["assets/LICENSE_FOXIT", "assets/CGATS_LICENSE.txt"],
        "regex-syntax" => &["src/unicode_tables/LICENSE-UNICODE"],
        "tracing-core" => &["src/spin/LICENSE"],
        _ => &[],
    }
}

// Some crates.io archives omit their repository-level license.
fn upstream_notices(repository: Option<&str>) -> &[&str] {
    match repository {
        Some("https://github.com/boa-dev/boa") => &["boa-MIT.txt"],
        Some("https://github.com/emilk/egui/tree/main/crates/epaint_default_fonts") => {
            &["epaint_default_fonts-MIT.txt"]
        }
        Some("https://github.com/harfbuzz/harfrust") => &["harfrust-MIT.txt"],
        Some("https://github.com/iShape-Rust/iKeySort") => &["i_key_sort-MIT.txt"],
        Some("https://github.com/erweixin/RaTeX") => &[
            "RaTeX-MIT.txt",
            "RaTeX-THIRD_PARTY_NOTICES.txt",
            "RaTeX-KaTeX-fonts-NOTICE.txt",
            "RaTeX-SIL-OFL-1.1.txt",
        ],
        Some("https://github.com/pdeljanov/Symphonia") => &["Symphonia-MPL-2.0.txt"],
        Some("https://github.com/nicoburns/wuff") => &["wuff-MIT.txt"],
        Some("https://github.com/DioxusLabs/taffy") => &["taffy-MIT.txt"],
        Some("https://github.com/madsmtm/objc2") => &["objc2-MIT.txt", "objc2-LICENSE.md"],
        Some("https://github.com/nayuki/QR-Code-generator") => &["qrcodegen-MIT.txt"],
        Some("https://gitlab.redox-os.org/redox-os/seahash") => &["seahash-MIT.txt"],
        _ => &[],
    }
}

fn package_directory<'a>(dirs: &HashMap<&str, &'a Path>, name: &str) -> Result<&'a Path> {
    dirs.get(name)
        .copied()
        .with_context(|| format!("missing dependency {name}"))
}

fn package_files(
    package: &Package,
    dirs: &HashMap<&str, &Path>,
    supplements: &Path,
    apache: &Path,
    notice_cache: &mut HashMap<PathBuf, Vec<PathBuf>>,
) -> Result<Vec<PathBuf>> {
    let directory = package.directory()?;
    let mut paths = notices_in(directory, notice_cache)?;
    if let Some(file) = &package.license_file {
        paths.push(directory.join(file));
    }
    if package.source().starts_with("git+") {
        // Shared licenses and NOTICE files in monorepos, including craft-libs.
        let checkout = directory
            .ancestors()
            .find(|parent| parent.join(".git").exists())
            .with_context(|| format!("could not locate Git checkout for {}", package.name))?;
        if checkout != directory {
            paths.extend(notices_in(checkout, notice_cache)?);
        }
    }

    match package.name.as_str() {
        "alloc-stdlib" => paths.push(supplements.join("alloc-stdlib-BSD.txt")),
        "rust-i18n-macro" | "rust-i18n-support" => {
            paths.push(package_directory(dirs, "rust-i18n")?.join("LICENSE"));
        }
        "gpui-kit-assets" => {
            paths.push(package_directory(dirs, "gpui-component")?.join("LICENSE-APACHE"));
        }
        _ if paths.is_empty() => {
            paths.extend(
                upstream_notices(package.repository.as_deref())
                    .iter()
                    .map(|file| supplements.join(file)),
            );
        }
        _ => {}
    }

    // Include Apache's full text even when an upstream file has only the short notice.
    // An AND expression can require additional notices.
    let expression = package.license.as_deref().unwrap_or_default();
    if expression.contains("Apache-2.0") && !expression.contains(" AND ") {
        paths.push(apache.to_path_buf());
    }
    ensure!(
        package.license_file.is_some()
            || paths.iter().any(|path| {
                let name = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_ascii_lowercase();
                path == apache
                    || path.parent() == Some(supplements)
                    || ["license", "licence", "unlicense", "copying"]
                        .iter()
                        .any(|prefix| name.starts_with(prefix))
            }),
        "Missing license for {} {} ({expression})",
        package.name,
        package.version
    );

    paths.extend(
        extra_notices(&package.name, directory)
            .iter()
            .map(|file| directory.join(file)),
    );
    if package.name == "jpeg-encoder" {
        paths.push(package_directory(dirs, "craft-image-codecs")?.join("NOTICE"));
    }
    Ok(paths)
}

fn normalized_text(path: &Path) -> Result<String> {
    let text = fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    if text.contains('\r') {
        return Ok(text.replace("\r\n", "\n").replace('\r', "\n"));
    }
    Ok(text)
}

fn font_notices(root: &Path, craft_fonts: Option<&Path>) -> Result<Vec<(String, PathBuf)>> {
    let mut notices: Vec<_> = [
        "Inter",
        "DancingScript",
        "Geist",
        "JetBrainsMono",
        "SourceSans3",
        "SourceSerif4",
    ]
    .into_iter()
    .map(|family| {
        (
            family.to_owned(),
            root.join(format!("assets/fonts/OFL-{family}.txt")),
        )
    })
    .collect();
    let Some(craft_fonts) = craft_fonts.filter(|path| !path.as_os_str().is_empty()) else {
        return Ok(notices);
    };
    let fonts = root.join(craft_fonts);
    let checkout = fonts
        .canonicalize()
        .with_context(|| format!("resolving {}", fonts.display()))?;
    for (filename, optional) in [
        ("manifest.txt", false),
        ("simplified-chinese-manifest.txt", true),
    ] {
        let manifest = checkout.join("fonts").join(filename);
        if optional && !manifest.try_exists()? {
            continue;
        }
        let entries = normalized_text(&manifest)?;
        for (index, line) in entries.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut fields = line.split('|').map(str::trim);
            let [
                Some(family),
                Some(style),
                Some(_),
                Some(_),
                Some(license),
                Some(file),
            ] = std::array::from_fn(|_| fields.next())
            else {
                bail!(
                    "expected at least six fields in {}:{}",
                    manifest.display(),
                    index + 1
                );
            };
            let candidate = checkout.join(file);
            let path = candidate
                .canonicalize()
                .with_context(|| format!("resolving font license {}", candidate.display()))?;
            ensure!(
                path.starts_with(&checkout),
                "font license {} is outside {}",
                path.display(),
                checkout.display()
            );
            notices.push((format!("{family} {style} ({license})"), path));
        }
    }
    Ok(notices)
}

#[derive(Default)]
struct Notices {
    components: components::Components,
    index: Vec<String>,
    texts: HashMap<String, usize>,
    paths: HashMap<PathBuf, usize>,
}

impl Notices {
    fn add(&mut self, label: &str, paths: impl IntoIterator<Item = PathBuf>) -> Result<()> {
        let mut numbers = Vec::new();
        for path in paths {
            let number = if let Some(&number) = self.paths.get(&path) {
                number
            } else {
                let text = self
                    .components
                    .distribution_text(&path, normalized_text(&path)?);
                let text = text.trim();
                ensure!(
                    !text.is_empty(),
                    "Empty license or notice in {}",
                    path.display()
                );
                let next = self.texts.len() + 1;
                let number = *self.texts.entry(text.to_owned()).or_insert(next);
                self.paths.insert(path, number);
                number
            };
            if !numbers.contains(&number) {
                numbers.push(number);
            }
        }
        let references = numbers
            .iter()
            .map(|number| format!("[{number}]"))
            .collect::<Vec<_>>();
        self.index
            .push(format!("{label}  {}", references.join(" ")));
        Ok(())
    }

    fn write(&self, mut out: impl Write) -> io::Result<()> {
        writeln!(out, "Skaf desktop — third-party licenses and notices\n")?;
        writeln!(
            out,
            "The index covers the native build. Numbers refer to the applicable"
        )?;
        writeln!(
            out,
            "texts below. Shared texts appear once. Upstream notices may also describe"
        )?;
        writeln!(
            out,
            "optional components. See COPYRIGHT-library.html for Rust library credits.\n"
        )?;
        for entry in &self.index {
            writeln!(out, "{entry}")?;
        }
        let mut texts: Vec<_> = self.texts.iter().collect();
        texts.sort_unstable_by_key(|&(_, number)| number);
        let separator = "=".repeat(72);
        for (text, number) in texts {
            writeln!(out, "\n{separator}\n[{number}]\n\n{text}")?;
        }
        out.flush()
    }
}

fn docs_notices(root: &Path, notices: &mut Notices) -> Result<()> {
    notices.add(
        "Skaf Docs engine and libraries",
        ["LICENSE-MIT", "LICENSE-APACHE", "NOTICE"]
            .map(|file| root.join("engines/docs").join(file)),
    )?;
    // A packaged application cannot follow relative paths into the source tree.
    notices.add(
        "Skaf Docs layout, numbering and symbol data",
        [
            "crates/document/LICENSE-ADOBE-SYMBOL",
            "crates/document/LICENSE-UNICODE",
            "crates/layout/LICENSE-UNICODE",
        ]
        .map(|file| root.join(file)),
    )
}

pub fn collect(root: &Path, output: &Path) -> Result<()> {
    let packages = dependencies(root)?;
    let dirs = packages
        .iter()
        .map(|package| Ok((package.name.as_str(), package.directory()?)))
        .collect::<Result<HashMap<_, _>>>()?;
    let sysroot = run(root, "rustc", &["--print", "sysroot"])?;
    let rust = Path::new(sysroot.trim()).join("share/doc/rust");
    let apache = rust.join("licenses/Apache-2.0.txt");
    let supplements = root.join("licenses");

    let external_data = ["SKAF_DOCS_LANGUAGE_DIR", "CRAFT_I18N_DIR"]
        .iter()
        .any(|name| std::env::var_os(name).is_some_and(|v| !v.is_empty()));
    let mut notices = Notices {
        components: components::Components::from_graph(
            packages.iter().map(|p| p.name.as_str()),
            external_data,
        ),
        ..Default::default()
    };
    notices.add(
        "PDF engine and library crates • adapted from ArtCraft Team release 0.23.1",
        ["engines/pdf/LICENSE-MIT", "engines/pdf/NOTICE.md"].map(|file| root.join(file)),
    )?;
    docs_notices(root, &mut notices)?;
    notices.add(
        "Additional source code and data notices",
        [supplements.join("source-notices.txt")],
    )?;
    notices.add(
        "Microsoft Office conversion scripts",
        [root.join("../../LICENSE")],
    )?;
    notices.add("Solar icons", [root.join("assets/LICENSE-SOLAR")])?;
    let craft_fonts = std::env::var_os("CRAFT_FONTS_DIR").map(PathBuf::from);
    for (family, path) in font_notices(root, craft_fonts.as_deref())? {
        notices.add(&format!("Font • {family}"), [path])?;
    }
    notices.add(
        "Rust standard library",
        [rust.join("licenses/MIT.txt"), apache.clone()],
    )?;

    notices
        .index
        .push("\nCargo packages and declared licenses\n".to_owned());
    let mut ordered_packages: Vec<_> = packages.iter().collect();
    ordered_packages.sort_by(|a, b| (&a.name, &a.version).cmp(&(&b.name, &b.version)));
    let mut cache = HashMap::new();
    for package in ordered_packages {
        let expression = package.license.as_deref().unwrap_or_default();
        let license = package
            .license
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or("see license file");
        let label = format!("{} {} • {license}", package.name, package.version);
        notices.add(
            &label,
            package_files(package, &dirs, &supplements, &apache, &mut cache)?,
        )?;
        if expression.contains("MPL-2.0") {
            ensure!(
                package
                    .source()
                    .starts_with("registry+https://github.com/rust-lang/crates.io-index"),
                "Supply the corresponding MPL source for {label}"
            );
            notices.index.push(format!(
                "    MPL source https://crates.io/api/v1/crates/{}/{}/download",
                package.name, package.version
            ));
        }
    }

    fs::create_dir_all(output).with_context(|| format!("creating {}", output.display()))?;
    let index = output.join("THIRD-PARTY-NOTICES.txt");
    (|| notices.write(BufWriter::new(File::create(&index)?)))()
        .with_context(|| format!("writing {}", index.display()))?;
    for (source, filename) in [
        (root.join("../../LICENSE"), "LICENSE"),
        (root.join("engines/pdf/LICENSE-MIT"), "LICENSE-MIT"),
        (root.join("assets/LICENSE-SOLAR"), "LICENSE-SOLAR"),
        (
            package_directory(&dirs, "gpui")?.join("LICENSE-APACHE"),
            "LICENSE-APACHE",
        ),
        (
            rust.join("COPYRIGHT-library.html"),
            "COPYRIGHT-library.html",
        ),
        (root.join("engines/pdf/NOTICE.md"), "ENGINE-NOTICE.md"),
    ] {
        let destination = output.join(filename);
        let copy = || io::copy(&mut File::open(&source)?, &mut File::create(&destination)?);
        copy().with_context(|| {
            format!("copying {} to {}", source.display(), destination.display())
        })?;
    }
    println!(
        "Collected {} license and notice texts for {} external packages and bundled assets.",
        notices.texts.len(),
        packages.len()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn docs_package_contains_offline_data_licenses() -> Result<()> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let mut notices = Notices::default();
        docs_notices(root, &mut notices)?;
        let mut output = Vec::new();
        notices.write(&mut output)?;
        let text = String::from_utf8(output)?;
        for path in [
            "crates/document/LICENSE-ADOBE-SYMBOL",
            "crates/document/LICENSE-UNICODE",
            "crates/layout/LICENSE-UNICODE",
            "vendor/compat/xml/LICENSE",
        ] {
            let license = normalized_text(&root.join(path))?;
            if path.ends_with("vendor/compat/xml/LICENSE") {
                assert_eq!(license, normalized_text(&root.join("../../LICENSE"))?);
            } else {
                assert!(text.contains(license.trim()), "{path}");
            }
        }
        Ok(())
    }

    #[test]
    fn only_the_asset_provider_requires_the_cmap_asset_notice() {
        assert_eq!(
            extra_notices("hayro-cmap", Path::new("/checkout/hayro-cmap")),
            &["assets/LICENSE.txt"]
        );
        assert!(extra_notices("hayro-cmap", Path::new("/skaf/vendor/compat/cmap")).is_empty());
    }

    #[test]
    fn collects_epaint_code_license_and_all_bundled_font_notices() -> Result<()> {
        let archive = tempfile::tempdir()?;
        let package = Package {
            id: "epaint_default_fonts@0.37.0".into(),
            name: "epaint_default_fonts".into(),
            version: "0.37.0".into(),
            source: Some("registry+https://github.com/rust-lang/crates.io-index".into()),
            manifest_path: archive.path().join("Cargo.toml"),
            license: Some("(MIT OR Apache-2.0) AND OFL-1.1 AND Ubuntu-font-1.0".into()),
            license_file: None,
            repository: Some(
                "https://github.com/emilk/egui/tree/main/crates/epaint_default_fonts".into(),
            ),
        };
        let supplements = Path::new(env!("CARGO_MANIFEST_DIR")).join("../licenses");
        let files = package_files(
            &package,
            &HashMap::new(),
            &supplements,
            Path::new("Apache-2.0.txt"),
            &mut HashMap::new(),
        )?;
        assert_eq!(files[0], supplements.join("epaint_default_fonts-MIT.txt"));
        assert!(normalized_text(&files[0])?.contains("Emil Ernerfeldt"));
        assert_eq!(
            files[1..],
            [
                "fonts/Hack-Regular.txt",
                "fonts/OFL.txt",
                "fonts/UFL.txt",
                "fonts/egui-icons.txt",
                "fonts/emoji-icon-font-mit-license.txt",
            ]
            .map(|file| archive.path().join(file))
        );
        Ok(())
    }

    #[test]
    fn uses_upstream_license_when_harfrust_archive_omits_it() -> Result<()> {
        let archive = tempfile::tempdir()?;
        let package = Package {
            id: "harfrust@0.5.2".into(),
            name: "harfrust".into(),
            version: "0.5.2".into(),
            source: Some("registry+https://github.com/rust-lang/crates.io-index".into()),
            manifest_path: archive.path().join("Cargo.toml"),
            license: Some("MIT".into()),
            license_file: None,
            repository: Some("https://github.com/harfbuzz/harfrust".into()),
        };
        let supplements = Path::new(env!("CARGO_MANIFEST_DIR")).join("../licenses");
        let files = package_files(
            &package,
            &HashMap::new(),
            &supplements,
            Path::new("Apache-2.0.txt"),
            &mut HashMap::new(),
        )?;
        assert_eq!(files, [supplements.join("harfrust-MIT.txt")]);
        assert!(normalized_text(&files[0])?.contains("Copyright (c) HarfBuzz developers"));
        Ok(())
    }

    #[test]
    fn selects_matching_git_and_registry_revisions_and_excludes_dev_and_workspace() -> Result<()> {
        let mut packages = Vec::new();
        for (name, id, source) in [
            (
                "icu_data",
                "git",
                Some("git+https://example.com/icu?tag=v1#abcdef0123456789"),
            ),
            (
                "icu_data",
                "registry",
                Some("registry+https://example.com/index"),
            ),
            ("dev_helper", "dev", None),
            ("lopdf", "vendored", None),
            ("engine", "workspace", None),
        ] {
            packages.push(Package {
                id: id.to_owned(),
                name: name.to_owned(),
                version: "1.0.0".to_owned(),
                source: source.map(str::to_owned),
                manifest_path: PathBuf::from(format!("/fixture/{id}/Cargo.toml")),
                license: None,
                license_file: None,
                repository: None,
            });
        }
        let metadata = Metadata {
            packages,
            workspace_members: HashSet::from(["workspace".to_owned()]),
        };
        let selected = select_dependencies(
            metadata,
            "engine v1.0.0 (/workspace/with spaces)\n\
             icu_data v1.0.0 (https://example.com/icu?tag=v1#abcdef01) (*)\n\
             icu_data v1.0.0\n\
             lopdf v1.0.0 (/workspace/with spaces/vendor/forks/lopdf)\n",
        )?;
        assert_eq!(
            selected
                .iter()
                .map(|package| package.id.as_str())
                .collect::<Vec<_>>(),
            ["git", "registry", "vendored"]
        );
        Ok(())
    }

    #[test]
    fn rejects_ambiguous_metadata_even_for_workspace_members() {
        let workspace_package = serde_json::json!({
            "id": "local",
            "name": "sample",
            "version": "1.0.0",
            "manifest_path": "/fixture/Cargo.toml",
        });
        let mut registry_package = workspace_package.clone();
        registry_package["id"] = serde_json::json!("registry");
        registry_package["source"] = serde_json::json!("registry+https://example.com/index");
        let metadata = serde_json::from_value(serde_json::json!({
            "packages": [workspace_package, registry_package],
            "workspace_members": ["local"],
        }))
        .unwrap();
        let error = select_dependencies(metadata, "sample v1.0.0")
            .err()
            .expect("ambiguous package rejected");
        assert!(
            error
                .to_string()
                .contains("ambiguous Cargo package sample 1.0.0")
        );
    }

    #[test]
    fn deduplicates_normalized_text_and_keeps_first_seen_numbering() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let first = temp.path().join("LICENSE");
        let duplicate = temp.path().join("COPYING");
        let second = temp.path().join("NOTICE");
        fs::write(&first, "first\r\nline\r\n")?;
        fs::write(&duplicate, "first\nline\n")?;
        fs::write(&second, "second")?;

        let mut notices = Notices::default();
        notices.add("Package A", [first.clone(), second.clone(), duplicate])?;
        notices.add("Package B", [second, first])?;
        let mut output = Vec::new();
        notices.write(&mut output)?;
        let output = String::from_utf8(output)?;
        assert!(output.contains("Package A  [1] [2]\nPackage B  [2] [1]\n"));
        assert_eq!(output.matches("first\nline").count(), 1);
        assert!(output.ends_with("\n[2]\n\nsecond\n"));
        Ok(())
    }

    #[test]
    fn reads_font_manifest_and_rejects_license_outside_checkout() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let checkout = temp.path().join("craft fonts");
        fs::create_dir_all(checkout.join("fonts"))?;
        fs::write(checkout.join("LICENSE"), "font license")?;
        let manifest = checkout.join("fonts/manifest.txt");
        fs::write(
            &manifest,
            "# heading\n\nFont Family | Regular | x | y | OFL-1.1 | LICENSE | extra\n",
        )?;
        let notices = font_notices(temp.path(), Some(Path::new("craft fonts")))?;
        assert_eq!(notices.len(), 7);
        assert!(notices.contains(&(
            "Geist".into(),
            temp.path().join("assets/fonts/OFL-Geist.txt")
        )));
        assert_eq!(
            notices[6],
            (
                "Font Family Regular (OFL-1.1)".to_owned(),
                checkout.join("LICENSE").canonicalize()?
            )
        );

        fs::write(temp.path().join("OUTSIDE-LICENSE"), "outside")?;
        fs::write(
            manifest,
            "Font Family | Regular | x | y | OFL-1.1 | ../OUTSIDE-LICENSE\n",
        )?;
        let error = font_notices(temp.path(), Some(&checkout)).unwrap_err();
        assert!(error.to_string().contains("is outside"));
        Ok(())
    }
}
