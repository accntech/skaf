# Baya PDF desktop architecture recommendation

**Feasibility review at `ed30573`** — The incremental refactor is ready to start in the existing desktop package. The first change is to extract page selection and layout settings from `Setup::plan` into `src/dialogs/print/plan.rs`. The existing backend already accepts the planned settings and booklet range. Keep printer preferences, document identity checks, and asynchronous submission in the controller. [Current planner](src/dialogs/print.rs#L460) · [Backend interface](src/dialogs/print/backend.rs#L64)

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

The proposed planner takes resolved field values and page metadata. A function such as `plan(request, pages) -> Result<Plan, PlanError>` can return the existing `print::Settings` and optional booklet sheet range. Replace the widget handle in `InvalidField` with a field key inside the planner. The GPUI controller maps the key to the appropriate input and manages focus. The backend continues to compute sheet geometry and prepare the PDF. [Validation and plan types](src/dialogs/print.rs#L403) · [Job preparation](src/dialogs/print/backend.rs#L64)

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

The controller checks the document ID and edit generation before preview and again before submission. It passes the current page, selection, range text, subset, reverse flag, resolved paper size, and active layout values to the planner. Reuse the engine’s label-aware page selection functions. In Range mode, reject an empty entry before calling the engine, which treats an empty range as all pages. Return field keys for range, scale, tile scale, overlap, and booklet sheet errors. [Page selection](crates/print/src/range.rs#L93) · [Range validation](src/dialogs/print.rs#L471)

### Print state and persistence

| Lifetime | What the controller must preserve |
| --- | --- |
| Across launches | Save the last printer and reusable settings by queue name. Preserve layout, paper, image and driver preferences, including the distinction between automatic Letter sizing and explicit choices. Restore a preset only while the user has yet to change the dialog. [Preset](src/dialogs/print.rs#L28) · [Printer selection](src/dialogs/print.rs#L835) |
| Same open document revision | `Preset.job` holds copies, page mode, range text, booklet sheets, and subset in memory. Serde skips this field. Restore it only for a matching `(DocId, edit_generation)`. Fall back to All if Selection is restored with no selected pages. [DocumentJob](src/dialogs/print.rs#L66) · [Restore logic](src/dialogs/print.rs#L813) |
| Open tab | Keep the last valid custom range in the tab’s `print_range`. Validate it with `Subset::All` and forward order when remembering or reopening it. Use the active subset and reverse flag when planning. An invalid edit leaves the previous valid text available. [Range memory](src/dialogs/print.rs#L1057) · [Per-tab test](src/dialogs/print/tests.rs#L500) |

**Native Print saves preferences before spooling.** After validating the request, update the selected queue and its preset and attempt to persist them before starting the background job. A spool failure retains the user’s choices. An older completion must never overwrite settings from a later Print click. [Preset construction](src/dialogs/print.rs#L624) · [Submission order](src/dialogs/print.rs#L1214) · [Failure regression test](src/dialogs/print/tests.rs#L1027)

Keep printer discovery, destination permissions, copies, duplex, and submission readiness in `print.rs`. Changing only the copy count updates totals and validation while reusing the prepared PDF. Both Save PDF and native printing use the job that supplied the current preview. [Input subscription](src/dialogs/print.rs#L949) · [Readiness](src/dialogs/print.rs#L754) · [Submission](src/dialogs/print.rs#L1193)

### Verification

The baseline at `ed30573` covers the desktop package. The print tests are included in the desktop total. Rerun the same commands after the pilot. [Repository verification](engine/README.md#verification)

| Suite | Command | Passed | Failed | Ignored |
| --- | --- | ---: | ---: | ---: |
| Desktop | `cargo xtask cargo test --locked -p baya-pdf --quiet` | 250 | 0 | 1 |
| Print subset | `cargo xtask cargo test --locked -p baya-pdf 'dialogs::print::'` | 29 | 0 | 0 |

The ignored desktop test requires a graphics device for GPUI scene capture. Print tests use simulated printers and disable native submission. The optional screenshot helper passes without capturing images when its output directory is unset. [Ignored test](src/dialogs.rs#L1195) · [Printer discovery](src/dialogs/print/backend.rs#L47) · [Native submission](src/dialogs/print/backend.rs#L170) · [Screenshot helper](src/dialogs/print/tests.rs#L861)

| Check during extraction | Expected result |
| --- | --- |
| Plain Rust planner tests | For five selected pages, booklet sheet 2 succeeds and sheet 3 returns a sheets error. Poster overlap of 25.4 mm becomes 72 points. Invalid tile scale maps to the tile field. Inactive fields cannot block a different layout. |
| Existing GPUI tests | Preserve label collisions, per-tab ranges, error focus, copies, cancel and retry behavior, and byte-for-byte agreement between the prepared job and saved PDF. [Ranges](src/dialogs/print/tests.rs#L450) · [PDF agreement](src/dialogs/print/tests.rs#L551) · [Retry](src/dialogs/print/tests.rs#L619) · [Copies](src/dialogs/print/tests.rs#L669) · [Focus](src/dialogs/print/tests.rs#L844) |
| Existing preference tests | Verify preset round trips, legacy defaults, driver choices after reordering, and recovery of the selected queue and settings after a failed print. [Preset tests](src/dialogs/print/media_tests.rs#L76) · [Driver options](src/dialogs/print/media_tests.rs#L131) · [Failed print](src/dialogs/print/tests.rs#L1027) |
| New GPUI regression case | Advance the test clock past the debounce so page 1 is being prepared. Hold that result, request page 2, and verify that submission stays disabled until page 2 is ready. Release the older result last and confirm that the prepared sheets and saved PDF still correspond to page 2. |

The pilot passes when the extracted code and its direct tests use plain Rust and engine types, the existing tests still run and pass, and the new cases exercise the normal planning and submission paths. The desktop package still builds GPUI. The separation is visible in the planner's imports, parameters, return type, and tests.

## Completion contracts for later slices

| Effect | Required behavior |
| --- | --- |
| Reader preview | During an edit rerender, keep the previous painted page until the replacement and its matching detail tile are ready. Check page and revision when restoring a cached tab. [Raster presentation](src/preview.rs#L548) · [Tab restoration](src/preview.rs#L111) |
| Print preview | A layout change replaces the preview task and clears the image and prepared job. A sheet change retains the job and clears the image. Both paths disable submission while the image is pending. Preview cancellation follows the task lifetime. Submission callbacks also check the dialog scope. [Refresh](src/dialogs/print.rs#L1079) · [Sheet navigation](src/dialogs/print.rs#L1149) · [Submission scope](src/dialogs/print.rs#L1289) |
| Output result tab | Adopt an in-memory result only if the original output form is current. Report completed disk writes independently of that form's lifetime. [Output completion](src/outputs.rs#L562) |
| Save As PDF | Keep the document save workflow, including path and saved-revision updates, open-tab destination checks, and conflict handling. |
| Batch export | Check cancellation before publication. Each final write refuses to overwrite an existing file. Report the exact number already saved if publication stops partway through. [Staged publication](src/outputs.rs#L1026) |
| Extract and remove | Generate output before mutating the source. Recheck the original document ID and revision before deletion. If deletion fails, close a result tab created for the operation and report any files already published. |

Two failure cases deserve direct tests when output moves. Stage three files and create a conflicting second destination before publication. Confirm the first file survives, the second retains its original bytes, the third is absent, and the error reports one of three saved. For extract-and-remove, change the source revision after capturing output. Verify the original pages survive and the controller reports any files already saved. [Existing single-file collision test](src/outputs.rs#L1104) · [Extraction completion](src/outputs/extract.rs#L549)

## Migration order and regression risk

Start with **print planning (low risk)**. The existing plan and backend interface keep the change local. Continue in the order below, with each step reviewed independently.

| Phase | Risk | Proposed change and behavior to verify |
| --- | --- | --- |
| Output and file publication | Medium | Extract validation into `outputs/plan.rs` and staged writes into `outputs/publish.rs`. Keep prompts and result handling in `outputs.rs`. Verify page order, permissions, Save As, cancellations, collisions, and source removal after extraction. [Output tests](src/outputs.rs#L1104) · [Export tests](src/outputs/export/tests.rs#L131) · [Extract tests](src/outputs/extract/tests.rs#L148) |
| Combine | Medium | Extract ordered sources into `combine/sources.rs` and merge execution into `combine/merge.rs`. Merge the previewed snapshot, preserve expanded-page ordering, and release each Office conversion before loading the next. [Merge plan](src/combine.rs#L667) · [Ordering](src/combine/tests.rs#L354) · [Snapshot test](src/combine/tests.rs#L655) |
| Preferences | Low | Separate serialized values and JSON I/O from GPUI controls. Preserve legacy defaults and exclude revision-specific print jobs from saved profiles. [Preferences](src/document.rs#L28) · [Legacy preset test](src/dialogs/print/media_tests.rs#L121) |
| Rendering and preview | High | Move the shared RGBA-to-GPUI conversion from `content.rs` to `ui/raster.rs` with its callers. Review cache and scheduling changes separately. Verify tab revision checks, pending marks, and synchronized page and detail-tile display. [Raster conversion](src/content.rs#L540) · [Cache](src/preview.rs#L63) · [Display continuity](src/preview.rs#L1061) |
| Form Studio | Medium | Extract placement and suggestion rules. Preserve page-local drafts, detection results for background tabs, and one undo step for an accepted batch. [Draft navigation](src/forms/studio/drafts.rs#L120) · [Batch undo](src/forms/studio/tests.rs#L177) |
| Markup and review | Medium | Extract geometry, appearance rules, and comment plans. Preserve rotated coordinates, commit on release, and comment text while editing. [Markup tests](src/markup/tests.rs#L1355) · [Comment composer](src/review/composer.rs#L423) |
| Content and text editing | High | Separate text and image planning, formatting ranges, and component targeting. Apply the edit paired with its validated preview and resume a deferred command exactly once. [Draft preview](src/content.rs#L749) · [Command replay](src/content.rs#L1181) |
| Editor and workspace coordination | High | Narrow the central coordinator after feature interfaces are established. Verify draft completion order, tab switching, and feature-specific selection, scroll, and preview updates. [Draft completion](src/commands.rs#L250) · [Tab switching](src/main.rs#L353) · [Annotation scroll test](src/preview.rs#L951) |

For each slice, record the existing test result, add focused tests for the extracted rules, and rerun the affected GPUI tests through the normal entry points. Run the workspace suite before integrating a change that crosses feature boundaries. Land one reviewable behavior-preserving slice at a time. Move policies and data ownership first, then reconsider names and directories once the interface is evident.
