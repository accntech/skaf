use std::io::Cursor;

use calamine::vba::VbaProject;
use compound::{CompoundFile, EntryKind, Limits};

use crate::Error;

pub(super) const MAX_PROJECT_BYTES: u64 = 8 << 20;
const MAX_PROJECT_METADATA: u64 = 64 << 10;
// The reader loads compressed module streams together. Bound their cumulative
// input so even highly compressed modules have a limited working set.
const MAX_MODULE_STREAM_BYTES: u64 = 192 << 10;
const INVALID_VBA: Error = Error::Edit("The workbook's VBA project could not be read.");

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MacroSource {
    pub module: String,
    pub name: String,
    pub source: String,
}

pub(super) fn module_source(bytes: &[u8], module: &str) -> Result<Option<String>, Error> {
    let (project, _) = open_viewable_project(bytes)?;
    let Some(name) = project
        .get_module_names()
        .into_iter()
        .find(|name| name.eq_ignore_ascii_case(module))
    else {
        return Ok(None);
    };
    let source = project.get_module(name).map_err(|_| INVALID_VBA)?;
    Ok((!source.trim().is_empty()).then_some(source))
}

pub(super) fn visible_macros(bytes: &[u8]) -> Result<Vec<MacroSource>, Error> {
    let (project, metadata) = open_viewable_project(bytes)?;
    let mut macros = Vec::new();
    let mut source_bytes = 0;
    for name in project.get_module_names() {
        // Procedure modules appear as Module entries. Worksheet events, classes,
        // and form code have distinct entries in the PROJECT metadata.
        if !metadata.split(|&byte| byte == b'\n').any(|line| {
            line.strip_suffix(b"\r")
                .unwrap_or(line)
                .strip_prefix(b"Module=")
                .is_some_and(|module| module.eq_ignore_ascii_case(name.as_bytes()))
        }) {
            continue;
        }
        let source = project.get_module(name).map_err(|_| INVALID_VBA)?;
        for (procedure, source) in public_subs(&source) {
            source_bytes += source.len();
            if source_bytes > 4 << 20 || macros.len() >= 1024 {
                return Err(Error::Edit(
                    "This VBA project has too much source to display.",
                ));
            }
            macros.push(MacroSource {
                module: name.to_owned(),
                name: procedure.to_owned(),
                source: source.to_owned(),
            });
        }
    }
    macros.sort_by(|left, right| (&left.module, &left.name).cmp(&(&right.module, &right.name)));
    Ok(macros)
}

fn open_viewable_project(bytes: &[u8]) -> Result<(VbaProject, Vec<u8>), Error> {
    let compound = CompoundFile::open_with(bytes, Limits::new(1024, MAX_PROJECT_BYTES))
        .map_err(|_| INVALID_VBA)?;
    if !compound.has_stream("VBA/dir") || compound.find("_VBA_PROJECT_CUR").is_ok() {
        return Err(INVALID_VBA);
    }
    let metadata = compound
        .read_path_capped("PROJECT", MAX_PROJECT_METADATA)
        .map_err(|_| INVALID_VBA)?;
    if !project_is_viewable(&metadata) {
        return Err(Error::Edit(
            "The VBA project is locked or its visibility could not be verified. Open it in Excel to view its code.",
        ));
    }
    let size = compound
        .walk()
        .into_iter()
        .filter_map(|id| {
            let entry = compound.entry(id)?;
            let path = compound.path(id)?;
            let (storage, _) = path.split_once('/')?;
            (entry.kind == EntryKind::Stream && storage.eq_ignore_ascii_case("VBA"))
                .then_some(entry.size)
        })
        .try_fold(0u64, u64::checked_add)
        .ok_or(INVALID_VBA)?;
    if size > MAX_MODULE_STREAM_BYTES {
        return Err(Error::Edit(
            "This VBA project is too large for the worksheet code viewer.",
        ));
    }
    drop(compound);

    // The external reader can reject malformed legacy modules by panicking.
    // Contain that failure so a bad project cannot terminate the workbook UI.
    let project = std::panic::catch_unwind(|| VbaProject::new(&mut Cursor::new(bytes)))
        .map_err(|_| INVALID_VBA)?
        .map_err(|_| INVALID_VBA)?;
    Ok((project, metadata))
}

fn public_subs(source: &str) -> Vec<(&str, &str)> {
    let mut macros = Vec::new();
    let mut offset = 0;
    let mut declaration = None;
    for statement in source.split_inclusive(['\n', '\r']) {
        let length = statement.len();
        for (start, end) in statement_spans(statement) {
            let clean = statement[start..end].trim();
            let mut words = clean.split_whitespace();
            let first = words.next().unwrap_or_default();
            if first.eq_ignore_ascii_case("Option")
                && words
                    .next()
                    .is_some_and(|word| word.eq_ignore_ascii_case("Private"))
                && words
                    .next()
                    .is_some_and(|word| word.eq_ignore_ascii_case("Module"))
            {
                return Vec::new();
            }
            if let Some((name, start)) = declaration {
                if first.eq_ignore_ascii_case("End")
                    && words.next().is_some_and(|word| {
                        word.split([':', '\''])
                            .next()
                            .unwrap_or_default()
                            .eq_ignore_ascii_case("Sub")
                    })
                {
                    macros.push((name, source[start..offset + end].trim_end()));
                    declaration = None;
                }
            } else {
                let mut keyword = first;
                while keyword.eq_ignore_ascii_case("Public")
                    || keyword.eq_ignore_ascii_case("Static")
                {
                    keyword = words.next().unwrap_or_default();
                }
                if keyword.eq_ignore_ascii_case("Sub")
                    && let Some(signature) = words.next()
                {
                    let name = signature.split('(').next().unwrap_or_default();
                    let mut chars = name.chars();
                    if chars.next().is_some_and(char::is_alphabetic)
                        && chars.all(|ch| ch.is_alphanumeric() || ch == '_')
                    {
                        declaration = Some((name, offset + start));
                    }
                }
            }
        }
        offset += length;
    }
    macros
}

fn statement_spans(line: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut start = 0;
    let mut in_string = false;
    for (index, byte) in line.bytes().enumerate() {
        match byte {
            b'"' => in_string = !in_string,
            b'\'' if !in_string => {
                spans.push((start, index));
                return spans;
            }
            b':' if !in_string && line.as_bytes().get(index + 1) != Some(&b'=') => {
                if line[start..index]
                    .trim_start()
                    .split_whitespace()
                    .next()
                    .is_some_and(|word| word.eq_ignore_ascii_case("Rem"))
                {
                    return spans;
                }
                spans.push((start, index));
                start = index + 1;
            }
            _ => {}
        }
    }
    spans.push((start, line.len()));
    spans
}

fn project_is_viewable(metadata: &[u8]) -> bool {
    // Read only the protection and visibility flags defined by MS-OVBA 2.3.1.
    // Password records and locked projects are never opened by the VBA reader.
    let field = |prefix: &[u8]| {
        let mut values = metadata.split(|&byte| byte == b'\n').filter_map(|line| {
            line.strip_suffix(b"\r")
                .unwrap_or(line)
                .strip_prefix(prefix)
        });
        let value = values.next()?.strip_suffix(b"\"")?;
        values.next().is_none().then_some(value)
    };
    field(b"CMG=\"").is_some_and(|value| matches_project_flag(value, &[0; 4]))
        && field(b"GC=\"").is_some_and(|value| matches_project_flag(value, &[0xff]))
}

fn matches_project_flag(hex: &[u8], expected: &[u8]) -> bool {
    if hex.len() % 2 != 0 || !(16..=28).contains(&hex.len()) {
        return false;
    }
    let Ok(bytes) = hex
        .chunks_exact(2)
        .map(|pair| {
            let digits = std::str::from_utf8(pair).map_err(|_| ())?;
            u8::from_str_radix(digits, 16).map_err(|_| ())
        })
        .collect::<Result<Vec<_>, _>>()
    else {
        return false;
    };
    let [seed, version, key, flags @ ..] = bytes.as_slice() else {
        return false;
    };
    let ignored = usize::from((seed & 6) >> 1);
    if seed ^ version != 2 || flags.len() != ignored + 4 + expected.len() {
        return false;
    }
    let (mut last, mut prior, mut plain) = (*key, *version, seed ^ key);
    let plain_flags = flags.iter().map(|&byte| {
        plain = byte ^ prior.wrapping_add(plain);
        prior = last;
        last = byte;
        plain
    });
    plain_flags.skip(ignored).eq((expected.len() as u32)
        .to_le_bytes()
        .into_iter()
        .chain(expected.iter().copied()))
}

#[cfg(test)]
mod tests {
    use super::{project_is_viewable, public_subs};

    #[test]
    fn public_macros_include_implicit_public_and_oneline_subs() {
        let source = "Private Sub Hidden()\r\nEnd Sub\r\nPublic Function Answer()\r\nEnd Function\r\nSub PrintReport()\r\nRem Ignore: End Sub\r\nEnd Sub\r\nPublic Static Sub Inline(): Debug.Print \"Text: End Sub\": End Sub\r\n";
        let expected = [
            (
                "PrintReport",
                "Sub PrintReport()\r\nRem Ignore: End Sub\r\nEnd Sub",
            ),
            (
                "Inline",
                "Public Static Sub Inline(): Debug.Print \"Text: End Sub\": End Sub",
            ),
        ];
        assert_eq!(public_subs(source), expected);
        assert!(public_subs(&format!("Option Private Module\r\n{source}")).is_empty());
    }

    #[test]
    fn vba_source_viewer_requires_a_visible_unprotected_project() {
        // Public MS-OVBA example flags for an unrestricted, visible project.
        let project = b"CMG=\"0705D8E3D8EDDBF1DBF1DBF1DBF1\"\r\nGC=\"1517CAF1D6F9D7F9D706\"\r\n";
        assert!(project_is_viewable(project));
        let mut locked = project.to_vec();
        // Change the final protection flag byte and ensure the viewer refuses it.
        locked[32] = b'0';
        assert!(!project_is_viewable(&locked));
        assert!(!project_is_viewable(b"Document=Sheet1/&H00000000\r\n"));
    }
}
