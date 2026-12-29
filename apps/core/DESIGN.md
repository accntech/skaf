# Skaf desktop editor

Keep the document central. Preserve document colors in both themes and keep document paper square.

## Home and workspace

Give PDF, Docs, Sheets and Slides equal weight. Use paper previews when there is room. When recent files are empty, offer a drop target. Keep the creation choices aligned across Home, the New dialog, the File menu, command search and startup settings. Planned editors show their availability without replacing an open document.

Keep the main editing toolbar compact and above the workspace. Start both side panels directly under it and put document tabs above the canvas between them. Use tab space for the file name and unsaved state. Keep zoom with the view controls. Use neutral fills for open panels and reserve the accent for active editing tools and selections. Show properties for the current task, with a visible way to reach the full tool catalog.

Keep the zoom and page controls with the paper when panels collapse. Switch to a grid of actual pages for reordering. Synchronize selection and page numbers through zoom, edits and tab changes. Show errors beside the action and prompt before discarding unsaved changes.

## Shared controls

Use the shared [palette](crates/ui/src/theme.rs), [surfaces](crates/ui/src/surface.rs), [fields](crates/ui/src/field.rs) and [dialog controls](crates/ui/src/dialog.rs). Use squircles for rounded controls and surfaces. Preserve focus and validation rings during panel transitions.

Put Discard at the left and Cancel immediately before the primary action. Show a close icon only when Cancel is absent. Keep focus inside the dialog and allow Escape to dismiss it. See the [PDF dialog footer](editors/pdf/src/dialogs/view.rs).

Use the shared [motion functions](crates/ui/src/motion.rs). Honor the system reduced-motion preference. Reuse the final raster during panel transitions so animation avoids rendering every frame.
