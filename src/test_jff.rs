//! The test jff: a window with a second jff in a bubblewrap sandbox.

use std::fs::{self, File};
use std::io::Write;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use crate::desktop::{self, Desktop};
use crate::logs::{self, Want};
use crate::ui::{self, Ui};
use crate::{folder, inside, jff, refuse, run, Refused, Result};

/// Each start of the test jff uses up one connection to the jff around it.
const STARTS: usize = 12;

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

fn cache() -> PathBuf {
    folder("XDG_CACHE_HOME", ".cache").join("jff-mcp")
}

/// The sandbox has its `tmp` as /tmp and its `run` as /run/test.
fn dir() -> PathBuf {
    cache().join("test")
}

pub fn sandbox_log() -> PathBuf {
    dir().join("sandbox.log")
}

fn built() -> PathBuf {
    cache().join("target/release")
}

fn build_log() -> PathBuf {
    cache().join("build.log")
}

/// Where the source of jff is, for who works on it.
pub fn source() -> Option<PathBuf> {
    let path = folder("JFF_SOURCE", "Git/jff");
    path.join("Cargo.toml").is_file().then_some(path)
}

/// A bubblewrap with the system's programs and nothing else.
fn sandbox() -> Result<Command> {
    if !run::exists("bwrap") {
        refuse!("bubblewrap is needed: install the package `bubblewrap`");
    }
    let mut bwrap = Command::new("bwrap");
    bwrap.args(["--unshare-all", "--die-with-parent", "--new-session", "--clearenv"]);
    bwrap.args(["--ro-bind", "/usr", "/usr", "--ro-bind", "/etc", "/etc"]);
    for name in ["/bin", "/sbin", "/lib", "/lib32", "/lib64"] {
        if let Ok(to) = fs::read_link(name) {
            bwrap.arg("--symlink").arg(to).arg(name);
        } else if Path::new(name).is_dir() {
            bwrap.args(["--ro-bind", name, name]);
        }
    }
    bwrap.args(["--ro-bind-try", "/opt", "/opt", "--proc", "/proc", "--dev", "/dev"]);
    bwrap.args(["--tmpfs", "/run", "--tmpfs", "/tmp"]);
    Ok(bwrap)
}

fn set_env(bwrap: &mut Command, vars: &[(&str, &str)]) {
    for (name, value) in vars {
        bwrap.args(["--setenv", name, value]);
    }
}

/// How often the test jff ended, it is started again after a crash.
fn deaths() -> usize {
    inside::text(&dir().join("tmp"), "jff.log").matches("== jff ended").count()
}

/// The D-Bus of the sandbox, only with what apps need to tell what is on their windows.
fn write_bus_config(tmp: &Path) -> Result<()> {
    const LAUNCHERS: [&str; 3] = [
        "/usr/lib/at-spi-bus-launcher",
        "/usr/libexec/at-spi-bus-launcher",
        "/usr/lib/at-spi2-core/at-spi-bus-launcher",
    ];
    fs::create_dir_all(tmp.join("bus/services"))?;
    if let Some(launcher) = LAUNCHERS.iter().find(|path| Path::new(path).is_file()) {
        let service = format!(
            "[D-BUS Service]\nName=org.a11y.Bus\n\
             Exec=/usr/bin/env GSETTINGS_BACKEND=memory {launcher}\n"
        );
        fs::write(tmp.join("bus/services/org.a11y.Bus.service"), service)?;
    }
    let config = r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:path=/run/test/bus</listen>
  <servicedir>/tmp/bus/services</servicedir>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
"#;
    Ok(fs::write(tmp.join("bus/config"), config)?)
}

fn png_files(folder: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => png_files(&entry.path(), found),
            Ok(kind) if kind.is_file() && entry.path().extension().is_some_and(|e| e == "png") => {
                found.push(entry.path());
            }
            _ => {}
        }
    }
}

#[derive(Default)]
pub struct TestJff {
    test: Option<Child>,
    /// What connects the AI desktop to the internet.
    network: Option<Child>,
    build: Option<Child>,
    ui: Option<Ui>,
    /// How many commands ran in this one.
    runs: usize,
    /// Where jff saves its screenshots.
    pictures: PathBuf,
}

impl Drop for TestJff {
    fn drop(&mut self) {
        self.stop();
    }
}

impl TestJff {
    fn is_up(&mut self) -> bool {
        self.test.as_mut().is_some_and(|child| matches!(child.try_wait(), Ok(None)))
    }

    fn socket(&mut self) -> Result<PathBuf> {
        if !self.is_up() {
            refuse!("the test jff is not running, use jff_test_start");
        }
        let sockets = jff::sockets(&dir().join("run"));
        let found = sockets.into_iter().find(|path| jff::answers(path));
        found.ok_or_else(|| Refused("the test jff does not answer, see jff_test_log".into()))
    }

    fn wait_for_it(&mut self) -> Result<()> {
        let end = Instant::now() + Duration::from_secs(20);
        while Instant::now() < end && self.is_up() {
            if self.socket().is_ok() {
                return Ok(());
            }
            sleep(Duration::from_millis(200));
        }
        let log = logs::tail(&dir().join("tmp/jff.log"), &Want::last(30));
        let sandbox = logs::tail(&dir().join("sandbox.log"), &Want::last(20));
        refuse!("the test jff did not start:\n{log}\n{sandbox}");
    }

    /// `desktop` is for the AI desktop.
    pub fn start(&mut self, build: Option<&str>, config: &str, desktop: bool) -> Result<String> {
        let shares = match desktop {
            true => Some(Desktop::load()?).filter(|desktop| desktop.on),
            false => None,
        };
        if desktop && shares.is_none() {
            refuse!("the AI desktop is off, only the user can turn it on: `jff-mcp desktop on`");
        }
        let fix = match build.unwrap_or("installed") {
            "installed" => false,
            "fix" => true,
            _ => refuse!("build is `installed` or `fix`"),
        };
        let plain = |name| fs::symlink_metadata(built().join(name)).is_ok_and(|m| m.is_file());
        if fix && !(plain("jff") && plain("jff-keep")) {
            refuse!("nothing is built yet, use jff_test_build");
        }
        let outside = jff::runtime_dir().join(jff::display(&jff::find()?));
        let mut bwrap = sandbox()?;
        self.stop();
        let dir = dir();
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("tmp/home"))?;
        fs::write(dir.join("config.kdl"), config)?;
        fs::DirBuilder::new().mode(0o700).create(dir.join("run"))?;
        write_bus_config(&dir.join("tmp"))?;

        bwrap.arg("--bind").arg(dir.join("tmp")).arg("/tmp");
        bwrap.arg("--bind").arg(dir.join("run")).arg("/run/test");
        bwrap.arg("--ro-bind").arg(std::env::current_exe()?).arg("/run/jff-mcp");
        bwrap.arg("--ro-bind").arg(dir.join("config.kdl")).arg("/run/config.kdl");
        bwrap.args(["--ro-bind", "/sys", "/sys"]);
        bwrap.args(["--ro-bind-try", "/var/cache/fontconfig", "/var/cache/fontconfig"]);
        let devices = fs::read_dir("/dev")?.flatten().map(|entry| entry.path());
        let nvidia = devices.filter(|path| path.to_string_lossy().starts_with("/dev/nvidia"));
        for device in nvidia.chain([PathBuf::from("/dev/dri")]) {
            bwrap.arg("--dev-bind-try").arg(&device).arg(&device);
        }
        let mut path = "/usr/local/bin:/usr/bin:/bin".to_string();
        if fix {
            for name in ["jff", "jff-keep"] {
                bwrap.arg("--ro-bind").arg(built().join(name)).arg(format!("/run/fix/{name}"));
            }
            path = format!("/run/fix:{path}");
        }
        let lang = std::env::var("LANG").unwrap_or_else(|_| "C.UTF-8".into());
        set_env(
            &mut bwrap,
            &[
                ("PATH", &path),
                ("HOME", "/tmp/home"),
                ("XDG_RUNTIME_DIR", "/run/test"),
                ("LANG", &lang),
                ("USER", "test"),
                ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/test/bus"),
                // Firefox, Chromium and Qt only tell what is on their windows when asked to
                ("GNOME_ACCESSIBILITY", "1"),
                ("ACCESSIBILITY_ENABLED", "1"),
                ("QT_LINUX_ACCESSIBILITY_ALWAYS_ON", "1"),
            ],
        );
        self.pictures = dir.join("tmp/home");
        let mut folders = Vec::new();
        if let Some(shares) = &shares {
            bwrap.arg("--share-net");
            desktop::add_name_server(&mut bwrap, &dir)?;
            bwrap.arg("--bind").arg(desktop::make_home()?).arg("/tmp/home");
            // not in the home that stays, they would pile up
            self.pictures = dir.join("pictures");
            fs::create_dir(&self.pictures)?;
            bwrap.arg("--bind").arg(&self.pictures).arg("/tmp/home/Pictures/Screenshots");
            for shared in shares.there() {
                let how = if shared.write { "--bind" } else { "--ro-bind" };
                bwrap.arg(how).arg(&shared.path).arg(&shared.path);
                folders.push(shared.clone());
            }
        }
        // Only connections go in, not the socket.
        let connect = |_| UnixStream::connect(&outside);
        let streams = (0..STARTS).map(connect).collect::<Result<Vec<_>, _>>()?;
        bwrap.args(["/run/jff-mcp", "supervise"]);
        for stream in &streams {
            // SAFETY: the descriptor is open as long as `streams`, and only its flags change.
            unsafe { libc::fcntl(stream.as_raw_fd(), libc::F_SETFD, 0) };
            bwrap.arg(stream.as_raw_fd().to_string());
        }
        let log = File::create(sandbox_log())?;
        bwrap.stdin(Stdio::null()).stdout(log.try_clone()?).stderr(log);
        if desktop {
            let [test, network] = desktop::start(&bwrap, &dir)?;
            (self.test, self.network) = (Some(test), Some(network));
        } else {
            self.test = Some(bwrap.spawn()?);
        }
        drop(streams);
        self.wait_for_it()?;
        let build = if fix { "fix" } else { "installed" };
        if desktop {
            let folders = desktop::list(folders.into_iter());
            return Ok(format!("The AI desktop ({build}) is up, with internet.\n{folders}"));
        }
        Ok(format!("The test jff ({build}) is up."))
    }

    pub fn stop(&mut self) {
        self.ui = None;
        self.runs = 0;
        for mut child in self.test.take().into_iter().chain(self.network.take()) {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    /// As a crash would.
    pub fn kill(&mut self) -> Result<String> {
        self.socket()?;
        let before = deaths();
        inside::create(&dir().join("tmp"), "order")?;
        let end = Instant::now() + Duration::from_secs(5);
        while Instant::now() < end {
            if deaths() > before {
                self.wait_for_it()?;
                return Ok("The test jff was killed and is up again.".into());
            }
            sleep(Duration::from_millis(100));
        }
        refuse!("the test jff did not end");
    }

    fn ui(&mut self) -> Result<&mut Ui> {
        if self.ui.is_none() {
            self.ui = Some(Ui::connect(&dir().join("run"))?);
        }
        self.ui.as_mut().ok_or_else(|| Refused("no D-Bus in the test jff".into()))
    }

    /// The steps that go by what is on the windows. None for one that is a request to jff.
    fn step_by_name(&mut self, step: &str) -> Result<Option<String>> {
        let (word, rest) = step.split_once(' ').unwrap_or((step, ""));
        let rest = rest.trim();
        if !["look", "press", "fill", "type"].contains(&word) {
            return Ok(None);
        }
        let socket = self.socket()?;
        if word == "type" {
            ui::type_text(&socket, rest)?;
            return Ok(Some(String::new()));
        }
        let ui = self.ui()?;
        if word == "look" {
            let Ok(window) = (if rest.is_empty() { Ok(None) } else { rest.parse().map(Some) })
            else {
                refuse!("look takes a window id or nothing");
            };
            return Ok(Some(ui.look(&socket, window)?));
        }
        let (what, text) = split_name(rest);
        match word {
            _ if what.is_empty() => refuse!("{word} needs a number or a name"),
            "press" => ui.press(&socket, if rest.starts_with('"') { what } else { rest })?,
            _ => ui.fill(&socket, what, text)?,
        }
        // the app does something about it now
        sleep(Duration::from_millis(100));
        Ok(Some(String::new()))
    }

    pub fn steps(&mut self, steps: &[&str]) -> Result<String> {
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
            match self.step_by_name(step) {
                Ok(None) => {}
                Ok(Some(said)) => {
                    out.extend((!said.is_empty()).then(|| format!("{step}\n{said}")));
                    continue;
                }
                Err(err) => {
                    out.push(format!("{step}\n  stopped here: {}", err.0));
                    break;
                }
            }
            let reply = self.socket().and_then(|socket| jff::talk(&socket, step));
            match reply {
                Ok(reply) => {
                    let read = words.first().is_some_and(|word| READS.contains(word));
                    if read || !reply.contains("\"ok\":true") {
                        out.push(format!("{step}\n  {}", jff::brief(&reply)));
                    }
                }
                Err(err) => {
                    out.push(format!("{step}\n  stopped here: {}", err.0));
                    break;
                }
            }
        }
        Ok(if out.is_empty() { "All done.".into() } else { out.join("\n") })
    }

    pub fn run(&mut self, command: &str, wait: f64) -> Result<String> {
        let socket = self.socket()?;
        let before = deaths();
        let tmp = dir().join("tmp");
        self.runs += 1;
        let name = format!("run-{}", self.runs);
        inside::create(&tmp, &format!("{name}.sh"))?
            .write_all(format!("{command}\n").as_bytes())?;
        let line = format!("sh /tmp/{name}.sh >/tmp/{name}.log 2>&1; echo $? >/tmp/{name}.exit");
        jff::ask(&socket, &format!("spawn-sh {line}"))?;
        let end = Instant::now() + Duration::from_secs_f64(wait.clamp(0.0, 50.0));
        let ended = || {
            let code = inside::text(&tmp, &format!("{name}.exit"));
            (!code.trim().is_empty()).then(|| code.trim().to_string())
        };
        while ended().is_none() && Instant::now() < end {
            sleep(Duration::from_millis(100));
        }
        let state = ended().map_or("still running".into(), |code| format!("exit {code}"));
        let log = logs::tail(&tmp.join(format!("{name}.log")), &Want::last(25));
        let mut out = format!("{name}: {state}\n{log}");
        if deaths() > before {
            out += "\n\nTHE TEST JFF CRASHED";
            for word in ["panic", "== jff ended"] {
                let want = Want { contains: Some(word), lines: 8, full: false };
                out += &format!("\n{}", logs::tail(&tmp.join("jff.log"), &want));
            }
        }
        Ok(out)
    }

    pub fn log(&self, name: &str, want: &Want) -> Result<String> {
        let number = name.strip_prefix("run-").unwrap_or_default();
        let run = !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit());
        let path = match name {
            "build" => build_log(),
            _ if run || name == "jff" => dir().join(format!("tmp/{name}.log")),
            _ => refuse!("name is jff, build or run-N"),
        };
        Ok(logs::tail(&path, want))
    }

    pub fn screenshot(&mut self, window: Option<u64>) -> Result<Vec<u8>> {
        let socket = self.socket()?;
        if let Some(id) = window {
            let reply = jff::ask(&socket, &format!("window-thumbnail {id} 1600 1200 own"))?;
            let run = dir().join("run");
            let path = Path::new(reply["path"].as_str().unwrap_or_default());
            return inside::read(&run, path.strip_prefix("/run/test")?);
        }
        // Not with grim: a jff in a window says its screen is upside down, and grim turns it.
        let home = self.pictures.clone();
        let pictures = || {
            let mut found = Vec::new();
            png_files(&home, &mut found);
            found
        };
        let before = pictures();
        jff::ask(&socket, "screenshot-fullscreen")?;
        let end = Instant::now() + Duration::from_secs(8);
        while Instant::now() < end {
            for path in pictures().into_iter().filter(|path| !before.contains(path)) {
                let picture = inside::read(&home, path.strip_prefix(&home)?)?;
                if picture.ends_with(b"IEND\xaeB`\x82") {
                    return Ok(picture);
                }
            }
            sleep(Duration::from_millis(100));
        }
        refuse!("the test jff saved no picture");
    }

    pub fn build(&mut self) -> Result<String> {
        if let Some(None) = self.build.as_mut().map(|child| child.try_wait().ok().flatten()) {
            return Ok(self.build_status());
        }
        let Some(source) = source() else {
            refuse!("no jff source in ~/Git/jff or $JFF_SOURCE");
        };
        fs::create_dir_all(cache().join("target"))?;
        let mut bwrap = sandbox()?;
        bwrap.arg("--ro-bind").arg(source).args(["/run/src", "--chdir", "/run/src"]);
        bwrap.arg("--bind").arg(cache().join("target")).arg("/run/target");
        bwrap.args(["--dir", "/run/cargo"]);
        // Only what a build reads: ~/.cargo can hold a login too.
        let cargo = folder("CARGO_HOME", ".cargo");
        for name in ["registry", "git", "bin"] {
            bwrap.arg("--ro-bind-try").arg(cargo.join(name)).arg(format!("/run/cargo/{name}"));
        }
        bwrap.arg("--ro-bind-try").arg(folder("RUSTUP_HOME", ".rustup")).arg("/run/rustup");
        set_env(
            &mut bwrap,
            &[
                ("PATH", "/run/cargo/bin:/usr/local/bin:/usr/bin:/bin"),
                ("HOME", "/tmp"),
                ("CARGO_HOME", "/run/cargo"),
                ("RUSTUP_HOME", "/run/rustup"),
                ("CARGO_TARGET_DIR", "/run/target"),
                ("CARGO_TERM_COLOR", "never"),
            ],
        );
        bwrap.args(["nice", "-n", "19", "cargo", "build"]);
        bwrap.args(["--release", "--locked", "--offline", "--bins"]);
        let log = File::create(build_log())?;
        bwrap.stdin(Stdio::null()).stdout(log.try_clone()?).stderr(log);
        let child = self.build.insert(bwrap.spawn()?);
        if run::wait(child, Duration::from_secs(40)).is_none() {
            return Ok("Building, ask jff_test_build_status.".into());
        }
        Ok(self.build_status())
    }

    pub fn build_status(&mut self) -> String {
        let Some(child) = &mut self.build else {
            return "No build since this MCP server started.".into();
        };
        let (state, lines) = match child.try_wait() {
            Ok(None) => ("Still building.", 5),
            Ok(Some(status)) if status.success() => ("Built.", 5),
            _ => ("The build failed.", 60),
        };
        format!("{state}\n{}", logs::tail(&build_log(), &Want::last(lines)))
    }
}

/// `"Full name" text` or `3 text`.
fn split_name(rest: &str) -> (&str, &str) {
    if let Some((name, text)) = rest.strip_prefix('"').and_then(|rest| rest.split_once('"')) {
        return (name, text.trim_start());
    }
    let (name, text) = rest.split_once(' ').unwrap_or((rest, ""));
    (name, text.trim_start())
}

/// In the sandbox, where a link in the home folder that stays leads nowhere else.
fn write_config() -> Result<()> {
    let config = fs::read("/run/config.kdl")?;
    let folder = Path::new("/tmp/home/.config/jff");
    let file = folder.join("config.kdl");
    if !config.is_empty() || !file.exists() {
        fs::create_dir_all(folder)?;
        fs::write(file, config)?;
    }
    Ok(())
}

/// In the sandbox: runs jff, and again after it was killed.
pub fn supervise(fds: &[&str]) -> Result<()> {
    write_config()?;
    let order = Path::new("/tmp/order");
    // jff and the apps do without it when it is not installed
    let bus = Command::new("dbus-daemon")
        .args(["--config-file=/tmp/bus/config", "--nofork", "--nopidfile"])
        .stdin(Stdio::null())
        .spawn();
    match bus {
        Ok(_) => drop(std::thread::spawn(crate::ui::enable)),
        Err(err) => eprintln!("no D-Bus: {err}"),
    }
    let fds = fds.iter().map(|fd| fd.parse()).collect::<Result<Vec<RawFd>, _>>()?;
    for &fd in &fds {
        // SAFETY: they came in open and are nobody's here. Only the next jff gets its own.
        unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
    }
    for fd in fds {
        // SAFETY: as above, each one is taken once.
        let connection = unsafe { OwnedFd::from_raw_fd(fd) };
        let mut log = File::options().create(true).append(true).open("/tmp/jff.log")?;
        // SAFETY: the descriptor is open, and only its flags change.
        unsafe { libc::fcntl(fd, libc::F_SETFD, 0) };
        let mut child = Command::new("jff")
            .env("WAYLAND_DISPLAY", "outside")
            .env("WAYLAND_SOCKET", fd.to_string())
            .stdin(Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log.try_clone()?)
            .spawn()?;
        drop(connection);
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            if order.exists() {
                fs::remove_file(order)?;
                child.kill()?;
            }
            sleep(Duration::from_millis(50));
        };
        writeln!(log, "== jff ended: {status}")?;
        if status.code().is_some() {
            break;
        }
    }
    Ok(())
}

/// Programs some tools need that are not installed.
pub fn needs() -> Vec<&'static str> {
    ["bwrap", "grim", "notify-send"].into_iter().filter(|name| !run::exists(name)).collect()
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
