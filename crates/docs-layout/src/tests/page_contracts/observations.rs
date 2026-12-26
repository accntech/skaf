use super::*;

pub(in crate::tests) fn flat(draws: Vec<display::Draw>) -> Vec<display::Draw> {
    let mut result = Vec::with_capacity(draws.len());
    for command in draws {
        match command {
            display::Draw::Figure { draws: contents, .. } => result.extend(contents),
            other => result.push(other),
        }
    }
    result
}

pub(in crate::tests) fn para_at(layout: &DocLayout, components: &[u32]) -> Vec<(f32, f32, usize)> {
    let mut positions = Vec::new();
    for item in &layout.pages[0].items {
        if let Placed::Lines { x, y, para, path, .. } = item
            && path.0 == components
        {
            let first = para.lines.first().map_or(0.0, |line| line.left);
            positions.push((x + first, *y, para.lines.len()));
        }
    }
    positions
}
