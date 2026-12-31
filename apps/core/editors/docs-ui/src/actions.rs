//! Typed actions and panel identities used by the Word editor and desktop host.
use skaf_docs::doc::Pos;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DocsPanel {
    Tools,
    Format,
    Picture,
    Shapes,
    Chart,
    TextBox,
    DropCap,
    Equation,
    Layout,
    Watermark,
    PageColor,
    PageBorders,
    Review,
    Proof,
    Mail,
    Live,
    Find,
    Properties,
    Table,
    TableFormat,
    Link,
    Notes,
    Header,
    Numbers,
    Styles,
}

#[derive(Clone, Copy, Eq, PartialEq, Ord, PartialOrd, Debug, Hash)]
pub struct WordId(pub usize);

#[derive(Clone)]
pub enum Action {
    Switch(WordId),
    Close(WordId),
    TogglePanel(DocsPanel),
    Panel(DocsPanel),
    ClosePanel,
    Rulers,
    Outline(bool),
    Heading(Pos),
    Pages,
    InsertEquation,
    EditEquation,
    InsertQrCode,
    EditQrCode,
    InsertCheckBox,
    FormatExamChoices,
    FindReplace,
    Protect,
    RemovePassword,
    Export,
    Page(usize),
    Clipboard(&'static str),
    Run(&'static str),
    StartSectionOnPage(usize),
    EditSection(usize),
    RemoveSection(usize),
}
