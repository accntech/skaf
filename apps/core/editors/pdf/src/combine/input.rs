use super::*;

impl Editor {
    fn load_combine_files(
        &mut self,
        pending: Vec<(usize, String, InputFile)>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(workspace) = self.combine.as_ref() else {
            return;
        };
        let id = workspace.id;
        let cancelled = workspace.cancelled.clone();
        cx.spawn_in(w, async move |this, cx| {
            for (source, name, file) in pending {
                if cancelled.load(Ordering::Relaxed) {
                    break;
                }
                let result = cx
                    .background_spawn(async move { prepare(&name, file) })
                    .await;
                let _ = cx.update(|_, cx| {
                    this.update(cx, |editor, cx| {
                        if let Some(workspace) = editor.combine_workspace(id) {
                            workspace.install(source, result);
                            cx.notify();
                        }
                    })
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn add_combine_paths(
        &mut self,
        paths: Vec<PathBuf>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(workspace) = self
            .combine
            .as_mut()
            .filter(|ws| !ws.merging() && ws.overlay().is_none())
        else {
            return;
        };
        workspace.error = None;
        let mut pending = Vec::new();
        for path in paths {
            if workspace
                .sources
                .values()
                .any(|source| source.path.as_ref() == Some(&path))
            {
                continue;
            }
            let name = document::name(&path);
            let source = workspace.add(name.clone(), Some(path.clone()), None);
            pending.push((source, name, InputFile::Disk(path)));
        }
        self.load_combine_files(pending, w, cx);
    }

    pub(super) fn add_open_sources(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(ws) = self.combine.as_mut().filter(|ws| !ws.merging()) else {
            return;
        };
        let selected = std::mem::take(&mut ws.open_selection);
        let mut pending = Vec::new();
        for doc in self
            .workspace
            .primary
            .session
            .docs()
            .iter()
            .filter(|doc| selected.contains(&doc.id))
        {
            if ws.has_open_doc(doc) {
                continue;
            }
            let name = doc.name.clone();
            let id = ws.add(
                name.clone(),
                doc.path.as_ref().map(PathBuf::from),
                Some(doc.id),
            );
            match self.workspace.primary.session.output_copy_job(doc.id) {
                Ok(job) => pending.push((id, name, InputFile::Open(Box::new(job)))),
                Err(error) => ws.install(id, Err(error.into())),
            }
        }
        ws.error = None;
        self.dismiss_combine_overlay(w, cx);
        self.load_combine_files(pending, w, cx);
    }

    pub(super) fn choose_combine_paths(
        &mut self,
        folders: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_combine_overlay(w, cx);
        let Some(ws) = self
            .combine
            .as_mut()
            .filter(|ws| !ws.choosing() && !ws.merging())
        else {
            return;
        };
        ws.phase = CombinePhase::ChoosingFiles;
        let id = ws.id;
        let chosen = crate::file_picker::choose(
            w,
            cx,
            PathPromptOptions {
                files: !folders,
                directories: folders,
                multiple: true,
                prompt: Some(if folders { "Add folders" } else { "Add files" }.into()),
            },
            (!folders).then_some(crate::file_picker::FileTypes::Documents),
        );
        cx.spawn_in(w, async move |this, cx| {
            let result = match chosen.await {
                Ok(Some(paths)) if folders => {
                    cx.background_spawn(async move { folder_files(paths) })
                        .await
                }
                result => result.map(|paths| paths.unwrap_or_default()),
            };
            let _ = cx.update(|w, cx| {
                this.update(cx, |editor, cx| {
                    let Some(ws) = editor.combine_workspace(id) else {
                        return;
                    };
                    ws.phase = CombinePhase::Editing;
                    match result {
                        Ok(paths) if !paths.is_empty() => editor.add_combine_paths(paths, w, cx),
                        Ok(_) => (),
                        Err(error) => ws.error = Some(format!("{error:#}")),
                    }
                    cx.notify();
                })
            });
        })
        .detach();
        cx.notify();
    }
}
