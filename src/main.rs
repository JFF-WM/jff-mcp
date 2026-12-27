//! MCP server for jff: reads the running one, and has a test jff of its own to play with.
//!
//! The running jff is only read. The test jff is a window with a second jff in a sandbox: no
//! network, no home folder, no way to the session around it.

mod inside;
mod jff;
mod logs;
mod mcp;
mod picture;
mod run;
mod setup;
mod test_jff;
mod ui;
mod wayland;

use std::path::PathBuf;
use std::process::ExitCode;

/// What went wrong, in words for whoever called the tool.
pub type Result<T, E = Refused> = std::result::Result<T, E>;

#[derive(Debug)]
pub struct Refused(pub String);

impl<E: std::error::Error> From<E> for Refused {
    fn from(err: E) -> Self {
        Self(err.to_string())
    }
}

#[macro_export]
macro_rules! refuse {
    ($($arg:tt)*) => { return Err($crate::Refused(format!($($arg)*))) };
}

const USAGE: &str = "\
MCP server for jff. An AI app starts it without arguments.

  jff-mcp install     add it to Claude Desktop
  jff-mcp uninstall   take it out again
  jff-mcp check       try every read once, without an AI";

pub fn home() -> PathBuf {
    std::env::home_dir().unwrap_or_else(|| "/".into())
}

/// A folder of the user, `$name` or else `fallback` in the home folder.
pub fn folder(name: &str, fallback: &str) -> PathBuf {
    match std::env::var_os(name) {
        Some(path) if !path.is_empty() => path.into(),
        _ => home().join(fallback),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let done = match words[..] {
        [] => mcp::serve(),
        ["install"] => setup::configure(true),
        ["uninstall"] => setup::configure(false),
        ["check"] => setup::check(),
        ["supervise", ref fds @ ..] => test_jff::supervise(fds),
        ["globals", display, process] => wayland::print_as(display, process),
        _ => {
            println!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("{}", err.0);
            ExitCode::FAILURE
        }
    }
}
