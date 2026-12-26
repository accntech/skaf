use skaf_docs_reader_model::{
    Rgb,
    props::{Border, BorderStyle, Borders},
};
use std::fmt::Write;

#[derive(Clone, Copy)]
pub(super) enum Edge {
    Top,
    Left,
    Bottom,
    Right,
    Between,
    Inside,
}
impl Edge {
    pub(super) fn get(self, borders: &mut Borders) -> &mut Option<Border> {
        match self {
            Self::Top => &mut borders.outer[0],
            Self::Left => &mut borders.outer[3],
            Self::Bottom => &mut borders.outer[2],
            Self::Right => &mut borders.outer[1],
            Self::Between => &mut borders.seams[0],
            Self::Inside => &mut borders.seams[1],
        }
    }
    pub(super) fn parse(word: &str) -> Option<Self> {
        match word {
            "brdrt" | "clbrdrt" | "trbrdrt" => Some(Self::Top),
            "brdrl" | "clbrdrl" | "trbrdrl" => Some(Self::Left),
            "brdrb" | "clbrdrb" | "trbrdrb" => Some(Self::Bottom),
            "brdrr" | "clbrdrr" | "trbrdrr" => Some(Self::Right),
            "brdrbtw" | "trbrdrh" => Some(Self::Between),
            "trbrdrv" => Some(Self::Inside),
            _ => None,
        }
    }
}

const STYLES: &[(BorderStyle, &str)] = &[
    (BorderStyle::None, "brdrnil"),
    (BorderStyle::Single, "brdrs"),
    (BorderStyle::Double, "brdrdb"),
    (BorderStyle::Dotted, "brdrdot"),
    (BorderStyle::Dashed, "brdrdash"),
    (BorderStyle::DashSmallGap, "brdrdashsm"),
    (BorderStyle::Thick, "brdrth"),
    (BorderStyle::Triple, "brdrtriple"),
    (BorderStyle::DotDash, "brdrdashd"),
    (BorderStyle::DotDotDash, "brdrdashdd"),
    (BorderStyle::Wave, "brdrwavy"),
    (BorderStyle::DoubleWave, "brdrwavydb"),
    (BorderStyle::DashDotStroked, "brdrdashdotstr"),
    (BorderStyle::ThinThickSmallGap, "brdrtnthsg"),
    (BorderStyle::ThickThinSmallGap, "brdrthtnsg"),
    (BorderStyle::ThinThickThinSmallGap, "brdrtnthtnsg"),
    (BorderStyle::ThinThickMediumGap, "brdrtnthmg"),
    (BorderStyle::ThickThinMediumGap, "brdrthtnmg"),
    (BorderStyle::ThinThickThinMediumGap, "brdrtnthtnmg"),
    (BorderStyle::ThinThickLargeGap, "brdrtnthlg"),
    (BorderStyle::ThickThinLargeGap, "brdrthtnlg"),
    (BorderStyle::ThinThickThinLargeGap, "brdrtnthtnlg"),
    (BorderStyle::ThreeDEmboss, "brdremboss"),
    (BorderStyle::ThreeDEngrave, "brdrengrave"),
    (BorderStyle::Inset, "brdrinset"),
    (BorderStyle::Outset, "brdroutset"),
];

pub(super) fn patch(word: &str, arg: i32, color: Option<Rgb>, border: &mut Border) -> bool {
    match word {
        "brdrw" => border.metrics.width = (arg.clamp(0, 1920) as f32 / 20.).max(Border::THINNEST),
        "brsp" => border.metrics.space = arg.clamp(0, 31680) as f32 / 20.,
        "brdrcf" => border.color = color,
        "brdrnone" => border.style = BorderStyle::None,
        "brdrdashdot" => border.style = BorderStyle::DotDash,
        "brdrdashdotdot" => border.style = BorderStyle::DotDotDash,
        _ => {
            let Some((style, _)) = STYLES.iter().find(|(_, command)| *command == word) else { return false };
            border.style = *style;
        }
    }
    true
}

pub(super) fn write(out: &mut String, borders: Borders, prefix: &str, color: &mut impl FnMut(Rgb) -> u32) {
    for (suffix, border) in [
        ("t", borders.outer[0]),
        ("l", borders.outer[3]),
        ("b", borders.outer[2]),
        ("r", borders.outer[1]),
        (if prefix == "tr" { "h" } else { "btw" }, borders.seams[0]),
        ("v", borders.seams[1]),
    ] {
        if let Some(line) = border {
            let word = STYLES.iter().find(|(style, _)| *style == line.style).map_or("brdrs", |(_, command)| *command);
            let value = line.as_drawn();
            let _ = write!(out, r"\{prefix}brdr{suffix}\{word}\brdrw{}", (value.metrics.width.clamp(0., 96.) * 20.).round() as i32);
            if value.metrics.space > 0.0 {
                let _ = write!(out, r"\brsp{}", (value.metrics.space.clamp(0., 1584.) * 20.).round() as i32);
            }
            if let Some(rgb) = value.color {
                let _ = write!(out, r"\brdrcf{}", color(rgb));
            }
        }
    }
}
