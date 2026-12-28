//! The AI desktop: the test jff, but with internet, a home folder that stays and the folders the
//! user shared. Only the user turns it on and shares, in a terminal.

use std::fs;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::logs::{self, Want};
use crate::{folder, home, refuse, run, test_jff, Refused, Result};

/// Where the name server is in there. pasta passes it on to the one of the system.
const NAME_SERVER: &str = "169.254.1.1";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shared {
    pub path: PathBuf,
    pub write: bool,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Desktop {
    pub on: bool,
    pub folders: Vec<Shared>,
}

fn file() -> PathBuf {
    folder("XDG_CONFIG_HOME", ".config").join("jff-mcp/desktop.json")
}

/// Its home folder.
pub fn own_home() -> PathBuf {
    folder("XDG_DATA_HOME", ".local/share").join("jff-mcp/desktop")
}

/// The home folder, and the lock on it: a browser does not work twice in one home. Whoever has the
/// lock open has it, so the sandbox gets it and it is free when that ends.
pub fn take_home() -> Result<(PathBuf, fs::File)> {
    let path = own_home();
    fs::DirBuilder::new().recursive(true).mode(0o700).create(&path)?;
    let lock = fs::File::create(path.with_extension("lock"))?;
    // the last one may still be on its way out
    let end = Instant::now() + Duration::from_secs(3);
    while lock.try_lock().is_err() {
        if Instant::now() > end {
            refuse!("the AI desktop is open already, by another AI app. There is only one");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok((path, lock))
}

impl Desktop {
    pub fn load() -> Result<Self> {
        match fs::read_to_string(file()) {
            Ok(text) => serde_json::from_str(&text)
                .map_err(|err| Refused(format!("{}: {err}", file().display()))),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(err) => Err(err.into()),
        }
    }

    fn save(&self) -> Result<()> {
        if let Some(folder) = file().parent() {
            fs::create_dir_all(folder)?;
        }
        run::replace(&file(), &format!("{}\n", serde_json::to_string_pretty(self)?))
    }

    /// The shared folders that are still what they were when the user shared them.
    pub fn there(&self) -> impl Iterator<Item = &Shared> {
        self.folders.iter().filter(|shared| {
            may_be_shared(&shared.path, &home()).is_ok_and(|path| path == shared.path)
        })
    }
}

pub fn is_on() -> bool {
    Desktop::load().is_ok_and(|desktop| desktop.on)
}

pub fn list(folders: impl Iterator<Item = Shared>) -> String {
    let line = |shared: Shared| {
        let how = if shared.write { "" } else { " (read only)" };
        format!("  {}{how}", shared.path.display())
    };
    let lines: Vec<_> = folders.map(line).collect();
    if lines.is_empty() {
        return "No folder is shared.".into();
    }
    format!("Shared folders:\n{}", lines.join("\n"))
}

/// The real path of a folder, unless it holds more than somebody would want to share.
fn may_be_shared(path: &Path, home: &Path) -> Result<PathBuf> {
    const SYSTEM: [&str; 14] = [
        "/bin", "/boot", "/dev", "/etc", "/lib", "/lib64", "/proc", "/root", "/run", "/sbin",
        "/sys", "/tmp", "/usr", "/var",
    ];
    let path = path.canonicalize().map_err(|err| Refused(format!("{}: {err}", path.display())))?;
    let home = home.canonicalize()?;
    if !path.is_dir() {
        refuse!("{} is not a folder", path.display());
    }
    if home.starts_with(&path) {
        refuse!("{} has your whole home folder in it, share a folder of it", path.display());
    }
    if let Ok(within) = path.strip_prefix(&home) {
        if within.iter().any(|name| name.to_string_lossy().starts_with('.')) {
            refuse!("{} is hidden, such folders hold logins and settings", path.display());
        }
    } else if SYSTEM.iter().any(|name| path.starts_with(name)) && !path.starts_with("/run/media") {
        refuse!("{} belongs to the system", path.display());
    }
    Ok(path)
}

fn show(desktop: &Desktop) {
    if !desktop.on {
        println!("The AI desktop is off.");
        return;
    }
    println!(
        "The AI desktop is on. What runs in it has internet and can send away what it can read."
    );
    println!("{}", list(desktop.folders.iter().cloned()));
    println!("Its home folder: {}", own_home().display());
}

pub fn command(words: &[&str]) -> Result<()> {
    let mut desktop = Desktop::load()?;
    match words {
        ["desktop"] => {
            show(&desktop);
            return Ok(());
        }
        ["desktop", "on"] => {
            if !run::exists("pasta") {
                refuse!("the package `passt` is needed for its internet");
            }
            desktop.on = true;
        }
        ["desktop", "off"] => desktop.on = false,
        ["share", path] | ["share", "--write", path] => {
            let path = may_be_shared(Path::new(path), &home())?;
            desktop.folders.retain(|shared| shared.path != path);
            desktop.folders.push(Shared { path, write: words.len() == 3 });
        }
        ["unshare", path] => {
            // it may be gone by now
            let path = Path::new(path);
            let path = path.canonicalize().or_else(|_| std::path::absolute(path))?;
            let before = desktop.folders.len();
            desktop.folders.retain(|shared| shared.path != path);
            if desktop.folders.len() == before {
                refuse!("{} is not shared", path.display());
            }
        }
        _ => refuse!("see jff-mcp --help"),
    }
    desktop.save()?;
    show(&desktop);
    println!("This counts from the next start of the AI desktop.");
    Ok(())
}

/// Lets `/etc/resolv.conf` in the sandbox point to [`NAME_SERVER`].
pub fn add_name_server(bwrap: &mut Command, dir: &Path) -> Result<()> {
    let file = dir.join("resolv.conf");
    fs::write(&file, format!("nameserver {NAME_SERVER}\n"))?;
    // often a link into /run, which is empty in there
    let real = fs::canonicalize("/etc/resolv.conf");
    let place = real.unwrap_or_else(|_| "/etc/resolv.conf".into());
    bwrap.arg("--ro-bind").arg(file).arg(place);
    Ok(())
}

/// Starts `sandbox` with a network of its own. The internet and the network at home are in it,
/// but not what listens on this computer, nor X11 and others with a socket without a file.
/// Returns the sandbox and what connects it.
pub fn start(sandbox: &Command, dir: &Path) -> Result<[Child; 2]> {
    if !run::exists("pasta") {
        refuse!("the package `passt` is needed for the internet of the AI desktop");
    }
    let (mut ours, theirs) = UnixStream::pair()?;
    ours.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut command = Command::new("/proc/self/exe");
    command.arg("in-network").arg(sandbox.get_program()).args(sandbox.get_args());
    command.stdin(OwnedFd::from(theirs));
    let log = fs::File::options().append(true).open(test_jff::sandbox_log())?;
    command.stdout(log.try_clone()?).stderr(log);
    let mut child = command.spawn()?;
    // its copy of `theirs`, or a child that died would never be noticed
    drop(command);
    let done = connect(&mut ours, child.id(), dir);
    if done.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    done.map(|pasta| [child, pasta])
}

fn connect(child: &mut UnixStream, pid: u32, dir: &Path) -> Result<Child> {
    let mut byte = [0];
    child
        .read_exact(&mut byte)
        .map_err(|err| Refused(format!("no network of its own could be made: {err}")))?;
    let mut pasta = Command::new("pasta");
    pasta.args(["--config-net", "--quiet", "--no-map-gw", "--dns-forward", NAME_SERVER]);
    // no port of the computer in there, and none of there on the computer
    pasta.args(["-t", "none", "-u", "none", "-T", "none", "-U", "none"]);
    // the file is written when all is set up
    let ready = dir.join("pasta.pid");
    pasta.arg("--foreground").arg("--pid").arg(&ready).arg(pid.to_string());
    let log = fs::File::options().append(true).open(test_jff::sandbox_log())?;
    pasta.stdin(Stdio::null()).stdout(log.try_clone()?).stderr(log);
    let mut pasta = pasta.spawn()?;
    let end = Instant::now() + Duration::from_secs(15);
    while fs::read(&ready).map_or(true, |pid| pid.is_empty()) {
        if !matches!(pasta.try_wait(), Ok(None)) || Instant::now() > end {
            let _ = pasta.kill();
            let _ = pasta.wait();
            let log = logs::tail(&test_jff::sandbox_log(), &Want::last(10));
            refuse!("pasta could not connect the AI desktop:\n{log}");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    child.write_all(&byte)?;
    Ok(pasta)
}

/// In the child of [`start`]: makes the network, waits until it is connected and becomes the
/// sandbox.
pub fn in_network(command: &[&str]) -> Result<()> {
    let [program, args @ ..] = command else {
        refuse!("nothing to run");
    };
    // SAFETY: plain calls without pointers, checked, and there is only this thread.
    let (uid, gid) = unsafe {
        libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
        let ids = (libc::getuid(), libc::getgid());
        if libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNET) != 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        ids
    };
    fs::write("/proc/self/setgroups", "deny")?;
    fs::write("/proc/self/uid_map", format!("{uid} {uid} 1"))?;
    fs::write("/proc/self/gid_map", format!("{gid} {gid} 1"))?;
    // SAFETY: the other end is what `start` put there, and nothing else uses it.
    let mut parent = UnixStream::from(unsafe { OwnedFd::from_raw_fd(0) });
    parent.write_all(b".")?;
    parent.read_exact(&mut [0])?;
    let null = fs::File::open("/dev/null")?;
    // SAFETY: both are open. It takes the place of `parent`, which must not be closed again.
    unsafe { libc::dup2(null.as_raw_fd(), 0) };
    std::mem::forget(parent);
    Err(Command::new(program).args(args).exec().into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn not_every_folder_may_be_shared() {
        let top =
            std::env::current_dir().unwrap().join(format!("target/share-{}", std::process::id()));
        let home = top.join("me");
        for name in ["Art/deer", ".ssh", "Art/.git"] {
            fs::create_dir_all(home.join(name)).unwrap();
        }
        std::os::unix::fs::symlink(home.join(".ssh"), home.join("harmless")).unwrap();
        fs::write(home.join("file"), "").unwrap();
        let share = |path: &str| may_be_shared(&home.join(path), &home);
        let real = home.canonicalize().unwrap();
        assert_eq!(share("Art").unwrap(), real.join("Art"));
        assert_eq!(share("Art/deer/..").unwrap(), real.join("Art"));
        for path in ["", "..", "/", ".ssh", "Art/.git", "harmless", "file", "none", "/etc", "/usr"]
        {
            assert!(share(path).is_err(), "{path}");
        }
        fs::remove_dir_all(top).unwrap();
    }
}
