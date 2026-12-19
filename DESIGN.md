# Skaf desktop editor

The Skaf workspace uses shadcn's quiet surfaces, compact controls and Solar Linear icons. The active document is the main focus.

## Home
Show PDF, Docs, Sheets and Slides as equal creation choices. Use small paper previews on wide windows and two rows of compact buttons on narrow windows. Put New, Open file and Combine files in the left rail on desktop and above the choices in smaller windows. Show actual recent files with matching format icons and colors. When history is empty, offer a file drop target.

Keep the New dialog, File menu, command search and startup choices in sync. Planned editors show a Coming soon dialog and leave open documents unchanged.

## Layout
Use a draggable tab strip, a single command bar, a page navigator to the left and a contextual tool panel to the right. Keep one consistent canvas between them. The zoom and page controls belong to the paper and stay together as panels collapse. At narrow widths the panels can be hidden. Switch to a grid of the actual pages to reorder them.

## Visual system
Use the platform sans with medium labels and semibold headings. Utility labels are 12 px, body text and commands 13–14 px, and panel titles 15 px. Use a 4 px spacing rhythm, 32 px compact targets, 6–8 px corners and one pixel boundaries. Reserve soft shadows for raised controls, paper, and overlays. Use [shadcn’s neutral theme](https://ui.shadcn.com/docs/theming) with light ink #0a0a0a, secondary text #737373 and borders #e5e5e5. Use the paper boat for the Skaf icon. In dark mode use #0a0a0a for the canvas, #171717 for raised surfaces, #262626 for the dialog footer and #e5e5e5 for primary actions. Preserve document colors.

Use the shared squircle contour for rounded UI surfaces, borders and focus rings. The corners should flow gradually into the straight edges. Inset nested corners by the spacing between surfaces. Keep document paper square and status dots circular.

Keep the native macOS title bar and window controls in sync with the selected Skaf theme at launch and on every theme change.

## Interaction
Tool selection changes what happens on the actual page. Highlight text by dragging, then see the new annotation in the review panel. Keep selection and page numbers synchronized through zoom, edits and tab changes. Provide focus indication, tooltips, and shortcuts. Prompt on unsaved changes and put errors next to the action.

Use the shared field wrapper to reserve 6 px on every side of an input. Keep focus and validation rings visible through panel transitions. Scroll results, descriptions and error messages independently of their fields.

## Dialogs
Use a 576 px card with a 16 px radius, 24 px body padding and a 20 px semibold title. When actions are present, place them in a full-width tinted footer with a top rule, 16 px vertical padding and 8 px between buttons. Place Cancel immediately before the primary action. Keep Discard at the left of the same row. Show the top-right close icon only when Cancel is absent. Keep focus inside the dialog and allow Escape to dismiss it.

## Motion
Use quick color changes for the selected tool, a short fade and rise for dialogs, and directional movement for the side panels. Dialogs open in 195 ms and close in 125 ms. Panel transitions use the final PDF raster so the renderer does not need to generate an image every frame. Use the system reduced-motion preference at launch.
