//! One workload per process. Build the same workloads separately for each Baya PDF snapshot.
#![forbid(unsafe_code)]

use baya_pdf_engine::render::{PageRenderer, RenderRequest, RequestKind};
use baya_pdf_engine::{DocId, Edit, Session, SplitBy};
use std::collections::hash_map::DefaultHasher;
use std::env;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

fn digest(value: impl Hash) -> u64 {
    let mut hash = DefaultHasher::new();
    value.hash(&mut hash);
    hash.finish()
}

fn pixels(mut renderer: PageRenderer) -> u64 {
    let page = renderer.render(RenderRequest {
        page: 0,
        scale: 2.,
        ..Default::default()
    });
    assert!(page.error.is_none(), "{:?}", page.error);
    assert_eq!((page.width, page.height), (1224, 1584));
    digest(page.rgba.as_ref())
}

fn text(mut renderer: PageRenderer) -> u64 {
    let mut output = DefaultHasher::new();
    assert_eq!(renderer.page_count(), 6);
    for page in 0..renderer.page_count() {
        let result = renderer.render(RenderRequest {
            page,
            kind: RequestKind::Text,
            ..Default::default()
        });
        let text = result.text.unwrap().plain_text();
        assert!(!text.is_empty());
        text.hash(&mut output);
    }
    output.finish()
}

fn sources(dir: &Path) -> impl Iterator<Item = (String, std::path::PathBuf)> {
    (0..24).map(move |n| (format!("Page {n}"), dir.join(format!("{n}.pdf"))))
}

fn combine(session: &Session, dir: &Path) -> u64 {
    digest(&*session.combine_files(sources(dir)).unwrap())
}

fn split(session: &Session, id: DocId, by: &SplitBy) -> u64 {
    let parts: Vec<_> = session
        .split_parts(id, by)
        .unwrap()
        .map(|part| {
            let (a, b, data) = part.unwrap();
            (a, b, digest(&*data))
        })
        .collect();
    assert_eq!(parts.len(), 24);
    digest(parts)
}

fn main() {
    let args: Vec<_> = env::args().collect();
    let case = args[1].as_str();
    let path = Path::new(&args[2]);
    baya_pdf_engine::sign::init_crypto();
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(false);
    let bytes = Arc::new(if case == "combine" {
        Vec::new()
    } else {
        fs::read(path).unwrap()
    });
    if case == "replies" {
        // Time the copy itself. Verify the exported elements separately, ignoring
        // the application-specific XML namespace declared in the envelope.
        let id = s.open("thread.pdf", None, bytes, None).unwrap();
        let start = Instant::now();
        let xfdf = s.export_comments(id, &[(0, 0)]).unwrap();
        let ns = start.elapsed().as_nanos();
        let notes = xfdf
            .split_once("<annots>")
            .unwrap()
            .1
            .split_once("</annots>")
            .unwrap()
            .0;
        assert_eq!(notes.matches("<text ").count(), 1000);
        assert_eq!(notes.matches(" inreplyto=").count(), 999);
        assert!(!notes.contains("note-1000"));
        println!("{ns} {:016x}", digest(notes));
        return;
    }
    let start = Instant::now();
    let result = match case {
        "conflict" => {
            assert!(baya_pdf_engine::input::matches_file(path, &bytes).unwrap());
            1
        }
        "combine" => combine(&s, path),
        "tabs" => {
            for i in 0..12 {
                let id = s
                    .open(i.to_string(), None, Arc::new((*bytes).clone()), None)
                    .unwrap();
                assert_eq!(s.get(id).unwrap().info.pages.len(), 6);
            }
            assert_eq!(s.docs().len(), 12);
            digest(
                s.docs()
                    .iter()
                    .map(|d| d.info.title.as_deref())
                    .collect::<Vec<_>>(),
            )
        }
        _ => {
            let id = s.open("input.pdf", None, bytes.clone(), None).unwrap();
            let doc = s.get(id).unwrap();
            match case {
                "open" => {
                    assert_eq!(doc.info.pages.len(), 6);
                    digest((
                        &doc.info.title,
                        doc.info.fields.len(),
                        doc.info.outline.len(),
                    ))
                }
                "render" => pixels(doc.export_renderer().unwrap()),
                "text" => text(doc.export_renderer().unwrap()),
                "edit" => {
                    for n in 0..6 {
                        s.apply(
                            id,
                            Edit::RotatePages {
                                pages: vec![n],
                                degrees: 90,
                            },
                        )
                        .unwrap();
                    }
                    s.undo(id).unwrap();
                    s.redo(id).unwrap();
                    let saved = s.save_bytes(id).unwrap();
                    s.check_save(id, &saved).unwrap();
                    digest(&*saved)
                }
                "split" => split(&s, id, &SplitBy::PageCount(1)),
                _ => panic!("unknown case"),
            }
        }
    };
    println!("{} {result:016x}", start.elapsed().as_nanos());
}
