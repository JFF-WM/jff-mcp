//! Requests to jff, as `jff msg` sends them.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use crate::{inside, refuse, Refused, Result};

/// What an argument has to look like.
#[derive(Clone, Copy, PartialEq)]
enum Arg {
    None,
    Window,
    Monitor,
}

/// What may be sent to the running jff, and nothing else. The argument goes behind it.
const QUERIES: &[(&str, &str, Arg)] = &[
    ("status", "status", Arg::None),
    ("windows", "windows", Arg::None),
    ("focused", "focused", Arg::None),
    ("window-info", "window-info", Arg::Window),
    ("outputs", "outputs", Arg::None),
    ("output-scale", "output-scale", Arg::Monitor),
    ("hdr", "hdr-get", Arg::Monitor),
    ("dpms", "dpms get", Arg::None),
    ("workspaces", "workspaces", Arg::None),
    ("containers", "containers", Arg::None),
    ("layouts", "layout-list", Arg::None),
    ("layers", "layer-all get", Arg::None),
    ("stats", "stats", Arg::None),
    ("hwga", "hwga", Arg::None),
    ("zoom", "zoom", Arg::None),
    ("cursor-position", "cursor-position", Arg::None),
    ("cursor-size", "cursor-size get", Arg::None),
    ("theme", "theme", Arg::None),
    ("hotkeys", "hotkeys", Arg::None),
    ("keyboard-layouts", "keyboard-layouts", Arg::None),
    ("ping", "ping", Arg::None),
];

pub fn queries() -> Vec<&'static str> {
    QUERIES.iter().map(|query| query.0).collect()
}

pub fn queries_without_argument() -> impl Iterator<Item = &'static str> {
    let bare = QUERIES.iter().filter(|query| query.2 == Arg::None);
    bare.map(|query| query.0)
}

pub fn runtime_dir() -> PathBuf {
    match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(path) if !path.is_empty() => path.into(),
        // SAFETY: getuid cannot fail and touches no memory.
        _ => format!("/run/user/{}", unsafe { libc::getuid() }).into(),
    }
}

/// One request and its answer.
pub fn talk(socket: &Path, line: &str) -> Result<String> {
    let mut stream = inside::connect_to(socket)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    stream.write_all(format!("{line}\n").as_bytes())?;
    let (mut reply, mut part) = (Vec::new(), [0; 65536]);
    while !reply.ends_with(b"\n") {
        match stream.read(&mut part)? {
            0 => break,
            count => reply.extend_from_slice(&part[..count]),
        }
    }
    Ok(String::from_utf8_lossy(&reply).trim().to_string())
}

/// The same as JSON, an error when jff says it is one.
pub fn ask(socket: &Path, line: &str) -> Result<Value> {
    let reply: Value = serde_json::from_str(&talk(socket, line)?)?;
    if reply["ok"].as_bool() != Some(true) {
        refuse!("{}", reply["error"].as_str().unwrap_or("jff said no"));
    }
    Ok(reply)
}

/// A jff to work with: the test jff, or the real one, which has to have the user's permission for
/// everything.
pub struct Jff {
    pub socket: PathBuf,
    pub real: bool,
}

impl Jff {
    fn line(&self, request: &str) -> String {
        match (self.real, request.strip_prefix("open ")) {
            (false, _) => request.into(),
            (true, Some(app)) => format!("control-open {app}"),
            (true, None) => format!("control-do {request}"),
        }
    }

    pub fn talk(&self, request: &str) -> Result<String> {
        talk(&self.socket, &self.line(request))
    }

    pub fn ask(&self, request: &str) -> Result<Value> {
        ask(&self.socket, &self.line(request))
    }

    /// Its Wayland socket.
    pub fn display(&self) -> PathBuf {
        self.socket.with_file_name(display(&self.socket))
    }
}

pub fn answers(socket: &Path) -> bool {
    talk(socket, "ping").is_ok_and(|reply| reply.contains("\"pong\""))
}

/// The `jff.*.sock` files in a folder, the newest first.
pub fn sockets(folder: &Path) -> Vec<PathBuf> {
    let mut found: Vec<_> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            name.starts_with("jff.") && name.ends_with(".sock")
        })
        .map(|entry| (entry.metadata().and_then(|m| m.modified()).ok(), entry.path()))
        .collect();
    found.sort_by_key(|file| std::cmp::Reverse(file.0));
    found.into_iter().map(|(_, path)| path).collect()
}

/// The socket of the running jff. Looked up each time, jff may have restarted.
pub fn find() -> Result<PathBuf> {
    let known = std::env::var_os("JFF_SOCKET").map(PathBuf::from);
    known
        .into_iter()
        .chain(sockets(&runtime_dir()))
        .find(|path| answers(path))
        .ok_or_else(|| Refused("no running jff found".into()))
}

/// The Wayland display of the jff with this socket.
pub fn display(socket: &Path) -> String {
    let name = socket.file_name().unwrap_or_default().to_string_lossy();
    let name = name.strip_prefix("jff.").unwrap_or(&name);
    name.strip_suffix(".sock").unwrap_or(name).to_string()
}

pub fn query(what: &str, arg: Option<&str>) -> Result<String> {
    let Some((_, line, kind)) = QUERIES.iter().find(|query| query.0 == what) else {
        refuse!("{what:?} is not one of: {}", queries().join(", "));
    };
    let arg = arg.unwrap_or_default();
    let line = match kind {
        Arg::None => line.to_string(),
        Arg::Window if (1..=18).contains(&arg.len()) && arg.bytes().all(|b| b.is_ascii_digit()) => {
            format!("{line} {arg}")
        }
        Arg::Window => refuse!("{what} needs a window id"),
        Arg::Monitor if is_monitor(arg) => format!("{line} {arg}"),
        Arg::Monitor => refuse!("{what} needs a monitor name"),
    };
    talk(&find()?, &line)
}

fn is_monitor(name: &str) -> bool {
    let fine = |b: u8| b.is_ascii_alphanumeric() || b"_.:-".contains(&b);
    (1..=64).contains(&name.len()) && name.bytes().all(fine)
}

/// Without what is off or empty.
fn short(value: Value) -> Value {
    match value {
        Value::Object(map) => map
            .into_iter()
            .map(|(key, value)| (key, short(value)))
            .filter(|(_, value)| match value {
                Value::Null | Value::Bool(false) => false,
                Value::Object(map) => !map.is_empty(),
                Value::Array(list) => !list.is_empty(),
                _ => true,
            })
            .collect::<serde_json::Map<_, _>>()
            .into(),
        Value::Array(list) => list.into_iter().map(short).collect::<Vec<_>>().into(),
        value => value,
    }
}

pub fn brief(reply: &str) -> String {
    match serde_json::from_str(reply) {
        Ok(Value::Object(mut map)) if map.get("ok") == Some(&Value::Bool(true)) => {
            map.shift_remove("ok");
            short(map.into()).to_string()
        }
        Ok(value) => value.to_string(),
        Err(_) => reply.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_reads_get_through() {
        for (what, arg) in [
            ("quit", None),
            ("window-info", None),
            ("window-info", Some("3 4")),
            ("window-info", Some("3\nquit")),
            ("hdr", Some("DP-1 peak 3")),
            ("output-scale", Some("")),
        ] {
            assert!(query(what, arg).is_err_and(|e| !e.0.contains("no running")), "{what} {arg:?}");
        }
    }

    #[test]
    fn the_real_one_is_asked_for_permission() {
        let line = |real, request| Jff { socket: PathBuf::new(), real }.line(request);
        assert_eq!(line(false, "click left"), "click left");
        assert_eq!(line(true, "click left"), "control-do click left");
        assert_eq!(line(true, "open Text Editor"), "control-open Text Editor");
    }

    #[test]
    fn brief_leaves_out_what_is_off() {
        let reply = r#"{"ok":true,"b":{"x":null,"y":[]},"a":[{"on":false,"n":0,"t":""}]}"#;
        assert_eq!(brief(reply), r#"{"a":[{"n":0,"t":""}]}"#);
        assert_eq!(brief(r#"{"ok":false,"error":"no"}"#), r#"{"ok":false,"error":"no"}"#);
        assert_eq!(brief("what"), "what");
    }
}
