//! Read optional font manifests and identify their supported scripts.
#![forbid(unsafe_code)]

#[cfg(feature = "files")]
mod files;
#[cfg(feature = "files")]
pub use files::{Asset, PackRoot};

/// Regular and semibold are linked once by the editor and PDF font code.
#[cfg(feature = "inter")]
pub static INTER_REGULAR: &[u8] = include_bytes!("../../../assets/fonts/Inter-Regular.ttf");
#[cfg(feature = "inter")]
pub static INTER_SEMIBOLD: &[u8] = include_bytes!("../../../assets/fonts/Inter-SemiBold.ttf");

/// The license provenance columns are optional in older Docs font packs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provenance {
    Required,
    Optional,
}

/// A manifest row borrows its metadata, so only its list of scripts is allocated.
#[derive(Debug, PartialEq, Eq)]
pub struct Face<'a> {
    pub file: &'a str,
    pub family: &'a str,
    pub style: &'a str,
    /// No slot means the manifest describes the file as a whole.
    pub index: Option<u32>,
    pub role: Option<&'a str>,
    pub scripts: Vec<&'a str>,
}

pub fn faces(text: &str, provenance: Provenance) -> impl Iterator<Item = Result<Face<'_>, String>> {
    text.lines().enumerate().filter_map(move |(at, source)| {
        let line = source.trim();
        if line.is_empty() || line.starts_with('#') {
            return None;
        }
        Some(parse(line, provenance).map_err(|reason| format!("font manifest line {}: {reason}", at + 1)))
    })
}

fn parse(line: &str, provenance: Provenance) -> Result<Face<'_>, &'static str> {
    let mut columns = line.split(" | ").map(str::trim);
    let mut next = || columns.next().filter(|s| !s.is_empty()).ok_or("missing face information");
    let family = next()?;
    let style = next()?;
    let location = next()?;
    let tags = next()?;
    // The license collector consumes the four provenance columns separately.
    if columns.nth(3).is_none() && provenance == Provenance::Required {
        return Err("missing provenance columns");
    }
    let role = columns.next().filter(|s| !s.is_empty());
    let (file, index) = if let Some((name, suffix)) = location.rsplit_once('#') {
        (name, Some(suffix.parse().map_err(|_| "invalid collection slot")?))
    } else {
        (location, None)
    };
    if file.is_empty() || file.contains(['\0', '\r', '\n']) {
        return Err("invalid file name");
    }
    let scripts = tags.split(',').map(str::trim).filter(|tag| !tag.is_empty()).collect();
    Ok(Face { file, family, style, index, role, scripts })
}

/// A regional script tag also matches its base script.
pub fn supports_script(tags: &[&str], script: &str) -> bool {
    tags.iter().any(|tag| *tag == script || tag.strip_prefix(script).is_some_and(|suffix| suffix.starts_with('-')))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collection_roles_and_provenance_are_read_independently() -> Result<(), String> {
        let rows = faces(
            "# heading\n\nBay | Bold | nested/sea.ttc#3 | Latn, , Hant-HK | OFL | LICENSE | 00 | origin | ui | extra\nBay | Book | b.ttf | Latn | OFL | LICENSE | 11 | origin",
            Provenance::Required,
        )
        .collect::<Result<Vec<_>, _>>()?;
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].file, rows[0].index, rows[0].role), ("nested/sea.ttc", Some(3), Some("ui")));
        assert_eq!(rows[0].scripts, ["Latn", "Hant-HK"]);
        assert!(supports_script(&rows[0].scripts, "Hant"));
        assert!(!supports_script(&rows[0].scripts, "Han"));
        assert_eq!((rows[1].index, rows[1].role), (None, None));
        assert!(parse("X | R | x.ttc#4294967296 | Jpan | A | B | C | D", Provenance::Required).is_err());
        assert!(parse("X | R | x | Jpan", Provenance::Required).is_err());
        assert_eq!(parse("X | R | x.ttc#0 | Jpan", Provenance::Optional)?.index, Some(0));
        Ok(())
    }
}
