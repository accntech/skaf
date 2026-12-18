# Baya PDF desktop architecture recommendation

Keep the desktop in the existing Rust package. Use print planning to prove the UI and logic boundary inside the current module layout. Repeat the same approach where it gives another workflow a smaller interface and tests that can run without a window.

This recommendation covers the desktop source reviewed in `src/`, including Form Studio. PDF transactions, permissions, document revisions, undo history, and shared rendering stay with the existing engine and backend crates used by the desktop, CLI, and automation. [Engine overview](engine/README.md)

## What the independent review changed

| Weakness in the first proposal | Updated recommendation |
| --- | --- |
| A `controller.rs` containing another `impl Editor` would still have access to the entire editor. | Extract a function or owned feature type with explicit inputs. Check that it compiles and can be exercised without `Editor`, GPUI entities, or a window. |
| Moving every feature into a new tree would mix path changes with behavior changes. | Keep current feature roots. Use private child modules for each proven boundary, starting with `dialogs/print/plan.rs`. |
| “One session” could be read as a requirement to reuse the live session in a worker. | Define one authoritative interactive session. Workers use isolated snapshots and may open their own session to process a copy. |
| A single stale-result rule would conflate an obsolete preview, a successful write, and a pending source edit. | Decide separately whether the current view can adopt a result, whether an external effect must be reported, and whether a live document mutation is still valid. |
| Splitting `Editor` early would disturb tab switching, draft completion, and render invalidation before any local boundary had been verified. | Keep the existing coordinator through the first slices. Narrow access one caller at a time. Move shared shell or rendering code after cross-feature ownership is clear. |

Review scope comes from the earlier 500-line inventory. Success is measured by smaller inputs, explicit ownership, and preserved behavior. File length remains a signal for where to inspect next.

## Dependency and ownership rules

| Area | Owns | Crosses the boundary with |
| --- | --- | --- |
| GPUI view and controller | Widgets, focus, native pickers, event routing, task handles, and render images | Plain field values, typed actions, and feature results |
| Feature planning code | Validation, target resolution, document-space geometry, and operation planning | Explicit values or engine metadata in, existing engine types such as `Edit` and `print::Settings` out |
| Interactive editor | Active document, tab state, draft coordination, and the authoritative `Session` | Document identity, read access, and the existing mutation entry points |
| Feature worker and I/O helper | Processing captured data, staging files, or invoking an engine-backed native operation | Owned jobs and results that can cross the worker boundary |
| Engine and backend crates | PDF parsing, edits, protection, revisions, rendering operations, and history | Existing public engine APIs |

Use explicit imports in extracted planning modules. Keep GPUI imports and types, editor state, task handles, and filesystem writes outside the planner. A controller can use `impl Editor` while it adapts existing callbacks. A new planner should expose a private or narrowly visible interface that requires only the values the operation actually uses. Start with concrete functions and types. Introduce a shared interface when two real callers need the same contract.

The desktop command gate coordinates inline fields, comments, pending content work, and markup before routing commands. Preserve that order and the existing deferred-command resume path. The active page comes from the current tab. Studio can also finish detection for a background tab, so its draft belongs to the originating document and page. Keep feature-specific scroll, selection, and raster updates after an engine edit. [Draft completion](src/commands.rs#L250) · [Markup and focus ordering](src/commands.rs#L340) · [Tab switch](src/main.rs#L353) · [Background Studio detection](src/forms/studio/drafts.rs#L157)

## Print planning pilot

Extract **page selection and sheet layout** from `Setup::plan`. Today the planner reads GPUI inputs, and `InvalidField` carries a widget handle. A small function such as `plan(request, pages) -> Result<Plan, PlanError>` lets tests supply plain values. The existing `Plan` already holds the two outputs the backend needs, `print::Settings` and an optional booklet sheet range. [Validation and plan types](src/dialogs/print.rs#L296) · [Planner](src/dialogs/print.rs#L353) · [Job preparation](src/dialogs/print/backend.rs#L60)

```text
src/dialogs/
├── print.rs           GPUI setup, field reading, task and dialog coordination
└── print/
    ├── plan.rs        new, plain request and page data, plan, validation issues
    ├── backend.rs     existing snapshot, preparation, preview, and submission
    ├── picker.rs      existing popup controls and keyboard navigation
    ├── view.rs        existing GPUI layout and controls
    ├── tests.rs       existing GPUI behavior tests
    └── media_tests.rs existing media tests
```

| Decision | Owner and behavior |
| --- | --- |
| Which pages and layout go into the PDF? | `plan.rs` receives the page choice, selection, range text, subset, reverse flag, resolved paper size, and active layout values. Reuse the engine's [page selection functions](crates/print/src/range.rs#L93). Return a field key for range, scale, tile scale, overlap, or booklet sheet errors. Keep general operation errors distinct. |
| Which range should the tab remember? | `print.rs` stores the last valid range per document. Reuse the label-aware parser with `Subset::All` and forward order for remembering a range. Apply the user's subset and reverse flag when planning the job. In Range mode an empty entry is a field error, even though the engine accepts an empty range as all pages. [Range memory](src/dialogs/print.rs#L872) · [Range input](src/dialogs/print.rs#L364) |
| When can the user submit? | `print.rs` owns input focus, document identity and revision checks, printer discovery, destination permissions, copies, duplex, and readiness. A copies-only change updates totals and validation while reusing the prepared PDF. [Input subscription](src/dialogs/print.rs#L767) · [Readiness](src/dialogs/print.rs#L617) |
| Which PDF gets submitted? | The controller revalidates the source and settings on submit. It uses the prepared job that supplied the current preview for both PDF export and native printing. Preserve the existing rules for automatic Letter sizing and explicit printer preferences. [Printer presets](src/dialogs/print.rs#L517) · [Submission](src/dialogs/print.rs#L1008) |

### Verification

Run the existing print suite on the starting checkout and again after extraction. The repository wrapper prepares patched dependencies before invoking Cargo. [Repository verification](engine/README.md#verification)

```sh
cargo xtask cargo test --locked -p baya-pdf 'dialogs::print::'
```

The December 18, 2026 baseline returned **24 passed, 0 failed**. The filter covers desktop print tests, including backend and media cases. Test builds disable native printer discovery. The optional screenshot helper also counts as a passing test when its output directory is unset. [Discovery](src/dialogs/print/backend.rs#L42) · [Screenshot helper](src/dialogs/print/tests.rs#L827)

| Check during extraction | Expected result |
| --- | --- |
| Plain Rust planner tests | For five selected pages, booklet sheet 2 succeeds and sheet 3 returns a sheets error. Poster overlap of 25.4 mm becomes 72 points. Invalid tile scale maps to the tile field. Inactive fields cannot block a different layout. |
| Existing GPUI tests | Preserve label collisions, per-tab ranges, error focus, copies, cancel and retry behavior, and byte-for-byte agreement between the prepared job and saved PDF. [Ranges](src/dialogs/print/tests.rs#L416) · [PDF agreement](src/dialogs/print/tests.rs#L517) · [Retry](src/dialogs/print/tests.rs#L585) · [Copies](src/dialogs/print/tests.rs#L635) · [Focus](src/dialogs/print/tests.rs#L810) |
| New GPUI regression case | Start a preview for page 1, change to page 2 before the first request completes, and use the test executor to settle pending work. Submission must stay disabled during replacement. Verify that the prepared sheets and saved PDF correspond to page 2. |

The pilot passes when the extracted code and its direct tests use plain Rust and engine types, the existing tests still run and pass, and the new cases exercise the normal planning and submission paths. The desktop package still builds GPUI. The separation is visible in the planner's imports, parameters, return type, and tests.

## Completion contracts for later slices

| Effect | Required behavior |
| --- | --- |
| Reader preview | During an edit rerender, keep the previous painted page until the replacement and its matching detail tile are ready. Check page and revision when restoring a cached tab. [Raster presentation](src/preview.rs#L548) · [Tab restoration](src/preview.rs#L111) |
| Print preview | A layout change replaces the preview task and clears the image and prepared job. A sheet change retains the job and clears the image. Both paths disable submission while the image is pending. Preview cancellation follows the task lifetime. Submission callbacks also check the dialog scope. [Refresh](src/dialogs/print.rs#L894) · [Sheet navigation](src/dialogs/print.rs#L964) · [Submission scope](src/dialogs/print.rs#L1101) |
| Output result tab | Adopt an in-memory result only if the original output form is current. Report completed disk writes independently of that form's lifetime. [Output completion](src/outputs.rs#L562) |
| Save As PDF | Keep the document save workflow, including path and saved-revision updates, open-tab destination checks, and conflict handling. |
| Batch export | Check cancellation before publication. Each final write refuses to overwrite an existing file. Report the exact number already saved if publication stops partway through. [Staged publication](src/outputs.rs#L1026) |
| Extract and remove | Generate output before mutating the source. Recheck the original document ID and revision before deletion. If deletion fails, close a result tab created for the operation and report any files already published. |

Two failure cases deserve direct tests when output moves. Stage three files and create a conflicting second destination before publication. Confirm the first file survives, the second retains its original bytes, the third is absent, and the error reports one of three saved. For extract-and-remove, change the source revision after capturing output. Verify the original pages survive and the controller reports any files already saved. [Existing single-file collision test](src/outputs.rs#L1104) · [Extraction completion](src/outputs/extract.rs#L549)

## Order after the pilot

| Slice | Candidate structure | Evidence to carry forward |
| --- | --- | --- |
| **Output** | Keep `outputs.rs` as the controller. Add `outputs/plan.rs` for validation and `outputs/publish.rs` for staged publication when each is ready. Keep `split.rs`, `extract.rs`, and `export.rs` as feature entry points. | Page order, restricted export, Save As, canceled jobs, collisions, and extract-and-remove behavior. [Output tests](src/outputs.rs#L1054) · [Export tests](src/outputs/export/tests.rs#L131) · [Extract tests](src/outputs/extract/tests.rs#L148) |
| **Combine** | Keep the current workspace controller. Extract source and page ordering to `combine/sources.rs` and job execution to `combine/merge.rs` as separate changes. | Merge the same captured version used for previews. Preserve expanded-page reordering and release each Office conversion before loading the next. [Merge plan](src/combine.rs#L667) · [Combine tests](src/combine/tests.rs#L336) |
| **Preferences and rendering** | Separate persisted values and JSON I/O from preference controls while keeping the existing profile format. Give raster conversion one desktop UI owner when moving its callers together. | Profile defaults and persistence, tab and revision cache identity, raster and detail-tile handoff, and display continuity while edits rerender. [Preferences](src/document.rs#L28) · [Preview cache](src/preview.rs#L63) |
| **Form Studio, markup, and review** | Extract placement, suggestion edits, geometry, appearance rules, and comment plans next to their current owners. Keep focus, overlays, and drag event handling in GPUI. | Page-local drafts, rotated coordinates, one-step suggestion undo, release-only markup commits, and comment retention. [Studio tests](src/forms/studio/tests.rs#L177) · [Markup tests](src/markup/tests.rs#L1355) · [Comment composer](src/review/composer.rs#L423) |
| **Content and workspace coordination** | Separate text and image planning, formatting ranges, and component targeting incrementally. Revisit the shell and session facade once these callers have narrower inputs. | Preview/edit pairing, resuming a deferred command once its draft is resolved, selection after edits, and tab-switch behavior. [Content preview and draft logic](src/content.rs#L749) · [Command replay](src/content.rs#L1181) · [Tab switching](src/main.rs#L353) |

For each slice, record the existing test result, add focused tests for the extracted rules, and rerun the affected GPUI tests through the normal entry points. Run the workspace suite before integrating a change that crosses feature boundaries. Land one reviewable behavior-preserving slice at a time. Move policies and data ownership first, then reconsider names and directories once the interface is evident.
