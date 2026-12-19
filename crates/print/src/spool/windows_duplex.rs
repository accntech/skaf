//! Resolve driver duplex preferences before choosing a native print ticket.

use super::{Duplex, Job};
use crate::PrintError;
use std::borrow::Cow;

fn resolve<'a>(requested: &'a Job, driver: impl FnOnce(Option<&str>) -> Result<(String, Option<Duplex>), PrintError>) -> Cow<'a, Job> {
    if requested.duplex.is_some() {
        return Cow::Borrowed(requested);
    }
    match driver(requested.printer.as_deref()) {
        Ok((printer, duplex)) => Cow::Owned(Job { printer: Some(printer), duplex, ..requested.clone() }),
        Err(error) => {
            let _ = driver_default(Err(error));
            Cow::Borrowed(requested)
        }
    }
}

fn driver_default(read: Result<Option<Duplex>, PrintError>) -> Option<Duplex> {
    read.unwrap_or_else(|error| {
        log::warn!("two-sided driver preference unavailable: {error}");
        None
    })
}

fn supported_default(value: Option<Duplex>, support: impl FnOnce() -> Option<bool>) -> Option<Duplex> {
    match value? {
        Duplex::Off => Some(Duplex::Off),
        binding => support().filter(|capable| *capable).map(|_| binding),
    }
}

fn duplex(settings: &craft_print::rgb::DevMode) -> Result<Option<Duplex>, PrintError> {
    const DUPLEX_FIELD: u32 = 0x1000;
    fn read<const N: usize>(data: &[u8], offset: usize) -> Result<[u8; N], PrintError> {
        data.get(offset..).and_then(<[u8]>::first_chunk::<N>).copied().ok_or_else(invalid_field)
    }

    let data = settings.as_bytes();
    let declared = u32::from_le_bytes(read(data, 72)?);
    if declared & DUPLEX_FIELD == 0 {
        return Ok(None);
    }
    let mode = i16::from_le_bytes(read(data, 94)?);
    let choices = [Duplex::Off, Duplex::LongEdge, Duplex::ShortEdge];
    let binding = usize::try_from(mode).ok().and_then(|mode| mode.checked_sub(1)).and_then(|index| choices.get(index)).copied();
    binding.map(Some).ok_or_else(invalid_field)
}

fn invalid_field() -> PrintError {
    PrintError::Spool("the printer driver returned an invalid two-sided default; check its printing preferences".into())
}

#[cfg(windows)]
pub(super) fn job(requested: &Job) -> Cow<'_, Job> {
    job_with(requested, craft_print::rgb::default_printer, craft_print::rgb::default_settings, craft_print::two_sided)
}

fn job_with(
    requested: &Job,
    default_printer: impl FnOnce() -> craft_print::rgb::Result<Option<String>>,
    default_settings: impl FnOnce(&str) -> craft_print::rgb::Result<craft_print::rgb::DevMode>,
    two_sided: impl FnOnce(&str) -> Option<bool>,
) -> Cow<'_, Job> {
    resolve(requested, |name| {
        let failed = |error| PrintError::Spool(format!("could not read the printer's two-sided default: {error}"));
        let destination = if let Some(name) = name {
            name.to_owned()
        } else {
            default_printer().map_err(failed)?.ok_or_else(|| PrintError::Spool("there is no default printer; choose a printer".into()))?
        };
        let preferred = match default_settings(&destination) {
            Ok(devmode) => duplex(&devmode),
            Err(error) => Err(failed(error)),
        };
        let duplex = supported_default(driver_default(preferred), || two_sided(&destination));
        Ok((destination, duplex))
    })
}
#[cfg(test)]
mod tests {
    use super::*;

    fn settings(fields: u32, value: i16) -> craft_print::rgb::DevMode {
        let mut bytes = vec![0; 220];
        bytes[68..70].copy_from_slice(&220u16.to_le_bytes());
        bytes[72..76].copy_from_slice(&fields.to_le_bytes());
        bytes[94..96].copy_from_slice(&value.to_le_bytes());
        craft_print::rgb::DevMode::from_bytes(bytes).unwrap()
    }

    #[test]
    fn printer_default_reaches_the_windows_job_for_each_binding() {
        for (value, expected) in [(1, Duplex::Off), (2, Duplex::LongEdge), (3, Duplex::ShortEdge)] {
            let original = Job {
                printer: Some("Office".into()),
                copies: 3,
                collate: false,
                grayscale: true,
                title: "report".into(),
                options: vec![("media".into(), "A4".into())],
                ..Job::default()
            };
            let resolved = resolve(&original, |selected| {
                assert_eq!(selected, Some("Office"));
                Ok(("Office".into(), duplex(&settings(0x1000, value))?))
            });
            assert_eq!(resolved.duplex, Some(expected));
            assert_eq!(resolved.printer.as_deref(), Some("Office"));
            assert_eq!(resolved.copies, 3);
            assert_eq!(resolved.collate, original.collate);
            assert_eq!(resolved.grayscale, original.grayscale);
            assert_eq!(resolved.scaling, original.scaling);
            assert_eq!(resolved.options, original.options);
            assert_eq!(resolved.title, "report");
            assert_eq!(original.duplex, None, "Printer default remains selected for the next job");
        }
    }

    #[test]
    fn explicit_choices_do_not_read_or_change_the_printer_default() {
        for choice in [Duplex::Off, Duplex::LongEdge, Duplex::ShortEdge] {
            let original = Job { duplex: Some(choice), ..Job::default() };
            let resolved = resolve(&original, |_| panic!("explicit choice must skip driver settings"));
            assert!(matches!(resolved, Cow::Borrowed(_)));
            assert_eq!(resolved.duplex, Some(choice));
        }
    }

    #[test]
    fn system_default_queue_is_resolved_once_and_pinned_to_the_job() {
        let original = Job::default();
        let resolved = job_with(
            &original,
            || Ok(Some("System default".into())),
            |name| {
                assert_eq!(name, "System default");
                Ok(settings(0x1000, 3))
            },
            |name| {
                assert_eq!(name, "System default");
                Some(true)
            },
        );
        assert_eq!(resolved.printer.as_deref(), Some("System default"));
        assert_eq!(resolved.duplex, Some(Duplex::ShortEdge));
    }

    #[test]
    fn missing_duplex_field_is_left_to_the_driver_and_invalid_values_fail() {
        assert_eq!(duplex(&settings(0, 99)).unwrap(), None);
        for value in [0, -1, 4, i16::MAX] {
            assert!(duplex(&settings(0x1000, value)).is_err());
        }
        let original = Job::default();
        let resolved = resolve(&original, |_| Ok(("Simplex".into(), None)));
        assert_eq!(resolved.duplex, None);
    }

    #[test]
    fn a_queue_lookup_failure_preserves_the_original_job() {
        let original = Job::default();
        let resolved = resolve(&original, |_| Err(PrintError::Spool("driver unavailable".into())));
        assert!(matches!(resolved, Cow::Borrowed(_)));
        assert_eq!(resolved.duplex, None);
        assert_eq!(resolved.printer, original.printer);
    }

    #[test]
    fn failed_or_invalid_settings_fall_back_and_keep_the_resolved_queue() {
        for value in [Err(PrintError::Spool("driver unavailable".into())), duplex(&settings(0x1000, 99))] {
            let original = Job { copies: 3, ..Job::default() };
            let resolved = resolve(&original, |_| Ok(("Resolved queue".into(), driver_default(value))));
            assert_eq!(resolved.duplex, None);
            assert_eq!(resolved.printer.as_deref(), Some("Resolved queue"));
            assert_eq!(resolved.copies, 3);
            assert_eq!(original.printer, None);
        }
    }

    #[test]
    fn manual_duplex_defaults_remain_unspecified_without_automatic_support() {
        for binding in [2, 3] {
            for support in [Some(false), None, Some(true)] {
                let original = Job { printer: Some("Manual duplex".into()), ..Job::default() };
                let value = duplex(&settings(0x1000, binding)).unwrap();
                let resolved = resolve(&original, |_| Ok(("Manual duplex".into(), supported_default(value, || support))));
                assert_eq!(resolved.duplex, if support == Some(true) { value } else { None });
                assert_eq!(resolved.printer.as_deref(), Some("Manual duplex"));
                assert_eq!(original.duplex, None);
            }
        }
        assert_eq!(supported_default(Some(Duplex::Off), || panic!("simplex needs no capability query")), Some(Duplex::Off));
        assert_eq!(supported_default(None, || panic!("unspecified needs no capability query")), None);
    }

    #[test]
    fn selected_windows_printer_default_is_carried_explicitly() {
        let original = Job { printer: Some("Selected".into()), ..Job::default() };
        for (support, expected) in [(Some(true), Some(Duplex::LongEdge)), (Some(false), None), (None, None)] {
            let resolved = job_with(
                &original,
                || panic!("an explicit printer must bypass the system default"),
                |name| {
                    assert_eq!(name, "Selected");
                    Ok(settings(0x1000, 2))
                },
                |name| {
                    assert_eq!(name, "Selected");
                    support
                },
            );
            assert_eq!(resolved.printer, original.printer);
            assert_eq!(resolved.duplex, expected);
        }
        assert_eq!(original.duplex, None);

        // An explicitly supplied queue also exercises the real driver. Read settings
        // only, without submitting a job or changing preferences.
        #[cfg(windows)]
        if let Some(printer) = std::env::var_os("SKAF_PRINT_TEST_PRINTER") {
            let printer = printer.into_string().unwrap();
            let original = Job { printer: Some(printer.clone()), ..Job::default() };
            let expected = supported_default(duplex(&craft_print::rgb::default_settings(&printer).unwrap()).unwrap(), || {
                super::super::printers().into_iter().find(|p| p.name == printer).and_then(|p| p.two_sided)
            });
            let resolved = job(&original);
            assert_eq!(resolved.printer.as_deref(), Some(printer.as_str()));
            assert_eq!(resolved.duplex, expected);
            eprintln!("native Windows default: {expected:?}; resolved job: {:?}", resolved.duplex);
        }
    }
}
