use std::path::Path;
use std::process::{Command, Output};

use lopdf::{Document, Object, dictionary};
use serde_json::Value;

fn create_pdf(path: &Path) {
    let mut document = Document::with_version("1.7");
    let root = document.new_object_id();
    let page = document.add_object(dictionary! {
        "Type" => "Page", "Parent" => root,
        "MediaBox" => vec![0.into(), 0.into(), 290.into(), 170.into()],
    });
    document.objects.insert(
        root,
        Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => vec![Object::Reference(page)], "Count" => 1,
        }),
    );
    let catalog = document.add_object(dictionary! { "Type" => "Catalog", "Pages" => root });
    document.trailer.set("Root", catalog);
    document.save(path).unwrap();
}

fn run(directory: &Path, args: &[&str]) -> Output {
    let binary = crate::support::program();
    Command::new(binary)
        .current_dir(directory)
        .arg("batch")
        .args(args)
        .output()
        .unwrap()
}

fn report(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "invalid batch JSON: {error}\n{}",
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

#[test]
fn recursive_dry_run_reports_numbered_plans_without_writing_files() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    std::fs::create_dir_all(root.join("work/subfolder")).unwrap();
    std::fs::create_dir(root.join("results")).unwrap();
    create_pdf(&root.join("work/one.pdf"));
    create_pdf(&root.join("work/subfolder/two.pdf"));
    std::fs::write(root.join("results/one.pdf"), b"existing").unwrap();
    std::fs::write(root.join("work/notes.txt"), b"unsupported").unwrap();

    let output = run(
        root,
        &[
            "work",
            "--steps",
            "optimize",
            "--out-dir",
            "results",
            "--recursive",
            "--dry-run",
        ],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = report(&output);
    assert_eq!(report["completed"], 0);
    assert_eq!(report["skipped"], 1);
    let planned: Vec<_> = report["files"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["status"] == "planned")
        .map(|item| item["output"].as_str().unwrap())
        .collect();
    assert_eq!(planned.len(), 2);
    assert!(
        planned
            .iter()
            .any(|item| Path::new(item).ends_with("results/one (2).pdf"))
    );
    assert!(
        planned
            .iter()
            .any(|item| Path::new(item).ends_with("results/subfolder/two.pdf"))
    );
    assert!(root.join("results/one.pdf").is_file());
    assert!(!root.join("results/subfolder").exists());
    assert!(!root.join("results/one (2).pdf").exists());
}

#[test]
fn optimization_preserves_input_and_keeps_a_readable_output_no_larger_than_input() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    create_pdf(&root.join("sample.pdf"));
    let original = std::fs::read(root.join("sample.pdf")).unwrap();

    let output = run(
        root,
        &["sample.pdf", "--steps", "optimize", "--out-dir", "results"],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = report(&output);
    assert_eq!(report["completed"], 1);
    assert_eq!(report["files"][0]["steps"][0]["step"], "optimize");
    let output = root.join("results/sample.pdf");
    assert_eq!(Document::load(&output).unwrap().get_pages().len(), 1);
    assert!(output.metadata().unwrap().len() <= original.len() as u64);
    assert_eq!(std::fs::read(root.join("sample.pdf")).unwrap(), original);
}

#[test]
fn candidate_rooted_batch_writes_outputs_and_replaces_a_regular_log() {
    let directory = tempfile::tempdir().unwrap();
    let parent = directory.path();
    let root = parent.join("documents");
    std::fs::create_dir(&root).unwrap();
    create_pdf(&root.join("sample.pdf"));
    std::fs::write(root.join("batch.log"), b"previous report").unwrap();

    let output = run(
        parent,
        &[
            "sample.pdf",
            "--root",
            "documents",
            "--steps",
            "optimize",
            "--out-dir",
            "nested/results",
            "--log",
            "batch.log",
        ],
    );
    assert!(output.status.success(), "{output:?}");
    let report = report(&output);
    assert_eq!(report["completed"], 1);
    assert_eq!(
        Document::load(root.join("nested/results/sample.pdf"))
            .unwrap()
            .get_pages()
            .len(),
        1
    );
    assert_eq!(
        std::fs::read_to_string(root.join("batch.log")).unwrap(),
        report["log"].as_str().unwrap()
    );
    assert!(!parent.join("nested").exists());
}

#[test]
fn candidate_rooted_batch_rejects_logs_outside_the_root_and_aliases_of_inputs() {
    let directory = tempfile::tempdir().unwrap();
    let parent = directory.path();
    let root = parent.join("documents");
    std::fs::create_dir(&root).unwrap();
    let input = root.join("sample.pdf");
    create_pdf(&input);
    let original = std::fs::read(&input).unwrap();
    std::fs::hard_link(&input, root.join("alias.log")).unwrap();

    for log in ["../outside.log", "alias.log"] {
        let output = run(
            parent,
            &[
                "sample.pdf",
                "--root",
                "documents",
                "--steps",
                "optimize",
                "--out-dir",
                "results",
                "--log",
                log,
            ],
        );
        assert!(!output.status.success(), "{output:?}");
    }
    assert_eq!(std::fs::read(&input).unwrap(), original);
    assert!(!parent.join("outside.log").exists());
    assert!(!root.join("results").exists());
}

#[test]
fn conversion_uses_raster_dimensions_for_the_pdf_page() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let input = root.join("sample.png");
    let mut raster = image::RgbaImage::from_pixel(63, 37, image::Rgba([240, 240, 240, 255]));
    raster.put_pixel(0, 0, image::Rgba([12, 60, 200, 128]));
    raster.save(&input).unwrap();
    let original = std::fs::read(&input).unwrap();

    let output = run(
        root,
        &["sample.png", "--steps", "convert", "--out-dir", "results"],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = report(&output);
    assert_eq!(report["files"][0]["steps"][0]["step"], "convert");
    let document = Document::load(root.join("results/sample.pdf")).unwrap();
    let pages = document.get_pages();
    assert_eq!(pages.len(), 1);
    let page = document.get_dictionary(pages[&1]).unwrap();
    let media_box = page
        .get_deref(b"MediaBox", &document)
        .unwrap()
        .as_array()
        .unwrap();
    assert_eq!(media_box[2].as_float().unwrap(), 63.0);
    assert_eq!(media_box[3].as_float().unwrap(), 37.0);
    assert_eq!(std::fs::read(input).unwrap(), original);
}

#[test]
fn log_rejects_a_hard_link_to_an_input_pdf() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let input = root.join("source.pdf");
    let alias = root.join("audit.log");
    create_pdf(&input);
    std::fs::hard_link(&input, &alias).unwrap();
    let original = std::fs::read(&input).unwrap();

    let output = run(
        root,
        &[
            "source.pdf",
            "--steps",
            "optimize",
            "--out-dir",
            "results",
            "--dry-run",
            "--log",
            "audit.log",
        ],
    );
    assert!(!output.status.success(), "{output:?}");
    assert_eq!(std::fs::read(&input).unwrap(), original);
    assert_eq!(std::fs::read(&alias).unwrap(), original);
    assert!(!root.join("results").exists());
}

#[test]
fn log_rejects_an_input_pdf_spelled_with_different_case_on_case_insensitive_volumes() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let input = root.join("source.pdf");
    let alias = root.join("SOURCE.PDF");
    create_pdf(&input);
    if !alias.is_file() {
        return;
    }
    let original = std::fs::read(&input).unwrap();
    let output = run(
        root,
        &[
            "source.pdf",
            "--steps",
            "optimize",
            "--out-dir",
            "results",
            "--dry-run",
            "--log",
            "SOURCE.PDF",
        ],
    );
    assert!(!output.status.success(), "{output:?}");
    assert_eq!(std::fs::read(&input).unwrap(), original);
    assert_eq!(std::fs::read(&alias).unwrap(), original);
}

#[cfg(target_os = "macos")]
#[test]
fn absolute_macos_temporary_alias_supports_rooted_dry_runs() {
    let directory = tempfile::tempdir_in("/tmp").unwrap();
    let root = directory.path();
    let input = root.join("source.pdf");
    let plans = root.join("pending");
    create_pdf(&input);
    let output = run(
        root,
        &[
            input.to_str().unwrap(),
            "--steps",
            "optimize",
            "--out-dir",
            plans.to_str().unwrap(),
            "--root",
            root.to_str().unwrap(),
            "--dry-run",
        ],
    );
    assert!(output.status.success(), "{output:?}");
    assert_eq!(report(&output)["files"][0]["status"], "planned");
    assert!(!plans.exists());
}
