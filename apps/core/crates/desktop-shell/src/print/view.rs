//! Print dialog view controls and preview measurements.

use std::cell::Cell;

use gpui::{prelude::*, *};
use ui::{Colors, row, surface::SurfaceExt as _};

#[derive(Clone, Copy, PartialEq)]
pub enum PreviewLayout {
    Below,
    Beside,
    Inset,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PreviewZoom {
    #[default]
    Fit,
    Percent(u16),
}

impl PreviewZoom {
    const STEPS: &[u16] = &[75, 100, 125, 150, 200];

    pub fn factor(self) -> f32 {
        match self {
            Self::Fit => 1.0,
            Self::Percent(percent) => f32::from(percent) / 100.,
        }
    }

    pub fn label(self) -> SharedString {
        match self {
            Self::Fit => "Fit".into(),
            Self::Percent(percent) => format!("{percent}%").into(),
        }
    }

    pub fn is_zoomed(self) -> bool {
        matches!(self, Self::Percent(percent) if percent > 100)
    }

    pub fn toggle(self) -> Self {
        match self {
            Self::Fit => Self::Percent(150),
            Self::Percent(_) => Self::Fit,
        }
    }

    pub fn zoom_in(self) -> Self {
        match self {
            Self::Fit => Self::Percent(125),
            Self::Percent(percent) => Self::STEPS.iter().copied().find(|&step| step > percent).map_or(Self::Percent(200), Self::Percent),
        }
    }

    pub fn zoom_out(self) -> Self {
        match self {
            Self::Fit => Self::Percent(75),
            Self::Percent(100 | 125) => Self::Fit,
            Self::Percent(percent) => Self::STEPS.iter().rev().copied().find(|&step| step < percent).map_or(Self::Percent(75), Self::Percent),
        }
    }

    pub fn zoom_by(self, scale: f32) -> Self {
        let current = match self {
            Self::Fit => 100.,
            Self::Percent(percent) => f32::from(percent),
        };
        let next = (current * scale).round().clamp(50., 300.) as u16;
        if (98..=102).contains(&next) { Self::Fit } else { Self::Percent(next) }
    }

    pub fn can_zoom_in(self) -> bool {
        !matches!(self, Self::Percent(percent) if percent >= 200)
    }

    pub fn can_zoom_out(self) -> bool {
        !matches!(self, Self::Percent(percent) if percent <= 75)
    }
}

pub fn scrollbar(scroll: &ScrollHandle) -> Div {
    use gpui_component::scroll::{Scrollbar, ScrollbarMode};
    div().absolute().inset_0().child(Scrollbar::vertical(scroll).mode(ScrollbarMode::Always).viewport_from_layout())
}

pub fn printer_name(p: &print::spool::Printer) -> String {
    if p.description.is_empty() { p.name.clone() } else { p.description.clone() }
}

fn stage_bg(c: Colors) -> Rgba {
    if c.dark { c.canvas } else { c.bg.blend(c.fg.alpha(0.075)) }
}

pub fn paper_edge(c: Colors) -> Rgba {
    if c.dark { rgba(0xffffff1a) } else { rgba(0x00000018) }
}

pub fn hud_bg(c: Colors) -> Rgba {
    if c.dark { c.bg.blend(c.fg.alpha(0.06)).alpha(0.94) } else { c.bg.alpha(0.94) }
}

pub fn hud_divider(c: Colors) -> Div {
    div().w(px(1.)).h(px(16.)).flex_none().mx(px(3.)).bg(c.line)
}

pub fn stage_frame(c: Colors, inner: impl IntoElement) -> Div {
    // Keep overflow clipping on an inner wrapper so the -1px squircle outline is never clipped
    // and paints cleanly above child backgrounds (such as the thumbnail rail).
    div()
        .relative()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .rounded(px(10.))
        .border_1()
        .child(::ui::surface::fill(px(10.), stage_bg(c)).inset(px(-1.)))
        .child(div().size_full().rounded(px(9.)).overflow_hidden().child(inner))
        .child(::ui::surface::outline(px(10.), px(1.), c.line))
}

fn fit_dimensions(raw_w: f32, raw_h: f32, available: Size<Pixels>) -> Size<Pixels> {
    let rw = raw_w.max(1.);
    let rh = raw_h.max(1.);
    let aw = f32::from(available.width).max(40.);
    let ah = f32::from(available.height).max(40.);
    let scale = (aw / rw).min(ah / rh);
    size(px((rw * scale).round().max(1.)), px((rh * scale).round().max(1.)))
}

pub fn fit_sheet(image: &RenderImage, available: Size<Pixels>) -> Size<Pixels> {
    let raw = image.size(0);
    fit_dimensions(raw.width.0 as f32, raw.height.0 as f32, available)
}

pub fn fit_sheet_points(sheet_size: (f64, f64), available: Size<Pixels>) -> Size<Pixels> {
    fit_dimensions(sheet_size.0 as f32, sheet_size.1 as f32, available)
}

pub fn thumb_dimensions(sheet_size: (f64, f64)) -> Size<Pixels> {
    let w = (sheet_size.0 as f32).max(1.);
    let h = (sheet_size.1 as f32).max(1.);
    let scale = (64. / w).min(82. / h);
    size(px((w * scale).round().max(24.)), px((h * scale).round().max(24.)))
}

pub fn measure_bounds(cell: std::rc::Rc<Cell<Bounds<Pixels>>>) -> Canvas<()> {
    gpui::canvas(
        move |bounds, w, _| {
            let previous = cell.get();
            let dx = (f32::from(bounds.size.width) - f32::from(previous.size.width)).abs();
            let dy = (f32::from(bounds.size.height) - f32::from(previous.size.height)).abs();
            cell.set(bounds);
            if dx > 0.5 || dy > 0.5 {
                w.refresh();
            }
        },
        |_, _, _, _| (),
    )
    .absolute()
    .inset_0()
}

pub fn hud_pill(c: Colors) -> Div {
    row().flex_none().items_center().gap(px(2.)).p(px(4.)).squircle_frame(px(11.), hud_bg(c), c.line).shadow_md().occlude()
}

pub fn tabs(show_preview: bool, c: Colors, select: impl Fn(bool, &ClickEvent, &mut Window, &mut App) + 'static) -> impl IntoElement {
    let select = std::rc::Rc::new(select);
    let views = [("Settings", "sliders-horizontal", false), ("Preview", "eye", true)];
    gpui_base::Tabs::new("print-views")
        .debug_selector(|| "print-views".into())
        .aria_label("Print view")
        .flex()
        .flex_none()
        .items_center()
        .p(px(3.))
        .squircle(px(10.), c.footer)
        .children(views.into_iter().enumerate().map(|(index, (label, glyph, preview))| {
            let selected = show_preview == preview;
            let select = select.clone();
            gpui_base::Tab::new(label)
                .debug_selector(|| label.into())
                .accessibility_label(label)
                .set_position(index + 1, views.len())
                .selected(selected)
                .on_click(move |event, window, cx| select(preview, event, window, cx))
                .relative()
                .w(px(94.))
                .h(px(44.))
                .gap(px(6.))
                .cursor_pointer()
                .text_size(px(13.))
                .font_weight(if selected { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
                .text_color(if selected { c.fg } else { c.muted })
                .rounded(::ui::surface::CONTROL)
                .border_1()
                .focus_visible(|style| style.border_color(c.ring))
                .when(selected, |tab| tab.squircle(::ui::surface::CONTROL, c.bg).shadow_sm())
                .when(!selected, |tab| tab.hover(|style| style.text_color(c.fg)))
                .child(ui::icon(glyph, 16.))
                .child(label)
        }))
}
