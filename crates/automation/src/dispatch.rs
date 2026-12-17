use super::error::{Result, ToolError, failed};
use super::json::{Args, document_attachment_keys, info, one_based, parse_style_ranges, security, summary, text_style_levels};
use super::paths::{read_input, write_atomic};
use super::{Arc, Automation, Edit, Value, a11y, block_overlapping, comments, content, json, tools};

/// One piece of a tool's result.
#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    /// Structured data (MCP: a text block with the JSON plus `structuredContent`).
    Json(Value),
    /// A PNG image.
    Png { data: Vec<u8>, width: u32, height: u32 },
}

fn invalid(v: impl Into<String>) -> ToolError {
    ToolError::InvalidArgs(v.into())
}
fn view_transform_to_user(p: &baya_pdf_render::PageInfo, [a, b, c, d, e, f]: [f64; 6]) -> Result<[f64; 6]> {
    let det = a * d - b * c;
    if ![a, b, c, d, e, f, det].iter().all(|v| v.is_finite()) || det.abs() < 1e-9 {
        return Err(invalid("transform needs a finite matrix that keeps an area (a·d − b·c must not be 0)"));
    }
    let [x, y, r, t] = p.crop;
    let w = f64::from(r - x);
    let h = f64::from(t - y);
    if w.abs().min(h.abs()) < 1e-3 {
        return Err(invalid("the page has no area to transform in"));
    }
    let project = |x, y| {
        let [u, v] = p.user_to_view(x, y).map(f64::from);
        p.view_to_user((a * u + c * v + e) as f32, (b * u + d * v + f) as f32).map(f64::from)
    };
    let origin = project(x, y);
    let right = project(r, y);
    let top = project(x, t);
    let mut result = [0.; 6];
    for i in 0..2 {
        result[i] = (right[i] - origin[i]) / w;
        result[i + 2] = (top[i] - origin[i]) / h;
        result[i + 4] = origin[i] - result[i] * f64::from(x) - result[i + 2] * f64::from(y)
    }
    if result.iter().any(|v| !v.is_finite()) {
        return Err(invalid("the transform moves the image too far"));
    }
    Ok(result)
}
fn wrap(out: Value) -> Vec<Content> {
    vec![Content::Json(out)]
}
fn identities(windows: bool) -> Result<Value> {
    #[cfg_attr(not(any(target_os = "macos", target_os = "windows")), allow(unused_mut))]
    let mut ids: Vec<Value> = vec![];
    #[cfg_attr(not(target_os = "windows"), allow(unused_mut))]
    let mut unusable: Vec<Value> = vec![];
    #[cfg(target_os = "macos")]
    if !windows {
        use baya_pdf_engine::sign::keychain;
        for item in keychain::identities(None).map_err(failed)? {
            let cert = &item.certificate;
            ids.push(json!({"certificate":super::signing::cert_json(cert),"id":keychain::reference(cert)}))
        }
    }
    #[cfg(target_os = "windows")]
    if windows {
        use baya_pdf_engine::sign::windows;
        let store = windows::list().map_err(failed)?;
        for item in &store.ids {
            let cert = &item.certificate;
            ids.push(json!({"certificate":super::signing::cert_json(cert),"id":windows::reference(cert)}))
        }
        for item in &store.unusable {
            unusable.push(json!({"reason":item.reason,"subject":item.subject,"sha256":item.fingerprint,"no_private_key":item.no_private_key}))
        }
    }
    let mut result = json!({"count":ids.len()});
    result["ids"] = Value::Array(ids);
    if windows {
        result["unusable"] = Value::Array(unusable)
    }
    Ok(result)
}
impl Automation {
    pub fn call(&mut self, name: &str, args: &Value) -> Result<Vec<Content>> {
        let empty = Value::Object(Default::default());
        let input = if args.is_null() { &empty } else { args };
        let result = (|| {
            if !input.is_object() {
                return Err(invalid("arguments must be a JSON object"));
            }
            let spec = tools::find(name).ok_or_else(|| ToolError::UnknownTool(name.into()))?;
            tools::check_args(spec, input)?;
            let a = &Args(input);
            match name {
                "page_render" => self.page_render(a),
                "render_preview" => self.render_preview(a),
                "command_run" => self.command_run(a),
                "comment_image_preview" => self.comment_image_preview(a),
                "model_render" => self.model_render(a),
                _ => self.run_json(name, a).map(wrap),
            }
        })();
        self.forget_removed_header_footers();
        result
    }
    fn run_json(&mut self, name: &str, a: &Args) -> Result<Value> {
        let namespace = name.split('_').next().unwrap_or(name);
        match namespace {
            "accessibility" => self.dispatch_accessibility(name, a),
            "doc" => self.dispatch_document(name, a),
            "page" => self.dispatch_page(name, a),
            "text" | "image" | "ocr" => self.dispatch_text(name, a),
            "form" | "fill" | "xfa" | "js" => self.dispatch_forms(name, a),
            "comment" | "comments" | "redact" | "stamp" | "measure" => self.dispatch_annotations(name, a),
            "bookmark" | "link" | "links" | "action" | "view" => self.dispatch_navigation(name, a),
            "print" | "printer" | "printers" | "pdfa" | "standards" | "sign" => self.dispatch_production(name, a),
            "content" | "object" | "layer" | "model" | "attachment" => self.dispatch_objects(name, a),
            "command" | "edit" => self.dispatch_commands(name, a),
            _ => Err(ToolError::UnknownTool(name.into())),
        }
    }

    fn dispatch_accessibility(&mut self, name: &str, a: &Args) -> Result<Value> {
        match name {
            "accessibility_autotag_apply" => self.accessibility_autotag_apply(a),
            "accessibility_autotag_form_fields" => self.accessibility_autotag_form_fields(a),
            "accessibility_autotag_preview" => self.accessibility_autotag_preview(a),
            "accessibility_check" => self.a11y_check(a),
            "accessibility_figures" => self.accessibility_figures(a),
            "accessibility_find_untagged" => self.a11y_find_untagged(a),
            "accessibility_fix" => self.a11y_fix(a),
            "accessibility_layout_table_to_blocks" => self.accessibility_layout_table_to_blocks(a),
            "accessibility_mark_tag_artifact" => self.accessibility_mark_tag_artifact(a),
            "accessibility_mark_untagged_artifact" => self.accessibility_mark_untagged_artifact(a),
            "accessibility_move_tag" => self.accessibility_move_tag(a),
            "accessibility_report" => self.a11y_report(a),
            "accessibility_review_html" => self.a11y_review_html(a),
            "accessibility_review_load" => self.a11y_review_load(a),
            "accessibility_review_record" => self.a11y_review_record(a),
            "accessibility_review_save" => self.a11y_review_save(a),
            "accessibility_set_alt" => self.accessibility_set_alt(a),
            "accessibility_set_tag_property" => self.accessibility_set_tag_property(a),
            "accessibility_tag_content" => self.accessibility_tag_content(a),
            "accessibility_tags" => self.accessibility_tags(a),
            _ => Err(ToolError::UnknownTool(name.into())),
        }
    }

    fn dispatch_document(&mut self, name: &str, a: &Args) -> Result<Value> {
        match name {
            "doc_audit_redactions" => self.doc_audit_redactions(a),
            "doc_backdrops" => self.backdrops(a),
            "doc_batch" => self.doc_batch(a),
            "doc_bates_multi" => self.doc_bates_multi(a),
            "doc_close" => self.doc_close(a),
            "doc_combine" => self.doc_combine(a),
            "doc_compare" => self.doc_compare(a),
            "doc_compare_mark" => self.doc_compare_mark(a),
            "doc_compare_report" => self.doc_compare_report(a),
            "doc_convert_colours" => self.convert_colours(a),
            "doc_convert_spots" => self.convert_spots(a),
            "doc_create" => self.doc_create(a),
            "doc_create_multiple" => self.doc_create_multiple(a),
            "doc_export_data" => self.doc_export_data(a),
            "doc_export_office" => self.doc_export_office(a),
            "doc_fix_hairlines" => self.fix_hairlines(a),
            "doc_header_footers" => self.header_footers(a),
            "doc_hidden_info" => self.doc_hidden_info(a),
            "doc_import_data" => self.doc_import_data(a),
            "doc_initial_view" => self.doc_initial_view(a),
            "doc_inspect" => self.doc_inspect(a),
            "doc_open" => self.doc_open(a),
            "doc_optimize" => self.doc_optimize(a),
            "doc_print" => self.doc_print(a),
            "doc_protect" => self.doc_protect(a),
            "doc_remove_hidden" => self.doc_remove_hidden(a),
            "doc_rename" => self.doc_rename(a),
            "doc_rename_ink" => self.rename_ink(a),
            "doc_revisions" => self.doc_revisions(a),
            "doc_save" => self.doc_save(a),
            "doc_split" => self.doc_split(a),
            "doc_export_images" | "doc_export_text" | "doc_export_all_images" => self.export(name, a),
            "doc_header_footer" | "doc_watermark" | "doc_background" | "doc_printer_marks" | "doc_remove_marks" => self.marks(name, a),
            "doc_list" => {
                let mut v = json!({});
                v["documents"] = self.session.docs().iter().map(summary).collect();
                Ok(v)
            }
            "doc_info" => {
                let id = self.doc(a)?.id;
                let selected = if a.get("box_pages").is_none() { Default::default() } else { self.pages(a, "box_pages")?.into_iter().collect() };
                self.session.refresh_fonts(id);
                Ok(info(self.doc(a)?, &selected))
            }
            "doc_set_info" => self.apply(a, Edit::SetInfo { key: a.str("key")?.into(), value: a.str("value")?.into() }),
            "doc_open_revision" => {
                let id = self.doc(a)?.id;
                let number = a.opt_int("revision")?.ok_or_else(|| invalid("revision is required"))?;
                let handle = self.session.open_revision(id, number.try_into().unwrap_or_default()).map_err(failed)?;
                self.session.get(handle).map(summary).ok_or_else(|| failed("the document vanished"))
            }
            "doc_audit_space" => {
                let mut result = json!({});
                result["categories"] = self
                    .doc(a)?
                    .audit_space()
                    .iter()
                    .map(|row| json!({"category":row.category.label(),"percent":(100.*row.percent).round()/100.,"bytes":row.bytes}))
                    .collect();
                Ok(result)
            }
            "doc_unprotect" => {
                let mut v = self.apply(a, Edit::RemoveProtection)?;
                v["security"] = security(self.doc(a)?);
                Ok(v)
            }
            "doc_flatten" => {
                let fields = a.opt_bool("fields")? != Some(false);
                let comments = a.opt_bool("comments")? != Some(false);
                if fields || comments { self.apply(a, Edit::Flatten { fields, comments }) } else { Err(invalid("nothing to flatten")) }
            }
            "doc_reduce" => {
                let path = self.resolve(a.str("path")?, true)?;
                let d = self.doc(a)?;
                let before = d.bytes.len();
                let (data, merged, refused) = self.session.reduced_bytes(d.id).map_err(failed)?;
                let after = data.len();
                if after < before {
                    write_atomic(&path, &data)?
                }
                Ok(
                    json!({"path":path.to_string_lossy(),"bytes_before":before,"bytes_after":after,"written":after<before,"images_refused":refused,"merged_objects":merged}),
                )
            }
            _ => Err(ToolError::UnknownTool(name.into())),
        }
    }

    fn dispatch_page(&mut self, name: &str, a: &Args) -> Result<Value> {
        match name {
            "page_add_image" => self.page_add_image(a),
            "page_add_text" => self.page_add_text(a),
            "page_enhance_scan" => self.page_enhance_scan(a),
            "page_extract" => self.page_extract(a),
            "page_insert_blank" => self.insert_blank(a),
            "page_insert_file" => self.insert_file(a),
            "page_set_box" => self.page_set_box(a),
            "page_transition_set" => self.page_transition_set(a),
            "page_rotate" => self.rotate_selected(a),
            "page_enhance_camera" => self.camera(a),
            "page_number" => self.number_pages(a),
            "page_delete" | "page_move" | "page_reverse" | "page_duplicate" | "page_replace" | "page_template_spawn" | "page_template_set_hidden" => {
                self.change_pages(name, a)
            }
            "page_templates" => {
                let mut out = json!({});
                out["templates"] = self.doc(a)?.templates().into_iter().map(|item| json!({"hidden":item.hidden,"name":item.name})).collect();
                Ok(out)
            }
            "page_images" => self.describe_objects(name, a),
            _ => Err(ToolError::UnknownTool(name.into())),
        }
    }

    fn dispatch_text(&mut self, name: &str, a: &Args) -> Result<Value> {
        match name {
            "ocr_dictionary" => self.ocr_dictionary(a),
            "ocr_recognize" => self.ocr_recognize(a),
            "ocr_recognize_files" => self.ocr_recognize_files(a),
            "ocr_review_apply" => self.ocr_review_apply(a),
            "ocr_words" => self.ocr_words(a),
            "text_extract" => self.text_extract(a),
            "text_find" => self.text_find(a),
            "text_replace" => self.text_replace(a),
            "text_script" => self.text_script(a),
            "text_word_count" => self.text_word_count(a),
            #[cfg(not(target_arch = "wasm32"))]
            "ocr_models" => self.ocr_models(a),
            "ocr_status" => self.ocr_status(),
            "ocr_engines" => self.ocr_engines(),
            "text_styles" => {
                let mut out = json!({});
                out["styles"]=self.doc_to_copy(a)?.text_styles().into_iter().map(|item|{
 let style=item.style;json!({"size":style.size,"font":style.font,"italic":style.italic,"bold":style.bold,"sample":item.sample,"lines":item.lines,"pages":item.pages})
 }).collect();
                Ok(out)
            }
            "text_lines" | "image_hit" => self.describe_objects(name, a),
            "image_edit" | "image_save" => self.change_image(a, name == "image_save"),
            "text_prepare" | "text_paragraphs" | "text_font_files" | "text_font_import" | "text_fonts" | "text_edit_layout" | "text_edit" => {
                self.text_action(name, a)
            }
            _ => Err(ToolError::UnknownTool(name.into())),
        }
    }

    fn dispatch_forms(&mut self, name: &str, a: &Args) -> Result<Value> {
        match name {
            "fill_sign_add" => self.fill_sign_add(a),
            "fill_sign_date_format" => self.fill_sign_date_format(a),
            "form_actions" => self.form_actions(a),
            "form_add_field" => self.form_add_field(a),
            "form_add_field_table" => self.form_add_field_table(a),
            "form_calculation_order" => self.form_calculation_order(a),
            "form_copy_field" => self.form_copy_field(a),
            "form_delete_field" => self.form_delete_field(a),
            "form_detect_fields" => self.form_detect_fields(a),
            "form_fields" => self.form_fields(a),
            "form_fill" => self.form_fill(a),
            "form_focus" => self.form_focus(a),
            "form_merge_data" => self.form_merge_data(a),
            "form_reset" => self.form_reset(a),
            "form_set_actions" => self.form_set_actions(a),
            "form_set_image" => self.form_set_image(a),
            "form_set_props" => self.form_set_props(a),
            "form_set_script" => self.form_set_script(a),
            "form_tab_order" => self.form_tab_order(a),
            "js_advance" => self.js_advance(a),
            "js_document_scripts" => self.js_document_scripts(a),
            "js_enabled" => self.js_enabled(a),
            "js_event" => self.js_event(a),
            "js_page" => self.js_page(a),
            "js_run" => self.js_run(a),
            "js_set_document_script" => self.js_set_document_script(a),
            "xfa_to_static" => self.apply(a, Edit::XfaToStatic),
            _ => Err(ToolError::UnknownTool(name.into())),
        }
    }

    fn dispatch_annotations(&mut self, name: &str, a: &Args) -> Result<Value> {
        use baya_pdf_engine::measure::Kind;
        match name {
            "comment_add" => self.comment_add(a),
            "comment_delete" => self.comment_delete(a),
            "comment_edit" => self.comment_edit(a),
            "comment_list" => self.comment_list(a),
            "comment_lock" => self.comment_lock(a),
            "comment_mark" => self.comment_mark(a),
            "comment_popup" => self.comment_popup(a),
            "comment_reply" => self.comment_reply(a),
            "comment_set_status" => self.comment_set_status(a),
            "comments_copy" => self.comments_copy(a),
            "comments_hide" => self.comments_hide(a),
            "comments_paste" => self.comments_paste(a),
            "comments_summarize" => self.comments_summarize(a),
            "measure_export" => self.measurement_export(a),
            "measure_groups" => self.measurement_groups(a),
            "measure_info" => self.measurement_info(a),
            "measure_list" => self.measurement_list(a),
            "measure_scale" => self.measurement_scale(a),
            "measure_snap" => self.measurement_snap(a),
            "redact_apply" => self.redact_apply(a),
            "redact_clear" => self.redact_clear(a),
            "redact_mark" => self.redact_mark(a),
            "stamp_custom" => self.stamp_custom(a),
            "measure_group_add" | "measure_group_rename" | "measure_group_delete" | "measure_group_assign" => self.measurement_group_edit(a, name),
            "measure_area" => self.measurement_add(a, Kind::Area),
            "measure_distance" => self.measurement_add(a, Kind::Distance),
            "measure_perimeter" => self.measurement_add(a, Kind::Perimeter),
            "measure_radius" => self.measurement_add(a, Kind::Radius),
            "measure_diameter" => self.measurement_add(a, Kind::Diameter),
            "measure_angle" => self.measurement_add(a, Kind::Angle),
            _ => Err(ToolError::UnknownTool(name.into())),
        }
    }

    fn dispatch_navigation(&mut self, name: &str, a: &Args) -> Result<Value> {
        match name {
            "action_run" => self.action_run(a),
            "bookmark_copy" => self.bookmark_copy(a),
            "bookmark_export" => self.bookmark_export(a),
            "bookmark_import" => self.bookmark_import(a),
            "bookmark_list" => self.bookmark_listing(a),
            "bookmark_suggest" => self.bookmark_suggest(a),
            "link_add" => self.link_add(a),
            "link_delete" => self.link_delete(a),
            "link_edit" => self.link_edit(a),
            "link_list" => self.link_list(a),
            "link_open" => self.link_open(a),
            "link_run_javascript" => self.link_run_javascript(a),
            "links_from_urls" => self.links_from_urls(a),
            "links_remove" => self.links_remove(a),
            "view_reading_colors" => self.view_reading_colors(a),
            "action_list" => self.action_list(),
            "bookmark_from_structure" | "bookmark_from_text_styles" => {
                let request = if name == "bookmark_from_structure" {
                    Edit::BookmarksFromStructure
                } else {
                    Edit::BookmarksFromTextStyles { levels: text_style_levels(a)? }
                };
                let mut result = self.apply(a, request)?;
                let mut page = self.bookmark_listing(a)?;
                for k in ["bookmarks", "next"] {
                    result[k] = page[k].take()
                }
                Ok(result)
            }
            "bookmark_add" | "bookmark_move" | "bookmark_delete" | "bookmark_rename" | "bookmark_set_page" | "bookmark_set_style" => {
                self.bookmark_change(name, a)
            }
            _ => Err(ToolError::UnknownTool(name.into())),
        }
    }

    fn dispatch_production(&mut self, name: &str, a: &Args) -> Result<Value> {
        match name {
            "pdfa_convert" => self.pdfa_convert(a),
            "pdfa_verify" => self.pdfa_verify(a),
            "print_inks" => self.print_inks(a),
            "print_readiness" => self.print_readiness(a),
            "printer_options" => self.printer_options(a),
            "printer_papers" => self.printer_papers(a),
            "sign_document" => self.sign_document(a),
            "sign_id_create" => self.sign_id_create(a),
            "sign_list" => self.sign_list(a),
            "sign_trust" => self.sign_trust(a),
            "printers" => self.printers(),
            "print_color_profiles" => self.print_color_profiles(),
            "sign_windows_ids" | "sign_keychain_ids" => identities(name == "sign_windows_ids"),
            "standards_remove_id" => {
                use baya_pdf_engine::Standard;
                let standard = match a.str("standard")? {
                    "pdfx" => Standard::PdfX,
                    "pdfa" => Standard::PdfA,
                    x => return Err(invalid(format!("standard must be pdfa or pdfx, not {x}"))),
                };
                self.apply(a, Edit::RemoveStandardId { standard })
            }
            _ => Err(ToolError::UnknownTool(name.into())),
        }
    }

    fn dispatch_objects(&mut self, name: &str, a: &Args) -> Result<Value> {
        match name {
            "content_copy" => self.content_copy(a),
            "content_delete" => self.content_delete(a),
            "content_list" => self.content_list(a),
            "content_update" => self.content_update(a),
            "layer_set" => self.layer_set(a),
            "model_add" => self.model_add(a),
            "object_copy" => self.object_copy(a),
            "object_list" => self.object_list(a),
            "object_move" => self.object_move(a),
            "object_paste" => self.object_paste(a),
            "attachment_add" | "attachment_edit" | "attachment_delete" => self.attachment_change(name, a),
            _ => Err(ToolError::UnknownTool(name.into())),
        }
    }

    fn dispatch_commands(&mut self, name: &str, a: &Args) -> Result<Value> {
        match name {
            "command_batch" => self.command_batch(a),
            "command_list" => self.command_list(a),
            "edit_undo" | "edit_redo" => {
                let id = self.doc(a)?.id;
                let (field, title) = if name == "edit_undo" { ("undone", self.session.undo(id)) } else { ("redone", self.session.redo(id)) };
                let title = title.map_err(failed)?.to_string();
                let mut result = json!({});
                result[field] = Value::String(title);
                result["document"] = summary(self.doc(a)?);
                Ok(result)
            }
            _ => Err(ToolError::UnknownTool(name.into())),
        }
    }

    fn attachment_change(&mut self, op: &str, a: &Args) -> Result<Value> {
        if op == "attachment_delete" {
            return self.apply(a, Edit::DeleteAttachment { key: a.str("name")?.to_owned() });
        }
        if op == "attachment_add" {
            let file = self.resolve(a.str("path")?, false)?;
            let name = a.opt_str("name")?.map(str::to_owned).unwrap_or_else(|| file.file_name().unwrap_or_default().to_string_lossy().into_owned());
            let change = Edit::AddAttachment {
                mime: baya_pdf_engine::mime_for_name(&name).map(String::from),
                name,
                description: a.opt_str("description")?.map(String::from),
                bytes: read_input(&file)?,
            };
            let old: std::collections::HashSet<_> = document_attachment_keys(self.doc(a)?).into_iter().collect();
            let document = self.apply(a, change)?;
            let new = document_attachment_keys(self.doc(a)?).into_iter().find(|k| !old.contains(k)).unwrap_or_default();
            return Ok(json!({"document":document,"name":new}));
        }
        let (query, by_name) = match (a.opt_str("key")?, a.opt_str("name")?) {
            (Some(v), None) => (v, false),
            (None, Some(v)) => (v, true),
            _ => return Err(invalid("provide exactly one of key or name")),
        };
        let mut matches = self.doc(a)?.info.attachments.iter().filter_map(|file| {
            let baya_pdf_render::AttachmentSource::Document { key } = &file.source else { return None };
            (if by_name { file.name == query } else { key == query }).then_some(key)
        });
        let key = matches
            .next()
            .ok_or_else(|| {
                if by_name {
                    invalid(format!("there is no document attachment named {query:?}; use a name from doc_info"))
                } else {
                    invalid(format!("there is no document attachment with key {query:?}"))
                }
            })?
            .to_owned();
        if matches.next().is_some() {
            return Err(invalid(format!("more than one document attachment is named {query:?}; provide its key from doc_info")));
        }
        self.apply(a, Edit::EditAttachmentDescription { key, description: Some(a.str("description")?.into()) })
    }
    fn bookmark_change(&mut self, op: &str, a: &Args) -> Result<Value> {
        let index = || a.opt_int("position").map(|p| p.and_then(|v| usize::try_from(v.max(1) - 1).ok()).unwrap_or(usize::MAX));
        let parent = || a.opt_path("parent").map(Option::unwrap_or_default);
        if op == "bookmark_add" {
            let page = self.page(a)?;
            let [left, top] =
                self.doc(a)?.info.pages[page].xyz_for_view(a.bookmark_coordinate("left")?, a.bookmark_coordinate("top")?).map(|n| n.map(f64::from));
            return self.apply(a, Edit::AddBookmark { title: a.str("title")?.into(), left, top, page, parent: parent()?, index: index()? });
        }
        let path = a.path("path")?;
        let edit = match op {
            "bookmark_move" => Edit::MoveBookmark { from: path, to_parent: parent()?, index: index()? },
            "bookmark_rename" => Edit::RenameBookmark { path, title: a.str("title")?.into() },
            "bookmark_delete" => Edit::DeleteBookmark { path },
            "bookmark_set_page" => Edit::SetBookmarkPage { path, page: self.page(a)? },
            _ => {
                let bad = || invalid("color must be [r, g, b], each from 0 to 1");
                let col = a.nums::<3>("color").map_err(|_| bad())?;
                if col.is_some_and(|v| v.into_iter().any(|x| !(0.0..=1.0).contains(&x))) {
                    return Err(bad());
                }
                let bold = a.opt_bool("bold")?;
                let italic = a.opt_bool("italic")?;
                match (col, bold.is_some() || italic.is_some()) {
                    (None, false) => return Err(invalid("give color, bold or italic")),
                    (None, true) => Edit::SetBookmarkStyle { path, bold, italic },
                    (Some(_), false) => Edit::SetBookmarkColor { path, color: col },
                    (Some(_), true) => Edit::Batch {
                        label: "Style".into(),
                        edits: vec![Edit::SetBookmarkColor { path: path.clone(), color: col }, Edit::SetBookmarkStyle { path, bold, italic }],
                    },
                }
            }
        };
        self.apply(a, edit)
    }
    fn change_pages(&mut self, op: &str, a: &Args) -> Result<Value> {
        let pages = || self.pages(a, "pages");
        let edit = match op {
            "page_move" => Edit::MovePages { pages: pages()?, to: self.position(a, "to")? },
            "page_delete" => Edit::DeletePages { pages: pages()? },
            "page_reverse" => Edit::ReversePages { pages: self.selection(a, self.doc(a)?.info.pages.len())? },
            "page_duplicate" => Edit::DuplicatePages { pages: pages()?, at: self.opt_position(a, "at")? },
            "page_template_spawn" => Edit::SpawnTemplate {
                name: a.str("name")?.into(),
                rename: a.opt_bool("rename")? != Some(false),
                at: self.opt_position(a, "at")?.unwrap_or(self.doc(a)?.info.pages.len()),
            },
            "page_template_set_hidden" => {
                Edit::SetTemplateHidden { name: a.str("name")?.into(), hidden: a.opt_bool("hidden")?.ok_or_else(|| invalid("hidden is required"))? }
            }
            _ => {
                let pages = pages()?;
                let source = self.resolve(a.str("path")?, false)?;
                let src_pages = a.opt_ints("from_pages")?.as_deref().map(one_based).transpose()?.unwrap_or_else(|| (0..pages.len()).collect());
                let name = source.file_name().unwrap_or_default().to_string_lossy().into_owned();
                Edit::ReplacePages { pages, src_pages, name, bytes: Arc::new(read_input(&source)?) }
            }
        };
        self.apply(a, edit)
    }
    fn rotate_selected(&mut self, a: &Args) -> Result<Value> {
        use baya_pdf_engine::{PageOrientation as O, PageParity as P, filter_pages};
        let degrees = a.int("degrees")?;
        if degrees % 90 != 0 {
            return Err(invalid("degrees must be a multiple of 90"));
        }
        let info = &self.doc(a)?.info;
        let selection = self.selection(a, info.pages.len())?;
        let parity = match a.opt_str("subset")? {
            Some("odd") => P::Odd,
            Some("even") => P::Even,
            Some("all") | None => P::Both,
            Some(s) => return Err(invalid(format!("unknown subset {s:?} (all, even, odd)"))),
        };
        let orientation = match a.opt_str("orientation")? {
            Some("portrait") => O::Portrait,
            Some("landscape") => O::Landscape,
            None | Some("all") => O::Both,
            Some(s) => return Err(invalid(format!("unknown orientation {s:?} (all, landscape, portrait)"))),
        };
        let pages = filter_pages(info, &selection, parity, orientation);
        let rotated = pages.len();
        if rotated == 0 {
            return Err(failed("no pages match the filters"));
        }
        let mut result = self.apply(a, Edit::RotatePages { degrees, pages })?;
        result["rotated"] = rotated.into();
        Ok(result)
    }
    fn number_pages(&mut self, a: &Args) -> Result<Value> {
        use baya_pdf_organize::LabelStyle::*;
        let max = self.doc(a)?.info.pages.len();
        let check = |k| {
            usize::try_from(a.int(k)?)
                .ok()
                .and_then(|n| n.checked_sub(1))
                .filter(|&n| n < max)
                .ok_or_else(|| invalid(format!("from and to must satisfy 1 ≤ from ≤ to ≤ {max}")))
        };
        let (from, to) = (check("from")?, check("to")?);
        if from > to {
            return Err(invalid(format!("from and to must satisfy 1 ≤ from ≤ to ≤ {max}")));
        }
        let style = match a.opt_str("style")?.unwrap_or("decimal") {
            "none" => None,
            "upper-alpha" => UpperAlpha,
            "lower-alpha" => LowerAlpha,
            "upper-roman" => UpperRoman,
            "lower-roman" => LowerRoman,
            "decimal" => Decimal,
            x => return Err(invalid(format!("unknown style {x:?}"))),
        };
        let first = u32::try_from(a.opt_int("start")?.unwrap_or(1).max(1)).unwrap_or(u32::MAX);
        let prefix = a.opt_str("prefix")?.unwrap_or_default().to_owned();
        let mut reply = self.apply(a, Edit::NumberPages { from, to, first, prefix, style })?;
        reply["labels"] = self.doc(a)?.info.pages.iter().map(|p| json!(p.label)).collect();
        Ok(reply)
    }
    fn camera(&mut self, a: &Args) -> Result<Value> {
        use baya_pdf_engine::camera_clean::Look;
        let page = self.page(a)?;
        let d = self.doc(a)?;
        let id = d.id;
        let info = d.info.pages[page].clone();
        let supplied = a.nums::<8>("corners")?;
        let corners = if let Some(points) = supplied {
            std::array::from_fn(|i| info.view_to_user(points[2 * i] as f32, points[2 * i + 1] as f32).map(f64::from))
        } else {
            self.session.detect_camera_corners(id, page).ok_or_else(|| {
                failed("the document's edges could not be found on this page: pass \x60corners\x60 [x1, y1, x2, y2, x3, y3, x4, y4]")
            })?
        };
        let level = a.opt_int("level")?.unwrap_or_default();
        if !(0..=100).contains(&level) {
            return Err(invalid(format!("level must be between 0 and 100, not {level}")));
        }
        let look = a
            .opt_str("mode")?
            .map(|s| Look::from_name(s).ok_or_else(|| invalid(format!("unknown mode {s:?} (original, colour, greyscale, bw)"))))
            .transpose()?
            .unwrap_or(Look::Colour);
        let (_, messages) =
            self.session.with_own_js_output(id, |s| s.enhance_camera_page_at(id, page, corners, look, level as u8)).map_err(failed)?;
        let mut out = summary(self.doc(a)?);
        out["detected"] = supplied.is_none().into();
        out["corners"] =
            corners.into_iter().flat_map(|[x, y]| info.user_to_view(x as f32, y as f32)).map(|v| json!((v * 100.).round() / 100.)).collect();
        Ok(a11y::with_warnings(out, messages.errors))
    }
    fn describe_objects(&self, op: &str, a: &Args) -> Result<Value> {
        let p = self.page(a)?;
        let d = if op == "text_lines" { self.doc_to_copy(a)? } else { self.doc(a)? };
        let page = &d.info.pages[p];
        let view = |[x, y, u, v]: [f64; 4]| {
            let [l, t] = page.user_to_view(x as f32, y as f32);
            let [r, b] = page.user_to_view(u as f32, v as f32);
            [l.min(r), t.min(b), l.max(r), t.max(b)].map(|n| (f64::from(n) * 100.).round() / 100.)
        };
        let mut out = json!({"page":p+1});
        match op {
            "text_lines" => {
                let lines = d.text_lines(p);
                out["count"] = lines.len().into();
                out["lines"] = lines
                    .iter()
                    .enumerate()
                    .map(|(i, l)| json!({"font":l.base_font,"line":i+1,"rect":view(l.rect),"size":(l.size*100.).round()/100.,"text":l.text}))
                    .collect()
            }
            "image_hit" => {
                let bad = || invalid("point must contain two finite coordinates");
                let [x, y] = a.nums::<2>("point").map_err(|_| bad())?.filter(|v| v.iter().all(|n| n.abs() <= 1e9)).ok_or_else(bad)?;
                let at = page.view_to_user(x as f32, y as f32).map(f64::from);
                out["images"] = d
                    .page_images(p)
                    .iter()
                    .enumerate()
                    .filter(|(_, im)| im.contains(at) && d.image_shows_at(im, at))
                    .map(|(i, _)| Value::from(i + 1))
                    .collect()
            }
            _ => {
                let images = d.page_images(p);
                let opacity = d.page_image_opacities(p);
                out["count"] = images.len().into();
                out["images"]=images.iter().enumerate().map(|(i,item)|{
 let kind=if item.is_form{"form"}else{"image"};
 json!({"name":item.name,"image":i+1,"kind":kind,"rect":view(item.rect),"visible_rect":item.visible_rect.map(view),"has_editor_crop":item.has_editor_crop(),"opacity":opacity.get(i),"pixels":[item.width,item.height]})
 }).collect()
            }
        }
        Ok(out)
    }

    fn change_image(&mut self, a: &Args, save: bool) -> Result<Value> {
        use baya_pdf_engine::{ArrangeOrder as Z, ImageEdit as I};
        let page = self.page(a)?;
        let d = self.doc(a)?;
        let info = &d.info.pages[page];
        let count = d.page_images(page).len();
        let image = a.int("image")?;
        let index = usize::try_from(image)
            .ok()
            .and_then(|v| v.checked_sub(1))
            .filter(|&n| n < count)
            .ok_or_else(|| invalid(format!("image {image} is out of range: page {} has {count} images", page + 1)))?;
        if save {
            let (ext, data) = d.page_image_file(page, index).map_err(failed)?;
            let dest = self.resolve_image_output(a.str("path")?, ext)?;
            write_atomic(&dest, &data)?;
            return Ok(json!({"bytes":data.len(),"format":ext,"path":dest.to_string_lossy()}));
        }
        let op = a.str("action")?;
        let change = match op {
            "move" | "crop" => {
                let bad = || invalid(if op == "move" { "move needs rect: 4 numbers" } else { "crop needs rect: 4 numbers, the part to keep" });
                let [x, y, r, b] = a.nums::<4>("rect").map_err(|_| bad())?.ok_or_else(bad)?.map(|n| n as f32);
                let [x, y] = info.view_to_user(x, y);
                let [r, b] = info.view_to_user(r, b);
                let area = [x.min(r), y.min(b), x.max(r), y.max(b)].map(f64::from);
                if op == "crop" { I::Crop(area) } else { I::Move(area) }
            }
            "transform" => {
                let bad = || invalid("transform needs matrix: 6 numbers [a, b, c, d, e, f]");
                let m = a.nums::<6>("matrix").map_err(|_| bad())?.ok_or_else(bad)?;
                I::Transform(view_transform_to_user(info, m)?)
            }
            "rotate" => I::Rotate(a.opt_int("quarters")?.unwrap_or(1).rem_euclid(4) as i32),
            "rotate_by" => I::RotateBy(a.0["degrees"].as_f64().ok_or_else(|| invalid("rotate_by needs degrees: a number (clockwise)"))?),
            "flip_horizontal" | "flip_vertical" => I::Flip { horizontal: (op == "flip_horizontal") != (info.rotation % 180 == 90) },
            "opacity" => I::Opacity(
                a.0["opacity"]
                    .as_f64()
                    .filter(|n| (0.0..=1.).contains(n))
                    .ok_or_else(|| invalid("opacity needs opacity: a number from 0 (transparent) to 1 (opaque)"))?,
            ),
            "replace" => {
                let file = self.resolve(a.str("path")?, false)?;
                I::Replace { name: file.file_name().unwrap_or_default().to_string_lossy().into_owned(), bytes: Arc::new(read_input(&file)?) }
            }
            "bring_to_front" => I::Arrange(Z::BringToFront),
            "bring_forward" => I::Arrange(Z::BringForward),
            "send_backward" => I::Arrange(Z::SendBackward),
            "send_to_back" => I::Arrange(Z::SendToBack),
            "delete" => I::Delete,
            "ungroup" => I::Ungroup,
            "remove_crop" => I::RemoveCrop,
            _ => return Err(invalid(format!("unknown action {op:?}"))),
        };
        self.apply(a, Edit::EditPageImage { index, page, change })
    }
    fn font_files(&self, a: &Args) -> Result<Value> {
        use baya_pdf_engine::text_fonts;
        let folders = if let Some(v) = a.get("directories") {
            let paths = v.as_array().filter(|arr| arr.len() <= 16).ok_or_else(|| invalid("directories must be at most 16 paths"))?;
            let mut dirs = vec![];
            for item in paths {
                dirs.push(self.resolve(item.as_str().ok_or_else(|| invalid("directory must be a path"))?, false)?)
            }
            dirs
        } else if let Some(roots) = &self.roots {
            let dir =
                roots.read_root().ok_or_else(|| failed("automation filesystem access is not granted: read authority is absent: installed fonts"))?;
            vec![self.resolve(&dir.to_string_lossy(), false)?]
        } else {
            self.root.clone().map(|p| vec![p]).unwrap_or_else(text_fonts::installed_directories)
        };
        let mut out = json!({});
        out["fonts"] = text_fonts::discover(&folders).into_iter().map(|f| json!({"family":f.family,"font":f.face,"path":f.path})).collect();
        Ok(out)
    }
    fn text_action(&mut self, name: &str, a: &Args) -> Result<Value> {
        if name == "text_font_files" {
            return self.font_files(a);
        }
        let page = self.page(a)?;
        let d = self.doc(a)?;
        let id = d.id;
        let p = &d.info.pages[page];
        let rect = |[x, y, u, v]: [f64; 4]| {
            let [x, y] = p.user_to_view(x as f32, y as f32);
            let [u, v] = p.user_to_view(u as f32, v as f32);
            [x.min(u), y.min(v), x.max(u), y.max(v)]
        };
        match name {
            "text_prepare" => return self.prepare_text(a, page),
            "text_fonts" => {
                let mut out = json!({});
                out["fonts"] = d
                    .text_editor_fonts(page)
                    .into_iter()
                    .map(|f| {
                        let s = &f.resource;
                        json!({"font":f.face,"resource":s,"preview_only":s.starts_with("PCApproved"),"full_face":s.starts_with("PCFull")})
                    })
                    .collect();
                return Ok(out);
            }
            "text_font_import" => {
                let file = self.resolve(a.str("path")?, false)?;
                let data = baya_pdf_engine::input::read_limited(&file, 16 << 20)
                    .map_err(|e| if e.kind() == std::io::ErrorKind::FileTooLarge { invalid("font input exceeds 16 MiB") } else { failed(e) })?;
                let seen: std::collections::HashSet<_> = d.text_editor_fonts(page).into_iter().map(|f| f.resource).collect();
                let mut out = self.apply(a, Edit::RegisterTextFont { page, bytes: Arc::new(data) })?;
                for f in self.doc(a)?.text_editor_fonts(page) {
                    if !f.resource.starts_with("PCApproved") && !seen.contains(&f.resource) {
                        out["font"] = json!(f.face);
                        out["resource"] = json!(f.resource);
                        break;
                    }
                }
                return Ok(out);
            }
            "text_edit" if a.get("paragraph").is_none() => return self.line_edit(a, page),
            "text_paragraphs" => {
                self.doc_to_copy(a)?;
            }
            _ => {}
        }
        let blocks = d.text_blocks(page);
        if name == "text_paragraphs" {
            let mut out = json!({"page":page+1,"count":blocks.len()});
            let numbers = |row: &[usize]| row.iter().map(|n| Value::from(n + 1)).collect::<Value>();
            out["paragraphs"]=blocks.iter().enumerate().map(|(i,b)|{
 let r=rect(b.rect).map(|x|(f64::from(x)*100.).round()/100.);
 let mut record=json!({"text":b.text,"editor_text":b.editor_text,"paragraph":i+1,"rect":r,"font":b.base_font,"size":(100.*b.size).round()/100.});
 record["rows"]=b.rows.iter().map(|row|numbers(row)).collect();record["lines"]=numbers(&b.lines);record
 }).collect();
            self.record_listing(id, page, &blocks);
            return Ok(out);
        }
        let k = a.int("paragraph")?;
        let block = self.paragraph_index(id, page, k, &blocks)?;
        let source = blocks.get(block).ok_or_else(|| invalid(format!("paragraph {k} is out of range")))?;
        let mut style = baya_pdf_engine::BlockStyle {
            resource: a.opt_str("font_resource")?.map(String::from),
            size: a.opt_num("size")?,
            width: a.opt_num("width")?,
            ranges: parse_style_ranges(a.get("ranges"))?,
            ..Default::default()
        };
        if name == "text_edit_layout" {
            let draft = d.text_edit_layout(page, block, a.opt_str("text")?.unwrap_or(&source.editor_text), &style).map_err(failed)?;
            let mut out = json!({"page":page+1,"paragraph":k,"overflow":draft.overflow,"draft_rect":draft.draft_rect.map(rect),"source_rect":rect(draft.source_rect)});
            out["embedded_fonts"] = d.text_editor_fonts(page).into_iter().map(|f| json!({"face":f.face,"resource":f.resource})).collect();
            return Ok(out);
        }
        let text = a.opt_str("text")?.unwrap_or_else(|| {
            if a.get("aligns").is_some() {
                &source.editor_text
            } else if style.width.is_some() {
                &source.reflow_text
            } else {
                &source.text
            }
        });
        style.bold = a.opt_bool("bold")?;
        style.underline = a.opt_bool("underline")?;
        style.line_spacing = a.opt_num("line_spacing")?;
        style.paragraph_spacing = a.opt_num("paragraph_spacing")?;
        style.char_spacing = a.opt_num("char_spacing")?;
        style.scale = a.opt_num("scale")?;
        style.color = a.opt_str("color")?.map(comments::parse_color).transpose()?;
        style.align = a.opt_str("align")?.map(content::parse_align).transpose()?;
        style.aligns = content::opt_aligns(a)?.unwrap_or_default();
        if let Some(font) = a.opt_str("font")? {
            use baya_pdf_engine::FontFamily::*;
            let family = match font {
                "times" => Times,
                "courier" => Courier,
                "helvetica" => Helvetica,
                _ => return Err(invalid(format!("unknown font {font:?} (helvetica, times, courier)"))),
            };
            style.family = Some((family, style.bold.unwrap_or_default(), a.opt_bool("italic")?.unwrap_or_default()))
        }
        let mut moved = source.rect;
        if a.get("dx").is_some() || a.get("dy").is_some() {
            let offset = [a.opt_num("dx")?.unwrap_or_default(), a.opt_num("dy")?.unwrap_or_default()];
            for (i, v) in moved.iter_mut().enumerate() {
                *v += offset[i % 2]
            }
            style.offset = Some(offset)
        }
        let mut out = self.apply(a, Edit::EditTextBlock { page, block, text: text.to_owned(), style })?;
        let d = self.doc(a)?;
        let now = d.text_blocks(page);
        let edited = block_overlapping(&now, moved)
            .and_then(|n| now.get(n))
            .filter(|b| !text.trim().is_empty() && b.text.split_whitespace().flat_map(str::chars).eq(text.split_whitespace().flat_map(str::chars)));
        if let Some(b) = edited {
            out["paragraph"] = json!({"font":b.base_font,"lines":b.lines.len()});
            if d.allows_copying() {
                out["paragraph"]["text"] = json!(b.text)
            }
        }
        let stale = self.follow_edit(id, page, k, edited, &now);
        if !stale.is_empty() {
            out["stale_paragraphs"] = json!(stale)
        }
        Ok(out)
    }

    fn line_edit(&mut self, a: &Args, page: usize) -> Result<Value> {
        let original = self.doc(a)?.text_lines(page);
        let line = a.int("line")?;
        let Some(pos) = usize::try_from(line).ok().and_then(|n| n.checked_sub(1)).filter(|&n| n < original.len()) else {
            return Err(invalid(format!("line {line} is out of range: page {} has {} lines", page + 1, original.len())));
        };
        let text = a.str("text")?;
        let wanted: String = text.chars().filter(|c| !c.is_whitespace() && !matches!(c, '\u{1c}'..='\u{1e}')).collect();
        let mut out = self.apply(a, Edit::EditTextLine { page, line: pos, text: text.into() })?;
        let d = self.doc(a)?;
        let updated = d.text_lines(page);
        let mut location = None;
        let mut changed = None;
        let mut exact = None;
        let same = |s: &str| s.split_whitespace().flat_map(str::chars).eq(wanted.chars());
        for (i, item) in updated.iter().enumerate() {
            if changed.is_none() && original.get(i).is_some_and(|prev| prev.text != item.text) {
                changed = Some(i)
            }
            if item.rect[..2] == original[pos].rect[..2] {
                location.get_or_insert(i);
                if same(&item.text) {
                    exact = Some(i);
                    break;
                }
            }
        }
        let visible = exact.or_else(|| changed.into_iter().chain([pos]).find(|&i| updated.get(i).is_some_and(|l| same(&l.text))));
        let reported = visible.or_else(|| (!wanted.is_empty()).then_some(location.unwrap_or(pos)));
        if let Some(i) = reported
            && let Some(row) = updated.get(i)
        {
            out["line"] = json!({"index":i+1,"font":row.base_font});
            if visible.is_some() && d.allows_copying() {
                out["line"]["text"] = json!(row.text)
            }
        }
        Ok(out)
    }
    fn text_script(&mut self, a: &Args) -> Result<Value> {
        use baya_pdf_engine::text_script::{Script, toggle};
        let name = a.str("script")?;
        let script = match name {
            "subscript" => Script::Sub,
            "superscript" => Script::Super,
            _ => return Err(invalid(format!("unknown script {name:?} (superscript, subscript)"))),
        };
        let page = self.page(a)?;
        let paragraph = a.int("paragraph")?;
        let d = self.doc(a)?;
        let blocks = d.text_blocks(page);
        let pos = self.paragraph_index(d.id, page, paragraph, &blocks)?;
        let text = &blocks.get(pos).ok_or_else(|| invalid(format!("paragraph {paragraph} is out of range")))?.editor_text;
        let range=a.opt_ints("range")?.map(|pair|{
 let bad=||invalid(format!("range must be [start, end]: UTF-8 byte offsets of the paragraph's editor_text (from text_paragraphs) with start < end <= {}, on character boundaries",text.len()));
 let &[l,r]=pair.as_slice() else{return Err(bad())};
 let span=usize::try_from(l).map_err(|_|bad())?..usize::try_from(r).map_err(|_|bad())?;
 if span.is_empty()||text.get(span.clone()).is_none(){return Err(bad())}
 Ok(span)
 }).transpose()?;
        let (updated, _) =
            toggle(text, range.as_ref(), script).ok_or_else(|| invalid(format!("nothing to change: no character of the text has a {name} form")))?;
        let data = json!({"doc":d.id.0,"page":page+1,"paragraph":paragraph,"text":updated});
        let mut out = self.text_action("text_edit", &Args(&data))?;
        out["script"] = name.into();
        Ok(out)
    }
    fn page_enhance_scan(&mut self, a: &Args) -> Result<Value> {
        use baya_pdf_engine::scan_clean::ScanCleanSettings as Settings;
        let pages = a.get("pages").map(|_| self.pages(a, "pages")).transpose()?.unwrap_or_default();
        let mut opts = match a.opt_int("level")? {
            None => Settings::at(Settings::default().level),
            Some(n) if (0..=100).contains(&n) => Settings::at(n as u8),
            Some(v) => return Err(invalid(format!("level must be between 0 and 100, not {v}"))),
        };
        opts.despeckle = a.opt_bool("despeckle")?.unwrap_or(opts.despeckle);
        opts.edge_shadows = a.opt_bool("edge_shadows")?.unwrap_or(opts.edge_shadows);
        let id = self.doc(a)?.id;
        let (report, js) = self.session.with_own_js_output(id, |s| s.enhance_scanned_pages(id, &pages, opts)).map_err(failed)?;
        let numbers = |ids: &[usize]| ids.iter().map(|n| Value::from(n + 1)).collect::<Value>();
        let mut result = summary(self.doc(a)?);
        result["not_scanned"] = numbers(&report.not_scanned);
        result["pages_cleaned"] = numbers(&report.pages);
        result["images"] = json!(report.images);
        result["skipped"] = report.skipped.iter().map(|item| json!({"name":item.name,"reason":item.reason,"pages":numbers(&item.pages)})).collect();
        Ok(a11y::with_warnings(result, js.errors))
    }
}

impl Automation {
    fn resolve_image_output(&self, path: &str, ext: &str) -> Result<std::path::PathBuf> {
        let mut dest = self.resolve(path, true)?;
        if dest.is_dir() {
            return Err(failed(format!("{}: is a folder, not a file", dest.display())));
        }
        if dest.extension().is_none() {
            dest.set_extension(ext);
            dest = self.resolve(dest.to_str().ok_or_else(|| invalid("invalid output path"))?, true)?;
        }
        Ok(dest)
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn registered_json_tools_with_required_arguments_reach_their_handler() {
        let mut session = super::Automation::new();
        let empty = serde_json::json!({});
        for tool in crate::tools() {
            // These five tools return content directly from call(). Requiring an argument here
            // also avoids invoking host discovery such as printers and signing identities.
            if matches!(tool.name, "page_render" | "render_preview" | "command_run" | "comment_image_preview" | "model_render")
                || tool.input_schema["required"].as_array().is_none_or(Vec::is_empty)
            {
                continue;
            }
            let result = session.run_json(tool.name, &super::Args(&empty));
            assert!(!matches!(result, Err(super::ToolError::UnknownTool(_))), "{}", tool.name);
        }
        for name in ["doc_unknown", "unknown_tool"] {
            assert!(matches!(session.run_json(name, &super::Args(&empty)), Err(super::ToolError::UnknownTool(tool)) if tool == name));
        }
    }

    #[cfg(unix)]
    #[test]
    fn checks_the_final_image_name() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("allowed");
        std::fs::create_dir(&root)?;
        let blocked = dir.path().join("out.png");
        std::fs::write(&blocked, b"keep")?;
        std::os::unix::fs::symlink(&blocked, root.join("image.png"))?;
        let tools = super::Automation::new().with_root(root)?;
        assert!(tools.resolve_image_output("image", "png").is_err());
        assert!(tools.resolve_image_output("image", "jpg").is_ok());
        Ok(())
    }
}
