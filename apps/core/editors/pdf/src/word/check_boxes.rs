//! Interactive targets for the check box content controls painted on a Word page.
use super::*;
use gpui::Toggled;
use skaf_docs::{
    doc::{
        control::ControlKind,
        para::{InlineObject, OBJ},
        props::TextDirection,
    },
    layout::{
        Page, Placed,
        para::{ClKind, Line, ParaLayout},
        turn_point,
    },
};

struct CheckBox {
    at: Pos,
    label: SharedString,
    checked: bool,
    editable: bool,
    bounds: Bounds<Pixels>,
    indicator: Bounds<Pixels>,
}

const PREFERRED_TARGET: f32 = 22.;
const STANDARD_PADDING: f32 = 6.;
const MAX_PADDING: f32 = 10.;

fn target_edges(
    para: &ParaLayout,
    line: &Line,
    index: usize,
    left: f32,
    right: f32,
    edges: (f32, f32),
) -> (f32, f32) {
    let (mut target_left, mut target_right) = edges;
    for neighbor in line.c0..line.c1 {
        let cluster = &para.clusters[neighbor];
        if neighbor == index
            || cluster.kind == ClKind::Marker
            || (cluster.kind == ClKind::Space
                && para.styles[cluster.style as usize].rc.link.is_none())
        {
            continue;
        }
        let (Some(start), Some(end)) = (line.cl_left(neighbor), line.cl_right(neighbor)) else {
            continue;
        };
        // Split each gap at its midpoint so nearby check boxes cannot claim the same
        // space. Use visual coordinates so this also works in bidirectional text.
        if start <= left {
            target_left = target_left.max((left + end.min(left)) / 2.);
        }
        if end >= right {
            target_right = target_right.min((right + start.max(right)) / 2.);
        }
    }
    (target_left, target_right)
}

fn page_items(page: &Page) -> impl Iterator<Item = &Placed> {
    page.header.iter().chain(&page.items).chain(&page.footer)
}

fn page_obstacles(page: &Page, scale: f32) -> Vec<((usize, usize), Bounds<Pixels>)> {
    let mut areas = Vec::new();
    for (item, placed) in page_items(page).enumerate() {
        let mut push = |row, (x0, y0): (f32, f32), (x1, y1): (f32, f32)| {
            areas.push((
                (item, row),
                Bounds::from_corners(
                    point(px(x0.min(x1) * scale), px(y0.min(y1) * scale)),
                    point(px(x0.max(x1) * scale), px(y0.max(y1) * scale)),
                ),
            ));
        };
        match placed {
            Placed::Lines {
                para,
                l0,
                l1,
                x,
                y,
                turn,
                ..
            } if l0 < l1 => {
                let first_top = para.lines[*l0].top;
                for (row, line) in para.lines[*l0..*l1].iter().enumerate() {
                    let start = line.xs.first().copied().unwrap_or(line.left);
                    let end = line.visual_end_x();
                    let mut left = line.left.min(start).min(end);
                    let mut right = line.right.max(start).max(end);
                    if row + *l0 == para.label_line()
                        && let Some(label) = &para.label
                    {
                        left = left.min(label.x);
                        right = right.max(label.x + label.width);
                    }
                    let top = line.top.min(line.baseline - line.text_asc);
                    let bottom = (line.top + line.height).max(line.baseline + line.text_desc);
                    push(
                        row,
                        turn_point(*turn, *x, *y, left, top - first_top),
                        turn_point(*turn, *x, *y, right, bottom - first_top),
                    );
                }
            }
            Placed::Object { rect, spin, .. }
            | Placed::Image { rect, spin, .. }
            | Placed::Shape { rect, spin, .. }
            | Placed::Graphic { rect, spin, .. }
            | Placed::Clip { rect, spin, .. } => {
                let rect = spin.bounds(*rect);
                push(0, (rect.x, rect.y), (rect.x + rect.w, rect.y + rect.h));
            }
            Placed::Cell { rect, .. } => {
                push(0, (rect.x, rect.y), (rect.x + rect.w, rect.y + rect.h));
            }
            _ => {}
        }
    }
    areas
}

fn fit_target(
    original: Bounds<Pixels>,
    mut target: Bounds<Pixels>,
    row: (usize, usize),
    obstacles: &[((usize, usize), Bounds<Pixels>)],
) -> Bounds<Pixels> {
    for (other_row, other) in obstacles {
        if *other_row == row || !target.intersects(&other.dilate(px(MAX_PADDING))) {
            continue;
        }
        let mut start = target.origin;
        let mut end = target.bottom_right();
        // Split space with other rows and keep each target out of unrelated document content.
        if other.bottom() <= original.top() {
            start.y = start.y.max((other.bottom() + original.top()) / 2.);
        } else if other.top() >= original.bottom() {
            end.y = end.y.min((other.top() + original.bottom()) / 2.);
        } else if other.right() <= original.left() {
            start.x = start.x.max((other.right() + original.left()) / 2.);
        } else if other.left() >= original.right() {
            end.x = end.x.min((other.left() + original.right()) / 2.);
        } else {
            return original;
        }
        target = Bounds::from_corners(start, end);
    }
    target
}

fn check_boxes(doc: &WordDocument, page: &Page, scale: f32) -> Vec<CheckBox> {
    let mut boxes = Vec::new();
    let mut obstacles = None;
    for (item_index, item) in page_items(page).enumerate() {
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
        let Some(paragraph) = doc.para(*story, path) else {
            continue;
        };
        if paragraph.objects.is_empty() {
            continue;
        }
        let lines = &para.lines[*l0..*l1];
        let Some(first) = lines.first() else {
            continue;
        };
        let mut objects = paragraph.objects_with_offsets().peekable();
        while let Some((start, InlineObject::ControlStart { control })) =
            objects.find(|(_, object)| matches!(object, InlineObject::ControlStart { .. }))
        {
            let ControlKind::CheckBox { checked, .. } = control.kind else {
                continue;
            };
            if control.radio_state().is_some() {
                continue;
            }
            let Some(&(end, InlineObject::ControlEnd)) = objects.peek() else {
                continue;
            };
            let start = paragraph.next_boundary(start);
            // An inline check box contains one displayed character between its control markers.
            if start >= end || paragraph.next_boundary(start) != end {
                continue;
            }
            let clusters = &para.clusters;
            let Some((index, row, line)) = lines.iter().enumerate().find_map(|(row, line)| {
                (line.c0..line.c1)
                    .find(|&i| {
                        let cluster = &clusters[i];
                        cluster.start == start
                            && cluster.end == end
                            && matches!(cluster.kind, ClKind::Text)
                            && cluster.g0 < cluster.g1
                    })
                    .map(|i| (i, row, line))
            }) else {
                continue;
            };
            let (Some(left), Some(right)) = (line.cl_left(index), line.cl_right(index)) else {
                continue;
            };
            if right <= left {
                continue;
            }

            let editable = control.lock.can_edit();
            let standard_padding = STANDARD_PADDING / scale;
            let padding = if editable {
                ((PREFERRED_TARGET / scale - (right - left)) / 2.)
                    .clamp(standard_padding, MAX_PADDING / scale)
            } else {
                0.
            };
            let ink_top = line.baseline - line.text_asc;
            let ink_bottom = line.baseline + line.text_desc;
            let bounds = |(left, right), top, bottom| {
                let (x0, y0) = turn_point(*turn, *x, *y, left, top - first.top);
                let (x1, y1) = turn_point(*turn, *x, *y, right, bottom - first.top);
                Bounds::from_corners(
                    point(px(x0.min(x1) * scale), px(y0.min(y1) * scale)),
                    point(px(x0.max(x1) * scale), px(y0.max(y1) * scale)),
                )
            };
            // The hit area can grow asymmetrically into whitespace. Keep the
            // indicator attached to the painted glyph, including its baseline shift.
            let cluster = &clusters[index];
            let style = &para.styles[cluster.style as usize];
            let sy = style.size / style.face.upem as f32;
            let sx = sy * style.rc.scale / 100.;
            let ink = para.glyphs[cluster.g0 as usize..cluster.g1 as usize]
                .iter()
                .filter_map(|g| {
                    let (l, b, r, t) = skaf_docs::glyph_bounds(&style.face, g.gid)?;
                    let origin = left + g.offset[0];
                    let base = line.baseline - style.shift - g.offset[1];
                    Some(bounds(
                        (origin + l * sx, origin + r * sx),
                        base - t * sy,
                        base - b * sy,
                    ))
                })
                .reduce(|a, b| a.union(&b))
                .unwrap_or_else(|| bounds((left, right), ink_top, ink_bottom));
            let indicator = ink.dilate((ink.size.width * 0.2).clamp(px(1.), px(3.)));
            let original = bounds(
                target_edges(
                    para,
                    line,
                    index,
                    left,
                    right,
                    (
                        (left - padding).max(line.left).min(left),
                        (right + padding).min(line.right).max(right),
                    ),
                ),
                (ink_top - padding).max(line.top).min(ink_top),
                (ink_bottom + padding)
                    .min(line.top + line.height)
                    .max(ink_bottom),
            );
            let bounds = if padding > standard_padding
                && *turn == TextDirection::Horizontal
                && path.depth() == 0
                && para.label.is_none()
            {
                let edges = target_edges(
                    para,
                    line,
                    index,
                    left,
                    right,
                    (
                        (left - padding).max(-x).min(left),
                        (right + padding).min(page.w - page.markup - x).max(right),
                    ),
                );
                let target = bounds(
                    edges,
                    (ink_top - padding).max(first.top - y).min(ink_top),
                    (ink_bottom + padding)
                        .min(page.h + first.top - y)
                        .max(ink_bottom),
                );
                fit_target(
                    original,
                    target,
                    (item_index, row),
                    obstacles.get_or_insert_with(|| page_obstacles(page, scale)),
                )
            } else {
                original
            };
            let label = control.title.trim();
            let label = if label.is_empty() {
                paragraph.text[paragraph.next_boundary(end)..]
                    .split([OBJ, '\n', '\r', '\u{000b}'])
                    .next()
                    .map(str::trim)
                    .filter(|text| !text.is_empty())
                    .unwrap_or("Check box")
            } else {
                label
            };
            boxes.push(CheckBox {
                at: Pos::new(*story, path.clone(), start),
                label: SharedString::from(label.chars().take(160).collect::<String>()),
                checked,
                editable,
                bounds,
                indicator,
            });
        }
    }
    boxes
}

pub(super) fn targets(
    page: &Page,
    page_index: usize,
    id: WordId,
    tab: &WordTab,
    equation: Option<&equation::EquationPreview>,
    w: &mut Window,
    cx: &mut Context<Editor>,
) -> Vec<AnyElement> {
    let group = SharedString::from(format!("word-check-boxes-{}-{page_index}", id.0));
    let enabled = tab.command_enabled("developer.toggleCheckBox");
    let rev = tab.session.rev();
    let accent = FileFormat::Docs.color(Colors::new(false));

    let doc = equation.map_or(&tab.session.doc, |preview| &preview.frame.doc);
    check_boxes(doc, page, tab.stack.scale)
        .into_iter()
        .enumerate()
        .map(|(index, check_box)| {
            let bounds = check_box.bounds;
            let active = enabled && check_box.editable;
            let element = div()
                .id((group.clone(), index))
                .debug_selector(move || format!("word-check-box-{page_index}-{index}"))
                .role(Role::CheckBox)
                .aria_label(check_box.label)
                .aria_toggled(if check_box.checked {
                    Toggled::True
                } else {
                    Toggled::False
                })
                .aria_disabled(!active)
                .absolute()
                .left(bounds.left())
                .top(bounds.top())
                .w(bounds.size.width)
                .h(bounds.size.height);
            if !active {
                return element.into_any_element();
            }

            let focus =
                ::ui::surface::focus_handle((group.clone(), index).into(), w, cx).tab_stop(true);
            let at = match equation {
                Some(preview) => preview.source_position(check_box.at),
                None => check_box.at,
            };
            let tip = if check_box.checked {
                "Uncheck item"
            } else {
                "Check item"
            };
            let ring = check_box.indicator;
            let indicator = div()
                .id("indicator")
                .debug_selector(move || format!("word-check-box-indicator-{page_index}-{index}"))
                .absolute()
                .left(ring.left() - bounds.left())
                .top(ring.top() - bounds.top())
                .w(ring.size.width)
                .h(ring.size.height)
                .rounded(px(3.))
                .border_1()
                .border_color(transparent_black())
                .when_else(
                    focus.is_focused(w),
                    |s| {
                        if w.last_input_was_keyboard() {
                            s.bg(accent.alpha(0.12)).border_color(accent)
                        } else {
                            s.bg(accent.alpha(0.08)).border_color(accent.alpha(0.55))
                        }
                    },
                    |s| {
                        s.group_hover("word-check-box", |s| {
                            s.bg(accent.alpha(0.08)).border_color(accent.alpha(0.45))
                        })
                    },
                )
                .group_active("word-check-box", |s| {
                    s.bg(accent.alpha(0.18)).border_color(accent)
                });
            element
                .group("word-check-box")
                .track_focus(&focus)
                .block_mouse_except_scroll()
                .cursor_pointer()
                .child(indicator)
                .tooltip(move |_, cx| ::ui::tooltip(tip, cx))
                .on_click(cx.listener(move |editor, event: &ClickEvent, w, cx| {
                    if let ClickEvent::Mouse(click) = event
                        && (click.down.click_count != 1
                            || click.down.modifiers.modified()
                            || click.up.modifiers.modified()
                            || (click.up.position - click.down.position).magnitude() > 4.)
                    {
                        return;
                    }
                    if editor.words.active != Some(id)
                        || editor.dialog.is_some()
                        || !editor.word().is_some_and(|tab| {
                            tab.session.rev() == rev
                                && tab.command_enabled("developer.toggleCheckBox")
                        })
                    {
                        return;
                    }
                    cx.stop_propagation();
                    editor.apply_word(
                        "developer.toggleCheckBox",
                        serde_json::json!({ "at": at }),
                        false,
                        w,
                        cx,
                    );
                }))
                .into_any_element()
        })
        .collect()
}
