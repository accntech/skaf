use super::*;
use gpui_component::menu::ContextMenuExt as _;

impl OpenDocument {
    pub(in crate::ui) fn with_menu(
        self,
        control: Control,
        cx: &Context<Editor>,
    ) -> impl IntoElement + use<> {
        let editor = cx.weak_entity();
        control.context_menu(move |menu, window, cx| {
            let Some(view) = editor.upgrade() else {
                return menu;
            };
            let state = view.read(cx);
            let tabs = state.ordered_tabs();
            let Some(index) = tabs.iter().position(|tab| tab.id == self) else {
                return menu;
            };
            let active = self.active(state) && !state.combine_open();
            let pinned = tabs[index].pinned;
            let path = self.path(state).map(PathBuf::from);
            let command = |label, symbol, cmd: Command| {
                let editor = editor.clone();
                PopupMenuItem::new(label)
                    .icon(icon(symbol, 15.))
                    .on_click(move |_, w, cx| {
                        _ = editor.update(cx, |e, cx| e.dispatch(cmd.clone(), w, cx));
                    })
            };
            let close = |label, targets: Vec<OpenDocument>| {
                let disabled = targets.is_empty();
                command(label, "x", Command::CloseTabs(targets)).disabled(disabled)
            };
            let pin = PopupMenuItem::new(if pinned { "Unpin tab" } else { "Pin tab" })
                .icon(icon(if pinned { "pin-off" } else { "pin" }, 16.))
                .on_click(move |_, _, cx| {
                    view.update(cx, |e, cx| e.set_tab_pinned(self, !pinned, cx));
                });
            let copy_path = path.clone();
            let reveal = if cfg!(target_os = "macos") {
                "Reveal in Finder"
            } else if cfg!(windows) {
                "Reveal in File Explorer"
            } else {
                "Show in folder"
            };
            // Use the visible order, then exclude pins from every bulk action.
            let unpinned = |tabs: &[TabInfo]| {
                tabs.iter()
                    .filter(|tab| !tab.pinned)
                    .map(|tab| tab.id)
                    .collect::<Vec<_>>()
            };
            let mut others = unpinned(&tabs);
            let all = close(
                if others.len() == tabs.len() {
                    "Close all tabs"
                } else {
                    "Close all unpinned tabs"
                },
                others.clone(),
            );
            let right = close("Close tabs to the right", unpinned(&tabs[index + 1..]));
            others.retain(|tab| *tab != self);
            menu.accessibility_label("Tab actions")
                .min_w(px(220.).min(window.viewport_size().width - px(16.)))
                .scrollable(true)
                .item(pin)
                .separator()
                .item(
                    command("Save as…", "save", Command::SaveTabAs(self))
                        .when(active, |item| item.action(Box::new(SaveAs))),
                )
                .item(
                    PopupMenuItem::new("Copy path")
                        .icon(icon("link-2", 15.))
                        .disabled(path.is_none())
                        .on_click(move |_, _, cx| {
                            if let Some(path) = &copy_path {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    path.to_string_lossy().into_owned(),
                                ));
                            }
                        }),
                )
                .item(
                    PopupMenuItem::new(reveal)
                        .icon(icon("folder-open", 15.))
                        .disabled(path.is_none())
                        .on_click(move |_, _, cx| {
                            if let Some(path) = &path {
                                cx.reveal_path(path);
                            }
                        }),
                )
                .separator()
                .item(
                    close("Close", vec![self]).when(active, |item| item.action(Box::new(CloseTab))),
                )
                .item(close("Close other tabs", others))
                .item(right)
                .item(all)
        })
    }
}
