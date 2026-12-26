//! Startup policy for returning temporary document and rendering memory to Linux.
//! glibc reads this setting before Rust's entry point. Only the replacement
//! process receives it, leaving the running process environment untouched.

pub const TRIM_THRESHOLD_VAR: &str = "MALLOC_TRIM_THRESHOLD_";
pub const TRIM_THRESHOLD: &str = "131072";

/// Preserve explicit allocator choices, including switches with empty values.
pub fn needs_restart(read: impl Fn(&str) -> Option<std::ffi::OsString>) -> bool {
    for key in [TRIM_THRESHOLD_VAR, "MALLOC_ARENA_MAX", "MALLOC_MMAP_MAX_", "MALLOC_TOP_PAD_", "MALLOC_MMAP_THRESHOLD_"] {
        if read(key).is_some() {
            return false;
        }
    }
    let Some(options) = read("GLIBC_TUNABLES") else { return true };
    let marker = b"glibc.malloc.";
    !options.as_encoded_bytes().windows(marker.len()).any(|part| part == marker)
}

/// Call before any initialization that must run exactly once.
pub fn apply() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        use std::os::unix::process::CommandExt;
        if needs_restart(|name| std::env::var_os(name)) {
            let mut original = std::env::args_os();
            // Refer to the running image directly even if an updater has
            // replaced or renamed the path used to launch it.
            let mut next = std::process::Command::new("/proc/self/exe");
            next.env(TRIM_THRESHOLD_VAR, TRIM_THRESHOLD);
            if let Some(label) = original.next() {
                next.arg0(label);
            }
            let failure = next.args(original).exec();
            let _ = std::io::Write::write_fmt(&mut std::io::stderr(), format_args!("Skaf Docs could not apply allocator settings ({failure})\n"));
        }
    }
}

#[test]
fn allocator_overrides_survive_startup() {
    use std::ffi::OsString;
    assert!(needs_restart(|_| None));
    assert!(needs_restart(|k| (k == "GLIBC_TUNABLES").then(|| OsString::from("glibc.cpu.hwcaps=-AVX2"))));
    for (key, value) in [
        ("GLIBC_TUNABLES", "glibc.cpu.hwcaps=-AVX2:glibc.malloc.trim_threshold=0"),
        ("MALLOC_TOP_PAD_", "0"),
        ("MALLOC_MMAP_THRESHOLD_", "1048576"),
        ("MALLOC_MMAP_MAX_", "0"),
        ("MALLOC_ARENA_MAX", "2"),
        (TRIM_THRESHOLD_VAR, ""),
        (TRIM_THRESHOLD_VAR, TRIM_THRESHOLD),
    ] {
        assert!(!needs_restart(|k| (k == key).then(|| OsString::from(value))), "{key}");
    }
}
