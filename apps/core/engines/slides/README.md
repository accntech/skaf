# Skaf Slides engine

Use `Presentation::open` to inspect slide order, names, titles and paragraphs in
PowerPoint Open XML and OpenDocument Presentation packages. A PowerPoint deck's
width and height are returned in English Metric Units. Speaker notes and
annotations stay outside the extracted slide text.

Use `PresentationEditor::slide_layout(index)` to preview the current PPTX
slide, including staged edits. The layout provides shapes in paint order, their
positions and sizes, simple fills, text and embedded PNG or JPEG pictures. The
preview marks content that needs an approximation, such as groups, charts or
rotated text. Office stores the source XML and copies unrelated package parts
when saving.

The desktop and MCP use `PresentationEditor::execute` for typed edits to slides,
objects and text. Slide and paragraph indices start at zero. Shape IDs come from
the slide layout. Use `SetInsertedText` for a text box created in the current
session. Commands that change slide order incorporate pending edits before they
change indices. The result gives the slide and, for object edits, the shape to
select.

```rust
use skaf_slides_engine::{PresentationEditor, SlideCommand};

let mut editor = PresentationEditor::open(&original_bytes)?;
editor.execute(SlideCommand::SetParagraph {
    slide: 0,
    paragraph: 0,
    text: "Updated title".into(),
})?;
let updated_bytes = editor.save_bytes()?;
```

Use `PresentationEditor::open_shared` for a long-lived editing session. Clones
share the original package and existing staged changes. Subsequent changes to a
clone leave earlier editing snapshots available for undo. Use `checkpoint` to
materialize the session into a fresh package snapshot for recovery.

## DeckCraft parity

Use [DeckCraft v0.21.0](https://github.com/storytold/deckcraft/releases/tag/v0.21.0)
(commit `fc21937dcc043c6bff4f3e393521539db1ef3edc`) as the first comparison
baseline. A standalone headless probe enumerated 333 commands and verified
slide creation, PNG rendering, PPTX save and reopen, and undo. It used
DeckCraft's pinned Krilla fork. Applying Skaf's workspace patches to the same
probe produced a build failure because Skaf's `craft-host` compatibility
crate lacks APIs required by DeckCraft's keymap crate. In a temporary macOS
build, removing that override allowed the local Skaf print crate and
DeckCraft to compile together, each with its pinned upstream `craft-host`.
The Skaf workspace still needs its own cross-platform build and print checks
before applying that dependency change.

| Feature area | Skaf coverage to date | Native UI for remaining work |
| --- | --- | --- |
| Slides and design | Add, duplicate, delete, reorder, hide, layout choice, thumbnails, sorter, notes | Put sections and reusable layouts in the slide rail, and themes, masters, backgrounds and slide size in contextual tools. |
| Text and objects | Inline paragraph editing, basic box formatting, move and resize, layer order, text boxes, PNG/JPEG, rectangles and ellipses | Extend the writing toolbar and contextual properties for text ranges, alignment guides, tables, charts, diagrams, media, image adjustments, connectors, grouping and shape operations. |
| Delivery | Static slide show from the start or current slide | Put transitions and animations in slide or object properties and add timing, rehearsal, playback, presenter view and audio/video support. |
| Review and access | Local editing and undo | Add comments, spelling, accessibility and comparison to Skaf's review tools. |
| Files and automation | PPTX save as a copy, slide PNG export, and PDF export with one visible slide per page. MCP uses the shared edit commands for geometry and paragraph edits and text-box insertion. | Add more import and export formats, notes and handout exports, and expose more commands to automation. |

Use the pinned [command registry](https://github.com/storytold/deckcraft/blob/v0.21.0/crates/engine/src/cmd.rs)
and the upstream desktop workflows as the feature inventory. A command is
covered when users can reach it through the appropriate Skaf tool or shortcut,
the editor reports unavailable actions accurately, and the result survives
undo and save/reopen where applicable. Include the upstream workflows that
need host support, such as file dialogs, media playback and presenter windows.

Slideshow playback and PNG and PDF export use DeckCraft to render the staged
PPTX. Playback falls back to Skaf's native renderer if DeckCraft cannot render
the deck. DeckCraft's PPTX writer dropped a related part with
an unfamiliar content type in the standalone probe. PPTX saves use Skaf's
package-preserving writer. Before switching writers, verify that Strict and
Transitional PPTX files preserve unrelated package parts after editing.
