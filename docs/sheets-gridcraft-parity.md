# GridCraft parity for Skaf Sheets

Use [GridCraft v0.20.0](https://github.com/storytold/gridcraft/releases/tag/v0.20.0) as the reference. Its [command inventory](https://github.com/storytold/gridcraft/blob/v0.20.0/docs/parity-checklist.md) tracks which commands are registered. Use the [workflow and fidelity assessment](https://github.com/storytold/gridcraft/blob/v0.20.0/docs/target-app-parity.md) alongside it to check what each command actually does.

Keep Sheets in Skaf’s shared document window. Use the Docs toolbar layout, Skaf’s sidebars and menus, and shared controls for focus, accessibility, and appearance. Use workbook fixtures to test changes after saving and reopening. A visible button alone does not establish parity.

| Workflow | Skaf coverage and next checks |
| --- | --- |
| Grid and editing | Continuous scrolling, fixed headers, active-cell outline, inline literal editing, rectangular selection, and text clipboard editing. Add row and column selection, multi-range selection, fill handle and series, Cut, and Paste Special. |
| Workbook organization | Sheet tabs, workbook search, named-range navigation, and an address box. Add sheet and row/column operations, name editing, freeze and split panes, outlines, and saved view settings. |
| Formulas | Author supported formulas, pick cell and range references across worksheets, fill relative and fixed references, insert functions, and audit results. The library reads names, signatures, and descriptions from the pinned GridCraft engine. Add reference rewriting on move, calculation options, arrays and spill behavior. Compare supported results and errors against the [function inventory](https://github.com/storytold/gridcraft/blob/v0.20.0/docs/function-parity.md). |
| Styling | Add persistent fonts, colors, borders, alignment, wrapping, merged cells, styles, number formats, themes, and conditional formatting. Verify each change survives XLSX round-tripping. |
| Data and analysis | Add sort, filter, tables, validation, duplicate removal, Text to Columns, Flash Fill, subtotals, pivots, slicers, what-if analysis, Solver, and analysis tools. |
| Charts and objects | Add charts, sparklines, pictures, shapes, links, equations, and form controls. Check object editing, data links, printing, and XLSX round-tripping against the [chart inventory](https://github.com/storytold/gridcraft/blob/v0.20.0/docs/chart-parity.md). |
| Review and protection | Add native review controls for comments, notes, spellcheck, and workbook and sheet protection. Check that protected and merged cells are handled consistently by direct edits and bulk operations. |
| Layout, print, and files | Add page setup, print areas and titles, page break preview, PDF output, and the import and export workflows in the [format inventory](https://github.com/storytold/gridcraft/blob/v0.20.0/docs/file-format-parity.md). Keep Skaf’s recovery and shared tabs in the workflow. |
| Automation | Expose validated workbook commands through Skaf’s existing automation interfaces. Assess macro execution and external data through the existing app security model. |

## Engine integration

The first stage pins GridCraft’s headless engine to `fc9fd456b70041e7beced6d295085b83349c3ea3`. Skaf’s Function Library uses the engine’s read-only catalog command. File opening, saving, recovery, and workbook edits still use Skaf’s workbook session. [GridCraft architecture](https://github.com/storytold/gridcraft/blob/v0.20.0/docs/architecture.md)

For the next stage, exercise GridCraft calculations and typed commands on workbook snapshots. Compare formula results, saved files, and recovery against Skaf fixtures before routing document edits through the new engine. Use the parity inventory to connect each tested command to a Skaf control or automation entry point.
