//! File › New shows templates at the chosen root and one level below it.
//! Search uses package metadata. Launching always uses the original path.
use crate::{CmdError, CmdResult, CommandSpec, Session};
use serde::Serialize;
use serde_json::{Value, json};
use std::path::Path;

pub const MAX_CATEGORIES: usize = 64;
pub const MAX_TEMPLATES: usize = 500;

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct PersonalTemplate {
    pub path: String,
    pub category: String,
    pub label: String,
    pub modified: Option<String>,
    pub title: Option<String>,
}

#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct Listing {
    pub truncated: bool,
    pub templates: Vec<PersonalTemplate>,
}

pub fn specs() -> Vec<CommandSpec> {
    let command=CommandSpec::new("file.listTemplates","Browse document templates","File › New",list)
        .params(r#"{"dir"?: string} Read up to 500 local Word templates from this folder or the saved location. Returns dir, templates (category, label, title, path and UTC modified date) and truncated."#);
    vec![command.pure()]
}

fn list(session: &mut Session, args: &Value) -> CmdResult {
    let root = match &args["dir"] {
        Value::Null => {
            session.prefs.user_templates_folder.as_deref().ok_or_else(|| CmdError::Params("Choose a template folder or provide `dir`.".into()))?
        }
        Value::String(dir) => dir.as_str(),
        _ => return Err(CmdError::Params("The template folder must be a path.".into())),
    };
    let Listing { templates, truncated } = list_templates(root)?;
    Ok(json!({"dir":root,"templates":templates,"truncated":truncated}))
}

pub fn check_dir(dir: &str) -> Result<(), CmdError> {
    local_directory(dir).map(|_| ())
}

fn local_directory(dir: &str) -> Result<&str, CmdError> {
    let path = dir.trim();
    let reason = if path.is_empty() || path.len() > 32768 || path.chars().any(char::is_control) {
        "Enter a valid template folder."
    } else if super::templates::is_network_path(path) {
        "Templates cannot be listed from a network folder."
    } else if !Path::new(path).is_absolute() {
        "Use the full path to the template folder."
    } else {
        return Ok(path);
    };
    Err(CmdError::Params(reason.to_owned()))
}

fn strip_extension(name: &str) -> Option<&str> {
    let (base, ext) = name.rsplit_once('.')?;
    (!base.is_empty() && (ext.eq_ignore_ascii_case("dotx") || ext.eq_ignore_ascii_case("dotm"))).then_some(base)
}

pub fn is_template_name(name: &str) -> bool {
    strip_extension(name).is_some()
}

pub fn list_templates(dir: &str) -> Result<Listing, CmdError> {
    list_validated_folder(local_directory(dir)?)
}

#[cfg(target_arch = "wasm32")]
fn list_validated_folder(_absolute_path: &str) -> Result<Listing, CmdError> {
    Err(CmdError::Failed("Listing local templates requires the desktop app.".into()))
}

#[cfg(not(target_arch = "wasm32"))]
use desktop::list_validated_folder;

#[cfg(not(target_arch = "wasm32"))]
mod desktop {
    use super::*;
    use crate::io::{DirEntry, list_dir, package_title};
    use std::path::PathBuf;

    pub(super) fn caption(original: &str) -> &str {
        let mut stem = original;
        while let Some(inner) = strip_extension(stem) {
            stem = inner
        }
        match stem.trim_end() {
            "" => original,
            text => text,
        }
    }

    fn read_title(entry: &DirEntry) -> Option<String> {
        const FILE_LIMIT: u64 = 64 * 1024 * 1024;
        if entry.len > FILE_LIMIT {
            return None;
        }
        let text = package_title(&entry.path, FILE_LIMIT, 65536)?;
        let line: String = text.chars().take(200).map(|ch| if ch.is_control() { ' ' } else { ch }).collect();
        let title = line.trim();
        (!title.is_empty()).then(|| title.to_owned())
    }

    #[derive(Default)]
    struct Gallery {
        // Tuple order is the admission order. Keeping only the best 500 after
        // each folder is equivalent to sorting the entire directory tree.
        files: Vec<(String, DirEntry)>,
        cut: bool,
    }

    impl Gallery {
        fn visit(&mut self, folder: &Path, category: Option<&str>) -> Vec<PathBuf> {
            let mut children = Vec::new();
            let Ok((entries, partial)) = list_dir(folder, 10_000) else { return children };
            self.cut |= partial;
            let key = category.unwrap_or_default().to_lowercase();
            for item in entries {
                if item.name.starts_with('.') || item.name.starts_with("~$") {
                    continue;
                }
                if item.dir {
                    if category.is_none() {
                        children.push(item.path)
                    }
                } else if is_template_name(&item.name) {
                    self.files.push((key.clone(), item));
                }
            }
            let compare = |a: &(String, DirEntry), b: &(String, DirEntry)| a.0.cmp(&b.0).then_with(|| a.1.path.cmp(&b.1.path));
            if self.files.len() > MAX_TEMPLATES {
                self.cut = true;
                self.files.select_nth_unstable_by(MAX_TEMPLATES, compare);
                self.files.truncate(MAX_TEMPLATES);
            }
            children
        }

        fn finish(self) -> Listing {
            let mut rows = Vec::with_capacity(self.files.len());
            for (key, item) in self.files {
                let category = if key.is_empty() {
                    String::new()
                } else {
                    item.path.parent().and_then(Path::file_name).unwrap_or_default().to_string_lossy().into_owned()
                };
                rows.push(PersonalTemplate {
                    category,
                    label: caption(&item.name).to_owned(),
                    title: read_title(&item),
                    modified: item.modified.map(super::super::iso_from_unix_secs),
                    path: item.path.to_string_lossy().into_owned(),
                });
            }
            let identity = |row: &PersonalTemplate| (row.category.to_lowercase(), row.label.to_lowercase());
            rows.sort_by_cached_key(identity);
            for group in rows.chunk_by_mut(|a, b| identity(a) == identity(b)) {
                if group.len() > 1 {
                    for row in group {
                        if let Some(full) = Path::new(&row.path).file_name() {
                            row.label = full.to_string_lossy().into_owned()
                        }
                    }
                }
            }
            rows.sort_by_cached_key(|item| (identity(item), item.path.clone()));
            Listing { templates: rows, truncated: self.cut }
        }
    }

    pub(super) fn list_validated_folder(local: &str) -> Result<Listing, CmdError> {
        crate::file_access::check_read(local).map_err(CmdError::Failed)?;
        let root = Path::new(local);
        if !root.is_dir() {
            return Err(CmdError::Failed(format!("Template folder not found at {local}")));
        }
        let mut gallery = Gallery::default();
        let mut categories = gallery.visit(root, None);
        categories.sort_unstable();
        gallery.cut |= categories.len() > MAX_CATEGORIES;
        for child in categories.into_iter().take(MAX_CATEGORIES) {
            if let Some(name) = child.file_name() {
                gallery.visit(&child, Some(&name.to_string_lossy()));
            }
        }
        Ok(gallery.finish())
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[cfg(test)]
mod tests {
    use super::*;
    use skaf_docs_model::{Document, StoryRef};
    use std::fs;
    use tempfile::tempdir;

    fn blank() -> Session {
        Session::new(Document::new())
    }
    fn write_template(file: &Path) {
        let mut doc = Document::from_text("Invoice items");
        doc.core.title = "Quarterly billing".into();
        doc.core.created = "2018-06-12T18:40:13Z".into();
        let result = crate::io::save_path(file, &doc);
        assert!(result.is_ok(), "{}", file.display());
    }

    #[test]
    fn root_first_one_category_level_and_metadata() {
        let tmp = tempdir().unwrap();
        let dir = tmp.path();
        fs::create_dir_all(dir.join("Clients/Archive")).unwrap();
        fs::create_dir(dir.join(".draft")).unwrap();
        for name in ["~$tmp.dotx", ".private.dotx", "Bills.docx", "Clients/Bill.dotm", "Clients/Archive/Old.dotx", ".draft/Secret.dotx", "Bad.dotx"] {
            fs::write(dir.join(name), b"unreadable").unwrap();
        }
        let real = dir.join("Sales.DOTX");
        write_template(&real);
        let mut s = blank();
        let folder = json!({"userTemplatesFolder":dir});
        assert_eq!(s.run("file.options", &folder).unwrap()["userTemplatesFolder"], folder["userTemplatesFolder"]);
        assert_eq!(serde_json::to_value(&s.prefs).unwrap()["userTemplatesFolder"], folder["userTemplatesFolder"]);
        for args in [json!({}), json!({"dir":dir}), json!({"dir":null})] {
            let result = s.run("file.listTemplates", &args).unwrap();
            assert_eq!(result["truncated"], false);
            let list = result["templates"].as_array().unwrap();
            assert_eq!(list.len(), 3);
            assert_eq!(list[0]["label"], "Bad");
            assert!(list[0]["title"].is_null());
            assert_eq!(list[1]["path"], json!(real));
            assert_eq!(list[1]["category"], "");
            assert_eq!(list[1]["title"], "Quarterly billing");
            assert!(list[1]["modified"].as_str().unwrap().ends_with('Z'));
            assert_eq!(list[2]["category"], "Clients");
            assert_eq!(list[2]["label"], "Bill");
        }
        s.run("file.options", &json!({"userTemplatesFolder":"auto"})).unwrap();
        assert!(s.prefs.user_templates_folder.is_none());
    }

    #[test]
    fn local_paths_only() {
        let tmp = tempdir().unwrap();
        let mut app = blank();
        for dir in [
            json!(""),
            json!("   "),
            json!("../Templates"),
            json!("//remote/Team"),
            json!(r"\\remote\Team"),
            json!(7),
            json!(false),
            json!([]),
            json!({}),
            json!("/a\0b"),
            json!("/".repeat(32769)),
        ] {
            assert!(matches!(app.run("file.listTemplates", &json!({"dir":dir})), Err(CmdError::Params(_))));
        }
        for bad in [json!("//office/f"), json!(r"\\office\f"), json!("relative"), json!(42), json!(tmp.path().join("absent"))] {
            assert!(app.run("file.options", &json!({"userTemplatesFolder":bad})).is_err());
            assert!(app.run("file.listTemplates", &json!({"dir":bad})).is_err());
        }
        assert!(app.prefs.user_templates_folder.is_none());
        assert!(matches!(app.run("file.listTemplates", &json!({})), Err(CmdError::Params(_))));
    }

    #[test]
    fn limits_admit_first_paths_across_folders() {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        for i in (0..=MAX_CATEGORIES).rev() {
            let dir = root.join(format!("group{i:02}"));
            fs::create_dir(&dir).unwrap();
            fs::write(dir.join("Note.dotm"), []).unwrap();
        }
        let run = || list_templates(root.to_str().unwrap()).unwrap();
        let groups = run();
        assert!(groups.truncated);
        assert_eq!(groups.templates.len(), MAX_CATEGORIES);
        assert_eq!(groups.templates.last().unwrap().category, "group63");
        for index in (0..MAX_TEMPLATES + 5).rev() {
            fs::write(root.join(format!("page{index:04}.dotx")), []).unwrap()
        }
        let files = run();
        assert!(files.truncated);
        assert_eq!(files.templates.len(), MAX_TEMPLATES);
        for (i, entry) in files.templates.iter().enumerate() {
            assert_eq!(entry.label, format!("page{i:04}"))
        }
    }

    #[test]
    fn duplicates_are_local_to_their_category() {
        for (file, label) in [(".dotx.dotm", ".dotx"), (" .dotx", " .dotx"), ("空é.dotm.dotx", "空é"), ("A .dotx", "A")] {
            assert_eq!(desktop::caption(file), label);
        }
        for name in [".dotm", ".dotx", "x.docx", "x.dot", "📜"] {
            assert!(!is_template_name(name))
        }
        let tmp = tempdir().unwrap();
        fs::create_dir(tmp.path().join("Sub")).unwrap();
        for file in ["One.dotm", "One.DOTX", "Two.dotx.dotm", "Sub/One.dotx"] {
            fs::write(tmp.path().join(file), []).unwrap();
        }
        let list = list_templates(tmp.path().to_str().unwrap()).unwrap();
        assert_eq!(list.templates.iter().map(|r| r.label.as_str()).collect::<Vec<_>>(), ["One.dotm", "One.DOTX", "Two", "One"]);
    }

    #[test]
    fn opening_preserves_the_template_and_resets_the_creation_date() {
        let tmp = tempdir().unwrap();
        let file = tmp.path().join("Orders.dotx");
        write_template(&file);
        let original = fs::read(&file).unwrap();
        for replace in [false, true] {
            let mut app = blank();
            if !replace {
                app.path = Some(tmp.path().join("Opened.docx"))
            }
            let args = json!({"path":file,"replaceBlank":replace});
            app.run("file.newFromTemplate", &args).unwrap();
            assert!(app.path.is_none() && app.dirty);
            assert_eq!(app.doc.settings.attached_template.as_deref(), file.to_str());
            assert!(app.doc.plain_text(StoryRef::Body).contains("Invoice items"));
            assert!(app.doc.core.created.is_empty());
            assert_eq!(app.run("file.save", &json!({})).unwrap()["saved"], false);
            app.run("insert.field", &json!({"instr":r#"CREATEDATE \@ "yyyy""#,"result":"2018"})).unwrap();
            app.run("references.updateFields", &json!({})).unwrap();
            assert!(app.doc.plain_text(StoryRef::Body).contains(&super::super::insert::format_date("yyyy")));
            if replace {
                assert_eq!(app.documents().len(), 1);
                app.run("file.newFromTemplate", &args).unwrap();
                assert_eq!(app.documents().len(), 2);
            }
        }
        let mut app = blank();
        app.run("file.newFromTemplate", &json!({"path":file})).unwrap();
        assert_eq!(app.documents().len(), 2);
        let mut check = blank();
        check.run("file.open", &json!({"path":file})).unwrap();
        assert!(check.doc.core.created.starts_with("2018-06-12"));
        assert_eq!(original, fs::read(file).unwrap());
    }

    #[test]
    fn password_and_in_memory_documents_are_independent() {
        let tmp = tempdir().unwrap();
        let file = tmp.path().join("Secure.dotx");
        let mut source = Session::new(Document::from_text("Confidential"));
        source.run("file.save", &json!({"path":file,"password":"sample-7"})).unwrap();
        let mut app = blank();
        for (args, check) in [
            (json!({"path":file}), crate::io::needs_password as fn(&str) -> bool),
            (json!({"path":file,"password":"other"}), crate::io::wrong_password),
        ] {
            let err = app.run("file.newFromTemplate", &args).unwrap_err();
            assert!(check(&err.to_string()));
            assert_eq!(app.documents().len(), 1);
        }
        app.run("file.newFromTemplate", &json!({"path":file,"password":"sample-7","replaceBlank":true})).unwrap();
        assert!(app.doc.plain_text(StoryRef::Body).contains("Confidential"));
        assert!(app.path.is_none() && app.password.is_none());
        let local = tmp.path().join("Local.dotx");
        write_template(&local);
        let data = super::super::insert::base64_encode(&fs::read(local).unwrap());
        let attached = "St�ck.dotx";
        app.run("file.newFromTemplate", &json!({"path":attached,"data":data,"replaceBlank":true})).unwrap();
        assert!(app.doc.plain_text(StoryRef::Body).contains("Invoice items"));
        assert_eq!(app.doc.settings.attached_template.as_deref(), Some(attached));
        assert!(app.path.is_none());
    }

    #[test]
    fn save_adds_an_extension_only_if_missing() {
        let tmp = tempdir().unwrap();
        let mut session = blank();
        for (input, expected) in [("form", "form.dotx"), ("t.docx", "t.docx.dotx"), ("x.DOTM", "x.DOTM"), ("file.dotx", "file.dotx")] {
            let result = session.run("file.saveTemplate", &json!({"path":tmp.path().join(input)})).unwrap();
            let actual = tmp.path().join(expected);
            assert_eq!(result["path"], json!(actual));
            assert!(actual.is_file())
        }
    }
}
