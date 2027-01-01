# Skaf editor guide

Choose **Open file** on Home, drop a file into the window or select a recent document. On macOS, you can also use Finder’s **Open With** menu. Skaf opens PDFs directly and converts supported images and text files to PDF.

## Start a new file

Home and **File → New** offer **New PDF**, **New document**, **New sheet** and **New slide**. The **New** button, the plus button in the tab bar and ⌘N open the same four choices. Use the arrow keys and Return to select a type.

**New PDF** opens page setup. **New document** opens a blank Word document, **New sheet** opens a blank workbook, and **New slide** opens a title slide. Each opens in a tab in the main window. You can also choose a startup action under **Settings → General → On launch**.

## Opening Office files

To filter the file picker, search **Find a tool** for **Open Word**, **Open Excel** or **Open PowerPoint**.

Word files, XLSX and XLSM workbooks, and PPTX presentations open alongside PDF tabs in the main window. Install [LibreOffice](https://www.libreoffice.org/) to open older Excel and PowerPoint formats as local PDF copies. **Combine files** converts Word documents locally with the same engine as **Export PDF**. It uses the installed Office converter for workbooks and presentations.

## Edit a workbook or presentation

In Sheets, select a cell or enter a cell address, range such as `A1:B2`, or defined name in the box above the grid. Use **Cell type** to choose Text, Number, or Boolean. Type a value or a formula starting with `=` in the formula bar. Press Return to apply the edit and move down, or click the checkmark to apply it and stay on the cell. Press Escape to cancel.

Use **ƒx** to open the Function Library, then **Insert Function** to start a formula. Skaf updates supported formulas when their inputs change. **Last saved value** identifies a result read from the workbook. Use **Formula Audit** to find cells that need recalculation. Click a cell’s red corner or choose **Show Comment** from its context menu to read its comment. **More sheet commands → Clear Contents** clears the selected cells.

While entering a formula, click a cell or drag over a range where a reference belongs. You can switch worksheet tabs to pick a reference on another sheet in the same workbook. Use the fill handle or **Fill → Fill Down** or **Fill Right** to copy a formula. Relative references move with the copy, and components marked with `$` stay fixed.

Press **F6** to move between the grid and **All tools**. In the grid, Tab and Shift+Tab move between cells, **F2** edits the active cell, and **Alt+Enter** opens its editor. Use **Ctrl+D** or **Ctrl+R** to fill down or right. On macOS, **⌘D** and **⌘R** also work in the grid. Use the **All worksheets** button beside the worksheet tabs to pick a sheet by name.

In Slides, select a thumbnail to open the slide. Open the thumbnail’s **Slide actions** menu to duplicate, move, hide or delete it. Drag a thumbnail to reorder slides. Use **New Slide** or **All tools → Layout** to choose from the presentation’s layouts. A new slide starts empty and inherits its layout.

Double-click text on the canvas to edit its first editable paragraph. Press Return to apply the edit or Escape to cancel it. Use **All tools → Slide text** to edit other paragraphs. Select an object on the canvas or under **Layers**. Drag an editable object to move it, drag a selection handle to resize it, or enter a measurement under **Transform** and press Return. The writing toolbar formats the selected text box. From **All tools**, insert a text box, a PNG or JPEG picture, a rectangle or an ellipse.

Use **Notes** to edit speaker notes and **Slide Sorter** to see the deck as thumbnails. Choose **All tools → Play from Start** or **Play from Current Slide** to play visible slides. Press Escape to return to editing. In **All tools**, choose **Export Slide as PNG** for the current slide or **Export Presentation as PDF** for one page per visible slide. The export includes applied edits. Slideshow playback and both exports use DeckCraft rendering. The editing canvas approximates some features, including grouped shapes, rotations and charts.

Use **Undo** and **Redo** for applied changes. Choose **Save a Copy** and enter a new filename with the same extension. Skaf keeps the original and refuses to replace an existing file. To recover unsaved work after a crash, enable recovery under **Settings → Saving** before you start. Use **Show folder** to find a `.skaf-recovery` file. Open it in Skaf, check any pending input, then save a new copy.

## Write and review Word documents

Choose **New document** or open a DOCX. Click on the page to type. Drag to select, double-click a word, or hold Shift while moving the caret. Use ⌘B, ⌘I or ⌘U for bold, italic or underline. Use ⌘Z to undo and ⇧⌘Z to redo. On Windows and Linux use Ctrl in place of ⌘.

Open **Document tools → Text Format**. In **Character**, search installed fonts, choose a size, or use the same **B**, **I** and **U** buttons as the toolbar. In **Appearance**, use the **Text** row for font color and highlighting, and the **Paragraph** row for shading and borders. Expand **Pagination** to keep lines or paragraphs together. **Quick actions** includes **Clear formatting**.

Select text or place the caret, then hold **U** on the toolbar or in **Character**, right-click it or click its corner triangle to choose single, double, thick, dotted, dashed, dot-dash, dot-dot-dash or wavy underlining. Click **U** or press ⌘U to turn the last style you chose in that tab off or on.

Click **Aa** to choose a case for the selection or the word at the caret. The next click repeats that choice in the same tab. To choose another case, click the corner triangle, right-click **Aa**, or hold it and drag to an option. On narrow windows, use **More formatting → Change case**.

Hold **A**, right-click it, or click its corner triangle to choose a font color. A short click on **A** reuses the last color in this tab. On small windows, look under **More formatting → Font color**. Choose **More Colors** to enter a hex value, **Gradient** for a shaded fill, or **Automatic** to restore automatic text color. **High Contrast Only** dims and disables colors with too little contrast against the background at the caret.

Click the highlighter to apply yellow or the last highlight you chose in this tab. Hold it, right-click it, or click its corner triangle to choose from Word’s 16 highlight colors. Choose **No Color** to remove highlighting. **High Contrast Only** dims and disables highlights that make the text hard to read. On narrow windows, use **More formatting → Text highlight color**.

Place the caret in a paragraph or select several paragraphs. Click **Line and paragraph spacing** beside **Justify** or its bottom-right triangle. Choose a line spacing from 1.0 to 3.0, or open **Line Spacing Options** for a custom value. You can also hold the button and drag to a choice. On narrow windows, use **More formatting → Line spacing**.

In the same menu, choose **Add Space Before Paragraph** (12 pt) or **Add Space After Paragraph** (8 pt). If that side already has space, choose **Remove** to clear it.

Click **Paragraph shading** to apply light gray or **Paragraph borders** to toggle the bottom border. Each button remembers your last choice in that tab. To change it, click the corner triangle, right-click the button, or hold and drag to an option. The toolbar and Text Format panel share your choices. On narrow windows, use **More formatting**.

Shading covers the full paragraph even if you select only a few words. Choose **More Colors** for a custom hex color or **No Color** to clear the fill. Choose a border edge to toggle it, select a preset for multiple edges, or choose **No Border** to clear them.

- Use the left panel to switch pages. Use the bottom controls for page navigation, zoom and fit. The buttons at the ends of the toolbar toggle the panels.
- Choose **View → Focus Mode** or press **⇧⌘F** to read and edit in a continuous view with the toolbars and side panels hidden. Drag the grip to move the floating page controls. Move the pointer near the bottom edge to bring the controls back after they fade. Press **Escape** or click **Exit focus mode** to restore your previous layout.
- Open **Document tools** on the right to change fonts, styles and alignment, insert a table or picture, set up pages, add comments or review tracked changes. Press ⌘F to find text.
- In **Document tools → Link**, enter a **Label** and a web address in **Value (URL)**, then choose **Insert link**. Click the linked text to open it in your default browser. Right-click it to **Edit link…**, **Copy link** (the URL), or **Remove link** while keeping the text.
- In **Document tools → Table**, move over the grid to preview the table size. The checkmark shows the last cell. Click to insert, or use the arrow keys and press **Return**. Choose **Custom size** to enter exact dimensions.
- In **Custom size**, enter 1–63 columns and 1–1,000 rows. The preview shows up to 24 columns and 12 rows. **Insert table** uses the full dimensions you entered. **Cancel** returns to the grid with your previous selection.
- Click inside a cell to open **Table Format**. In **Appearance**, choose a table style. Expand **Style options** to mark header and total rows or apply banding. **Cell fill** shows **Mixed** when the selected cells have different fills.
- Choose a border style, color and weight, then click a border placement. **Table borders** applies to the whole table. Select cells first to switch to **Cell borders** and change only those cells.
- In **Layout**, expand **Transform** to set the table width and position. Use **Cell size** for **AutoFit** and **Quick actions** to select, insert or delete rows and columns. Click outside the table to return to your previous panel.
- Choose **Draw table** and drag a rectangle on the page. Draw a horizontal or vertical line across cells to split them. Press **Escape** to stop drawing.
- Click **Bullets**, **Numbering** or **Multilevel list** on the toolbar to toggle a list. Click the corner triangle or right-click a button to choose a format. On narrow windows, open **More formatting** and choose **Bullet Library**, **Numbering Library** or **Multilevel List**.
- Choose **None** to remove a list or choose a document list to continue its numbering. To create a format, choose **Define New** at the bottom of a gallery. Use `#` for a single number or `%1.%2.` for the first two levels of an outline. **Define New List Style** saves a named format with the document.
- In **Document tools → Notes**, choose **Insert footnote** or **Insert endnote** and type directly on the page. If text is selected, the marker goes after the selection. Click a marker or choose a note in the sidebar to edit it, then choose **Back to reference** to resume writing. **Note settings** controls placement and numbering.
- Choose **Document tools → Equation**, enter the expression and press **Return**. A new equation on a blank line follows the paragraph alignment.
- Click an equation and drag its three-dot handle to open space on any page. Hold near the top or bottom of the document view to scroll, or pause there to turn the page in single-page view. Drop at a text caret to put the equation back in a sentence. Press **Escape** to cancel. In tables, notes, content controls and documents with Track Changes on, the handle moves equations between text positions.
- In **Document tools → Shapes**, choose a shape and drag on the page. Hold Shift for equal sides or to snap a line to 45° increments. Click for a standard size or press Return to place it at the cursor. Press Escape to cancel before placement. Select a closed shape and type to add a caption.
- Choose **Freeform** to click corners or drag a curve. Click the first point to close the shape, or press Return to leave it open. Choose **Scribble** to draw a continuous stroke and release to finish. Choose **Shape Format → Transform → Edit points** to drag a vertex.
- In **Document tools → Text Box**, choose horizontal or vertical text, drag out the box, and type. Click inside to edit the text. While typing, **Shape Format** puts text direction and vertical alignment first. Choose **Done**, click the border or press Escape to select the frame.
- In **Shape Format → Appearance**, click the fill or outline swatch to choose a color, enter a hex value, sample a color from the page or remove the color. Adjust the opacity of solid fills and enter the outline width in points. Shadow, glow and soft edges can be combined.
- In **Document tools → Chart**, choose a chart type. Drag the **Chart data** dialog by its title to see the chart underneath. Edit category names, series headings or values to preview changes on the page. Leave a value blank to skip a point. Use **Add row** and **Add series** to expand the data. The trash button beside a row deletes that category and its values across all series. The trash button in a series heading deletes that series. Keep at least one row and one series. Press **Tab** to move between cells. Choose **Apply data** or press **Return** in a cell to commit the worksheet in one undo step. Choose **Cancel** or press **Escape** to discard the draft. Select the chart and choose **Chart Design → Chart data → Edit data** to reopen it.
- In **Chart Design → Appearance**, choose a chart type and edit **Title** to update the chart as you type. Clear the field to remove the title. Turn **Legend** on to choose its position. Skaf remembers the position when you hide and show the legend. **Data labels** shows the values on the chart.
  - Under **Colors**, choose a series palette or the first swatch to use the document theme. Pie, doughnut and scatter charts keep their own colors. The 3D gallery includes column, bar, stacked column, stacked bar, line, area and pie charts.
  - Expand **Text wrapping** to change how text flows around the chart. Open **Accessibility** to add alt text.
- Drag a picture, shape or chart to move it. For a text box or a shape with text, drag its border to move it and click inside to edit the text. Dragging an inline object this way lets you position it freely. Choose **Wrap text → In line with text** to return it to the text flow.
- Drag a side or corner handle to resize a picture, shape, text box or chart. For exact dimensions, open **Transform** in **Shape Format**, **Picture Format** or **Chart Design**. For floating pictures, shapes and charts, X and Y measure the frame’s top left corner from the page edges. Click the chain icon between Width and Height to switch between proportional and independent resizing. The padlock is beside **Transform**. Choose **Lock position** to prevent moving or resizing while keeping the text editable. Choose **Unlock position** to move or resize again.
- For supported Word charts with an embedded Excel workbook, choose **Chart Design → Chart data → Edit data**. Changes update the worksheet and the values Word displays when you save. The grid keeps the original row and series ranges. Edit formulas, protected cells, external links and complex chart types in Excel.
- In **All tools**, expand or collapse a group to keep the tools you use in view. Skaf remembers the open groups while the document is open.
- Double-click the top or bottom margin to edit a header or footer, even when it is empty. You can also choose **Layout → Header & footer** and select **Edit header** or **Edit footer**. Double-click the body, press **Esc**, or choose **Close header and footer** to finish.
- Under **Options**, choose whether to use a different first page or separate odd and even pages. **Remove** clears the matching header or footer for the section and pages shown in the panel. Use **Undo** to restore it. A border measured from text follows the remaining content. A border measured from the page edge stays in place.
- In **Page numbers**, choose a number alone or a number with the total page count. Select left, center or right under **Top of page** or **Bottom of page** to insert it. **Insert at cursor** inserts only the current page number.
- Open **Document tools → Layout → Page Setup** and choose **Apply to → This page** to set the paper size, orientation or margins for the page you’re viewing. Skaf adds section breaks where needed. Content can flow onto more pages if it needs more room after the change. Choose **Whole document** to change every section. **Mixed** means the sections in scope have different settings.
- Open **Paper size** to choose a standard sheet, including **Long Bond** (8.5 × 13 in) and **Legal** (8.5 × 14 in). Skaf checks the default printer for additional sizes when you open Page Setup. Changing printers leaves the document dimensions intact.
- For an exact size, choose **Custom size…**, enter **Width** and **Height**, then choose **Apply size**. A width greater than the height makes the page landscape. Use **Cancel** to keep the existing size.
- Under **Margins**, choose a preset or type a measurement for each side. A number uses the document’s unit. You can also type a unit, such as `15 mm` or `0.75 in`. Press **Return** to apply the value. **Mirror margins** swaps the inside and outside edges on facing pages throughout the document.
- Expand **Page appearance** and choose from **Watermark**, **Page Color** and **Page Borders**. Page color applies to the whole document. For borders, choose the current section or the whole document under **Apply to**. Changes to sides, style, color and width take effect immediately. If no sides are selected, choose **Box** or a side to show the border.
  - Open **Watermark → Text** to set the text, font, size, color and direction. Under **Quick presets**, choose the diagonal or horizontal icon beside a preset to apply it immediately to all pages.
  - Open **Watermark → Picture** to choose or replace an image and set its scale. Set **Transparency** from 0 to 100 percent independently of **Washout**. Skaf saves the translucent picture, the original image and the exact percentage in the DOCX. Reopen it in Skaf to adjust the percentage.
  - Choose **Apply watermark** to save custom text or picture settings. Use the trash icon to remove the watermark.
  - In Word for Mac, open **Design → Watermark** to change the picture, scale or washout. Choose **No watermark** to remove it. Word’s **Format Picture → Picture Transparency** control can preview a change that disappears when you save and reopen a native picture watermark. For older Skaf files that Word does not recognize, reapply the picture watermark in Skaf and save the DOCX.
- Click a picture to open **Picture Format**. Click in the text to return to the previous sidebar.
  - In **Properties → Transform**, the pixel dimensions describe the source image. Enter the size on the page in the displayed unit or include `cm`, `mm`, `in` or `pt`. Use **Restore original size** to reset the dimensions.
  - Under **Quick actions**, crop or replace the picture, remove a plain background or compress the image. Expand **Text wrapping** to choose how the picture moves with text. Use **Align and position** to place it on the page or **Accessibility** to add alt text.
  - Select multiple drawings to open **Align and distribute**. Select at least three movable drawings on the same page to distribute them evenly.
  - In **Adjustments**, drag the sliders or enter percentages for brightness, contrast and transparency. Choose a color preset or an artistic effect. Under **Appearance**, edit the border, corners and shadows. **Reset picture** discards adjustments and cropping.
  - **Layers** lists drawing objects in document order. Shift-click floating objects to group them. Bring forward and send backward work on floating objects anchored in the same paragraph on the same side of the text.
  - To move an inline picture to a different text position and keep it inline, hold **Option** on Mac or **Alt** on Windows while dragging. Hold **Shift** while resizing a picture to temporarily reverse the aspect lock. Press **Escape** to cancel a drag.
  - Drag the rotation handle above the picture, holding **Shift** to snap to 15° steps. You can also enter an exact angle in **Picture Format** or turn the picture 90° left or right. Unlock the position before rotating, cropping or replacing a picture.
- **Markup** shows or hides tracked edits without accepting them. Use **Next change** and **Accept** or **Reject** for a single edit. **Accept all** and **Reject all** apply to the whole document. Undo reverses the decision.
- To start a discussion, select text, type a comment in **Comments & changes** and choose **Add comment**. Use **Reply** and **Add reply** to keep a response with its original comment. **Resolve** marks a thread complete and **Reopen** makes it active again. Save the document to share the discussion with another author. In a live tab, comments and replies sync along with the document.
- In **Spelling & grammar**, choose **Check document**. Choose a suggestion to replace the selected text or **Next issue** to move on.
- In **Find**, type a search term to see matches as you type. Select a result to jump to it, or use the arrows to move between matches. Select **Match case** or **Whole words only** to narrow the results.
- In PDF or Docs, turn on **Fuzzy search** to find words or phrases with one typo. Matches are highlighted in the result previews.
- Open **Autofill** from **All tools** to fill documents from an Excel workbook or CSV. Open the spreadsheet, match template fields to columns, and preview the filled pages. In the preview, search for spreadsheet values such as a name, ID, or session, then check individual rows or select all search results. Changing the search keeps your selections. Check the counts beside **Print** to see how many rows you selected and how many are outside your search. Use **Selected** to review your checked rows, or show all selected rows to review the full batch. With focus on the Autofill row controls, press **Command+Z** on Mac or **Ctrl+Z** on Windows and Linux to reverse a bulk selection change. Select **Print** to open the print dialog. Choose **Save as PDFs** and select a folder to save one PDF per selected record, with all of that record’s pages in the same file. Filenames include the original record number. Saving the template remembers the linked spreadsheet, sheet, and field matches when you reopen it. Excel links saved in a Word template also work with Microsoft Word’s **Mailings** tab. On save, matched merge fields use their source column names so Word can fill them. Keep the workbook accessible when reopening the template.
- Use **Save** or **Save As** to write a Word document. **Export PDF** writes a separate PDF and leaves the Word document open. If you choose an existing file that Skaf can replace, confirm **Replace**. Skaf checks for external changes before updating the file.
- Some imported documents require a new copy because rewriting them may change features. Review the copy in Word before relying on its layout. Legacy DOC and DOT, RTF, ODT and OTT imports use DOCX for edited copies. Macro-enabled, signed, editing-restricted and Strict packages open read-only. When **Edit a copy** is available, it creates a separate DOCX without macros or signatures. Leaving the extension off a copy keeps the format suggested by the Save dialog.
- Skaf asks for the password when it recognizes a supported encrypted Word or OpenDocument file. To add or change a DOCX password, choose **Set password** or **Change password** under **Security**. Enter the new password twice, confirm it, then save the DOCX. To remove a password, open the DOCX with its current password, choose **Remove password**, confirm, then save. **Save** applies the change to the open file when it can be overwritten. **Save As** applies it to a separate copy. Exported PDFs do not carry the DOCX password.

See the [compatibility results](word-processing-results.md) for tested examples and limitations.

### Format answer choices in an exam

Choose **More formatting → Format answer choices**. Use **Whole document**, or select complete questions and choose **Selected questions**. Skaf recognizes groups of two or more choices with consecutive letters starting at A or matching bullets. The labels can be typed or supplied by a Word list. Search by number or words and select a question to preview its choices.

- Choose **Auto** or set a batch layout of **One per line** or **2**, **3**, or **4** columns. Lettered choices read down each column, from left to right. Review the layouts, clear **Include in batch** where needed, and choose **Apply**.
- To format one question, select it in the list, set **Columns for this question**, and choose **Apply to this question**. Skaf excludes that question from the pending batch so its chosen layout is kept.
- If Skaf misses a question, select its complete set of answers in the document, open the formatter, and choose **Selected answers**. You can include the numbered question in the selection when the answers have letter labels or bullets. For unlabeled answers, select just the answer paragraphs.

Long choices move to one per line if they cannot fit the chosen columns at the current page width. Word lists keep their list formatting in the one-per-line layout and use text labels in columns. Picture bullets and choices that would change numbering elsewhere stay one per line. Wrapped lines align under the answer text. Use **Go to question** to inspect a skipped item. Each application can be undone in one step.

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

## Check, compare and redact PDFs

Use the command palette to find these tools by name.

- In **PDF Tools**, choose **Save Accessibility Report** for automated findings and rules that need a manual review. Choose **Check PDF/A** for the PDF/A-2b or PDF/A-3b rules that Skaf checks. Choose **Save Signature Validation Report** to record signature status and the reasons for each finding.
- Choose **PDF Tools → Create Digitally Signed Copy** to sign a copy with a `.p12` or `.pfx` identity file. Enter the identity password when prompted. The signature appears in validation reports and leaves the page appearance unchanged.
- Open the newer PDF. Choose **PDF Tools → Compare With PDF** and select the older file. The comparison report opens in a separate PDF tab.
- On a scanned page, choose **PDF Tools → Recognize Text on This Page**. Review the recognized text before saving.
- Select text and choose **PDF Tools → Mark Selected Text for Redaction**. Repeat for each selection. Choose **Create Redacted Copy** to apply the marks and save a separate PDF. Remove attachments first. Choose **Save Redaction Audit** to find pending marks and text covered by rectangles. Review the output before sharing it.

## Compare Word documents

Open the original document, then use **Docs Review → Compare With Document** and select the revised file. Use **Combine Revisions With Document** to include existing deletion marks in the comparison. Both commands open the tracked result in a new Docs tab.

## Edit text, images and drawings

- Open **Canvas alignment** with the magnet in the page toolbar. **Show Grid** and **Snap to Grid** work independently, and grid spacing is measured in PDF points. **Snap to Page** aligns dragged objects to the page edges and centerlines. These settings are saved in your app preferences.
- Choose **Edit PDF** to update existing lines, add an image, watermark a document, number the pages or flatten form fields and comments. Choose **Attachments** to attach a file or save a copy of an embedded file. Choose **Fill & sign** to see fields. Click on a page with the text or note tool to set the insertion point.
- Choose **Add image** to insert a picture. Click the page to place it or drag to set its size. To adjust existing artwork, choose **Move or resize artwork** in **Edit PDF**.
- Press **Q** or choose **All tools → QR code**. Click the page and enter text or a URL. To change the data later, click the code with **QR code** active. Codes created this way stay editable when you save and reopen the PDF. Drag the preview to move it or a round corner handle to resize it. Press **Return** or click away to save the code, **Shift+Return** for a new line, or **Escape** to cancel. Save the PDF, or use **File → Export → Pages as Images** to export a photo with its code. Use the download button to save just the QR code as a PNG. You can also find **QR code** from Home with ⌘K.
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

- Choose **File → Save** (⌘S) to update the current PDF. The first save opens the file picker. **File → Save As** (⇧⌘S) opens the picker so you can choose a new name or location. Confirm **Replace** if you select an existing PDF that Skaf can replace. After saving, the tab points to the new file. Use **File → Export → Pages as Images** for PNG, JPEG or TIFF. Exporting images leaves the PDF and its unsaved changes open.
- Choose **File → Export → Pages as Images** to save one PNG, JPEG or TIFF per page. Select the current page, all pages or a custom range such as `1, 3-5`. Check the pixel dimensions and use **Rename** to adjust the filenames. Choose **Export** and confirm the folder with **Export here**. For a single TXT file containing selectable text, use **File → Export → Plain Text**.

## Settings and privacy

- Open **Skaf → Settings…** (⌘, on macOS or Ctrl+, elsewhere). Valid changes save automatically. Incomplete entries keep their previous value. **Reset section** asks for confirmation and restores only the selected section.
- **General** controls startup, new document size and workspace panels. **Reading** sets the initial layout and zoom, optional reading history and the canvas color. **Editing** manages comment authorship, markup styles and alignment.
- **App mode** in **Settings → Appearance** applies to all editors and Home. Choose **System**, **Light** or **Dark**. **System** follows your device’s appearance. The theme button in the title bar cycles through the same global setting.
- Choose a tab below **App mode** to customize the Light and Dark palettes for PDF, Docs, Sheets, Slides or Home. Enter a hex color such as `#0285FF` to preview it. Use the buttons on each palette to import, copy or reset it. **Reset section** restores the selected tab’s palettes and the app-wide appearance settings. Document colors stay the same.
- **Saving** sets export defaults and optional crash recovery. Recovery is off by default. When enabled, it periodically writes separate copies of eligible unsaved PDFs, Word documents, workbooks and presentations. After a crash, use **Saving → Show folder**, open the recovery copy, and save it to your chosen location.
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
