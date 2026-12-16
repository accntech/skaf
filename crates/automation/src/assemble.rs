use super::error::{Result, ToolError, failed};
use super::json::{Args, one_based, summary};
use super::paths::{child, read_input, unused, write_atomic};
use super::{Arc, Automation, CombineSource, Edit, Path, PathBuf, Value, json};

use super::printing::bad;
use baya_pdf_engine::{BoxSpec, ImagePage, ImageResolution, PageBox, SourceKind, Transition, TransitionSpec};
use baya_pdf_organize::{FieldConflicts, SplitBy};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
fn image_page(a: &Args) -> Result<ImagePage> {
    let turn = a.opt_bool("page_turn")? != Some(false);
    let size = match a.get("page_size") {
        None => return Ok(ImagePage::Image),
        Some(Value::String(k)) => super::printing::paper_named(Some(k))?.1,
        _ => {
            let [w, h] = a.nums("page_size").ok().flatten().ok_or_else(|| bad("page_size must be a paper name or [width, height] in points"))?;
            (w, h)
        }
    };
    let page = ImagePage::fixed(size, turn);
    page.check().map_err(|e| bad(e.to_string()))?;
    Ok(page)
}
fn transition(a: &Args) -> Result<Option<Transition>> {
    let Some(key) = a.opt_str("style")?.filter(|s| *s != "none") else { return Ok(None) };
    let mut t = Transition::new(key);
    let toggle = |key: &str, on: &str, off: &str, base| match a.opt_str(key)? {
        Some(s) if s == on => Ok(true),
        Some(s) if s == off => Ok(false),
        None => Ok(base),
        Some(s) => Err(bad(format!("{key} must be {on} or {off}, not {s:?}"))),
    };
    t.horizontal = toggle("dimension", "horizontal", "vertical", t.horizontal)?;
    t.inward = toggle("motion", "inward", "outward", t.inward)?;
    t.opaque = a.opt_bool("opaque")?.unwrap_or(t.opaque);
    t.duration = a.opt_num("duration")?.map_or(t.duration, |n| n as f32);
    t.scale = a.opt_num("scale")?.map_or(t.scale, |n| n as f32);
    if let Some(dir) = a.get("direction") {
        t.direction = if dir == "none" {
            None
        } else {
            Some(dir.as_u64().and_then(|d| u16::try_from(d).ok()).ok_or_else(|| bad("direction must be 0, 90, 180, 270, 315 or \"none\""))?)
        }
    }
    Ok(Some(t))
}
fn leaf(p: &Path) -> String {
    p.file_name().unwrap_or_default().to_string_lossy().into_owned()
}
fn stem(path: &Path, default: &str) -> String {
    path.file_stem().map_or_else(|| default.into(), |s| s.to_string_lossy().into_owned())
}
fn column<'a>(args: &Args<'a>, key: &str, what: &str, len: usize) -> Result<&'a [Value]> {
    let Some(col) = args.get(key) else { return Ok(&[]) };
    col.as_array().filter(|v| v.len() == len).map(Vec::as_slice).ok_or_else(|| bad(format!("{key} must list a {what} (or null) for each path")))
}
fn ranges<'a>(args: &Args<'a>, len: usize) -> Result<&'a [Value]> {
    let pages = column(args, "pages", "range", len)?;
    if let Some(i) = pages.iter().position(|val| !val.is_string() && !val.is_null()) {
        return Err(bad(format!("pages[{i}] must be a range string or null")));
    }
    Ok(pages)
}
fn range(rows: &[Value], i: usize) -> Option<String> {
    rows.get(i)?.as_str().map(str::to_owned)
}
impl Automation {
    fn open_result(&mut self, name: &str, data: Arc<Vec<u8>>) -> Result<Value> {
        let id = self.session.open_new(name, data).map_err(failed)?;
        self.session.get(id).map(summary).ok_or_else(|| failed("the document vanished"))
    }
    pub(crate) fn doc_create(&mut self, a: &Args) -> Result<Value> {
        let source = a.str("from")?;
        let (suggestion, bytes) = match source {
            "text" => {
                let (title, body) = if let Some(raw) = a.opt_str("text")? {
                    (String::from("Text"), Cow::Borrowed(raw))
                } else {
                    let input = a.opt_str("path")?.ok_or_else(|| bad("text needs `text` or `path`"))?;
                    let file = self.resolve(input, false)?;
                    (stem(&file, ""), Cow::Owned(baya_pdf_engine::decode_text(&read_input(&file)?)))
                };
                let pdf = self.session.create_from_text(&title, &body).map_err(|e| match e {
                    baya_pdf_engine::EditError::Create(baya_pdf_engine::CreateError::Invalid(msg)) => bad(msg),
                    other => failed(other),
                })?;
                (format!("{title}.pdf"), pdf)
            }
            "images" => {
                let layout = image_page(a)?;
                let resolution = a.opt_num("dpi")?.map(ImageResolution::Dpi).unwrap_or(ImageResolution::Embedded);
                let paths = a.strs("paths")?;
                let mut inputs = Vec::with_capacity(paths.len());
                for name in paths {
                    let file = self.resolve(name, false)?;
                    inputs.push((leaf(&file), read_input(&file)?))
                }
                let label = if let [(file, _)] = inputs.as_slice() { format!("{}.pdf", stem(Path::new(file), "")) } else { "Images.pdf".to_owned() };
                (label, self.session.create_from_images_with(&inputs, resolution, layout).map_err(failed)?)
            }
            "blank" => {
                let size = (a.opt_num("width")?.unwrap_or(612.), a.opt_num("height")?.unwrap_or(792.));
                let count = a.opt_int("pages")?.unwrap_or(1).clamp(1, 10000) as usize;
                ("Untitled.pdf".into(), self.session.create_blank(size.0, size.1, count).map_err(failed)?)
            }
            _ => return Err(bad(format!("unknown source {source:?}"))),
        };
        self.open_result(a.opt_str("name")?.unwrap_or(&suggestion), bytes)
    }
    pub(crate) fn page_transition_set(&mut self, a: &Args) -> Result<Value> {
        let pages = self.selection(a, self.doc(a)?.info.pages.len())?;
        let spec = TransitionSpec { display: a.opt_num("display")?.map(|v| v as f32), transition: transition(a)? };
        self.apply(a, Edit::SetTransition { spec, pages })
    }
    pub(crate) fn page_set_box(&mut self, a: &Args) -> Result<Value> {
        let source = &self.doc(a)?.info.pages;
        let pages = self.selection(a, source.len())?;
        let which =
            a.opt_str("box")?.map(|k| PageBox::from_name(k).ok_or_else(|| bad(format!("unknown box {k:?}")))).transpose()?.unwrap_or(PageBox::Crop);
        let read = |key: &str| a.nums::<4>(key).map_err(|_| bad(format!("{key} must be 4 numbers")));
        let spec = if let Some(area) = read("rect")? {
            if a.get("margins").is_some() {
                return Err(bad("pass margins or rect, not both"));
            }
            let [page] = pages.as_slice() else { return Err(bad("rect applies to a single page; use margins for several")) };
            BoxSpec::Rect(crate::comments::rect_to_user(&source[*page], area))
        } else {
            read("margins")?.map(BoxSpec::Margins).unwrap_or(BoxSpec::Remove)
        };
        let mut out = self.apply(a, Edit::SetPageBox { which, pages, spec })?;
        out["page_sizes"] = Value::Array(self.doc(a)?.info.pages.iter().map(|p| json!([p.width, p.height])).collect());
        Ok(out)
    }
    pub(crate) fn insert_blank(&mut self, a: &Args) -> Result<Value> {
        let at = self.position(a, "at")?;
        let pages = &self.doc(a)?.info.pages;
        let nearby = pages.get(at.saturating_sub(1)).or_else(|| pages.first());
        let width = a.opt_num("width")?.unwrap_or_else(|| nearby.map_or(612., |p| p.width as f64));
        let height = a.opt_num("height")?.unwrap_or_else(|| nearby.map_or(792., |p| p.height as f64));
        if [width, height].iter().any(|v| !(1.0..=14400.).contains(v)) {
            return Err(bad("width and height must be between 1 and 14400 points"));
        }
        let edit = Edit::InsertBlankPage { at, width, height };
        self.apply(a, edit)
    }
    pub(crate) fn insert_file(&mut self, a: &Args) -> Result<Value> {
        let src = self.resolve(a.str("path")?, false)?;
        let edit = Edit::InsertPagesFrom {
            at: self.position(a, "at")?,
            pages: a.opt_ints("pages")?.as_deref().map(one_based).transpose()?,
            name: leaf(&src),
            field_conflicts: FieldConflicts::Rename,
            bytes: read_input(&src)?.into(),
        };
        self.apply(a, edit)
    }
    pub(crate) fn deliver(&mut self, a: &Args, name: &str, bytes: Arc<Vec<u8>>) -> Result<Value> {
        let output = a.opt_str("out")?.map(|s| self.resolve(s, true)).transpose()?;
        let open = a.opt_bool("open")?.unwrap_or(output.is_none());
        let mut result = json!({"bytes":bytes.len()});
        if let Some(file) = output {
            write_atomic(&file, &bytes)?;
            result["path"] = json!(file.to_string_lossy())
        }
        if open {
            result["document"] = self.open_result(name, bytes)?
        }
        Ok(result)
    }
    fn convert_source(&self, name: &str, page: ImagePage) -> Result<(SourceKind, String, Arc<Vec<u8>>)> {
        let file = self.resolve(name, false)?;
        let data = Arc::new(read_input(&file)?);
        let (kind, pdf) = self.session.convert_to_pdf_with(&leaf(&file), &data, page).map_err(failed)?;
        Ok((kind, stem(&file, "document"), pdf))
    }

    pub(crate) fn destination_dir(&self, path: &str) -> Result<PathBuf> {
        let dir = self.resolve(path, true)?;
        std::fs::create_dir_all(&dir).map_err(|e| failed(format!("{}: {e}", dir.display())))?;
        Ok(dir)
    }
    pub(crate) fn output_child(&self, dir: &Path, filename: &str) -> Result<PathBuf> {
        let path = child(dir, filename);
        let shown = path.to_str().ok_or_else(|| failed("output path is not UTF-8"))?;
        let target = self.resolve(shown, true)?;
        if path.symlink_metadata().is_ok_and(|m| m.is_symlink()) {
            return Err(failed(format!("{shown}: refusing to replace a link")));
        }
        Ok(target)
    }
    pub(crate) fn doc_create_multiple(&mut self, a: &Args) -> Result<Value> {
        let files = a.strs("paths")?;
        let empty = || bad("paths must list at least one file");
        if files.is_empty() {
            return Err(empty());
        }
        let page = image_page(a)?;
        match a.opt_str("mode")? {
            None | Some("combine") => {
                let selected = ranges(a, files.len())?;
                let sources = files.into_iter().enumerate().map(|(i, file)| -> Result<CombineSource> {
                    let (_, title, converted) = self.convert_source(file, page)?;
                    Ok((title, converted, range(selected, i)))
                });
                let result = self.session.combine_each(sources)?.ok_or_else(empty)?;
                self.deliver(a, "Combined", result)
            }
            Some("separate") => {
                let output = self.destination_dir(a.str("out_dir").map_err(|_| bad("mode \"separate\" needs out_dir"))?)?;
                let mut rows = Vec::with_capacity(files.len());
                for file in files {
                    let mut entry = json!({"path":file});
                    match self.convert_source(file, page) {
                        Ok((SourceKind::Pdf, ..)) => entry["skipped"] = json!("already a PDF"),
                        Ok((_, title, bytes)) => match unused(&output, &title) {
                            Ok(target) => {
                                let name = target.to_str().ok_or_else(|| failed("output path is not UTF-8"))?;
                                let resolved = self.resolve(name, true)?;
                                crate::bates::publish_new(&resolved, &bytes)?;
                                entry["output"] = json!(name);
                                entry["bytes"] = json!(bytes.len());
                            }
                            Err(e) => entry["error"] = json!(e.to_string()),
                        },
                        Err(e) => entry["error"] = json!(e.to_string()),
                    }
                    rows.push(entry)
                }
                Ok(json!({"files":rows}))
            }
            Some(m) => Err(bad(format!("mode must be \"combine\" or \"separate\", not {m:?}"))),
        }
    }
    pub(crate) fn page_extract(&mut self, a: &Args) -> Result<Value> {
        let pages = self.pages(a, "pages")?;
        let doc = self.doc(a)?;
        let id = doc.id;
        let delete = a.opt_bool("delete")? == Some(true);
        let mut result = if a.opt_bool("separate")? == Some(true) {
            let folder = a.str("out_dir").map_err(|_| bad("separate files need out_dir"))?;
            let name = stem(Path::new(&doc.name), "page");
            json!({"files":self.extract_separate(id,&pages,folder,&name)?})
        } else {
            let name = format!("{} (extract)", doc.name);
            let data = self.session.extract(id, &pages).map_err(failed)?;
            self.deliver(a, &name, data)?
        };
        if delete {
            result["original"] = self.apply(a, Edit::DeletePages { pages })?
        }
        Ok(result)
    }
    fn extract_separate(&self, id: baya_pdf_engine::DocId, pages: &[usize], dir: &str, title: &str) -> Result<Vec<String>> {
        let mut names = Vec::with_capacity(pages.len());
        if pages.is_empty() {
            return Ok(names);
        }
        let folder = self.resolve(dir, true)?;
        let mut created = false;
        let mut fresh = vec![];
        for &page in pages {
            let mut save = || -> Result<_> {
                let data = self.session.extract(id, &[page]).map_err(failed)?;
                if !folder.exists() {
                    self.destination_dir(dir)?;
                    created = true
                }
                let path = self.output_child(&folder, &format!("{title}-page{}.pdf", page + 1))?;
                if path.exists() {
                    write_atomic(&path, &data)?
                } else {
                    crate::bates::publish_new(&path, &data)?;
                    fresh.push(path.clone())
                }
                Ok(path.to_string_lossy().into_owned())
            };
            match save() {
                Ok(file) => names.push(file),
                Err(e) => {
                    for file in fresh {
                        let _ = std::fs::remove_file(file);
                    }
                    if created {
                        let _ = std::fs::remove_dir(folder);
                    }
                    return Err(e);
                }
            }
        }
        Ok(names)
    }
    pub(crate) fn doc_combine(&mut self, a: &Args) -> Result<Value> {
        let paths = a.strs("paths")?;
        let n = paths.len();
        if n < 2 {
            return Err(bad("combine needs at least two files"));
        }
        let pages = ranges(a, n)?;
        let secrets = column(a, "passwords", "password", n)?;
        if secrets.iter().any(|v| !v.is_null() && !v.is_string()) {
            return Err(bad("passwords must list a password (or null) for each path"));
        }
        let password = |i: usize| secrets.get(i).and_then(Value::as_str);
        let groups = column(a, "groups", "number", n)?;
        if groups.iter().any(|v| !v.is_null() && !v.is_u64()) {
            return Err(bad("groups must list a number (or null) for each path"));
        }
        let policy = match a.opt_str("field_conflicts")? {
            Some("merge") => FieldConflicts::Merge,
            None | Some("rename") => FieldConflicts::Rename,
            Some(v) => return Err(bad(format!("field_conflicts must be \"rename\" or \"merge\", not {v:?}"))),
        };
        let read = |path: &Path, data: Vec<u8>| self.session.as_pdf(&leaf(path), &Arc::new(data)).map_err(failed);
        let combined = if groups.is_empty() {
            let inputs = paths.into_iter().enumerate().map(|(i, raw)| {
                let source = self.resolve(raw, false)?;
                let bytes = read(&source, read_input(&source)?)?;
                Ok::<_, ToolError>(((stem(&source, ""), bytes, range(pages, i)), password(i)))
            });
            self.session.combine_each_reporting(inputs, policy)?.ok_or_else(|| failed("no sources to combine"))?
        } else {
            let mut highest = groups.iter().filter_map(Value::as_u64).max();
            let mut seen: HashMap<u64, (PathBuf, usize)> = HashMap::new();
            let mut keys = Vec::with_capacity(n);
            let mut inputs: Vec<CombineSource> = Vec::with_capacity(n);
            for (i, raw) in paths.iter().enumerate() {
                let source = self.resolve(raw, false)?;
                let key = match groups[i].as_u64() {
                    Some(g) => g,
                    None => {
                        let own = match highest {
                            Some(k) => k.checked_add(1).ok_or_else(|| bad("group numbers are too large"))?,
                            None => 0,
                        };
                        highest = Some(own);
                        own
                    }
                };
                let bytes = if let Some((expected, slot)) = seen.get(&key) {
                    if &source != expected {
                        return Err(bad(format!("groups[{i}]: group {key} is {}, not {}", expected.display(), source.display())));
                    }
                    inputs[*slot].1.clone()
                } else {
                    let data = read(&source, read_input(&source)?)?;
                    if !groups[i].is_null() {
                        seen.insert(key, (source.clone(), i));
                    }
                    data
                };
                keys.push(key);
                inputs.push((stem(&source, ""), bytes, range(pages, i)))
            }
            let passwords: Vec<_> = (0..n).map(password).collect();
            self.session.combine_grouped_reporting(&inputs, &keys, &passwords, policy).map_err(failed)?
        };
        let mut report = self.deliver(a, "Combined", combined.bytes)?;
        if !combined.renamed_fields.is_empty() {
            report["renamed_fields"] = json!(combined.renamed_fields)
        }
        Ok(report)
    }

    pub(crate) fn doc_split(&mut self, a: &Args) -> Result<Value> {
        let document = self.doc(a)?;
        let id = document.id;
        let title = stem(Path::new(&document.name), "part");
        let mut names = HashMap::new();
        let modes = (a.opt_int("every")?, a.opt_ints("before")?, a.opt_bool("bookmarks")? == Some(true), a.opt_num("max_mb")?);
        let split = |by| self.session.split(id, &by).map_err(failed);
        let parts = match modes {
            (None, None, false, Some(mb)) => {
                if mb <= 0. {
                    return Err(bad("max_mb must be positive"));
                }
                self.session.split_by_size(id, (mb * 1048576.) as usize).map_err(failed)?
            }
            (Some(n), None, false, None) => {
                if n < 1 {
                    return Err(bad("every must be a positive page count"));
                }
                split(SplitBy::PageCount(n as usize))?
            }
            (None, Some(cuts), false, None) => split(SplitBy::Before(one_based(&cuts)?))?,
            (None, None, true, None) => {
                let items = self.session.bookmark_splits(id);
                if items.is_empty() {
                    return Err(failed("the document has no top-level bookmarks"));
                }
                let mut starts = Vec::with_capacity(items.len());
                for (index, name) in items {
                    starts.push(index);
                    names.entry(index + 1).or_insert(name);
                }
                split(SplitBy::Before(starts))?
            }
            _ => return Err(bad("pass exactly one of every (pages per file), before (page numbers), bookmarks: true, or max_mb")),
        };
        let dir = self.destination_dir(a.str("out_dir")?)?;
        let mut reserved = HashSet::new();
        let mut numbers = HashMap::new();
        let mut outputs = Vec::with_capacity(parts.len());
        for (i, (first, last, data)) in parts.into_iter().enumerate() {
            let mut base = if let Some(name) = names.get(&first) {
                let safe = name.replace(|ch: char| !ch.is_alphanumeric() && !" -_.,()".contains(ch), "_");
                format!("{title}-{safe}")
            } else {
                format!("{title}-part{}", i + 1)
            };
            base.truncate(base.floor_char_boundary(200));
            let suffix = numbers.entry(base.to_lowercase()).or_insert(0);
            let filename = loop {
                *suffix += 1;
                let candidate = if *suffix == 1 { format!("{base}.pdf") } else { format!("{base}-{suffix}.pdf") };
                if reserved.insert(candidate.to_lowercase()) {
                    break candidate;
                }
            };
            let target = self.output_child(&dir, &filename)?;
            write_atomic(&target, &data)?;
            outputs.push(json!({"first_page":first,"last_page":last,"path":target.to_string_lossy()}))
        }
        Ok(json!({"files":outputs}))
    }
}
