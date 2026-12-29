//! The GPUI cursor enum only has system shapes. On macOS the paper supplies
//! an AppKit cursor, leaving clipping, hit testing and input delivery to GPUI.
use super::*;

/// Keep the system arrow's hotspot exact. The preview is painted in screen
/// pixels, independent of the document zoom, and never intercepts a click.
pub fn image_preview(image: Arc<RenderImage>) -> impl IntoElement {
    gpui::canvas(
        |bounds, w, _| w.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |paper, hitbox, w, cx| {
            let hovered = hitbox.is_hovered(w);
            w.on_mouse_event(move |_: &MouseMoveEvent, phase, w, _| {
                if phase == DispatchPhase::Capture && (hovered || hitbox.is_hovered(w)) {
                    w.refresh();
                }
            });
            if !hovered || !w.is_window_active() || cx.has_active_drag() {
                return;
            }
            let visible = paper.intersect(&w.content_mask().bounds);
            let pointer = w.mouse_position();
            let tile = Bounds::new(Point::default(), size(px(48.), px(48.)));
            let mut bounds = ObjectFit::Contain.get_bounds(tile, image.size(0));
            // Flip at the visible page edges so the picture stays on the paper.
            let beside = |p: Pixels, length: Pixels, end: Pixels| {
                if p + px(16.) + length <= end {
                    p + px(14.)
                } else {
                    p - px(14.) - length
                }
            };
            bounds.origin = point(
                beside(pointer.x, bounds.size.width, visible.right()),
                beside(pointer.y, bounds.size.height, visible.bottom()),
            );
            w.paint_quad(quad(
                bounds.dilate(px(2.)),
                px(2.),
                white(),
                px(1.),
                rgba(0x00000066),
                BorderStyle::Solid,
            ));
            let _ = w.paint_image(bounds, bounds, Corners::default(), image, 0, false);
        },
    )
    .absolute()
    .inset_0()
}

pub fn system(tool: Tool) -> CursorStyle {
    match tool {
        Tool::Pan => CursorStyle::OpenHand,
        Tool::Text | Tool::EditText => CursorStyle::IBeam,
        Tool::Select | Tool::Move | Tool::EditImage => CursorStyle::Arrow,
        // Never send a placeholder crosshair to AppKit. The paper owns
        // its native pointer only for the duration of a tool hover.
        #[cfg(target_os = "macos")]
        _ => CursorStyle::Arrow,
        #[cfg(not(target_os = "macos"))]
        _ => CursorStyle::Crosshair,
    }
}

pub fn has_icon(tool: Tool) -> bool {
    matches!(
        tool,
        Tool::Pen
            | Tool::Highlight
            | Tool::Underline
            | Tool::Box
            | Tool::Note
            | Tool::QrCode
            | Tool::Sign
    )
}

// Keep the same hover when switching between markup and the built-in
// hand or I-beam. Re-enabling AppKit cursor rectangles in the middle of
// that switch would synchronously restore its default arrow.
pub fn tracks(tool: Tool) -> bool {
    cfg!(target_os = "macos")
        && (has_icon(tool) || matches!(tool, Tool::Pan | Tool::Text | Tool::EditText))
}

#[cfg(target_os = "macos")]
use desktop_shell::cursor::CanvasPointer;

#[cfg(target_os = "macos")]
fn canvas_pointer(tool: Tool) -> Option<CanvasPointer> {
    Some(match tool {
        Tool::Pan => CanvasPointer::Pan,
        Tool::Text | Tool::EditText => CanvasPointer::Text,
        Tool::Note => CanvasPointer::Note,
        _ => {
            let hotspot = match tool {
                Tool::Pen | Tool::Underline => (2, 22),
                Tool::Sign => (4, 22),
                Tool::Highlight => (4, 16),
                Tool::Box => (7, 7),
                Tool::QrCode => (3, 3),
                _ => return None,
            };
            CanvasPointer::Glyph {
                icon: tool.icon(),
                hotspot,
            }
        }
    })
}

#[cfg(target_os = "macos")]
#[derive(Clone, Default)]
pub struct PaperCursor(desktop_shell::cursor::PaperCursor);

#[cfg(target_os = "macos")]
impl std::ops::Deref for PaperCursor {
    type Target = desktop_shell::cursor::PaperCursor;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

#[cfg(target_os = "macos")]
impl PaperCursor {
    pub fn shared(&self) -> desktop_shell::cursor::PaperCursor {
        self.0.clone()
    }

    pub fn track(&self, tool: Tool, hitbox: Option<Hitbox>, window: &mut Window, cx: &mut App) {
        self.0.track(canvas_pointer(tool), hitbox, window, cx);
    }

    pub fn tool_changed(&self, tool: Tool, precise: bool) {
        self.0.tool_changed(canvas_pointer(tool), precise);
    }
}
