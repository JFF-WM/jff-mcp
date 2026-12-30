//! Using the apps in a jff, step by step.

use std::thread::sleep;
use std::time::Duration;

use crate::jff::{self, Jff};
use crate::ui::{self, Ui};
use crate::{refuse, Result};

/// Requests whose answer is worth reading.
const READS: &[&str] = &[
    "windows",
    "status",
    "focused",
    "window-info",
    "outputs",
    "workspaces",
    "containers",
    "stats",
    "layer-all",
    "cursor-position",
    "hwga",
    "zoom",
    "theme",
    "hotkeys",
];

/// `jff` is asked for before each step, it may be gone by then. `connect` is for the first step
/// that needs what is on the windows.
pub fn run(
    steps: &[&str],
    ui: &mut Option<Ui>,
    jff: &mut dyn FnMut() -> Result<Jff>,
    connect: impl Fn() -> Result<Ui>,
) -> Result<String> {
    let mut out = Vec::new();
    let mut left = 30_000;
    for step in steps.iter().map(|step| step.trim()) {
        if step.contains('\n') {
            refuse!("one request a step");
        }
        let words: Vec<_> = step.split_whitespace().collect();
        if let ["wait", time] = words[..] {
            let Ok(time) = time.parse::<u64>() else {
                refuse!("wait needs a number of milliseconds");
            };
            sleep(Duration::from_millis(time.min(left)));
            left -= time.min(left);
            continue;
        }
        let done = jff().and_then(|jff| match by_name(step, &jff, ui, &connect)? {
            Some(said) => Ok((!said.is_empty()).then(|| format!("{step}\n{said}"))),
            None => {
                let reply = jff.talk(step)?;
                let read = words.first().is_some_and(|word| READS.contains(word));
                let tell = read || !reply.contains("\"ok\":true");
                Ok(tell.then(|| format!("{step}\n  {}", jff::brief(&reply))))
            }
        });
        match done {
            Ok(said) => out.extend(said),
            Err(err) => {
                out.push(format!("{step}\n  stopped here: {}", err.0));
                break;
            }
        }
    }
    Ok(if out.is_empty() { "All done.".into() } else { out.join("\n") })
}

/// The steps that go by what is on the windows. None for one that is a request to jff.
fn by_name(
    step: &str,
    jff: &Jff,
    ui: &mut Option<Ui>,
    connect: impl Fn() -> Result<Ui>,
) -> Result<Option<String>> {
    let (word, rest) = step.split_once(' ').unwrap_or((step, ""));
    let rest = rest.trim();
    if !["look", "press", "fill", "type"].contains(&word) {
        return Ok(None);
    }
    if word == "type" {
        ui::type_text(jff, rest)?;
        return Ok(Some(String::new()));
    }
    // it fails without the permission, before anything is read
    jff.ask("ping")?;
    let ui = match ui {
        Some(ui) => ui,
        None => ui.insert(connect()?),
    };
    if word == "look" {
        let Ok(window) = (match rest {
            "" | "all" => Ok(None),
            id => id.parse().map(Some),
        }) else {
            refuse!("look takes a window id, all or nothing");
        };
        return Ok(Some(ui.look(jff, window, rest == "all")?));
    }
    let (what, text) = split_name(rest);
    match word {
        _ if what.is_empty() => refuse!("{word} needs a number or a name"),
        "press" => ui.press(jff, if rest.starts_with('"') { what } else { rest })?,
        _ => ui.fill(jff, what, text)?,
    }
    // the app does something about it now
    sleep(Duration::from_millis(100));
    Ok(Some(String::new()))
}

/// `"Full name" text` or `3 text`.
fn split_name(rest: &str) -> (&str, &str) {
    if let Some((name, text)) = rest.strip_prefix('"').and_then(|rest| rest.split_once('"')) {
        return (name, text.trim_start());
    }
    let (name, text) = rest.split_once(' ').unwrap_or((rest, ""));
    (name, text.trim_start())
}

#[cfg(test)]
mod tests {
    use super::split_name;

    #[test]
    fn a_name_can_have_spaces() {
        assert_eq!(split_name("\"Full name\" Ana Lima"), ("Full name", "Ana Lima"));
        assert_eq!(split_name("3 \"quoted\""), ("3", "\"quoted\""));
        assert_eq!(split_name("City"), ("City", ""));
    }
}
