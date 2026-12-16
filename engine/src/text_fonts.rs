//! Explicit document-font discovery. Interface fallbacks never enter this catalogue.
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct FontFile {
    pub path: PathBuf,
    pub family: String,
    pub face: String,
}

/// The font folders of this platform, the system's and the user's, as the font catalogue lists
/// them; discovery is performed only on request.
pub fn installed_directories() -> Vec<PathBuf> {
    craft_font_catalog::font_dirs(&craft_font_catalog::FontEnv::from_process())
}

/// Bounded scan with resolved roots and no descendant symlinks.
/// Only standalone, openly licensed, embeddable faces are listed.
/// The caller controls roots (automation resolves confinement before calling this).
pub fn discover(roots: &[PathBuf]) -> Vec<FontFile> {
    discover_budgeted(roots, 64u64 << 20)
}

/// Bounded scan with resolved roots and no descendant symlinks. `budget` caps the total
/// size of the fonts listed: a rejected file (unreadable, not openly licensed, a duplicate)
/// does not spend it. Every file read
/// counts against four times the budget, so a folder of unusable fonts cannot stall the scan.
pub fn discover_budgeted(roots: &[PathBuf], mut budget: u64) -> Vec<FontFile> {
    use std::io::Read;
    // User font directories themselves are often links. Resolve only the explicitly
    // supplied roots; links found below them must not escape an automation read root.
    let mut pending: Vec<_> = roots.iter().take(16).filter_map(|r| r.canonicalize().ok()).map(|r| (r, 0usize)).collect();
    let mut files = Vec::new();
    let mut entries = 0usize;
    let mut read_allowance = budget.saturating_mul(4);
    let mut seen = std::collections::HashSet::new();
    let mut seen_face_content = std::collections::HashSet::new();
    while let Some((path, depth)) = pending.pop() {
        if entries >= 4096 || budget == 0 || read_allowance == 0 {
            break;
        }
        entries += 1;
        let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
        if meta.file_type().is_symlink() || !seen.insert(path.clone()) {
            continue;
        }
        if meta.is_dir() && depth < 4 {
            if let Ok(children) = std::fs::read_dir(&path) {
                let remaining = 4096usize.saturating_sub(entries.saturating_add(pending.len()));
                // Best effort: unreadable entries are skipped and do not count against the entry allowance.
                let mut sorted_children: Vec<_> = children.filter_map(Result::ok).take(remaining).map(|p| p.path()).collect();
                sorted_children.sort();
                pending.extend(sorted_children.into_iter().rev().map(|p| (p, depth + 1)));
            }
        } else if meta.is_file() && meta.len() <= (16 << 20) && font_extension(&path) {
            if meta.len() > budget || meta.len() > read_allowance {
                continue;
            }
            read_allowance = read_allowance.saturating_sub(meta.len());
            let mut bytes = Vec::new();
            let read = std::fs::File::open(&path).and_then(|f| f.take(meta.len().saturating_add(1)).read_to_end(&mut bytes));
            if read.is_err() || bytes.len() != meta.len() as usize {
                continue;
            }
            if baya_pdf_fonts::embedding::validate_document_input(&bytes).is_err() {
                continue;
            }
            if let Ok((family, face)) = baya_pdf_fonts::embedding::names(&bytes) {
                let key = font_content_key(&bytes);
                if seen_face_content.insert((face.clone(), key)) {
                    budget = budget.saturating_sub(meta.len());
                    files.push(FontFile { path, family, face });
                }
            }
        }
    }
    files.sort_by(|a, b| a.face.cmp(&b.face).then(a.path.cmp(&b.path)));
    files
}

fn font_content_key(bytes: &[u8]) -> (usize, u64) {
    use std::hash::{DefaultHasher, Hasher};
    let mut h = DefaultHasher::new();
    h.write(bytes);
    (bytes.len(), h.finish())
}
fn font_extension(path: &Path) -> bool {
    path.extension().and_then(std::ffi::OsStr::to_str).is_some_and(|e| e.eq_ignore_ascii_case("ttf") || e.eq_ignore_ascii_case("otf"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use baya_pdf_fonts::INTER_REGULAR;

    #[cfg(unix)]
    #[test]
    fn a_linked_font_root_is_scanned_but_descendant_links_are_not() {
        let root = tempfile::tempdir().unwrap();
        let real = root.path().join("real");
        let outside = root.path().join("outside.ttf");
        std::fs::create_dir(&real).unwrap();
        // Give the outside font distinct bytes so deduplication cannot hide a followed link.
        std::fs::write(&outside, font_with_trailer(1)).unwrap();
        std::fs::write(real.join("regular.ttf"), INTER_REGULAR).unwrap();
        let link = root.path().join("linked");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        std::os::unix::fs::symlink(&real, real.join("cycle")).unwrap();
        std::os::unix::fs::symlink(&outside, real.join("escape.ttf")).unwrap();
        let found = discover(&[link]);
        let expected = real.canonicalize().unwrap().join("regular.ttf");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].face, "Inter-Regular");
        assert_eq!(found[0].path, expected);
    }

    fn font_with_trailer(id: u32) -> Vec<u8> {
        let mut bytes = INTER_REGULAR.to_vec();
        // Distinguish content without modifying a font table or embedding license.
        bytes.extend_from_slice(&id.to_le_bytes());
        bytes
    }

    #[test]
    fn discovery_keeps_all_valid_faces_within_its_scan_budget() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().to_path_buf();
        for id in 0..501 {
            std::fs::write(folder.join(format!("font-{id:03}.ttf")), font_with_trailer(id)).unwrap();
        }
        let found = discover_budgeted(&[folder], (INTER_REGULAR.len() as u64 + 4) * 501);
        assert_eq!(found.len(), 501, "do not silently discard accepted fonts after sorting");
    }

    #[test]
    fn discover_deduplicates_non_adjacent_same_content() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().canonicalize().unwrap();
        let first = folder.join("a.ttf");
        let distinct = folder.join("b.ttf");
        std::fs::write(&first, INTER_REGULAR).unwrap();
        std::fs::write(&distinct, font_with_trailer(1)).unwrap();
        std::fs::write(folder.join("c.ttf"), INTER_REGULAR).unwrap();

        let discovered = discover(&[folder]);
        assert_eq!(discovered.iter().map(|f| &f.path).collect::<Vec<_>>(), [&first, &distinct]);
    }

    #[test]
    fn rejected_fonts_do_not_spend_the_budget_and_the_order_is_deterministic() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().canonicalize().unwrap();
        let size = INTER_REGULAR.len();
        let first = folder.join("01_valid.ttf");
        let second = folder.join("02_valid.ttf");
        let other_bytes = font_with_trailer(1);
        let scan = |budget| discover_budgeted(std::slice::from_ref(&folder), budget);
        let paths = |run: &[FontFile]| run.iter().map(|f| f.path.clone()).collect::<Vec<_>>();

        std::fs::write(folder.join("00_invalid.ttf"), vec![0u8; size]).unwrap();
        std::fs::write(&first, INTER_REGULAR).unwrap();
        let first_run = scan(size as u64 + 10);
        assert_eq!(paths(&first_run), std::slice::from_ref(&first));
        assert_eq!(paths(&first_run), paths(&scan(size as u64 + 10)));

        std::fs::write(&second, &other_bytes).unwrap();
        assert_eq!(paths(&scan(size as u64 + 10)), std::slice::from_ref(&first));
        assert_eq!(paths(&scan((size + other_bytes.len()) as u64)), [first, second]);

        // Reading stops at four times the budget, whatever was rejected.
        for i in 0..4 {
            std::fs::write(folder.join(format!("00_unusable_{i}.ttf")), vec![0u8; size]).unwrap();
        }
        assert!(scan(size as u64 + 10).is_empty(), "the read allowance ends the scan before the real fonts");
    }
}
