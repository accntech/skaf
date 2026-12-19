# Skaf

Skaf is a local PDF editor built with Rust and Zed GPUI. The desktop app uses the [Skaf engine](engine/README.md) and [backend crates](crates). The [standalone CLI](cli/) implements the command and automation interfaces in its own Rust workspace. There is no automation server or remote control endpoint.

## Run

Install Rust with rustup, Git and the native prerequisites for GPUI. The workspace pins Rust 1.100.0. The macOS build uses runtime Metal shaders.

Run `cargo xtask build` from the repository root to prepare the [dependency patches](vendor/MAINTENANCE.md) and build both the editor and CLI. Add `--release` for an optimized build.

To use rust-analyzer or Cargo directly, run `cargo xtask prepare` once after cloning and again whenever the patches change.

```sh
cargo xtask prepare
cargo run --locked -p skaf
cargo run --locked -p skaf -- document.pdf
cargo run --locked --manifest-path cli/Cargo.toml -- --help
```

On macOS, `scripts/package-macos.sh` builds an ad-hoc-signed `dist/Skaf.app` and the standalone `dist/skaf-cli`. The CLI packager runs in a separate Rust workspace. Use `scripts/package-macos.sh --cli-only` to replace just the CLI and its notices. Pass `debug` for a development build. The app is not notarized.

Distribute [the verified CLI archive](dist/skaf-cli-macos.tar.gz) or keep the executable with `dist/skaf-cli-licenses/`. Release packaging checks the executable and archive against [the qualification record](cli/QUALIFICATION.json). Changes to shipped bytes require [new qualification](cli/verification/src/preflight.rs). Replaced products are saved together under `target/package-rollback/`.

### GPUI hot reload

Use the [Dioxus CLI 0.7.12](https://github.com/DioxusLabs/dioxus/releases/tag/v0.7.12) to run the editor with GPUI's Subsecond integration. If the Dioxus `dx` is on your `PATH`, run the script directly. If another tool provides `dx`, set `DIOXUS_DX` to the absolute path of the Dioxus executable or place it at `~/.local/share/skaf-dev/bin/dx`.

```sh
./scripts/dev-hot-reload.sh
```

Save a change to a GPUI render function while the editor is running. The window refreshes with its current document and page. To see GPUI's `hot reload applied` message if your shell filters out info logs, launch with `RUST_LOG=gpui::hot_reload=info`. Changes to types that are already part of the running app's state may require a restart. Use the normal `cargo run` command for a regular development build.

## Editor

Open a PDF or drop files into the window. The macOS bundle also registers for Finder’s Open With menu. You can also convert supported image, text and office files on open. Skaf opens to Home by default when launched without a file. Select Home to see recent files.

- Choose **New PDF** to start with Letter, Long Bond, Legal, A5, A4 or A3 paper. Select portrait or landscape, enter 1–1,000 pages and choose **Create PDF**. For a single portrait Letter page, press ⌘N and then Return. Name the file when you save it.
- To jump to a page, click the page number in the bottom toolbar, type a number and press **Return**. Press **Escape** or click away to cancel. You can also use thumbnails, bookmarks, arrow keys or the scroll wheel in fit mode. The two controls after the zoom percentage fit the page or its width.
- Open **Skaf → Settings…** (⌘, on macOS or Ctrl+, elsewhere). Valid changes save automatically. Incomplete entries keep their previous value. **Reset section** asks for confirmation and restores only the selected section.
- **General** controls startup, new document size and workspace panels. **Reading** sets the initial layout and zoom, optional reading history and the canvas color. **Editing** manages comment authorship, markup styles and alignment.
- **System** is the default and follows your device’s appearance. Click the theme button in the title bar to cycle through **System → Light → Dark → System**, or choose a mode in **Settings → Appearance**. In Settings, you can customize the accent, background, foreground and contrast separately for Light and Dark. Enter a hex color such as `#0285FF` to preview it. Use the buttons on each theme to import from the clipboard, copy a Skaf theme or reset it. PDF page colors are unchanged.
- **Saving** sets export defaults and optional crash recovery. Recovery is off by default. When enabled, it periodically writes separate copies of unsaved PDFs. After a crash, use **Saving → Show folder**, open the recovery PDF and save it to your chosen location.
- **Privacy** controls local history, export folder history and printer presets. Turning off recent files clears saved file paths, reading positions and the list of tabs to restore. **Accessibility** includes contrast, reduced motion and keyboard shortcuts.
- Find the app version in **Settings → About**. On macOS, **Skaf → About Skaf** opens that page directly.
- Choose **View → Focus Mode** to read continuously in your selected theme. **View → Toggle Dark Mode** switches to a fixed light or dark theme. Choose **View → Use System Theme** to follow the operating system again. The edges fade where more pages follow or precede the current view. Drag the grip on the floating toolbar to move it. When it fades out, move the pointer to the bottom edge or back to its last position. Press **Escape** to restore your previous page layout. If the window is in full screen, it also returns to windowed mode.
- Open **Canvas alignment** with the magnet in the page toolbar. **Show Grid** and **Snap to Grid** work independently, and grid spacing is measured in PDF points. **Snap to Page** aligns dragged objects to the page edges and centerlines. These settings are saved in your app preferences.
- Select text on the page and copy it. Drag with Highlight or Underline to annotate text. In Underline, set **Stroke width** from 0.5 to 24 pt. To change an existing underline, edit it in **Comments**. Draw and sign with the pointer. The signature tool creates an ink annotation, without a digital certificate.
- Open **All tools → Form Studio** and choose **Detect fields on page**. Review text fields, checkboxes, character boxes, radio groups and digital signatures. Signature detection needs readable text or OCR on scans. Select a suggestion on the page or in the list to inspect it. Choose the pencil beside a suggestion to edit its name and type together. **Apply** updates the suggestion. **Add fields** writes the included fields to the PDF. Uncheck fields to skip them. On narrow windows, choosing a suggestion hides the panel so you can see it on the page. Choose **Back to review** to return. **Escape** preserves the review until you cancel, apply or change the PDF. Adding the selected fields takes one undo step.
- To add a field manually, choose a type, then click for the default size, drag to draw or press **Return** to place it at the page center. Select a field to replace the creation tools with its properties. Use the dropdown to switch fields on the page. On narrow windows, choose **Properties** to reopen the panel after placement. Edit the name, position and size inline. **Enter** applies the edit and **Escape** restores the previous value. On the page, drag handles to resize or use arrow keys to move a field by 1 point, or 10 with **Shift**. Use the back arrow or press **Escape** to return to the creation tools.
- Select a radio button and choose **Add option to group** for mutually exclusive answers. Edit the group name and requirement together, or change an individual option’s value. Switch to **Fill & sign** to try the form. Save normally to keep fields interactive.
- Choose **Edit PDF** to update existing lines, add an image, watermark a document, number the pages or flatten form fields and comments. Choose **Attachments** to attach a file or save a copy of an embedded file. Choose **Fill & sign** to see fields. Click on a page with the text or note tool to set the insertion point.
- Choose **Add image** to insert a picture. Click the page to place it or drag to set its size. To adjust existing artwork, choose **Move or resize artwork** in **Edit PDF**.
- Press **Q** or choose **All tools → QR code**. Click the page and enter text or a URL. To change the data later, click the code with **QR code** active. Codes created this way stay editable when you save and reopen the PDF. Drag the preview to move it or a round corner handle to resize it. Press **Return** or click away to save the code, **Shift+Return** for a new line, or **Escape** to cancel. Save as PDF or use **File → Save As** to export a photo with its code. Use the download button to save just the QR code as a PNG. You can also find **QR code** from Home with ⌘K.
- Press **T** and select text to show its box. Drag the border to move it, a side handle to resize it, or the circular arrow to rotate it. Corners keep the box proportions. Hold **Shift** to resize a corner freely, constrain movement to one axis, or rotate in 15° steps. Adjusting the width reflows text at its current font size. Choose **Apply** to keep the change or press **Escape** to cancel.
- Press **P** to draw, then **V** and click the stroke. Drag a round handle to resize the drawing or the circular arrow to rotate it. Corners keep the proportions unless you hold **Shift**. Resizing preserves the stroke width.
- Press **N** and click the page to write a sticky note. To attach a comment to text, select the passage and choose **Comment on selection**. Press **Return** or click away to save the comment, **Shift+Return** for a new line, or **Escape** to cancel.
- With **Select** (V), double-click a note or highlighted passage to edit its comment on the page. You can also choose **Edit comment** from the **…** menu in **Comments**. Editing a comment leaves the PDF text unchanged.
- Click a row in **Comments** to bring the mark into view and show its selection while keeping the list open. Replies select their original mark. A lock above a note means its handles are read-only.
- To lock or unlock a comment, use its **…** menu or select it and click the padlock in the panel header. Select highlights and underlines from **Comments**. You can also click notes, drawings, rectangles and drawn signatures directly on the page with **Select**. Locking prevents moving, resizing, formatting and deleting a mark. You can still reply.
- For text, images and artwork, select the object in **Edit PDF** and use the padlock in the panel header. Apply any pending changes first. Select a locked object and choose **Unlock** to edit it again. Save to keep the lock. Skaf stores these page-content locks by object type and position, so two objects of the same type with identical bounds share the lock. Other PDF editors can ignore these locks.
- Press **V** and select a Skaf sticky note to use the same resize and rotation handles. **Background** fills the inside of the symbol. Older notes with a colored tile appear with the new fill when opened. Move, resize, rotate or recolor the note and save to update its appearance in other PDF viewers.
- In **Organize pages**, Shift-click to select a range, Command-click to toggle individual pages, and drag to reorder. Double-click a page to read it.
- In **Organize pages → Split**, choose number of pages, file size, top-level bookmarks, or page dividers. Select dividers between thumbnails to set custom split points. Use **Output options** or **Continue** to choose the destination and filename pattern.
- Choose **File → Save As** (⇧⌘S) to save the full document as a PDF or export pages as PNG, JPEG or TIFF. Saving a PDF updates the open tab to the new file. Saving images leaves the PDF and its unsaved changes open. If copying is restricted, Save As offers only PDF.
- Choose **File → Export → Pages as Images** to save one PNG, JPEG or TIFF per page. Select the current page, all pages or a custom range such as `1, 3-5`. Check the pixel dimensions and use **Rename** to adjust the filenames. Choose **Export** and confirm the folder with **Export here**. For a single TXT file containing selectable text, use **File → Export → Plain Text**.
- The editor disables embedded PDF JavaScript. It stores recent file paths and the theme under the operating system's per-user configuration directory in `skaf/preferences.json`.

| Shortcut on macOS | Action |
| --- | --- |
| ⌘O / ⌘N | Open / new PDF |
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

## CLI

```sh
dist/skaf-cli info document.pdf
dist/skaf-cli text document.pdf --page 2
dist/skaf-cli render document.pdf --page 1 --dpi 144 --out cover.png
dist/skaf-cli extract document.pdf --pages 3-5 --out chapters.pdf
dist/skaf-cli edit chapters.pdf --rotate 1:90 --out rotated.pdf
dist/skaf-cli combine chapters.pdf rotated.pdf --out combined.pdf
dist/skaf-cli split combined.pdf --every 2 --out-dir parts
```

The CLI also supports `audit`, `check`, `batch`, `tools` and `run`. The last two expose the local tool catalogue and in-process scripts. Use `--help` for arguments. Use trusted scripts and `--root DIR` to constrain script file access.

## Engine limits

Document JavaScript starts disabled in desktop, CLI and automation sessions. Trusted automation can explicitly enable it within a script via `js_enabled`. See the [desktop engine notes](engine/README.md) and [CLI compatibility tests](cli/tests/) for limits on document processing, providers and file operations.

## Scope and verification

This is a GPUI desktop implementation of core document workflows. Advanced prepress, certificate signing, OCR review, rich text reflow, and true redaction have no dedicated GUI here. The reader shows one page at a time. The CLI provides additional automation workflows.

```sh
cargo fmt --manifest-path xtask/Cargo.toml --check
cargo test --locked --manifest-path xtask/Cargo.toml
cargo xtask cargo fmt --all --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo test --locked --workspace
cargo test --locked --manifest-path cli/Cargo.toml --workspace
cargo test --locked --manifest-path cli/verification/Cargo.toml
cargo run --locked --manifest-path cli/verification/Cargo.toml -- --help
cargo audit --deny unmaintained  # requires cargo-audit
```

Run `cargo xtask --help` for the full task list. On macOS or Linux, `cargo xtask benchmark` measures the engine and writes `target/benchmark.json`. Use `cargo xtask focused --baseline /path/to/previous/source` to compare word matching and OCR against a prepared source snapshot. Both commands use `/usr/bin/time` to measure peak memory.

## License

Skaf is available under the [MIT License](LICENSE). Third-party code, fonts and icons retain their own licenses.

The macOS packaging script uses `cargo xtask licenses` to collect notices for the locked desktop build. The app includes `LICENSE`, `THIRD-PARTY-NOTICES.txt` and the accompanying license files in `Skaf.app/Contents/Resources/`. The CLI uses a separate inventory based on its own lockfile and renderer sources. See [packaging notes](licenses/README.md) for how to update the notices.

## Sources

See the [desktop engine attribution](engine/NOTICE.md), [original MIT license](engine/LICENSE-MIT) and [standalone CLI notices](cli/notices/). The native interface uses [GPUI](https://github.com/zed-industries/gpui), GPUI Component and bundled [Solar icons](assets/LICENSE-SOLAR). The editor has a paper boat icon.
