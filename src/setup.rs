//! `install`, `uninstall` and `check`.

use std::fs;

use serde_json::{json, Value};

use crate::logs::{self, Want};
use crate::{folder, jff, refuse, run, test_jff, wayland, Result};

/// Puts the server in the config of Claude Desktop, or takes it out.
pub fn configure(add: bool) -> Result<()> {
    let path = folder("XDG_CONFIG_HOME", ".config").join("Claude/claude_desktop_config.json");
    let old = fs::read_to_string(&path).unwrap_or_default();
    let config = if old.trim().is_empty() { Ok(json!({})) } else { serde_json::from_str(&old) };
    let mut config = match config {
        Ok(Value::Object(config)) => config,
        _ => refuse!("{} is not what it should be, nothing changed", path.display()),
    };
    let servers = config.entry("mcpServers").or_insert_with(|| json!({}));
    let Some(servers) = servers.as_object_mut() else {
        refuse!("{} is not what it should be, nothing changed", path.display());
    };
    if add {
        servers.insert("jff".into(), json!({ "command": std::env::current_exe()? }));
    } else if servers.shift_remove("jff").is_none() {
        println!("It is not in {}", path.display());
        return Ok(());
    }
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    if !old.is_empty() {
        run::replace(&path.with_extension("json.before-jff"), &old)?;
    }
    run::replace(&path, &format!("{}\n", serde_json::to_string_pretty(&config)?))?;
    println!("{} {}", if add { "Added to" } else { "Removed from" }, path.display());
    println!("Now quit Claude Desktop completely and open it again.");
    Ok(())
}

pub fn check() -> Result<()> {
    let mut failed = 0;
    let mut say = |what: &str, done: Result<()>| {
        if let Err(err) = done {
            failed += 1;
            println!("failed  {what}: {}", err.0);
        }
    };
    let socket = jff::find()?;
    for what in jff::queries_without_argument() {
        let reply = jff::query(what, None).and_then(|reply| {
            let reply: Value = serde_json::from_str(&reply)?;
            if reply["ok"].as_bool() == Some(false) {
                refuse!("{}", reply["error"].as_str().unwrap_or("jff said no"));
            }
            Ok(())
        });
        say(what, reply);
    }
    say("protocols", wayland::report(Some("firefox"), true).map(drop));
    say("log", logs::read(None, &Want::last(5)).map(drop));
    println!("jff at {}", socket.display());
    for name in test_jff::needs() {
        println!("not installed: {name}, some tools need it");
    }
    if failed > 0 {
        refuse!("{failed} failed.");
    }
    println!("All good.");
    Ok(())
}
