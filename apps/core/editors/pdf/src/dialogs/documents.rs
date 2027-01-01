//! Quick Open searches Skaf's tabs and history without touching the filesystem.
use super::*;
use gpui_component::kbd::Kbd;
use nucleo_matcher::{
    Matcher, Utf32Str,
    pattern::{AtomKind, CaseMatching, Normalization, Pattern},
};
use std::{cmp::Reverse, path::Path};

pub(super) struct Entry {
    name: SharedString,
    path: Option<PathBuf>,
    pub(super) command: Command,
}

impl Editor {
    pub(super) fn document_entries(&self, query: &str) -> Vec<Entry> {
        let mut seen = BTreeSet::new();
        let mut entries = Vec::new();
        for doc in self.workspace.primary.session.docs() {
            let path = doc.path.as_deref().map(Path::new);
            seen.extend(path);
            if Some(doc.id) != self.pdf_active() {
                entries.push(Entry {
                    name: doc.display_name().into(),
                    path: path.map(Path::to_owned),
                    command: Command::Switch(doc.id),
                });
            }
        }
        for (id, tab) in self.workspace.secondary.iter() {
            let path = tab.path();
            seen.extend(path);
            if Some(id) != self.active_word() {
                entries.push(Entry {
                    name: tab.display_name().into(),
                    path: path.map(Path::to_owned),
                    command: Command::Word(word::Action::Switch(id)),
                });
            }
        }
        for (&id, tab) in &self.office_tabs {
            let path = tab.path.as_deref();
            seen.extend(path);
            if Some(id) != self.active_office() {
                entries.push(Entry {
                    name: tab.name.clone().into(),
                    path: tab.path.clone(),
                    command: Command::SwitchOffice(id),
                });
            }
        }
        for path in &self.prefs.recent {
            if seen.insert(path.as_path()) {
                entries.push(Entry {
                    name: document::name(path).into(),
                    path: Some(path.clone()),
                    command: Command::Recent(path.clone()),
                });
            }
        }
        if query.trim().is_empty() {
            return entries;
        }

        // Prefer names over folder matches and retain tab / recent order for ties.
        let pattern = Pattern::new(
            query,
            CaseMatching::Ignore,
            Normalization::Smart,
            AtomKind::Fuzzy,
        );
        let mut matcher = Matcher::default();
        let mut buffer = Vec::new();
        let mut score = |s: &str| pattern.score(Utf32Str::new(s, &mut buffer), &mut matcher);
        let mut matches = entries
            .into_iter()
            .filter_map(|entry| {
                let rank = score(&entry.name).map(|s| (true, s)).or_else(|| {
                    score(&entry.path.as_ref()?.to_string_lossy()).map(|s| (false, s))
                })?;
                Some((Reverse(rank), entry))
            })
            .collect::<Vec<_>>();
        matches.sort_by_key(|(rank, _)| *rank);
        matches.into_iter().map(|(_, entry)| entry).collect()
    }

    pub(super) fn document_results(
        &self,
        d: &Dialog,
        compact: bool,
        window: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let c = self.colors();
        let results = col()
            .id("document-results")
            .track_scroll(&d.scroll)
            .min_h_0()
            .max_h(px(356.))
            .overflow_y_scroll()
            .when(d.documents.is_empty(), |list| {
                let searching = d
                    .input
                    .as_ref()
                    .is_some_and(|input| !input.read(cx).value().trim().is_empty());
                list.child(
                    div()
                        .debug_selector(|| "documents-empty".into())
                        .p(px(12.))
                        .text_color(c.muted)
                        .child(if searching {
                            "No matching documents"
                        } else {
                            "No other open or recent documents"
                        }),
                )
            })
            .children(d.documents.iter().enumerate().map(|(i, entry)| {
                let path = entry.path.as_deref();
                let missing = matches!(entry.command, Command::Recent(_))
                    && path.is_some_and(|p| self.files.recents.missing().contains(p));
                let status = match entry.command {
                    Command::Recent(_) if missing => "Not found",
                    Command::Recent(_) => "Recent",
                    _ => "Open",
                };
                let detail = path.map(|path| {
                    if document::name(path) == entry.name.as_str() {
                        path.parent().unwrap_or(path)
                    } else {
                        path
                    }
                    .to_string_lossy()
                    .into_owned()
                });
                let label = format!(
                    "{}, {}, {status}",
                    entry.name,
                    detail.as_deref().unwrap_or("Unsaved")
                );
                let command = entry.command.clone();
                let symbol = match command {
                    Command::Switch(_) => {
                        icon(FileFormat::Pdf.symbol(), 17.).text_color(FileFormat::Pdf.color(c))
                    }
                    Command::Word(_) => {
                        icon(FileFormat::Docs.symbol(), 17.).text_color(FileFormat::Docs.color(c))
                    }
                    Command::SwitchOffice(id) => {
                        let format = OpenDocument::Office(id).format(self);
                        icon(format.symbol(), 17.).text_color(format.color(c))
                    }
                    _ => crate::ui::recent_icon(&entry.name, missing, c),
                };
                ::ui::control(("document-result", i), label.clone(), c)
                    .debug_selector(move || format!("document-result-{i}"))
                    .tooltip(move |_, cx| ::ui::tooltip(label.clone(), cx))
                    .reveal_on_focus(&d.scroll)
                    .h(px(if compact { 44. } else { 36. }))
                    .w_full()
                    .gap(px(8.))
                    .px(px(9.))
                    .when(i == d.selected, |s| {
                        s.surface(c.hover, None).aria_selected(true)
                    })
                    .child(symbol)
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_ellipsis_middle()
                            .child(entry.name.clone()),
                    )
                    .when_some(detail, |s, detail| {
                        s.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_ellipsis_middle()
                                .text_color(c.muted)
                                .text_size(px(12.))
                                .child(detail),
                        )
                    })
                    .when(path.is_none(), |s| s.child(spacer()))
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(12.))
                            .text_color(c.muted)
                            .child(status),
                    )
                    .on_click(cx.listener(move |editor, _, w, cx| {
                        editor.run_command(command.clone(), w, cx)
                    }))
            }));
        let footer_action =
            |id: &'static str, symbol: &str, label: &'static str, action: &'static dyn Action| {
                ::ui::action_button(id, label, move |_, window, cx| {
                    window.dispatch_action(action.boxed_clone(), cx);
                })
                .labeled(symbol, label)
                .when(compact, |b| b.px(px(6.)).gap(px(5.)))
                .children(Kbd::global_binding_for_action(action, window))
            };
        col()
            .min_h_0()
            .gap(px(6.))
            .child(::ui::smooth_scroll_with(results, &d.scroll))
            .child(
                row()
                    .flex_none()
                    .pt(px(6.))
                    .gap(px(4.))
                    .child(footer_action("new-document", "plus", "New…", &NewFile))
                    .child(footer_action(
                        "browse-documents",
                        "folder-open",
                        "Open file…",
                        &OpenFile,
                    )),
            )
    }
}
