//! Web links on the rendered Word page.
use super::*;
use gpui_component::menu::{ContextMenuExt as _, PopupMenuItem};
use platform::document_links::{MAX_DOCUMENT_URL, document_url, host};
use skaf_docs::Selection;
use skaf_docs::layout::{Page, Placed, para::ClKind, turn_point};

// Imported documents bypass the Link panel. Apply the same browser-only policy to both.
pub(super) fn web_address(raw: &str) -> Result<String, &'static str> {
    let url = raw.trim();
    if url.len() > 4096 || url.chars().count() > MAX_DOCUMENT_URL {
        return Err("This web address is too long.");
    }
    document_url(url)
        .ok()
        .filter(|url| host(url).is_some() && !url.contains(' '))
        .ok_or("Enter a complete http:// or https:// address.")
}

/// Use the painted text spans. A caret hit also matches empty space beyond a line.
pub(super) fn targets<Editor: crate::Host>(
    page: &Page,
    page_index: usize,
    scale: f32,
    id: WordId,
    rev: u64,
    cx: &Context<Editor>,
) -> Vec<AnyElement> {
    let mut targets = Vec::new();
    for item in page.header.iter().chain(&page.footer).chain(&page.items) {
        let Placed::Lines {
            story,
            path,
            para,
            l0,
            l1,
            x,
            y,
            turn,
            ..
        } = item
        else {
            continue;
        };
        if !para.styles.iter().any(|s| s.rc.link.is_some()) {
            continue;
        }
        let Some(first) = para.lines.get(*l0) else {
            continue;
        };
        for line in &para.lines[*l0..*l1] {
            let top = line.top - first.top;
            let mut k = line.c0;
            while k < line.c1 {
                let start = k;
                let style = para.clusters[start].style;
                while k < line.c1 && para.clusters[k].style == style {
                    k += 1;
                }
                let Some(url) = para
                    .styles
                    .get(style as usize)
                    .and_then(|style| style.rc.link.as_deref())
                else {
                    continue;
                };
                let Some(text) = para.clusters[start..k]
                    .iter()
                    .find(|c| matches!(c.kind, ClKind::Text))
                else {
                    continue;
                };
                let link = LinkTarget {
                    id,
                    rev,
                    page: page_index,
                    pos: Pos::new(*story, path.clone(), text.start),
                    url: SharedString::from(url.to_owned()),
                };
                // Bidirectional runs can cover several disjoint spans on one line.
                for (left, right) in line.spans(start, k) {
                    if right <= left {
                        continue;
                    }
                    let (x0, y0) = turn_point(*turn, *x, *y, left, top);
                    let (x1, y1) = turn_point(*turn, *x, *y, right, top + line.height);
                    let bounds = Bounds::new(
                        point(px(x0.min(x1) * scale), px(y0.min(y1) * scale)),
                        size(px((x1 - x0).abs() * scale), px((y1 - y0).abs() * scale)),
                    );
                    targets.push(target(bounds, link.clone(), targets.len(), cx));
                }
            }
        }
    }
    targets
}

#[derive(Clone)]
struct LinkTarget {
    id: WordId,
    rev: u64,
    page: usize,
    pos: Pos,
    url: SharedString,
}

#[derive(Clone, Copy)]
enum LinkAction {
    Open,
    Edit,
    Copy,
    Remove,
}

impl LinkTarget {
    // One hyperlink can span several lines and differently formatted runs.
    // Stop at intervening text even if the same address occurs again later.
    fn selection(&self, session: &WordSession) -> Option<Selection> {
        let para = session.doc.para_at(&self.pos)?;
        let mut span = 0..0;
        for (range, props) in para.run_ranges() {
            if props.link.as_deref() == Some(self.url.as_str()) {
                span.end = range.end;
            } else if range.end <= self.pos.off {
                span = range.end..range.end;
            } else {
                break;
            }
        }
        if !span.contains(&self.pos.off) {
            return None;
        }
        let mut selection = Selection::caret(self.pos.clone());
        selection.drag.start.off = span.start;
        selection.drag.end.off = span.end;
        Some(selection)
    }

    fn apply<Editor: crate::Host>(
        &self,
        action: LinkAction,
        editor: &mut Editor,
        w: &mut Window,
        cx: &mut Context<Editor>,
    ) {
        if editor.active_word() != Some(self.id) || editor.has_dialog() {
            return;
        }
        let Some(tab) = editor.word().filter(|t| t.session.rev() == self.rev) else {
            return;
        };
        if matches!(action, LinkAction::Open) {
            if let Ok(url) = web_address(&self.url) {
                cx.open_url(&url);
            }
            return;
        }
        if matches!(action, LinkAction::Copy) {
            cx.write_to_clipboard(ClipboardItem::new_string(self.url.to_string()));
            return;
        }
        if tab.storage.read_only() {
            return;
        }
        let Some(selection) = self.selection(&tab.session) else {
            return;
        };
        editor.end_word_input();
        let Some(tab) = editor.word_mut() else { return };
        tab.session.close_typing();
        tab.session.column = None;
        tab.session.column_mode = false;
        tab.session.also_selected.clear();
        tab.session.set_selection(selection);
        tab.session.page_hint = self.page;
        tab.viewport.view.page = self.page;
        tab.viewport.reveal = None;
        if matches!(action, LinkAction::Edit) {
            editor.dispatch(Command::Word(Action::Panel(DocsPanel::Link)), w, cx);
            if let Some(inputs) = editor
                .word_mut()
                .and_then(|t| t.fields.link_inputs.as_mut())
            {
                inputs.edit(self.url.clone(), w, cx);
            }
        } else {
            editor.run_word("insert.removeLink", serde_json::json!({}), w, cx);
        }
    }
}

fn target<Editor: crate::Host>(
    bounds: Bounds<Pixels>,
    link: LinkTarget,
    index: usize,
    cx: &Context<Editor>,
) -> AnyElement {
    let editor = cx.weak_entity();
    let LinkTarget { id, rev, .. } = link;
    let mut control = div()
        .id((
            SharedString::from(format!("word-link-{}-{rev}", id.0)),
            index,
        ))
        .debug_selector(move || format!("word-web-link-{index}"))
        .absolute()
        .left(bounds.left())
        .top(bounds.top())
        .w(bounds.size.width)
        .h(bounds.size.height)
        .role(Role::Link)
        .aria_label(link.url.clone());
    // Imported destinations can still be corrected or removed even when blocked.
    if let Ok(url) = web_address(&link.url) {
        let tip = SharedString::from(url.clone());
        control = control
            .cursor_pointer()
            .tooltip(move |_, cx| ::ui::tooltip(tip.clone(), cx))
            .on_click(cx.listener(move |editor, event: &ClickEvent, _, cx| {
                // Mouse-down and motion still belong to the paper for caret placement and selection.
                if let ClickEvent::Mouse(click) = event
                    && (click.down.click_count != 1
                        || click.down.modifiers.shift
                        || click.up.modifiers.shift
                        || (click.up.position - click.down.position).magnitude() > 4.)
                {
                    return;
                }
                if editor.active_word() == Some(id)
                    && !editor.has_dialog()
                    && let Some(tab) = editor.word()
                    && tab.session.rev() == rev
                    && tab.session.sel.is_collapsed()
                    && tab.drags.ruler_drag.is_none()
                    && tab.picture.drag.is_none()
                {
                    cx.stop_propagation();
                    cx.open_url(&url);
                }
            }));
    }
    control
        .context_menu(move |menu, _, cx| {
            let Some(view) = editor.upgrade() else {
                return menu;
            };
            let state = view.read(cx);
            let Some(tab) = state.word() else { return menu };
            let item = |label, symbol, action| {
                let editor = editor.clone();
                let link = link.clone();
                PopupMenuItem::new(label)
                    .icon(icon(symbol, 15.))
                    .disabled(match action {
                        LinkAction::Open => web_address(&link.url).is_err(),
                        LinkAction::Copy => false,
                        LinkAction::Edit | LinkAction::Remove => tab.storage.read_only(),
                    })
                    .on_click(move |_, w, cx| {
                        _ = editor.update(cx, |e, cx| link.apply(action, e, w, cx));
                    })
            };
            menu.accessibility_label("Link actions")
                .min_w(px(176.))
                .item(item("Open link", "external-link", LinkAction::Open))
                .item(item("Edit link…", "pencil", LinkAction::Edit))
                .item(item("Copy link", "copy", LinkAction::Copy))
                .separator()
                .item(item("Remove link", "x", LinkAction::Remove))
        })
        .occlude(true)
        .into_any_element()
}
