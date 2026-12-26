//! Borrow all text from the bounded manifest. Only the list of script references
//! needs storage, and each row is discarded after code generation.
pub struct Row<'a> {
    pub file: &'a str,
    pub family: &'a str,
    pub style: &'a str,
    pub index: u32,
    pub role: Option<&'a str>,
    pub scripts: Vec<&'a str>,
}

pub fn faces(text: &str) -> impl Iterator<Item = Result<Row<'_>, String>> {
    text.lines().enumerate().filter_map(|(at, source)| {
        let line = source.trim();
        if line.is_empty() || line.starts_with('#') {
            return None;
        }
        Some(parse(line).map_err(|reason| format!("font manifest line {}: {reason}", at + 1)))
    })
}

fn parse(line: &str) -> Result<Row<'_>, &'static str> {
    let mut columns = line.split(" | ").map(str::trim);
    let mut next = || columns.next().filter(|s| !s.is_empty()).ok_or("missing face information");
    let family = next()?;
    let style = next()?;
    let location = next()?;
    let tags = next()?;
    // The four provenance fields are consumed separately by the license collector.
    columns.nth(3).ok_or("missing provenance columns")?;
    let role = columns.next().filter(|s| !s.is_empty());
    let (file, index) = if let Some((name, suffix)) = location.rsplit_once('#') {
        (name, suffix.parse().map_err(|_| "invalid collection slot")?)
    } else {
        (location, 0)
    };
    if file.is_empty() || file.contains(['\0', '\r', '\n']) {
        return Err("invalid file name");
    }
    let scripts = tags.split(',').map(str::trim).filter(|tag| !tag.is_empty()).collect();
    Ok(Row { file, family, style, index, role, scripts })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn collection_roles_and_unknown_metadata_are_independent() -> Result<(), String> {
        let rows=faces("# heading\n\nBay | Bold | nested/sea.ttc#3 | Latn, , Hant-HK | OFL | LICENSE | 00 | origin | ui | extra\nBay | Book | b.ttf | Latn | OFL | LICENSE | 11 | origin").collect::<Result<Vec<_>,_>>()?;
        assert_eq!(rows.len(), 2);
        let face = &rows[0];
        assert_eq!((face.family, face.style, face.role), ("Bay", "Bold", Some("ui")));
        assert_eq!((face.file, face.index), ("nested/sea.ttc", 3));
        assert_eq!(face.scripts, ["Latn", "Hant-HK"]);
        assert_eq!((rows[1].index, rows[1].role), (0, None));
        assert!(parse("X | R | x.ttc#4294967296 | Jpan | A | B | C | D").is_err());
        assert!(parse("X | R | x | Jpan").is_err());
        Ok(())
    }
}
