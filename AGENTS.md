# Skaf repository instructions

## In-app dialogs

When adding a dialog or changing its frame or footer, use the shared components in [ui/src/dialog.rs](apps/core/crates/ui/src/dialog.rs). For a GPUI-hosted dialog, build the card with `ui::dialog::form` inside `WindowExt::open_dialog`, as [More borders](apps/core/editors/office-ui/src/render/sheet_format/border_menu.rs) does. For dialogs in the workspace's own host, use `ui::dialog::card`.

If a dialog needs a capability the shared component lacks, extend the shared component. Before finishing, verify that each new or restyled dialog renders the shared Skaf frame.
