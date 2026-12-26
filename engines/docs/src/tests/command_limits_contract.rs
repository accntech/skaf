use super::*;
use crate::CmdError;
use serde_json::Value;

#[test]
fn rejected_commands_cannot_change_an_editable_document() {
    let mut edit = s();
    run(&mut edit, "text.insert", json!({"text":"Retain"}));
    let before = text(&edit);
    let depth = edit.undo_depth();
    for (id, args) in [("format.size", json!({"size":-4})), ("unknown", json!({})), ("text.insert", json!({}))] {
        assert!(edit.run(id, &args).is_err(), "{id}");
        assert_eq!(text(&edit), before);
        assert_eq!(edit.undo_depth(), depth);
    }
}

#[test]
fn typed_paragraph_limit_counts_lf_crlf_and_cr_with_atomic_undo() {
    let limit = crate::cmd::text::MAX_TYPED_PARAGRAPHS;
    let mut edit = s();
    run(&mut edit, "text.insert", json!({"text":"retain"}));
    let snapshot = (body_texts(&edit).into_iter().map(str::to_owned).collect::<Vec<_>>(), edit.undo_depth());
    let over = ["a\n".repeat(limit), format!("{}a\ra", "a\r\n".repeat(limit - 1))];
    for value in over {
        let res = edit.run("text.insert", &json!({"text":value,"paragraphs":true}));
        assert!(matches!(res, Err(CmdError::Params(ref m)) if m.contains("10001 lines") && m.contains("at most 10000")), "{res:?}");
        assert_eq!(body_texts(&edit), snapshot.0);
        assert_eq!(edit.undo_depth(), snapshot.1);
    }
    let mut edit = Session::new(edit.doc);
    run(&mut edit, "caret.docEnd", json!({}));
    run(&mut edit, "text.insert", json!({"text":vec!["a";limit].join("\r\n"),"paragraphs":true}));
    let paras = body_texts(&edit);
    assert_eq!(paras.len(), limit);
    assert_eq!(paras[0], "Retaina");
    assert_eq!(paras[limit - 1], "a");
    assert_eq!(edit.undo_depth(), 1);
    assert!(edit.undo());
    assert_eq!(body_texts(&edit), snapshot.0);
}

fn invalid_arguments() -> Vec<Value> {
    vec![
        Value::Null,
        json!({}),
        json!({"text":3,"size":"seven","path":[],"pos":{"block":100_000,"off":1_000_000}}),
        json!({"value":-1e308,"rows":1e10}),
        json!({"page":0,"x":-15,"y":110,"extend":"y","toX":null,"toY":-1e31,"reach":[]}),
        json!({"page":0,"x":-1e31,"y":1e31,"extend":2}),
        json!({"width":1e-10,"height":1e31,"top":1e9,"left":-1e9}),
        json!({"section":{"pageW":-1e306,"pageH":0,"marginTop":1e31,"header":-3,
            "columns":{"count":2000000,"space":-1e301,"widths":[[0,0]]}}}),
        json!({"strict":true,"page":0,"scale":0,"markup":true}),
        json!({"strict":"yes","page":1e31,"scale":1e-10,"markup":"yes"}),
    ]
}

fn file_command(id: &str) -> bool {
    id.starts_with("file.") || matches!(id, "insert.picture" | "insert.textFromFile")
}
fn duration_limit(id: &str, elapsed: Duration, limit: Duration) {
    assert!(elapsed <= limit, "{id} took {elapsed:?} with limit {limit:?}");
}
fn check_registry_arguments(args: &[Value], limit: Option<Duration>) {
    let registry = cmd::registry();
    for spec in registry.all().iter().filter(|spec| !file_command(spec.id)) {
        for values in args {
            let mut edit = Session::new(crate::sample::sample_document());
            assert_ne!(edit.read_aloud.backend, crate::speech::Backend::System);
            let started = Instant::now();
            let result = edit.run(spec.id, values);
            let elapsed = started.elapsed();
            assert!(!caught_panic(&registry, &result), "{}: {result:?}", spec.id);
            if let Some(limit) = limit {
                duration_limit(spec.id, elapsed, limit);
            }
            edit.clamp_selection();
            let _ = edit.layout();
        }
    }
}

#[test]
fn registry_rejects_or_handles_malformed_arguments() {
    check_registry_arguments(&invalid_arguments(), None);
}

#[test]
fn large_valid_json_inputs_preserve_command_resource_limits() {
    let long_value = "x".repeat(1 << 20);
    let strings = ["text", "name", "label", "find", "replace", "title", "author", "path"]
        .into_iter()
        .map(|key| (key.to_owned(), json!(long_value)))
        .collect::<serde_json::Map<_, _>>();
    let integers = ["count", "copies", "times", "cols", "rows", "level", "page", "from", "to", "id"]
        .into_iter()
        .map(|key| (key.to_owned(), json!(1_100_000_000u64)))
        .collect::<serde_json::Map<_, _>>();
    let nesting = (0..64).fold(json!([]), |parent, _| json!([parent]));
    let args =
        [Value::Object(strings), Value::Object(integers), json!({"width":2e38,"height":2e38,"top":2e38,"left":-2e38}), json!({"path":nesting})];
    check_registry_arguments(&args, Some(Duration::from_secs(5)));
}

#[test]
#[should_panic(expected = "test.delayed took")]
fn timing_guard_reports_the_command() {
    let mut edit = s();
    let delayed = crate::CommandSpec::new("test.delayed", "Delayed", "", |_, _| {
        std::thread::sleep(Duration::from_millis(15));
        Ok(Value::Null)
    })
    .pure();
    edit.registry = Arc::new(crate::Registry::new(vec![delayed]));
    let started = Instant::now();
    edit.run("test.delayed", &Value::Null).unwrap();
    duration_limit("test.delayed", started.elapsed(), Duration::from_millis(1));
}

#[test]
fn panic_detection_covers_indirect_commands_and_leaves_ordinary_errors_alone() {
    let mut edit = s();
    let inner = crate::CommandSpec::new("test.fixture_panic", "Panic", "", |_, _| panic!("fixture")).pure();
    let outer = crate::CommandSpec::new("test.call", "Call", "", |s, v| s.run("test.fixture_panic", v)).pure();
    edit.registry = Arc::new(crate::Registry::new(vec![inner, outer]));
    for id in ["test.fixture_panic", "test.call"] {
        let result = edit.run(id, &Value::Null);
        assert!(matches!(&result, Err(CmdError::Failed(m)) if m.starts_with("test.fixture_panic panicked: ")));
        assert!(caught_panic(&edit.registry, &result));
    }
    assert!(!caught_panic(&edit.registry, &Err(CmdError::Failed("test fixture message".into()))));
    let mut normal = s();
    let result = normal.run("developer.control", &json!({"control":"sample panicked: unknown"}));
    assert!(matches!(&result, Err(CmdError::Failed(m)) if m.contains(" panicked: ")));
    assert!(!caught_panic(&normal.registry, &result));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn file_commands_preserve_automation_read_and_write_roots() {
    use std::{collections::BTreeMap, fs, path::Path};
    fn footprint(dir: &Path) -> BTreeMap<String, Option<Vec<u8>>> {
        fs::read_dir(dir)
            .unwrap()
            .map(|item| {
                let entry = item.unwrap();
                (entry.file_name().to_string_lossy().into_owned(), fs::read(entry.path()).ok())
            })
            .collect()
    }
    let work = scratch_dir("file-command-limits");
    let reading = work.join("read");
    let writing = work.join("write");
    let excluded = work.join("excluded");
    for dir in [reading.join("folder.docx"), writing.join("folder.docx"), excluded.clone()] {
        fs::create_dir_all(dir).unwrap();
    }
    let noise: Vec<_> = (0..512u32).map(|index| ((index.wrapping_mul(3080537817) >> 17) & 255) as u8).collect();
    let joined = |folder: &Path, name: &str| folder.join(name).to_string_lossy().into_owned();
    let mut inputs = vec![];
    for ext in crate::io::OPEN_EXTS.iter().chain(&["png", "jpg", "gif", "bmp", "svg", "emf"]) {
        let name = format!("malformed.{ext}");
        let path = joined(&reading, &name);
        fs::write(&path, &noise).unwrap();
        inputs.push(path);
    }
    inputs.extend(crate::io::SAVE_EXTS.iter().map(|ext| joined(&writing, &format!("output.{ext}"))));
    for (name, bytes) in
        [("empty", &b""[..]), ("empty.docx", &b""[..]), ("fixture.txt", &b"Fixture text"[..]), ("fixture.png", tiny_png().as_slice())]
    {
        fs::write(reading.join(name), bytes).unwrap();
    }
    inputs.extend(["empty", "empty.docx", "folder.docx", "gone", "gone.docx"].map(|name| joined(&reading, name)));
    inputs.extend(["folder.docx", "absent/output.docx", &format!("{}.docx", "n".repeat(5100))].map(|name| joined(&writing, name)));
    inputs.extend(["output.docx", "output"].map(|name| joined(&excluded, name)));
    inputs.push(joined(&reading, "../excluded/output.docx"));
    inputs.extend(["relative.docx", "relative", "", "\0", "part\0name.docx"].map(String::from));
    let mut cases = invalid_arguments();
    cases.extend(inputs.into_iter().map(|path| json!({"path":path})));
    for path in [
        "read/malformed.docx",
        "read/empty.docx",
        "read/folder.docx",
        "read/gone.docx",
        "read/fixture.txt",
        "read/fixture.png",
        "write/output.docx",
        "write/output.pdf",
        "write/output.png",
    ]
    .map(|name| joined(&work, name))
    {
        cases.extend([
            json!({"path":path,"password":"temporary","format":"wordml2003","markup":"yes","confirmDamaged":1}),
            json!({"path":path,"password":2,"format":3,"markup":true}),
            json!({"path":path,"page":0,"scale":0,"width":-1e306,"alt":[]}),
            json!({"path":path,"strict":true,"page":1,"scale":0.15}),
            json!({"path":path,"strict":true,"page":1e31,"markup":true,"format":"flatopc"}),
            json!({"path":path,"strict":[],"page":-1}),
            json!({"path":path,"data":"###"}),
            json!({"path":path,"data":"AAAA"}),
            json!({"path":path,"pagesPerSheet":5,"range":"all!","pages":"8-2,,","parity":[],"copies":2,"paper":"none?"}),
            json!({"path":path,"dir":path,"name":path,"template":path,"userTemplatesFolder":path,
                "defaultFileLocation":path,"id":1e31,"restore":1e31,"save":path}),
        ]);
    }
    let allowed = crate::file_access::AutomationRoots::new(Some(&reading), Some(&writing)).unwrap();
    let under_guard = |edit: &mut Session, id: &str, args: &Value| crate::file_access::confine(allowed.as_ref(), || edit.run(id, args));
    let baseline = [footprint(&reading), footprint(&excluded), footprint(Path::new("."))];
    let registry = cmd::registry();
    for command in registry.all().iter().filter(|spec| file_command(spec.id)) {
        for args in &cases {
            let mut edit = Session::new(crate::sample::sample_document());
            let result = under_guard(&mut edit, command.id, args);
            assert!(!caught_panic(&registry, &result), "{} {result:?}", command.id);
            edit.clamp_selection();
            let _ = edit.layout();
        }
    }
    assert_eq!([footprint(&reading), footprint(&excluded), footprint(Path::new("."))], baseline);
    let mut edit = s();
    let fixture_text = json!({"path":joined(&reading,"fixture.txt")});
    under_guard(&mut edit, "file.open", &fixture_text).unwrap();
    assert_eq!(text(&edit), "Fixture text");
    under_guard(&mut edit, "insert.textFromFile", &fixture_text).unwrap();
    under_guard(&mut edit, "insert.picture", &json!({"path":joined(&reading,"fixture.png")})).unwrap();
    let signatures: [(&str, &str, &[u8]); 3] =
        [("file.saveAs", "result.docx", b"PK\x03\x04"), ("file.exportPdf", "result.pdf", b"%PDF-"), ("file.exportPng", "result.png", b"\x89PNG")];
    for (command, name, signature) in signatures {
        let path = joined(&writing, name);
        under_guard(&mut edit, command, &json!({"path":path})).unwrap();
        assert!(fs::read(path).unwrap().starts_with(signature), "{name}");
    }
    for (path, denied) in [(joined(&reading, "malformed.docx"), false), (joined(&excluded, "output.docx"), true)] {
        let result = under_guard(&mut edit, "file.open", &json!({"path":path}));
        assert!(matches!(&result,Err(CmdError::Failed(msg)) if msg.contains("automation path rejected")==denied), "{result:?}");
    }
    fs::remove_dir_all(work).unwrap();
}
