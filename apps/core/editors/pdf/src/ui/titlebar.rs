use super::*;
use ::ui::chrome::{self, DocumentTab};

use desktop_shell::titlebar::{Action as BarAction, TITLEBAR_ICON_SIZE, Titlebar, titlebar_icon};

impl Editor {
    fn theme_button(&self, compact: bool, cx: &Context<Self>) -> Button {
        let current = self.prefs.theme_mode();
        let next = current.next();
        let (label, symbol) = current.presentation();
        let (next_label, _) = next.presentation();
        let tip = SharedString::from(format!("Theme, {label}. Switch to {next_label}"));
        titlebar_icon(
            button("theme", tip.clone(), Command::SetTheme(next), cx),
            symbol,
            tip,
            compact,
        )
    }

    pub(super) fn titlebar(&self, width: f32, window: &Window, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let compact = compact_workspace(width);
        let combine = self.combine_open();
        let document = self.doc().filter(|_| !combine);
        let title = document
            .map(Document::display_name)
            .or_else(|| {
                self.word()
                    .filter(|_| !combine)
                    .map(|tab| tab.display_name().to_owned())
            })
            .or_else(|| {
                self.active_office()
                    .filter(|_| !combine)
                    .and_then(|id| self.office_tabs.get(&id))
                    .map(|tab| tab.name.clone())
            });
        let home = !combine && title.is_none();
        let navigation = if home {
            self.home_back_command().map(|command| {
                if compact {
                    btn("home-back", "arrow-left", "Back to document", command, cx)
                        .w(px(TOUCH_TARGET))
                } else {
                    button("home-back", "Back", command, cx)
                        .h(px(24.))
                        .px(px(10.))
                        .gap(px(7.))
                        .font_weight(FontWeight::MEDIUM)
                        .child(icon("arrow-left", TITLEBAR_ICON_SIZE))
                        .child("Back")
                }
            })
        } else {
            Some(
                titlebar_icon(
                    button("home", "Home", Command::Home, cx),
                    "home",
                    "Home".into(),
                    compact,
                )
                .when(compact && combine, |b| b.w(px(TOUCH_TARGET))),
            )
        };
        let workspace = combine.then(|| {
            let bar = row()
                .h_full()
                .flex_1()
                .min_w_0()
                .gap(px(if compact { 4. } else { 8. }));
            let mut tabs = self.ordered_tabs();
            let regular = tabs.split_off(tabs.partition_point(|tab| tab.pinned));
            let render = |info| {
                let navigation::TabInfo {
                    id,
                    name,
                    dirty,
                    pinned,
                    ..
                } = info;
                let (select, action) = id.controls(self, &name, pinned, cx);
                let mut colors = c;
                let format = id.format(self);
                colors.file_icon = format.color(c);
                let symbol = format.symbol();
                let tab = DocumentTab {
                    name: name.into(),
                    symbol,
                    active: false,
                    dirty,
                };
                id.with_menu(tab.render(select, action, compact, colors), cx)
            };
            bar.when(!tabs.is_empty(), |bar| {
                bar.child(::ui::smooth_scroll(
                    row()
                        .id("combine-pinned-tabs")
                        .min_w_0()
                        .max_w(relative(0.4))
                        .overflow_x_scroll()
                        .gap(px(4.))
                        .children(tabs.into_iter().map(render)),
                ))
            })
            .child(::ui::smooth_scroll(
                chrome::tab_strip(compact)
                    .debug_selector(|| "titlebar-tabs".into())
                    .children(regular.into_iter().map(render))
                    .child(
                        button(
                            "combine-workspace-tab",
                            "Combine files",
                            Command::Pick(Pick::Combine),
                            cx,
                        )
                        .h(px(chrome::TITLEBAR_TAB_HEIGHT))
                        .px(px(10.))
                        .gap(px(7.))
                        .selected(true)
                        .child(icon("combine", 15.))
                        .child("Combine files"),
                    ),
            ))
        });
        let protection = document.filter(|doc| doc.security_pending()).map(|doc| {
            if doc.security_summary().is_some() {
                "Save to protect"
            } else {
                "Save to remove protection"
            }
        });
        let bar = chrome::titlebar(compact, window, c)
            .capture_any_mouse_down(cx.listener(Self::keep_text_caret));
        Titlebar {
            width,
            compact,
            colors: c,
            title,
            pdf: document.is_some(),
            presentation: self
                .active_document()
                .is_some_and(|tab| tab.format(self) == FileFormat::Slides),
            save_copy: self.active_office().is_some(),
            navigation,
            workspace,
            protection,
            theme: self.theme_button(compact, cx),
        }
        .render(bar, window, |id, label, action| {
            let command = match action {
                BarAction::Print => Command::Ask(Form::Print),
                BarAction::Save => Command::Save(false),
                BarAction::Commands => Command::Ask(Form::Commands),
                BarAction::ToggleFocusMode => Command::ToggleFocusMode,
                BarAction::Settings => Command::Ask(Form::Settings(SettingsSection::General)),
                BarAction::Documents => Command::Ask(Form::Documents),
            };
            button(id, label, command, cx)
        })
    }
}
