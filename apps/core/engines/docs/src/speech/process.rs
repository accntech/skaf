//! Native speech transports. A child belongs to exactly one utterance.
use super::{Spoken, voices::*};
use std::{
    io::{self, Write},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

#[cfg(any(windows, test))]
pub(super) fn windows_powershell(root: Option<std::ffi::OsString>) -> std::path::PathBuf {
    let mut path = std::path::PathBuf::from(root.unwrap_or_default());
    if path.as_os_str().is_empty() {
        path.push(r"C:\Windows");
    }
    path.extend(["System32", "WindowsPowerShell", "v1.0", "powershell.exe"]);
    path
}

#[cfg(any(windows, test))]
pub(super) struct WindowsSpeech {
    pub program: std::path::PathBuf,
    pub creation_flags: u32,
    pub args: [String; 4],
}

#[cfg(any(windows, test))]
pub(super) fn windows_speech(root: Option<std::ffi::OsString>, speed: f32, language: Option<&str>) -> WindowsSpeech {
    use std::fmt::Write as _;
    let step = (10.0 * speed.log(3.0)).round().clamp(-10., 10.) as i32;
    let mut script = format!(
        r#"$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Speech
$s = New-Object System.Speech.Synthesis.SpeechSynthesizer
try {{
    $s.Rate = {step};
"#
    );
    // Only an ASCII language identifier can enter the program. Document bytes use stdin.
    if let Some(key) = language.and_then(primary_tag) {
        let _ = writeln!(
            script,
            r#"    if ($s.Voice.Culture.TwoLetterISOLanguageName -ne '{key}') {{
        foreach ($item in $s.GetInstalledVoices()) {{
            if ($item.Enabled -and $item.VoiceInfo.Culture.TwoLetterISOLanguageName -eq '{key}') {{
                $s.SelectVoice($item.VoiceInfo.Name)
                break
            }}
        }}
    }}"#
        );
    }
    script.push_str(
        r#"    [Console]::InputEncoding = [Text.Encoding]::UTF8
    $s.Speak([Console]::In.ReadToEnd())
} finally {
    $s.Dispose()
}"#,
    );
    WindowsSpeech {
        program: windows_powershell(root),
        creation_flags: 0x08000000,
        args: [String::from("-NoProfile"), String::from("-NonInteractive"), String::from("-Command"), script],
    }
}

#[cfg(any(all(unix, not(target_os = "macos")), test))]
pub(super) fn spd_rate(rate: f32) -> i32 {
    let shift = super::speed(rate) - 1.;
    (shift * if shift.is_sign_positive() { 50. } else { 100. }).round() as i32
}

#[cfg(all(unix, not(target_os = "macos")))]
use super::ssip;

#[cfg(all(unix, not(target_os = "macos")))]
pub(super) const HALTED_BY_OTHER: &str = "Another program interrupted Read Aloud. Press Play to resume.";
#[cfg(all(unix, not(target_os = "macos")))]
pub(super) const NOT_STARTED: &str = "Speech Dispatcher did not begin reading. Press Play to retry.";

#[cfg(all(unix, not(target_os = "macos")))]
pub(super) fn dispatcher_spoken(reply: io::Result<ssip::Outcome>) -> Spoken {
    use ssip::Outcome;
    match reply {
        Err(error) => Spoken::Failed(format!("Speech Dispatcher failed to read this sentence ({error})")),
        Ok(Outcome::NotStarted) => Spoken::Halted(NOT_STARTED.to_owned()),
        Ok(Outcome::Halted) => Spoken::Halted(HALTED_BY_OTHER.to_owned()),
        Ok(Outcome::Interrupted) => Spoken::Interrupted,
        Ok(Outcome::Done) => Spoken::Done,
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn dispatch(text: &str, lang: Option<&str>, rate: f32, cancel: &dyn Fn() -> bool) -> Spoken {
    match ssip::connect(cancel) {
        Ok(socket) => {
            let code = dispatcher_language(lang);
            let message = ssip::Request::new(text, spd_rate(rate), code.as_deref());
            dispatcher_spoken(ssip::converse(&socket, &message, cancel))
        }
        Err(ssip::ConnectError::Interrupted) => Spoken::Interrupted,
        Err(ssip::ConnectError::Missing) => Spoken::Failed("Install espeak-ng or Speech Dispatcher to use Read Aloud.".into()),
        Err(ssip::ConnectError::Unreachable(e)) => Spoken::Failed(format!("Cannot connect to Speech Dispatcher ({e})")),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PlaybackExit {
    Interrupted,
    Completed,
    Unsuccessful,
}

#[derive(Clone, Copy)]
pub(super) enum VoiceChoice {
    Default,
    Requested,
}

impl VoiceChoice {
    fn selected(selected: bool) -> Self {
        if selected { Self::Requested } else { Self::Default }
    }

    pub(super) fn retry(self, exit: PlaybackExit) -> bool {
        matches!((self, exit), (Self::Requested, PlaybackExit::Unsuccessful))
    }
}

enum UtteranceVoice<'a> {
    Requested(&'a str),
    Default,
}

impl<'a> UtteranceVoice<'a> {
    fn language(&self) -> Option<&'a str> {
        match self {
            Self::Requested(language) => Some(language),
            Self::Default => None,
        }
    }
}

struct Playback(Child);
impl Drop for Playback {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

fn run(mut child: Playback, text: &str, cancel: &dyn Fn() -> bool, timeout: Duration) -> io::Result<PlaybackExit> {
    let start = Instant::now();
    let mut input = child.0.stdin.take().ok_or(io::ErrorKind::BrokenPipe)?;
    // A short sentence fits in a fresh POSIX pipe. Larger writes must
    // stay interruptible even if the speech program stops reading stdin.
    if cfg!(unix) && text.len() <= 512 {
        let sent = input.write_all(text.as_bytes());
        drop(input);
        return watch(child, cancel, start, timeout, || sent);
    }
    std::thread::scope(|scope| {
        let writer = std::thread::Builder::new().name("docs-speech-input".into()).spawn_scoped(scope, move || input.write_all(text.as_bytes()))?;
        watch(child, cancel, start, timeout, || writer.join().map_err(|_| io::Error::other("speech input thread stopped"))?)
    })
}

fn watch(
    mut job: Playback,
    cancel: &dyn Fn() -> bool,
    start: Instant,
    timeout: Duration,
    sent: impl FnOnce() -> io::Result<()>,
) -> io::Result<PlaybackExit> {
    loop {
        if cancel() {
            return Ok(PlaybackExit::Interrupted);
        }
        if let Some(exit) = job.0.try_wait()? {
            if exit.success() {
                sent()?;
                return Ok(PlaybackExit::Completed);
            }
            return Ok(PlaybackExit::Unsuccessful);
        }
        if start.elapsed() >= timeout {
            return Err(io::ErrorKind::TimedOut.into());
        }
        std::thread::sleep(Duration::from_millis(30));
    }
}

fn launch(command: &mut Command, voice: VoiceChoice) -> io::Result<(Playback, VoiceChoice)> {
    let child = command.stdin(Stdio::piped()).stderr(Stdio::null()).stdout(Stdio::null()).spawn()?;
    Ok((Playback(child), voice))
}

#[cfg(all(unix, not(target_os = "macos")))]
#[derive(Default)]
enum Transport {
    #[default]
    Native,
    Dispatcher,
}

#[derive(Default)]
pub(super) struct Driver {
    #[cfg(all(unix, not(target_os = "macos")))]
    transport: Transport,
}

impl Driver {
    fn open(rate: f32, language: Option<&str>) -> io::Result<(Playback, VoiceChoice)> {
        #[cfg(unix)]
        let wpm = (rate * 180.).round().to_string();
        #[cfg(target_os = "macos")]
        {
            let mut program = Command::new("/usr/bin/say");
            program.args(["-r", &wpm]);
            let voice = language.and_then(preferred_voice);
            if let Some(ref name) = voice {
                program.arg("-v").arg(name);
            }
            launch(&mut program, VoiceChoice::selected(voice.is_some()))
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let shell = windows_speech(std::env::var_os("SystemRoot"), rate, language);
            let command = &mut Command::new(shell.program);
            command.args(shell.args).creation_flags(shell.creation_flags);
            launch(command, VoiceChoice::selected(language.and_then(primary_tag).is_some()))
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            let args = espeak_args(&wpm, language);
            let mut reason = io::Error::from(io::ErrorKind::NotFound);
            for path in ["espeak-ng", "espeak"] {
                match launch(Command::new(path).args(&args), VoiceChoice::selected(args.iter().any(|s| s == "-v"))) {
                    Ok(job) => return Ok(job),
                    Err(error) if error.kind() != io::ErrorKind::NotFound => reason = error,
                    _ => {}
                }
            }
            Err(reason)
        }
        #[cfg(not(any(windows, unix)))]
        {
            let _ = (rate, language);
            Err(io::ErrorKind::Unsupported.into())
        }
    }

    pub(super) fn say(&mut self, text: &str, language: Option<&str>, rate: f32, cancel: &dyn Fn() -> bool) -> Spoken {
        let limit = Duration::from_secs(30) + Duration::from_millis(400) * text.chars().take(1200).count() as u32;
        let mut voice = language.map_or(UtteranceVoice::Default, UtteranceVoice::Requested);
        while !cancel() {
            let lang = voice.language();
            #[cfg(all(unix, not(target_os = "macos")))]
            if matches!(self.transport, Transport::Dispatcher) {
                return dispatch(text, lang, rate, cancel);
            }
            let (job, selected) = match Self::open(rate, lang) {
                Ok(pair) => pair,
                #[cfg(all(unix, not(target_os = "macos")))]
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    self.transport = Transport::Dispatcher;
                    return dispatch(text, lang, rate, cancel);
                }
                Err(error) => return Spoken::Failed(format!("Cannot start the speech program ({error})")),
            };
            if cancel() {
                break;
            }
            match run(job, text, cancel, limit) {
                Ok(exit) if selected.retry(exit) => voice = UtteranceVoice::Default,
                Ok(PlaybackExit::Interrupted) => break,
                Ok(PlaybackExit::Completed | PlaybackExit::Unsuccessful) => return Spoken::Done,
                Err(error) => return Spoken::Failed(format!("Cannot read this sentence ({error})")),
            }
        }
        Spoken::Interrupted
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    #[test]
    fn a_blocked_writer_does_not_prevent_stopping() {
        let (job, _) = launch(Command::new("/bin/sleep").arg("10"), VoiceChoice::Default).unwrap();
        let now = Instant::now();
        let status = run(job, &"x".repeat(1 << 20), &|| now.elapsed() >= Duration::from_millis(50), Duration::from_secs(3)).unwrap();
        assert_eq!(status, PlaybackExit::Interrupted);
        assert!(now.elapsed() < Duration::from_secs(3));
    }
    #[test]
    fn nonresponsive_child_expires() {
        let (job, _) = launch(Command::new("/bin/sleep").arg("10"), VoiceChoice::Default).unwrap();
        let err = run(job, "example", &|| false, Duration::from_millis(50)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
    }
}
