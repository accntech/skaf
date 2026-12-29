//! Review a second document or export a copy without changing the active file.
use super::*;
use crate::files::FileTypes;
use skaf_docs::review;

pub trait WordDocumentToolsExt: Host {
    fn compare_word(
        &mut self,
        combine: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        if !self.commit_word_equation(window, cx) {
            return Ok(());
        }
        let action = if combine {
            review::Action::Combine
        } else {
            review::Action::Compare
        };
        let tab = self.word().context("Open the original document first.")?;
        ensure!(
            tab.command_enabled(action.command()) && !tab.storage.is_encrypted(),
            "Choose an editable document without an opening password."
        );
        let original = tab.session.doc.clone();
        let author = tab.session.author.clone();
        let picked = Self::choose(
            window,
            cx,
            PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some("Open the revised document".into()),
            },
            Some(FileTypes::Docs),
        );
        cx.spawn_in(window, async move |editor, cx| {
            let result = async {
                let Some(path) = picked.await?.and_then(|paths| paths.into_iter().next()) else {
                    return Ok(None);
                };
                cx.background_spawn(async move {
                    review::compare(original, &path, author, action).map(Some)
                })
                .await
            }
            .await;
            let _ = cx.update(|window, cx| {
                editor.update(cx, |editor, cx| match result {
                    Ok(Some(review::Comparison {
                        document,
                        changes,
                        used_fallback,
                    })) => {
                        editor.add_word(skaf_docs::Storage::default(), document, window, cx);
                        if let Some(tab) = editor.word_mut() {
                            tab.name = if combine {
                                "Combined revisions.docx"
                            } else {
                                "Document comparison.docx"
                            }
                            .into();
                            tab.session.dirty = true;
                            tab.session.view.show_markup = true;
                        }
                        let mut message = format!(
                            "Found {changes} changes. Review the tracked changes before saving."
                        );
                        if used_fallback {
                            message.push_str(" Some changes are shown as larger replacements.");
                        }
                        editor.message(message, cx);
                    }
                    Ok(None) => {}
                    Err(error) => editor.error(error, window, cx),
                })
            });
        })
        .detach();
        Ok(())
    }

    fn export_word_copy(
        &self,
        format: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let tab = self.word().context("Open a Word document first.")?;
        let export = tab.storage.export_copy_job(&tab.session.doc, format)?;
        let name = Path::new(&tab.name)
            .with_extension(format)
            .to_string_lossy()
            .into_owned();
        self.export_copy(name, tab.storage.path(), export, window, cx);
        Ok(())
    }
}
impl<T: Host> WordDocumentToolsExt for T {}
