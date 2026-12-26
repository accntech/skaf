use std::f32::consts::{FRAC_PI_2, PI, TAU};

use skaf_docs_model::{
    Rgb,
    graphic::{GraphicItem, PathSeg, TextAlign},
    para::ShapeKind,
    smart_art::{MAX_ITEMS, MAX_LEVEL, MAX_TEXT, SmartArtLayout, SmartArtSpec},
};

use super::{Rect, WHITE, accent, centered, lighten, line, path, shape, text, valid_dimensions};

const BLACK: Rgb = Rgb(0, 0, 0);

struct Node {
    rect: Rect,
    kind: ShapeKind,
    color: Option<Rgb>,
    outline: Vec<String>,
    inset: f32,
}

pub fn smart_art_items(spec: &SmartArtSpec, theme: &[Rgb], w: f32, h: f32) -> Vec<GraphicItem> {
    if !valid_dimensions(w, h) || spec.items.is_empty() {
        return Vec::new();
    }
    let mut levels = Vec::new();
    let mut parents = Vec::new();
    let mut active = [0; MAX_LEVEL as usize + 1];
    let mut depth = 0;
    for (index, item) in spec.items.iter().take(MAX_ITEMS).enumerate() {
        let level = usize::from(item.level).min(depth);
        parents.push(level.checked_sub(1).map(|previous| active[previous]));
        active[level] = index;
        depth = (level + 1).min(MAX_LEVEL as usize);
        levels.push(level);
    }
    let mut items = Vec::new();
    let mut nodes: Vec<Node> = Vec::with_capacity(levels.len());
    let mut owner = Vec::<usize>::with_capacity(levels.len());
    for (item, parent) in spec.items.iter().zip(&parents) {
        let visible = match spec.design.layout {
            SmartArtLayout::Hierarchy => true,
            SmartArtLayout::Radial => matches!(parent, None | Some(0)),
            _ => parent.is_none(),
        };
        let label: String = item.text.chars().take(MAX_TEXT).map(|ch| if ch.is_control() && ch != '\n' { ' ' } else { ch }).collect();
        if visible {
            let color = item.color.or_else(|| accent(theme, spec.design.colors.accent(nodes.len()) - 1));
            owner.push(nodes.len());
            nodes.push(Node { color, outline: vec![label], rect: [0.; 4], kind: ShapeKind::Rectangle, inset: 0.06 });
        } else if let Some(parent) = *parent {
            let index = owner[parent];
            owner.push(index);
            if !label.trim().is_empty() {
                nodes[index].outline.push(format!("• {label}"));
            }
        }
    }

    match spec.design.layout {
        SmartArtLayout::BasicList | SmartArtLayout::Matrix => grid(&mut nodes, w, h, spec.design.layout == SmartArtLayout::Matrix),
        SmartArtLayout::Process => process(&mut items, &mut nodes, w, h),
        SmartArtLayout::Hierarchy => hierarchy(&mut items, &mut nodes, &parents, &levels, w, h),
        SmartArtLayout::Cycle | SmartArtLayout::Radial | SmartArtLayout::Venn => ring(&mut items, &mut nodes, spec.design.layout, w, h),
        SmartArtLayout::Pyramid => pyramid(&mut items, &mut nodes, w, h),
    }

    // Each layout uses the largest common font size its boxes can fit.
    // A fixed search cost keeps degenerate outlines from causing long layout passes.
    let size = fit_size(&nodes);
    let outline = theme.get(1).copied();
    for (i, node) in nodes.iter().enumerate() {
        let mut label = node.rect;
        let mut label_color = if node.color.is_some() { WHITE } else { BLACK };
        match spec.design.layout {
            SmartArtLayout::Venn => {
                items.push(shape(label, ShapeKind::Rectangle, None, None, 0.0));
                label_color = BLACK;
            }
            SmartArtLayout::Pyramid if i > 0 => {
                let slice = h / nodes.len() as f32;
                let slope = w.min(h * 1.3) / (2.0 * h);
                let low = (i + 1) as f32 * slice;
                let high = i as f32 * slice;
                let mid = w * 0.5;
                items.push(path(
                    vec![
                        PathSeg::Move(mid - slope * low, low),
                        PathSeg::Line(mid - slope * high, high),
                        PathSeg::Line(mid + slope * high, high),
                        PathSeg::Line(mid + slope * low, low),
                        PathSeg::Close,
                    ],
                    node.color,
                    outline,
                    1.0,
                ));
            }
            SmartArtLayout::Pyramid => {
                let span = w.min(h * 1.3) / nodes.len() as f32;
                items.push(shape(
                    centered([w * 0.5, h / nodes.len() as f32 * 0.5], span, h / nodes.len() as f32),
                    ShapeKind::Triangle,
                    node.color,
                    outline,
                    1.0,
                ));
            }
            _ => items.push(shape(label, node.kind, node.color, outline, 1.0)),
        }
        label = inset(label, node.inset);
        labels(&mut items, &node.outline, label, size, label_color);
    }
    items
}

fn grid(nodes: &mut [Node], w: f32, h: f32, matrix: bool) {
    let n = nodes.len();
    let ratio = if matrix { 1.0 } else { 1.5 };
    let step = if matrix { 1.0 } else { 1.1 };
    let padding = if matrix { 0.96 } else { 0.9 };
    let cell_height = |cols| (w / (cols as f32 * ratio)).min(h / n.div_ceil(cols) as f32) * padding;
    let (height, cols) = if matrix {
        let cols = (n as f32).sqrt().ceil() as usize;
        (cell_height(cols), cols)
    } else {
        // Choose the largest equal rectangles that fit, then center each row.
        let mut best = (cell_height(1), 1);
        for cols in 2..=n {
            let height = cell_height(cols);
            if height > best.0 {
                best = (height, cols);
            }
        }
        best
    };
    let rows = n.div_ceil(cols);
    let width = height * ratio;
    let dx = width * if matrix { 1.0 / padding } else { step };
    let dy = height * if matrix { 1.0 / padding } else { step };
    for (i, node) in nodes.iter_mut().enumerate() {
        let row = i / cols;
        let count = if matrix { cols } else { (n - row * cols).min(cols) };
        node.rect = centered(
            [w * 0.5 + (i % cols) as f32 * dx - (count - 1) as f32 * dx * 0.5, h * 0.5 + row as f32 * dy - (rows - 1) as f32 * dy * 0.5],
            width,
            height,
        );
        if matrix {
            node.kind = ShapeKind::RoundedRectangle;
            node.inset = 0.1;
        }
    }
}

fn process(items: &mut Vec<GraphicItem>, nodes: &mut [Node], w: f32, h: f32) {
    let n = nodes.len();
    let width = w / (n as f32 + 0.45 * n.saturating_sub(1) as f32);
    let height = (width * 0.6).min(0.9 * h);
    for (i, node) in nodes.iter_mut().enumerate() {
        let x = i as f32 * width * 1.45;
        node.kind = ShapeKind::RoundedRectangle;
        node.rect = [x, (h - height) * 0.5, width, height];
        if i + 1 < n {
            let arrow = centered([x + 1.225 * width, h * 0.5], width * 0.279, height * 0.35);
            items.push(shape(arrow, ShapeKind::Arrow, lighten(node.color, 0.60), None, 0.0));
        }
    }
}

fn hierarchy(items: &mut Vec<GraphicItem>, nodes: &mut [Node], parents: &[Option<usize>], levels: &[usize], w: f32, h: f32) {
    let n = nodes.len();
    let mut child_spans = vec![0usize; n];
    let mut children = vec![Vec::new(); n];
    let mut roots = Vec::new();
    for (i, parent) in parents.iter().enumerate() {
        if let Some(p) = *parent {
            children[p].push(i);
        } else {
            roots.push(i);
        }
    }
    for (i, parent) in parents.iter().enumerate().rev() {
        child_spans[i] = child_spans[i].max(1);
        if let Some(p) = *parent {
            child_spans[p] += child_spans[i];
        }
    }
    let columns: usize = roots.iter().map(|&i| child_spans[i]).sum();
    let rows = levels.iter().copied().max().unwrap_or(0) + 1;
    let step_x = w / columns as f32;
    let step_y = h / rows as f32;
    let box_w = (step_x * 0.88).min(step_y * 1.116);
    let box_h = (step_y * 0.62).min(box_w * 0.8);
    let mut start = vec![0usize; n];
    let mut position = 0;
    for i in roots {
        start[i] = position;
        position += child_spans[i];
    }
    for i in 0..n {
        let center = [step_x * (start[i] as f32 + child_spans[i] as f32 * 0.5), step_y * (levels[i] as f32 + 0.5)];
        nodes[i].rect = centered(center, box_w, box_h);
        nodes[i].kind = ShapeKind::RoundedRectangle;
        let mut offset = start[i];
        for &child in &children[i] {
            start[child] = offset;
            offset += child_spans[child];
        }
    }
    for i in 0..n {
        let Some((&first, rest)) = children[i].split_first() else { continue };
        let [x, y, width, height] = nodes[i].rect;
        let mid_x = x + width * 0.5;
        let child_top = nodes[first].rect[1];
        let elbow = (y + height + child_top) * 0.5;
        let color = lighten(nodes[i].color, 0.60);
        items.push(line([mid_x, y + height], [mid_x, elbow], color, 1.5));
        if let Some(&last) = rest.last() {
            items.push(line([nodes[first].rect[0] + width * 0.5, elbow], [nodes[last].rect[0] + width * 0.5, elbow], color, 1.5));
        }
        for &j in &children[i] {
            let child_x = nodes[j].rect[0] + width * 0.5;
            items.push(line([child_x, elbow], [child_x, child_top], color, 1.5));
        }
    }
}

fn ring(items: &mut Vec<GraphicItem>, nodes: &mut [Node], layout: SmartArtLayout, w: f32, h: f32) {
    let n = nodes.len();
    let mid = [w * 0.5, h * 0.5];
    let available = w.min(h);
    let radial = layout == SmartArtLayout::Radial;
    let venn = layout == SmartArtLayout::Venn;
    let first = usize::from(radial && n > 1);
    let outer = (n - first) as f32;
    let step = TAU / outer;
    let sin_half = (step * 0.5).sin().max(0.0);
    let diameter = if n == 1 {
        available * if venn { 1.0 } else { 0.5 }
    } else if radial {
        if outer <= 7.0 { available * 0.24 } else { (available * 0.24).min(available * (sin_half * 0.85) / (1.0 + sin_half * 0.85)) }
    } else if venn {
        available / (1.0 + 0.75 / sin_half)
    } else {
        (available * 0.32).min(available * (sin_half * 0.622) / (1.0 + sin_half * 0.622))
    };
    let radius = (available - diameter) * 0.5;
    let at = |i| {
        if n == 1 || (radial && i == 0) {
            mid
        } else {
            let angle: f32 = if venn && n == 2 { PI * (1 - i) as f32 } else { step * (i - first) as f32 - FRAC_PI_2 };
            [mid[0] + radius * angle.cos(), mid[1] + radius * angle.sin()]
        }
    };

    if venn {
        for (stroke, opacity) in [(false, 0.40), (true, 1.0)] {
            for (i, node) in nodes.iter().enumerate() {
                let color = if stroke { node.color } else { None };
                let fill = if stroke { None } else { lighten(node.color, opacity) };
                items.push(shape(centered(at(i), diameter, diameter), ShapeKind::Ellipse, fill, color, if stroke { 1.5 } else { 0.0 }));
            }
        }
    } else if radial {
        for i in first..n {
            if first > 0 {
                let point = at(i);
                let ordered = if point[0] < mid[0] - 0.001 || point[1] < mid[1] - 0.001 { (point, mid) } else { (mid, point) };
                items.push(line(ordered.0, ordered.1, lighten(nodes[0].color, 0.60), 1.5));
            }
        }
    } else if n > 1 {
        for (i, node) in nodes.iter().enumerate() {
            let from = at(i);
            let to = at((i + 1) % n);
            let delta = [to[0] - from[0], to[1] - from[1]];
            let distance = delta[0].hypot(delta[1]);
            if distance <= diameter {
                continue;
            }
            let tangent = [delta[0] / distance, delta[1] / distance];
            let width = ((distance - diameter) * 0.6).min(diameter * 0.45);
            let angle = (i as f32 + 0.5) * step - FRAC_PI_2;
            let arrow = [mid[0] + radius * angle.cos(), mid[1] + radius * angle.sin()];
            let dir = |u: f32, v: f32| [arrow[0] + width * (u * tangent[0] - v * tangent[1]), arrow[1] + width * (u * tangent[1] + v * tangent[0])];
            let segments = [(-0.5, -0.15), (0.2, -0.15), (0.2, -0.3), (0.5, 0.0), (0.2, 0.3), (0.2, 0.15), (-0.5, 0.15)];
            let mut path_segs = Vec::with_capacity(8);
            for (j, (u, v)) in segments.into_iter().enumerate() {
                let [x, y] = dir(u, v);
                path_segs.push(if j == 0 { PathSeg::Move(x, y) } else { PathSeg::Line(x, y) });
            }
            path_segs.push(PathSeg::Close);
            items.push(path(path_segs, lighten(node.color, 0.60), None, 0.0));
        }
    }

    for (i, node) in nodes.iter_mut().enumerate() {
        let point = at(i);
        if venn {
            let dx = if n == 1 { 0.0 } else { (point[0] - mid[0]) / radius.max(f32::MIN_POSITIVE) };
            let dy = if n == 1 { 0.0 } else { (point[1] - mid[1]) / radius.max(f32::MIN_POSITIVE) };
            node.rect = centered([point[0] + dx * diameter * 0.175, point[1] + dy * diameter * 0.175], diameter * 0.55, diameter * 0.4);
            node.inset = 0.0;
        } else {
            let d = if radial && i == 0 && n > 1 { available * 0.36 } else { diameter };
            node.rect = centered(point, d, d);
            node.kind = ShapeKind::Ellipse;
            node.inset = 0.15;
        }
    }
}

fn pyramid(items: &mut Vec<GraphicItem>, nodes: &mut [Node], w: f32, h: f32) {
    let height = h / nodes.len() as f32;
    let delta = w.min(h * 1.3) / nodes.len() as f32;
    for (i, node) in nodes.iter_mut().enumerate() {
        let middle = if i == 0 { 0.68 } else { i as f32 + 0.5 };
        let width = delta * if i == 0 { 0.56 } else { (i as f32 + 0.5) * 0.8 };
        node.rect = centered([w * 0.5, middle * height], width, height * if i == 0 { 0.56 } else { 0.85 });
        node.inset = 0.0;
    }
    items.reserve(nodes.len() * 2);
}

fn inset([x, y, w, h]: Rect, ratio: f32) -> Rect {
    [x + ratio * w, y, w * (1.0 - 2.0 * ratio), h]
}

fn fit_size(nodes: &[Node]) -> f32 {
    let mut low = 1;
    let mut high = 48;
    while low < high {
        let mid = (low + high + 1) / 2;
        let size = mid as f32 / 2.0;
        let fits = nodes.iter().all(|node| {
            let [_, _, w, h] = inset(node.rect, node.inset);
            let used: f32 = node
                .outline
                .iter()
                .enumerate()
                .map(|(i, label)| {
                    let font = line_size(size, i);
                    let mut count = 0;
                    let mut widest: f32 = 0.0;
                    wrap(label, w, font, |line| {
                        count += 1;
                        widest = widest.max(text_width(line, font));
                    });
                    if widest > w + 0.001 { f32::INFINITY } else { count as f32 * font * 1.2 }
                })
                .sum();
            used <= h * (1.0 - node.inset * 2.0)
        });
        if fits {
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    low as f32 / 2.0
}

fn line_size(size: f32, i: usize) -> f32 {
    if i == 0 { size } else { (size * 1.6).round() * 0.5 }
}

fn text_width(word: &str, size: f32) -> f32 {
    word.chars().map(|ch| if ch.is_ascii() || ch == '•' { 0.55 } else { 0.98 }).sum::<f32>() * size
}

/// Advance by whole Unicode words and retain borrowed text for the layout probes.
fn wrap(mut line: &str, width: f32, size: f32, mut emit: impl FnMut(&str)) {
    while !line.trim_start().is_empty() {
        line = line.trim_start();
        let mut used = 0.0;
        let mut last_break = None;
        let mut end = line.len();
        for (i, ch) in line.char_indices() {
            if ch == '\n' {
                end = i;
                break;
            }
            if ch.is_whitespace() {
                if used > width + 0.001 {
                    end = last_break.unwrap_or(i);
                    break;
                }
                last_break = Some(i);
            }
            used += size * if ch.is_ascii() || ch == '•' { 0.55 } else { 0.98 };
        }
        if used > width + 0.001 {
            end = last_break.unwrap_or(end);
        }
        emit(line[..end].trim_end());
        line = &line[end..];
    }
}

fn labels(items: &mut Vec<GraphicItem>, outline: &[String], [x, y, w, h]: Rect, size: f32, color: Rgb) {
    let total: f32 = outline
        .iter()
        .enumerate()
        .map(|(i, label)| {
            let font = line_size(size, i);
            let mut lines = 0usize;
            wrap(label, w, font, |_| lines += 1);
            lines as f32 * font * 1.2
        })
        .sum();
    let mut y = y + (h - total) * 0.5;
    for (i, label) in outline.iter().enumerate() {
        let font = line_size(size, i);
        let line_height = font * 1.2;
        wrap(label, w, font, |line| {
            let alignment = if i == 0 { TextAlign::Center } else { TextAlign::Left };
            items.push(text([x, y, w, line_height], line.to_owned(), font, color, alignment));
            y += line_height;
        });
    }
}
