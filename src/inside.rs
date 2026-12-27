//! Files and sockets the sandbox made. What runs in there can put a link in their place, so none
//! is followed: it would lead out to the user's own.

use std::ffi::CString;
use std::fs::File;
use std::io::Read;
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::FileTypeExt;
use std::os::unix::net::UnixStream;
use std::path::Path;

use crate::{refuse, Result};

/// `path` in the folder `root`, without a link or a way out on the way.
fn open(root: &Path, path: &Path, flags: i32) -> Result<File> {
    let root = File::open(root)?;
    let path = CString::new(path.as_os_str().as_bytes())?;
    // SAFETY: all zeros is a fine open_how.
    let mut how: libc::open_how = unsafe { std::mem::zeroed() };
    // without O_NONBLOCK a pipe would wait for its other end, O_PATH opens nothing
    let wait = if flags & libc::O_PATH == 0 { libc::O_NONBLOCK } else { 0 };
    how.flags = (flags | libc::O_CLOEXEC | wait) as u64;
    how.mode = if flags & libc::O_CREAT != 0 { 0o600 } else { 0 };
    how.resolve = libc::RESOLVE_BENEATH | libc::RESOLVE_NO_SYMLINKS;
    // SAFETY: the pointers are good for the call, and the descriptor is checked and new.
    unsafe {
        let size = size_of::<libc::open_how>();
        let fd = libc::syscall(libc::SYS_openat2, root.as_raw_fd(), path.as_ptr(), &how, size);
        if fd < 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(File::from_raw_fd(fd as RawFd))
    }
}

pub fn file(root: &Path, path: &Path) -> Result<File> {
    let file = open(root, path, libc::O_RDONLY)?;
    if !file.metadata()?.is_file() {
        refuse!("{} is not a file", path.display());
    }
    Ok(file)
}

pub fn read(root: &Path, path: &Path) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    file(root, path)?.read_to_end(&mut data)?;
    Ok(data)
}

pub fn text(root: &Path, name: &str) -> String {
    String::from_utf8_lossy(&read(root, name.as_ref()).unwrap_or_default()).into_owned()
}

/// An error when there is something already.
pub fn create(root: &Path, name: &str) -> Result<File> {
    open(root, name.as_ref(), libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL)
}

pub fn connect(root: &Path, path: &Path) -> Result<UnixStream> {
    let socket = open(root, path, libc::O_PATH)?;
    if !socket.metadata()?.file_type().is_socket() {
        refuse!("{} is not a socket", path.display());
    }
    Ok(UnixStream::connect(format!("/proc/self/fd/{}", socket.as_raw_fd()))?)
}

/// The same for the path of a socket right in a folder of ours.
pub fn connect_to(socket: &Path) -> Result<UnixStream> {
    match (socket.parent(), socket.file_name()) {
        (Some(root), Some(name)) => connect(root, name.as_ref()),
        _ => refuse!("{} is not a socket", socket.display()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use std::os::unix::net::UnixListener;

    #[test]
    fn links_lead_nowhere() {
        let dir = std::env::temp_dir().join(format!("jff-mcp-test-{}", std::process::id()));
        let root = dir.join("root");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(dir.join("secret"), "no").unwrap();
        std::fs::write(root.join("sub/fine"), "yes").unwrap();
        symlink(dir.join("secret"), root.join("link")).unwrap();
        symlink(&dir, root.join("out")).unwrap();
        symlink(dir.join("new"), root.join("dangling")).unwrap();
        let _outside = UnixListener::bind(dir.join("socket")).unwrap();
        let _within = UnixListener::bind(root.join("socket")).unwrap();
        symlink(dir.join("socket"), root.join("other")).unwrap();

        assert_eq!(read(&root, "sub/fine".as_ref()).unwrap(), b"yes");
        for path in ["link", "out/secret", "../secret", "sub/../../secret", "sub", "socket"] {
            assert!(read(&root, path.as_ref()).is_err(), "{path}");
        }
        assert!(read(&root, &dir.join("secret")).is_err());
        assert!(create(&root, "dangling").is_err() && !dir.join("new").exists());
        assert!(create(&root, "new").is_ok() && create(&root, "new").is_err());
        assert!(connect_to(&root.join("socket")).is_ok());
        assert!(connect_to(&root.join("other")).is_err());
        assert!(connect(&root, "out/socket".as_ref()).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
