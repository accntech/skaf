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

pub(super) fn module_source(bytes: &[u8], module: &str) -> Result<Option<String>, Error> {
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
    use super::project_is_viewable;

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
