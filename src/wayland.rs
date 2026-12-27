//! Which protocols jff offers.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::process::Command;
use std::time::Duration;

use crate::{jff, refuse, run, Result};

type Globals = BTreeMap<String, u32>;

fn word(data: &[u8], at: usize) -> Option<u32> {
    let bytes = data.get(at..at + 4)?;
    Some(u32::from_ne_bytes(bytes.try_into().ok()?))
}

/// Name and version of everything in the registry.
fn globals_of(display: &str) -> Result<Globals> {
    let mut stream = UnixStream::connect(jff::runtime_dir().join(display))?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    // wl_display.get_registry(2), wl_display.sync(3)
    for request in [1, 12 << 16 | 1, 2, 1, 12 << 16, 3_u32] {
        stream.write_all(&request.to_ne_bytes())?;
    }
    let (mut found, mut data, mut part) = (Globals::new(), Vec::new(), [0; 65536]);
    loop {
        let count = stream.read(&mut part)?;
        if count == 0 {
            refuse!("jff closed the connection");
        }
        data.extend_from_slice(&part[..count]);
        while let (Some(object), Some(head)) = (word(&data, 0), word(&data, 4)) {
            let size = (head >> 16) as usize;
            if size < 8 || data.len() < size {
                break;
            }
            let body: Vec<u8> = data.drain(..size).skip(8).collect();
            if object == 3 {
                return Ok(found);
            }
            if object == 2 && head & 0xffff == 0 {
                let length = word(&body, 4).unwrap_or(0) as usize;
                let name = body.get(8..(7 + length).max(8)).unwrap_or_default();
                let version = word(&body, body.len().saturating_sub(4)).unwrap_or(0);
                found.insert(String::from_utf8_lossy(name).into_owned(), version);
            }
        }
    }
}

/// For the child of [`seen_by`].
pub fn print_as(display: &str, process: &str) -> Result<()> {
    std::fs::write("/proc/self/comm", process)?;
    println!("{}", serde_json::to_string(&globals_of(display)?)?);
    Ok(())
}

/// What a program with this name gets: jff picks the keep-alive rule by it.
fn seen_by(display: &str, process: &str) -> Result<Globals> {
    let fine = |b: u8| b.is_ascii_alphanumeric() || b"_.+-".contains(&b);
    if !(1..=15).contains(&process.len()) || !process.bytes().all(fine) {
        refuse!("process is the name `ps` shows, 15 characters at most");
    }
    let mut child = Command::new("/proc/self/exe");
    child.args(["globals", display, process]);
    let done = run::run(&mut child, Duration::from_secs(15))?;
    if !done.ok {
        refuse!("could not connect to jff: {}", done.err);
    }
    Ok(serde_json::from_slice(&done.out)?)
}

pub fn report(process: Option<&str>, full: bool) -> Result<String> {
    let display = jff::display(&jff::find()?);
    let everyone = globals_of(&display)?;
    let list = |globals: &Globals| -> Vec<String> {
        globals.iter().map(|(name, version)| format!("{name} {version}")).collect()
    };
    let Some(process) = process else {
        return Ok(list(&everyone).join("\n"));
    };
    let seen = seen_by(&display, process)?;
    let missing = everyone.keys().filter(|name| !seen.contains_key(*name)).cloned();
    let lower = seen.iter().filter_map(|(name, version)| {
        let others = everyone.get(name).filter(|others| *others > version)?;
        Some(format!("{name} {version} (others get {others})"))
    });
    let part = |title: &str, lines: Vec<String>| match lines.is_empty() {
        true => format!("\n{title}:\nnone"),
        false => format!("\n{title}:\n{}", lines.join("\n")),
    };
    let mut out = vec![
        format!("{process} sees {} of {}.", seen.len(), everyone.len()),
        part("Missing", missing.collect()),
        part("Lower version", lower.collect()),
    ];
    if full {
        out.push(part("Seen", list(&seen)));
    }
    Ok(out.join("\n"))
}
