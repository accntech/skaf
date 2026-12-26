//! Component ownership within the two pinned Craft Libraries distributions.
//! The original files remain part of the source distribution. Only the native
//! binary index uses this mapping, and only for the exact files we reviewed.
use sha2::{Digest, Sha256};
use std::path::Path;

// These digests refer to LF-normalized, otherwise unmodified source files.
const ASSETS: &str = "07f8e3bf19f68eafdc0f993776ff22354ad7122a8fc80c720dc601681f2dcd33";
const LIBRARIES: &str = "03c6852f95c141ac5f28fb1e70a652c164642b182c8f10676efc950876258f54";
const SIGNING: &str = "796685e4e469bc00f47d6a29c853b03a6b50cfd1fc7b3e670376ff5151a0187d";

#[derive(Default)]
pub(super) struct Components {
    reviewed: bool,
}

impl Components {
    pub(super) fn from_graph<'a>(
        packages: impl Iterator<Item = &'a str>,
        external_data: bool,
    ) -> Self {
        // Recheck ownership before narrowing the catalog for any new member
        // of the upstream family, even when its NOTICE file hasn't changed.
        let reviewed = !external_data
            && packages.into_iter().all(|name| match name {
                "craft-cms"
                | "craft-color"
                | "craft-color-transform"
                | "craft-dds"
                | "craft-host"
                | "craft-image-codecs"
                | "craft-jpeg"
                | "craft-metadata"
                | "craft-pdf"
                | "craft-pkcs7"
                | "craft-plist"
                | "craft-prc"
                | "craft-print"
                | "craft-stream-codecs"
                | "craft-tiff"
                | "craft-winprint-gdi"
                | "craft-xml"
                | "hayro"
                | "hayro-ccitt"
                | "hayro-cmap"
                | "hayro-interpret"
                | "hayro-jbig2"
                | "hayro-jpeg2000"
                | "hayro-postscript"
                | "hayro-syntax" => true,
                other => {
                    other != "craft"
                        && !other.starts_with("craft-")
                        && !other.starts_with("hayro-")
                        && !other.starts_with("wordcraft")
                }
            });
        Self { reviewed }
    }

    pub(super) fn distribution_text(&self, path: &Path, text: String) -> String {
        if !self.reviewed
            || !matches!(
                path.file_name().and_then(|s| s.to_str()),
                Some("NOTICE" | "ATTRIBUTION.md")
            )
        {
            return text;
        }
        let digest = format!("{:x}", Sha256::digest(text.as_bytes()));
        match digest.as_str() {
            // Only the signature library was vendored at 9888a58. The
            // repository's third-party asset catalog covers its siblings.
            SIGNING if path.ends_with("craft-pkcs7/NOTICE") => text
                .split_once("\n\nThird-party material\n")
                .map_or_else(|| text.clone(), |(credit, _)| credit.to_owned()),
            // At 90f476e the repository lists assets by the crate that owns
            // them. Keep the rest of the inventory, including multi-crate rows.
            ASSETS => asset_inventory(&text),
            LIBRARIES => library_notice(&text),
            _ => text,
        }
    }
}

fn asset_inventory(text: &str) -> String {
    text.lines()
        .filter(|row| {
            let Some(path) = row.strip_prefix("| `crates/") else {
                return true;
            };
            !path.starts_with("proof/data/") && !path.starts_with("math/tests/corpus/")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn library_notice(text: &str) -> String {
    // Each data entry consists of a file path with indented continuation
    // lines. Drop whole records only. Keep separate external pack terms.
    let mut include = true;
    text.lines()
        .filter(|row| {
            if !row.starts_with(' ') {
                include = !row.starts_with("crates/proof/data/")
                    && !row.starts_with("crates/text/assets/spell/");
            }
            include
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unrelated_asset_records_and_continuations_stay_together() {
        let records = "title\ncrates/proof/data/one: author\n  first\n  second\nprofiles: license\n  retain\n";
        assert_eq!(
            library_notice(records),
            "title\nprofiles: license\n  retain"
        );
        let table =
            "| `crates/math/tests/corpus/a.xml` | test |\n| `crates/math/src/core.rs` | code |";
        assert_eq!(
            asset_inventory(table),
            "| `crates/math/src/core.rs` | code |"
        );
        let scope = Components::from_graph(["craft-cms"].into_iter(), false);
        assert_eq!(
            scope.distribution_text(Path::new("NOTICE"), records.to_owned()),
            records
        );
    }

    #[test]
    fn signature_package_keeps_copyright_and_falls_back_to_full_notice_on_changes() {
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../vendor/forks/craft-pkcs7/NOTICE");
        let full = super::super::normalized_text(&file).unwrap();
        let scope = Components::from_graph(["craft-pkcs7"].into_iter(), false);
        let actual = scope.distribution_text(&file, full.clone());
        assert_eq!(actual, full.split_once("\n\n").unwrap().0);
        assert!(actual.contains("Copyright") && actual.contains("LICENSE-APACHE"));
        let next = format!("{full}\nAdditional data");
        assert_eq!(scope.distribution_text(&file, next.clone()), next);
        for package in [
            "craft-proof",
            "craft-math",
            "craft-text",
            "craft-future",
            "hayro-extra",
            "wordcraft",
        ] {
            let scope = Components::from_graph([package].into_iter(), false);
            assert_eq!(scope.distribution_text(&file, full.clone()), full);
        }
        let scope = Components::from_graph(std::iter::empty(), true);
        assert_eq!(scope.distribution_text(&file, full.clone()), full);
    }
}
