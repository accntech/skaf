use std::ffi::OsStr;
use std::io;
use std::mem::{offset_of, size_of, size_of_val};
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::ptr;

use cap_std::fs::{Dir, MetadataExt, OpenOptions, OpenOptionsExt};
use windows_sys::Wdk::Storage::FileSystem::{
    FILE_RENAME_INFORMATION, FileRenameInformation, NtSetInformationFile,
};
use windows_sys::Win32::Foundation::RtlNtStatusToDosError;
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
    FILE_SHARE_READ, FILE_SHARE_WRITE,
};
use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;

const MAX_NAME_UNITS: usize = 255;

// Native FILE_RENAME_INFORMATION with room for the name and the trailing
// padding in the original structure. Its first field is the flags union.
#[repr(C)]
struct RenameInformation {
    flags: u32,
    root_directory: *mut std::ffi::c_void,
    file_name_length: u32,
    file_name: [u16; MAX_NAME_UNITS + 2],
}

const _: () = {
    assert!(offset_of!(RenameInformation, flags) == offset_of!(FILE_RENAME_INFORMATION, Anonymous));
    assert!(
        offset_of!(RenameInformation, root_directory)
            == offset_of!(FILE_RENAME_INFORMATION, RootDirectory)
    );
    assert!(
        offset_of!(RenameInformation, file_name_length)
            == offset_of!(FILE_RENAME_INFORMATION, FileNameLength)
    );
    assert!(
        offset_of!(RenameInformation, file_name) == offset_of!(FILE_RENAME_INFORMATION, FileName)
    );
    assert!(
        size_of::<RenameInformation>()
            >= size_of::<FILE_RENAME_INFORMATION>() + MAX_NAME_UNITS * size_of::<u16>()
    );
};

pub(crate) fn rename_without_replacement(
    directory: &Dir,
    leaf: &OsStr,
    name: &str,
) -> io::Result<()> {
    let name = encode_destination(name)?;
    if Path::new(leaf).file_name() != Some(leaf) || leaf.as_encoded_bytes().contains(&b':') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a single source file name without a stream",
        ));
    }
    let mut options = OpenOptions::new();
    options
        .access_mode(DELETE | FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE);
    let file = directory.open_with(leaf, &options)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "doc_rename needs a regular file",
        ));
    }

    let name_bytes = size_of_val(name.as_slice());
    let length = u32::try_from(size_of::<FILE_RENAME_INFORMATION>() + name_bytes)
        .map_err(io::Error::other)?;
    let mut information = RenameInformation {
        flags: 0,
        // The native API resolves a single name with a null root in the
        // source file's directory.
        root_directory: ptr::null_mut(),
        file_name_length: u32::try_from(name_bytes).map_err(io::Error::other)?,
        file_name: [0; MAX_NAME_UNITS + 2],
    };
    information.file_name[..name.len()].copy_from_slice(&name);
    let mut result = IO_STATUS_BLOCK::default();

    // SAFETY: cap-std opens the source synchronously and without sharing
    // deletion. The source and directory handles stay live throughout the
    // call. Both buffers have the required layout, alignment, and length.
    // The status conversion accepts any NTSTATUS.
    #[expect(unsafe_code, reason = "invoke the Windows handle-based rename API")]
    let error = unsafe {
        let status = NtSetInformationFile(
            file.as_raw_handle(),
            &mut result,
            (&raw mut information).cast(),
            length,
            FileRenameInformation,
        );
        (status < 0).then(|| RtlNtStatusToDosError(status) as i32)
    };
    match error {
        Some(code) => Err(io::Error::from_raw_os_error(code)),
        None => Ok(()),
    }
}

fn encode_destination(name: &str) -> io::Result<Vec<u16>> {
    let invalid_name = || io::Error::new(io::ErrorKind::InvalidInput, "invalid Windows file name");
    if matches!(name, "" | "." | "..")
        || name.ends_with([' ', '.'])
        || name.contains(|ch| {
            ch <= '\u{1f}' || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
        })
    {
        return Err(invalid_name());
    }

    let prefix = name.split_once('.').map_or(name, |(prefix, _)| prefix);
    let prefix = prefix.trim_end().to_ascii_uppercase();
    if matches!(
        prefix.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || prefix
        .strip_prefix("COM")
        .or_else(|| prefix.strip_prefix("LPT"))
        .is_some_and(|number| {
            matches!(
                number,
                "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    {
        return Err(invalid_name());
    }

    let units = name
        .encode_utf16()
        .take(MAX_NAME_UNITS + 1)
        .collect::<Vec<_>>();
    if units.len() > MAX_NAME_UNITS {
        return Err(invalid_name());
    }
    Ok(units)
}
