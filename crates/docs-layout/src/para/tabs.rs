use super::model::Cluster;
use super::{PTabAlign, PTabBase, ParaLayout, TabAlign, TabLeader, TabStop};

const TAB_TOLERANCE: f32 = 0.01;

pub(super) fn next_tab(x: f32, tabs: &[TabStop], default_tab: f32, hanging_at: Option<f32>, origin: f32) -> TabStop {
    let threshold = x + TAB_TOLERANCE;
    let explicit = tabs.iter().filter(|stop| stop.pos > threshold).min_by(|a, b| a.pos.total_cmp(&b.pos));
    let hanging = hanging_at.filter(|&stop| stop > threshold && explicit.is_none_or(|tab| stop < tab.pos));
    if let Some(pos) = hanging {
        return TabStop { pos, appearance: From::from((TabAlign::Left, TabLeader::None)) };
    }
    if let Some(&stop) = explicit {
        return stop;
    }

    let origin = if origin.is_finite() { origin.clamp(-1584.0, 1584.0) } else { 0.0 };
    let interval = if default_tab > 1.0 { default_tab } else { 36.0 };
    let relative = x - origin;
    // The grid includes the current stop on the negative side of the origin.
    let grid_line = if relative < -TAB_TOLERANCE {
        ((relative - TAB_TOLERANCE) / interval).ceil()
    } else {
        1.0 + ((relative + TAB_TOLERANCE) / interval).floor()
    };
    TabStop { pos: (origin + grid_line * interval).min(1e6), appearance: From::from((TabAlign::Left, TabLeader::None)) }
}

pub(super) fn ptab_stop(align: PTabAlign, base: PTabBase, leader: TabLeader, width: f32, (left, right): (f32, f32)) -> TabStop {
    let (start, end) = match base {
        PTabBase::Margin => (0.0, width),
        PTabBase::Indent => (left, width - right),
    };
    let (align, pos) = match align {
        PTabAlign::Left => (TabAlign::Left, start),
        PTabAlign::Center => (TabAlign::Center, (start + end) * 0.5),
        PTabAlign::Right => (TabAlign::Right, end),
    };
    TabStop { pos, appearance: From::from((align, leader)) }
}

pub(super) fn pl_text_at(c: &Cluster) -> bool {
    c.dot
}

pub(super) fn resolve_tab(pl: &mut ParaLayout, pending: &mut Option<(usize, TabStop, f32)>, xs: &mut [f32], c0: usize, x: f32, xo: &mut f32) {
    let Some((index, stop, origin)) = pending.take() else { return };
    let ratio = match stop.appearance.align {
        TabAlign::Center => 0.5,
        TabAlign::Right | TabAlign::Decimal => 1.0,
        _ => return,
    };
    let Some(tab) = pl.clusters.get_mut(index) else { return };
    let text_width = x - origin - tab.adv;
    let advance = (stop.pos - origin - ratio * text_width).max(0.0);
    let offset = advance - tab.adv;
    if offset.abs() <= 0.001 {
        return;
    }
    tab.adv = advance;
    for pos in xs.iter_mut().skip((index + 1).saturating_sub(c0)) {
        *pos += offset;
    }
    *xo += offset;
}
