//! The real session, after the user allowed it in the popup of jff.

use std::thread::sleep;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::jff::{self, Jff};
use crate::ui::Ui;
use crate::{refuse, steps, Refused, Result};

/// Some apps give a tool a minute.
const WAIT: Duration = Duration::from_secs(50);

#[derive(Default)]
pub struct Control {
    asked: bool,
    ui: Option<Ui>,
}

impl Drop for Control {
    /// The AI app is gone, and with it who asked.
    fn drop(&mut self) {
        if self.asked {
            let _ = self.stop();
        }
    }
}

fn state(reply: &Value) -> &str {
    reply["state"].as_str().unwrap_or_default()
}

/// Whether the user allowed it, and it is not over.
pub fn is_on() -> bool {
    let reply = jff::find().and_then(|socket| jff::ask(&socket, "control-status"));
    reply.is_ok_and(|reply| state(&reply) == "on")
}

impl Control {
    /// Asks on the screen and waits for the answer.
    pub fn ask(&mut self, name: &str, minutes: u64) -> Result<String> {
        let socket = jff::find()?;
        let line = format!("control-ask {} {minutes}", name.replace('\n', " "));
        let mut reply =
            jff::ask(&socket, &line).map_err(|err| match err.0.contains("unknown command") {
                true => Refused("this jff is too old for it, update it".into()),
                false => err,
            })?;
        self.asked = true;
        let end = Instant::now() + WAIT;
        while state(&reply) == "asking" {
            if Instant::now() > end {
                return Ok("The user has not answered yet, call this again to wait on.".into());
            }
            sleep(Duration::from_millis(200));
            reply = jff::ask(&socket, "control-status")?;
        }
        if state(&reply) != "on" {
            refuse!("not allowed: {}", reply["ended"].as_str().unwrap_or("no answer"));
        }
        let left = reply["seconds"].as_u64().unwrap_or(0);
        Ok(format!("Allowed, for {} min {} s.", left / 60, left % 60))
    }

    pub fn stop(&mut self) -> Result<String> {
        self.asked = false;
        self.ui = None;
        jff::ask(&jff::find()?, "control-stop")?;
        Ok("Done.".into())
    }

    pub fn steps(&mut self, steps: &[&str]) -> Result<String> {
        if !is_on() {
            refuse!("the user has not allowed it, use jff_control first");
        }
        let mut jff = || Ok(Jff { socket: jff::find()?, real: true });
        steps::run(steps, &mut self.ui, &mut jff, Ui::of_session)
    }
}
