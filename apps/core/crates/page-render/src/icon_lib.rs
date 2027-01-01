//! Monochrome illustrations for Insert Icons.
//! The original drawings in this catalog share a 24-point grid. Both the
//! picker and document rasterizer draw the same contours. The path notation
//! uses absolute coordinates, with y increasing toward the bottom.
//!
//! M starts a contour, L adds a line, H and V extend along one axis, and Z
//! closes the contour. Q and C add curves from the current position. A adds
//! an arc described by a center, radius and two clockwise angles in degrees.
//! O and R add independent circles and rounded rectangles.

use std::sync::OnceLock;

use document::props::Rgb;
use vello_cpu::Resources;
use vello_cpu::kurbo::{self, Affine, BezPath};

use crate::Rendered;

/// Scale icon coordinates from a square with this side length.
pub const GRID: f32 = 24.0;
/// Width of outline paths before applying the icon scale.
pub const STROKE: f32 = 2.0;

macro_rules! categories {
    ($($name:ident),+) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Category { $($name),+ }

        impl Category {
            pub const ALL: [Self; [$(stringify!($name)),+].len()] = [$(Self::$name),+];

            pub fn name(self) -> &'static str {
                match self { $(Self::$name => stringify!($name)),+ }
            }

            pub fn parse(input: &str) -> Option<Self> {
                let name = input.trim();
                Self::ALL.iter().copied().find(|kind| name.eq_ignore_ascii_case(kind.name()))
            }
        }
    };
}

categories!(Arrows, Communication, Office, People, Nature, Weather, Shapes, Symbols, Technology, Transport);

/// Geometry and the paint applied to it.
#[derive(Debug, Clone, Copy)]
pub enum Part {
    Fill(&'static str),
    Stroke(&'static str),
}

impl Part {
    fn drawing(self) -> (&'static str, bool) {
        match self {
            Part::Fill(source) => (source, true),
            Part::Stroke(source) => (source, false),
        }
    }
}

#[derive(Debug)]
pub struct Icon {
    /// Stable identifier for saved commands.
    pub id: &'static str,
    pub category: Category,
    pub parts: &'static [Part],
    /// Label shown in the picker and used as alternate text.
    pub name: &'static str,
    pub keywords: &'static [&'static str],
}

#[derive(Debug, Clone, PartialEq)]
pub struct Piece<P = Vec<[f32; 2]>> {
    pub points: P,
    pub treatment: Treatment,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Treatment {
    Fill,
    ClosedStroke,
    OpenStroke,
}

impl<P> Piece<P> {
    fn new(points: P, treatment: Treatment) -> Self {
        Self { points, treatment }
    }

    pub fn is_filled(&self) -> bool {
        self.treatment == Treatment::Fill
    }

    pub fn is_closed(&self) -> bool {
        self.treatment != Treatment::OpenStroke
    }
}

impl<P: AsRef<[[f32; 2]]>> Piece<P> {
    fn path(&self) -> Option<(BezPath, bool)> {
        let points = self.points.as_ref();
        let (first, rest) = points.split_first()?;
        let point = |&[x, y]: &Point| (f64::from(x), f64::from(y));
        let mut path = BezPath::with_capacity(points.len() + usize::from(self.is_closed()));
        path.move_to(point(first));
        for next in rest {
            path.line_to(point(next));
        }
        if self.is_closed() {
            path.close_path();
        }
        Some((path, self.is_filled()))
    }
}

macro_rules! sketch {
    ($id:literal, $name:literal, $category:path, $keywords:expr, $path:literal) => {
        Icon { id: $id, name: $name, category: $category, keywords: $keywords, parts: &[Part::Stroke($path)] }
    };
}

/// The available illustrations, in picker order.
pub static ICONS: &[Icon] = &[
    sketch!("arrow-right", "Arrow Right", Category::Arrows, &["next", "forward", "east"], "M4 12 H18 M12 5 L19 12 L12 19"),
    sketch!("arrow-left", "Arrow Left", Category::Arrows, &["back", "previous", "west"], "M20 12 H6 M12 5 L5 12 L12 19"),
    sketch!("arrow-up", "Arrow Up", Category::Arrows, &["north", "increase", "top"], "M12 20 V6 M5 12 L12 5 L19 12"),
    sketch!("arrow-down", "Arrow Down", Category::Arrows, &["south", "decrease", "bottom", "download"], "M12 4 V18 M5 12 L12 19 L19 12"),
    sketch!("refresh", "Refresh", Category::Arrows, &["reload", "repeat", "cycle", "rotate"], "A12 12 7.5 35 325 M20 4 V8 H15"),
    sketch!("swap", "Swap", Category::Arrows, &["exchange", "transfer", "trade"], "M3 7 H20 M15 3 L20 7 L15 11 M21 17 H4 M8 13 L4 17 L8 21"),
    sketch!("mail", "Mail", Category::Communication, &["email", "envelope", "letter", "message"], "R3 5 18 14 1.5 M4 7 L12 13 L20 7"),
    sketch!(
        "chat",
        "Chat",
        Category::Communication,
        &["speech", "bubble", "talk", "comment", "message"],
        "M5 4 H19 Q21 4 21 6 V15 Q21 17 19 17 H11 L6 21 V17 H5 Q3 17 3 15 V6 Q3 4 5 4 Z M7 9 H17 M7 12 H14"
    ),
    sketch!(
        "megaphone",
        "Megaphone",
        Category::Communication,
        &["announce", "loud", "marketing", "news"],
        "M3 10 H9 L18 5 V18 L9 14 H3 Z M8 14 L10 20 H6 L5 14 M21 8 V15"
    ),
    sketch!(
        "bell",
        "Bell",
        Category::Communication,
        &["notification", "alert", "ring", "reminder"],
        "M4 17 L6 14 V10 Q6 5 12 5 Q18 5 18 10 V14 L20 17 Z M10 21 H14 M12 3 V5"
    ),
    sketch!(
        "inbox",
        "Inbox",
        Category::Communication,
        &["tray", "receive", "messages"],
        "M3 13 L6 5 H18 L21 13 V19 H3 Z M3 13 H8 L10 16 H14 L16 13 H21"
    ),
    sketch!("document", "Document", Category::Office, &["page", "file", "paper", "text"], "M6 3 H15 L20 8 V21 H6 Z M14 3 V9 H20 M9 13 H17 M9 16 H17"),
    sketch!("folder", "Folder", Category::Office, &["directory", "files", "archive"], "M3 6 H10 L12 9 H21 V19 H3 Z M3 10 H11"),
    sketch!(
        "calendar",
        "Calendar",
        Category::Office,
        &["date", "schedule", "month", "event"],
        "R3 5 18 16 1 M3 10 H21 M7 3 V7 M17 3 V7 M7 14 H9 M15 14 H17 M7 17 H9 M15 17 H17"
    ),
    sketch!(
        "clipboard",
        "Clipboard",
        Category::Office,
        &["list", "tasks", "notes", "checklist"],
        "M8 6 H5 V21 H19 V6 H16 R8 3 8 5 1 M8 12 H16 M8 16 H16"
    ),
    sketch!(
        "pencil",
        "Pencil",
        Category::Office,
        &["edit", "write", "draw", "pen"],
        "M4 20 L5 14 L15 4 Q16 3 17 4 L20 7 Q21 8 20 9 L10 19 Z M13 6 L18 11 M6 14 L10 18"
    ),
    sketch!(
        "briefcase",
        "Briefcase",
        Category::Office,
        &["work", "business", "job", "case"],
        "R3 7 18 13 2 M9 7 V4 H15 V7 M3 12 Q12 16 21 12 M11 13 V16 H13 V13"
    ),
    sketch!("bar-chart", "Bar Chart", Category::Office, &["graph", "statistics", "report", "data"], "M4 4 V20 H21 M8 16 V12 M13 16 V8 M18 16 V4"),
    sketch!("person", "Person", Category::People, &["user", "account", "profile", "human"], "O12 7 3.5 M4 20 V18 Q4 13 8 13 H16 Q20 13 20 18 V20 Z"),
    sketch!(
        "group",
        "Group",
        Category::People,
        &["team", "users", "people", "friends"],
        "O8 7 3 O16.5 8 2.5 M3 20 V17 Q3 13 7 13 H10 Q14 13 14 17 V20 Z M16 14 H18 Q21 14 21 17 V20 H17"
    ),
    sketch!(
        "smiley",
        "Smiley",
        Category::People,
        &["face", "happy", "smile", "emotion"],
        "O12 12 8.5 M7.5 13.5 Q12 19 16.5 13.5 M8.5 9 V10 M15.5 9 V10"
    ),
    sketch!(
        "person-add",
        "Add Person",
        Category::People,
        &["invite", "new user", "join"],
        "O9 7 3.5 M3 20 V17 Q3 13 7 13 H11 Q15 13 15 17 V20 Z M18 7 V13 M15 10 H21"
    ),
    sketch!(
        "badge",
        "Name Badge",
        Category::People,
        &["id", "identity", "card", "employee"],
        "O12 9 5.5 M8 13 L6.5 21 L10 19.5 L12 21 L14 19.5 L17.5 21 L16 13 M9.5 9 L11.5 11 L14.5 7.5"
    ),
    sketch!(
        "leaf",
        "Leaf",
        Category::Nature,
        &["plant", "eco", "green", "growth"],
        "M5 17 Q1 10 9 7 Q14 5 20 3 Q22 16 15 19 Q9 22 5 17 Z M4 21 Q9 15 16 10"
    ),
    sketch!(
        "tree",
        "Pine Tree",
        Category::Nature,
        &["forest", "fir", "evergreen", "winter"],
        "M12 3 L18 9 H16 L21 15 H17 L20 18 H4 L7 15 H3 L8 9 H6 Z M12 18 V22"
    ),
    sketch!(
        "flower",
        "Tulip",
        Category::Nature,
        &["flower", "spring", "garden", "bloom"],
        "O12 12 2.5 M10 9 L9 6 Q9 3 12 3 Q15 3 15 6 L14 9 M15 10 L18 9 Q21 9 21 12 Q21 15 18 15 L15 14 M14 15 L15 18 Q15 21 12 21 Q9 21 9 18 L10 15 M9 14 L6 15 Q3 15 3 12 Q3 9 6 9 L9 10"
    ),
    sketch!(
        "mountain",
        "Mountain",
        Category::Nature,
        &["landscape", "peak", "hiking", "outdoors"],
        "M3 19 L10 6 L16 15 L18 12 L21 19 Z M7 12 L10 13 L13 11"
    ),
    sketch!(
        "paw",
        "Paw Print",
        Category::Nature,
        &["pet", "animal", "dog", "cat"],
        "O5 10 1.8 O9 6 2 O15 6 2 O19 10 1.8 M7 17 Q7 14 10 13 Q12 11 14 13 Q17 14 17 17 Q17 20 14 20 H10 Q7 20 7 17 Z"
    ),
    sketch!(
        "sun",
        "Sun",
        Category::Weather,
        &["sunny", "bright", "day", "summer"],
        "O12 12 4.5 M12 2.5 V5 M12 19 V21.5 M2.5 12 H5 M19 12 H21.5 M5 5 L7 7 M17 17 L19 19 M5 19 L7 17 M17 7 L19 5"
    ),
    sketch!("cloud", "Cloud", Category::Weather, &["cloudy", "overcast", "storage"], "M7 18 C1 18 2 10 7 10 C7 3 17 4 18 11 C22 11 23 18 18 18 Z"),
    sketch!(
        "rain",
        "Rain",
        Category::Weather,
        &["rainy", "shower", "storm", "wet"],
        "M7 14 C2 14 3 8 7 8 C8 2 17 3 18 8 C22 8 22 14 18 14 Z M7 17 L5 20 M12 17 L10 21 M17 17 L15 20"
    ),
    sketch!("lightning", "Lightning", Category::Weather, &["bolt", "thunder", "energy", "flash"], "M14 3 L5 13 H11 L9 21 L19 10 H13 Z"),
    sketch!(
        "moon",
        "Moon",
        Category::Weather,
        &["night", "crescent", "sleep", "dark"],
        "M15 3 Q9 7 12 13 Q15 18 20 16 Q17 22 10 21 Q3 19 3 12 Q3 5 10 3 Z"
    ),
    sketch!(
        "snowflake",
        "Snowflake",
        Category::Weather,
        &["snow", "cold", "winter", "frozen"],
        "M12 3 V21 M4 7.5 L20 16.5 M4 16.5 L20 7.5 M9 5 L12 8 L15 5 M9 19 L12 16 L15 19 M4 11 L8 9.5 L7 6 M20 13 L16 14.5 L17 18"
    ),
    sketch!(
        "droplet",
        "Droplet",
        Category::Weather,
        &["water", "drop", "liquid", "humidity"],
        "M12 3 C14 8 19 12 19 15 C19 19 16 22 12 22 C8 22 5 19 5 15 C5 12 10 8 12 3 Z M8 15 Q8 18 11 19"
    ),
    sketch!("circle", "Circle", Category::Shapes, &["round", "ring", "dot"], "O12 12 8.4"),
    sketch!("square", "Square", Category::Shapes, &["box", "rectangle"], "R4 4 16 16 0"),
    sketch!("triangle", "Triangle", Category::Shapes, &["delta", "pyramid"], "M12 3.5 L21 19.5 H3 Z"),
    sketch!(
        "star",
        "Star",
        Category::Shapes,
        &["favorite", "rating", "award"],
        "M12 3 L14.9 8.8 L21 9.6 L16.6 14 L17.8 20.4 L12 17.4 L6.2 20.4 L7.4 14 L3 9.6 L9.1 8.8 Z"
    ),
    sketch!("hexagon", "Hexagon", Category::Shapes, &["polygon", "honeycomb", "cell"], "M12 3 L20 7.5 V16.5 L12 21 L4 16.5 V7.5 Z"),
    sketch!(
        "heart",
        "Heart",
        Category::Symbols,
        &["love", "like", "favorite", "health"],
        "M12 21 C10 18 3 14 3 9 C3 4 9 2 12 7 C15 2 21 4 21 9 C21 14 14 18 12 21 Z"
    ),
    sketch!("check", "Check Mark", Category::Symbols, &["done", "ok", "yes", "complete", "tick"], "M4 12.5 L9 17.5 L20 6.5"),
    sketch!("plus", "Plus", Category::Symbols, &["add", "new", "more", "positive"], "M12 4.5 V19.5 M4.5 12 H19.5"),
    sketch!("info", "Information", Category::Symbols, &["info", "about", "help", "details"], "O12 12 9 M12 7 V7.8 M12 11 V17 H15 M10 11 H12"),
    sketch!("warning", "Warning", Category::Symbols, &["caution", "alert", "danger", "attention"], "M12 3 L22 20 H2 Z M12 9.5 V14 M12 17 V17.5"),
    sketch!(
        "question",
        "Question",
        Category::Symbols,
        &["help", "ask", "faq", "unknown"],
        "O12 12 9 M9 9 Q9 5 13 6 Q16 6.5 15 10 Q14.5 11.5 12 13 V14 M12 17 V17.5"
    ),
    sketch!("flag", "Flag", Category::Symbols, &["goal", "milestone", "report", "country"], "M5 21 V3 H20 L16 7 L20 11 H5"),
    sketch!(
        "lightbulb",
        "Light Bulb",
        Category::Symbols,
        &["idea", "tip", "insight", "innovation"],
        "M9 17 V15 Q5 13 5 9 Q5 3 12 3 Q19 3 19 9 Q19 13 15 15 V17 Z M9 20 H15 M11 22 H13 M10 9 L12 12 L14 9 M12 12 V17"
    ),
    sketch!(
        "laptop",
        "Laptop",
        Category::Technology,
        &["computer", "notebook", "device"],
        "R5 4 14 12 1 M5 16 L2.5 19 V20 H21.5 V19 L19 16 M10 18 H14"
    ),
    sketch!(
        "mobile",
        "Mobile Phone",
        Category::Technology,
        &["phone", "smartphone", "cell", "device"],
        "R7 2.5 10 19 2 M7 6 H17 M7 17 H17 M11 19.5 H13"
    ),
    sketch!(
        "wifi",
        "Wireless",
        Category::Technology,
        &["wifi", "signal", "network", "internet"],
        "A12 19 10.2 225 315 M7 14 Q12 9.5 17 14 M9.5 16.5 Q12 14 14.5 16.5 M12 19.5 V20"
    ),
    sketch!("monitor", "Monitor", Category::Technology, &["screen", "display", "desktop", "computer"], "R3 4 18 12 1 M12 16 V20 M8 20 H16"),
    sketch!(
        "battery",
        "Battery",
        Category::Technology,
        &["power", "charge", "energy"],
        "R3 7 16 10 1 M19 10 H21 V14 H19 M7 10 V14 M11 10 V14 M15 10 V14"
    ),
    sketch!(
        "code",
        "Code",
        Category::Technology,
        &["programming", "brackets", "developer", "html"],
        "M8 7 L3 12 L8 17 M16 7 L21 12 L16 17 M14 4 L10 20"
    ),
    sketch!("power", "Power", Category::Technology, &["on", "off", "switch", "shutdown"], "A12 12 8.5 -45 225 M12 2.5 V11"),
    sketch!(
        "car",
        "Car",
        Category::Transport,
        &["auto", "vehicle", "drive", "road"],
        "M4 12 L7 6 H17 L20 12 M4 12 H20 L21 15 V18 H3 V15 Z M6 15 H8 M16 15 H18 M5 18 V21 M19 18 V21"
    ),
    sketch!(
        "bicycle",
        "Bicycle",
        Category::Transport,
        &["bike", "cycling", "ride"],
        "O6 16 3.5 O18 16 3.5 M6 16 L10 8 L14 16 Z M14 16 L16 6 H19 M8 8 H11 M16 8 L18 16"
    ),
    sketch!(
        "airplane",
        "Airplane",
        Category::Transport,
        &["plane", "flight", "travel", "airport"],
        "M4 17 L9 12 L3 7 L5 5 L13 9 L18 4 Q20 2 21 4 Q22 6 20 8 L15 13 L19 18 L17 20 L12 16 L7 21 L5 20 L6 17 Z"
    ),
    sketch!(
        "bus",
        "Bus",
        Category::Transport,
        &["coach", "public transport", "transit"],
        "R4 3 16 16 3 M4 7 H20 M4 13 H20 M6 19 V21 M18 19 V21 M8 16 H9 M15 16 H16"
    ),
    sketch!(
        "sailboat",
        "Sailboat",
        Category::Transport,
        &["boat", "ship", "sea", "sailing"],
        "M12 3 V16 H4 Z M14 7 L19 15 H14 Z M3 18 H21 L18 21 H6 Z"
    ),
    sketch!(
        "map-pin",
        "Map Pin",
        Category::Transport,
        &["location", "place", "marker", "map", "travel"],
        "M12 21 C10 18 5 14 5 10 C5 6 8 3 12 3 C16 3 19 6 19 10 C19 14 14 18 12 21 Z O12 10 2.5"
    ),
];

struct CatalogEntry {
    icon: &'static Icon,
    search_fields: [String; 2],
    geometry: OnceLock<Geometry>,
}

struct Geometry {
    pieces: Vec<Piece>,
    paths: Vec<(BezPath, bool)>,
}

struct Catalog {
    entries: Vec<CatalogEntry>,
    ids: std::collections::HashMap<&'static str, usize>,
}

static CATALOG: std::sync::LazyLock<Catalog> = std::sync::LazyLock::new(|| {
    let mut ids = std::collections::HashMap::with_capacity(ICONS.len());
    let entries = ICONS
        .iter()
        .enumerate()
        .map(|(i, icon)| {
            ids.entry(icon.id).or_insert(i);
            CatalogEntry { icon, search_fields: [icon.name.to_lowercase(), icon.category.name().to_lowercase()], geometry: OnceLock::new() }
        })
        .collect();
    Catalog { entries, ids }
});

impl Catalog {
    fn entry(&self, id: &str) -> Option<&CatalogEntry> {
        self.ids.get(id).and_then(|&index| self.entries.get(index))
    }
}

impl CatalogEntry {
    fn geometry(&self) -> &Geometry {
        self.geometry.get_or_init(|| {
            let pieces = match self.icon.parse() {
                Ok(pieces) => pieces,
                Err(error) => {
                    log::error!("icon library: {error}");
                    Vec::new()
                }
            };
            let paths = pieces.iter().filter_map(Piece::path).collect();
            Geometry { pieces, paths }
        })
    }
}

pub fn find(id: &str) -> Option<&'static Icon> {
    CATALOG.entry(id.trim()).map(|entry| entry.icon)
}

/// Search all words across the indexed catalog fields, in catalog order.
pub fn search(query: &str, category: Option<Category>) -> Vec<&'static Icon> {
    let tokens: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    CATALOG
        .entries
        .iter()
        .filter_map(|entry| {
            let icon = entry.icon;
            if category.is_some_and(|category| category != icon.category) {
                return None;
            }
            tokens
                .iter()
                .all(|word| {
                    let word = word.as_str();
                    icon.id.contains(word)
                        || entry.search_fields.iter().any(|field| field.contains(word))
                        || icon.keywords.iter().any(|value| value.contains(word))
                })
                .then_some(icon)
        })
        .collect()
}

impl Icon {
    pub fn parse(&self) -> Result<Vec<Piece>, String> {
        let mut pieces = Vec::new();
        let total = self.parts.iter().try_fold(0usize, |sum, part| sum.checked_add(part.drawing().0.len()));
        if self.parts.len() > 64 || total.is_none_or(|size| size > 65_536) {
            return Err(format!("{}: icon path limit exceeded", self.id));
        }
        for &part in self.parts {
            let (source, filled) = part.drawing();
            let drawing = flatten(source).map_err(|error| format!("{}: {error}", self.id))?;
            pieces.extend(drawing.into_iter().map(|(points, closed)| {
                let style = match (filled, closed) {
                    (true, _) => Treatment::Fill,
                    (false, true) => Treatment::ClosedStroke,
                    (false, false) => Treatment::OpenStroke,
                };
                Piece::new(points, style)
            }));
        }
        Ok(pieces)
    }

    pub fn pieces(&self) -> &'static [Piece] {
        CATALOG.entry(self.id).map_or(&[], |entry| entry.geometry().pieces.as_slice())
    }
}

#[derive(Clone, Copy)]
enum Token {
    Command(char),
    Number(f32),
}

struct Reader<'a> {
    input: &'a str,
}

impl Reader<'_> {
    fn next(&mut self) -> Result<Option<Token>, String> {
        self.input = self.input.trim_start_matches(|ch: char| ch.is_whitespace() || ch == ',');
        let Some(first) = self.input.chars().next() else { return Ok(None) };
        let length = first.len_utf8();
        if first.is_ascii_alphabetic() {
            self.input = &self.input[length..];
            return Ok(Some(Token::Command(first)));
        }
        let tail = &self.input.as_bytes()[length..];
        let digits = tail.iter().take_while(|&&byte| byte.is_ascii_digit() || byte == b'.').count();
        let (number, rest) = self.input.split_at(length + digits);
        self.input = rest;
        let value = number.parse::<f32>().ok().filter(|value| value.is_finite()).ok_or_else(|| format!("bad number {number:?}"))?;
        Ok(Some(Token::Number(value)))
    }
}

type Point = [f32; 2];
type Contour = (Vec<Point>, bool);

#[derive(Default)]
enum ContourState {
    #[default]
    Between,
    Open(Vec<Point>),
}

#[derive(Default)]
struct PathBuilder {
    contours: Vec<Contour>,
    current: ContourState,
}

impl PathBuilder {
    fn end(&mut self, closed: bool) {
        if let ContourState::Open(points) = std::mem::take(&mut self.current)
            && points.len() >= 2
        {
            self.contours.push((points, closed));
        }
    }

    fn apply(&mut self, command: char, [x, y, a, b, c, d]: [f32; 6]) -> Result<(), String> {
        match command {
            'M' => {
                self.end(false);
                self.current = ContourState::Open(vec![[x, y]]);
            }
            'L' | 'H' | 'V' | 'Q' | 'C' => {
                let ContourState::Open(points) = &mut self.current else {
                    return Err(format!("{command} without a current point"));
                };
                let [px, py] = points[points.len() - 1];
                match command {
                    'L' => points.push([x, y]),
                    'H' => points.push([x, py]),
                    'V' => points.push([px, x]),
                    'Q' => {
                        for i in 1..=12 {
                            let t = i as f32 / 12.0;
                            let u = 1.0 - t;
                            points.push([u * u * px + 2.0 * u * t * x + t * t * a, u * u * py + 2.0 * u * t * y + t * t * b]);
                        }
                    }
                    _ => {
                        for i in 1..=16 {
                            let t = i as f32 / 16.0;
                            let u = 1.0 - t;
                            let weights = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
                            let sum = |points: [f32; 4]| weights.into_iter().zip(points).map(|(w, p)| w * p).sum();
                            points.push([sum([px, x, a, c]), sum([py, y, b, d])]);
                        }
                    }
                }
            }
            'A' => {
                let sweep = c - b;
                if a <= 0.0 || sweep.abs() > 720.0 {
                    return Err("bad arc".into());
                }
                let count = (sweep.abs() / 7.5).ceil().max(2.0) as usize;
                let arc = (0..=count).map(|i| polar(x, y, a, b + sweep * i as f32 / count as f32));
                match &mut self.current {
                    ContourState::Between => self.current = ContourState::Open(arc.collect()),
                    ContourState::Open(points) => points.extend(arc),
                }
            }
            'O' => {
                if a <= 0.0 {
                    return Err("bad circle".into());
                }
                self.end(false);
                self.contours.push(((0..48).map(|i| polar(x, y, a, i as f32 * 7.5)).collect(), true));
            }
            'R' => {
                if a <= 0.0 || b <= 0.0 {
                    return Err("bad rectangle".into());
                }
                self.end(false);
                let r = c.clamp(0.0, a.min(b) / 2.0);
                let right = x + a - r;
                let left = x + r;
                let top = y + r;
                let bottom = y + b - r;
                let corners = [(right, top, -90.0), (right, bottom, 0.0), (left, bottom, 90.0), (left, top, 180.0)];
                let mut points: Vec<_> =
                    corners.into_iter().flat_map(|(x, y, start)| (0..=6).map(move |i| polar(x, y, r, start + 15.0 * i as f32))).collect();
                points.dedup();
                self.contours.push((points, true));
            }
            'Z' => self.end(true),
            _ => return Err(format!("unknown command {command:?}")),
        }
        Ok(())
    }
}

fn polar(cx: f32, cy: f32, radius: f32, degrees: f32) -> Point {
    let radians = degrees.to_radians();
    [cx + radius * radians.cos(), cy + radius * radians.sin()]
}

fn flatten(path: &str) -> Result<Vec<Contour>, String> {
    let mut input = Reader { input: path };
    let mut drawing = PathBuilder::default();
    let mut repeat = None;
    while let Some(token) = input.next()? {
        let mut args = [0.0; 6];
        let (command, already) = match token {
            Token::Command(command) => (command, 0),
            Token::Number(value) => {
                args[0] = value;
                (repeat.ok_or("expected a drawing command before the number")?, 1)
            }
        };
        let arity = match command {
            'M' | 'L' => 2,
            'H' | 'V' => 1,
            'Q' => 4,
            'C' => 6,
            'A' | 'R' => 5,
            'O' => 3,
            'Z' => 0,
            _ => return Err(format!("unknown command {command:?}")),
        };
        for arg in &mut args[already..arity] {
            let Some(Token::Number(value)) = input.next()? else { return Err(format!("{command} needs {arity} numbers")) };
            *arg = value;
        }
        drawing.apply(command, args)?;
        repeat = match command {
            'M' => Some('L'),
            'L' | 'H' | 'V' | 'Q' | 'C' => Some(command),
            _ => None,
        };
    }
    drawing.end(false);
    if drawing.contours.iter().any(|(points, _)| points.iter().flatten().any(|p| !p.is_finite())) {
        return Err("coordinate out of range".into());
    }
    Ok(drawing.contours)
}

/// Rasterise the catalog icon into transparent premultiplied RGBA.
pub fn render(icon: &Icon, px: u32, ink: Rgb) -> Rendered {
    let side = px.clamp(8, 4096) as u16;
    let mut ctx = crate::context_pool::CONTEXTS.take(side, side);
    ctx.set_transform(Affine::scale(f64::from(side) / f64::from(GRID)));
    ctx.set_paint(crate::color(ink, 1.0));
    ctx.set_stroke(kurbo::Stroke::new(f64::from(STROKE)).with_caps(kurbo::Cap::Round).with_join(kurbo::Join::Round));
    let scale = Affine::scale(f64::from(side) / f64::from(GRID));
    let mut draw = |path: &BezPath, filled| {
        if crate::path_extent_ok(scale, path) {
            if filled {
                ctx.fill_path(path);
            } else {
                ctx.stroke_path(path);
            }
        }
    };
    if let Some(entry) = CATALOG.entry(icon.id).filter(|entry| std::ptr::eq(entry.icon, icon)) {
        for (path, filled) in &entry.geometry().paths {
            draw(path, *filled);
        }
    } else {
        for piece in icon.parse().unwrap_or_default() {
            if let Some((path, filled)) = piece.path() {
                draw(&path, filled);
            }
        }
    }
    ctx.flush();
    let mut pixels = vec![0; usize::from(side).pow(2) * 4];
    if let Some(target) = vello_cpu::PixmapMut::new(side, side, &mut pixels) {
        ctx.render(target, &mut Resources::new());
    }
    crate::context_pool::CONTEXTS.give_back(ctx);
    Rendered::with_pixels([u32::from(side), u32::from(side)], pixels)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn validate_contour(contour: &Piece) {
        let bounds = if contour.is_filled() { 0.0 } else { STROKE * 0.5 - 0.01 };
        assert!(contour.points.len() >= 2);
        assert!(contour.points.iter().flatten().all(|x| *x >= bounds && *x <= GRID - bounds));
        if contour.is_filled() {
            let points = &contour.points;
            let cycle = points.iter().cycle();
            let corners = cycle.clone().zip(cycle.clone().skip(1)).zip(cycle.skip(2)).take(points.len());
            let mut winding = 0_f32;
            for (([ax, ay], [bx, by]), [cx, cy]) in corners {
                let direction = (bx - ax) * (cy - by) - (by - ay) * (cx - bx);
                if direction.abs() >= 0.0001 {
                    assert!(winding * direction >= 0.0, "different corner winding");
                    winding = direction;
                }
            }
        }
    }

    #[test]
    fn catalog_has_named_nonempty_drawings_with_empty_margins() {
        let mut found = BTreeSet::new();
        assert_eq!(ICONS.len(), 61);
        for entry in ICONS {
            assert!(found.insert(entry.id));
            assert!(!entry.name.is_empty() && !entry.keywords.is_empty());
            let geometry = entry.parse().expect(entry.id);
            assert!(!geometry.is_empty());
            geometry.iter().for_each(validate_contour);

            let image = render(entry, 48, Rgb::BLACK);
            let mut covered = 0;
            for (row, strip) in image.pixels.as_chunks::<{ 48 * 4 }>().0.iter().enumerate() {
                for (col, pixel) in strip.as_chunks::<4>().0.iter().enumerate() {
                    if pixel[3] > 0 {
                        assert!((1..47).contains(&row) && (1..47).contains(&col), "{}", entry.id);
                        covered += 1;
                    }
                }
            }
            assert!(covered > 48, "{}", entry.id);
        }
        for category in Category::ALL {
            assert!(!search("", Some(category)).is_empty());
        }
    }

    #[test]
    fn terms_select_expected_icons_across_categories() {
        let cases = [
            ("Envelope", None, vec!["mail"]),
            ("arrow up", None, vec!["arrow-up"]),
            ("help", Some(Category::Arrows), vec![]),
            ("zzz-nothing", None, vec![]),
        ];
        for (query, category, expected) in cases {
            let actual = search(query, category).into_iter().map(|entry| entry.id).collect::<Vec<_>>();
            assert_eq!(actual, expected, "query {query:?}");
        }
        assert_eq!(search("", None).len(), ICONS.len());
        assert!(search("weather", None).into_iter().any(|i| i.id == "rain"));
        assert!(search("help", Some(Category::Symbols)).into_iter().any(|i| i.id == "question"));
        assert_eq!(Category::parse(" weather "), Some(Category::Weather));
        assert!(find(" heart ").is_some());
        assert!(find("nope").is_none());
        for invalid in ["M1 1 L", "X 1", "L 2 2", "5"] {
            assert!(flatten(invalid).is_err(), "{invalid}");
        }
        validate_contour(&Piece::new(vec![[2., 2.], [22., 2.], [12., 20.]], Treatment::Fill));
    }
}
