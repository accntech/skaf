use super::*;

pub(crate) fn dialog_backdrop(c: Colors) -> Stateful<Div> {
    div()
        .id("dialog-backdrop")
        .debug_selector(|| "dialog-backdrop".into())
        .absolute()
        .inset_0()
        .bg(rgba(if c.dark { 0x00000080 } else { 0x00000059 }))
}
