use super::*;

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use super::*;
    use crate::io::{self, LocalImages};
    use std::{fs, path::Path};

    fn html_images<'a>(images: impl IntoIterator<Item = (&'a str, &'a str)>) -> String {
        images.into_iter().map(|(path, alt)| format!(r#"<p><img alt="{alt}" src="{path}"></p>"#)).collect()
    }
    fn media_count(path: &Path, count: usize, present: &[&str], absent: &[&str]) {
        let doc = io::open_path(path).unwrap();
        media(&doc, count, present, absent);
    }
    fn media(doc: &skaf_docs_model::Document, count: usize, present: &[&str], absent: &[&str]) {
        assert_eq!(doc.media.len(), count);
        let text = doc.plain_text(StoryRef::Body);
        assert!(present.iter().all(|label| text.contains(label)), "{text:?}");
        assert!(absent.iter().all(|label| !text.contains(label)), "{text:?}");
    }

    #[test]
    fn html_loads_local_relative_pictures_inside_its_folder_and_keeps_other_alt_text() {
        let root = scratch_dir("relative-images");
        fs::create_dir_all(root.join("site/assets")).unwrap();
        fs::write(root.join("outside.png"), tiny_png()).unwrap();
        fs::write(root.join("site/assets/header image.png"), tiny_png()).unwrap();
        fs::write(root.join("site/within.png"), tiny_png()).unwrap();
        fs::write(root.join("site/unrecognizable.txt"), "text").unwrap();
        let path = root.join("site/index.html");
        fs::write(
            &path,
            html_images([
                ("assets/header%20image.png", "Header image"),
                ("unrecognizable.txt", "Text fallback"),
                ("https://example.com/image.png", "Remote fallback"),
            ]),
        )
        .unwrap();
        media_count(&path, 1, &["Text fallback", "Remote fallback"], &["Header image"]);
        fs::write(
            &path,
            html_images([
                ("../outside.png", "Parent image"),
                ("assets/../../outside.png", "Other folder image"),
                ("assets/../within.png", "Local image"),
            ]),
        )
        .unwrap();
        media_count(&path, 1, &["Parent image", "Other folder image"], &["Local image"]);
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn html_images_respect_symlinks_and_the_automation_read_root() {
        use std::os::unix::fs::symlink;
        let root = scratch_dir("image-read-root");
        let allowed = root.join("permitted");
        let outside = root.join("excluded");
        for path in [&allowed, &outside] {
            fs::create_dir(path).unwrap();
        }
        for path in [&allowed, &outside] {
            fs::write(path.join("picture.png"), tiny_png()).unwrap();
        }

        let inside = allowed.join("index.html");
        let from_outside = outside.join("index.html");
        let link = allowed.join("shortcut.png");
        symlink(outside.join("picture.png"), link).unwrap();
        fs::write(&inside, html_images([("shortcut.png", "Symlink fallback")])).unwrap();
        media_count(&inside, 0, &["Symlink fallback"], &[]);

        fs::write(&inside, html_images([("picture.png", "Read root fallback")])).unwrap();
        symlink(&inside, &from_outside).unwrap();
        let rules = crate::file_access::AutomationRoots::new(Some(&allowed), None).unwrap();
        for (path, count) in [(&inside, 1), (&from_outside, 0)] {
            let model = crate::file_access::confine(rules.as_ref(), || io::open_path(path)).unwrap();
            let (shown, hidden) = if count == 0 { (&["Read root fallback"][..], &[][..]) } else { (&[][..], &["Read root fallback"][..]) };
            media(&model, count, shown, hidden);
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn readers_reject_pipes_and_devices_without_blocking() {
        let root = scratch_dir("nonregular-reads");
        let pipe = root.join("pipe.png");
        let html = root.join("page.html");
        if !std::process::Command::new("mkfifo").arg(&pipe).status().is_ok_and(|s| s.success()) {
            fs::remove_dir_all(&root).unwrap();
            eprintln!("mkfifo unavailable; skipping named-pipe tests");
            return;
        }
        fs::write(&html, html_images([("pipe.png", "Pipe fallback")])).unwrap();
        let symlink = root.join("device.txt");
        std::os::unix::fs::symlink("/dev/zero", &symlink).unwrap();
        let worker_pipe = pipe.clone();
        let (send, receive) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let path = worker_pipe.to_string_lossy();
            let mut edit = s();
            send.send(edit.run("file.open", &json!({"path":path})).unwrap_err().to_string().contains("not a file")).unwrap();
            send.send(io::read_document(&symlink).unwrap_err().contains("not a file")).unwrap();
            send.send(io::package_title(&worker_pipe, 64 << 20, 64 << 10).is_none()).unwrap();
            let doc = io::open_path(&html).unwrap();
            send.send(doc.media.is_empty() && doc.plain_text(StoryRef::Body).contains("Pipe fallback")).unwrap();
            send.send(io::read_file(&path).is_err() && io::read_file("/dev/zero").is_err()).unwrap();
            send.send(io::read_file_head(&path, 64).unwrap_err().contains("not a file")).unwrap();
            send.send(io::read_file_capped(&path, 1 << 20, "fixture").unwrap_err().contains("not a file")).unwrap();
        });
        for name in ["open path", "read device", "template title", "HTML image", "picture", "head", "capped file"] {
            let status = receive.recv_timeout(Duration::from_secs(10));
            if status.is_err() {
                use std::os::unix::fs::OpenOptionsExt;
                let _ = fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(&pipe);
                let _ = fs::remove_dir_all(&root);
            }
            assert!(status.unwrap_or_else(|e| panic!("{name}: {e}")), "{name}");
        }
        worker.join().unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn bounded_reads_distinguish_regular_file_length_from_directory_and_limit() {
        let root = scratch_dir("read-boundaries");
        let file = root.join("content.bin");
        let big = root.join("oversize.bin");
        let bytes = [13; 120];
        fs::write(&file, bytes).unwrap();
        fs::File::create(&big).unwrap().set_len(65 << 20).unwrap();
        let directory = root.to_string_lossy();
        assert!(io::read_file_head(&directory, 48).unwrap_err().contains("not a file"));
        assert!(io::read_file_capped(&directory, 960, "fixture").unwrap_err().contains("not a file"));
        let path = file.to_string_lossy();
        assert_eq!(io::read_file_capped(&path, bytes.len() as u64, "fixture").unwrap(), bytes);
        assert!(io::read_file_capped(&path, bytes.len() as u64 - 1, "fixture").unwrap_err().contains("larger than"));
        for (requested, expected) in [(9, 9), (501, 120)] {
            assert_eq!(io::read_file_head(&path, requested).unwrap(), bytes[..expected]);
        }
        assert_eq!(io::read_regular_file_within(&file, bytes.len() as u64).as_deref(), Some(&bytes[..]));
        assert!(io::read_regular_file_within(&file, bytes.len() as u64 - 1).is_none());
        assert!(io::read_regular_file_within(&big, 1 << 20).is_none());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn local_images_cache_reads_and_apply_resource_limits_for_each_reference() {
        let root = scratch_dir("image-budget");
        let bytes = tiny_png();
        fs::write(root.join("one.png"), &bytes).unwrap();
        let images = LocalImages::with_limits(&root, 1 << 20, 3 * bytes.len() as u64);
        let first = images.load("one.png").unwrap();
        fs::write(root.join("one.png"), b"new file contents").unwrap();
        let alias = images.load("./one.png").unwrap();
        assert!(Arc::ptr_eq(&first, &alias));
        assert_eq!(*alias, bytes);
        assert!(images.load("one.png").is_some());
        assert!(images.load("one.png").is_none());

        for (name, count) in [("small.bin", 5), ("within.bin", 10), ("outside.bin", 11), ("long.bin", 200)] {
            fs::write(root.join(name), vec![4; count]).unwrap();
        }
        let per_file = LocalImages::with_limits(&root, 10, 1001);
        assert_eq!(per_file.load("within.bin").unwrap().len(), 10);
        assert!(per_file.load("outside.bin").is_none());
        let per_doc = LocalImages::with_limits(&root, 10, 25);
        assert!(per_doc.load("long.bin").is_none());
        assert!(per_doc.load("long.bin").is_none());
        assert!(per_doc.load("small.bin").is_none());
        #[cfg(unix)]
        {
            let devices = LocalImages::with_limits(Path::new("/dev"), 1 << 20, 1 << 20);
            assert!(devices.load("zero").is_none());
            assert!(devices.load("null").is_none());
        }
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn browser_fallback_explains_that_file_reads_require_the_browser() {
    let file = "fixture.dic";
    let reason = "files are opened through the browser on the web";
    assert!(crate::io::wasm_read_file_fallback(file).unwrap_err().contains(reason));
    #[cfg(target_arch = "wasm32")]
    {
        assert!(crate::io::read_file_capped(file, 1024, "dictionary").unwrap_err().contains(reason));
        assert!(crate::io::read_file_head(file, 1024).unwrap_err().contains(reason));
    }
}
