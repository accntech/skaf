//! Maps app and GPUI Component icon paths to Solar artwork or local SVGs.

use gpui::{AssetSource, Result, SharedString};
use rust_embed::RustEmbed;
use std::borrow::Cow;

pub const RECTANGLE_TOOL: &str = "rectangle-tool";

#[derive(RustEmbed)]
#[folder = "../../assets/solar"]
pub struct SolarIcons;

impl AssetSource for SolarIcons {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(ICON_PATHS
            .binary_search_by_key(&path, |&(key, _)| key)
            .ok()
            .and_then(|index| Self::get(ICON_PATHS[index].1))
            .map(|asset| asset.data))
    }

    fn list(&self, prefix: &str) -> Result<Vec<SharedString>> {
        Ok(ICON_PATHS
            .iter()
            .filter(|(path, _)| path.starts_with(prefix))
            .map(|&(path, _)| path.into())
            .collect())
    }
}

// Sorted by request path. GPUI Component uses these same paths for its own controls.
const ICON_PATHS: &[(&str, &str)] = &[
    ("icons/accessibility.svg", "accessibility-linear.svg"),
    ("icons/actual-size.svg", "actual-size-linear.svg"),
    ("icons/align-bottom.svg", "align-bottom-linear.svg"),
    ("icons/align-top.svg", "align-top-linear.svg"),
    (
        "icons/align-vertical-center.svg",
        "align-vertical-center-linear.svg",
    ),
    ("icons/anchor.svg", "anchor-linear.svg"),
    ("icons/arrow-down.svg", "arrow-down-linear.svg"),
    ("icons/arrow-left.svg", "arrow-left-linear.svg"),
    ("icons/arrow-right.svg", "arrow-right-linear.svg"),
    ("icons/arrow-up.svg", "arrow-up-linear.svg"),
    ("icons/asterisk.svg", "asterisk-linear.svg"),
    ("icons/autofill.svg", "autofill-linear.svg"),
    ("icons/ban.svg", "forbidden-circle-linear.svg"),
    ("icons/bold.svg", "text-bold-linear.svg"),
    ("icons/book-open.svg", "book-linear.svg"),
    ("icons/bookmark-plus.svg", "bookmark-square-linear.svg"),
    ("icons/bookmark.svg", "bookmark-linear.svg"),
    ("icons/border-all.svg", "border-all-linear.svg"),
    ("icons/border-bottom.svg", "border-bottom-linear.svg"),
    ("icons/border-left.svg", "border-left-linear.svg"),
    ("icons/border-none.svg", "border-none-linear.svg"),
    ("icons/border-right.svg", "border-right-linear.svg"),
    ("icons/border-top.svg", "border-top-linear.svg"),
    ("icons/calendar-days.svg", "calendar-date-linear.svg"),
    ("icons/calendar.svg", "calendar-linear.svg"),
    ("icons/case-sensitive.svg", "text-format-linear.svg"),
    ("icons/change-case.svg", "change-case-linear.svg"),
    ("icons/chart-column.svg", "chart-linear.svg"),
    ("icons/check.svg", "check-linear.svg"),
    ("icons/chevron-down.svg", "alt-arrow-down-linear.svg"),
    ("icons/chevron-left.svg", "alt-arrow-left-linear.svg"),
    ("icons/chevron-right.svg", "alt-arrow-right-linear.svg"),
    ("icons/chevron-up.svg", "alt-arrow-up-linear.svg"),
    ("icons/chevrons-up-down.svg", "chevrons-up-down-linear.svg"),
    ("icons/circle-check.svg", "check-circle-linear.svg"),
    ("icons/circle-dot.svg", "circle-dot-linear.svg"),
    (
        "icons/circle-question-mark.svg",
        "question-circle-linear.svg",
    ),
    ("icons/circle-x.svg", "close-circle-linear.svg"),
    ("icons/circle.svg", "circle-linear.svg"),
    ("icons/clear-formatting.svg", "clear-formatting-linear.svg"),
    ("icons/clipboard-list.svg", "clipboard-list-linear.svg"),
    ("icons/clipboard.svg", "clipboard-linear.svg"),
    ("icons/close.svg", "close-linear.svg"),
    ("icons/columns-3.svg", "columns-3-linear.svg"),
    ("icons/combine.svg", "documents-linear.svg"),
    ("icons/command.svg", "command-linear.svg"),
    ("icons/compress-pdf.svg", "compress-pdf-linear.svg"),
    (
        "icons/continuous-scroll.svg",
        "continuous-scroll-linear.svg",
    ),
    ("icons/copy-plus.svg", "copy-plus-linear.svg"),
    ("icons/copy.svg", "copy-linear.svg"),
    ("icons/corner-down-right.svg", "undo-right-linear.svg"),
    ("icons/crop.svg", "crop-linear.svg"),
    ("icons/database.svg", "database-linear.svg"),
    ("icons/delete.svg", "backspace-linear.svg"),
    ("icons/download.svg", "download-linear.svg"),
    ("icons/drag-handle.svg", "grip-vertical-linear.svg"),
    ("icons/drop-cap.svg", "drop-cap-linear.svg"),
    ("icons/ellipsis.svg", "menu-dots-linear.svg"),
    ("icons/equation.svg", "equation-linear.svg"),
    ("icons/eraser.svg", "eraser-linear.svg"),
    ("icons/expand.svg", "full-screen-linear.svg"),
    ("icons/external-link.svg", "arrow-to-top-right-linear.svg"),
    ("icons/eye-off.svg", "eye-closed-linear.svg"),
    ("icons/eye.svg", "eye-linear.svg"),
    ("icons/eyedropper.svg", "pipette-linear.svg"),
    ("icons/file-image.svg", "file-image-linear.svg"),
    ("icons/file-input.svg", "file-left-linear.svg"),
    ("icons/file-lock.svg", "file-lock-linear.svg"),
    ("icons/file-output.svg", "file-send-linear.svg"),
    ("icons/file-pen-line.svg", "file-pen-linear.svg"),
    ("icons/file-plus.svg", "file-plus-linear.svg"),
    ("icons/file-text.svg", "file-text-linear.svg"),
    ("icons/file.svg", "file-linear.svg"),
    ("icons/files.svg", "file-stack-linear.svg"),
    ("icons/fit-page.svg", "fit-page-linear.svg"),
    ("icons/flip-horizontal.svg", "flip-horizontal-linear.svg"),
    ("icons/flip-vertical.svg", "flip-vertical-linear.svg"),
    ("icons/focus.svg", "focus-linear.svg"),
    ("icons/folder-open.svg", "folder-open-linear.svg"),
    ("icons/font-color-glyph.svg", "font-color-glyph-linear.svg"),
    ("icons/font-color.svg", "font-color-linear.svg"),
    ("icons/font-decrease.svg", "font-decrease-linear.svg"),
    ("icons/font-increase.svg", "font-increase-linear.svg"),
    ("icons/font-size.svg", "font-size-linear.svg"),
    ("icons/funnel-advanced.svg", "funnel-advanced-linear.svg"),
    ("icons/funnel-clear.svg", "funnel-clear-linear.svg"),
    ("icons/funnel-reapply.svg", "funnel-reapply-linear.svg"),
    ("icons/funnel.svg", "funnel-linear.svg"),
    ("icons/grid-2x2.svg", "widget-linear.svg"),
    ("icons/grid-3x3.svg", "grid-3x3-linear.svg"),
    ("icons/grip-vertical.svg", "grip-vertical-linear.svg"),
    ("icons/group.svg", "layers-linear.svg"),
    ("icons/hand.svg", "hand-linear.svg"),
    ("icons/highlighter.svg", "highlighter-linear.svg"),
    ("icons/home.svg", "home-linear.svg"),
    ("icons/house.svg", "home-linear.svg"),
    ("icons/image-plus.svg", "gallery-plus-linear.svg"),
    ("icons/image.svg", "gallery-linear.svg"),
    ("icons/inbox.svg", "inbox-in-linear.svg"),
    (
        "icons/indent-decrease.svg",
        "list-indent-decrease-linear.svg",
    ),
    (
        "icons/indent-increase.svg",
        "list-indent-increase-linear.svg",
    ),
    ("icons/info.svg", "info-circle-linear.svg"),
    ("icons/inspector.svg", "panel-right-linear.svg"),
    ("icons/italic.svg", "text-italic-linear.svg"),
    ("icons/layers-2.svg", "layers-minimalistic-linear.svg"),
    ("icons/layers.svg", "layers-linear.svg"),
    ("icons/layout-grid.svg", "widget-linear.svg"),
    ("icons/lightning.svg", "lightning-linear.svg"),
    ("icons/line-spacing.svg", "paragraph-spacing-linear.svg"),
    ("icons/link-2.svg", "link-minimalistic-2-linear.svg"),
    ("icons/link-broken.svg", "unlink-linear.svg"),
    ("icons/list-checks.svg", "list-check-linear.svg"),
    ("icons/list-filter.svg", "filters-linear.svg"),
    ("icons/list-multilevel.svg", "list-multilevel-linear.svg"),
    ("icons/list-ordered.svg", "list-ordered-linear.svg"),
    ("icons/list.svg", "list-unordered-linear.svg"),
    ("icons/loader.svg", "loader-linear.svg"),
    ("icons/lock-keyhole.svg", "lock-keyhole-linear.svg"),
    ("icons/lock-open.svg", "lock-unlocked-linear.svg"),
    ("icons/lock.svg", "lock-linear.svg"),
    ("icons/magnet.svg", "magnet-linear.svg"),
    ("icons/maximize-2.svg", "maximize-linear.svg"),
    ("icons/maximize.svg", "full-screen-linear.svg"),
    ("icons/merge.svg", "table-cells-merge-linear.svg"),
    (
        "icons/message-square-text.svg",
        "chat-square-line-linear.svg",
    ),
    ("icons/message-square.svg", "chat-square-linear.svg"),
    ("icons/mic.svg", "microphone-linear.svg"),
    ("icons/minimize-2.svg", "quit-full-screen-linear.svg"),
    ("icons/minimize.svg", "quit-full-screen-linear.svg"),
    ("icons/minus.svg", "minus-linear.svg"),
    ("icons/monitor-pen.svg", "monitor-pen-linear.svg"),
    ("icons/monitor.svg", "monitor-linear.svg"),
    ("icons/moon.svg", "moon-linear.svg"),
    ("icons/mouse-pointer-2.svg", "cursor-linear.svg"),
    ("icons/move-down.svg", "arrow-down-linear.svg"),
    ("icons/move-horizontal.svg", "move-horizontal-linear.svg"),
    ("icons/move-up.svg", "arrow-up-linear.svg"),
    ("icons/move.svg", "move-linear.svg"),
    (
        "icons/object-align-center.svg",
        "align-horizontal-center-linear.svg",
    ),
    ("icons/object-align-left.svg", "align-left-linear.svg"),
    ("icons/object-align-right.svg", "align-right-linear.svg"),
    ("icons/outline-group.svg", "outline-group-linear.svg"),
    ("icons/outline-hide-detail.svg", "outline-hide-detail-linear.svg"),
    ("icons/outline-show-detail.svg", "outline-show-detail-linear.svg"),
    ("icons/outline-subtotal.svg", "outline-subtotal-linear.svg"),
    ("icons/outline-ungroup.svg", "outline-ungroup-linear.svg"),
    ("icons/page-borders.svg", "page-borders-linear.svg"),
    ("icons/paint-brush.svg", "paint-brush-linear.svg"),
    ("icons/palette.svg", "palette-linear.svg"),
    (
        "icons/panel-bottom-open.svg",
        "panel-bottom-open-linear.svg",
    ),
    ("icons/panel-bottom.svg", "panel-bottom-linear.svg"),
    ("icons/panel-left-close.svg", "panel-left-close-linear.svg"),
    ("icons/panel-left-open.svg", "panel-left-open-linear.svg"),
    ("icons/panel-left.svg", "panel-left-linear.svg"),
    (
        "icons/panel-right-close.svg",
        "panel-right-close-linear.svg",
    ),
    ("icons/panel-right-open.svg", "panel-right-open-linear.svg"),
    ("icons/panel-right.svg", "panel-right-linear.svg"),
    ("icons/paperclip.svg", "paperclip-linear.svg"),
    (
        "icons/paragraph-borders.svg",
        "paragraph-borders-linear.svg",
    ),
    ("icons/paragraph-shading.svg", "paint-bucket-linear.svg"),
    ("icons/pen.svg", "pen-linear.svg"),
    ("icons/pencil.svg", "pen-linear.svg"),
    ("icons/percent.svg", "percent-linear.svg"),
    ("icons/phone.svg", "phone-linear.svg"),
    (
        "icons/picture-rotate-left.svg",
        "picture-rotate-left-linear.svg",
    ),
    (
        "icons/picture-rotate-right.svg",
        "picture-rotate-right-linear.svg",
    ),
    ("icons/pilcrow.svg", "paragraph-linear.svg"),
    ("icons/pin-off.svg", "pin-off-linear.svg"),
    ("icons/pin.svg", "pin-linear.svg"),
    ("icons/plus.svg", "add-linear.svg"),
    (
        "icons/position-bottom-center.svg",
        "position-bottom-center-linear.svg",
    ),
    (
        "icons/position-bottom-left.svg",
        "position-bottom-left-linear.svg",
    ),
    (
        "icons/position-bottom-right.svg",
        "position-bottom-right-linear.svg",
    ),
    (
        "icons/position-middle-center.svg",
        "position-middle-center-linear.svg",
    ),
    (
        "icons/position-middle-left.svg",
        "position-middle-left-linear.svg",
    ),
    (
        "icons/position-middle-right.svg",
        "position-middle-right-linear.svg",
    ),
    (
        "icons/position-top-center.svg",
        "position-top-center-linear.svg",
    ),
    (
        "icons/position-top-left.svg",
        "position-top-left-linear.svg",
    ),
    (
        "icons/position-top-right.svg",
        "position-top-right-linear.svg",
    ),
    ("icons/position.svg", "position-linear.svg"),
    ("icons/printer.svg", "printer-linear.svg"),
    ("icons/qr-code.svg", "qr-code-linear.svg"),
    ("icons/radio.svg", "record-circle-linear.svg"),
    ("icons/rectangle-horizontal.svg", "rectangle-linear.svg"),
    ("icons/rectangle-tool.svg", "selection-linear.svg"),
    (
        "icons/rectangle-vertical.svg",
        "rectangle-vertical-linear.svg",
    ),
    ("icons/redo-2.svg", "undo-right-linear.svg"),
    ("icons/redo.svg", "undo-right-linear.svg"),
    ("icons/refresh-cw.svg", "refresh-linear.svg"),
    ("icons/replace.svg", "transfer-horizontal-linear.svg"),
    ("icons/reply.svg", "undo-left-linear.svg"),
    ("icons/reset.svg", "rotate-anticlockwise-linear.svg"),
    ("icons/restart.svg", "restart-linear.svg"),
    ("icons/rotate-ccw.svg", "picture-rotate-left-linear.svg"),
    ("icons/rotate-cw.svg", "picture-rotate-right-linear.svg"),
    ("icons/rotate-handle.svg", "restart-linear.svg"),
    ("icons/save-all.svg", "file-download-linear.svg"),
    ("icons/save.svg", "diskette-linear.svg"),
    ("icons/scale.svg", "ruler-linear.svg"),
    ("icons/scan-line.svg", "scanner-linear.svg"),
    ("icons/scan.svg", "full-screen-square-linear.svg"),
    ("icons/scissors.svg", "scissors-linear.svg"),
    ("icons/search.svg", "magnifier-linear.svg"),
    ("icons/settings-2.svg", "tuning-2-linear.svg"),
    ("icons/settings.svg", "settings-linear.svg"),
    ("icons/sheet-border-all.svg", "sheet-border-all-linear.svg"),
    (
        "icons/sheet-border-bottom-double.svg",
        "sheet-border-bottom-double-linear.svg",
    ),
    (
        "icons/sheet-border-bottom-thick.svg",
        "sheet-border-bottom-thick-linear.svg",
    ),
    (
        "icons/sheet-border-bottom.svg",
        "sheet-border-bottom-linear.svg",
    ),
    (
        "icons/sheet-border-color.svg",
        "sheet-border-color-linear.svg",
    ),
    (
        "icons/sheet-border-draw-grid.svg",
        "sheet-border-draw-grid-linear.svg",
    ),
    (
        "icons/sheet-border-draw.svg",
        "sheet-border-draw-linear.svg",
    ),
    (
        "icons/sheet-border-left.svg",
        "sheet-border-left-linear.svg",
    ),
    (
        "icons/sheet-border-none.svg",
        "sheet-border-none-linear.svg",
    ),
    (
        "icons/sheet-border-outside.svg",
        "sheet-border-outside-linear.svg",
    ),
    (
        "icons/sheet-border-right.svg",
        "sheet-border-right-linear.svg",
    ),
    (
        "icons/sheet-border-style.svg",
        "sheet-border-style-linear.svg",
    ),
    (
        "icons/sheet-border-thick-box.svg",
        "sheet-border-thick-box-linear.svg",
    ),
    (
        "icons/sheet-border-top-bottom.svg",
        "sheet-border-top-bottom-linear.svg",
    ),
    (
        "icons/sheet-border-top-double-bottom.svg",
        "sheet-border-top-double-bottom-linear.svg",
    ),
    (
        "icons/sheet-border-top-thick-bottom.svg",
        "sheet-border-top-thick-bottom-linear.svg",
    ),
    ("icons/sheet-border-top.svg", "sheet-border-top-linear.svg"),
    (
        "icons/sheet-cell-alignment.svg",
        "sheet-cell-alignment-linear.svg",
    ),
    (
        "icons/sheet-center-across-selection.svg",
        "sheet-center-across-selection-linear.svg",
    ),
    (
        "icons/sheet-indent-decrease.svg",
        "sheet-indent-decrease-linear.svg",
    ),
    (
        "icons/sheet-indent-increase.svg",
        "sheet-indent-increase-linear.svg",
    ),
    ("icons/sheet-merge-across.svg", "sheet-merge-across-linear.svg"),
    ("icons/sheet-merge-cells.svg", "sheet-merge-cells-linear.svg"),
    ("icons/sheet-merge-center.svg", "sheet-merge-center-linear.svg"),
    ("icons/sheet-unmerge-cells.svg", "sheet-unmerge-cells-linear.svg"),
    ("icons/sheet-wrap-text.svg", "sheet-wrap-text-linear.svg"),
    ("icons/sheet.svg", "sheet-linear.svg"),
    ("icons/shield.svg", "shield-linear.svg"),
    ("icons/shrink.svg", "quit-full-screen-linear.svg"),
    ("icons/signature.svg", "pen-2-linear.svg"),
    ("icons/sliders-horizontal.svg", "tuning-2-linear.svg"),
    (
        "icons/sort-ascending.svg",
        "sort-from-bottom-to-top-linear.svg",
    ),
    (
        "icons/sort-descending.svg",
        "sort-from-top-to-bottom-linear.svg",
    ),
    ("icons/spline.svg", "pen-tool-linear.svg"),
    ("icons/square-check.svg", "check-square-linear.svg"),
    ("icons/square-mouse-pointer.svg", "cursor-square-linear.svg"),
    ("icons/square.svg", "stop-linear.svg"),
    ("icons/stamp.svg", "verified-check-linear.svg"),
    ("icons/star-fill.svg", "star-bold.svg"),
    ("icons/star.svg", "star-linear.svg"),
    ("icons/sticky-note.svg", "document-linear.svg"),
    ("icons/strikethrough.svg", "text-cross-linear.svg"),
    ("icons/stroke-style.svg", "stroke-style-linear.svg"),
    ("icons/subscript.svg", "subscript-linear.svg"),
    ("icons/sum.svg", "sum-linear.svg"),
    ("icons/sun.svg", "sun-linear.svg"),
    ("icons/superscript.svg", "superscript-linear.svg"),
    (
        "icons/table-minimalistic.svg",
        "table-minimalistic-linear.svg",
    ),
    ("icons/table.svg", "table-linear.svg"),
    ("icons/tablet.svg", "tablet-linear.svg"),
    (
        "icons/text-align-center.svg",
        "text-align-center-linear.svg",
    ),
    ("icons/text-align-end.svg", "text-align-right-linear.svg"),
    (
        "icons/text-align-justify.svg",
        "text-align-justify-linear.svg",
    ),
    ("icons/text-align-start.svg", "text-align-left-linear.svg"),
    (
        "icons/text-angle-clockwise.svg",
        "text-angle-clockwise-linear.svg",
    ),
    ("icons/text-cursor-input.svg", "text-field-focus-linear.svg"),
    ("icons/text-horizontal.svg", "text-horizontal-linear.svg"),
    ("icons/text-orientation.svg", "text-orientation-linear.svg"),
    ("icons/text-rotate-down.svg", "text-rotate-down-linear.svg"),
    ("icons/text-rotate-up.svg", "text-rotate-up-linear.svg"),
    ("icons/text-vertical.svg", "text-vertical-linear.svg"),
    ("icons/trash.svg", "trash-bin-trash-linear.svg"),
    ("icons/triangle-alert.svg", "danger-triangle-linear.svg"),
    ("icons/type.svg", "text-format-linear.svg"),
    ("icons/underline.svg", "text-underline-linear.svg"),
    ("icons/undo-2.svg", "undo-left-linear.svg"),
    ("icons/undo.svg", "undo-left-linear.svg"),
    ("icons/user-round.svg", "user-rounded-linear.svg"),
    ("icons/user.svg", "user-linear.svg"),
    ("icons/whole-word.svg", "text-selection-linear.svg"),
    ("icons/window-close.svg", "close-linear.svg"),
    ("icons/window-maximize.svg", "stop-linear.svg"),
    ("icons/window-minimize.svg", "minus-linear.svg"),
    ("icons/window-restore.svg", "copy-linear.svg"),
    ("icons/wrap-behind.svg", "wrap-behind-linear.svg"),
    ("icons/wrap-front.svg", "wrap-front-linear.svg"),
    ("icons/wrap-inline.svg", "wrap-inline-linear.svg"),
    ("icons/wrap-square.svg", "wrap-square-linear.svg"),
    ("icons/wrap-through.svg", "wrap-through-linear.svg"),
    ("icons/wrap-tight.svg", "wrap-tight-linear.svg"),
    ("icons/wrap-top-bottom.svg", "wrap-top-bottom-linear.svg"),
    ("icons/wrench.svg", "wrench-linear.svg"),
    ("icons/x.svg", "close-linear.svg"),
    ("icons/zoom-in.svg", "magnifier-zoom-in-linear.svg"),
    ("icons/zoom-out.svg", "magnifier-zoom-out-linear.svg"),
];

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{SvgRenderer, TestAppContext};
    use std::{
        collections::{HashMap, HashSet},
        sync::Arc,
    };

    #[gpui::test]
    fn every_icon_path_resolves_and_renders(cx: &mut TestAppContext) {
        assert!(ICON_PATHS.windows(2).all(|pair| pair[0].0 < pair[1].0));
        let renderer = SvgRenderer::new(Arc::new(SolarIcons), Arc::clone(cx.text_system()));
        let mut rendered = HashSet::new();
        let mut pixels = HashMap::new();
        for &(path, asset) in ICON_PATHS {
            let svg = SolarIcons
                .load(path)
                .unwrap()
                .unwrap_or_else(|| panic!("missing {path}"));
            if !rendered.insert(asset) {
                continue;
            }
            let image = renderer
                .render_single_frame(&svg, 1.)
                .unwrap_or_else(|error| panic!("{path}: {error}"));
            let bytes = image.as_bytes(0).unwrap();
            assert!(
                bytes.as_chunks::<4>().0.iter().any(|pixel| pixel[3] != 0),
                "{path}"
            );
            if let Some(other) = pixels.insert((image.size(0), bytes.to_vec()), asset) {
                panic!("{asset} and {other} render identically. Use one SVG for both.");
            }
        }
    }
}
