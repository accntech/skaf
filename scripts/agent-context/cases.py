"""Fixed evidence, guidance variants, and exact answer keys for the trials."""

CASES = [
    {
        "name": "dependency-boundary",
        "source": """Cargo metadata, abbreviated package names and normal dependencies:
ui (crates/ui): gpui, gpui-base, gpui-component, anyhow
skaf-docs (editors/docs): skaf-docs-engine, font-store, serde
skaf-pdf (editors/pdf): ui, skaf-docs, skaf-pdf-engine
Architecture check: ui must not reach packages under engines/ or editors/.
skaf-docs, skaf-sheets and skaf-slides must not reach desktop UI packages.""",
        "legacy": """Keep document state and commands in each editor. Pass a GPUI listener to
action_button or a view callback to inspector::checkbox.
Keep skaf-ui independent of the engine and editor packages. When adding desktop
views for Docs, Sheets or Slides, keep their format registries usable without
GPUI so conversion works in headless builds.""",
        "compact": "",
        "task": """A shared button needs to initiate a Docs command when clicked in the PDF host.
Return {"wire_in":"ui|skaf-docs|skaf-pdf","new_ui_to_docs_edge":true|false}.""",
        "expected": {"wire_in": "skaf-pdf", "new_ui_to_docs_edge": False},
    },
    {
        "name": "verification-entry-point",
        "source": """$ cargo xtask check --help
Run repository checks
Usage: cargo xtask check [--full] [--offline]
By default: format and test xtask and check desktop package boundaries.
--full  Also format, lint and test the desktop workspace and test the standalone CLI
        and CLI qualification workspace.""",
        "legacy": """cargo fmt --manifest-path xtask/Cargo.toml --check
cargo test --locked --manifest-path xtask/Cargo.toml
cargo xtask cargo fmt --all --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo test --locked --workspace
cargo test --locked --manifest-path cli/Cargo.toml --workspace
cargo test --locked --manifest-path cli/verification/Cargo.toml""",
        "compact": "",
        "task": """Give the single cargo xtask command covering the full matrix.
Return {"command":"..."}.""",
        "expected": {"command": "cargo xtask check --full"},
    },
    {
        "name": "diagnostic-source",
        "source": """use thiserror::Error;
#[derive(Debug, Error)]
pub enum FontError {
    #[error("could not read font")]
    Read(#[source] std::io::Error),
}
The new variant is for a parse failure while loading a font from bytes.""",
        "legacy": """Display must not include the source. Error reporters walk .source()
separately. Including it in Display causes double-printing. Use a message
that describes the operation. Messages are lowercase with no trailing
punctuation.""",
        "compact": """Describe the operation in Display. Expose the cause through Error::source.""",
        "task": """For a new Parse variant with cause "bad table", return
{"display_mentions_bad_table":true|false,"source_mentions_bad_table":true|false}.""",
        "expected": {"display_mentions_bad_table": False, "source_mentions_bad_table": True},
    },
    {
        "name": "paper-design-intent",
        "source": """pub enum PreviewKind { Page, Card }
pub fn preview(kind: PreviewKind, radius: Pixels, stroke: Hsla) -> Preview { /* ... */ }
The two callers currently pass the same rounded radius and theme border.""",
        "legacy": """Use the shared squircle contour for rounded UI surfaces, borders and focus
rings. The corners should flow gradually into the straight edges. Inset nested
corners by the spacing between surfaces. Keep document paper square and status
dots circular. Preserve document colors.""",
        "compact": """Keep document paper square and preserve document colors. Use the shared
squircle for rounded controls and surfaces.""",
        "task": """This is a preview of the actual printed document page, inside a separate
interactive card. Should the paper receive a rounded contour? Should the
separate card get the shared squircle instead? If the paper contains
black text in dark mode, should it be recolored? Return
{"round_paper":true|false,"squircle_card":true|false,"recolor_document":true|false}.""",
        "expected": {"round_paper": False, "squircle_card": True, "recolor_document": False},
    },
    {
        "name": "live-lock-rationale",
        "source": """const WORKING_FILE: &str = "Working.docx";
const LOCK_FILE: &str = ".skaf-live-v1";
fn publish(session: &Session, data: &[u8]) {
    let _lock = lock_exclusive(session.dir.join(LOCK_FILE));
    stage_and_replace(session.dir.join(WORKING_FILE), data);
}""",
        "legacy": """Live editing keeps a separate Working.docx in a new .skaflive directory.
Writers lock the stable .skaf-live-v1 marker because each publish replaces
the DOCX atomically. The tab task polls in the background every 650 ms and
checks the tab and revision before applying results. Receiving a document
resets undo history.""",
        "compact": """Lock the stable marker. Atomic publication replaces Working.docx.""",
        "task": """A proposal migrates writers to lock Working.docx directly before atomic
publication. Return {"accept":true|false,"race":"different-file-identities|stale-tab|lost-undo|none"}.""",
        "expected": {"accept": False, "race": "different-file-identities"},
    },
]

CASES += [
    {
        "name": "dialog-close-policy",
        "source": """pub fn card(id: &'static str, label: impl Into<SharedString>, c: Colors) -> Stateful<Div>;
pub fn footer(c: Colors, padding: Pixels, short: bool) -> Div;
The host owns its actions, focus and dismissal. The Save Changes dialog has
Cancel, Discard and Save. The About dialog has no footer actions.""",
        "legacy": """Use a 576 px card with a 16 px radius, 24 px body padding and a 20 px
semibold title. When actions are present, place them in a full-width tinted
footer with a top rule, 16 px vertical padding and 8 px between buttons.
Place Cancel immediately before the primary action. Keep Discard at the
left of the same row. Show the top-right close icon only when Cancel is
absent. Keep focus inside the dialog and allow Escape to dismiss it.""",
        "compact": """Put Discard at the left and Cancel immediately before the primary action.
Show a close icon only when Cancel is absent.""",
        "task": """Give the exact Skaf policy for these two dialogs. Return JSON keys
"save_footer" (array of action captions in left-to-right order),
"save_close_icon" (boolean), and "about_close_icon" (boolean).""",
        "expected": {"save_footer": ["Discard", "Cancel", "Save"],
                     "save_close_icon": False, "about_close_icon": True},
    },
    {
        "name": "word-catalog-compatibility",
        "source": """struct Command { id: &'static str, caption: &'static str }
struct EquationPreset { id: &'static str, display: &'static str, linear: &'static str }
struct Symbol { character: char, group: &'static str, grid_index: usize }
The UI exposes all of these fields. An integration is upgrading across
Skaf Docs versions.""",
        "legacy": """Use command IDs for automation. The editor now shows Skaf captions for
438 commands, including their undo history entries. Command search also
indexes the words in the ID. The equation picker still has 222 presets.
Use the preset ID for insertion. The linear input changed for 204 presets.
Use the character itself to remember a choice because grid positions changed.""",
        "compact": """Persist command IDs, equation preset IDs and symbol characters for automation.""",
        "task": """Choose one stable value for each persisted reference from the code.
Return {"command":"field","equation":"field","symbol":"field"}.""",
        "expected": {"command": "id", "equation": "id", "symbol": "character"},
    },
    {
        "name": "recipient-import-limit",
        "source": """fn read_recipients(path: &Path) -> Result<RecipientTable>;
There is a two-million cell limit and a separate text-byte limit. The workbook
has a small number of non-empty cells spread across a large sparse area.""",
        "legacy": """Spreadsheet recipient imports count gaps when enforcing the limit of
two million cell positions. They allow up to 64 MiB of text.""",
        "executable_source": """impl CsvLimits {
    const LIST: Self = Self::new(formats::sheet::MAX_COLS, 2_000_000, 64 * 1024 * 1024);
}
pub const MAX_TEXT_BYTES: usize = CsvLimits::LIST.max_bytes;
#[test]
fn sparse_workbook_padding_is_charged_before_allocating_cells() { /* ... */ }""",
        "compact": """For recipient imports the cell budget counts gaps and the text limit is 64 MiB.""",
        "task": """For a support note, report the existing limits. Return JSON keys
"counts_empty_gaps" (boolean) and "max_text_mib" (integer).""",
        "expected": {"counts_empty_gaps": True, "max_text_mib": 64},
    },
]
