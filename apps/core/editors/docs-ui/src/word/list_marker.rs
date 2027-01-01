use super::*;
use gpui_component::menu::{PopupMenu, PopupMenuItem};
use serde_json::{Value, json};
use skaf_docs::doc::{resolve::ResolvedChar, section::NumFormat};

pub(super) fn selection_band(
    marker: Bounds<Pixels>,
    gap: Bounds<Pixels>,
    page: usize,
    index: usize,
    scale: f32,
) -> Div {
    let band = if gap.is_empty() {
        marker
    } else {
        marker.union(&gap)
    };
    let radius = px(4. * scale).min(px(6.));
    let paint = gpui::canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            for (part, color) in [(marker, rgba(0x1a304d66)), (gap, rgba(0x1b1b1b32))] {
                if part.is_empty() {
                    continue;
                }
                let clip = Bounds::new(bounds.origin + (part.origin - band.origin), part.size);
                window.with_content_mask(Some(gpui::ContentMask { bounds: clip }), |window| {
                    ::ui::surface::paint_fill(window, bounds, radius, color);
                });
            }
        },
    )
    .absolute()
    .inset_0();
    div()
        .absolute()
        .debug_selector(move || format!("word-selected-list-marker-{page}-{index}"))
        .left(band.left())
        .top(band.top())
        .w(band.size.width)
        .h(band.size.height)
        .child(paint)
}

impl WordTab {
    pub(super) fn marker_character(&self) -> Option<ResolvedChar> {
        let (_, number) = self.selected_list_marker?;
        let doc = &self.session.doc;
        let paragraph = doc.para_at(&self.session.sel.drag.end)?;
        let level = doc.numbering.level(number.num(), number.level())?;
        Some(doc.styles.resolve_char(
            paragraph.props.style.as_deref(),
            &paragraph.mark.clone().overlaid(&level.chr),
        ))
    }

    pub(super) fn list_marker_format(&self, id: &str, params: &Value) -> Option<Value> {
        let (_, number) = self.selected_list_marker?;
        let depth = number.level();
        let preset = |kind: &str, text: String| json!({"format": kind, "text": text});
        let mut patch = match id {
            "format.bold" | "format.italic" => {
                let current = self.marker_character()?;
                let (key, on) = if id == "format.bold" {
                    ("bold", current.bold)
                } else {
                    ("italic", current.italic)
                };
                json!({(key): params["value"].as_bool().unwrap_or(!on)})
            }
            "format.font" => json!({"font": params["name"].as_str()?}),
            "format.size" => json!({"size": params["size"].as_f64()?}),
            "format.growFont" | "format.shrinkFont" | "format.growFont1" | "format.shrinkFont1" => {
                let size = self.marker_character()?.size;
                let sizes = font_size::SIZES;
                let next = match id {
                    "format.growFont" => sizes
                        .iter()
                        .copied()
                        .find(|preset| *preset > size + 0.01)
                        .unwrap_or_else(|| (size / 10.).floor() * 10. + 10.),
                    "format.shrinkFont" => sizes
                        .iter()
                        .rev()
                        .copied()
                        .find(|preset| *preset < size - 0.01)
                        .unwrap_or_else(|| size.min(5.) - 1.),
                    "format.growFont1" => size + 1.,
                    _ => size - 1.,
                };
                json!({"size": next.clamp(1., 1638.)})
            }
            "format.color" | "format.fontColor" => json!({"color": params["color"].as_str()?}),
            "format.strikethrough" => {
                json!({"strike": params["value"].as_bool().unwrap_or(!self.marker_character()?.strike)})
            }
            "format.underline" => {
                use skaf_docs::doc::props::Underline;
                let style = params["style"].as_str();
                let active = params["value"].as_bool().unwrap_or(
                    style.is_some() || self.marker_character()?.underline == Underline::None,
                );
                json!({"underline": if active { style.unwrap_or("single") } else { "none" }})
            }
            "para.defineBullet" => preset("bullet", params["char"].as_str()?.into()),
            "para.bullets" | "para.numbering" => {
                let level = self.session.doc.numbering.level(number.num(), depth)?;
                let bullet = id == "para.bullets";
                if params["off"].as_bool() == Some(true)
                    || bullet == (level.format == NumFormat::Bullet)
                {
                    preset("none", String::new())
                } else if bullet {
                    preset(
                        "bullet",
                        skaf_docs::doc::numbering::default_bullet(depth.into()).to_string(),
                    )
                } else {
                    preset("decimal", format!("%{}.", depth + 1))
                }
            }
            "list.define" if params.get("num").is_none() => {
                params["levels"].get(usize::from(depth))?.clone()
            }
            _ => return None,
        };
        patch
            .as_object_mut()?
            .insert("num".into(), json!(number.num()));
        patch["level"] = json!(depth);
        Some(patch)
    }
}

pub(super) fn context_target<Editor: crate::Host>(
    editor: &WeakEntity<Editor>,
    tab_id: WordId,
    page: usize,
    clicked: Point<Pixels>,
    w: &mut Window,
    cx: &mut App,
) -> Option<(bool, bool)> {
    editor
        .update(cx, |editor, cx| {
            if editor.active_word() != Some(tab_id) || editor.has_dialog() {
                return None;
            }
            let tab = editor.word_mut()?;
            let layout = tab.session.layout();
            let point = (clicked - tab.bounds.get().origin - tab.viewport.stack.sheet(page).origin)
                / tab.viewport.stack.scale;
            let x = f32::from(point.x);
            let y = f32::from(point.y);
            let host = tab.drawing_host(&layout);
            let story = layout
                .story_at(page, x, y)
                .filter(|story| shapes::is_box(&tab.session.doc, *story))
                .or_else(|| notes::story_at(&tab.session.doc, layout.pages.get(page)?, x, y))
                .unwrap_or(host);
            let (_, _, number) = layout.list_markers(page, story).find(|(_, rect, _)| {
                (rect.x..=rect.x + rect.w).contains(&x) && (rect.y..=rect.y + rect.h).contains(&y)
            })?;
            let format = tab
                .session
                .doc
                .numbering
                .level(number.num(), number.level())?
                .format;
            let writable = !tab.storage.read_only();
            editor.word_pointer(
                page,
                clicked,
                Modifiers::default(),
                page::PointerSelect::Single,
                w,
                cx,
            );
            editor.word()?.selected_list_marker?;
            Some((format != NumFormat::Bullet, writable))
        })
        .ok()?
}

pub(super) fn context_menu<Editor: crate::Host>(
    mut menu: PopupMenu,
    editor: &WeakEntity<Editor>,
    tab_id: WordId,
    (numbered, writable): (bool, bool),
) -> PopupMenu {
    for (label, command, available) in [
        ("Restart Numbering", "para.restartNumbering", numbered),
        ("Continue Numbering", "para.continueNumbering", numbered),
        ("Decrease Indent", "para.outdent", true),
        ("Increase Indent", "para.indent", true),
    ] {
        if available {
            let editor = editor.clone();
            menu = menu.item(PopupMenuItem::new(label).disabled(!writable).on_click(
                move |_, w, cx| {
                    let _ = editor.update(cx, |editor, cx| {
                        if editor.active_word() == Some(tab_id) {
                            editor.run_word(command, json!({}), w, cx);
                        }
                    });
                },
            ));
        }
    }
    let font_editor = editor.clone();
    let menu = menu.item(PopupMenuItem::new("Font…").disabled(!writable).on_click(
        move |_, w, cx| {
            let _ = font_editor.update(cx, |editor, cx| {
                if editor.active_word() == Some(tab_id) {
                    editor.dispatch(Command::Word(Action::Panel(DocsPanel::Format)), w, cx);
                }
            });
        },
    ));
    let editor = editor.clone();
    menu.item(
        PopupMenuItem::new("Bullets and Numbering…")
            .disabled(!writable)
            .on_click(move |_, w, cx| {
                let _ = editor.update(cx, |editor, cx| {
                    if editor.active_word() == Some(tab_id) {
                        editor.open_marker_gallery(numbered, w, cx);
                    }
                });
            }),
    )
}
