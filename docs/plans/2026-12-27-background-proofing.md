# Automatic Spelling & grammar implementation plan

**Goal:** Show spelling and grammar findings automatically when the Word inspector opens, while preserving the user’s selection, scroll position, and ability to keep typing.

**Approach:** Build a panel-scoped background scanner first. Store compact issue locations and load details for one selected issue at a time. Evaluate layout reuse separately against the working scanner and keep it only if it passes the performance checks below.

**Constraints:** Reuse the current dictionaries, proofing rules, GPUI controls, and editing path. Preserve F7 navigation and the existing public results for `review.spelling`, `review.issues`, and `review.suggestions`. Keep the feature local and add no dependencies.

## Expected behavior

- Opening **Spelling & grammar** starts a check automatically. Show **Checking…** while results are pending. Show **No issues found** only after a complete empty check.
- Check the active text area, normally the document body including nested tables. Use the same scope as F7 when editing a header, footer, note, or other supported text area. Caret movement within that area leaves the report in place. The panel checks spelling and grammar even when live underlines are off.
- Clicking a finding selects and reveals its range and loads its suggestions. **Replace** acts on the issue shown in the detail card even if the caret has moved elsewhere. A stale issue triggers a refresh without editing the document. Replacing, ignoring, or adding a word to the dictionary refreshes the report and preserves the reading position after the action.
- Show the first 500 findings in document order. Show **500+** and label the list **First 500 issues** only after finding a 501st issue. With results available and no issue selected, **Next issue** selects the first row. Within the list, it steps by row, including findings whose ranges overlap. It wraps to the first row after the last row of an uncapped report.
- On row 500 of a capped report, show **Continue review** and use the existing F7 navigation from that displayed issue. If F7 selects an issue beyond the list, show it in the detail card with its suggestions and actions. Omit the list progress indicator for that issue. **Continue review** keeps using F7 navigation until it returns to a listed finding. F7 continues to work with the panel closed.
- Closing or hiding the panel, switching tabs, or leaving Word clears the report and signals cancellation. The active worker releases its snapshot when it exits.

## Task 1 — Build the scanner and exact-target editing

**Files:** Modify `engines/docs/src/cmd/review.rs` and `engines/docs/src/cmd/review/proofing.rs`. Extend the proofing tests and the existing tests in `engines/docs/src/cmd/review/tests/comments.rs` and `engines/docs/src/tests/document_contracts/languages.rs`.

**Interfaces:** The read-only scanner takes the active story’s shared blocks, style data, spelling options, and a cancellation check. It returns findings in document order and a flag for overflow. Each issue ID contains the paragraph path, UTF-8 byte range, issue kind, and its occurrence number among findings with the same range and kind.

- [ ] Add tests for nested-table order, non-body scope, clean paragraphs, mixed spelling and grammar, cancellation, and the 499/500/501 boundary. For English text starting with `a apple.`, assert that the capitalization and article findings both cover byte range `0..1`, have distinct IDs, and resolve to `A` and `an` respectively. Run `cargo test --locked -p skaf-docs-engine cmd::review::proofing::tests`.
- [ ] Reuse the existing paragraph walk and checker. Clone the active story’s root references and share the style data. Group findings by paragraph. Generate spelling replacements only for the requested issue. Drop temporary grammar details after each paragraph. Check for cancellation during traversal, including while walking clean blocks and table cells. Stop at the 501st finding and store at most 500.
- [ ] Resolve details by exact issue ID against the request’s document identity, revision, spelling options, and dictionary generation. Use the checker’s deterministic order for identical ranges and kinds. Carry the selected issue’s exact identity through the internal F7 result so the sidebar can show the right detail without changing the public command result.
- [ ] Add one engine operation that validates the displayed issue and applies the replacement to that exact range. Check the issue ID, document state, original text, and edit permissions at the target. Use the existing edit path for undo and tracked changes. Return a stale result before changing the selection or document if validation fails. Test replacement after moving the caret to a different misspelling, and test stale or prohibited targets. Validate the displayed spelling issue before running **Ignore all** or **Add to dictionary**.
- [ ] Run `cargo test --locked -p skaf-docs-engine`. Verify that scanning leaves the document and selection untouched and that the existing review command tests still pass.

The current `review.issues` command generates detailed JSON for every reported finding. The current replacement command takes its target from the caret and can type even if lookup fails. See [proofing commands](../../engines/docs/src/cmd/review/proofing.rs#L286) and [replacement command](../../engines/docs/src/cmd/review.rs#L70).

## Task 2 — Connect the panel and control asynchronous requests

**Files:** Create `editors/pdf/src/word/proofing.rs`. Modify `editors/pdf/src/word.rs`, `editors/pdf/src/word/page.rs`, `editors/pdf/src/word/live.rs`, `editors/pdf/src/navigation.rs`, and `editors/pdf/src/word/inspector/actions.rs`. Update `editors/pdf/src/ui/tests/word.rs`.

**Interfaces:** A scan request identifies the tab, document, revision, story, spelling options, dictionary generation, and the panel request. A detail request also carries the exact issue ID and its own request ID. Trigger a refresh when the active request’s inputs change.

- [ ] Update the GPUI test to open the panel, await results, verify that selection and scroll are unchanged, and select and correct an issue. Add deterministic paused-worker tests for cancellation, rapid edits, closing and reopening, switching tabs, replacing the document, and clicking A then B before A’s details return. Assert that the latest scan waits for the cancelled worker to exit and that late details for A never appear under B. Test dictionary changes, undo and redo, and a stale action after an edit. Run `cargo test --locked -p skaf-pdf proofing`.
- [ ] Schedule work with GPUI’s background executor. Start an initial scan on open and debounce edits by 150 ms. Keep one active scan and at most one pending request per editor window. When a scan is superseded, signal cancellation and keep tracking it until the worker exits and releases its snapshot. Then start the latest eligible request. Acquire snapshots at worker start and store only request inputs while waiting. A result whose request no longer matches the panel is discarded.
- [ ] Keep at most one running detail job and one pending detail request. Discard a detail response unless the report request, selected issue ID, and detail request ID all match. Clear details and disable issue actions while the current detail is loading or the report becomes stale. Refresh on text changes and live document replacement. Check the dictionary generation on editor updates and when accepting a result or action. If cross-window dictionary changes need a separate observer, keep it active only while the panel is visible.
- [ ] Remove **Check document** and use the existing inspector controls and selection reveal path. Wire list navigation, F7, and **Continue review** as specified above. Use the existing F7 result for explicit navigation outside the list. After a sidebar correction or dictionary action, schedule a refresh and leave subsequent navigation to the user.
- [ ] Test exactly 500 findings and a capped report with issue 501. Verify that F7 can reveal issue 501, its card has no list position, its correction targets the right text, and navigation returns to the list when F7 wraps. Test row-by-row navigation through the two overlapping grammar findings.
- [ ] Run `cargo test --locked -p skaf-pdf proofing`, then `cargo test --locked -p skaf-pdf`.

## Task 3 — Measure the scanner and evaluate layout reuse

**Files for optional layout reuse:** `crates/layout/src/para.rs`, `crates/layout/src/para/paragraph.rs`, `crates/layout/src/para/proof.rs`, `crates/layout/src/lib.rs`, and `engines/docs/src/session/layout.rs`. Use `crates/layout/src/tests/page_contracts/language_runs.rs`, `crates/layout/src/tests/joint_paragraphs.rs`, and the session layout tests for parity checks.

**Optional interface:** Use results from the current committed layout only if the source paragraph, coverage, offsets, finding order, spelling options, grammar rules, and dictionary generation match the scanner. Distinguish a verified clean paragraph from one that still needs checking.

- [ ] Record the panel-scoped scanner’s baseline in a release build. Use short, large mostly clean, and large issue-heavy documents. Measure UI-thread time opening the panel, time to results, p95 typing latency, peak memory above the pre-open baseline, and memory after close. Record dictionary warm-up separately. Confirm that a closed panel retains no report or snapshot once workers exit.
- [ ] If the baseline leaves room for a useful improvement, prototype reuse from the existing layout index and compare it with the scanner on the same documents and build profile. Use existing paragraph data and fall back on missing coverage, typing suppression, proofing disabled, or joined, transformed, and table text whose equivalence cannot be verified. Reuse a split paragraph once only when a layout entry covers its full source. Leave previews out of the lookup and avoid rebuilding layout for proofing.
- [ ] Prefer a short-lived lookup that does not keep the full layout alive during the background scan. A second strong reference can make the incremental typing path copy the page and index containers. In the comparison, hold a partially covered scan open during a typing edit and record whether the copy occurs, how long the edit takes, and what happens to peak memory.
- [ ] Alternate implementations over ten paired runs and collect at least 100 timed edits per version. Keep reuse only if it reduces median time to results by at least 20% and 50 ms on a large, mostly clean document with a warm layout, adds at most 2 ms to p95 typing latency, and adds at most 5% to peak process memory. These are provisional acceptance thresholds. Keep the simpler scanner if the gains are smaller or within run-to-run variation.
- [ ] If reuse passes the performance checks, add parity tests for finding order and identity, verified clean paragraphs, repeated page fragments, stale inputs, and fallback cases. Run `cargo test --locked -p layout` and `cargo test --locked -p skaf-docs-engine`. A fully compatible warm layout should need zero fallback paragraph checks.

See [layout proofing and typing suppression](../../crates/layout/src/para/proof.rs#L118), [screen layout validation](../../engines/docs/src/session/layout.rs#L121), and [incremental layout refresh](../../crates/layout/src/pass.rs#L714).

## Task 4 — Verify the implementation

- [ ] Run `cargo xtask cargo fmt --all --check`, `cargo clippy --locked --workspace --all-targets --all-features -- -D warnings`, and `cargo test --locked --workspace`. Use `cargo xtask prepare` first if dependency patches need preparation.
- [ ] Confirm that opening, typing, and scrolling stay responsive while a scan runs. Verify that only the latest request can publish results and that closing the panel releases its report and worker snapshots. Report measured memory and latency and record the decision on layout reuse.
- [ ] Review the diff against the expected behavior. If committing is requested, separate unrelated pending changes, propose the commit groups, and obtain explicit approval before committing.

## Engine benchmark results

The release scanner ran on an Apple M4 Pro in a separate engine process. Each fixture had one cold scan and ten warm scans.

| Fixture | Cold scan | Median warm scan | Retained report | Peak engine process memory |
| --- | ---: | ---: | ---: | ---: |
| 32 paragraphs, 3.8 KB | 7.4 ms | 0.7 ms | 208 B | 12.1 MiB |
| 3,200 mostly clean paragraphs, 377 KB | 76.2 ms | 70.0 ms | 1,400 B | 22.2 MiB |
| 3,200 issue-heavy paragraphs, 488 KB | 13.3 ms | 7.0 ms | 22,512 B at the 500-result cap | 22.4 MiB |

Peak process memory includes the fixtures and shared dictionaries. These engine measurements cover the scan and report. Desktop paint and input dispatch remain unmeasured. The background scanner is the implementation baseline. Layout reuse remains optional pending evidence that it meets the acceptance criteria. On the mostly clean fixture, it would need to save over 71% of the warm scan time to meet the 50 ms minimum.

In a separate release test of 100 engine edits per condition, holding the previous layout during each edit increased p95 edit and layout time from 0.39 ms to 0.57 ms and peak process memory from 90.52 MiB to 91.52 MiB. This isolates the cost of holding the layout. A cache implementation would still need a paired test of the full optimization.

## Verification results

- All 1,746 Docs engine library tests and all six focused desktop proofing tests passed.
- The full desktop run passed 617 tests and failed 19 tests in printing and other editor controls. The same 19 failed when the proofing tests were skipped. Eight also reproduced in a desktop test binary built before this change.
- Formatting and targeted library Clippy passed. Targeted Clippy reported one warning in the print dialog. Strict workspace Clippy stopped on existing layout and DOCX test lints. The full workspace test build was stopped after the broader desktop failures were confirmed.
