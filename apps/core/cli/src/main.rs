#![recursion_limit = "256"]
#![cfg_attr(not(windows), forbid(unsafe_code))]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::unreachable))]

#[forbid(unsafe_code)]
mod automation;
#[forbid(unsafe_code)]
mod commands;
#[forbid(unsafe_code)]
mod pdf;
#[cfg(windows)]
mod windows_rename;

use std::io::{self, Write};
use std::process::ExitCode;

#[derive(Debug)]
enum Error {
    Message(String),
    Output(io::Error),
}

impl From<String> for Error {
    fn from(message: String) -> Self {
        Self::Message(message)
    }
}

fn main() -> ExitCode {
    let result = std::env::args_os()
        .skip(1)
        .map(|argument| {
            argument
                .into_string()
                .map_err(|_| String::from("argument is not valid UTF-8"))
        })
        .collect::<Result<Vec<_>, _>>()
        .map_err(Error::from)
        .and_then(|args| commands::dispatch(&args));

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(Error::Output(error)) if error.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(Error::Output(error)) => fail(&error.to_string()),
        Err(Error::Message(message)) => fail(&message),
    }
}

fn print_line(line: std::fmt::Arguments<'_>) -> Result<(), Error> {
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "{line}").map_err(Error::Output)?;
    stdout.flush().map_err(Error::Output)
}

fn fail(message: &str) -> ExitCode {
    let _ = writeln!(io::stderr().lock(), "skaf-cli: {message}");
    ExitCode::FAILURE
}
