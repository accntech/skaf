//! Pointer tracking for document canvases, table tools and worksheets.
use gpui::{prelude::*, *};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TableTool {
    Draw,
    Erase,
    Paint,
    FormatPainter,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorksheetPointer {
    Select,
    Fill,
    AlternateFill,
    SelectRow,
    SelectColumn,
    UnhideRow,
    UnhideColumn,
    Move,
    Copy,
}

impl WorksheetPointer {
    fn glyph(self) -> &'static str {
        match self {
            Self::Select => "worksheet-select",
            Self::Fill => "worksheet-fill",
            Self::AlternateFill => "worksheet-alternate-fill",
            Self::SelectRow => "worksheet-select-row",
            Self::SelectColumn => "worksheet-select-column",
            Self::UnhideRow => "worksheet-unhide-row",
            Self::UnhideColumn => "worksheet-unhide-column",
            Self::Move => "worksheet-move",
            Self::Copy => "worksheet-copy",
        }
    }
}

type WorksheetTargets = Vec<(Hitbox, Option<WorksheetPointer>)>;

/// The first layer inserts the hitboxes under workbook controls. The second,
/// when present, paints indicators over the sheet without a new hitbox.
pub fn worksheet_layers(
    cursor: PaperCursor,
    regions: Vec<(Bounds<Pixels>, Option<WorksheetPointer>)>,
) -> (AnyElement, Option<AnyElement>) {
    let prepaint = move |grid: Bounds<Pixels>, window: &mut Window, _: &mut App| {
        regions
            .into_iter()
            .filter(|(bounds, _)| bounds.size.width > px(0.) && bounds.size.height > px(0.))
            .map(|(bounds, pointer)| {
                let bounds = Bounds::new(grid.origin + bounds.origin, bounds.size);
                (window.insert_hitbox(bounds, HitboxBehavior::Normal), pointer)
            })
            .collect::<WorksheetTargets>()
    };
    #[cfg(target_os = "macos")]
    return (
        canvas(prepaint, move |_, targets, window, cx| {
            cursor.track_worksheet(targets, window, cx);
        })
        .absolute()
        .inset_0()
        .into_any_element(),
        None,
    );
    #[cfg(not(target_os = "macos"))]
    portable::layers(cursor, prepaint)
}

fn worksheet_svg(glyph: &str) -> Option<String> {
    let worksheet_shape = match glyph {
        "worksheet-select" => Some(r##"<path d="M9 3h6v6h6v6h-6v6H9v-6H3V9h6Z" fill="white" stroke="#18181b" stroke-width="1.4"/>"##),
        "worksheet-fill" => Some(r##"<path d="M5 12h14M12 5v14" stroke="white" stroke-width="3.5"/><path d="M5 12h14M12 5v14" stroke="#18181b" stroke-width="1.5"/>"##),
        "worksheet-alternate-fill" => Some(r##"<path d="M5 12h14M12 5v14 M16 5h7 M19.5 1.5v7" stroke="white" stroke-width="3.5"/><path d="M5 12h14M12 5v14 M16 5h7 M19.5 1.5v7" stroke="#18181b" stroke-width="1.5"/>"##),
        "worksheet-select-row" => Some(r##"<path d="M2 9h10V4l9 8-9 8v-5H2Z" fill="#18181b" stroke="white" stroke-width="1.2"/>"##),
        "worksheet-select-column" => Some(r##"<path d="M9 2h6v10h5l-8 9-8-9h5Z" fill="#18181b" stroke="white" stroke-width="1.2"/>"##),
        "worksheet-unhide-column" => Some(r##"<path d="M10 3v18M14 3v18M8 12H2l4-4m-4 4 4 4m10-4h6l-4-4m4 4-4 4" stroke="white" stroke-width="3.4" stroke-linejoin="round" fill="none"/><path d="M10 3v18M14 3v18M8 12H2l4-4m-4 4 4 4m10-4h6l-4-4m4 4-4 4" stroke="#18181b" stroke-width="1.5" stroke-linejoin="round" fill="none"/>"##),
        "worksheet-unhide-row" => Some(r##"<path transform="rotate(90 12 12)" d="M10 3v18M14 3v18M8 12H2l4-4m-4 4 4 4m10-4h6l-4-4m4 4-4 4" stroke="white" stroke-width="3.4" stroke-linejoin="round" fill="none"/><path transform="rotate(90 12 12)" d="M10 3v18M14 3v18M8 12H2l4-4m-4 4 4 4m10-4h6l-4-4m4 4-4 4" stroke="#18181b" stroke-width="1.5" stroke-linejoin="round" fill="none"/>"##),
        "worksheet-move" => Some(r##"<path d="M12 2l4 4h-3v5h5V8l4 4-4 4v-3h-5v5h3l-4 4-4-4h3v-5H6v3l-4-4 4-4v3h5V6H8Z" fill="#18181b"/>"##),
        "worksheet-copy" => Some(r##"<path d="M4 3h11v14H4zM6 5v10h7V5zM17 7h3v14H8v-2h10V7zM9 7h1v2h2v1h-2v2H9v-2H7V9h2z" fill="#18181b" fill-rule="evenodd"/>"##),
        _ => None,
    };
    Some(format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24">{}</svg>"#,
        worksheet_shape?,
    ))
}

impl TableTool {
    pub fn icon(self) -> &'static str {
        match self {
            Self::Draw => "pencil",
            Self::Erase => "eraser",
            Self::Paint => "highlighter",
            Self::FormatPainter => "paint-brush",
        }
    }
}

/// Track all visible sheets together so a second page cannot clear the
/// cursor on the hovered page. The gaps between sheets keep the arrow.
pub fn table_layer(tool: TableTool, sheets: Vec<Bounds<Pixels>>, #[cfg(target_os = "macos")] cursor: PaperCursor) -> impl IntoElement {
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
                    if phase == DispatchPhase::Capture && (hovered || targets.iter().any(|hit| hit.is_hovered(w))) {
                        w.refresh();
                    }
                });
                if hovered && w.is_window_active() && !cx.has_active_drag() {
                    let side = px(::ui::TOOL_ICON_SIZE);
                    let bounds = Bounds::new(w.mouse_position() + point(px(12.), px(8.)), size(side, side));
                    let path = format!("icons/{}.svg", tool.icon());
                    let _ = w.paint_svg(bounds, path.into(), None, Default::default(), black(), cx);
                }
            }
        },
    )
    .absolute()
    .inset_0()
}

#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use objc2::{AnyThread, MainThreadMarker, rc::Retained};
    use objc2_app_kit::{NSApplication, NSCursor, NSImage, NSWindow};
    use objc2_foundation::{NSData, NSPoint, NSSize};
    use std::{
        cell::{Cell, RefCell},
        collections::HashMap,
        rc::Rc,
    };

    #[derive(Clone, Copy, PartialEq, Eq)]
    pub enum CanvasPointer {
        Pan,
        Text,
        Glyph { icon: &'static str, hotspot: (u8, u8) },
        Note,
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Pointer {
        Canvas(CanvasPointer),
        Table(TableTool),
        Worksheet(WorksheetPointer),
    }

    // Coordinates in the 24 × 24 icon view box, from the top left.
    fn hotspot(pointer: Pointer) -> Option<(u8, u8)> {
        match pointer {
            Pointer::Table(TableTool::Draw) => Some((2, 22)),
            Pointer::Table(TableTool::Erase) => Some((8, 20)),
            Pointer::Table(TableTool::Paint) => Some((4, 16)),
            Pointer::Table(TableTool::FormatPainter) => Some((6, 6)),
            Pointer::Worksheet(WorksheetPointer::SelectRow) => Some((21, 12)),
            Pointer::Worksheet(WorksheetPointer::SelectColumn) => Some((12, 21)),
            Pointer::Worksheet(_) => Some((12, 12)),
            Pointer::Canvas(CanvasPointer::Note) => Some((4, 4)),
            Pointer::Canvas(CanvasPointer::Glyph { hotspot, .. }) => Some(hotspot),
            Pointer::Canvas(CanvasPointer::Text | CanvasPointer::Pan) => None,
        }
    }

    fn cursor_svg(glyph: &str) -> Option<String> {
        if let Some(svg) = worksheet_svg(glyph) {
            return Some(svg);
        }
        if glyph == ::ui::RECTANGLE_TOOL {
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
        let (icon, detail) = if glyph == "underline" {
            ("pencil", r#"<path d="M12 22h4.5 M21 22h.5" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>"#)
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
        let backing = if glyph == "qr-code" {
            r#"<rect x="0.5" y="0.5" width="23" height="23" rx="5" fill="white"/>"#.to_owned()
        } else {
            body.replace("currentColor", "white")
                .replace(r#"stroke-width="1.5""#, r#"stroke-width="4""#)
                .replace(r#"stroke-width="1.65""#, r#"stroke-width="4""#)
        };
        if glyph == "paint-brush" {
            Some(format!(r##"{root}>
                <path d="M4 0.5h4v3.5h3.5v4H8v3.5H4V8H0.5V4H4Z" fill="white" stroke="#18181b"/>
                <g transform="translate(6 6) scale(0.75)">{backing}{ink}</g>
                </svg>"##))
        } else {
            Some(format!("{root}>{backing}{ink}</svg>"))
        }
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
        Some(NSCursor::initWithImage_hotSpot(NSCursor::alloc(), &image, point))
    }

    type CursorKey = (&'static str, (u8, u8));

    thread_local! {
        static CURSORS: RefCell<HashMap<CursorKey, Retained<NSCursor>>> = Default::default();
    }

    fn cached(tool: Pointer, note: Option<&'static str>) -> Retained<NSCursor> {
        let glyph = match tool {
            Pointer::Canvas(CanvasPointer::Note) => note.unwrap_or("sticky-note"),
            Pointer::Canvas(CanvasPointer::Glyph { icon, .. }) => icon,
            Pointer::Canvas(CanvasPointer::Pan) => return NSCursor::openHandCursor(),
            Pointer::Canvas(CanvasPointer::Text) => return NSCursor::IBeamCursor(),
            Pointer::Table(tool) => tool.icon(),
            Pointer::Worksheet(pointer) => pointer.glyph(),
        };
        let Some(hotspot) = hotspot(tool) else {
            return NSCursor::arrowCursor();
        };
        CURSORS.with_borrow_mut(|cache| {
            cache.entry((glyph, hotspot)).or_insert_with(|| tool_cursor(tool, glyph).unwrap_or_else(NSCursor::arrowCursor)).clone()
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
    enum CursorPhase {
        #[default]
        InWindow,
        Custom(Hover),
        Outside,
    }

    #[derive(Clone, Copy, Default)]
    enum Precision {
        #[default]
        FollowCapsLock,
        Standard,
        Precise,
    }

    #[derive(Default)]
    struct State {
        // A mouse listener can outlive the tool that painted it until the
        // next frame. Reject that listener as soon as a shortcut is handled.
        precision: Cell<Precision>,
        selected: Cell<Option<Pointer>>,
        note_glyph: Cell<Option<&'static str>>,
        cursor: RefCell<CursorPhase>,
    }

    #[derive(Clone, Default)]
    pub struct PaperCursor(Rc<State>);

    impl PaperCursor {
        pub fn table_icon(&self) -> Option<&'static str> {
            match self.0.selected.get()? {
                Pointer::Table(tool) => Some(tool.icon()),
                Pointer::Canvas(_) | Pointer::Worksheet(_) => None,
            }
        }

        pub fn set_precision(&self, precision: Option<bool>) {
            self.0.precision.set(match precision {
                None => Precision::FollowCapsLock,
                Some(false) => Precision::Standard,
                Some(true) => Precision::Precise,
            });
        }

        pub fn note_glyph(&self, glyph: &'static str) {
            self.0.note_glyph.set(Some(glyph));
        }

        pub fn clear(&self) {
            self.0.selected.set(None);
            self.release();
        }

        pub fn release(&self) {
            if self.is_inside() {
                self.release_to(CursorPhase::InWindow);
            }
        }

        fn is_inside(&self) -> bool {
            !matches!(*self.0.cursor.borrow(), CursorPhase::Outside)
        }

        fn pointer_moved(&self) {
            let mut state = self.0.cursor.borrow_mut();
            if matches!(*state, CursorPhase::Outside) {
                *state = CursorPhase::InWindow;
            }
        }

        fn release_to(&self, next: CursorPhase) {
            if let CursorPhase::Custom(hover) = self.0.cursor.replace(next) {
                let last = hover.cursor.clone();
                drop(hover);
                if NSCursor::currentCursor() == last {
                    NSCursor::arrowCursor().set();
                }
            }
        }

        fn show(&self, tool: Pointer, precise: bool) {
            let precise = match self.0.precision.get() {
                Precision::FollowCapsLock => precise,
                Precision::Standard => false,
                Precision::Precise => true,
            };
            let Some(mtm) = MainThreadMarker::new() else {
                return;
            };
            let cursor = match tool {
                Pointer::Canvas(CanvasPointer::Pan) => NSCursor::openHandCursor(),
                Pointer::Canvas(CanvasPointer::Text) => NSCursor::IBeamCursor(),
                Pointer::Canvas(_) if precise => NSCursor::crosshairCursor(),
                _ => cached(tool, self.0.note_glyph.get()),
            };
            let mut state = self.0.cursor.borrow_mut();
            match &mut *state {
                CursorPhase::Custom(hover) => hover.cursor = cursor.clone(),
                CursorPhase::InWindow => {
                    let Some(window) = NSApplication::sharedApplication(mtm).keyWindow() else {
                        return;
                    };
                    if !window.areCursorRectsEnabled() {
                        return;
                    }
                    // GPUI invalidates its whole-view cursor rect after dispatch.
                    // Let the native icon win in this event, even over that reset.
                    window.disableCursorRects();
                    *state = CursorPhase::Custom(Hover { window, cursor: cursor.clone() });
                }
                CursorPhase::Outside => return,
            }
            if cursor != NSCursor::currentCursor() {
                cursor.set();
            }
        }

        pub fn tool_changed(&self, tool: Option<CanvasPointer>, precise: bool) {
            let pointer = tool.map(Pointer::Canvas);
            self.0.selected.set(pointer);
            if let Some(pointer) = pointer {
                if matches!(*self.0.cursor.borrow(), CursorPhase::Custom(_)) {
                    self.show(pointer, precise);
                } else if hotspot(pointer).is_some() && MainThreadMarker::new().is_some() {
                    // Prepare the image while the pointer is still in the toolbar.
                    cached(pointer, self.0.note_glyph.get());
                }
            } else {
                self.release();
            }
            // GPUI hides the pointer before dispatching a printable shortcut.
            NSCursor::setHiddenUntilMouseMoves(false);
        }

        fn update(&self, tool: Pointer, over: bool, w: &Window, cx: &App) {
            if self.0.selected.get() != Some(tool) {
                return;
            }
            if over && self.is_inside() && w.is_window_active() && !cx.has_active_drag() {
                self.show(tool, w.capslock().on);
            } else {
                self.release();
            }
        }

        pub fn track(&self, tool: Option<CanvasPointer>, hitbox: Option<Hitbox>, window: &mut Window, cx: &mut App) {
            self.track_targets(tool.map(Pointer::Canvas), hitbox.map(|hit| [hit]), window, cx);
        }

        pub(super) fn track_table(&self, tool: TableTool, targets: Vec<Hitbox>, window: &mut Window, cx: &mut App) {
            self.track_targets(Some(Pointer::Table(tool)), Some(targets), window, cx);
        }

        pub(super) fn track_worksheet(
            &self,
            regions: WorksheetTargets,
            window: &mut Window,
            cx: &mut App,
        ) {
            let regions = Rc::new(regions);
            let update = move |this: &Self, window: &Window, cx: &App| {
                let mouse = window.mouse_position();
                let pointer = regions.iter().rev().find(|(hit, _)| {
                    hit.bounds.contains(&mouse) && hit.is_hovered_at(mouse, window)
                }).and_then(|(_, pointer)| pointer.map(Pointer::Worksheet));
                this.0.selected.set(pointer);
                if let Some(pointer) = pointer {
                    this.update(pointer, true, window, cx);
                } else {
                    this.release();
                }
            };
            let current = self.clone();
            let on_move = update.clone();
            window.on_mouse_event(move |_: &MouseMoveEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture {
                    current.pointer_moved();
                    on_move(&current, window, cx);
                }
            });
            let current = self.clone();
            window.on_mouse_event(move |_: &MouseExitEvent, _, _, _| {
                current.release_to(CursorPhase::Outside);
            });
            let current = self.clone();
            window.defer(cx, move |window, cx| update(&current, window, cx));
        }

        fn track_targets(&self, tool: Option<Pointer>, targets: Option<impl AsRef<[Hitbox]> + Clone + 'static>, window: &mut Window, cx: &mut App) {
            // Listen across tool changes too. The pointer may leave while a
            // system tool is active and re-enter while a shortcut is pressed.
            let on_exit = self.clone();
            window.on_mouse_event(move |_: &MouseExitEvent, _, _, _| {
                // MouseExited leaves GPUI's last point on the paper.
                on_exit.release_to(CursorPhase::Outside);
            });
            let current = self.clone();
            let target = targets.clone();
            window.on_mouse_event(move |_: &MouseMoveEvent, phase, w, cx| {
                if phase == DispatchPhase::Capture {
                    current.pointer_moved();
                    if let (Some(tool), Some(hits)) = (tool, &target) {
                        current.update(tool, hits.as_ref().iter().any(|hit| hit.is_hovered(w)), w, cx);
                    }
                }
            });
            let (Some(tool), Some(hits)) = (tool, targets) else {
                return;
            };
            self.0.selected.set(Some(tool));
            // Recheck the completed hit test in this update for a stationary
            // pointer (tool switch, scrolling, a new overlay or Caps Lock).
            let current = self.clone();
            window.defer(cx, move |w, cx| {
                let over = hits.as_ref().iter().any(|hit| hit.is_hovered_at(w.mouse_position(), w));
                current.update(tool, over, w, cx);
            });
        }
    }

    #[cfg(test)]
    mod tests {
        use super::{CanvasPointer, NSPoint, NSSize, Pointer, TableTool, WorksheetPointer, cached, cursor_svg, hotspot, tool_cursor};

        #[test]
        fn worksheet_cursors_have_distinct_native_images_and_hotspots() {
            let pointers = [
                WorksheetPointer::Select, WorksheetPointer::Fill, WorksheetPointer::AlternateFill,
                WorksheetPointer::SelectRow, WorksheetPointer::SelectColumn, WorksheetPointer::UnhideRow,
                WorksheetPointer::UnhideColumn, WorksheetPointer::Move, WorksheetPointer::Copy,
            ];
            let mut previous = Vec::new();
            for pointer in pointers {
                let pointer = Pointer::Worksheet(pointer);
                let cursor = cached(pointer, None);
                assert!(!previous.contains(&cursor));
                let (x, y) = hotspot(pointer).unwrap();
                let scale = f64::from(::ui::TOOL_ICON_SIZE) / 24.;
                assert_eq!(cursor.hotSpot(), NSPoint::new(f64::from(x) * scale, f64::from(y) * scale));
                previous.push(cursor);
            }
        }

        #[test]
        fn table_cursors_use_the_tool_icons_and_working_edges() {
            for (tool, icon, x, y) in
                [(TableTool::Draw, "pencil", 2., 22.), (TableTool::Erase, "eraser", 8., 20.), (TableTool::Paint, "highlighter", 4., 16.)]
            {
                assert_eq!(tool.icon(), icon);
                let svg = cursor_svg(icon).expect("table cursor asset");
                assert!(svg.contains(r#"stroke-width="4""#));
                let cursor = tool_cursor(Pointer::Table(tool), icon).expect("native table cursor");
                let scale = f64::from(::ui::TOOL_ICON_SIZE) / 24.;
                assert_eq!(cursor.hotSpot(), NSPoint::new(x * scale, y * scale));
            }
        }

        #[test]
        fn every_note_symbol_has_a_distinct_native_cursor_source() {
            let mut seen = std::collections::HashSet::new();
            for glyph in ["message-square", "sticky-note", "check", "star", "circle-question-mark", "arrow-right"] {
                assert!(seen.insert(cursor_svg(glyph).expect("note cursor asset")));
            }
        }

        #[test]
        fn tool_hotspots_are_inside_distinct_icons() {
            let mut icons = std::collections::HashSet::new();
            for (icon, hotspot) in [
                ("pencil", (2, 22)),
                ("highlighter", (4, 16)),
                ("underline", (2, 22)),
                (::ui::RECTANGLE_TOOL, (7, 7)),
                ("sticky-note", (4, 4)),
                ("qr-code", (3, 3)),
                ("signature", (4, 22)),
            ] {
                let (x, y) = hotspot;
                let tool = Pointer::Canvas(CanvasPointer::Glyph { icon, hotspot });
                assert!(x < 24 && y < 24);
                let svg = cursor_svg(icon).expect("cursor icon available");
                assert!(svg.contains(r#"viewBox="0 0 24 24""#));
                assert!(icons.insert(svg));

                let cursor = tool_cursor(tool, icon).expect("native cursor");
                let size = f64::from(::ui::TOOL_ICON_SIZE);
                assert_eq!(cursor.image().size(), NSSize::new(size, size));
                let scale = size / 24.;
                assert_eq!(cursor.hotSpot(), NSPoint::new(f64::from(x) * scale, f64::from(y) * scale));
            }
            for pointer in [CanvasPointer::Pan, CanvasPointer::Text] {
                assert!(hotspot(Pointer::Canvas(pointer)).is_none());
            }
        }
    }
}

#[cfg(target_os = "macos")]
pub use mac::{CanvasPointer, PaperCursor};

#[cfg(any(test, not(target_os = "macos")))]
mod portable;

#[cfg(not(target_os = "macos"))]
pub use portable::PaperCursor;
