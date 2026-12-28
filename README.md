<h1 align="center">
  <img src="assets/skaf.png" width="88" height="88" alt=""><br>
  Skaf
</h1>

<p align="center">
  From the Greek word <a href="https://www.greek-language.gr/greekLang/modern_greek/tools/lexica/search.html?dq=&amp;lq=%CF%83%CE%BA%CE%AC%CF%86%CE%BF%CF%82">σκάφος</a> (<em>skáfos</em>), meaning “boat” or “vessel.”
</p>

<p align="center">
  <strong>An open-source office suite that runs on your computer.</strong><br>
  Edit PDFs and Word documents. Sheets and Slides are planned.
</p>

<p align="center">
  <a href="#quick-start">Quick start</a> ·
  <a href="#pdf-tools">PDF editor</a> ·
  <a href="#docs-tools">Docs editor</a> ·
  <a href="docs/editor.md">Editor guide</a> ·
  <a href="docs/development.md#cli">Command line</a> ·
  <a href="#contributing">Contributing</a> ·
  <a href="#credits">Credits</a> ·
  <a href="LICENSE">MIT license</a>
</p>

## PDF tools

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/pdf-dark.png">
  <img src="docs/images/pdf.png" width="100%" alt="Skaf’s PDF editor showing the Alpine Field Notes cover, with page thumbnails on the left and PDF tools on the right.">
</picture>

- **Edit and organize.** Change text, insert images, combine files, reorder pages or split a document.
- **Review and sign.** Highlight text, reply to comments, draw on a page or add a handwritten signature.
- **Build forms.** Detect fields on a page or add text boxes, checkboxes and radio buttons by hand.
- **Create QR codes.** Press **Q** to turn a link or text into an editable QR code. Place it on a page or download it as a PNG.
- **Export.** Save pages as PNG, JPEG or TIFF images, or extract plain text.

See the [PDF editor guide](docs/editor.md#create-and-read-pdfs) for instructions and [keyboard shortcuts](docs/editor.md#keyboard-shortcuts-on-macos).

## Docs tools

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/docs-dark.png">
  <img src="docs/images/docs.png" width="100%" alt="Skaf’s Docs editor showing an Alpine Field Notes report with a table, an outline on the left and document tools on the right.">
</picture>

- **Write and format.** Apply styles to text, adjust page layout, and insert tables and images.
- **Review.** Add comments and use Track Changes to review edits.
- **Fill templates.** Use Autofill to populate documents from an Excel workbook or CSV.
- **Save and export.** Save your work as a Word document or export it as a PDF.

See the [Docs editor guide](docs/editor.md#write-and-review-word-documents) for instructions.

## Quick start

To run Skaf from source, install Git, [Rust with rustup](https://rustup.rs/) and the [native build dependencies](docs/development.md#build-and-run).

```sh
git clone https://github.com/accntech/skaf.git
cd skaf
cargo xtask cargo run --locked -p skaf
```

Drop a file into the window or choose **New**. **New PDF** opens the page setup dialog. **New document** opens a blank Word document. Sheets and Slides show an availability notice. To try the sample PDF, run `cargo xtask guide "Alpine Field Notes.pdf"` from the repository root and open the generated file.

## Editors and file formats

| Editor | File type | What you can edit today | Direct editing |
| --- | --- | --- | --- |
| PDF | PDF (`.pdf`) | The original PDF | Available |
| Docs | Word document (`.docx`) | Text, formatting, tables and review marks | Available with [limits](engines/docs/README.md#local-word-codecs) |
| Sheets | Excel workbook (`.xlsx`) | A PDF copy | Planned |
| Slides | PowerPoint presentation (`.pptx`) | A PDF copy | Planned |

Docs opens and edits Word files locally. Excel and PowerPoint files open as local PDF copies. See [Opening Office files](docs/editor.md#opening-office-files) for setup.

## Contributing

[Report a bug or suggest a feature](https://github.com/accntech/skaf/issues). For bugs, include your operating system, the steps to reproduce the problem and what you expected to happen. Use a sample file without personal information.

The [desktop launcher](app/src/main.rs), [shared UI](crates/ui), [four editor packages](docs/development.md#editor-packages), [PDF engine](engines/pdf), [Docs engine](engines/docs/README.md) and [backend crates](crates) share a Cargo workspace. The [CLI](cli) builds separately.

For a pull request, describe the change and how you tested it. See the [development guide](docs/development.md#scope-and-verification) for formatting, tests and other checks.

## Credits

Thank you to the teams and contributors behind these projects.

- **[Rust](https://rust-lang.org/)** provides the language and tools we use to build Skaf’s desktop app, document engine and CLI.
- **[GPUI](https://github.com/zed-industries/gpui)**, developed by Zed Industries, powers Skaf’s native desktop interface.
- **[gpui-component](https://github.com/longbridge/gpui-kit)** from Longbridge’s GPUI Kit provides reusable interface components, including Skaf’s text inputs.
- **[Solar Icon Set](https://github.com/480-Design/Solar-Icon-Set)** by 480 Design and Damir Tuarshe provides icons for Skaf’s toolbars, panels and cursors under [CC BY 4.0](assets/LICENSE-SOLAR).
- **[ArtCraft Team](https://github.com/storytold)** and the [PdfCraft](https://github.com/storytold/pdfcraft) contributors created the PDF engine and backend libraries that Skaf [adapted from PdfCraft 0.23.1](engines/pdf/NOTICE.md). Skaf also uses their [Craft libraries](https://github.com/storytold/craft-libs) for document formats, fonts and image codecs.

## License

Skaf is available under the [MIT License](LICENSE). Third-party code, fonts and icons retain [their own licenses](licenses/README.md).
