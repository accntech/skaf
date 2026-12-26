//! Build an OpenPrinting `lp` request and pass the PDF through standard input.
//! Platform choices belong here so argv tests do not start a spooler.

use super::{Duplex, Job, Scaling};

const MACOS_TRAY: &str = "AP_D_InputSlot";

pub(super) fn args(job: &Job) -> Vec<String> {
    args_for(job, cfg!(target_os = "macos"))
}

fn args_for(job: &Job, apple: bool) -> Vec<String> {
    let mut arguments = Vec::new();
    let mut argument = |flag: &str, value: String| {
        arguments.push(flag.into());
        arguments.push(value);
    };
    if let Some(printer) = &job.printer {
        argument("-d", printer.clone());
    }
    let title = if job.title.trim().is_empty() { "User" } else { &job.title };
    argument("-n", job.copies.clamp(1, 999).to_string());
    argument("-t", title.into());

    let mut option = |value: String| argument("-o", value);
    option(format!("collate={}", job.collate));
    if let Some(edge) = job.duplex {
        let sides = match edge {
            Duplex::Off => "one-sided",
            Duplex::LongEdge => "two-sided-long-edge",
            Duplex::ShortEdge => "two-sided-short-edge",
        };
        option(format!("sides={sides}"));
    }
    if job.grayscale {
        option("print-color-mode=monochrome".into());
    }
    // IPP print-scaling is independent of the legacy fit-to-page option.
    for setting in match job.scaling {
        Scaling::Exact => &["fit-to-page=false", "print-scaling=none"][..],
        Scaling::ShrinkToFit => &["print-scaling=auto-fit"][..],
    } {
        option((*setting).into());
    }

    let mut has_tray = false;
    for (key, value) in &job.options {
        if keyword(key) && keyword(value) && !managed_option(key, job.grayscale) {
            has_tray |= key.eq_ignore_ascii_case("InputSlot") || key.eq_ignore_ascii_case(MACOS_TRAY);
            option(format!("{key}={value}"));
        }
    }
    if apple && !has_tray {
        option(format!("{MACOS_TRAY}="));
    }
    arguments
}

/// Driver keywords whose values are controlled by Skaf's print dialog.
pub const HANDLED_OPTIONS: &[&str] =
    &["PageSize", "PageRegion", "Duplex", "Collate", "ImageableArea", "PaperDimension", "fit-to-page", "print-scaling"];

fn managed_option(name: &str, grayscale: bool) -> bool {
    (grayscale && name.eq_ignore_ascii_case("print-color-mode")) || HANDLED_OPTIONS.iter().any(|key| name.eq_ignore_ascii_case(key))
}

fn keyword(value: &str) -> bool {
    (1..=64).contains(&value.len()) && value.bytes().all(|byte| byte.is_ascii_graphic() && !b"/:=\"".contains(&byte))
}

#[cfg(all(unix, not(target_arch = "wasm32")))]
pub(super) use native::submit;

#[cfg(all(unix, not(target_arch = "wasm32")))]
mod native {
    use super::{Job, args};
    use std::{
        fmt,
        io::{self, Read, Write},
        os::unix::process::ExitStatusExt,
        process::{Child, Command, ExitStatus, Stdio},
        thread,
    };

    const CAPTURE_BYTES: usize = 64 * 1024;
    // CUPS destination names and their numeric job IDs fit in one such line.
    const RECEIPT_LINE_BYTES: usize = 1024;

    pub(crate) fn submit(pdf: &[u8], job: &Job) -> Result<String, Failure> {
        send(Command::new("lp"), pdf, job)
    }

    struct Reap(Child);

    impl Drop for Reap {
        fn drop(&mut self) {
            // try_wait does not signal a reused PID after a successful wait.
            if !matches!(self.0.try_wait(), Ok(Some(_))) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
    }

    #[derive(Debug)]
    pub(crate) struct Failure {
        detail: String,
        status: Option<ExitStatus>,
        accepted_job: Option<String>,
        maybe_sent: bool,
    }

    impl Failure {
        fn before_send(detail: String) -> Self {
            Self { detail, status: None, accepted_job: None, maybe_sent: false }
        }

        fn indeterminate(detail: String, status: Option<ExitStatus>, accepted_job: Option<String>) -> Self {
            Self { detail, status, accepted_job, maybe_sent: true }
        }
    }

    impl fmt::Display for Failure {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str(&self.detail)?;
            if let Some(job) = &self.accepted_job {
                write!(formatter, " (queue job {job})")?;
            }
            if let Some(status) = self.status {
                if let Some(signal) = status.signal() {
                    write!(formatter, " (process signal {signal})")?;
                } else if let Some(code) = status.code() {
                    write!(formatter, " (process exit {code})")?;
                }
            }
            if self.maybe_sent {
                formatter.write_str(". The final outcome is unknown. Check the printer's queue before printing again.")?;
            }
            Ok(())
        }
    }

    impl std::error::Error for Failure {}

    pub(super) fn send(mut program: Command, pdf: &[u8], job: &Job) -> Result<String, Failure> {
        let process = program
            .args(args(job))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|err| Failure::before_send(format!("the print spooler is not available: {err}")))?;

        thread::scope(move |scope| {
            // This guard is local to the closure. On an early return, it stops
            // CUPS before the scope joins any already-spawned pipe reader.
            let mut process = Reap(process);
            let mut stdin = process.0.stdin.take().ok_or_else(|| setup_error("stdin"))?;
            let stdout = process.0.stdout.take().ok_or_else(|| setup_error("stdout"))?;
            let stderr = process.0.stderr.take().ok_or_else(|| setup_error("stderr"))?;

            let output =
                thread::Builder::new().name("CUPS receipt".into()).spawn_scoped(scope, move || drain(stdout, true)).map_err(setup_thread_error)?;
            let diagnostics = thread::Builder::new()
                .name("CUPS diagnostics".into())
                .spawn_scoped(scope, move || drain(stderr, false))
                .map_err(setup_thread_error)?;

            let delivered = stdin.write_all(pdf);
            drop(stdin);
            let status =
                process.0.wait().map_err(|err| Failure::indeterminate(format!("could not retrieve the print spooler result: {err}"), None, None))?;
            let output = collect(output, status, None)?;
            let receipt = output.receipt;
            let diagnostics = collect(diagnostics, status, receipt.clone())?;
            if !status.success() {
                let report = String::from_utf8_lossy(&diagnostics.prefix);
                let report = report.trim();
                let detail = if report.is_empty() { "the print command failed" } else { report };
                return Err(Failure::indeterminate(detail.to_owned(), Some(status), receipt));
            }
            if let Err(err) = delivered {
                return Err(Failure::indeterminate(format!("the print job could not be sent to the spooler: {err}"), Some(status), receipt));
            }
            if output.truncated
                && let Some(receipt) = receipt
            {
                return Ok(format!("request id is {receipt}"));
            }
            let report = String::from_utf8_lossy(&output.prefix);
            let trimmed = report.trim();
            Ok(trimmed.strip_suffix("(0 file(s))").map_or(trimmed, str::trim_end).to_owned())
        })
    }

    fn setup_error(pipe: &str) -> Failure {
        Failure::indeterminate(format!("could not connect to the print spooler's {pipe}"), None, None)
    }

    fn setup_thread_error(err: io::Error) -> Failure {
        Failure::indeterminate(format!("the print job could not be sent to the spooler: {err}"), None, None)
    }

    fn collect(reader: thread::ScopedJoinHandle<'_, io::Result<Capture>>, status: ExitStatus, job: Option<String>) -> Result<Capture, Failure> {
        let detail = match reader.join() {
            Ok(Ok(bytes)) => return Ok(bytes),
            Ok(Err(err)) => format!("could not retrieve the print spooler result: {err}"),
            Err(_) => "could not retrieve the print spooler result".to_owned(),
        };
        Err(Failure::indeterminate(detail, Some(status), job))
    }

    struct Capture {
        truncated: bool,
        prefix: Vec<u8>,
        receipt: Option<String>,
    }

    fn drain(mut pipe: impl Read, scan_receipt: bool) -> io::Result<Capture> {
        let mut prefix = Vec::new();
        let mut bytes = [0u8; 8192];
        let mut line = ReceiptLine::default();
        let mut truncated = false;
        loop {
            let size = match pipe.read(&mut bytes) {
                Ok(0) => break,
                Ok(size) => size,
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) => return Err(err),
            };
            let chunk = &bytes[..size];
            let keep = size.min(CAPTURE_BYTES - prefix.len());
            truncated |= keep < size;
            let needed = prefix.len() + keep;
            if needed > prefix.capacity() {
                let growth = prefix.capacity().saturating_mul(2).max(needed).min(CAPTURE_BYTES);
                prefix.try_reserve_exact(growth - prefix.len()).map_err(io::Error::other)?;
            }
            prefix.extend_from_slice(&chunk[..keep]);
            if scan_receipt && line.job.is_none() {
                line.feed(chunk);
            }
        }
        if scan_receipt {
            line.close_line();
        }
        Ok(Capture { truncated, prefix, receipt: line.job })
    }

    struct ReceiptLine {
        text: [u8; RECEIPT_LINE_BYTES],
        len: usize,
        over_limit: bool,
        job: Option<String>,
    }

    impl Default for ReceiptLine {
        fn default() -> Self {
            Self { text: [0; RECEIPT_LINE_BYTES], len: 0, over_limit: false, job: None }
        }
    }

    impl ReceiptLine {
        fn feed(&mut self, data: &[u8]) {
            for piece in data.split_inclusive(|&byte| byte == b'\n') {
                let content = piece.strip_suffix(b"\n");
                let bytes = content.unwrap_or(piece);
                if self.len + bytes.len() > RECEIPT_LINE_BYTES {
                    self.over_limit = true;
                }
                if !self.over_limit {
                    self.text[self.len..][..bytes.len()].copy_from_slice(bytes);
                    self.len += bytes.len();
                }
                if content.is_some() {
                    self.close_line();
                    if self.job.is_some() {
                        return;
                    }
                }
            }
        }

        fn close_line(&mut self) {
            if self.job.is_none() && !self.over_limit {
                let name = String::from_utf8_lossy(&self.text[..self.len]);
                self.job = recognized_id(name.trim()).map(str::to_owned);
            }
            self.len = 0;
            self.over_limit = false;
        }
    }

    fn recognized_id(line: &str) -> Option<&str> {
        let id = line.strip_prefix("request id is ")?.split_whitespace().next()?;
        let (queue, sequence) = id.rsplit_once('-')?;
        (!queue.is_empty() && sequence.bytes().all(|byte| byte.is_ascii_digit()) && sequence.parse::<u32>().is_ok_and(|id| id > 0)).then_some(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_keep_argv_order_and_pass_only_valid_driver_keywords() {
        let job = Job {
            printer: Some("Office/Manual".into()),
            copies: 1500,
            title: "  Résumé v2  ".into(),
            collate: false,
            duplex: Some(Duplex::ShortEdge),
            grayscale: true,
            scaling: Scaling::Exact,
            options: [
                ("media", "Letter"),
                ("print-color-mode", "color"),
                ("PRINT-SCALING", "auto"),
                ("PageSize", "A4"),
                ("Bad Key", "A"),
                ("Smooth", "\"yes\""),
                ("OutputBin", "middle"),
            ]
            .into_iter()
            .map(|(key, value)| (key.into(), value.into()))
            .collect(),
            ..Job::default()
        };
        assert_eq!(
            args_for(&job, true),
            [
                "-d",
                "Office/Manual",
                "-n",
                "999",
                "-t",
                "  Résumé v2  ",
                "-o",
                "collate=false",
                "-o",
                "sides=two-sided-short-edge",
                "-o",
                "print-color-mode=monochrome",
                "-o",
                "fit-to-page=false",
                "-o",
                "print-scaling=none",
                "-o",
                "media=Letter",
                "-o",
                "OutputBin=middle",
                "-o",
                "AP_D_InputSlot=",
            ]
        );
    }

    #[test]
    fn defaults_and_explicit_trays_follow_platform_behavior() {
        let mut job = Job {
            copies: 0,
            title: "\t ".into(),
            scaling: Scaling::ShrinkToFit,
            duplex: Some(Duplex::Off),
            options: vec![("print-color-mode".into(), "color".into())],
            ..Job::default()
        };
        assert_eq!(
            args_for(&job, false),
            ["-n", "1", "-t", "User", "-o", "collate=true", "-o", "sides=one-sided", "-o", "print-scaling=auto-fit", "-o", "print-color-mode=color",]
        );
        job.duplex = Some(Duplex::LongEdge);
        job.options.push(("inputslot".into(), "Tray2".into()));
        let apple = args_for(&job, true);
        assert!(apple.contains(&"sides=two-sided-long-edge".into()));
        assert_eq!(apple.last().map(String::as_str), Some("inputslot=Tray2"));
        assert!(args_for(&Job::default(), cfg!(target_os = "macos")) == args(&Job::default()));
    }

    #[cfg(all(unix, not(target_arch = "wasm32")))]
    mod processes {
        use super::*;
        use std::process::Command;

        fn mock(script: &str) -> Command {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", script, "mock-lp"]);
            command
        }

        #[test]
        fn stdin_delivers_pdf_and_trims_cups_acknowledgement() {
            let command = mock(
                r#"
                test "$*" = "-d Office/Local -n 1 -t User -o collate=true -o fit-to-page=false -o print-scaling=none$PLATFORM_TRAY" || exit 41
                test "$(cat)" = "%PDF-1.7 payload" || exit 42
                printf '  request id is Office-28 (0 file(s))\n'
            "#,
            );
            let mut command = command;
            command.env("PLATFORM_TRAY", if cfg!(target_os = "macos") { " -o AP_D_InputSlot=" } else { "" });
            let job = Job { printer: Some("Office/Local".into()), ..Job::default() };
            let message = native::send(command, b"%PDF-1.7 payload", &job).unwrap();
            assert_eq!(message, "request id is Office-28");
        }

        #[test]
        fn output_larger_than_pipe_buffer_drains_before_pdf_is_consumed() {
            let command = mock(
                r#"
                head -c 1048576 /dev/zero
                printf '\nrequest id is Large-9 (0 file(s))\n'
                head -c 1048576 /dev/zero >&2
                test "$(wc -c | tr -d ' ')" = "2097152"
            "#,
            );
            let pdf = vec![0x7a; 2 * 1024 * 1024];
            let message = native::send(command, &pdf, &Job::default()).unwrap();
            assert_eq!(message, "request id is Large-9");
        }

        #[test]
        fn nonzero_exit_preserves_stderr_and_detected_queue_id() {
            let command = mock(
                r#"
                cat >/dev/null
                printf 'request id is Office-6\n'
                printf '  backend busy\n' >&2
                exit 19
            "#,
            );
            let error = native::send(command, b"PDF", &Job::default()).unwrap_err();
            assert_eq!(
                error.to_string(),
                concat!(
                    "backend busy (queue job Office-6) (process exit 19). ",
                    "The final outcome is unknown. Check the printer's queue before printing again.",
                )
            );
        }

        #[test]
        fn short_write_keeps_receipt_and_does_not_retry() {
            let command = mock(
                r#"
                printf 'request id is Office-7\n'
                exit 0
            "#,
            );
            let pdf = vec![0; 1024 * 1024];
            let error = native::send(command, &pdf, &Job::default()).unwrap_err();
            let detail = error.to_string();
            assert!(detail.starts_with("the print job could not be sent to the spooler:"), "{detail}");
            assert!(detail.contains("(queue job Office-7) (process exit 0)"), "{detail}");
        }

        #[test]
        fn cannot_start_spooler_errors_before_submission() {
            let command = Command::new("/not-a-real-cups-probe/mock-lp");
            let error = native::send(command, b"PDF", &Job::default()).unwrap_err();
            assert!(error.to_string().starts_with("the print spooler is not available: "));
            assert!(!error.to_string().contains("final outcome is unknown"));
        }
    }
}
