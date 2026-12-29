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

The editor can replace a paragraph, move or resize an unlocked shape with its
own position and size, add a text box, or change a slide's visibility. Slide
and paragraph indices start at zero. Shape identifiers come from the slide
layout. Use `set_inserted_text` to edit a text box created in the current session.

```rust
use skaf_slides_engine::{PresentationEditor, ShapeBounds};

let mut editor = PresentationEditor::open(&original_bytes)?;
let preview = editor.slide_layout(0)?;
editor.set_paragraph(0, 0, "Updated title")?;
let id = editor.insert_text_box(0, ShapeBounds {
    x: 914_400,
    y: 2_743_200,
    width: 4_572_000,
    height: 457_200,
}, "Review by Friday")?;
editor.set_inserted_text(0, id, "Review by Thursday")?;
let updated_bytes = editor.save_bytes()?;
```

Use `PresentationEditor::open_shared` for a long-lived editing session. Clones
share the original package and existing staged changes. Subsequent changes to a
clone leave earlier editing snapshots available for undo.
