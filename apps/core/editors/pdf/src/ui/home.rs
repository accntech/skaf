use super::*;
use ::ui::home::{self, Format};
use gpui_component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use skaf_pdf_engine::OfficeKind;
use std::path::Path;

pub(crate) fn recent_icon(name: &str, missing: bool, c: Colors) -> gpui_component::Icon {
    let format = match OfficeKind::for_filename(name) {
        Some((OfficeKind::Docs, _)) => Format::Docs,
        Some((OfficeKind::Sheets, _)) => Format::Sheets,
        Some((OfficeKind::Slides, _)) => Format::Slides,
        None if name
            .rsplit_once('.')
            .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("pdf")) =>
        {
            Format::Pdf
        }
        None => return icon("file", 18.).text_color(c.muted),
    };
    icon(format.symbol(), 18.).text_color(if missing { c.muted } else { format.color(c) })
}

impl Editor {
    pub(super) fn home(&self, width: f32, window: &Window, cx: &Context<Self>) -> Stateful<Div> {
        let c = self.colors();
        let compact = width < 640.;
        let rail = width >= 844.;
        let actions = home::Actions {
            new: labeled("new", "plus", "New", Command::Ask(Form::NewFile), cx).primary(),
            open: labeled(
                "open-file",
                "folder-open",
                "Open file",
                Command::Pick(Pick::Open),
                cx,
            )
            .outline(),
            combine: labeled(
                "merge",
                "combine",
                "Combine files",
                Command::Pick(Pick::Combine),
                cx,
            ),
        };
        let formats = home::templates(compact, c, |format| {
            let id = match format {
                Format::Pdf => "new-pdf",
                Format::Docs => "new-docs",
                Format::Sheets => "new-sheets",
                Format::Slides => "new-slides",
            };
            button(id, format.new_label(), Command::New(format), cx).tip(format!(
                "{} · {}",
                format.name(),
                format.new_label()
            ))
        });
        let mut root = row().id("start").flex_1().min_h_0().items_stretch();
        let mut content = col()
            .w_full()
            .max_w(px(1000.))
            .flex_none()
            .gap(px(if compact { 16. } else { 24. }));
        if rail {
            root = root.child(actions.rail(APP_NAME, c));
        } else {
            content = content.child(actions.compact_header(APP_NAME, width < 520.));
        }
        let create = col()
            .gap(px(12.))
            .child(
                div()
                    .text_size(px(if compact { 18. } else { 22. }))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Create new"),
            )
            .child(formats);
        let recents = if self.prefs.recent.is_empty() {
            self.empty_recents(compact, cx)
        } else {
            self.recent_files(compact, window.last_input_was_touch(), cx)
        };
        root.child(::ui::smooth_scroll(
            col()
                .id("home-content")
                .flex_1()
                .min_w_0()
                .items_center()
                .overflow_y_scroll()
                .px(px(if compact {
                    16.
                } else if width < 940. {
                    24.
                } else {
                    40.
                }))
                .py(px(if compact { 16. } else { 28. }))
                .child(content.child(create).child(recents)),
        ))
    }

    fn recent_files(&self, narrow: bool, touch: bool, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let recent_heading = row()
            .h(px(32.))
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Recent documents"),
            )
            .child(spacer())
            .child(
                labeled("clear", "", "Clear list", Command::ClearRecent, cx).text_color(c.muted),
            );
        col().gap(px(4.)).child(recent_heading.mb(px(4.))).children(
            self.prefs.recent.iter().enumerate().map(|(i, p)| {
                let name = SharedString::from(document::name(p));
                let missing = self.missing_recents.contains(p);
                let muted = if missing {
                    c.muted.opacity(0.6)
                } else {
                    c.muted
                };
                let label = if missing {
                    format!("{name}, file not found").into()
                } else {
                    name.clone()
                };
                let editor = cx.weak_entity();
                let path = p.clone();
                let menu =
                    move |menu: PopupMenu, window: &mut Window, _: &mut Context<PopupMenu>| {
                        recent_menu(menu, window, &editor, &path, missing)
                    };
                let button_size = px(if touch { 32. } else { 24. });
                let open = bind(("recent", i), label, Command::Recent(p.clone()), cx)
                    .debug_selector(move || format!("recent-{i}"))
                    .w_full()
                    .h(px(if narrow { 44. } else { 40. }))
                    .pl(px(6.))
                    .pr(button_size + px(17.))
                    .gap(px(10.))
                    .child(recent_icon(&name, missing, c))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .child(name.clone())
                            .when(missing, |s| s.text_color(muted)),
                    )
                    .when(missing, |s| {
                        s.child(
                            div()
                                .debug_selector(move || format!("missing-recent-{i}"))
                                .flex_none()
                                .text_color(c.muted)
                                .child("Not found"),
                        )
                    })
                    .child(spacer())
                    .child(
                        div()
                            .min_w_0()
                            .max_w(px(if narrow { 72. } else { 300. }))
                            .truncate()
                            .text_color(muted)
                            .child(p.parent().map(document::name).unwrap_or_default()),
                    );
                let more = action_button(
                    format!("recent-actions-{i}"),
                    format!("Actions for {name}"),
                    |_, _, cx| cx.stop_propagation(),
                )
                .size(button_size)
                .text_color(c.muted)
                .child(icon("ellipsis", 16.))
                .tip("More actions")
                .dropdown_menu_with_anchor(Anchor::TopRight, menu.clone());
                div()
                    .id(("recent-row", i))
                    .relative()
                    .child(open)
                    .child(
                        row()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .right(px(7.))
                            .child(more),
                    )
                    .context_menu(menu)
                    .occlude(true)
            }),
        )
    }

    fn empty_recents(&self, narrow: bool, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let title = if self.prefs.remember_recent {
            "No recent documents"
        } else {
            "Recent file history is off"
        };
        div().child(
            bind("empty-recents", "Open file", Command::Pick(Pick::Open), cx)
                .aria_description(title)
                .debug_selector(|| "empty-recents".into())
                .w_full()
                .flex_col()
                .px(px(16.))
                .py(px(if narrow { 16. } else { 36. }))
                .gap(px(4.))
                .border_dashed()
                .border_color(c.muted.opacity(0.45))
                .drag_over::<ExternalPaths>(move |s, _, _, _| s.border_color(c.primary).bg(c.tint))
                .text_center()
                .child(
                    svg()
                        .data(include_bytes!(concat!(
                            env!("CARGO_MANIFEST_DIR"),
                            "/../../assets/empty-recents.svg"
                        )))
                        .w(px(if narrow { 50. } else { 80. }))
                        .h(px(if narrow { 40. } else { 64. }))
                        .mb(px(if narrow { 4. } else { 12. }))
                        .text_color(c.accent),
                )
                .child(
                    div()
                        .text_size(px(16.))
                        .line_height(px(22.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(
                    div()
                        .w_full()
                        .text_color(c.muted)
                        .child("Drop a file here or click to browse."),
                ),
        )
    }
}

fn recent_menu(
    menu: PopupMenu,
    window: &Window,
    editor: &WeakEntity<Editor>,
    path: &Path,
    missing: bool,
) -> PopupMenu {
    let command = |label, symbol, command: Command| {
        let editor = editor.clone();
        PopupMenuItem::new(label)
            .icon(icon(symbol, 15.))
            .on_click(move |_, window, cx| {
                _ = editor.update(cx, |e, cx| e.dispatch(command.clone(), window, cx));
            })
    };
    let reveal = if cfg!(target_os = "macos") {
        "Reveal in Finder"
    } else if cfg!(windows) {
        "Reveal in File Explorer"
    } else {
        "Show in folder"
    };
    let reveal_path = path.to_owned();
    let copy_path = path.to_string_lossy().into_owned();
    menu.accessibility_label("Recent document actions")
        .min_w(px(220.).min(window.viewport_size().width - px(16.)))
        .scrollable(true)
        .item(command(
            if missing { "Try opening again" } else { "Open" },
            "file",
            Command::Recent(path.to_owned()),
        ))
        .item(
            PopupMenuItem::new(reveal)
                .icon(icon("folder-open", 15.))
                .disabled(missing)
                .on_click(move |_, _, cx| cx.reveal_path(&reveal_path)),
        )
        .item(
            PopupMenuItem::new("Copy path")
                .icon(icon("link-2", 15.))
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(copy_path.clone()));
                }),
        )
        .separator()
        .item(command(
            "Remove from recent documents",
            "x",
            Command::RemoveRecent(path.to_owned()),
        ))
}
