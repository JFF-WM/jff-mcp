//! Which protocols jff offers, typing what no key is for, and pictures of a monitor.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::fs::FileExt;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use image::RgbImage;

use crate::{inside, jff, refuse, run, Refused, Result};

type Globals = BTreeMap<String, u32>;

fn word(data: &[u8], at: usize) -> Option<u32> {
    let bytes = data.get(at..at + 4)?;
    Some(u32::from_ne_bytes(bytes.try_into().ok()?))
}

/// A connection to jff, just enough of one for what is needed here.
struct Wire {
    stream: UnixStream,
    data: Vec<u8>,
}

impl Wire {
    fn connect(display: &Path) -> Result<Self> {
        let stream = inside::connect_to(display)?;
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        Ok(Self { stream, data: Vec::new() })
    }

    fn send(&mut self, object: u32, request: u32, args: &[u32]) -> Result<()> {
        Ok(self.stream.write_all(&message(object, request, args))?)
    }

    /// The next event: whose, which one and what is in it.
    fn event(&mut self) -> Result<(u32, u32, Vec<u8>)> {
        let mut part = [0; 65536];
        loop {
            if let (Some(object), Some(head)) = (word(&self.data, 0), word(&self.data, 4)) {
                let size = (head >> 16) as usize;
                if size < 8 {
                    refuse!("jff sent something odd");
                }
                if self.data.len() >= size {
                    let body = self.data.drain(..size).skip(8).collect();
                    return Ok((object, head & 0xffff, body));
                }
            }
            let count = self.stream.read(&mut part)?;
            if count == 0 {
                refuse!("jff closed the connection");
            }
            self.data.extend_from_slice(&part[..count]);
        }
    }

    /// The registry: number, name and version. Takes the ids 2 and 3.
    fn globals(&mut self) -> Result<Vec<(u32, String, u32)>> {
        self.send(DISPLAY, GET_REGISTRY, &[2])?;
        self.send(DISPLAY, SYNC, &[3])?;
        let mut found = Vec::new();
        loop {
            match self.event()? {
                (3, ..) => return Ok(found),
                (2, 0, body) => {
                    let length = word(&body, 4).unwrap_or(0) as usize;
                    let name = body.get(8..(7 + length).max(8)).unwrap_or_default();
                    let version = word(&body, body.len().saturating_sub(4)).unwrap_or(0);
                    let number = word(&body, 0).unwrap_or(0);
                    found.push((number, String::from_utf8_lossy(name).into_owned(), version));
                }
                _ => {}
            }
        }
    }

    /// Version 1 of the first global with this name.
    fn bind(&mut self, globals: &[(u32, String, u32)], name: &str, id: u32) -> Result<()> {
        let Some((number, ..)) = globals.iter().find(|(_, known, _)| known == name) else {
            refuse!("jff does not offer {name}");
        };
        self.bind_number(*number, name, 1, id)
    }

    fn bind_number(&mut self, number: u32, name: &str, version: u32, id: u32) -> Result<()> {
        let mut padded = name.as_bytes().to_vec();
        padded.resize((name.len() + 1).next_multiple_of(4), 0);
        let mut args = vec![number, name.len() as u32 + 1];
        args.extend((0..padded.len() / 4).filter_map(|at| word(&padded, at * 4)));
        args.extend([version, id]);
        self.send(2, 0, &args)
    }
}

const DISPLAY: u32 = 1;
const SYNC: u32 = 0;
const GET_REGISTRY: u32 = 1;

fn message(object: u32, request: u32, args: &[u32]) -> Vec<u8> {
    let size = 8 + 4 * args.len() as u32;
    let head = [object, size << 16 | request];
    head.iter().chain(args).flat_map(|word| word.to_ne_bytes()).collect()
}

/// Name and version of everything in the registry.
fn globals_of(display: &str) -> Result<Globals> {
    let globals = Wire::connect(&jff::runtime_dir().join(display))?.globals()?;
    Ok(globals.into_iter().map(|(_, name, version)| (name, version)).collect())
}

/// The keys that type letters, digits and signs, as some apps go by the place of a key.
const KEYS: [std::ops::RangeInclusive<u32>; 4] = [2..=13, 16..=27, 30..=41, 43..=53];
const TAB: u32 = 15;
const RETURN: u32 = 28;

/// Types what the keyboard layout has no keys for, on a keyboard made for this text.
pub fn type_any(display: &Path, text: &str) -> Result<()> {
    let free: Vec<u32> = KEYS.into_iter().flatten().collect();
    let mut rest = text.chars().peekable();
    while rest.peek().is_some() {
        let (mut letters, mut presses) = (Vec::new(), Vec::new());
        while let Some(&letter) = rest.peek() {
            presses.push(match letter {
                '\n' => RETURN,
                '\t' => TAB,
                _ => {
                    let at = letters.iter().position(|known| *known == letter);
                    let at = at.unwrap_or(letters.len());
                    let Some(key) = free.get(at) else { break };
                    if at == letters.len() {
                        letters.push(letter);
                    }
                    *key
                }
            });
            rest.next();
        }
        let keys = free.iter().zip(&letters);
        let mut keys: Vec<_> =
            keys.map(|(key, letter)| (*key, format!("U{:04X}", u32::from(*letter)))).collect();
        keys.extend([(TAB, "Tab".into()), (RETURN, "Return".into())]);
        type_with(display, &keymap(&keys), &presses)?;
    }
    Ok(())
}

fn keymap(keys: &[(u32, String)]) -> String {
    let codes: String = keys.iter().map(|(key, _)| format!("<K{key}> = {};", key + 8)).collect();
    let symbols: String =
        keys.iter().map(|(key, symbol)| format!("key <K{key}> {{[ {symbol} ]}};")).collect();
    format!(
        "xkb_keymap {{ xkb_keycodes \"text\" {{ minimum = 8; maximum = 255; {codes} }}; \
         xkb_types \"text\" {{ include \"complete\" }}; \
         xkb_compatibility \"text\" {{ include \"complete\" }}; \
         xkb_symbols \"text\" {{ {symbols} }}; }};\0"
    )
}

fn type_with(display: &Path, keymap: &str, presses: &[u32]) -> Result<()> {
    const MANAGER: &str = "zwp_virtual_keyboard_manager_v1";
    let mut wire = Wire::connect(display)?;
    let globals = wire.globals()?;
    wire.bind(&globals, "wl_seat", 4)?;
    wire.bind(&globals, MANAGER, 5)?;
    wire.send(5, 0, &[4, 6])?;
    let mut file = memory()?;
    file.write_all(keymap.as_bytes())?;
    // keymap: format 1 is xkb, the descriptor goes beside it
    send_with(&wire.stream, &message(6, 0, &[1, keymap.len() as u32]), &file)?;
    let start = Instant::now();
    for key in presses {
        for down in [1, 0] {
            wire.send(6, 1, &[start.elapsed().as_millis() as u32, *key, down])?;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    wire.send(DISPLAY, SYNC, &[7])?;
    loop {
        match wire.event()? {
            (7, ..) => return Ok(()),
            (DISPLAY, 0, body) => {
                refuse!("jff refused it: {}", why(&body))
            }
            _ => {}
        }
    }
}

/// A file that is only in memory.
fn memory() -> Result<File> {
    // SAFETY: a plain call, and what it returns is checked and nobody else's.
    unsafe {
        let fd = libc::memfd_create(c"jff-mcp".as_ptr(), libc::MFD_CLOEXEC);
        if fd < 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(File::from_raw_fd(fd))
    }
}

fn why(error: &[u8]) -> String {
    let text = error.get(12..).unwrap_or_default();
    String::from_utf8_lossy(text).trim_end_matches('\0').into()
}

/// What is on a monitor, the first one without a name. jff turns it upright itself.
pub fn picture(display: &Path, monitor: Option<&str>) -> Result<RgbImage> {
    const MANAGER: &str = "zwlr_screencopy_manager_v1";
    const SHM: u32 = 4;
    const COPY: u32 = 5;
    const OUTPUTS: u32 = 6;
    let mut wire = Wire::connect(display)?;
    let globals = wire.globals()?;
    wire.bind(&globals, "wl_shm", SHM)?;
    wire.bind(&globals, MANAGER, COPY)?;
    let outputs = globals.iter().filter(|(_, name, _)| name == "wl_output");
    // new ids have to come without a gap
    let synced = OUTPUTS + outputs.clone().count() as u32;
    let [frame, pool, buffer] = [1, 2, 3].map(|n| synced + n);
    for ((number, name, version), id) in outputs.zip(OUTPUTS..) {
        // 4 is the first that tells the name
        wire.bind_number(*number, name, (*version).min(4), id)?;
    }
    wire.send(DISPLAY, SYNC, &[synced])?;
    let mut output = monitor.is_none().then_some(OUTPUTS);
    loop {
        match wire.event()? {
            (id, ..) if id == synced => break,
            (DISPLAY, 0, body) => refuse!("jff refused it: {}", why(&body)),
            (id, 4, body) if (OUTPUTS..synced).contains(&id) => {
                let length = word(&body, 0).unwrap_or(0) as usize;
                let name = body.get(4..(3 + length).max(4));
                if name.is_some_and(|name| Some(name) == monitor.map(str::as_bytes)) {
                    output = Some(id);
                }
            }
            _ => {}
        }
    }
    let Some(output) = output else {
        refuse!("no monitor {:?}", monitor.unwrap_or_default());
    };
    wire.send(COPY, 0, &[frame, 0, output])?;
    let mut shape = None;
    loop {
        match (wire.event()?, &shape) {
            ((id, 0, body), None) if id == frame => {
                let part = |at: usize| word(&body, at * 4).unwrap_or(0);
                let (format, width, height, stride) = (part(0), part(1), part(2), part(3));
                let fine = (1..=32768).contains(&width) && (1..=32768).contains(&height);
                if !fine || format > 1 || stride != width * 4 {
                    refuse!("jff gives a picture of an unknown kind");
                }
                let size = stride as u64 * height as u64;
                let Ok(length) = i32::try_from(size) else {
                    refuse!("the picture is too big");
                };
                let file = memory()?;
                file.set_len(size)?;
                send_with(&wire.stream, &message(SHM, 0, &[pool, length as u32]), &file)?;
                wire.send(pool, 0, &[buffer, 0, width, height, stride, format])?;
                wire.send(frame, 0, &[buffer])?;
                shape = Some((file, width, height, size));
            }
            ((id, 2, _), Some((file, width, height, size))) if id == frame => {
                let mut data = vec![0; *size as usize];
                file.read_exact_at(&mut data, 0)?;
                let data = data.chunks_exact(4).flat_map(|dot| [dot[2], dot[1], dot[0]]).collect();
                let picture = RgbImage::from_raw(*width, *height, data);
                return picture.ok_or_else(|| Refused("the picture is not whole".into()));
            }
            ((id, 3, _), _) if id == frame => {
                refuse!("jff gave no picture, the monitor may be off")
            }
            ((DISPLAY, 0, body), _) => refuse!("jff refused it: {}", why(&body)),
            _ => {}
        }
    }
}

fn send_with(stream: &UnixStream, bytes: &[u8], file: &File) -> Result<()> {
    let mut part = libc::iovec { iov_base: bytes.as_ptr() as *mut _, iov_len: bytes.len() };
    // u64 for the alignment of cmsghdr
    let mut control = [0_u64; 8];
    // SAFETY: all it points to lives until after the call, and `control` has room for one
    // descriptor.
    let sent = unsafe {
        let mut head: libc::msghdr = std::mem::zeroed();
        head.msg_iov = &mut part;
        head.msg_iovlen = 1;
        head.msg_control = control.as_mut_ptr().cast();
        head.msg_controllen = libc::CMSG_SPACE(size_of::<RawFd>() as u32) as _;
        let first = libc::CMSG_FIRSTHDR(&head);
        (*first).cmsg_level = libc::SOL_SOCKET;
        (*first).cmsg_type = libc::SCM_RIGHTS;
        (*first).cmsg_len = libc::CMSG_LEN(size_of::<RawFd>() as u32) as _;
        libc::CMSG_DATA(first).cast::<RawFd>().write_unaligned(file.as_raw_fd());
        libc::sendmsg(stream.as_raw_fd(), &head, libc::MSG_NOSIGNAL)
    };
    if sent != bytes.len() as isize {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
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
