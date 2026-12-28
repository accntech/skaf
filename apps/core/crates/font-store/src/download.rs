//! Publisher links shown when a requested family is unavailable.
//! Documents select a family. They never supply the destination URL.

#[derive(Debug, Eq, PartialEq)]
pub struct FontDownload {
    family: &'static str,
    page: &'static PublisherPage,
}

impl FontDownload {
    const fn new(family: &'static str, page: &'static PublisherPage) -> Self {
        Self { family, page }
    }

    pub fn name(&self) -> &'static str {
        self.family
    }

    pub fn publisher(&self) -> &'static str {
        "Microsoft"
    }

    pub fn url(&self) -> &'static str {
        self.page.url
    }

    pub fn restricted(&self) -> bool {
        self.page.restricted
    }
}

const WINDOWS: &str = "https://learn.microsoft.com/windows/apps/design/downloads";
const CASCADIA: &str = "https://github.com/microsoft/cascadia-code/releases";
const APTOS: &str = "https://www.microsoft.com/download/details.aspx?id=106087";
const SELAWIK: &str = "https://github.com/microsoft/fonts";

/// Data shared by the offers from the same publisher.
#[derive(Debug, Eq, PartialEq)]
struct PublisherPage {
    url: &'static str,
    restricted: bool,
}

impl PublisherPage {
    const fn link(url: &'static str, restricted: bool) -> Self {
        Self { url, restricted }
    }
}

fn matches(family: &str, name: &str) -> bool {
    let Some(head) = family.get(..name.len()) else { return false };
    head.eq_ignore_ascii_case(name) && matches!(family.as_bytes().get(name.len()), None | Some(b' '))
}

static APTOS_PAGE: PublisherPage = PublisherPage::link(APTOS, false);
static CASCADIA_PAGE: PublisherPage = PublisherPage::link(CASCADIA, false);
static WINDOWS_PAGE: PublisherPage = PublisherPage::link(WINDOWS, true);
static SELAWIK_PAGE: PublisherPage = PublisherPage::link(SELAWIK, false);

static PAGES: [FontDownload; 7] = [
    FontDownload::new("Aptos", &APTOS_PAGE),
    FontDownload::new("Cascadia Code", &CASCADIA_PAGE),
    FontDownload::new("Cascadia Mono", &CASCADIA_PAGE),
    FontDownload::new("Segoe Fluent Icons", &WINDOWS_PAGE),
    FontDownload::new("Segoe MDL2 Assets", &WINDOWS_PAGE),
    FontDownload::new("Segoe UI Variable", &WINDOWS_PAGE),
    FontDownload::new("Selawik", &SELAWIK_PAGE),
];

pub fn download_for(family: &str) -> Option<&'static FontDownload> {
    family.split(';').find_map(|candidate| {
        let base = crate::word::charset_base_family(candidate.trim()).trim();
        PAGES.iter().find(|offer| matches(base, offer.name()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_with_faces_and_character_sets_choose_the_first_offer() {
        let page = download_for("aptos").unwrap();
        for query in ["APTOS CE", " Aptos ", "Aptos Display", "Aptos Mono", "Aptos Serif", "aptos narrow", "; Cambria;Aptos;Cascadia Code"] {
            assert!(std::ptr::eq(page, download_for(query).unwrap()), "{query}");
        }
        assert_eq!(page.url(), APTOS);
        assert_eq!(download_for("Selawik Semibold").unwrap().url(), SELAWIK);
    }
    #[test]
    fn related_fonts_can_share_a_link_without_sharing_a_name() {
        for (face, key) in [("Cascadia Code", "Cascadia Code"), ("Cascadia Mono PL", "Cascadia Mono")] {
            let offer = download_for(face).unwrap();
            assert_eq!((offer.url(), offer.name()), (CASCADIA, key));
        }
    }
    #[test]
    fn windows_offers_carry_their_usage_flag() {
        for family in ["Segoe UI Variable Text", "segoe fluent icons", "Segoe MDL2 Assets"] {
            let page = download_for(family).unwrap();
            assert!(page.restricted());
            assert_eq!(page.url(), WINDOWS);
        }
        assert_eq!(PAGES.iter().filter(|offer| offer.restricted()).count(), 3);
    }
    #[test]
    fn no_fuzzy_matching_or_custom_urls() {
        for name in [
            "Aptosa",
            "Apt",
            "Aptosé",
            "é",
            "Calibri",
            "Consolas",
            "Cambria",
            "Arial",
            "Cascadia",
            "Segoe UI",
            "Segoe UI Symbol",
            "Segoe UI Semibold",
            "Segoe Print",
            "",
            " ; ",
            "https://example.org",
            "Aptos/redirect",
        ] {
            assert!(download_for(name).is_none(), "{name}");
        }
    }
    #[test]
    fn links_stay_on_publisher_sites() {
        for page in &PAGES {
            assert_eq!(page.publisher(), "Microsoft");
            let path = page.url().strip_prefix("https://").unwrap();
            assert!(["github.com/microsoft/", "www.microsoft.com/", "learn.microsoft.com/"].iter().any(|base| path.starts_with(base)));
            let listed = download_for(page.name()).unwrap();
            assert!(std::ptr::eq(listed, page));
        }
    }
}
