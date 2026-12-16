//! Baya PDF accessibility analysis, structure editing and tagged PDF generation.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

use std::collections::{BTreeSet, HashMap};

use craft_pdf::cos::Document;

mod alt;
mod autotag;
mod autotag_fields;
mod autotag_roles;
mod autotag_running;
mod content;
mod heading_levels;
mod headings;
mod layout_table;
mod report;
mod structure;
mod tags;
mod untagged;
mod untagged_wraps;

#[cfg(test)]
thread_local! {
    /// Marked-content stack entries read to decide which marks enclose an operator, for the tests
    /// that keep that constant per operator.
    static MARK_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Page content passes made to find figure bounds.
    static BOUNDS_PASSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Counts `n` marked-content stack reads (tests only).
fn count_mark_reads(_amount: usize) {
    #[cfg(test)]
    MARK_READS.set(MARK_READS.get().saturating_add(_amount));
}

pub use alt::{AltError, ArtifactError, Figure, figures, mark_decorative, mark_tag_artifact, set_alt};
pub use autotag::{AutoTagError, AutoTagResult, RunningText, autotag_text, running_text};
pub use autotag_fields::tag_form_fields;
pub use heading_levels::{TextBlock, heading_levels};
pub use headings::{Heading, MAX_HEADINGS, headings, headings_with_truncation};
pub use layout_table::{LayoutTableError, layout_table_to_blocks};
pub use report::{REPORT_WORDS, report_html};
pub use tags::{TagContentItem, TagError, TagInfo, TagPlacement, TagProperty, move_tag, set_tag_property, tag_content, tags};
pub use untagged::{MarkedPage, NO_TAGS, SkippedPage, UntaggedArtifacts, UntaggedError, mark_untagged_artifacts, plan_untagged_artifacts};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Category {
    Document,
    PageContent,
    Forms,
    AlternateText,
    Tables,
    Lists,
    Headings,
}

impl Category {
    pub const ALL: [Category; 7] =
        [Category::Document, Category::PageContent, Category::Forms, Category::AlternateText, Category::Tables, Category::Lists, Category::Headings];

    pub fn label(self) -> &'static str {
        ["Document", "Page Content", "Forms", "Alternate Text", "Tables", "Lists", "Headings"][self as usize]
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Rule {
    PermissionFlag,
    ImageOnly,
    TaggedPdf,
    LogicalReadingOrder,
    PrimaryLanguage,
    Title,
    Bookmarks,
    ColorContrast,
    TaggedContent,
    TaggedAnnotations,
    TabOrder,
    CharacterEncoding,
    TaggedMultimedia,
    ScreenFlicker,
    Scripts,
    TimedResponses,
    NavigationLinks,
    TaggedFormFields,
    FieldDescriptions,
    FiguresAltText,
    NestedAltText,
    AltTextAssociated,
    AltTextHidesAnnotation,
    OtherElementsAltText,
    TableRows,
    TableCells,
    TableHeaders,
    TableRegularity,
    TableSummary,
    ListItems,
    LblLBody,
    HeadingNesting,
}

impl Rule {
    pub const ALL: [Rule; 32] = [
        Rule::PermissionFlag,
        Rule::ImageOnly,
        Rule::TaggedPdf,
        Rule::LogicalReadingOrder,
        Rule::PrimaryLanguage,
        Rule::Title,
        Rule::Bookmarks,
        Rule::ColorContrast,
        Rule::TaggedContent,
        Rule::TaggedAnnotations,
        Rule::TabOrder,
        Rule::CharacterEncoding,
        Rule::TaggedMultimedia,
        Rule::ScreenFlicker,
        Rule::Scripts,
        Rule::TimedResponses,
        Rule::NavigationLinks,
        Rule::TaggedFormFields,
        Rule::FieldDescriptions,
        Rule::FiguresAltText,
        Rule::NestedAltText,
        Rule::AltTextAssociated,
        Rule::AltTextHidesAnnotation,
        Rule::OtherElementsAltText,
        Rule::TableRows,
        Rule::TableCells,
        Rule::TableHeaders,
        Rule::TableRegularity,
        Rule::TableSummary,
        Rule::ListItems,
        Rule::LblLBody,
        Rule::HeadingNesting,
    ];
    pub fn id(self) -> &'static str {
        RULES[self as usize].0
    }
    pub fn category(self) -> Category {
        RULES[self as usize].1
    }
    pub fn name(self) -> &'static str {
        RULES[self as usize].2
    }
    pub fn description(self) -> &'static str {
        RULES[self as usize].3
    }
    pub fn explanation(self) -> &'static str {
        RULES[self as usize].4
    }
    pub fn manual(self) -> bool {
        use Rule::*;
        matches!(self, LogicalReadingOrder | NavigationLinks | ColorContrast | TimedResponses | Scripts | ScreenFlicker)
    }
    pub fn from_id(id: &str) -> Option<Self> {
        RULES.iter().position(|row| row.0 == id).map(|n| Self::ALL[n])
    }
    pub fn on_by_default(self) -> bool {
        !matches!(self, Self::ColorContrast)
    }
}

// The labels and message IDs are shared with the UI translation catalogue.
use Category as C;
type Metadata = (&'static str, Category, &'static str, &'static str, &'static str);
static RULES: [Metadata; 32] = [
    (
        "permission-flag",
        C::Document,
        "Accessibility permission flag",
        "Accessibility permission flag is set",
        "Security settings must allow assistive technology to read the content (\"Enable text access for screen reader devices\"). Change the document's security to allow it.",
    ),
    (
        "image-only",
        C::Document,
        "Image-only PDF",
        "Document is not image-only PDF",
        "Pages that are only pictures of text can't be read aloud or searched. Recognize text (OCR) to add a text layer.",
    ),
    (
        "tagged-pdf",
        C::Document,
        "Tagged PDF",
        "Document is tagged PDF",
        "Tags give the document a logical structure that assistive technology follows. Tag the document (Automatically tag PDF).",
    ),
    (
        "logical-reading-order",
        C::Document,
        "Logical Reading Order",
        "Document structure provides a logical reading order",
        "Check that the tags read in the order a sighted reader would. Use the Reading Order tool or the Tags panel to correct it.",
    ),
    (
        "primary-language",
        C::Document,
        "Primary language",
        "Text language is specified",
        "Screen readers choose their voice from the document's language. Set it in Document Properties > Advanced > Language.",
    ),
    (
        "title",
        C::Document,
        "Title",
        "Document title is showing in title bar",
        "The window should show a meaningful title rather than the file name. Set a title and Initial View > Show: Document Title.",
    ),
    (
        "bookmarks",
        C::Document,
        "Bookmarks",
        "Bookmarks are present in large documents",
        "Documents of more than 20 pages need bookmarks for navigation. Add bookmarks for the main sections.",
    ),
    (
        "color-contrast",
        C::Document,
        "Color contrast",
        "Document has appropriate color contrast",
        "Text must contrast enough with its background for people with low vision. Check the colours by eye or with a contrast tool.",
    ),
    (
        "tagged-content",
        C::PageContent,
        "Tagged content",
        "All page content is tagged",
        "Everything on a page must be tagged or marked as an artifact (decoration, headers, footers). Tag the untagged content.",
    ),
    (
        "tagged-annotations",
        C::PageContent,
        "Tagged annotations",
        "All annotations are tagged",
        "Comments, links and fields must be in the tag tree to be announced. Tag the annotations.",
    ),
    (
        "tab-order",
        C::PageContent,
        "Tab order",
        "Tab order is consistent with structure order",
        "Pages with links, comments or fields should tab in structure order. The fix sets each page's tab order to Use Document Structure.",
    ),
    (
        "character-encoding",
        C::PageContent,
        "Character encoding",
        "Reliable character encoding is provided",
        "Fonts must map their characters to Unicode so text can be read and copied. Fix the fonts or recreate the PDF.",
    ),
    (
        "tagged-multimedia",
        C::PageContent,
        "Tagged multimedia",
        "All multimedia objects are tagged",
        "Video, sound and rich media must be tagged to be announced. Tag the multimedia annotations.",
    ),
    (
        "screen-flicker",
        C::PageContent,
        "Screen flicker",
        "Page will not cause screen flicker",
        "Animation that flashes can cause seizures. Check scripts and media for flicker.",
    ),
    (
        "scripts",
        C::PageContent,
        "Scripts",
        "No inaccessible scripts",
        "Scripted content must be usable with a keyboard and assistive technology. Check the document's scripts.",
    ),
    (
        "timed-responses",
        C::PageContent,
        "Timed responses",
        "Page does not require timed responses",
        "People may need more time to respond. Check that nothing has a time limit.",
    ),
    (
        "navigation-links",
        C::PageContent,
        "Navigation links",
        "Navigation links are not repetitive",
        "Repeated navigation links should be skippable. Check links that appear on every page.",
    ),
    (
        "tagged-form-fields",
        C::Forms,
        "Tagged form fields",
        "All form fields are tagged",
        "Form fields must be in the tag tree (Form tags) to be announced. Tag the form fields.",
    ),
    (
        "field-descriptions",
        C::Forms,
        "Field descriptions",
        "All form fields have description",
        "Each field needs a tooltip that says what to enter. Add one in Field Properties > General > Tooltip.",
    ),
    (
        "figures-alt-text",
        C::AlternateText,
        "Figures alternate text",
        "Figures require alternate text",
        "Pictures need alternate text that describes them, or must be marked decorative. Add alternate text to each figure.",
    ),
    (
        "nested-alt-text",
        C::AlternateText,
        "Nested alternate text",
        "Alternate text that will never be read",
        "Alternate text inside an element that already has alternate text is never read. Remove the inner alternate text.",
    ),
    (
        "alt-text-associated",
        C::AlternateText,
        "Associated with content",
        "Alternate text must be associated with some content",
        "Alternate text on an element without page content is never reached. Remove it or attach the element to content.",
    ),
    (
        "alt-text-hides-annotation",
        C::AlternateText,
        "Hides annotation",
        "Alternate text should not hide annotation",
        "Alternate text on an element that contains a link or field hides that annotation from assistive technology. Move the alternate text.",
    ),
    (
        "other-elements-alt-text",
        C::AlternateText,
        "Other elements alternate text",
        "Other elements that require alternate text",
        "Formulas and similar non-text elements need alternate text. Add alternate text to them.",
    ),
    (
        "table-rows",
        C::Tables,
        "Rows",
        "TR must be a child of Table, THead, TBody, or TFoot",
        "Table rows belong directly in a table or its head, body or foot. Fix the table's tags.",
    ),
    ("table-cells", C::Tables, "TH and TD", "TH and TD must be children of TR", "Table cells belong in a row. Fix the table's tags."),
    (
        "table-headers",
        C::Tables,
        "Headers",
        "Tables should have headers",
        "Header cells (TH) tell listeners what each column or row holds. Mark the header cells.",
    ),
    (
        "table-regularity",
        C::Tables,
        "Regularity",
        "Tables must contain the same number of columns in each row and rows in each column",
        "Irregular tables confuse cell navigation. Give every row the same number of cells (counting spans).",
    ),
    (
        "table-summary",
        C::Tables,
        "Summary",
        "Tables must have a summary",
        "A summary describes the table's purpose and layout. Add a Summary attribute to each table.",
    ),
    ("list-items", C::Lists, "List items", "LI must be a child of L", "List items belong in a list. Fix the list's tags."),
    (
        "lbl-lbody",
        C::Lists,
        "Lbl and LBody",
        "Lbl and LBody must be children of LI",
        "List labels and bodies belong in a list item. Fix the list's tags.",
    ),
    (
        "heading-nesting",
        C::Headings,
        "Appropriate nesting",
        "Appropriate nesting",
        "Heading levels shouldn't skip (an H1 followed by an H3). Retag the headings.",
    ),
];
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Status {
    Passed,
    Failed,
    /// Needs manual check.
    Manual,
    /// Not checked (deselected or skipped).
    Skipped,
}

impl Status {
    pub fn label(self) -> &'static str {
        ["Passed", "Failed", "Needs manual check", "Skipped"][self as usize]
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct Finding {
    /// 0-based page, when the problem is on a page.
    pub page: Option<usize>,
    /// Indirect structure element that caused the finding, when one is available.
    pub object: Option<craft_pdf::cos::ObjRef>,
    /// Bounds in PDF user space when the affected content can be located safely.
    pub bbox: Option<[f64; 4]>,
    pub message: String,
    /// The English sentence with a hole, such as `{p}` or `{what}`, where each value went.
    pub pattern: &'static str,
    /// What goes in each of `pattern`'s holes, by the hole's name (`"{p}"`, braces included).
    pub values: Vec<(&'static str, String)>,
}

pub type Words<'a> = &'a dyn Fn(&str) -> String;
pub fn in_english(s: &str) -> String {
    String::from(s)
}
/// Only placeholders in the template can be substituted. A value from a
/// document is never interpreted as another format string.
pub fn say(pattern: &str, values: &[(&str, String)]) -> String {
    if values.is_empty() {
        return pattern.into();
    }
    let mut rendered = String::with_capacity(pattern.len());
    let mut offset = 0;
    for (end, _) in pattern.match_indices('}') {
        let part = &pattern[offset..=end];
        let Some(start) = part.find('{') else {
            rendered.push_str(part);
            offset = end + 1;
            continue;
        };
        let (prefix, marker) = part.split_at(start);
        rendered.push_str(prefix);
        let replacement = values.iter().find_map(|(name, v)| (*name == marker).then_some(v.as_str()));
        rendered.push_str(replacement.unwrap_or(marker));
        offset = end + 1;
    }
    rendered.push_str(&pattern[offset..]);
    rendered
}
impl Finding {
    pub fn plain(page: Option<usize>, sentence: &'static str) -> Self {
        Self::worded(page, sentence, Vec::new())
    }
    pub fn worded(page: Option<usize>, pattern: &'static str, values: Vec<(&'static str, String)>) -> Self {
        Self { pattern, page, message: say(pattern, &values), values, bbox: None, object: None }
    }
    pub fn nested(page: Option<usize>, pattern: &'static str, what: &'static str, mut values: Vec<(&'static str, String)>) -> Self {
        values.push(("{what}", what.into()));
        let mut result = Self { pattern, page, message: String::new(), values, bbox: None, object: None };
        result.message = result.said(&in_english);
        result
    }
    pub fn said(&self, words: Words) -> String {
        let template = words(self.pattern);
        if let Some((_, detail)) = self.values.iter().find(|entry| entry.0 == "{what}") {
            return say(&template.replace("{what}", &words(detail)), &self.values);
        }
        say(&template, &self.values)
    }
}
const MAX_FINDINGS: usize = 200;
const AND_MORE: &str = "… and {n} more";
pub const WORDINGS: &[&str] = &[
    // Document rules.
    "The security settings don't allow screen readers to read the text",
    "No page has text: the document appears to be images of pages",
    "The document has no tags (structure tree)",
    "The document isn't marked as tagged (MarkInfo Marked)",
    "No document language is set",
    "The document has no title",
    "The window shows the file name, not the title (Initial View > Show)",
    "{n} pages and no bookmarks",
    // Page content and forms.
    "The document isn't tagged, so none of its content is",
    "Page {p}: {n} untagged content item",
    "Page {p}: {n} untagged content items",
    "Form field on page {p} isn't tagged",
    "{} annotation on page {p} isn't tagged",
    "Page {p} doesn't tab in structure order",
    "Font {} on page {p} doesn't map its characters to Unicode",
    "Font (unnamed) on page {p} doesn't map its characters to Unicode",
    "Field \"{}\" on page {p} has no description (tooltip)",
    // The structure rules: the two frames, then what goes in their `{what}`.
    "{ty} element: {what}",
    "{ty} element on page {p}: {what}",
    "no alternate text",
    "its alternate text is inside another element's and will never be read",
    "alternate text on an element with no page content",
    "alternate text hides an annotation inside it",
    "not in a Table, THead, TBody or TFoot",
    "not in a TR",
    "no header cells (TH)",
    "rows have between {min} and {max} columns",
    "no summary",
    "not in an L (list)",
    "not in an LI (list item)",
    "the first heading is an H{n}; headings should not skip levels",
    "H{n} follows an H{d}; headings should not skip levels",
    // The summary at the end of a long list.
    AND_MORE,
];

#[derive(Clone, Debug, PartialEq)]
pub struct RuleResult {
    pub rule: Rule,
    pub status: Status,
    pub findings: Vec<Finding>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    /// The rules to run; the others are reported as Skipped.
    pub rules: BTreeSet<Rule>,
    /// 0-based pages for the page rules (`None`: all pages).
    pub pages: Option<Vec<usize>>,
}

impl Default for Options {
    fn default() -> Self {
        let mut rules = BTreeSet::from(Rule::ALL);
        rules.remove(&Rule::ColorContrast);
        Self { rules, pages: None }
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    pub results: Vec<RuleResult>,
}
impl Report {
    pub fn result(&self, rule: Rule) -> Option<&RuleResult> {
        self.results.get(rule as usize).filter(|v| v.rule == rule).or_else(|| self.results.iter().find(|row| row.rule == rule))
    }
    pub fn count(&self, status: Status) -> usize {
        self.results.iter().map(|r| usize::from(r.status == status)).sum()
    }
    pub fn in_category(&self, category: Category) -> impl Iterator<Item = &RuleResult> {
        self.results.iter().filter(move |row| category == row.rule.category())
    }
}
impl RuleResult {
    fn empty(rule: Rule, status: Status) -> Self {
        Self { rule, status, findings: vec![] }
    }
    fn complete(rule: Rule, mut findings: Vec<Finding>, count: usize) -> Self {
        if count > MAX_FINDINGS {
            findings.truncate(MAX_FINDINGS);
            findings.push(Finding::worded(None, AND_MORE, vec![("{n}", (count - MAX_FINDINGS).to_string())]));
        }
        let status = if findings.is_empty() { Status::Passed } else { Status::Failed };
        Self { rule, status, findings }
    }
}
fn attach_boxes(doc: &Document, results: &mut [RuleResult]) {
    let mut index = HashMap::new();
    let mut pending = results
        .iter_mut()
        .filter(|r| r.rule.category() == Category::AlternateText)
        .flat_map(|row| row.findings.iter_mut())
        .filter(|f| f.object.is_some())
        .peekable();
    if pending.peek().is_none() {
        return;
    }
    for figure in figures(doc) {
        if let (Some(page), Some(rect)) = (figure.page, figure.bbox)
            && rect.iter().all(|x| x.is_finite())
            && rect[0] < rect[2]
            && rect[1] < rect[3]
        {
            index.insert((figure.obj, page), rect);
        }
    }
    for item in pending {
        if let Some(rect) = item.object.zip(item.page).and_then(|key| index.get(&key)) {
            item.bbox = Some(*rect);
        }
    }
}
pub fn check(doc: &Document, options: &Options) -> Report {
    let active = |r: &Rule| options.rules.contains(r) && !r.manual();
    let page_based = |r: &Rule| matches!(r.category(), C::Document | C::Forms | C::PageContent);
    let needs_pages = options.rules.iter().any(|r| active(r) && page_based(r));
    let needs_tree = options.rules.iter().any(|r| active(r) && !page_based(r));
    let pages = if needs_pages || needs_tree { baya_pdf_model::pages(doc) } else { Vec::new() };
    let selected = match options.pages.as_deref() {
        None => (0..pages.len()).collect::<Vec<_>>(),
        Some(list) => list.iter().copied().filter(|&n| n < pages.len()).collect(),
    };
    let tagged = needs_pages && structure::has_struct_tree(doc);
    let scan = if options.rules.iter().any(|rule| matches!(rule, Rule::ImageOnly | Rule::TaggedContent | Rule::CharacterEncoding)) {
        content::Scan::run(doc, &pages, &selected)
    } else {
        content::Scan::default()
    };
    let mut page_results = content::check_pages(doc, &options.rules, &pages, &selected, &scan, tagged);
    let mut tree = if needs_tree { structure::run(doc, &pages, &options.rules) } else { Default::default() };
    let mut results = Vec::with_capacity(Rule::ALL.len());
    for rule in Rule::ALL {
        let result = if !active(&rule) {
            RuleResult::empty(rule, if options.rules.contains(&rule) { Status::Manual } else { Status::Skipped })
        } else if !page_based(&rule) {
            let (list, total) = tree.remove(&rule).unwrap_or_default();
            RuleResult::complete(rule, list, total)
        } else {
            let (list, total) = if rule.category() == C::Document {
                let entries = content::document_rule(doc, rule, &pages, &scan);
                let count = entries.len();
                (entries, count)
            } else {
                page_results.remove(&rule).unwrap_or_default()
            };
            let uncertain = match rule {
                Rule::ImageOnly => !scan.has_text,
                Rule::TaggedContent | Rule::CharacterEncoding => list.is_empty(),
                _ => false,
            };
            if uncertain && !scan.incomplete.is_empty() { RuleResult::empty(rule, Status::Manual) } else { RuleResult::complete(rule, list, total) }
        };
        results.push(result);
    }
    attach_boxes(doc, &mut results);
    Report { results }
}

#[cfg(test)]
mod tests;
