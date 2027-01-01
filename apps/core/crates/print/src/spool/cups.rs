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
    use crate::spool::{Running, timed_out};
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    use std::{
        fmt,
        io::{self, Read, Write},
        os::{
            fd::OwnedFd,
            unix::{net::UnixStream, process::ExitStatusExt},
        },
        process::{Command, ExitStatus},
        time::{Duration, Instant},
    };

    const SUBMISSION_TIMEOUT: Duration = Duration::from_secs(120);
    const CAPTURE_BYTES: usize = 64 * 1024;
    // CUPS destination names and their numeric job IDs fit in one such line.
    const RECEIPT_LINE_BYTES: usize = 1024;

    pub(crate) fn submit(pdf: &[u8], job: &Job) -> Result<String, Failure> {
        send(Command::new("lp"), pdf, job)
    }

    #[derive(Debug)]
    pub(crate) enum Failure {
        BeforeSend(String),
        Indeterminate { detail: String, status: Option<ExitStatus>, accepted_job: Option<String> },
    }

    impl Failure {
        fn before_send(detail: String) -> Self {
            Self::BeforeSend(detail)
        }

        fn indeterminate(detail: String, status: Option<ExitStatus>, accepted_job: Option<String>) -> Self {
            Self::Indeterminate { detail, status, accepted_job }
        }
    }

    impl fmt::Display for Failure {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            let (detail, status, accepted_job) = match self {
                Self::BeforeSend(detail) => return formatter.write_str(detail),
                Self::Indeterminate { detail, status, accepted_job } => (detail, status, accepted_job),
            };
            formatter.write_str(detail)?;
            if let Some(job) = accepted_job {
                write!(formatter, " (queue job {job})")?;
            }
            if let Some(status) = status {
                if let Some(signal) = status.signal() {
                    write!(formatter, " (process signal {signal})")?;
                } else if let Some(code) = status.code() {
                    write!(formatter, " (process exit {code})")?;
                }
            }
            formatter.write_str(". The final outcome is unknown. Check the printer's queue before printing again.")
        }
    }

    impl std::error::Error for Failure {}

    pub(super) fn send(program: Command, pdf: &[u8], job: &Job) -> Result<String, Failure> {
        send_within(program, pdf, job, SUBMISSION_TIMEOUT)
    }

    enum Delivery<'a> {
        Sending { pipe: UnixStream, remaining: &'a [u8] },
        Sent,
        Failed(io::Error),
    }

    impl Delivery<'_> {
        fn pipe(&self) -> Option<&UnixStream> {
            match self {
                Self::Sending { pipe, .. } => Some(pipe),
                Self::Sent | Self::Failed(_) => None,
            }
        }

        fn advance(&mut self) -> bool {
            let Self::Sending { pipe, remaining } = self else { return false };
            match pipe.write(remaining) {
                Ok(n) if n == remaining.len() => *self = Self::Sent,
                Ok(0) => *self = Self::Failed(io::Error::from(io::ErrorKind::WriteZero)),
                Ok(n) => {
                    *remaining = &remaining[n..];
                    return true;
                }
                Err(err) if retry_pipe(&err) => {}
                Err(err) => *self = Self::Failed(err),
            }
            false
        }
    }

    enum SubmissionProcess {
        Running,
        Exited(ExitStatus),
    }

    impl SubmissionProcess {
        fn status(&self) -> Option<ExitStatus> {
            match self {
                Self::Running => None,
                Self::Exited(status) => Some(*status),
            }
        }
    }

    pub(super) fn send_within(mut program: Command, pdf: &[u8], job: &Job, limit: Duration) -> Result<String, Failure> {
        let unavailable = |error| Failure::before_send(format!("the print spooler is not available: {error}"));
        let (stdin, child_input) = socket().map_err(unavailable)?;
        let (stdout, child_output) = socket().map_err(unavailable)?;
        let (stderr, child_diagnostics) = socket().map_err(unavailable)?;
        let mut process =
            Running(program.args(args(job)).stdin(child_input).stdout(child_output).stderr(child_diagnostics).spawn().map_err(unavailable)?);
        // Keep only the parent ends so the streams see EOF when the child closes them.
        drop(program);

        let start = Instant::now();
        let mut delivery = Delivery::Sending { pipe: stdin, remaining: pdf };
        let mut output = Capture::new(stdout);
        let mut diagnostics = Capture::new(stderr);
        let mut child = SubmissionProcess::Running;
        loop {
            let receipt = |output: &Capture| output.line.job().map(str::to_owned);
            if matches!(child, SubmissionProcess::Running)
                && let Some(status) = process.0.try_wait().map_err(|err| result_error(err, None, receipt(&output)))?
            {
                child = SubmissionProcess::Exited(status);
            }
            let status = child.status();
            let remaining = limit.saturating_sub(start.elapsed());
            if remaining.is_zero() {
                return Err(result_error(timed_out(limit), status, receipt(&output)));
            }

            let mut progress = output.read(true).map_err(|err| result_error(err, status, receipt(&output)))?;
            progress |= diagnostics.read(false).map_err(|err| result_error(err, status, receipt(&output)))?;

            progress |= delivery.advance();
            if let Some(status) = status
                && output.ended
                && diagnostics.ended
            {
                match delivery {
                    Delivery::Sent => return finish(status, Ok(()), output, diagnostics),
                    Delivery::Failed(error) => return finish(status, Err(error), output, diagnostics),
                    Delivery::Sending { .. } => {}
                }
            }
            if !progress {
                wait_for_pipes(delivery.pipe(), &output, &diagnostics, remaining).map_err(|err| result_error(err, status, receipt(&output)))?;
            }
        }
    }

    fn socket() -> io::Result<(UnixStream, OwnedFd)> {
        let (parent, child) = UnixStream::pair()?;
        parent.set_nonblocking(true)?;
        Ok((parent, child.into()))
    }

    fn retry_pipe(error: &io::Error) -> bool {
        matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted)
    }

    fn wait_for_pipes(input: Option<&UnixStream>, output: &Capture, diagnostics: &Capture, remaining: Duration) -> io::Result<()> {
        let mut fds: Vec<_> = [
            input.map(|pipe| PollFd::new(pipe, PollFlags::OUT)),
            (!output.ended).then(|| PollFd::new(&output.pipe, PollFlags::IN)),
            (!diagnostics.ended).then(|| PollFd::new(&diagnostics.pipe, PollFlags::IN)),
        ]
        .into_iter()
        .flatten()
        .collect();
        // With no pipes left, check for process exit periodically until the deadline.
        let wait = if fds.is_empty() { remaining.min(Duration::from_millis(10)) } else { remaining };
        let timeout = Timespec::try_from(wait).map_err(io::Error::other)?;
        match poll(&mut fds, Some(&timeout)) {
            Ok(_) | Err(rustix::io::Errno::INTR) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    fn result_error(error: io::Error, status: Option<ExitStatus>, receipt: Option<String>) -> Failure {
        Failure::indeterminate(format!("could not retrieve the print spooler result: {error}"), status, receipt)
    }

    fn finish(status: ExitStatus, delivered: io::Result<()>, output: Capture, diagnostics: Capture) -> Result<String, Failure> {
        let receipt = match output.line.state {
            ReceiptState::Found(job) => Some(job),
            ReceiptState::Collecting(_) | ReceiptState::SkippingLongLine => None,
        };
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
    }

    struct Capture {
        pipe: UnixStream,
        ended: bool,
        truncated: bool,
        prefix: Vec<u8>,
        line: ReceiptLine,
    }

    impl Capture {
        fn new(pipe: UnixStream) -> Self {
            Self { pipe, ended: false, truncated: false, prefix: Vec::new(), line: ReceiptLine::default() }
        }

        fn read(&mut self, scan_receipt: bool) -> io::Result<bool> {
            if self.ended {
                return Ok(false);
            }
            let mut bytes = [0u8; 8192];
            let size = match self.pipe.read(&mut bytes) {
                Ok(0) => {
                    self.ended = true;
                    if scan_receipt {
                        self.line.close_line();
                    }
                    return Ok(true);
                }
                Ok(size) => size,
                Err(err) if retry_pipe(&err) => return Ok(false),
                Err(err) => return Err(err),
            };
            let chunk = &bytes[..size];
            let keep = size.min(CAPTURE_BYTES - self.prefix.len());
            self.truncated |= keep < size;
            let needed = self.prefix.len() + keep;
            if needed > self.prefix.capacity() {
                let growth = self.prefix.capacity().saturating_mul(2).max(needed).min(CAPTURE_BYTES);
                self.prefix.try_reserve_exact(growth - self.prefix.len()).map_err(io::Error::other)?;
            }
            self.prefix.extend_from_slice(&chunk[..keep]);
            if scan_receipt && self.line.job().is_none() {
                self.line.feed(chunk);
            }
            Ok(true)
        }
    }

    enum ReceiptState {
        Collecting(usize),
        SkippingLongLine,
        Found(String),
    }

    struct ReceiptLine {
        text: [u8; RECEIPT_LINE_BYTES],
        state: ReceiptState,
    }

    impl Default for ReceiptLine {
        fn default() -> Self {
            Self { text: [0; RECEIPT_LINE_BYTES], state: ReceiptState::Collecting(0) }
        }
    }

    impl ReceiptLine {
        fn job(&self) -> Option<&str> {
            match &self.state {
                ReceiptState::Found(job) => Some(job),
                ReceiptState::Collecting(_) | ReceiptState::SkippingLongLine => None,
            }
        }

        fn feed(&mut self, data: &[u8]) {
            for piece in data.split_inclusive(|&byte| byte == b'\n') {
                let content = piece.strip_suffix(b"\n");
                let bytes = content.unwrap_or(piece);
                if let ReceiptState::Collecting(len) = self.state {
                    let end = len + bytes.len();
                    self.state = if let Some(destination) = self.text.get_mut(len..end) {
                        destination.copy_from_slice(bytes);
                        ReceiptState::Collecting(end)
                    } else {
                        ReceiptState::SkippingLongLine
                    };
                }
                if content.is_some() {
                    self.close_line();
                    if matches!(self.state, ReceiptState::Found(_)) {
                        return;
                    }
                }
            }
        }

        fn close_line(&mut self) {
            self.state = match self.state {
                ReceiptState::Collecting(len) => {
                    let name = String::from_utf8_lossy(&self.text[..len]);
                    recognized_id(name.trim()).map_or(ReceiptState::Collecting(0), |job| ReceiptState::Found(job.to_owned()))
                }
                ReceiptState::SkippingLongLine => ReceiptState::Collecting(0),
                ReceiptState::Found(_) => return,
            };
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
        fn deadline_bounds_a_spooler_that_stops_reading_the_pdf() {
            let command = mock("printf 'request id is Office-1\n'; exec /bin/sleep 30");
            let pdf = vec![0; 2 * 1024 * 1024];
            let error = native::send_within(command, &pdf, &Job::default(), std::time::Duration::from_millis(250)).unwrap_err();
            let detail = error.to_string();
            assert!(detail.contains("the command did not answer"), "{detail}");
            assert!(detail.contains("The final outcome is unknown"), "{detail}");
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
