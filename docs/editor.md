# Skaf editor guide

Choose **Open file** on Home, drop a file into the window or select a recent document. On macOS, you can also use Finder’s **Open With** menu. Skaf opens PDFs directly and converts supported images and text files to PDF.

## Start a new file

Home and **File → New** offer **New PDF**, **New document**, **New sheet** and **New slide**. The **New** button, the plus button in the tab bar and ⌘N open the same four choices. Use the arrow keys and Return to select a type.

**New PDF** opens page setup. **New document** opens a blank document in Docs. Sheets and Slides show a **Coming soon** dialog. They leave your open files unchanged. You can also choose a startup action under **Settings → General → On launch**.

## Opening Office files

To filter the file picker, search **Find a tool** for **Open Word**, **Open Excel** or **Open PowerPoint**.

Word files open in Docs alongside PDF tabs. Install [LibreOffice](https://www.libreoffice.org/) for Excel and PowerPoint files. Those open as local PDF copies. **Combine files** converts Word documents locally with the same engine as **Export PDF**. It uses the installed Office converter for workbooks and presentations.

## Write and review Word documents

Choose **New document** or open a DOCX. Click on the page to type. Drag to select, double-click a word, or hold Shift while moving the caret. Use ⌘B, ⌘I or ⌘U for bold, italic or underline. Use ⌘Z to undo and ⇧⌘Z to redo. On Windows and Linux use Ctrl in place of ⌘.

Select text or place the caret, then hold **U** on the toolbar, right-click it or click its corner triangle to choose single, double, thick, dotted, dashed, dot-dash, dot-dot-dash or wavy underlining. Click **U** or press ⌘U to turn the last style you chose in that tab off or on.

Click **Aa** to choose a case for the selection or the word at the caret. The next click repeats that choice in the same tab. To choose another case, click the corner triangle, right-click **Aa**, or hold it and drag to an option. On narrow windows, use **More formatting → Change case**.

Hold **A**, right-click it, or click its corner triangle to choose a font color. A short click on **A** reuses the last color in this tab. On small windows, look under **More formatting → Font color**. Choose **More Colors** to enter a hex value, **Gradient** for a shaded fill, or **Automatic** to restore automatic text color. **High Contrast Only** dims and disables colors with too little contrast against the background at the caret.

Click the highlighter to apply yellow or the last highlight you chose in this tab. Hold it, right-click it, or click its corner triangle to choose from Word’s 16 highlight colors. Choose **No Color** to remove highlighting. **High Contrast Only** dims and disables highlights that make the text hard to read. On narrow windows, use **More formatting → Text highlight color**.

Place the caret in a paragraph or select several paragraphs. Click **Line and paragraph spacing** beside **Justify** or its bottom-right triangle. Choose a line spacing from 1.0 to 3.0, or open **Line Spacing Options** for a custom value. You can also hold the button and drag to a choice. On narrow windows, use **More formatting → Line spacing**.

In the same menu, choose **Add Space Before Paragraph** (12 pt) or **Add Space After Paragraph** (8 pt). If that side already has space, choose **Remove** to clear it.

Click **Paragraph shading** to apply light gray or **Paragraph borders** to toggle the bottom border. Each button remembers your last choice in that tab. To change it, click the corner triangle, right-click the button, or hold and drag to an option. The toolbar and Format panel share your choices. On narrow windows, use **More formatting**.

Shading covers the full paragraph even if you select only a few words. Choose **More Colors** for a custom hex color or **No Color** to clear the fill. Choose a border edge to toggle it, select a preset for multiple edges, or choose **No Border** to clear them.

- Use the left panel to switch pages. Use the bottom controls for page navigation, zoom and fit. The buttons at the ends of the toolbar toggle the panels.
- Open **Document tools** on the right to change fonts, styles and alignment, insert a table or picture, set up pages, add comments or review tracked changes. Press ⌘F to find text.
- In **Document tools → Link**, enter a **Label** and a web address in **Value (URL)**, then choose **Insert link**. Click the linked text to open it in your default browser. Right-click it to **Edit link…**, **Copy link** (the URL), or **Remove link** while keeping the text.
- In **Document tools → Table**, hover over the grid to preview the number of columns and rows, then click to insert. You can also use the arrow keys and press **Return**. Choose **Insert Table…** to enter exact dimensions.
- Click inside a cell to open **Table Format**. Pick a table style, toggle header or banded rows, change table borders, or use **AutoFit** to size columns. Cell shading and vertical alignment apply to the current cell or selected cells. Click outside the table to return to your previous panel.
- Choose **Draw Table** and drag a rectangle on the page. Draw a horizontal or vertical line across cells to split them. Press **Escape** to stop drawing.
- Click **Bullets**, **Numbering** or **Multilevel list** on the toolbar to toggle a list. Click the corner triangle or right-click a button to choose a format. On narrow windows, open **More formatting** and choose **Bullet Library**, **Numbering Library** or **Multilevel List**.
- Choose **None** to remove a list or choose a document list to continue its numbering. To create a format, choose **Define New** at the bottom of a gallery. Use `#` for a single number or `%1.%2.` for the first two levels of an outline. **Define New List Style** saves a named format with the document.
- In **Document tools → Notes**, choose **Insert footnote** or **Insert endnote** and type directly on the page. If text is selected, the marker goes after the selection. Click a marker or choose a note in the sidebar to edit it, then choose **Back to reference** to resume writing. **Note settings** controls placement and numbering.
- Choose **Document tools → Equation**, enter the expression and press **Return**. A new equation on a blank line follows the paragraph alignment.
- Click an equation and drag its three-dot handle to open space on any page. Hold near the top or bottom of the document view to scroll, or pause there to turn the page in single-page view. Drop at a text caret to put the equation back in a sentence. Press **Escape** to cancel. In tables, notes, content controls and documents with Track Changes on, the handle moves equations between text positions.
- Click a picture to open **Picture Format**. Click in the text to return to the previous sidebar.
  - **Properties** lets you replace the picture, lock its proportions, rotate or flip it, crop individual edges, position it, wrap text and add alt text. Enter dimensions in the displayed unit or include `cm`, `mm`, `in` or `pt`.
  - **Adjustments** lets you set brightness, contrast and transparency, apply color treatments, effects, styles and borders, remove a plain background or compress a picture. Use **Reset picture** to discard adjustments and cropping.
  - **Layers** lists drawing objects in document order. Shift-click floating objects to group them. Bring forward and send backward work on floating objects anchored in the same paragraph on the same side of the text.
- Drag a corner to resize proportionally, or hold **Shift** while dragging to change width and height independently. Drag the rotation handle above the picture, holding **Shift** to snap to 15° steps. You can also enter an exact angle in **Picture Format** or turn the picture 90° left or right. Drag the picture itself to move it. Inline pictures move with the text. Press **Escape** to cancel a drag.
- **Markup** shows or hides tracked edits without accepting them. Use **Next change** and **Accept** or **Reject** for a single edit. **Accept all** and **Reject all** apply to the whole document. Undo reverses the decision.
- To start a discussion, select text, type a comment in **Review** and choose **Add comment**. Use **Reply** and **Add reply** to keep a response with its original comment. **Resolve** marks a thread complete and **Reopen** makes it active again. Save the document to share the discussion with another author. In a live tab, comments and replies sync along with the document.
- **Check spelling and grammar** selects the next issue. Choose a suggestion to replace it, or run the check again to move on.
- For form letters, open a UTF-8 CSV file with column names under **Mail merge**. Place the caret and click a column name to insert a field. **Create letters** opens the results in a separate unsaved tab. The list stays in the current tab and must be reselected after reopening the template. Skaf sends no email.
- Use **Save** or **Save As** to write a Word document. Choose a new filename when prompted. Skaf checks for external changes before updating a file. **Export PDF** writes a separate PDF and leaves the Word document open.
- Some imported documents require a new copy because rewriting them may change features. Review the copy in Word before relying on its layout. Legacy DOC and DOT, RTF, ODT and OTT imports use DOCX for edited copies. Macro-enabled, signed, protected and Strict packages detected by Skaf only allow unchanged copies. Leaving the extension off a copy keeps the format suggested by the Save dialog. Password-encrypted files cannot be edited. PDF crash recovery does not cover Docs.

See the [compatibility results](word-processing-results.md) for tested examples and limitations.

### Edit a shared Word copy

1. In **Document tools → Live editing**, choose **Start copy…** and give the new folder a name ending in `.skaflive`. A separate tab opens. Your original stays in its own tab.
2. In another Skaf window, open a Docs tab, choose **Join…** and select that same folder. Use a trusted location where both editors can read and write. Anyone with read access can see the document.
3. Wait for **Syncing** to return to **Live** before closing. Skaf writes changes to `Working.docx` inside the folder. Use **Leave live editing** to continue privately, or **Save As** to save a separate document and disconnect.

Edit different paragraphs when working at the same time. If changes overlap or cannot be combined safely, syncing stops and your changes stay in the tab. Save them separately before rejoining. Receiving another editor’s version resets local undo history.

Live editing supports writable DOCX copies up to 32 MiB. Use a single filesystem with shared locks and atomic file replacement. Independently synced folders can lose concurrent edits. Skaf does not connect to Microsoft 365 coauthoring. To work in Word, finish syncing and open a separate copy.

## Create and read PDFs

- Choose **New PDF** to start with Letter, Long Bond, Legal, A5, A4 or A3 paper. Select portrait or landscape, enter 1–1,000 pages and choose **Create PDF**. To use the current page defaults, press ⌘N and then Return twice. Name the file when you save it.
- To jump to a page, click the page number in the bottom toolbar, type a number and press **Return**. Press **Escape** or click away to cancel. You can also use thumbnails, bookmarks, arrow keys or the scroll wheel in fit mode. The two controls after the zoom percentage fit the page or its width.
- Choose **View → Focus Mode** to read continuously in your selected theme. **View → Toggle Dark Mode** switches to a fixed light or dark theme. Choose **View → Use System Theme** to follow the operating system again. The edges fade where more pages follow or precede the current view. Drag the grip on the floating toolbar to move it. When it fades out, move the pointer to the bottom edge or back to its last position. Press **Escape** to restore your previous page layout. If the window is in full screen, it also returns to windowed mode.

## Edit text, images and drawings

- Open **Canvas alignment** with the magnet in the page toolbar. **Show Grid** and **Snap to Grid** work independently, and grid spacing is measured in PDF points. **Snap to Page** aligns dragged objects to the page edges and centerlines. These settings are saved in your app preferences.
- Choose **Edit PDF** to update existing lines, add an image, watermark a document, number the pages or flatten form fields and comments. Choose **Attachments** to attach a file or save a copy of an embedded file. Choose **Fill & sign** to see fields. Click on a page with the text or note tool to set the insertion point.
- Choose **Add image** to insert a picture. Click the page to place it or drag to set its size. To adjust existing artwork, choose **Move or resize artwork** in **Edit PDF**.
- Press **Q** or choose **All tools → QR code**. Click the page and enter text or a URL. To change the data later, click the code with **QR code** active. Codes created this way stay editable when you save and reopen the PDF. Drag the preview to move it or a round corner handle to resize it. Press **Return** or click away to save the code, **Shift+Return** for a new line, or **Escape** to cancel. Save as PDF or use **File → Save As** to export a photo with its code. Use the download button to save just the QR code as a PNG. You can also find **QR code** from Home with ⌘K.
- Press **T** and select text to show its box. Drag the border to move it, a side handle to resize it, or the circular arrow to rotate it. Corners keep the box proportions. Hold **Shift** to resize a corner freely, constrain movement to one axis, or rotate in 15° steps. Adjusting the width reflows text at its current font size. Choose **Apply** to keep the change or press **Escape** to cancel.
- Press **P** to draw, then **V** and click the stroke. Drag a round handle to resize the drawing or the circular arrow to rotate it. Corners keep the proportions unless you hold **Shift**. Resizing preserves the stroke width.
- For text, images and artwork, select the object in **Edit PDF** and use the padlock in the panel header. Apply any pending changes first. Select a locked object and choose **Unlock** to edit it again. Save to keep the lock. Skaf stores these page-content locks by object type and position, so two objects of the same type with identical bounds share the lock. Other PDF editors can ignore these locks.

## Annotate and sign

- Select text on the page and copy it. Drag with Highlight or Underline to annotate text. Hold or right-click **Underline** to choose a line pattern. You can also click its corner triangle or use **Style** in the tool panel. Set **Stroke width** from 0.5 to 24 pt. To change an existing underline, edit it in **Comments**. Draw and sign with the pointer. The signature tool creates an ink annotation, without a digital certificate.
- Press **N** and click the page to write a sticky note. To attach a comment to text, select the passage and choose **Comment on selection**. Press **Return** or click away to save the comment, **Shift+Return** for a new line, or **Escape** to cancel.
- With **Select** (V), double-click a note or highlighted passage to edit its comment on the page. You can also choose **Edit comment** from the **…** menu in **Comments**. Editing a comment leaves the PDF text unchanged.
- Click a row in **Comments** to bring the mark into view and show its selection while keeping the list open. Replies select their original mark. A lock above a note means its handles are read-only.
- To lock or unlock a comment, use its **…** menu or select it and click the padlock in the panel header. Select highlights and underlines from **Comments**. You can also click notes, drawings, rectangles and drawn signatures directly on the page with **Select**. Locking prevents moving, resizing, formatting and deleting a mark. You can still reply.
- Press **V** and select a Skaf sticky note to use the same resize and rotation handles. **Background** fills the inside of the symbol. Older notes with a colored tile appear with the new fill when opened. Move, resize, rotate or recolor the note and save to update its appearance in other PDF viewers.

## Create and fill forms

- Open **All tools → Form Studio** and choose **Detect fields on page**. Review text fields, checkboxes, character boxes, radio groups and digital signatures. Signature detection needs readable text or OCR on scans. Select a suggestion on the page or in the list to inspect it. Choose the pencil beside a suggestion to edit its name and type together. **Apply** updates the suggestion. **Add fields** writes the included fields to the PDF. Uncheck fields to skip them. On narrow windows, choosing a suggestion hides the panel so you can see it on the page. Choose **Back to review** to return. **Escape** preserves the review until you cancel, apply or change the PDF. Adding the selected fields takes one undo step.
- To add a field manually, choose a type, then click for the default size, drag to draw or press **Return** to place it at the page center. Select a field to replace the creation tools with its properties. Use the dropdown to switch fields on the page. On narrow windows, choose **Properties** to reopen the panel after placement. Edit the name, position and size inline. **Enter** applies the edit and **Escape** restores the previous value. On the page, drag handles to resize or use arrow keys to move a field by 1 point, or 10 with **Shift**. Use the back arrow or press **Escape** to return to the creation tools.
- Select a radio button and choose **Add option to group** for mutually exclusive answers. Edit the group name and requirement together, or change an individual option’s value. Switch to **Fill & sign** to try the form. Save normally to keep fields interactive.

## Organize and split pages

- In **Organize pages**, Shift-click to select a range, Command-click to toggle individual pages, and drag to reorder. Double-click a page to read it.
- In **Organize pages → Split**, choose number of pages, file size, top-level bookmarks, or page dividers. Select dividers between thumbnails to set custom split points. Use **Output options** or **Continue** to choose the destination and filename pattern.

## Save and export

- Choose **File → Save As** (⇧⌘S) to save the full document as a PDF or export pages as PNG, JPEG or TIFF. Saving a PDF updates the open tab to the new file. Saving images leaves the PDF and its unsaved changes open. If copying is restricted, Save As offers only PDF.
- Choose **File → Export → Pages as Images** to save one PNG, JPEG or TIFF per page. Select the current page, all pages or a custom range such as `1, 3-5`. Check the pixel dimensions and use **Rename** to adjust the filenames. Choose **Export** and confirm the folder with **Export here**. For a single TXT file containing selectable text, use **File → Export → Plain Text**.

## Settings and privacy

- Open **Skaf → Settings…** (⌘, on macOS or Ctrl+, elsewhere). Valid changes save automatically. Incomplete entries keep their previous value. **Reset section** asks for confirmation and restores only the selected section.
- **General** controls startup, new document size and workspace panels. **Reading** sets the initial layout and zoom, optional reading history and the canvas color. **Editing** manages comment authorship, markup styles and alignment.
- **System** is the default and follows your device’s appearance. Click the theme button in the title bar to cycle through **System → Light → Dark → System**, or choose a mode in **Settings → Appearance**. In Settings, you can customize the accent, background, foreground and contrast separately for Light and Dark. Enter a hex color such as `#0285FF` to preview it. Use the buttons on each theme to import from the clipboard, copy a Skaf theme or reset it. PDF page colors are unchanged.
- **Saving** sets export defaults and optional crash recovery. Recovery is off by default. When enabled, it periodically writes separate copies of unsaved PDFs. After a crash, use **Saving → Show folder**, open the recovery PDF and save it to your chosen location.
- **Privacy** controls local history, export folder history and printer presets. Turning off recent files clears saved file paths, reading positions and the list of tabs to restore. **Accessibility** includes contrast, reduced motion and keyboard shortcuts.
- Find the app version in **Settings → About**. On macOS, **Skaf → About Skaf** opens that page directly.
- The editor disables embedded PDF JavaScript. It stores recent file paths and the theme under the operating system's per-user configuration directory in `skaf/preferences.json`.

## Keyboard shortcuts on macOS

| Shortcut on macOS | Action |
| --- | --- |
| ⌘O / ⌘N | Open a file / choose a new file type |
| ⌘S / ⇧⌘S | Save / save as |
| ⌘F / ⌘K | Find text / search commands with ↑, ↓ and Return |
| ⌘Z / ⇧⌘Z | Undo / redo |
| ⌘+ / ⌘− / ⌘0 | Zoom in / out / fit |
| ⇧⌘O | Switch between page grid and reader |
| ⇧⌘F | Toggle Focus Mode |
| V / H / T | Select / pan / insert text |
| M / U / P / R | Highlight / underline / draw / rectangle |
| N / Q / S | Sticky note / QR code / drawn signature |
| Caps Lock | Toggle a precision crosshair for markup tools on macOS |

On macOS, the pointer over the page shows the active markup tool. For Underline, drag from the tip of the pen beside the dashed line. For other tools, use the pencil tip, marker nib, start of the signature line, or top-left corner of the rectangle or note to place a mark. Turn Caps Lock off to return to the tool pointer.

The toolbar, panels and dialogs use short native motion effects. Skaf reads the macOS Reduce Motion preference when it starts. Press Escape to dismiss a dialog and Tab or Shift+Tab to cycle through its controls.
