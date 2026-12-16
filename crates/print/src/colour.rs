//! ICC profile discovery and conversion for application-managed printing.

pub use craft_cms::Intent;
use craft_cms::{Builtin, ColorSpace, Profile, TransformOptions};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
};

pub const MAX_PROFILE_BYTES: u64 = 32 << 20;
const MAX_LISTED: usize = 2_000;

#[derive(Clone, Debug, PartialEq)]
pub struct PrinterProfile {
    parsed: Arc<Profile>,
    description: String,
}

fn size_error() -> String {
    format!("larger than an ICC profile can be here ({} MB)", MAX_PROFILE_BYTES >> 20)
}

fn read_limited(input: impl Read, limit: u64) -> Result<Vec<u8>, String> {
    let mut clipped = input.take(limit);
    let mut bytes = Vec::new();
    clipped.read_to_end(&mut bytes).map_err(|error| error.to_string())?;
    let mut input = clipped.into_inner();
    let mut extra = [0];
    if input.read(&mut extra).map_err(|error| error.to_string())? != 0 {
        return Err(size_error());
    }
    Ok(bytes)
}

impl PrinterProfile {
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() as u64 > MAX_PROFILE_BYTES {
            return Err(size_error());
        }
        let parsed = Profile::parse(bytes).map_err(|error| format!("not a usable ICC profile: {error}"))?;
        match parsed.color_space {
            ColorSpace::Rgb | ColorSpace::Gray => {}
            other => return Err(format!("a {other:?} profile can't be printed into: choose an RGB or grey printer profile")),
        }
        if !parsed.can_be_destination() {
            return Err("the profile only describes a source: it has no table to convert colours into it".into());
        }
        let description = parsed.description.trim().to_owned();
        Ok(Self { parsed: Arc::new(parsed), description })
    }

    pub fn read(path: &Path) -> Result<Self, String> {
        let read = || {
            let metadata = path.metadata().map_err(|error| error.to_string())?;
            if !metadata.is_file() {
                return Err("not a regular file".into());
            }
            if metadata.len() > MAX_PROFILE_BYTES {
                return Err(size_error());
            }
            let file = fs::File::open(path).map_err(|error| error.to_string())?;
            let opened = file.metadata().map_err(|error| error.to_string())?;
            if !opened.is_file() {
                return Err("not a regular file".into());
            }
            Self::from_bytes(&read_limited(file, MAX_PROFILE_BYTES)?)
        };
        read().map_err(|error| format!("{}: {error}", path.display()))
    }

    pub fn name(&self) -> &str {
        &self.description
    }

    pub fn bytes(&self) -> Arc<Vec<u8>> {
        self.parsed.to_bytes()
    }

    pub fn is_gray(&self) -> bool {
        self.parsed.color_space == ColorSpace::Gray
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ManagedColour {
    pub profile: PrinterProfile,
    pub intent: Intent,
    pub black_point: bool,
}

impl ManagedColour {
    pub fn convert(&self, rgba: &mut [u8]) -> Result<(), String> {
        if !rgba.len().is_multiple_of(4) {
            return Err("can't convert into the printer profile: expected whole RGBA pixels".into());
        }
        let message = |error| format!("can't convert into the printer profile: {error}");
        let transform = craft_cms::cached(
            Builtin::Srgb.profile(),
            &self.profile.parsed,
            TransformOptions { intent: self.intent, bpc: self.black_point, ..TransformOptions::default() },
        )
        .map_err(message)?;

        // Reuse a small tile buffer for the whole page. The backing RGBA alpha
        // stays untouched when the destination has one channel.
        const TILE_BYTES: usize = 16 * 1024;
        let mut input = Vec::with_capacity(rgba.len().min(TILE_BYTES));
        let mut grey = Vec::with_capacity(if self.profile.is_gray() { input.capacity() / 4 } else { 0 });
        for tile in rgba.chunks_mut(TILE_BYTES) {
            input.clear();
            input.extend_from_slice(tile);
            if self.profile.is_gray() {
                grey.resize(tile.len() / 4, 0);
                transform.convert_u8(&input, 4, &mut grey, 1, false).map_err(message)?;
                for (pixel, &sample) in tile.as_chunks_mut::<4>().0.iter_mut().zip(&grey) {
                    pixel[..3].fill(sample);
                }
            } else {
                transform.convert_u8(&input, 4, tile, 4, true).map_err(message)?;
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct InstalledProfile {
    pub path: PathBuf,
    pub name: String,
    pub gray: bool,
}

pub fn profile_folders() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let (base, suffix): (&[&str], &[&str]) = if cfg!(windows) {
        (&[], &[])
    } else if cfg!(target_os = "macos") {
        (&["/System/Library/ColorSync/Profiles", "/Library/ColorSync/Profiles"], &["Library/ColorSync/Profiles"])
    } else {
        (&["/usr/share/color/icc", "/usr/local/share/color/icc"], &[".local/share/color/icc", ".color/icc"])
    };
    let mut candidates: Vec<PathBuf> = base.iter().map(PathBuf::from).collect();
    if let Some(home) = home {
        candidates.extend(suffix.iter().map(|subfolder| home.join(subfolder)));
    }
    if cfg!(windows) {
        let system = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
        candidates.push(system.join("System32/spool/drivers/color"));
    }
    candidates.into_iter().filter(|path| path.is_dir()).collect()
}

pub fn installed_profiles() -> Vec<InstalledProfile> {
    installed_profiles_in(&profile_folders())
}

pub fn installed_profiles_in(folders: &[PathBuf]) -> Vec<InstalledProfile> {
    installed_profiles_where(folders, &|_| true)
}

pub fn installed_profiles_where(folders: &[PathBuf], allowed: &dyn Fn(&Path) -> bool) -> Vec<InstalledProfile> {
    let mut results = Vec::new();
    let mut remaining = MAX_LISTED;
    let mut folders: Vec<_> = folders.iter().rev().map(|folder| (folder.clone(), true)).collect();
    while let Some((folder, include_subfolders)) = folders.pop() {
        let Ok(entries) = fs::read_dir(folder) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                if include_subfolders {
                    folders.push((path, false));
                }
                continue;
            }
            let Some(ext) = path.extension().and_then(|ext| ext.to_str()) else { continue };
            if !(ext.eq_ignore_ascii_case("icc") || ext.eq_ignore_ascii_case("icm")) || !allowed(&path) {
                continue;
            }
            if remaining == 0 {
                break;
            }
            remaining -= 1;
            let Ok(profile) = PrinterProfile::read(&path) else { continue };
            let name = if profile.name().is_empty() { entry.file_name().to_string_lossy().into_owned() } else { profile.name().to_owned() };
            results.push(InstalledProfile { name, path, gray: profile.is_gray() });
        }
        if remaining == 0 {
            break;
        }
    }
    results.sort_by_cached_key(|entry| (entry.name.to_lowercase(), entry.path.clone()));
    results
}

pub fn find_installed<'a>(profiles: &'a [InstalledProfile], name: &str) -> Option<&'a InstalledProfile> {
    let requested = name.trim();
    let exact = |text: &str| text.eq_ignore_ascii_case(requested);
    profiles.iter().find(|profile| exact(&profile.name)).or_else(|| {
        profiles.iter().find(|profile| {
            [profile.path.file_name(), profile.path.file_stem()].into_iter().flatten().any(|candidate| exact(&candidate.to_string_lossy()))
        })
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    use craft_cms::Curve;

    /// A source longer than the limit is refused after reading one byte past it, not read whole.
    #[test]
    fn a_profile_read_stops_one_byte_past_the_limit() {
        let source = [7u8; 100];
        assert_eq!(read_limited(&source[..], 100).map(|b| b.len()), Ok(100));
        let mut rest = &source[..];
        assert!(read_limited(&mut rest, 10).is_err());
        assert_eq!(rest.len(), 89, "read the limit and one byte more");
    }

    /// A FIFO named like a profile is neither listed nor opened: opening it for reading would wait
    /// for a writer that never comes.
    #[cfg(unix)]
    #[test]
    fn a_fifo_named_like_a_profile_is_skipped() {
        let dir = std::env::temp_dir().join(format!("baya-pdf-print-fifo-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let fifo = dir.join("printer.icc");
        let _ = std::fs::remove_file(&fifo);
        let made = std::process::Command::new("mkfifo").arg(&fifo).status().is_ok_and(|s| s.success());
        if !made {
            eprintln!("mkfifo is unavailable; skipped");
            return;
        }
        // On a thread, so that a read which blocks fails the test instead of hanging it.
        let (tx, rx) = std::sync::mpsc::channel();
        let (folders, path) = (vec![dir.clone()], fifo.clone());
        std::thread::spawn(move || {
            let _ = tx.send((installed_profiles_in(&folders).len(), PrinterProfile::read(&path).err()));
        });
        let outcome = rx.recv_timeout(std::time::Duration::from_secs(10));
        let _ = std::fs::remove_dir_all(&dir);
        let (listed, refused) = outcome.expect("reading the FIFO blocked");
        assert_eq!(listed, 0, "the listing skipped the FIFO");
        assert!(refused.is_some_and(|e| e.contains("not a regular file")), "the FIFO was refused before it was opened");
    }

    /// A grey printer profile whose darkest black is a light charcoal (8% luminance, L* 34):
    /// what a matte paper or a worn toner gives. Synthetic, from the built-in sGray.
    fn lifted_black_grey() -> Vec<u8> {
        let mut p = Builtin::SGray.profile().clone();
        p.gray_trc = Some(Curve::Table((0..=255).map(|i| 0.08 + 0.92 * (i as f32 / 255.0)).collect()));
        p.black_point = None;
        p.description = "Lifted black grey".into();
        p.with_encoded_bytes().to_bytes().to_vec()
    }

    fn convert(profile: &[u8], bpc: bool, rgba: &[u8]) -> Vec<u8> {
        let colour = ManagedColour { profile: PrinterProfile::from_bytes(profile).unwrap(), intent: Intent::RelativeColorimetric, black_point: bpc };
        let mut out = rgba.to_vec();
        colour.convert(&mut out).unwrap();
        out
    }

    /// Dark sRGB greys below the printer's black: without compensation they all clip to its
    /// black; with it they stay apart and in order (test the shadows, not only mid grey).
    #[test]
    fn black_point_compensation_keeps_dark_shadows_apart() {
        let profile = lifted_black_grey();
        let darks = [20u8, 40, 60].iter().flat_map(|&v| [v, v, v, 255]).collect::<Vec<u8>>();
        let clipped = convert(&profile, false, &darks);
        assert_eq!((clipped[0], clipped[4], clipped[8]), (0, 0, 0), "{clipped:?}");
        let kept = convert(&profile, true, &darks);
        assert!(kept[0] < kept[4] && kept[4] < kept[8], "{kept:?}");
        assert!(kept.as_chunks::<4>().0.iter().all(|&[r, g, b, a]| r == g && g == b && a == 255), "grey written to R, G and B: {kept:?}");
    }

    /// An RGB printer profile changes the values (sRGB's green is not the profile's green) and
    /// keeps alpha.
    #[test]
    fn rgb_profiles_convert_the_values_and_keep_alpha() {
        let wide = Builtin::AdobeRgbCompat.profile().to_bytes().to_vec();
        let out = convert(&wide, true, &[0, 255, 0, 128, 255, 255, 255, 255]);
        assert!(out[0] > 100 && out[1] > 240 && out[2] > 20, "sRGB green inside a wider gamut: {out:?}");
        assert_eq!(out[3], 128);
        assert!(out[4..7].iter().all(|&v| v >= 254), "white stays white: {out:?}");
        let same = convert(&Builtin::Srgb.profile().to_bytes(), true, &[10, 120, 230, 255]);
        assert!(same.iter().zip([10u8, 120, 230, 255]).all(|(a, b)| a.abs_diff(b) <= 1), "sRGB into sRGB: {same:?}");
    }

    #[test]
    fn cmyk_and_other_bytes_are_refused() {
        let cmyk = Builtin::CoatedCmyk.profile().to_bytes();
        assert!(PrinterProfile::from_bytes(&cmyk).is_err_and(|e| e.contains("RGB or grey")));
        assert!(PrinterProfile::from_bytes(b"not a profile").is_err());
        assert!(PrinterProfile::from_bytes(&[]).is_err());
    }

    /// The listing finds RGB and grey profiles one folder deep, by description, and skips CMYK
    /// profiles, other files and broken ones; a name finds one by description or file name.
    #[test]
    fn installed_profiles_are_rgb_and_grey_ones() {
        let dir = std::env::temp_dir().join(format!("baya-pdf-print-profiles-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("vendor").join("deeper")).unwrap();
        std::fs::write(dir.join("office.ICC"), Builtin::Srgb.profile().to_bytes().as_slice()).unwrap();
        std::fs::write(dir.join("vendor").join("matte.icm"), lifted_black_grey()).unwrap();
        std::fs::write(dir.join("vendor").join("deeper").join("hidden.icc"), Builtin::Srgb.profile().to_bytes().as_slice()).unwrap();
        std::fs::write(dir.join("press.icc"), Builtin::CoatedCmyk.profile().to_bytes().as_slice()).unwrap();
        std::fs::write(dir.join("broken.icc"), b"acsp?").unwrap();
        std::fs::write(dir.join("notes.txt"), b"hello").unwrap();
        let found = installed_profiles_in(std::slice::from_ref(&dir));
        let names: Vec<(&str, bool)> = found.iter().map(|p| (p.name.as_str(), p.gray)).collect();
        assert_eq!(names.len(), 2, "{found:?}");
        assert!(names.contains(&("Lifted black grey", true)), "{names:?}");
        assert!(found.iter().any(|p| !p.gray && p.path.ends_with("office.ICC")), "{found:?}");
        assert!(find_installed(&found, "lifted BLACK grey").is_some_and(|p| p.gray));
        assert!(find_installed(&found, "matte").is_some_and(|p| p.gray), "by file stem");
        assert!(find_installed(&found, "office.icc").is_some_and(|p| !p.gray), "by file name");
        assert!(find_installed(&found, "press").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
