//! List tools share their galleries between the command bar and More formatting.
use super::*;
use gpui_component::scroll::{Scrollbar, ScrollbarMode};
use skaf_docs::doc::{
    numbering::{Counters, ListKind, NumberingIndex, levels_for},
    props::NumRef,
    section::NumFormat,
};
use skaf_ui::{Button, action_button, field};

mod define;
mod library;
use define::Definition;
use library::{Section, Tile};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Gallery {
    Bullets,
    Numbers,
    Multi,
}

impl Gallery {
    fn trigger(self) -> (&'static str, &'static str, &'static str, &'static str) {
        match self {
            Self::Bullets => ("para.bullets", "Bullets", "list", "word-bullet-picker"),
            Self::Numbers => (
                "para.numbering",
                "Numbering",
                "list-ordered",
                "word-number-picker",
            ),
            Self::Multi => (
                "para.multilevel",
                "Multilevel list",
                "list-multilevel",
                "word-multilevel-picker",
            ),
        }
    }

    fn library_title(self) -> &'static str {
        match self {
            Self::Bullets => "Bullet Library",
            Self::Numbers => "Numbering Library",
            Self::Multi => "Multilevel List",
        }
    }

    fn define_title(self) -> &'static str {
        match self {
            Self::Bullets => "Define New Bullet",
            Self::Numbers => "Define New Number Format",
            Self::Multi => "Define New Multilevel List",
        }
    }
}

#[derive(Default)]
pub(in crate::word) struct ListState {
    recent: Vec<char>,
    pub(super) picker: Option<Picker>,
}

pub(super) struct Picker {
    kind: Gallery,
    focus: FocusHandle,
    scroll: ScrollHandle,
    sections: Vec<Section>,
    definition: Option<Definition>,
}

impl ListState {
    pub(in crate::word) fn dismiss(&mut self) {
        self.picker = None;
    }

    pub(in crate::word) fn remember(&mut self, marker: &str) {
        if let Some(ch) = marker
            .chars()
            .next()
            .filter(|_| marker.chars().count() == 1)
        {
            self.recent.retain(|&item| item != ch);
            self.recent.insert(0, ch);
            self.recent.truncate(5);
        }
    }
}

const GALLERIES: [Gallery; 3] = [Gallery::Bullets, Gallery::Numbers, Gallery::Multi];

pub(super) fn menu_items(mut menu: PopupMenu, target: &MenuTarget) -> PopupMenu {
    for kind in GALLERIES {
        let open = target.apply(move |editor, w, cx| {
            editor.open_list_gallery(kind, cx);
            if let Some(picker) = editor.word().and_then(|tab| tab.lists.picker.as_ref()) {
                w.focus(&picker.focus, cx);
            }
        });
        menu = menu.item(
            PopupMenuItem::new(format!("{}…", kind.library_title()))
                .icon(menu_icon(kind.trigger().2))
                .on_click(move |_, w, cx| open(w, cx)),
        );
    }
    menu
}

pub(super) fn buttons(
    id: WordId,
    tab: &WordTab,
    state: &FormatState,
    c: Colors,
    w: &Window,
    cx: &Context<Editor>,
) -> [Div; 3] {
    let para = &state.paragraph;
    let multi = para.numbering.is_some_and(|n| {
        (0..9).any(|i| {
            tab.session
                .doc
                .numbering
                .level(n.num, i)
                .is_some_and(|level| {
                    level.style.is_some()
                        || level.legal
                        || skaf_docs::doc::numbering::template_levels(&level.text).len() > 1
                })
        })
    });
    GALLERIES.map(|kind| {
        let (command, label, symbol, key) = kind.trigger();
        let (main, selected) = match kind {
            Gallery::Bullets => ("word-bullets", state.bullets == Some(true)),
            Gallery::Numbers => ("word-numbering", !multi && state.bullets == Some(false)),
            Gallery::Multi => ("word-multilevel", multi),
        };
        let enabled = tab.command_enabled(command);
        let open = move |editor: &mut Editor,
                         _: &MouseDownEvent,
                         _: &mut Window,
                         cx: &mut Context<Editor>| {
            cx.stop_propagation();
            if editor.words.active == Some(id) {
                editor.open_list_gallery(kind, cx);
            }
        };
        let button = action_button(
            main,
            label,
            cx.listener(move |editor, _, w, cx| {
                cx.stop_propagation();
                if editor.words.active != Some(id) {
                    return;
                }
                if kind != Gallery::Multi {
                    editor.run_word(command, json!({}), w, cx);
                } else if multi {
                    editor.run_word(command, json!({"off":true}), w, cx);
                } else {
                    // The generic toggle treats every numbered list as the same kind.
                    editor.run_word(
                        "list.define",
                        json!({"levels":library::outline_levels(ListKind::Legal)}),
                        w,
                        cx,
                    );
                }
            }),
        )
        .tool_icon(symbol, label)
        .enabled(enabled)
        .selected(selected)
        .when(enabled, |b| {
            b.on_mouse_down(MouseButton::Right, cx.listener(open))
        });
        let tool = div().relative().flex_none().child(button);
        if !enabled {
            return tool;
        }
        let title = kind.library_title();
        let corner = flyout::corner_button(Button::new(key, title), title)
            .on_mouse_down(MouseButton::Right, cx.listener(open));
        let popup = Popover::new((key, id.0)).trigger(corner).p(px(6.));
        let popup = with_gallery(id, tab, kind, popup, cx, |picker| {
            let height = (more_height(w) - px(12.)).clamp(px(24.), px(570.));
            picker.view(id, &tab.session.doc, c, px(278.), height, cx)
        });
        tool.child(div().absolute().right_0().bottom_0().occlude().child(popup))
    })
}

impl Picker {
    pub(super) fn in_menu(
        &self,
        tab: &WordTab,
        popup: Popover,
        compact: CompactMore,
        c: Colors,
        w: &Window,
        cx: &Context<Editor>,
    ) -> Popover {
        let id = compact.target.tab;
        let inset = px(6.);
        let back = self.definition.is_none().then(|| compact.back());
        let header = if back.is_some() { BACK_HEIGHT } else { px(0.) };
        with_gallery(id, tab, self.kind, popup.appearance(false), cx, |picker| {
            let height = (more_height(w) - header - inset * 2.).max(px(24.));
            let body = picker.view(id, &tab.session.doc, c, MORE_WIDTH - inset * 2., height, cx);
            picker_panel(body, inset, back, cx)
        })
    }
}

fn with_gallery(
    id: WordId,
    tab: &WordTab,
    kind: Gallery,
    popup: Popover,
    cx: &Context<Editor>,
    view: impl FnOnce(&Picker) -> Div,
) -> Popover {
    let picker = tab.lists.picker.as_ref().filter(|p| p.kind == kind);
    popup
        .open(picker.is_some())
        .on_open_change(cx.listener(move |editor, open: &bool, w, cx| {
            if editor.words.active != Some(id) {
                return;
            }
            if *open {
                editor.open_list_gallery(kind, cx);
            } else if let Some(tab) = editor.word_mut()
                && tab.lists.picker.as_ref().is_some_and(|p| p.kind == kind)
            {
                tab.lists.dismiss();
                w.focus(&editor.focus, cx);
                cx.notify();
            }
        }))
        .when_some(picker, |popup, picker| {
            popup.track_focus(&picker.focus).child(view(picker))
        })
}

impl Editor {
    fn open_list_gallery(&mut self, kind: Gallery, cx: &mut Context<Self>) {
        if let Some(tab) = self
            .word_mut()
            .filter(|t| t.command_enabled(kind.trigger().0))
        {
            tab.lists.picker = Some(Picker {
                kind,
                focus: cx.focus_handle(),
                scroll: ScrollHandle::default(),
                sections: library::sections(tab, kind),
                definition: None,
            });
            cx.notify();
        }
    }

    fn apply_list(
        &mut self,
        id: WordId,
        command: &'static str,
        params: Value,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.words.active == Some(id)
            && self.word_command_enabled(command)
            && let Some(tab) = self.word_mut()
            && tab.lists.picker.take().is_some()
        {
            self.run_word(command, params, w, cx);
        }
    }
}

impl Picker {
    fn view(
        &self,
        id: WordId,
        doc: &WordDocument,
        c: Colors,
        width: Pixels,
        height: Pixels,
        cx: &Context<Editor>,
    ) -> Div {
        let body = if let Some(definition) = &self.definition {
            definition.view(id, self.kind, doc, c, cx)
        } else {
            self.gallery(id, c, width, cx)
        };
        col()
            .relative()
            .w(width)
            .text_color(c.fg)
            .text_size(px(13.))
            .child(
                col()
                    .id("word-list-gallery")
                    .debug_selector(|| "word-list-gallery".into())
                    .track_focus(&self.focus)
                    .max_h(height)
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(body),
            )
            .child(
                Scrollbar::vertical(&self.scroll)
                    .viewport_from_layout()
                    .mode(ScrollbarMode::Always),
            )
    }

    fn gallery(&self, id: WordId, c: Colors, width: Pixels, cx: &Context<Editor>) -> Div {
        let bullets = self.kind == Gallery::Bullets;
        let columns = if bullets { 5 } else { 3 };
        let size = (width - px(18.) - px(6.) * (columns - 1) as f32) / columns as f32;
        let mut body = col().flex_none().pr(px(6.));
        for section in &self.sections {
            body = body.child(
                div()
                    .bg(c.soft)
                    .border_b_1()
                    .border_color(c.line)
                    .px(px(6.))
                    .py(px(5.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(section.title),
            );
            let mut grid = col().p(px(6.)).gap(px(6.));
            for tiles in section.tiles.chunks(columns) {
                grid = grid.child(row().gap(px(6.)).children(tiles.iter().map(|tile| {
                    let command = tile.command;
                    let params = tile.params.clone();
                    action_button(
                        tile.key.clone(),
                        tile.label.clone(),
                        cx.listener(move |editor, _, w, cx| {
                            cx.stop_propagation();
                            editor.apply_list(id, command, params.clone(), w, cx);
                        }),
                    )
                    .outline()
                    .selected(tile.selected)
                    .size(size)
                    .when(tile.selected, |button| {
                        button.child(skaf_ui::surface::outline(
                            skaf_ui::surface::CONTROL,
                            px(1.),
                            rgb(0x5289da),
                        ))
                    })
                    .reveal_on_focus(&self.scroll)
                    .tip(tile.label.clone())
                    .child(tile.preview(self.kind, c))
                })));
            }
            body = body.child(grid);
        }
        let define = |key: &'static str, title: &'static str, named| {
            action_button(
                key,
                title,
                cx.listener(move |editor, _, w, cx| {
                    if editor.words.active == Some(id)
                        && let Some(picker) =
                            editor.word_mut().and_then(|t| t.lists.picker.as_mut())
                    {
                        picker.definition = Some(Definition::new(picker.kind, named, id, w, cx));
                        picker.scroll.set_offset(Default::default());
                        cx.notify();
                    }
                }),
            )
            .h(px(32.))
            .w_full()
            .justify_start()
            .px(px(8.))
            .reveal_on_focus(&self.scroll)
            .child(format!("{title}…"))
        };
        body.child(div().h(px(1.)).bg(c.line).mx(px(6.)).my(px(3.)))
            .child(define("word-list-define", self.kind.define_title(), false))
            .when(self.kind == Gallery::Multi, |body| {
                body.child(define("word-list-style", "Define New List Style", true))
            })
    }
}

impl Tile {
    fn preview(&self, kind: Gallery, c: Colors) -> Div {
        let mut tile = col()
            .w_full()
            .h_full()
            .overflow_hidden()
            .items_center()
            .justify_center();
        let Some(lines) = &self.lines else {
            return tile.text_size(px(11.)).child("None");
        };
        if kind == Gallery::Bullets {
            return match lines[0].as_str() {
                "•" => tile.child(div().size(px(9.)).rounded_full().bg(c.fg)),
                "○" => tile.child(
                    div()
                        .size(px(11.))
                        .rounded_full()
                        .border(px(1.5))
                        .border_color(c.fg),
                ),
                "▪" => tile.child(div().size(px(7.)).bg(c.fg)),
                _ => tile.text_size(px(21.)).child(lines[0].clone()),
            };
        }
        tile = tile
            .px(px(4.))
            .justify_evenly()
            .text_size(px(if self.headings { 9. } else { 11. }));
        for (i, line) in lines.iter().enumerate() {
            let indent = if kind == Gallery::Multi && !self.headings {
                i as f32 * 8.
            } else {
                0.
            };
            tile = tile.child(
                row()
                    .w_full()
                    .min_w_0()
                    .pl(px(indent))
                    .gap(px(3.))
                    .child(div().min_w_0().truncate().child(line.clone()))
                    .when(self.headings, |r| {
                        r.child(div().min_w_0().truncate().text_color(c.muted).child(
                            if line.len() > 4 {
                                format!("H{}", i + 1)
                            } else {
                                format!("Heading {}", i + 1)
                            },
                        ))
                    })
                    .child(div().h(px(2.)).flex_1().bg(c.ring).opacity(0.6)),
            );
        }
        tile
    }
}
