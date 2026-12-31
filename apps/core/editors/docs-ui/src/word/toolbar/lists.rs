//! List tools share their galleries between the command bar and More formatting.
use super::*;
use ::ui::{
    Button, action_button, field,
    surface::{self, SurfaceExt as _},
};
use gpui_component::scroll::{Scrollbar, ScrollbarMode};
use skaf_docs::doc::{
    numbering::{Counters, Level, ListKind, NumberingIndex, levels_for},
    props::NumRef,
    section::NumFormat,
};

pub(crate) mod define;
pub(crate) mod library;
use define::Definition;
use library::{Library, Tile};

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
            Self::Bullets => "New bullet",
            Self::Numbers => "New number format",
            Self::Multi => "New multilevel list",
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
    library: Library,
    show_document: bool,
    definition: Option<Definition>,
}

impl ListState {
    pub(in crate::word) fn dismiss(&mut self) {
        self.picker = None;
    }

    pub(in crate::word) fn remember(&mut self, level: &Level, index: u8) {
        let marker = library::bullet_preview(level, index);
        let mut chars = marker.chars();
        if let (Some(ch), None) = (chars.next(), chars.next()) {
            self.recent.retain(|&item| item != ch);
            self.recent.insert(0, ch);
            self.recent.truncate(5);
        }
    }
}

const GALLERIES: [Gallery; 3] = [Gallery::Bullets, Gallery::Numbers, Gallery::Multi];

pub(super) fn menu_items<Editor: crate::Host>(
    mut menu: PopupMenu,
    target: &MenuTarget<Editor>,
) -> PopupMenu {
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

pub(super) fn buttons<Editor: crate::Host>(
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
                .level(n.num(), i)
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
            if editor.active_word() == Some(id) {
                editor.open_list_gallery(kind, cx);
            }
        };
        let button = action_button(
            main,
            label,
            cx.listener(move |editor, _, w, cx| {
                cx.stop_propagation();
                if editor.active_word() != Some(id) {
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
        .size(px(32.))
        .child(formatting_icon(symbol))
        .tip(label)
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
            let height = (more_height(w) - px(12.)).max(px(24.));
            picker.view(id, &tab.session.doc, c, px(244.), height, cx)
        });
        tool.child(div().absolute().right_0().bottom_0().occlude().child(popup))
    })
}

impl Picker {
    pub(super) fn in_menu<Editor: crate::Host>(
        &self,
        tab: &WordTab,
        popup: Popover,
        compact: CompactMore<Editor>,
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

fn with_gallery<Editor: crate::Host>(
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
            if editor.active_word() != Some(id) {
                return;
            }
            if *open {
                editor.open_list_gallery(kind, cx);
            } else if let Some(tab) = editor.word_mut()
                && tab.lists.picker.as_ref().is_some_and(|p| p.kind == kind)
            {
                tab.lists.dismiss();
                w.focus(editor.focus(), cx);
                cx.notify();
            }
        }))
        .when_some(picker, |popup, picker| {
            popup.track_focus(&picker.focus).child(view(picker))
        })
}

pub(in crate::word) trait WordToolbarListsExt: crate::Host {
    fn open_marker_gallery(&mut self, numbered: bool, w: &mut Window, cx: &mut Context<Self>) {
        self.open_list_gallery(
            if numbered {
                Gallery::Numbers
            } else {
                Gallery::Bullets
            },
            cx,
        );
        if let Some(picker) = self.word().and_then(|tab| tab.lists.picker.as_ref()) {
            w.focus(&picker.focus, cx);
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
        if self.active_word() == Some(id)
            && self.word_command_enabled(command)
            && let Some(tab) = self.word_mut()
            && tab.lists.picker.take().is_some()
        {
            self.run_word(command, params, w, cx);
        }
    }
}
impl<T: crate::Host> WordToolbarListsExt for T {}

trait WordToolbarListsLocal: crate::Host {
    fn open_list_gallery(&mut self, kind: Gallery, cx: &mut Context<Self>) {
        if let Some(tab) = self
            .word_mut()
            .filter(|t| t.command_enabled(kind.trigger().0))
        {
            tab.lists.picker = Some(Picker {
                kind,
                focus: cx.focus_handle(),
                scroll: ScrollHandle::default(),
                library: library::build(tab, kind),
                show_document: false,
                definition: None,
            });
            cx.notify();
        }
    }
}
impl<T: crate::Host> WordToolbarListsLocal for T {}

impl Picker {
    fn view<Editor: crate::Host>(
        &self,
        id: WordId,
        doc: &WordDocument,
        c: Colors,
        width: Pixels,
        height: Pixels,
        cx: &Context<Editor>,
    ) -> Div {
        let height = height.min(px(316.));
        let panel = col()
            .id("word-list-gallery")
            .debug_selector(|| "word-list-gallery".into())
            .track_focus(&self.focus)
            .w(width)
            .text_color(c.fg)
            .text_size(px(13.));
        if let Some(definition) = &self.definition {
            return div().child(
                panel.child(self.scroll_area(definition.view(id, self.kind, doc, c, cx), height)),
            );
        }

        let header = (self.kind != Gallery::Bullets).then(|| self.header(id, c, cx));
        let footer = self.actions(id, c, cx);
        let items = self.items(id, c, width, cx);
        let action_count = if self.kind == Gallery::Multi { 2. } else { 1. };
        let chrome = px(8. + action_count * 30.) + if header.is_some() { px(32.) } else { px(0.) };
        // Keep the commands reachable even when the window is too short for one row.
        if height < chrome + px(56.) {
            return div().child(
                panel.child(
                    self.scroll_area(
                        col()
                            .flex_none()
                            .children(header)
                            .child(items)
                            .child(footer),
                        height,
                    ),
                ),
            );
        }
        div().child(
            panel
                .children(header)
                .child(self.scroll_area(items, height - chrome))
                .child(footer),
        )
    }

    fn scroll_area(&self, body: Div, height: Pixels) -> Div {
        col()
            .relative()
            .child(
                col()
                    .id("word-list-scroll")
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

    fn header<Editor: crate::Host>(&self, id: WordId, c: Colors, cx: &Context<Editor>) -> Div {
        let open_document = !self.show_document;
        let title = if open_document {
            self.kind.trigger().1
        } else {
            "Document lists"
        };
        let (key, link) = if open_document {
            ("word-list-document", "Document")
        } else {
            ("word-list-library", "Library")
        };
        row()
            .flex_none()
            .h(px(32.))
            .pl(px(5.))
            .pb(px(4.))
            .child(
                div()
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(spacer())
            .when(!self.library.document.is_empty(), |header| {
                header.child(
                    action_button(
                        key,
                        format!("Show {link} lists"),
                        cx.listener(move |editor, _, w, cx| {
                            if editor.active_word() == Some(id)
                                && let Some(picker) =
                                    editor.word_mut().and_then(|t| t.lists.picker.as_mut())
                            {
                                picker.show_document = open_document;
                                picker.scroll.set_offset(Default::default());
                                w.focus(&picker.focus, cx);
                                cx.notify();
                            }
                        }),
                    )
                    .h_full()
                    .px(px(4.))
                    .gap(px(3.))
                    .text_size(px(12.))
                    .text_color(c.muted)
                    .when(!open_document, |b| b.child(icon("chevron-left", 12.)))
                    .child(link)
                    .when(open_document, |b| b.child(icon("chevron-right", 12.))),
                )
            })
    }

    fn items<Editor: crate::Host>(
        &self,
        id: WordId,
        c: Colors,
        width: Pixels,
        cx: &Context<Editor>,
    ) -> Div {
        let mut body = col().flex_none().gap(px(4.)).py(px(2.));
        if !self.show_document
            && let Some(tile) = &self.library.current
        {
            let name = if tile.selected {
                "Current list"
            } else {
                "Default list"
            };
            body = body.child(tile.summary(id, name, c, cx).reveal_on_focus(&self.scroll));
        }
        let (columns, height, gap) = match self.kind {
            Gallery::Numbers => (3, 54., px(6.)),
            Gallery::Multi => (4, 54., px(6.)),
            Gallery::Bullets => (4, 44., px(6.)),
        };
        // Heading presets include words such as “Section 1.01” alongside the marker.
        let presets = &self.library.presets;
        let (markers, headings) = presets.split_at(presets.partition_point(|t| !t.headings));
        let groups: &[(&str, &[Tile], usize)] = if self.kind == Gallery::Bullets {
            &[
                ("Bullet library", markers, columns),
                ("Recent", &self.library.recent, 5),
                ("Document bullets", &self.library.document, columns),
            ]
        } else if self.show_document {
            &[("", &self.library.document, 2)]
        } else {
            &[("", markers, columns), ("", headings, 2)]
        };
        let width = if self.show_document {
            body = body.pr(px(10.));
            width - px(10.)
        } else {
            width
        };
        for &(title, group, columns) in groups {
            if group.is_empty() {
                continue;
            }
            if !title.is_empty() {
                body = body.child(
                    div()
                        .px(px(4.))
                        .pt(px(4.))
                        .pb(px(2.))
                        .text_size(px(12.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(c.muted)
                        .child(title),
                );
            }
            let tile_width = (width + gap) / columns as f32 - gap;
            for tiles in group.chunks(columns) {
                body = body.child(row().gap(gap).children(tiles.iter().map(|tile| {
                    let label = if self.show_document {
                        format!("{} · {}", tile.label, tile.sample())
                    } else {
                        tile.label.clone()
                    };
                    tile.button(id, label, cx)
                        .w(tile_width)
                        .flex_col()
                        .h(px(height + if self.show_document { 19. } else { 0. }))
                        .when(self.kind == Gallery::Bullets, |b| b.outline())
                        .selected(tile.selected)
                        .when(tile.selected, |b| {
                            b.child(surface::outline(surface::CONTROL, px(1.), c.ring))
                        })
                        .when(!tile.selected && self.kind != Gallery::Bullets, |b| {
                            b.child(surface::outline(surface::CONTROL, px(1.), c.fg.alpha(0.11)))
                        })
                        .reveal_on_focus(&self.scroll)
                        .child(tile.preview(self.kind, c).flex_1().min_h_0())
                        .when(self.show_document, |b| {
                            b.child(
                                div()
                                    .w_full()
                                    .px(px(6.))
                                    .pb(px(4.))
                                    .text_size(px(11.))
                                    .line_height(px(15.))
                                    .text_color(c.muted)
                                    .truncate()
                                    .child(tile.label.clone()),
                            )
                        })
                })));
            }
        }
        body
    }

    fn actions<Editor: crate::Host>(&self, id: WordId, c: Colors, cx: &Context<Editor>) -> Div {
        let define = |key: &'static str, title: &'static str, named| {
            action_button(
                key,
                title,
                cx.listener(move |editor, _, w, cx| {
                    if editor.active_word() == Some(id)
                        && let Some(picker) =
                            editor.word_mut().and_then(|t| t.lists.picker.as_mut())
                    {
                        picker.definition = Some(Definition::new(picker.kind, named, id, w, cx));
                        picker.scroll.set_offset(Default::default());
                        cx.notify();
                    }
                }),
            )
            .h(px(30.))
            .w_full()
            .justify_start()
            .px(px(6.))
            .gap(px(7.))
            .child(icon("plus", 15.).text_color(c.muted))
            .child(title)
        };
        col()
            .flex_none()
            .pt(px(4.))
            .child(div().h(px(1.)).bg(c.line).mb(px(3.)))
            .child(define("word-list-define", self.kind.define_title(), false))
            .when(self.kind == Gallery::Multi, |body| {
                body.child(define("word-list-style", define::STYLE_TITLE, true))
            })
    }
}

impl Tile {
    fn button<Editor: crate::Host>(
        &self,
        id: WordId,
        label: String,
        cx: &Context<Editor>,
    ) -> Button {
        let command = self.command;
        let params = self.params.clone();
        action_button(
            self.key.clone(),
            label.clone(),
            cx.listener(move |editor, _, w, cx| {
                cx.stop_propagation();
                editor.apply_list(id, command, params.clone(), w, cx);
            }),
        )
        .tip(label)
    }

    fn sample(&self) -> String {
        self.lines
            .as_ref()
            .map(|lines| lines.join("   "))
            .unwrap_or_default()
    }

    fn summary<Editor: crate::Host>(
        &self,
        id: WordId,
        name: &'static str,
        c: Colors,
        cx: &Context<Editor>,
    ) -> Button {
        let sample = self.sample();
        self.button(id, format!("{name} · {sample}"), cx)
            .w_full()
            .h(px(24.))
            .px(px(4.))
            .gap(px(8.))
            .text_size(px(12.))
            .child(div().text_color(c.muted).child(name))
            .child(spacer())
            .child(div().max_w(px(132.)).min_w_0().truncate().child(sample))
    }

    fn preview(&self, kind: Gallery, c: Colors) -> Div {
        let tile = col()
            .w_full()
            .h_full()
            .overflow_hidden()
            .items_center()
            .justify_center();
        let Some(lines) = &self.lines else {
            return tile.text_size(px(12.)).child("None");
        };
        if kind == Gallery::Bullets {
            return match lines[0].as_str() {
                "•" => tile.child(div().size(px(11.)).rounded_full().bg(c.fg)),
                "○" => tile.child(
                    div()
                        .size(px(12.))
                        .rounded_full()
                        .border(px(1.5))
                        .border_color(c.fg),
                ),
                "▪" => tile.child(div().size(px(9.)).bg(c.fg)),
                _ => tile.text_size(px(21.)).child(lines[0].clone()),
            };
        }
        paper_sample(lines, kind == Gallery::Multi, self.headings, c)
    }
}

/// Render the marker and a short line of text at each of three baselines.
fn paper_sample(lines: &[String; 3], nested: bool, headings: bool, c: Colors) -> Div {
    let inset = if nested && !headings { 5. } else { 8. };
    let indent = if nested { 4. } else { 0. };
    let marker_width = match lines[2].chars().count() {
        0..=2 => 12.,
        3 => 16.,
        _ => 19.,
    };
    col()
        .w_full()
        .h_full()
        .overflow_hidden()
        .justify_center()
        .gap(px(1.))
        .px(px(inset))
        .text_size(px(10.))
        .line_height(px(13.))
        .children(lines.iter().enumerate().map(|(i, marker)| {
            row()
                .min_w_0()
                .w_full()
                .h(px(13.))
                .pl(px(indent * i as f32))
                .when(!nested, |r| r.pr(px([0., 5., 11.][i])))
                .gap(px(3.))
                .when(!marker.is_empty(), |r| {
                    r.child(
                        div()
                            .min_w_0()
                            .truncate()
                            .when(!nested, |m| m.min_w(px(marker_width)))
                            .child(marker.clone()),
                    )
                })
                .when(headings && (marker.is_empty() || lines[0].len() < 6), |r| {
                    r.child(
                        div()
                            .flex_none()
                            .text_color(c.muted)
                            .child(format!("Heading {}", i + 1)),
                    )
                })
                .child(
                    div()
                        .flex_1()
                        .h(px(1.5))
                        .rounded_full()
                        .bg(c.muted)
                        .opacity(0.45),
                )
        }))
}
