# Skaf Docs engine

[Skaf Docs](../../editors/docs) uses this crate for editing sessions, commands,
undo, file I/O and export. The supporting `crates/docs-*` packages provide
the model, geometry, fonts, layout, raster rendering, PDF export and file formats.
Edit these sources directly. Dependency preparation does not generate them.

The [third-party notices](NOTICE) include source and asset credits for the
engine and its supporting crates. The [MIT license](LICENSE-MIT) and
[Apache license](LICENSE-APACHE) accompany the source. The [bundled fonts](../../assets/fonts)
include their Open Font License texts.

## Defaults for new and reset profiles

**Ribbon.** The default order is File, Home, Insert, Draw, Layout, Design,
References, Citations, Review, Mailings, View, Developer and Help. File
stays fixed. Saved tab order, hidden tabs, custom groups and toolbar
entries still apply. Resetting the ribbon restores the order above.

**AutoCorrect.** With initial-capital correction on, two uppercase ASCII
letters followed by a lowercase `s` stay as typed. This protects `IDs` and
`QRs` and also preserves ambiguous words such as `ASs`. A word such as
`TEst` still becomes `Test`. The exceptions list shows user and learned
entries. The rule runs independently of that list.

**Fonts and pagination.** For missing fonts, Skaf checks named alternatives
and metric-compatible families before falling back to bundled Source Sans 3,
Source Serif 4 or JetBrains Mono. Symbol selection depends on the platform
and glyph coverage. When the requested math font is unavailable or lacks a
usable MATH table, Skaf compares the proportions of available math fonts.
Missing fonts can therefore change line breaks, page counts and equation
sizes when reopening existing documents. Installed, explicitly requested
fonts keep priority. System font files larger than 128 MiB are skipped
during discovery. Two consecutive glyph hinting runs over one 60 Hz frame
disable hinting for that face.

For Rust callers, `MATH_SUBSTITUTES` and `INITIAL_CAPS_EXCEPTIONS` remain
available as empty slices. Use `resolve_math` to resolve math fonts and the
AutoCorrect options to read stored exceptions.

## Implementation status

The default theme is Skaf Docs. Older macros can still select it using the
previous identifier. Five optional themes retain their fonts and first
accent with new secondary colors. Selecting a full theme applies its palette.
Existing stored colors are preserved when opening a file.

The current Docs dependency tree uses local readers, layout and export crates.
The migration began with adapted source. Keep the [source and data credits](NOTICE)
with distributions. Run `cargo xtask licenses <output-directory>` at the
workspace root to generate the desktop notice index. It also covers other
desktop modules and may include their upstream projects' optional components.

The [proofing library](../../crates/docs-proof) now belongs to this workspace.
It uses a local English word list and hyphenation index generated from the
public-domain Moby Hyphenator II. Optional language packs, dictionaries and
patterns have their own credits.

### Command and equation compatibility

Use command IDs for automation. The editor now shows Skaf captions for 438
commands, including their undo history entries. Command search also indexes
the words in the ID. A saved script that compares translated labels as text
may need an update. The registered command IDs and locations are unchanged.

The equation picker still has 222 presets. Use the preset ID for insertion.
The linear input changed for 204 presets. The editor recognizes complete
`\form{...}` recipes and constructs editable equation nodes directly. This
syntax is local to the editor. File interchange continues to use the document
math representation. A client that displays the raw recipe may now show a
constructor instead of a Unicode placeholder.

Five symbol groups now use Unicode ranges and additional individual symbols.
Letter-Like Symbols, Operators, Arrows, Negated Relations and Geometry retain
every earlier character. The groups contain 818 additional entries in total.
Use the character itself to remember a choice because grid positions changed.
A font may lack a glyph for a newly available character.

To compare the picker with a saved Skaf catalog, run these commands at the
workspace root. Keep the earlier snapshot separately. The comparison reads
at most four MiB and checks IDs, labels, order and the equation tree for
each entry using the current limit placement setting.

```sh
cargo xtask generate catalog --check
cargo run --locked --offline --quiet -p skaf-docs-engine --example check_equation_recipes < earlier-catalog.json
```

Create a snapshot for a future comparison with
`cargo run --locked --offline --quiet -p skaf-docs-engine --example catalog_snapshot > current-catalog.json`.

Rust consumers should rebuild against the matching model and editor versions.
Several constructor arguments, fields and enum payloads changed. For example,
read reflections with `Spin::flip_h()` and `Spin::flip_v()`, and use
`Template::nodes()` for the parsed equation. The command and saved-document
compatibility checks do not establish authorship.

### Command help and bibliographies

Use the command ID, parameter keys and error variant in automation. The
editor now describes parameters and validation errors in its own words.
The accepted JSON keys and values are unchanged.

Bibliography rendering uses typed field placements. The public
`CiteStyle::reference_template` description now uses `${Field}` for a
required field and `?[...]` for a group that depends on a nonempty value.
Use `citations::entry` for formatted output. The description is for display.

### Updating Rust callers

Use the table below when moving editor extensions to the current model.
Saved selections still have an `anchor` and a `focus`. The document codecs
continue to write the existing names for block kinds, colors and list styles.

| Task | Current API |
| --- | --- |
| Create a selection | `Selection::new(anchor, focus)`. The active end is `drag.end`. Use `ordered_refs()` for indexing because a drag can run backwards. |
| Address another story | Use `StoryRef::part(key)`. Key zero is distinct from `StoryRef::Body`. |
| Read a block | Use `as_para()` or `as_table()`. Match `Block::Text` and `Block::Grid` when ownership matters. |
| Set line spacing | Use `LineSpacing::fixed` or `LineSpacing::minimum` for points and `LineSpacing::Multiple` for a factor. |
| Set paint | Use `TextColor::explicit` for sRGB and `Fill::solid` for opaque shapes. Flat shape and text fills share `ColorOpacity`. |
| Choose a list | Use `ListKind::marker(c)` for a custom glyph. `ListKind::Bullet` still picks the default for each level. |
| Use a compact choice | Qualify constants such as `Align::Left`. Call `native_name()` for the saved spelling and `ordinal()` for the numeric index. |

### Package review

| Package | Local implementation | Remaining dependencies or inherited code |
| --- | --- | --- |
| `skaf-docs-archive` | ZIP directory checks, read budgets, part access and output | zip and flate2 |
| `skaf-docs-compound` | Compound storage preflight, bounded stream access and writing | cfb and uuid |
| `skaf-docs-office` | Password-protected Word files, package integrity checks and editing restrictions | RustCrypto and local compound storage |
| `skaf-docs-opc` | Office package parts, relationships and content types | Local archive and XML readers |
| `skaf-docs-xml` | Namespace handling, limited pull and tree readers, streaming and XML output | quick-xml tokenizer |
| `skaf-docs-proof` | Spelling, grammar, language packs, dictionary loading and hyphenation | Optional language data, Unicode and encoding libraries |
| `skaf-docs-docbin` | Word 6, 95 and 97–2003 streams, text boxes, tables, sections, fields, tracked changes, drawings and embedded objects | The local import model and compound storage. Unsupported records return an error. |
| `skaf-docs-docx` | WordprocessingML, styles, fields, controls, review markup, charts, diagrams, Word 2003 XML and Flat OPC | The local import model. Some packages support only an unchanged copy. |
| `skaf-docs-drawing` | DrawingML colors, geometry formulas and paths | Shared directly by the editor and the Word reader |
| `skaf-docs-flow` | Shared paragraphs, tables, lists, inline content, images and conversion to and from reader records | Local reader schema |
| `skaf-docs-metafile` | WMF, EMF and EMF+ decoding for document rendering | Some composite paths, embedded files and image effects have limited support |
| `skaf-docs-odf` | OpenDocument package handling, text import and export, and password protection | Local Flow records, RustCrypto, and limited support for custom extensions |
| `skaf-docs-rtf` | RTF text, formatting, pictures, lists, notes and nested tables | Partial support for drawing shapes and dynamic fields |
| `skaf-docs-geom` | Geometry, regions, image probing, DIB handling and raster budgets | Third-party decoders and image assets |
| `skaf-docs-formats` | Text, Markdown, LaTeX, HTML, web archives, spreadsheet recipient lists, media sizing, colors and list helpers | Local Flow, RTF and OpenDocument crates |
| `skaf-docs-fonts` | Face ownership, catalog, user fonts, shaping, bounded font caches, OpenType math and color | Font assets and third-party font libraries |
| `skaf-docs-equations` | Office Math, MathML and LaTeX text conversion | Uses the editor’s equation types and linear notation parser |
| `skaf-docs-model` | Character, paragraph and table properties, SmartArt, WordArt, settings, storage preflight, table operations, review data, IME mapping, EQ fields, graphics, charts, connectors, collation, content controls, fills, image effects, style inheritance, locale numbering and symbol fonts | Document schema, font and Unicode data, and third-party libraries |
| `skaf-docs-layout` | Pagination loop, display records, missing glyph tracking, paragraph proofing, style index lifetime, equation wrapping, East Asian line breaks and spacing, tabs, font handling, vertical sections, fills, justified text, note placement, style fields, text box placement, table layout and page hit testing | Public records, short methods and font preferences still need review |
| `skaf-docs-render` | Raster painting, media cache, color glyphs and a redrawn icon catalog | Visual fidelity of the new artwork needs review |
| `skaf-docs-pdf` | Direct Krilla output, drawing, glyph positioning, media and font caching, imposition, metadata, navigation and tagging | Local metafile reader, registry Krilla 0.8.2 and font fixtures |
| `skaf-docs-engine` | Sessions, undo, table and drawing commands, recovery, safe saves, protection, comparison, revision navigation, citations, mail merge, bookmark extraction, numbered and relative references, property fields, object insertion, attachment extraction, layout caching, keyboard shortcuts, language packs, Read Aloud, search, replacement, printing, template defaults and typing | Shared interfaces, command names and language resources |

The editor and the host and WebAssembly engines use the local DOC and DOCX
codecs. Neither upstream Word reader is a build option. The
`skaf-docs-reader-model` package builds the import schema from Skaf Docs model
sources. The standalone PDF converter uses Skaf's DOCX, XML and ZIP packages
and writes HTML and Markdown directly from its page records.
The import and editor schemas share character formatting, paragraph formatting
and equation nodes. They still differ in some document and drawing records.
The PDF backend uses Krilla 0.8.2 from crates.io. The Docs PDF tests use
Hayro directly from LaurenzV/hayro at the revision pinned in the manifest.
Prepare that dependency with `cargo fetch --locked` before working offline.

Check the resolved package sources with
`cargo tree --locked -p skaf-docs-engine -e normal`. Use the same command
with `--target wasm32-unknown-unknown` for the WebAssembly build.
For the standalone converter use `cargo tree --locked -p skaf-export -e normal,dev`.
Other PDF editor dependencies fall outside these graphs.

### Checking the local Word codecs

Run this check from the workspace root after preparing dependencies.

```sh
cargo xtask check-native-word
```

It checks the lockfile for retired codecs and verifies the local source paths
in the normal dependency trees. It compiles the host editor and engine
and the WebAssembly engine, then runs the Word codec and DOCX integration tests.
It also checks the standalone converter’s runtime and development dependencies
for local codec paths and runs its export tests. It also checks the combined host build,
runtime and development dependencies for Docs and its support packages.
The checks reject `craft`, `wordcraft`, `craft-*` and packages sourced from the original
WordCraft and Craft Libraries Git repositories, including renamed forks.

For external samples, set `SKAF_DOCBIN_CORPUS` to the binary Word fixture
directory and `SKAF_WORD_CORPUS` to the Apache POI and Open XML SDK package
directory. The package checks cover read-only preview, PDF rendering, rejection
of edits and byte-preserving copies. They also exercise `Storage::open_editable_copy`
through a session edit, Save As and reopen. This explicit import requires a new
DOCX, leaves the original untouched and omits VBA and signatures on export.
It refuses encrypted, edit-restricted and preview-only documents. Signature
recognition checks package structure only. It does not verify authenticity.

Set `SKAF_DOCX_CORPUS` to the Apache POI `test-data/document` directory at
revision `fbc525241500155221aab68dbf33749f6874372c` to run the 43-file
DOCX import test. The test in [formats.rs](../../editors/docs/tests/formats.rs)
requires every listed file. It edits a temporary copy through the session,
checks that the source bytes stay intact, and compares body text after
saving and reopening the editable document.

The desktop Word tab offers **Edit a copy** in the read-only banner for eligible
packages. It opens the imported document in a new tab. The source tab still
supports saving an unchanged copy in the original format.

Set `SKAF_WORD_INPUT` to the generated
[interoperability fixture](../../editors/docs/tests/word_interop.rs) to check
editing, saving and reopening separately in a temporary directory.

To check the edited copies in another Office application, set
`SKAF_DOCX_EDIT_OUTPUT` to an existing empty directory when running the
two DOCX editing tests. The tests write each edited copy once and refuse
to overwrite files. They leave out the protected document.

Set `SKAF_DOCX_EXTENDED_CORPUS` and `SKAF_DOCBIN_EXTENDED_CORPUS` to the same
Apache POI directory to include 60 more DOCX samples and the 158 binary files
in [the fixture list](../../crates/docs-docbin/tests/poi.txt). The binary test
also checks DOCX conversion and compares body text after reopening. Two files
with embedded objects also check the payload bytes and the location of
picture bookmarks and header objects. Of the 158 files, 139 must open, three
must ask for a password and 16 must fail as damaged inputs. The damaged
set includes Fuzzed.doc and three minimized fuzzer cases that the prior
fallback accepted despite inconsistent formatting or offsets. These tests do not verify
pixel-level rendering or preservation of every formatting property.

For a local build use `cargo build --locked -p skaf-docs`. Run just the DOCX
integration suite with `cargo test --locked -p skaf-docs-docx --test it`.

The [Office package reader](../../crates/docs-office/src/lib.rs) checks the password
before loading the document stream. It verifies Agile package integrity before
returning the document. Older Standard AES and binary Word formats lack this
integrity check. New encrypted package saves use Agile.

### Regenerate document data

Run `cargo xtask generate --help` from the workspace root. Each command below
rebuilds its files. Add `--check` to compare the result without writing files.
Normal builds use the existing tables. Only the catalog command compiles the
Docs engine, so prepare its dependencies before running that command offline.

| Command after `cargo xtask generate` | Input |
| --- | --- |
| `catalog` | Local command registry, alternate entry points and unavailable host actions |
| `code-pages` | Windows, Mac Roman and DOS tables from the locked Rust dependencies |
| `english files.zip` | [Moby Hyphenator II](../../crates/docs-proof/README.md#english-data) |
| `vertical-orientation VerticalOrientation.txt` | [Unicode 18 vertical orientation](https://www.unicode.org/Public/18.0.0/ucd/VerticalOrientation.txt) |
| `twin-metrics times.ttf Blocks.txt` | Licensed regular Times New Roman from Word for macOS and [Unicode 18 blocks](https://www.unicode.org/Public/18.0.0/ucd/Blocks.txt) |
| `cjk-symbols styles.html` | [CSS Counter Styles Level 3, July 2021](https://www.w3.org/TR/2021/CR-css-counter-styles-3-20210727/) |
| `hindi-numbers hi.xml` | [CLDR 48 Hindi numbering rules](https://raw.githubusercontent.com/unicode-org/cldr/release-48/common/rbnf/hi.xml) |
| `math-keywords utn28.pdf` | [Unicode Technical Note 28, version 3.3](https://www.unicode.org/notes/tn28/UTN28-PlainTextMath-v3.3.pdf) and the [keyword list](../../crates/docs-model/tools/math-keywords.txt) |
| `symbol-fonts symbol.txt n4384.pdf` | [Adobe Symbol](https://www.unicode.org/Public/MAPPINGS/VENDORS/ADOBE/symbol.txt) and [Unicode N4384](https://www.unicode.org/wg2/docs/n4384.pdf) |

Supply local paths for the inputs. The two PDF commands use Poppler’s
`pdftotext` on the command line. The line-height generator reads the font’s
character map with Rust and combines it with Unicode block rules. Keep the
font file outside the repository.

### Language downloads

The native pack manager uses the Skaf/Docs data folder. It can reuse an existing
Craft Fonts profile, including its download setting and installed dictionaries.
Set `SKAF_DOCS_PACK_STORE` to choose a different root. A user can allow downloads
in File › Options › Language. Commands cannot enable them.

The default catalog still comes from the craft-i18n release service. Docs
checks its pinned SHA-256 digest, verifies each archive against the catalog,
and stages it before replacing an installed pack. Downloaded dictionaries and
their licence files remain together. For testing only, `SKAF_DOCS_PACK_INDEX`
selects a separate catalog cache and **disables the release pin**. Set it
only for a trusted catalog. The old `CRAFT_FONT_STORE` and
`CRAFT_LANGUAGE_PACK_INDEX` variables are fallbacks.

### Import codecs

The binary reader converts Word 97 table lists that number one item per
cell down each column to editable lists with independent starting values.
A later change to the number of rows may require adjusting the start of
the next column. The converter limits generated list definitions to 4,096.

The [text codec](../../crates/text-codecs) borrows valid UTF-8 during plain
text import and streams UTF-16 words into the output string. The [HTML reader and writer](../../crates/docs-formats/src/html.rs)
handle pages, fragments and formatted clipboard text. The reader processes
tokens in order, uses `markup5ever` for named character references, and
limits input size, nesting, table expansion and CSS matching work. The
document import functions return an error if the source, structure or CSS
work budget is exceeded. The [web archive reader](../../crates/docs-formats/src/mht.rs)
indexes MIME parts and resolves embedded images locally. The separate PDF
editor still uses its pinned HTML library and the local MIME adapter.

### LaTeX

The [local reader and writer](../../crates/docs-formats/src/latex.rs) handle
article text, headings, lists, references, tables, code and equations.
They use the shared flow and document types and the math converter. The reader
does not execute TeX, expand user macros or load external files.

File import rejects input over 32 MiB before or after decoding. Nested readers
share a 128 MiB accounting limit on paragraph structures, inline capacity
and repeated titles. This is a complexity limit, not a cap on process memory.
The lower-level parser can return partial content with a warning. Export
checks link destinations and escapes text separately from literal code.

### Spreadsheet recipient lists

The [spreadsheet readers](../../crates/docs-formats/src/sheet) handle BIFF8
XLS workbooks, XLSX and XLSM packages, and OpenDocument spreadsheets. They
read cached cell values and skip formula evaluation, macros and external links.
The ZIP importer checks the directory count before opening the package, rejects
ambiguous part names and limits each requested part to 128 MiB and all requested
parts to 256 MiB. An XLS workbook stream can be at most 128 MiB. Sheet names
are matched exactly first, then without regard to ASCII case.

### Legacy text encoding

The document model uses a fixed [code-page table](../../crates/code-pages/src/encoding.bin)
for Windows, Mac Roman and DOS text. Regenerate it with
`cargo xtask generate code-pages`. The generator handles Windows-1252 controls,
Hebrew holam haser for vav and unassigned IBM720 slots. DOS glyph selection is
separate from document text decoding. The [symbol font mappings](../../crates/docs-model/src/symbol_fonts.rs)
resolve legacy font codes, including private-use characters.

### Resource management

Replacement commands check a shared budget of 128 MiB and 8,388,608
replacement steps before editing the document. Print jobs allow at most
5,000 pages including copies. Range processing merges overlaps and applies
the page filter before expanding the final list. Template changes queued by
macros retain the styles and numbering they need without retaining body text
or embedded media.

Clone a `FaceRef` when an object must retain a font. Borrow it for lookups.
The reference and `word::Resolved` no longer implement `Copy`. A reference
returned by `FaceRef::get` lives as long as the borrowed handle. Layouts can
continue drawing after a font is removed, and the last owner releases its data.
The engine keeps a registration for the lifetime of each document and its undo
snapshots. Open documents still share one catalog. If two files request the same
family and style, the first available face wins.

- Read Aloud streams a paragraph through a 1,200-character buffer. Its native
  worker cancels stale output after a seek or document change. Speech Dispatcher
  uses a local client with bounded reply lines and timeouts.
- Picture insertion checks the 200 MiB image limit before allocating decoded
  Base64 output. File imports also enforce the limit while reading.
- Embedded fonts share a 256 MiB decoded budget per document. When the next
  font exceeds the remaining budget, the reader skips it and any later fonts.
- Spreadsheet recipient imports count gaps when enforcing the limit of two
  million cell positions. They allow up to 64 MiB of text.
- The Word 97–2003 adapter checks the declared character counts of unencrypted
  files before decoding. It rejects totals beyond twice the WordDocument stream
  size or 67,108,864 characters, whichever is smaller. The codec handles encrypted
  headers and earlier Word versions.
- Recovery checks JSON nesting and byte limits in the same pass as decoding.
  Compound-file readers check for oversized or cyclic allocation tables before
  opening streams.

Run `cargo run --locked -p skaf-docs-docx --example measure_bridge` to measure
model conversion for 2,000 paragraphs and an 8 MiB media part. The example
checks media identity and ownership after every round trip. It excludes ZIP
processing, XML parsing, layout and painting.

## Comparing documents

Use `review.compare` to compare snapshots or `review.combine` to keep
pending deletions. The result includes `notHonoured`. Check it before
treating the result as a complete comparison.

- Set `fields` to `true` to track edits to inline instructions and results.
  With `false`, paired inline fields keep their original values. Wrapped
  fields and some table structure changes require a fallback.
- Set `headersFooters` to `true` to include the content of matching
  header and footer slots. The sections must have the same link structure.
- Set `textBoxes` to `true` to track text changes in standalone body
  frames or `false` to preserve their text. The frames must be at the
  same paragraph and object positions. Linked, nested, grouped or
  unmatched frames fall back to comparing the drawing anchors.
- Set `moves` to `true` to link unique whole text paragraphs moved
  across a retained paragraph. Repeated labels, partial moves and
  paragraphs containing objects are left as separate edits.
- Set `comments` to `true` to compare text in existing comment threads.
  The IDs, author, parent and resolution status must correspond. New
  or mismatched threads are reported in `notHonoured`. Unmatched
  incoming markers are filtered before comparing the text.
- Large comparisons share a work limit. Once it is reached, the result
  can mark a whole range as replaced even if some text is unchanged.

## Replacing a saved document

The [save code](src/io/safe_save.rs) stages the new file beside the
destination and checks its identity before installation on Unix and
on Windows volumes that supply file IDs. A network volume can require an
in-place update. When this fallback is enabled, the engine keeps the old
bytes in a backup until it verifies the write. A failed check before
writing must leave the destination alone. If recovery cannot safely
choose a version, preserve both files and use the paths in the error.

## Application identity

New documents and exports identify the application as Skaf Docs. The
[interoperability constants](../../crates/docs-model/src/interop.rs) preserve
the shared readers’ keys for embedded parts, themes and original settings.
Older templates and Fit One Page data are accepted on input.

The engine uses `SKAF_DOCS_REGION` for a locale override and
`SKAF_DOCS_SPEECH=off` to disable speech. Set `SKAF_DOCS_PROFILE_DIR` to an
absolute directory to keep recovery files under its `recovery` subdirectory.
Changing the profile does not move existing recovery files.

## Local changes

- The [model](../../crates/docs-model) and [commands](src/cmd) support
  editable 3D charts and preserve embedded workbook references. The
  [DOCX adapter](../../editors/docs/src/charts.rs) writes native chart
  groups and synchronizes workbook values with chart caches.
- The engine supports crop-aware picture edits, generated image cleanup,
  layout previews and prepared edits with undo. Layout can refresh a
  single body paragraph and reflow text around floating objects.
- The [layout](../../crates/docs-layout) and [PDF writer](../../crates/docs-pdf)
  distinguish dot-dash and dot-dot-dash underlines. The editor uses
  `DisplayOptions::link_color` for on-screen links without changing saved
  documents or exported PDFs.

After [preparing dependencies](../../vendor/MAINTENANCE.md), run the engine,
format and editor tests from the workspace root.

```sh
cargo test --locked -p skaf-docs -p 'skaf-docs-*'
```

The tests support builds with or without optional hyphenation tables.
The standard tests cover English spelling and manual hyphenation without external data.
To check optional data, set `SKAF_DOCS_LANGUAGE_DIR` to a checkout of
[craft-i18n](https://github.com/storytold/craft-i18n/tree/02f5956811881daad9ea25c87501671b1e140a97)
before running Cargo.

The fallback and PDF tests use unmodified variable fonts from Google Fonts
at revision `ba5b6e57f9ba58c967fbe54dafb5eaa12fcc77c9`.
[Noto Sans Thai](https://github.com/google/fonts/tree/ba5b6e57f9ba58c967fbe54dafb5eaa12fcc77c9/ofl/notosansthai)
and [Noto Sans Lao](https://github.com/google/fonts/tree/ba5b6e57f9ba58c967fbe54dafb5eaa12fcc77c9/ofl/notosanslao)
are test fixtures only. Each font has its OFL license alongside it.
