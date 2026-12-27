//! Other programs, with an end to the waiting.

use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::{refuse, Result};

pub struct Done {
    pub ok: bool,
    pub out: Vec<u8>,
    pub err: String,
}

/// Whether it ended in time, and well.
pub fn wait(child: &mut Child, time: Duration) -> Option<bool> {
    let end = Instant::now() + time;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status.success()),
            Ok(None) if Instant::now() < end => thread::sleep(Duration::from_millis(20)),
            _ => return None,
        }
    }
}

pub fn run(command: &mut Command, time: Duration) -> Result<Done> {
    let mut child =
        command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let reader = |mut from: Box<dyn Read + Send>| {
        thread::spawn(move || {
            let mut data = Vec::new();
            let _ = from.read_to_end(&mut data);
            data
        })
    };
    let out = child.stdout.take().map(|pipe| reader(Box::new(pipe)));
    let err = child.stderr.take().map(|pipe| reader(Box::new(pipe)));
    let Some(ok) = wait(&mut child, time) else {
        let _ = child.kill();
        let _ = child.wait();
        refuse!("{} took too long", command.get_program().to_string_lossy());
    };
    let read = |thread: Option<thread::JoinHandle<Vec<u8>>>| {
        thread.and_then(|t| t.join().ok()).unwrap_or_default()
    };
    Ok(Done { ok, out: read(out), err: String::from_utf8_lossy(&read(err)).trim().to_string() })
}

/// Whether there is a program with this name.
pub fn exists(name: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(name).is_file()))
}

/// Writes a file whole or not at all.
pub fn replace(path: &std::path::Path, text: &str) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let new = path.with_extension("new");
    let _ = std::fs::remove_file(&new);
    let mut file =
        std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&new)?;
    file.write_all(text.as_bytes())?;
    Ok(std::fs::rename(new, path)?)
}
