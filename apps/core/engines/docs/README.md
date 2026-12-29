# Skaf Docs engine

[Skaf Docs](../../crates/docs-controller) uses this crate for editing sessions, commands,
undo, file I/O and export. The supporting packages in [crates](../../crates)
include the [document model](../../crates/document), [layout](../../crates/layout),
[page rendering](../../crates/page-render) and [PDF export](../../crates/pdf-export).
Edit these sources directly. Dependency preparation does not generate them.

The [third-party notices](NOTICE) include source and asset credits for the
engine and its supporting crates. The [MIT license](LICENSE-MIT) and
[Apache license](LICENSE-APACHE) accompany the source. The [bundled fonts](../../assets/fonts)
include their Open Font License texts.

## Defaults and compatibility

The [typing tests](src/tests/typing.rs) cover default AutoCorrect and stored exceptions. The [font store](../../crates/font-store) owns discovery, fallback and cache limits. Missing fonts can change line breaks, page counts and equation sizes when opening a document.

For Rust callers, `MATH_SUBSTITUTES` and `INITIAL_CAPS_EXCEPTIONS` remain available as empty slices. Use `resolve_math` for font selection and the AutoCorrect options for stored exceptions. Older macros can select the default Skaf Docs theme using its previous identifier.

Persist command IDs, equation preset IDs and symbol characters for automation. Complete `\form{...}` input creates editable equation nodes. The recipe belongs to the editor. File interchange uses the document math representation.

Use `cargo xtask generate catalog --check` to verify the generated catalog. To compare picker compatibility against a previous build, save the earlier `catalog_snapshot` example output and feed it to the `check_equation_recipes` example in `skaf-docs-engine`.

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

### Local Word codecs

Run `cargo xtask check-native-word` for the local codec dependency, build and test checks. The [check implementation](../../xtask/src/native_word.rs) owns the package lists and supported targets. The [workspace manifest](../../Cargo.toml) and `cargo tree --locked -p skaf-docs-engine` show current dependencies.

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
DOCX import test. The test in [formats.rs](../../crates/docs-controller/tests/formats.rs)
requires every listed file. It edits a temporary copy through the session,
checks that the source bytes stay intact, and compares body text after
saving and reopening the editable document.

The desktop Word tab offers **Edit a copy** in the read-only banner for eligible
packages. It opens the imported document in a new tab. The source tab still
supports saving an unchanged copy in the original format.

Set `SKAF_WORD_INPUT` to the generated
[interoperability fixture](../../crates/docs-controller/tests/word_interop.rs) to check
editing, saving and reopening separately in a temporary directory.

To check the edited copies in another Office application, set
`SKAF_DOCX_EDIT_OUTPUT` to an existing empty directory when running the
two DOCX editing tests. The tests write each edited copy once and refuse
to overwrite files. They leave out the protected document.

Set `SKAF_DOCX_EXTENDED_CORPUS` and `SKAF_DOCBIN_EXTENDED_CORPUS` to the same
Apache POI directory to include 60 more DOCX samples and the 158 binary files
in [the fixture list](../../crates/docbin/tests/poi.txt). The binary test
also checks DOCX conversion and compares body text after reopening. Two files
with embedded objects also check the payload bytes and the location of
picture bookmarks and header objects. Of the 158 files, 139 must open, three
must ask for a password and 16 must fail as damaged inputs. The damaged
set includes Fuzzed.doc and three minimized fuzzer cases that the prior
fallback accepted despite inconsistent formatting or offsets. These tests do not verify
pixel-level rendering or preservation of every formatting property.

For a local build use `cargo build --locked -p skaf-docs`. Run just the DOCX
integration suite with `cargo test --locked -p docx --test it`.

The [Office package reader](../../crates/office/src/lib.rs) checks the password
before loading the document stream. It verifies Agile package integrity before
returning the document. Older Standard AES and binary Word formats lack this
integrity check. New encrypted package saves use Agile.

### Regenerate document data

Run `cargo xtask generate --help` from the workspace root. Each command below
rebuilds its files. Add `--check` to compare the result without writing files.
Normal builds use the existing tables. Only the catalog command compiles the
Docs engine, so prepare its dependencies before running that command offline.

The [generator help](../../xtask/src/generate.rs) lists arguments. Obtain the source data before running a generator:

- [Moby Hyphenator II](../../crates/proof/README.md#english-data) for English.
- [Unicode vertical orientation](https://www.unicode.org/Public/18.0.0/ucd/VerticalOrientation.txt) for vertical layout and [Unicode blocks](https://www.unicode.org/Public/18.0.0/ucd/Blocks.txt) for twin metrics. The latter also needs a licensed regular Times New Roman font from Word for macOS. Keep the font outside the repository.
- [CSS Counter Styles](https://www.w3.org/TR/2021/CR-css-counter-styles-3-20210727/) for CJK symbols and [CLDR Hindi numbering rules](https://raw.githubusercontent.com/unicode-org/cldr/release-48/common/rbnf/hi.xml) for Hindi.
- [Unicode Technical Note 28](https://www.unicode.org/notes/tn28/UTN28-PlainTextMath-v3.3.pdf) and the [keyword list](../../crates/document/tools/math-keywords.txt) for math keywords.
- [Adobe Symbol mapping](https://www.unicode.org/Public/MAPPINGS/VENDORS/ADOBE/symbol.txt) and [Unicode N4384](https://www.unicode.org/wg2/docs/n4384.pdf) for symbol fonts.

The PDF inputs require Poppler's `pdftotext`.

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
text import and streams UTF-16 words into the output string. The [HTML reader and writer](../../crates/formats/src/html.rs)
handle pages, fragments and formatted clipboard text. The reader processes
tokens in order, uses `markup5ever` for named character references, and
limits input size, nesting, table expansion and CSS matching work. The
document import functions return an error if the source, structure or CSS
work budget is exceeded. The [web archive reader](../../crates/formats/src/mht.rs)
indexes MIME parts and resolves embedded images locally. The separate PDF
editor still uses its pinned HTML library and the local MIME adapter.

### LaTeX

The [local reader and writer](../../crates/formats/src/latex.rs) handle
article text, headings, lists, references, tables, code and equations.
They use the shared flow and document types and the math converter. The reader
does not execute TeX, expand user macros or load external files.

File import rejects input over 32 MiB before or after decoding. Nested readers
share a 128 MiB accounting limit on paragraph structures, inline capacity
and repeated titles. This is a complexity limit, not a cap on process memory.
The lower-level parser can return partial content with a warning. Export
checks link destinations and escapes text separately from literal code.

### Spreadsheet recipient lists

The [spreadsheet readers](../../crates/formats/src/sheet) handle BIFF8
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
separate from document text decoding. The [symbol font mappings](../../crates/document/src/symbol_fonts.rs)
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
- [Recipient import limits and sparse-workbook tests](src/cmd/mailings/recipients.rs) define how cell positions and text are counted.
- The Word 97–2003 adapter checks the declared character counts of unencrypted
  files before decoding. It rejects totals beyond twice the WordDocument stream
  size or 67,108,864 characters, whichever is smaller. The codec handles encrypted
  headers and earlier Word versions.
- Recovery checks JSON nesting and byte limits in the same pass as decoding.
  Compound-file readers check for oversized or cyclic allocation tables before
  opening streams.

Run `cargo run --locked -p docx --example measure_bridge` to measure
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
[interoperability constants](../../crates/document/src/interop.rs) preserve
the shared readers’ keys for embedded parts, themes and original settings.
Older templates and Fit One Page data are accepted on input.

The engine uses `SKAF_DOCS_REGION` for a locale override and
`SKAF_DOCS_SPEECH=off` to disable speech. Set `SKAF_DOCS_PROFILE_DIR` to an
absolute directory to keep recovery files under its `recovery` subdirectory.
Changing the profile does not move existing recovery files.

## Verification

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
