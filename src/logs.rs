//! Logs, made short: they are read by somebody who pays for every word.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use regex_lite::Regex;

use crate::{folder, home, inside, refuse, Result};

const MAX_LINE: usize = 300;
const NOISE: &[&str] = &[
    "smithay::backend::",
    "Supported EGL",
    "Supported GL",
    "xkbcomp",
    "multiply defined",
    "Using 0, ignoring 0",
    "> > ",
    "libEGL warning",
    "Creating new Output",
    "bind EGL to the",
];

pub struct Want<'a> {
    /// Only lines with this text, any case.
    pub contains: Option<&'a str>,
    pub lines: usize,
    /// Nothing cut, hidden or put together.
    pub full: bool,
}

impl Want<'_> {
    pub fn last(lines: usize) -> Self {
        Self { contains: None, lines, full: false }
    }
}

/// The last lines: the time of day only, one line for the same thing many times.
fn tidy(lines: impl Iterator<Item = String>, want: &Want) -> String {
    let colour = Regex::new(r"\x1b\[[0-9;]*m").unwrap();
    let number = Regex::new(r"0x[0-9a-f]+|[0-9]+").unwrap();
    let time = Regex::new(r"^\d{4}-\d\d-\d\dT(\d\d:\d\d:\d\d\.\d{3})\d*Z +").unwrap();
    let contains = want.contains.map(str::to_lowercase);
    let mut last: VecDeque<(String, usize)> = VecDeque::new();
    let (mut found, mut before) = (0, String::new());
    for line in lines {
        let mut line = colour.replace_all(&line, "").trim_end().to_string();
        let wanted = |text: &String| line.to_lowercase().contains(text);
        if line.is_empty() || !contains.as_ref().is_none_or(wanted) {
            continue;
        }
        found += 1;
        let noise = NOISE.iter().any(|word| line.contains(word));
        let bad = line.contains("panic") || line.contains(" ERROR ");
        if !want.full && contains.is_none() && noise && !bad {
            continue;
        }
        let mut same = false;
        if !want.full {
            let kind = number.replace_all(&line, "#").into_owned();
            line = time.replace(&line, "$1 ").into_owned();
            if let Some((cut, _)) = line.char_indices().nth(MAX_LINE) {
                line = format!("{} [cut]", &line[..cut]);
            }
            same = !last.is_empty() && kind == before;
            before = kind;
        }
        match last.back_mut() {
            Some(entry) if same => *entry = (line, entry.1 + 1),
            _ => last.push_back((line, 1)),
        }
        if last.len() > want.lines {
            last.pop_front();
        }
    }
    let mut out = format!("last {} of {found} lines", last.len());
    for (line, times) in last {
        out += &format!("\n{line}");
        if times > 1 {
            out += &format!(" [x{times}]");
        }
    }
    out
}

pub fn tail(path: &Path, want: &Want) -> String {
    let open = |root: &Path| inside::file(root, path.file_name()?.as_ref()).ok();
    let Some(file) = path.parent().and_then(open) else {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        return format!("no {name} yet");
    };
    let mut file = BufReader::new(file);
    let lines = std::iter::from_fn(move || {
        let mut line = Vec::new();
        let count = file.read_until(b'\n', &mut line).ok()?;
        (count > 0).then(|| String::from_utf8_lossy(&line).into_owned())
    });
    tidy(lines, want)
}

/// The logs of the running jff and of the ones before it, the newest first.
fn files() -> Vec<(String, PathBuf)> {
    let mut found = Vec::new();
    let state = folder("XDG_STATE_HOME", ".local/state").join("jff-wm");
    for folder in [home().join("jff-logs"), state] {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let plain = entry.file_type().is_ok_and(|kind| kind.is_file());
            let new = !found.iter().any(|(_, other, _)| *other == name);
            if plain && new && name.ends_with(".log") {
                let time = entry.metadata().and_then(|m| m.modified()).ok();
                found.push((time, name, entry.path()));
            }
        }
    }
    found.sort_by_key(|file| std::cmp::Reverse(file.0));
    found.into_iter().map(|(_, name, path)| (name, path)).collect()
}

pub fn read(name: Option<&str>, want: &Want) -> Result<String> {
    const SIDE: [&str; 3] = ["panic.log", "freeze.log", "xwayland.log"];
    let files = files();
    let Some(first) = files.first() else {
        refuse!("no jff logs in ~/jff-logs or ~/.local/state/jff-wm");
    };
    let names = || files.iter().map(|file| file.0.as_str());
    let main = files.iter().find(|file| !SIDE.contains(&file.0.as_str()));
    let (name, path) = match name {
        None => main.unwrap_or(first),
        Some(name) => match files.iter().find(|file| file.0 == name) {
            Some(file) => file,
            None => {
                refuse!("no log {name:?}, there are: {}", names().collect::<Vec<_>>().join(", "))
            }
        },
    };
    let others: Vec<_> = names().filter(|other| other != name).take(6).collect();
    Ok(format!("{name}, others: {}\n{}", others.join(", "), tail(path, want)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn short(text: &str, want: Want) -> String {
        tidy(text.lines().map(str::to_string), &want)
    }

    const LOG: &str = "\
2026-12-27T12:00:01.123456Z  INFO jff: \x1b[32mwindow 1\x1b[0m opened
2026-12-27T12:00:02.123456Z  INFO jff: window 22 opened
2026-12-27T12:00:03.123456Z  WARN smithay::backend::egl: whatever
2026-12-27T12:00:04.123456Z  INFO jff: done

";

    #[test]
    fn the_same_thing_is_one_line() {
        let want = "last 2 of 4 lines\n12:00:02.123 INFO jff: window 22 opened [x2]\n12:00:04.123 INFO jff: done";
        assert_eq!(short(LOG, Want::last(9)), want);
        assert_eq!(short(LOG, Want::last(1)), "last 1 of 4 lines\n12:00:04.123 INFO jff: done");
    }

    #[test]
    fn what_is_asked_for_is_shown() {
        let want = Want { contains: Some("SMITHAY"), lines: 9, full: false };
        assert!(short(LOG, want).contains("whatever"));
        let full = short(LOG, Want { contains: None, lines: 9, full: true });
        assert!(full.starts_with("last 4 of 4 lines\n2026-12-27T12:00:01.123456Z  INFO"));
    }

    #[test]
    fn long_lines_are_cut_between_letters() {
        let out = short(&"ã".repeat(500), Want::last(3));
        assert!(out.ends_with("ã [cut]") && out.chars().count() < 340);
    }
}
