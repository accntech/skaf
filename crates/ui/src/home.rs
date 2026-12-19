//! Home layout shared by desktop editors. The host binds each action and supplies recent files.
use super::*;

/// Desktop entry points. File handling stays with the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Pdf,
    Docs,
    Sheets,
    Slides,
}

impl Format {
    pub const ALL: [Self; 4] = [Self::Pdf, Self::Docs, Self::Sheets, Self::Slides];

    pub fn name(self) -> &'static str {
        match self {
            Self::Pdf => "PDF",
            Self::Docs => "Docs",
            Self::Sheets => "Sheets",
            Self::Slides => "Slides",
        }
    }

    pub fn symbol(self) -> &'static str {
        match self {
            Self::Pdf => "file-text",
            Self::Docs => "file-pen-line",
            Self::Sheets => "grid-3x3",
            Self::Slides => "monitor",
        }
    }

    pub fn color(self, c: Colors) -> Rgba {
        let (light, dark) = match self {
            Self::Pdf => (0xc53636, 0xff8585),
            Self::Docs => (0x2563ce, 0x7eb0ff),
            Self::Sheets => (0x128052, 0x63d5a3),
            Self::Slides => (0xb65316, 0xffac6b),
        };
        rgb(if c.dark { dark } else { light })
    }

    pub fn new_label(self) -> &'static str {
        match self {
            Self::Pdf => "New PDF",
            Self::Docs => "New document",
            Self::Sheets => "New sheet",
            Self::Slides => "New slide",
        }
    }

    pub fn file_description(self) -> &'static str {
        match self {
            Self::Pdf => "PDF files",
            Self::Docs => "Word documents",
            Self::Sheets => "Excel workbooks",
            Self::Slides => "PowerPoint presentations",
        }
    }

    // Small paper samples deliberately keep their print colors in both themes.
    fn preview(self) -> Div {
        let ink = self.color(Colors::new(false));
        let bar = |w, h, color| div().w(px(w)).h(px(h)).flex_none().bg(color);
        let paper = col().relative().flex_none().bg(white()).shadow_md();
        let grey = rgb(0xd7dde5);
        match self {
            Self::Pdf => paper
                .w(px(62.))
                .h(px(80.))
                .p(px(8.))
                .gap(px(4.))
                .child(bar(34., 4., rgb(0x393942)))
                .child(bar(42., 2., grey))
                .child(bar(38., 2., grey))
                .child(
                    row()
                        .mt(px(4.))
                        .w_full()
                        .h(px(21.))
                        .justify_center()
                        .bg(ink)
                        .text_color(white())
                        .text_size(px(12.))
                        .font_weight(FontWeight::BOLD)
                        .child("PDF"),
                )
                .child(bar(46., 2., grey))
                .child(bar(35., 2., grey)),
            Self::Docs => paper
                .w(px(62.))
                .h(px(80.))
                .p(px(8.))
                .gap(px(4.))
                .child(bar(27., 5., ink))
                .child(bar(46., 1., ink.opacity(0.4)).mb(px(3.)))
                .children([46., 42., 45., 30.].map(|width| bar(width, 2., grey)))
                .child(bar(19., 3., ink).mt(px(3.)))
                .children([46., 35.].map(|width| bar(width, 2., grey))),
            Self::Sheets => {
                paper
                    .w(px(94.))
                    .h(px(66.))
                    .p(px(6.))
                    .gap(px(2.))
                    .child(bar(82., 8., ink))
                    .children((0..5).map(|i| {
                        row().gap(px(2.)).children(
                            [28., 16., 16., 16.]
                                .into_iter()
                                .enumerate()
                                .map(|(j, width)| {
                                    bar(
                                        width,
                                        7.,
                                        if (i, j) == (2, 2) {
                                            ink
                                        } else if j == 0 {
                                            rgb(0xb7e6d0)
                                        } else {
                                            rgb(0xe6f3ed)
                                        },
                                    )
                                }),
                        )
                    }))
            }
            Self::Slides => paper
                .w(px(100.))
                .h(px(58.))
                .overflow_hidden()
                .justify_center()
                .pl(px(10.))
                .gap(px(4.))
                .child(
                    div()
                        .absolute()
                        .top(px(-14.))
                        .right(px(-18.))
                        .size(px(68.))
                        .rounded_full()
                        .bg(rgb(0xffd5ae)),
                )
                .child(
                    div()
                        .absolute()
                        .bottom(px(-13.))
                        .right(px(9.))
                        .size(px(42.))
                        .rounded_full()
                        .bg(rgb(0xe87637)),
                )
                .child(bar(30., 5., ink))
                .child(bar(22., 5., ink))
                .child(bar(27., 2., grey).mt(px(3.))),
        }
    }

    fn tile(self, button: Button, compact: bool, c: Colors) -> Button {
        let color = self.color(c);
        let title = div()
            .text_size(px(14.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(self.new_label());
        let subtitle = row()
            .gap(px(5.))
            .text_color(c.muted)
            .text_size(px(12.))
            .child(icon(self.symbol(), 14.).text_color(color))
            .child(self.name());
        let label = col().w_full().gap(px(4.)).child(title).child(subtitle);
        let button = button.flex_1().min_w_0().p(px(6.));
        if compact {
            return button.h(px(68.)).outline().px(px(10.)).child(label);
        }
        button
            .flex_col()
            .gap(px(12.))
            .h(px(182.))
            .child(
                row()
                    .h(px(112.))
                    .w_full()
                    .flex_none()
                    .justify_center()
                    .squircle(
                        surface::CONTROL,
                        c.bg.blend(color.alpha(if c.dark { 0.14 } else { 0.085 })),
                    )
                    .child(self.preview()),
            )
            .child(label)
    }
}

/// Creation choices share the same order in Home and the keyboard picker.
pub fn templates(compact: bool, c: Colors, bind: impl Fn(Format) -> Button) -> Div {
    let [pdf, docs, sheets, slides] =
        Format::ALL.map(|format| format.tile(bind(format), compact, c));
    if compact {
        col()
            .gap(px(8.))
            .child(row().gap(px(8.)).child(pdf).child(docs))
            .child(row().gap(px(8.)).child(sheets).child(slides))
    } else {
        row()
            .w_full()
            .gap(px(8.))
            .child(pdf)
            .child(docs)
            .child(sheets)
            .child(slides)
    }
}

pub struct Actions {
    pub new: Button,
    pub open: Button,
    pub combine: Button,
}

impl Actions {
    pub fn rail(self, name: &'static str, c: Colors) -> Div {
        col()
            .w(px(208.))
            .flex_none()
            .h_full()
            .bg(c.soft)
            .border_r_1()
            .border_color(c.line)
            .p(px(20.))
            .gap(px(8.))
            .child(
                row().gap(px(9.)).mb(px(20.)).child(brand_icon(36.)).child(
                    div()
                        .text_size(px(23.))
                        .font_weight(FontWeight::BOLD)
                        .child(name),
                ),
            )
            .child(self.new.w_full().h(px(36.)))
            .child(self.open.w_full().h(px(36.)))
            .child(div().h(px(1.)).bg(c.line).my(px(10.)))
            .child(self.combine.w_full().justify_start())
    }

    pub fn compact_header(self, name: &'static str, phone: bool) -> Div {
        let brand = row().gap(px(8.)).child(brand_icon(32.)).child(
            div()
                .text_size(px(22.))
                .font_weight(FontWeight::BOLD)
                .child(name),
        );
        let top = row().child(brand).child(spacer());
        if phone {
            col()
                .gap(px(8.))
                .child(top.child(self.new))
                .child(row().gap(px(8.)).child(self.open).child(self.combine))
        } else {
            top.gap(px(8.))
                .child(self.combine)
                .child(self.open)
                .child(self.new)
        }
    }
}
