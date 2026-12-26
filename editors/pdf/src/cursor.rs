//! The GPUI cursor enum only has system shapes. On macOS the paper supplies
//! an AppKit cursor, leaving clipping, hit testing and input delivery to GPUI.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TableTool {
    Draw,
    Erase,
    Paint,
}

impl TableTool {
    pub fn icon(self) -> &'static str {
        match self {
            Self::Draw => Tool::Pen.icon(),
            Self::Erase => "eraser",
            Self::Paint => Tool::Highlight.icon(),
        }
    }
}

/// Track all visible sheets together so a second page cannot clear the
/// cursor on the hovered page. The gaps between sheets keep the arrow.
pub fn table_layer(
    tool: TableTool,
    sheets: Vec<Bounds<Pixels>>,
    #[cfg(target_os = "macos")] cursor: PaperCursor,
) -> impl IntoElement {
    gpui::canvas(
        move |stack, w, _| {
            sheets
                .into_iter()
                .map(|sheet| {
                    let bounds = Bounds::new(stack.origin + sheet.origin, sheet.size);
                    w.insert_hitbox(bounds, HitboxBehavior::Normal)
                })
                .collect::<Vec<_>>()
        },
        move |_, targets, w, cx| {
            #[cfg(target_os = "macos")]
            cursor.track_table(tool, targets, w, cx);
            #[cfg(not(target_os = "macos"))]
            {
                // GPUI only offers system cursors. Keep the arrow's exact
                // click point and paint the active tool beside it.
                let hovered = targets.iter().any(|hit| hit.is_hovered(w));
                w.on_mouse_event(move |_: &MouseMoveEvent, phase, w, _| {
                    if phase == DispatchPhase::Capture
                        && (hovered || targets.iter().any(|hit| hit.is_hovered(w)))
                    {
                        w.refresh();
                    }
                });
                if hovered && w.is_window_active() && !cx.has_active_drag() {
                    let side = px(::ui::TOOL_ICON_SIZE);
                    let bounds = Bounds::new(
                        w.mouse_position() + point(px(12.), px(8.)),
                        size(side, side),
                    );
                    let path = format!("icons/{}.svg", tool.icon());
                    let _ = w.paint_svg(bounds, path.into(), None, Default::default(), black(), cx);
                }
            }
        },
    )
    .absolute()
    .inset_0()
}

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
mod mac {
    use super::*;
    use objc2::{AnyThread, MainThreadMarker, rc::Retained};
    use objc2_app_kit::{NSApplication, NSCursor, NSImage, NSWindow};
    use objc2_foundation::{NSData, NSPoint, NSSize};
    use std::cell::RefCell;

    #[derive(Clone, Copy, PartialEq)]
    enum Pointer {
        Pdf(Tool),
        Table(TableTool),
    }

    // Coordinates in the 24 × 24 icon view box, from the top left.
    fn hotspot(pointer: Pointer) -> Option<(u8, u8)> {
        let tool = match pointer {
            Pointer::Table(TableTool::Draw) => Tool::Pen,
            Pointer::Table(TableTool::Paint) => Tool::Highlight,
            Pointer::Table(TableTool::Erase) => return Some((8, 20)),
            Pointer::Pdf(tool) => tool,
        };
        Some(match tool {
            Tool::Pen | Tool::Underline => (2, 22),
            Tool::Sign => (4, 22),
            Tool::Highlight => (4, 16),
            Tool::Box => (7, 7),
            Tool::Note => (4, 4),
            Tool::QrCode => (3, 3),
            Tool::Select
            | Tool::Move
            | Tool::Text
            | Tool::Pan
            | Tool::EditText
            | Tool::EditImage => {
                return None;
            }
        })
    }

    fn cursor_svg(glyph: &str) -> Option<String> {
        if glyph == Tool::Box.icon() {
            // The crosshair marks the drag origin. Keep the shape clear of that point.
            let path = "M1.5 7h11 M7 1.5v11 M11 11h11v8H11z";
            return Some(format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none">
                    <path d="{path}" stroke="white" stroke-width="3.5" stroke-linecap="square" stroke-linejoin="round"/>
                    <path d="{path}" stroke="#18181b" stroke-width="1.5"/>
                </svg>"##
            ));
        }
        // Give Underline a pen tip and a broken line level with its hotspot.
        let (icon, detail) = if glyph == Tool::Underline.icon() {
            (
                "pencil",
                r#"<path d="M12 22h4.5 M21 22h.5" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>"#,
            )
        } else {
            (glyph, "")
        };
        let path = format!("icons/{icon}.svg");
        let bytes = ::ui::SolarIcons.load(&path).ok()??;
        let svg = std::str::from_utf8(&bytes).ok()?;
        let (root, body) = svg.split_once('>')?;
        let body = body.trim().strip_suffix("</svg>")?;
        let body = format!("{body}{detail}");
        let ink = body.replace("currentColor", "#18181b");
        // Use a white backing for the QR code so its mask IDs occur once and
        // the gaps between modules stay clear. Other cursors use a keyline.
        let backing = if glyph == Tool::QrCode.icon() {
            r#"<rect x="0.5" y="0.5" width="23" height="23" rx="5" fill="white"/>"#.to_owned()
        } else {
            body.replace("currentColor", "white")
                .replace(r#"stroke-width="1.5""#, r#"stroke-width="4""#)
                .replace(r#"stroke-width="1.65""#, r#"stroke-width="4""#)
        };
        Some(format!("{root}>{backing}{ink}</svg>"))
    }

    fn tool_cursor(tool: Pointer, glyph: &str) -> Option<Retained<NSCursor>> {
        let (x, y) = hotspot(tool)?;
        let svg = cursor_svg(glyph)?;
        let data = NSData::with_bytes(svg.as_bytes());
        let image = NSImage::initWithData(NSImage::alloc(), &data)?;
        let size = f64::from(::ui::TOOL_ICON_SIZE);
        image.setSize(NSSize::new(size, size));
        let scale = size / 24.;
        let point = NSPoint::new(f64::from(x) * scale, f64::from(y) * scale);
        Some(NSCursor::initWithImage_hotSpot(
            NSCursor::alloc(),
            &image,
            point,
        ))
    }

    thread_local! {
        static CURSORS: std::cell::RefCell<HashMap<&'static str, Retained<NSCursor>>> = Default::default();
    }

    fn cached(tool: Pointer, note: Option<&'static str>) -> Retained<NSCursor> {
        let glyph = match tool {
            Pointer::Pdf(Tool::Note) => note.unwrap_or(Tool::Note.icon()),
            Pointer::Pdf(tool) => tool.icon(),
            Pointer::Table(tool) => tool.icon(),
        };
        CURSORS.with_borrow_mut(|cache| {
            cache
                .entry(glyph)
                .or_insert_with(|| tool_cursor(tool, glyph).unwrap_or_else(NSCursor::arrowCursor))
                .clone()
        })
    }

    /// Only the active paper hover can suspend AppKit's automatic cursor
    /// rectangles. Balance that suspension even when its window is closed.
    struct Hover {
        window: Retained<NSWindow>,
        cursor: Retained<NSCursor>,
    }

    impl Drop for Hover {
        fn drop(&mut self) {
            self.window.enableCursorRects();
        }
    }

    #[derive(Default)]
    struct State {
        // A mouse listener can outlive the tool that painted it until the
        // next frame. Reject that listener as soon as a shortcut is handled.
        precision: Cell<Option<bool>>,
        selected: Cell<Option<Pointer>>,
        note_glyph: Cell<Option<&'static str>>,
        active: RefCell<Option<Hover>>,
        exited: Cell<bool>,
    }

    #[derive(Clone, Default)]
    pub struct PaperCursor(Rc<State>);

    impl PaperCursor {
        #[cfg(test)]
        pub fn table_icon(&self) -> Option<&'static str> {
            match self.0.selected.get()? {
                Pointer::Table(tool) => Some(tool.icon()),
                Pointer::Pdf(_) => None,
            }
        }

        pub fn set_precision(&self, precision: Option<bool>) {
            self.0.precision.set(precision);
        }

        pub fn note_glyph(&self, glyph: &'static str) {
            self.0.note_glyph.set(Some(glyph));
        }

        pub fn clear(&self) {
            self.0.selected.set(None);
            self.release();
        }

        pub fn release(&self) {
            if let Some(hover) = self.0.active.take() {
                let last = hover.cursor.clone();
                drop(hover);
                if NSCursor::currentCursor() == last {
                    NSCursor::arrowCursor().set();
                }
            }
        }

        fn show(&self, tool: Pointer, precise: bool) {
            let precise = self.0.precision.get().unwrap_or(precise);
            let Some(mtm) = MainThreadMarker::new() else {
                return;
            };
            let cursor = match tool {
                Pointer::Pdf(Tool::Pan) => NSCursor::openHandCursor(),
                Pointer::Pdf(Tool::Text | Tool::EditText) => NSCursor::IBeamCursor(),
                Pointer::Pdf(_) if precise => NSCursor::crosshairCursor(),
                _ => cached(tool, self.0.note_glyph.get()),
            };
            let mut active = self.0.active.borrow_mut();
            if let Some(hover) = active.as_mut() {
                hover.cursor = cursor.clone();
            } else {
                let Some(window) = NSApplication::sharedApplication(mtm).keyWindow() else {
                    return;
                };
                if !window.areCursorRectsEnabled() {
                    return;
                }
                // GPUI invalidates its whole-view cursor rect after dispatch.
                // Let the native icon win in this event, even over that reset.
                window.disableCursorRects();
                *active = Some(Hover {
                    window,
                    cursor: cursor.clone(),
                });
            }
            if cursor != NSCursor::currentCursor() {
                cursor.set();
            }
        }

        pub fn tool_changed(&self, tool: Tool, precise: bool) {
            self.0
                .selected
                .set(tracks(tool).then_some(Pointer::Pdf(tool)));
            if !tracks(tool) {
                self.release();
            } else if self.0.active.borrow().is_some() {
                self.show(Pointer::Pdf(tool), precise);
            } else if has_icon(tool) && MainThreadMarker::new().is_some() {
                // Prepare the image while the pointer is still in the toolbar.
                cached(Pointer::Pdf(tool), self.0.note_glyph.get());
            }
            // GPUI hides the pointer before dispatching a printable shortcut.
            NSCursor::setHiddenUntilMouseMoves(false);
        }

        fn update(&self, tool: Pointer, over: bool, w: &Window, cx: &App) {
            if self.0.selected.get() != Some(tool) {
                return;
            }
            if over && !self.0.exited.get() && w.is_window_active() && !cx.has_active_drag() {
                self.show(tool, w.capslock().on);
            } else {
                self.release();
            }
        }

        pub fn track(&self, tool: Tool, hitbox: Option<Hitbox>, window: &mut Window, cx: &mut App) {
            self.track_targets(Pointer::Pdf(tool), hitbox.map(|hit| [hit]), window, cx);
        }

        pub(super) fn track_table(
            &self,
            tool: TableTool,
            targets: Vec<Hitbox>,
            window: &mut Window,
            cx: &mut App,
        ) {
            self.track_targets(Pointer::Table(tool), Some(targets), window, cx);
        }

        fn track_targets(
            &self,
            tool: Pointer,
            targets: Option<impl AsRef<[Hitbox]> + Clone + 'static>,
            window: &mut Window,
            cx: &mut App,
        ) {
            // Listen across tool changes too. The pointer may leave while a
            // system tool is active and re-enter while a shortcut is pressed.
            let on_exit = self.clone();
            window.on_mouse_event(move |_: &MouseExitEvent, _, _, _| {
                // MouseExited leaves GPUI's last point on the paper.
                on_exit.0.exited.set(true);
                on_exit.release();
            });
            let current = self.clone();
            let target = targets.clone();
            window.on_mouse_event(move |_: &MouseMoveEvent, phase, w, cx| {
                if phase == DispatchPhase::Capture {
                    current.0.exited.set(false);
                    if let Some(hits) = &target {
                        current.update(
                            tool,
                            hits.as_ref().iter().any(|hit| hit.is_hovered(w)),
                            w,
                            cx,
                        );
                    }
                }
            });
            let Some(hits) = targets else {
                return;
            };
            self.0.selected.set(Some(tool));
            // Recheck the completed hit test in this update for a stationary
            // pointer (tool switch, scrolling, a new overlay or Caps Lock).
            let current = self.clone();
            window.defer(cx, move |w, cx| {
                let over = hits
                    .as_ref()
                    .iter()
                    .any(|hit| hit.is_hovered_at(w.mouse_position(), w));
                current.update(tool, over, w, cx);
            });
        }
    }

    #[cfg(test)]
    mod tests {
        use super::{NSPoint, NSSize, Pointer, TableTool, Tool, cursor_svg, hotspot, tool_cursor};

        #[test]
        fn table_cursors_use_the_tool_icons_and_working_edges() {
            for (tool, icon, x, y) in [
                (TableTool::Draw, "pencil", 2., 22.),
                (TableTool::Erase, "eraser", 8., 20.),
                (TableTool::Paint, "highlighter", 4., 16.),
            ] {
                assert_eq!(tool.icon(), icon);
                let svg = cursor_svg(icon).expect("table cursor asset");
                assert!(svg.contains(r#"stroke-width="4""#));
                let cursor = tool_cursor(Pointer::Table(tool), icon).expect("native table cursor");
                let scale = f64::from(crate::ui::TOOL_ICON_SIZE) / 24.;
                assert_eq!(cursor.hotSpot(), NSPoint::new(x * scale, y * scale));
            }
        }

        #[test]
        fn every_note_symbol_has_a_distinct_native_cursor_source() {
            use skaf_pdf_engine::NoteIcon::*;
            let mut seen = std::collections::HashSet::new();
            for icon in [Comment, Note, Check, Star, Help, RightArrow] {
                let glyph = crate::markup::note_glyph(icon);
                assert!(seen.insert(cursor_svg(glyph).expect("note cursor asset")));
            }
        }

        #[test]
        fn tool_hotspots_are_inside_distinct_icons() {
            let mut icons = std::collections::HashSet::new();
            for tool in [
                Tool::Pen,
                Tool::Highlight,
                Tool::Underline,
                Tool::Box,
                Tool::Note,
                Tool::QrCode,
                Tool::Sign,
            ] {
                assert!(super::has_icon(tool));
                assert!(super::tracks(tool));
                assert_eq!(super::system(tool), super::CursorStyle::Arrow);
                let (x, y) = hotspot(Pointer::Pdf(tool)).unwrap();
                assert!(x < 24 && y < 24);
                let svg = cursor_svg(tool.icon()).expect("cursor icon available");
                assert!(svg.contains(r#"viewBox="0 0 24 24""#));
                assert!(icons.insert(svg));

                let cursor = tool_cursor(Pointer::Pdf(tool), tool.icon()).expect("native cursor");
                let size = f64::from(crate::ui::TOOL_ICON_SIZE);
                assert_eq!(cursor.image().size(), NSSize::new(size, size));
                let scale = size / 24.;
                assert_eq!(
                    cursor.hotSpot(),
                    NSPoint::new(f64::from(x) * scale, f64::from(y) * scale)
                );
            }
            for tool in [Tool::Pan, Tool::Text, Tool::EditText] {
                assert!(super::tracks(tool));
                assert!(!super::has_icon(tool));
            }
            for tool in [Tool::Select, Tool::EditImage] {
                assert!(!super::tracks(tool));
                assert!(hotspot(Pointer::Pdf(tool)).is_none());
            }
        }
    }
}

#[cfg(target_os = "macos")]
pub use mac::PaperCursor;
