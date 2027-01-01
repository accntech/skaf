//! Read Aloud client for Speech Dispatcher. A fresh connection scopes notifications
//! and cancellation to one utterance. The worker never sends document text as commands.
use std::{
    io::{self, BufRead, BufReader, ErrorKind, Read, Write},
    net::{IpAddr, TcpStream, ToSocketAddrs},
    os::unix::net::UnixStream,
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

const DEFAULT_PORT: u16 = 6560;
const MAX_MESSAGE_BYTES: usize = super::MAX_UTTERANCE * 4;
const MAX_LINE: usize = 4096;
const POLL: Duration = Duration::from_millis(30);
const SENTENCE_PER_CHAR: Duration = Duration::from_millis(400);
const fn seconds(normal: u64) -> Duration {
    Duration::from_secs(if cfg!(test) { 1 } else { normal })
}
const SENTENCE_BASE: Duration = seconds(30);
const REPLY_TIMEOUT: Duration = seconds(5);
const QUEUE_WAIT: Duration = seconds(120);
const RESEND_AFTER: [Duration; 2] = if cfg!(test) { [Duration::from_millis(50); 2] } else { [Duration::from_secs(1), Duration::from_secs(3)] };

pub(super) struct Request<'a, Payload = &'a str> {
    text: Payload,
    voice: VoiceRequest<'a>,
}

struct VoiceRequest<'a> {
    rate: i32,
    language: Option<&'a str>,
}

impl<'a, Payload> Request<'a, Payload> {
    pub(super) fn new(text: Payload, rate: i32, language: Option<&'a str>) -> Self {
        Self { text, voice: VoiceRequest { rate, language } }
    }
}

impl<Payload: AsRef<str>> Request<'_, Payload> {
    fn prepare(&self) -> io::Result<(String, Duration)> {
        let text = self.text.as_ref();
        let data = message_data(text, MAX_MESSAGE_BYTES)?;
        let chars = text.chars().count() as u32;
        Ok((data, SENTENCE_BASE + SENTENCE_PER_CHAR * chars))
    }
}
#[derive(PartialEq, Eq, Debug)]
pub(super) enum Outcome {
    Done,
    Interrupted,
    Halted,
    NotStarted,
}

fn message_data(text: &str, limit: usize) -> io::Result<String> {
    if text.len() > limit {
        return Err(ErrorKind::InvalidInput.into());
    }
    let mut wire = String::new();
    wire.try_reserve_exact(text.len().saturating_add(6)).map_err(io::Error::other)?;
    if text.starts_with('.') {
        wire.push('.');
    }
    for (i, part) in text.split(['\r', '\n']).enumerate() {
        if i != 0 {
            wire.push(' ');
        }
        wire.push_str(part);
    }
    wire.push_str("\r\n.\r\n");
    Ok(wire)
}

fn final_code(line: &str) -> Option<u16> {
    let (prefix, _) = line.split_once(' ').unwrap_or((line, ""));
    match prefix.as_bytes() {
        [a, b, c] if prefix.bytes().all(|x| x.is_ascii_digit()) => Some(u16::from(a - b'0') * 100 + u16::from(b - b'0') * 10 + u16::from(c - b'0')),
        _ => None,
    }
}

/// Inspect at most one new buffer per call. An incomplete packet or a stream of
/// notifications must return control to the cancellation and deadline checks.
struct Lines<R> {
    socket: BufReader<R>,
    line: [u8; MAX_LINE],
    used: usize,
}

impl<R: Read> Lines<R> {
    fn new(socket: R) -> Self {
        Self { socket: BufReader::with_capacity(1024, socket), line: [0; MAX_LINE], used: 0 }
    }
    fn next_line(&mut self) -> io::Result<Option<std::borrow::Cow<'_, str>>> {
        let data = match self.socket.fill_buf() {
            Ok([]) => return Err(ErrorKind::UnexpectedEof.into()),
            Ok(chunk) => chunk,
            Err(e) if matches!(e.kind(), ErrorKind::Interrupted | ErrorKind::WouldBlock | ErrorKind::TimedOut) => return Ok(None),
            Err(e) => return Err(e),
        };
        let len = data.iter().position(|&n| n == b'\n').unwrap_or(data.len());
        let complete = len < data.len();
        let end = self.used + len;
        self.line.get_mut(self.used..end).ok_or(ErrorKind::InvalidData)?.copy_from_slice(&data[..len]);
        self.socket.consume(len + usize::from(complete));
        if !complete {
            self.used = end;
            return Ok(None);
        }
        self.used = 0;
        let raw = &self.line[..end];
        Ok(Some(String::from_utf8_lossy(raw.strip_suffix(b"\r").unwrap_or(raw))))
    }
    fn poll(&mut self) -> io::Result<Option<u16>> {
        Ok(self.next_line()?.as_deref().and_then(final_code))
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Address<Path = PathBuf, Host = String> {
    SocketFile(Path),
    Tcp { host: Host, port: u16 },
}

pub(super) fn address(spec: Option<&str>, runtime: Option<PathBuf>, cache: Option<PathBuf>, home: Option<PathBuf>) -> Option<Address> {
    let endpoint = spec.unwrap_or_default().trim();
    let (method, arg) = endpoint.split_once(':').unwrap_or((endpoint, ""));
    match method {
        "inet_socket" => {
            let mut fields = arg.split(':');
            let host = fields.next().filter(|name| !name.is_empty()).unwrap_or("127.0.0.1");
            let port = fields.next().filter(|s| !s.is_empty()).map(str::parse).transpose().ok()?.unwrap_or(DEFAULT_PORT);
            Some(Address::Tcp { host: host.into(), port })
        }
        "unix_socket" if !arg.is_empty() => Some(Address::SocketFile(arg.into())),
        "unix_socket" | "" if !endpoint.starts_with(':') => {
            let directory = [runtime, cache]
                .into_iter()
                .flatten()
                .find(|p| !p.as_os_str().is_empty())
                .or_else(|| home.filter(|p| !p.as_os_str().is_empty()).map(|p| p.join(".cache")))?;
            Some(Address::SocketFile(directory.join("speech-dispatcher/speechd.sock")))
        }
        _ => None,
    }
}

pub(super) enum Stream {
    Local(UnixStream),
    Network(TcpStream),
}

pub(super) enum ConnectError {
    Missing,
    Unreachable(std::borrow::Cow<'static, str>),
    Interrupted,
}

pub(super) type Connection = Result<Stream, ConnectError>;

trait Timeouts {
    fn timeouts(&self) -> io::Result<()>;
}

impl Timeouts for UnixStream {
    fn timeouts(&self) -> io::Result<()> {
        self.set_read_timeout(Some(POLL))?;
        self.set_write_timeout(Some(REPLY_TIMEOUT))
    }
}

impl Timeouts for TcpStream {
    fn timeouts(&self) -> io::Result<()> {
        self.set_write_timeout(Some(REPLY_TIMEOUT))?;
        self.set_read_timeout(Some(POLL))
    }
}

#[derive(Debug)]
enum Started {
    Exited(bool),
    Missing,
    Failed(io::Error),
    Interrupted,
    TimedOut,
}

/// Own the child through launch, polling and cancellation.
struct StartingServer {
    child: Child,
    exited: bool,
}

impl Drop for StartingServer {
    fn drop(&mut self) {
        if !self.exited {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn start_server(command: &mut Command, deadline: Instant, stop: &dyn Fn() -> bool) -> Started {
    let spawned = command.stdin(Stdio::null()).stderr(Stdio::null()).stdout(Stdio::null()).spawn();
    let child = match spawned {
        Ok(child) => child,
        Err(err) if err.kind() == ErrorKind::NotFound => return Started::Missing,
        Err(err) => return Started::Failed(err),
    };
    let mut owned = StartingServer { child, exited: false };
    loop {
        match owned.child.try_wait() {
            Ok(Some(status)) => {
                owned.exited = true;
                return Started::Exited(status.success());
            }
            Err(err) => return Started::Failed(err),
            Ok(None) => {}
        }
        if stop() {
            return Started::Interrupted;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Started::TimedOut;
        }
        std::thread::sleep(POLL.min(remaining));
    }
}

fn is_local(name: &str) -> bool {
    match name.parse::<IpAddr>() {
        Ok(address) => address.is_loopback(),
        Err(_) => name.eq_ignore_ascii_case("localhost"),
    }
}

impl<Path: AsRef<std::path::Path>, Host: AsRef<str>> Address<Path, Host> {
    fn dial(&self, stop: &dyn Fn() -> bool) -> io::Result<Stream> {
        if stop() {
            return Err(ErrorKind::Interrupted.into());
        }
        match self {
            Self::SocketFile(path) => UnixStream::connect(path).map(Stream::Local),
            Self::Tcp { host, port } => {
                let mut failure = io::Error::from(ErrorKind::NotFound);
                for target in (host.as_ref(), *port).to_socket_addrs()? {
                    if stop() {
                        return Err(ErrorKind::Interrupted.into());
                    }
                    match TcpStream::connect_timeout(&target, Duration::from_secs(1)) {
                        Ok(client) => return Ok(Stream::Network(client)),
                        Err(error) => failure = error,
                    }
                }
                Err(failure)
            }
        }
    }
    fn launch(&self, custom: bool) -> Option<Command> {
        let mut command = Command::new("speech-dispatcher");
        command.arg("--spawn");
        if custom {
            command.arg("--communication-method");
            match self {
                Self::SocketFile(path) => {
                    command.args(["unix_socket", "--socket-path"]).arg(path.as_ref());
                }
                Self::Tcp { host, port } => {
                    if !is_local(host.as_ref()) {
                        return None;
                    }
                    command.args(["inet_socket", "--port"]).arg(port.to_string());
                }
            }
        }
        Some(command)
    }
}

pub(super) fn connect(stop: &dyn Fn() -> bool) -> Connection {
    let settings = std::env::var("SPEECHD_ADDRESS").ok().filter(|s| !s.trim().is_empty());
    let path = |key: &str| std::env::var_os(key).map(PathBuf::from);
    let Some(target) = address(settings.as_deref(), path("XDG_RUNTIME_DIR"), path("XDG_CACHE_HOME"), path("HOME")) else {
        return if settings.is_none() { Err(ConnectError::Missing) } else { Err(ConnectError::Unreachable("Invalid SPEECHD_ADDRESS".into())) };
    };
    if let Ok(client) = target.dial(stop) {
        return Ok(client);
    }
    if stop() {
        return Err(ConnectError::Interrupted);
    }
    let Some(mut command) = target.launch(settings.is_some()) else {
        return Err(ConnectError::Unreachable("No response from the configured server".into()));
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    match start_server(&mut command, deadline, stop) {
        Started::Interrupted => return Err(ConnectError::Interrupted),
        Started::Missing => return Err(ConnectError::Missing),
        Started::Failed(e) => return Err(ConnectError::Unreachable(e.to_string().into())),
        Started::Exited(false) => return Err(ConnectError::Unreachable("Speech Dispatcher declined to start".into())),
        Started::TimedOut | Started::Exited(true) => {}
    }
    loop {
        match target.dial(stop) {
            Ok(client) => return Ok(client),
            Err(e) if e.kind() == ErrorKind::Interrupted => return Err(ConnectError::Interrupted),
            Err(e) if Instant::now() >= deadline => return Err(ConnectError::Unreachable(e.to_string().into())),
            Err(_) => std::thread::sleep(POLL),
        }
    }
}

#[derive(Default)]
enum Progress {
    #[default]
    AwaitingStart,
    Speaking(Instant),
    Finished,
    Cancelled,
    Halted,
}

impl Progress {
    fn notify(&mut self, code: u16) {
        *self = match (&*self, code) {
            (Self::AwaitingStart, 701) => Self::Speaking(Instant::now()),
            (Self::AwaitingStart | Self::Speaking(_), 702) => Self::Finished,
            (Self::AwaitingStart | Self::Speaking(_), 703) => Self::Cancelled,
            (Self::AwaitingStart | Self::Speaking(_), 704) => Self::Halted,
            _ => return,
        };
    }
}

struct Client<'a, R, W> {
    replies: Lines<R>,
    output: W,
    stop: &'a dyn Fn() -> bool,
    progress: Progress,
}

impl<R: Read, W: Write> Client<'_, R, W> {
    fn poll(&mut self) -> io::Result<Option<u16>> {
        if (self.stop)() {
            return Err(ErrorKind::Interrupted.into());
        }
        match self.replies.poll()? {
            Some(code @ 701..=704) => self.progress.notify(code),
            Some(700..=799) | None => {}
            other => return Ok(other),
        }
        Ok(None)
    }

    fn send(&mut self, payload: &str, optional: bool) -> io::Result<()> {
        self.output.write_all(payload.as_bytes())?;
        let deadline = Instant::now() + REPLY_TIMEOUT;
        while Instant::now() < deadline {
            if let Some(status) = self.poll()? {
                if optional || (200..300).contains(&status) {
                    return Ok(());
                }
                return Err(io::Error::other(format!("Speech Dispatcher returned {status}")));
            }
        }
        Err(ErrorKind::TimedOut.into())
    }

    fn play(&mut self, req: &Request<'_, impl AsRef<str>>) -> io::Result<Outcome> {
        let (data, duration) = req.prepare()?;
        self.send("SET SELF CLIENT_NAME user:skaf-docs:read-aloud\r\n", false)?;
        for name in ["BEGIN", "END", "CANCEL", "PAUSE"] {
            self.send(&format!("SET SELF NOTIFICATION {name} on\r\n"), false)?;
        }
        self.send(&format!("SET SELF RATE {}\r\n", req.voice.rate), false)?;
        if let Some(tag) = req.voice.language.and_then(super::voices::tag) {
            self.send(&format!("SET SELF LANGUAGE {tag}\r\n"), true)?;
        }
        for backoff in std::iter::once(Duration::ZERO).chain(RESEND_AFTER) {
            let resume = Instant::now() + backoff;
            while Instant::now() < resume {
                self.poll()?;
            }
            self.progress = Progress::default();
            self.send("SPEAK\r\n", false)?;
            self.send(&data, false)?;
            let expiry = Instant::now() + QUEUE_WAIT;
            loop {
                match self.progress {
                    Progress::Finished => return Ok(Outcome::Done),
                    Progress::Cancelled => break,
                    Progress::Halted => return Ok(Outcome::Halted),
                    Progress::Speaking(start) if start.elapsed() >= duration => return Err(ErrorKind::TimedOut.into()),
                    Progress::AwaitingStart if Instant::now() >= expiry => return Ok(Outcome::NotStarted),
                    Progress::Speaking(_) | Progress::AwaitingStart => {}
                }
                self.poll()?;
            }
        }
        Ok(Outcome::Halted)
    }
}

fn session<R: Read, W: Write>(input: R, output: W, request: &Request<'_, impl AsRef<str>>, stop: &dyn Fn() -> bool) -> io::Result<Outcome> {
    let mut client = Client { replies: Lines::new(input), output, progress: Progress::default(), stop };
    let result = client.play(request);
    // Terminate a partially accepted data block before sending a cancellation.
    if !matches!(result, Ok(Outcome::Done)) {
        let _ = client.output.write_all(b"\r\n.\r\nCANCEL self\r\n");
    }
    let _ = client.output.write_all(b"QUIT\r\n");
    match result {
        Err(e) if e.kind() == ErrorKind::Interrupted => Ok(Outcome::Interrupted),
        other => other,
    }
}

pub(super) fn converse(socket: &Stream, request: &Request<'_, impl AsRef<str>>, stop: &dyn Fn() -> bool) -> io::Result<Outcome> {
    fn on_socket<'a, Socket>(socket: &'a Socket, request: &Request<'_, impl AsRef<str>>, stop: &dyn Fn() -> bool) -> io::Result<Outcome>
    where
        Socket: Timeouts,
        &'a Socket: Read + Write,
    {
        socket.timeouts()?;
        session(socket, socket, request, stop)
    }

    // Both reads and writes use the same descriptor, including cancellation.
    match socket {
        Stream::Local(socket) => on_socket(socket, request, stop),
        Stream::Network(socket) => on_socket(socket, request, stop),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Cursor, thread};
    #[test]
    fn endpoint_precedence_and_launch_policy() {
        let resolve = |s, run: Option<&str>, cache: Option<&str>| address(s, run.map(Into::into), cache.map(Into::into), Some("/home/t".into()));
        for (spec, run, cache, expected) in [
            (Some("unix_socket:/chosen"), Some("/run"), None, "/chosen"),
            (Some("unix_socket"), Some("/run"), Some("/cache"), "/run/speech-dispatcher/speechd.sock"),
            (None, Some(""), Some("/cache"), "/cache/speech-dispatcher/speechd.sock"),
            (Some("unix_socket:"), None, None, "/home/t/.cache/speech-dispatcher/speechd.sock"),
            (Some("  "), None, None, "/home/t/.cache/speech-dispatcher/speechd.sock"),
        ] {
            assert_eq!(resolve(spec, run, cache), Some(Address::SocketFile(expected.into())));
        }
        assert!(address(None, None, None, None).is_none());
        for (value, host, port) in
            [("inet_socket", "127.0.0.1", 6560), ("inet_socket:localhost:8001", "localhost", 8001), ("inet_socket:example.org", "example.org", 6560)]
        {
            let remote = resolve(Some(value), None, None);
            assert_eq!(remote, Some(Address::Tcp { host: host.into(), port }));
            assert_eq!(remote.and_then(|a| a.launch(true)).is_some(), is_local(host));
        }
        for bad in ["inet_socket:a:-1", "inet_socket:b:99999", "inet_socket:c:bad", "unknown"] {
            assert!(resolve(Some(bad), None, None).is_none());
        }
        assert!(is_local("::1") && !is_local("192.0.2.3"));
    }

    #[test]
    fn one_data_block_per_request() {
        for (text, wire) in
            [("", ""), (".", ".."), (".\r\nQUIT", "..  QUIT"), ("a\n.\nb", "a . b"), ("!-!SET SELF RATE 1", "!-!SET SELF RATE 1"), ("å漢", "å漢")]
        {
            assert_eq!(message_data(text, text.len()).unwrap(), format!("{wire}\r\n.\r\n"));
        }
        let full = "😀".repeat(MAX_MESSAGE_BYTES / 4);
        assert_eq!(message_data(&full, MAX_MESSAGE_BYTES).unwrap().len(), MAX_MESSAGE_BYTES + 5);
        assert!(message_data(&full, MAX_MESSAGE_BYTES - 1).is_err());
    }

    #[test]
    fn split_utf8_and_timeouts() {
        struct Parts(std::vec::IntoIter<&'static [u8]>);
        impl Read for Parts {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                let Some(data) = self.0.next() else { return Ok(0) };
                if data.is_empty() {
                    return Err(ErrorKind::TimedOut.into());
                }
                buffer[..data.len()].copy_from_slice(data);
                Ok(data.len())
            }
        }
        let packets: Vec<&[u8]> = vec![b"2", b"2", b"5 caf\xc3", b"", b"\xa9\r\n702 END\n"];
        let mut parser = Lines::new(Parts(packets.into_iter()));
        for _ in 0..4 {
            assert!(parser.next_line().unwrap().is_none());
        }
        assert_eq!(parser.next_line().unwrap().as_deref(), Some("225 café"));
        assert_eq!(parser.poll().unwrap(), Some(702));
        assert_eq!(parser.poll().unwrap_err().kind(), ErrorKind::UnexpectedEof);
        for invalid in ["", "2", "-20", "+20", "2000", "200-id", "é1"] {
            assert_eq!(final_code(invalid), None);
        }
        assert_eq!(final_code("229"), Some(229));
    }

    #[test]
    fn cap_applies_to_fragmented_and_terminated_lines() {
        for newline in [false, true] {
            let mut data = vec![b'x'; MAX_LINE + 1];
            if newline {
                data.push(b'\n');
            }
            let mut reader = Lines::new(Cursor::new(data));
            assert_eq!((0..=MAX_LINE / 1024).find_map(|_| reader.poll().err()).unwrap().kind(), ErrorKind::InvalidData);
        }
        let mut exact = vec![b'X'; MAX_LINE];
        exact.push(b'\n');
        let mut reader = Lines::new(Cursor::new(exact));
        for _ in 0..MAX_LINE / 1024 {
            assert!(reader.next_line().unwrap().is_none());
        }
        assert_eq!(reader.next_line().unwrap().unwrap().len(), MAX_LINE);
    }

    // Drive the protocol over an anonymous socket. No daemon, network or voice is used.
    fn drive(events: &'static [&'static str], language: Option<&str>, stop: impl Fn() -> bool) -> (io::Result<Outcome>, String) {
        let (client, mut peer) = UnixStream::pair().unwrap();
        let service = thread::spawn(move || {
            let mut log = String::new();
            let mut input = BufReader::new(peer.try_clone().unwrap());
            let mut data = false;
            let mut attempts = events.iter();
            loop {
                let mark = log.len();
                if input.read_line(&mut log).unwrap_or(0) == 0 {
                    break;
                }
                let command = log[mark..].trim_end();
                if command == "QUIT" {
                    break;
                }
                if data && command != "." {
                    continue;
                }
                let reply = if data {
                    data = false;
                    format!("225-9\r\n225 QUEUED\r\n{}", attempts.next().unwrap_or(&""))
                } else if command == "SPEAK" {
                    data = true;
                    "230 DATA\r\n".into()
                } else if command.starts_with("SET SELF LANGUAGE") {
                    "305 UNKNOWN LANGUAGE\r\n".into()
                } else {
                    "200 OK\r\n".into()
                };
                let _ = peer.write_all(reply.as_bytes());
            }
            log
        });
        let request = Request::new("x", 17, language);
        let reply = converse(&Stream::Local(client), &request, &stop);
        (reply, service.join().unwrap())
    }
    #[test]
    fn completion_retry_and_pause() {
        let (result, log) = drive(&["701 START\r\n703-1\r\n703 CANCEL\r\n", "702 END\r\n"], Some("pt-BR"), || false);
        assert_eq!(result.unwrap(), Outcome::Done);
        assert!(log.contains("SET SELF RATE 17\r\n") && log.contains("SET SELF LANGUAGE pt-BR\r\n"));
        assert_eq!(log.matches("SPEAK\r\nx\r\n.\r\n").count(), 2);
        assert!(!log.contains("CANCEL self") && log.ends_with("QUIT\r\n"));
        for (events, n) in [(&["704 PAUSED\r\n"][..], 1), (&["703 CANCEL\r\n"; 3][..], 3)] {
            let (result, log) = drive(events, Some("en\r\nCANCEL all"), || false);
            assert_eq!(result.unwrap(), Outcome::Halted);
            assert_eq!(log.matches("SPEAK\r\n").count(), n);
            assert!(!log.contains("LANGUAGE") && !log.contains("CANCEL all"));
            assert!(log.ends_with("CANCEL self\r\nQUIT\r\n"));
        }
    }
    #[test]
    fn delays_and_user_interruptions() {
        let start = Instant::now();
        let (result, log) = drive(&["701 START\r\n"], None, || start.elapsed() > Duration::from_millis(250));
        assert_eq!(result.unwrap(), Outcome::Interrupted);
        assert!(log.ends_with("CANCEL self\r\nQUIT\r\n"));
        let (result, _) = drive(&[], None, || false);
        assert_eq!(result.unwrap(), Outcome::NotStarted);
        let (result, log) = drive(&["701 START\r\n"], None, || false);
        assert_eq!(result.unwrap_err().kind(), ErrorKind::TimedOut);
        assert!(log.contains("CANCEL self"));
        assert_eq!(drive(&["702 END\r\n"], None, || false).0.unwrap(), Outcome::Done);
    }

    #[test]
    fn only_a_final_reply_can_complete_a_command() {
        let req = Request::new("test", 0, None);
        let mut output = Vec::new();
        let source = Cursor::new(b"701 START\r\n+20 ERROR\r\n225-1\r\n".repeat(16)).chain(io::repeat(b'x'));
        assert_eq!(session(source, &mut output, &req, &|| false).unwrap_err().kind(), ErrorKind::InvalidData);
        assert!(output.ends_with(b"\r\n.\r\nCANCEL self\r\nQUIT\r\n"));
        assert_eq!(session(io::empty(), io::sink(), &req, &|| false).unwrap_err().kind(), ErrorKind::UnexpectedEof);
        let (a, mut b) = UnixStream::pair().unwrap();
        let flood = thread::spawn(move || while b.write_all(b"701 START\r\n225-999\r\n").is_ok() {});
        let start = Instant::now();
        assert_eq!(converse(&Stream::Local(a), &req, &|| false).unwrap_err().kind(), ErrorKind::TimedOut);
        assert!(start.elapsed() < REPLY_TIMEOUT * 3);
        flood.join().unwrap();
    }

    #[test]
    fn launcher_exit_and_cleanup() {
        let run = |cmd: &mut Command, interrupt: bool| start_server(cmd, Instant::now() + Duration::from_secs(1), &|| interrupt);
        assert!(matches!(run(&mut Command::new("/does-not-exist/skaf-missing"), false), Started::Missing));
        for status in ["0", "7"] {
            assert!(matches!(run(Command::new("/bin/sh").args(["-c",&format!("exit {status}")]),false),Started::Exited(ok) if ok==(status=="0")));
        }
        assert!(matches!(run(Command::new("/bin/sleep").arg("10"), true), Started::Interrupted));
        assert!(matches!(run(Command::new("/bin/sleep").arg("10"), false), Started::TimedOut));
    }
}
