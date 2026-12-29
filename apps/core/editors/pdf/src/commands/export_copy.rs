use super::*;
use skaf_pdf_engine::compare::OfficeFormat;

impl Editor {
    pub(super) fn export_pdf_office(
        &self,
        format: OfficeFormat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let doc = self.doc().context("Open a PDF first.")?;
        doc.check_copying()?;
        let name = Path::new(&doc.name)
            .with_extension(format.extension())
            .to_string_lossy()
            .into_owned();
        let worker = self.workspace.primary.session.output_copy_job(doc.id)?;
        self.prepare_export_copy(
            name,
            doc.path.as_deref().map(Path::new),
            move || {
                let (session, id) = worker()?;
                let doc = session
                    .get(id)
                    .context("The prepared PDF is unavailable.")?;
                let output = doc.export_office_checked(format)?;
                Ok((output.bytes, output.truncated_pages.len()))
            },
            window,
            cx,
        );
        Ok(())
    }

    pub(crate) fn prepare_export_copy(
        &self,
        name: String,
        source: Option<&Path>,
        export: impl FnOnce() -> Result<(Vec<u8>, usize)> + Send + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let directory = self
            .prefs
            .saving
            .folder(source)
            .or_else(dirs::document_dir)
            .unwrap_or_default();
        let worker = cx.background_spawn(async move { export() });
        cx.spawn_in(window, async move |this, cx| {
            let result = worker.await;
            let Ok((bytes, incomplete_pages)) = result else {
                let _ = cx.update(|window, cx| {
                    this.update(cx, |editor, cx| {
                        if let Err(error) = result {
                            editor.error(error, window, cx);
                        }
                    })
                });
                return;
            };
            if incomplete_pages > 0 {
                let response = cx.update(|window, cx| {
                    window.prompt(
                        PromptLevel::Warning,
                        "Some PDF content could not be exported",
                        Some(&format!(
                            "Text or images are missing on {incomplete_pages} page(s)."
                        )),
                        &[
                            PromptButton::Cancel("Cancel".into()),
                            PromptButton::Ok("Save Copy".into()),
                        ],
                        cx,
                    )
                });
                let Ok(response) = response else { return };
                if !response.await.is_ok_and(|choice| {
                    choice == 1 || (cfg!(target_os = "macos") && choice == 1001)
                }) {
                    return;
                }
            }
            let _ = cx.update(|window, cx| {
                this.update(cx, |editor, cx| {
                    editor.export_in(name, Arc::new(bytes), directory, window, cx);
                })
            });
        })
        .detach();
    }
}
