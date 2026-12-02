//! Private local sockets for the bridge: Unix domain sockets on Unix and
//! AF_UNIX sockets on Windows, in a directory only the current user can use.

use std::io;
use std::path::Path;

#[cfg(unix)]
pub(super) use std::os::unix::net::{UnixListener as Listener, UnixStream as Stream};
#[cfg(unix)]
pub(super) use tempfile::TempDir as Directory;
#[cfg(windows)]
pub(super) use uds_windows::{UnixListener as Listener, UnixStream as Stream};
#[cfg(windows)]
pub(super) use windows::Directory;

/// Wait up to 40 ms for either connection or the control socket to become readable.
const WAIT_MS: i32 = 40;

/// The bridge needs a pathname that every process can represent and reach.
pub(super) fn directory() -> io::Result<Directory> {
    directory_in(&std::env::temp_dir())
}

#[cfg(unix)]
fn directory_in(root: &Path) -> io::Result<Directory> {
    match make_directory(root) {
        // Custom temporary paths (and some macOS paths) can be longer than
        // a Unix socket's address. Keep the fallback private too.
        Err(error) if error.kind() == io::ErrorKind::InvalidInput && root != Path::new("/tmp") => {
            make_directory(Path::new("/tmp"))
        }
        result => result,
    }
}

#[cfg(unix)]
fn make_directory(root: &Path) -> io::Result<Directory> {
    use std::os::unix::fs::PermissionsExt;
    let directory = tempfile::Builder::new()
        .prefix("rdd-")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in(std::path::absolute(root)?)?;
    fits(directory.path())?;
    Ok(directory)
}

#[cfg(windows)]
fn directory_in(root: &Path) -> io::Result<Directory> {
    let directory = Directory::new(&std::path::absolute(root)?)?;
    fits(directory.path())?;
    Ok(directory)
}

/// Every socket in `directory` must fit a socket address and be Unicode,
/// since Codex receives it inside a `unix://` URL.
fn fits(directory: &Path) -> io::Result<()> {
    let longest = directory.join("control.sock");
    if longest.to_str().is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "codex-live needs a Unicode socket path",
        ));
    }
    #[cfg(unix)]
    std::os::unix::net::SocketAddr::from_pathname(&longest)?;
    // Windows copies the UTF-8 path into a 108-byte `sun_path` with a
    // terminating NUL.
    #[cfg(windows)]
    if longest.as_os_str().len() >= 108 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the temporary directory is too long for a local socket path",
        ));
    }
    Ok(())
}

pub(super) fn wait_for_read(tui: &Stream, server: &Stream, control: &Listener) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        let mut fds = [
            unix::poll_fd(tui.as_raw_fd(), libc::POLLIN),
            unix::poll_fd(server.as_raw_fd(), libc::POLLIN),
            unix::poll_fd(control.as_raw_fd(), libc::POLLIN),
        ];
        unix::poll(&mut fds)
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawSocket;
        windows::poll(&[
            (tui.as_raw_socket(), true),
            (server.as_raw_socket(), true),
            (control.as_raw_socket(), true),
        ])
    }
}

pub(super) fn wait_for_write(stream: &Stream) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        unix::poll(&mut [unix::poll_fd(stream.as_raw_fd(), libc::POLLOUT)])
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawSocket;
        windows::poll(&[(stream.as_raw_socket(), false)])
    }
}

#[cfg(unix)]
mod unix {
    use std::io;

    pub(super) fn poll_fd(fd: libc::c_int, events: libc::c_short) -> libc::pollfd {
        libc::pollfd {
            fd,
            events,
            revents: 0,
        }
    }

    pub(super) fn poll(fds: &mut [libc::pollfd]) -> io::Result<()> {
        // The slice contains live descriptors and remains valid for the call.
        if unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, super::WAIT_MS) } < 0 {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
        Ok(())
    }
}

#[cfg(windows)]
mod windows {
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::{FromRawHandle, OwnedHandle, RawSocket};
    use std::path::{Path, PathBuf};
    use std::ptr;

    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Networking::WinSock::{
        POLLRDNORM, POLLWRNORM, SOCKET_ERROR, WSAGetLastError, WSAPOLLFD, WSAPoll,
    };
    use windows_sys::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
    };
    use windows_sys::Win32::Security::{
        GetTokenInformation, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
    };
    use windows_sys::Win32::Storage::FileSystem::CreateDirectoryW;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    /// A directory that admits only the current user, removed with its
    /// sockets when dropped.
    pub(in crate::agent::codex_live) struct Directory(PathBuf);

    impl Directory {
        /// Codex accepts an existing socket directory only when it is owned
        /// by the current user and carries exactly one protected,
        /// inheritable full-access entry for that user, so create it so.
        pub(super) fn new(root: &Path) -> io::Result<Self> {
            let sid = current_user_sid()?;
            let sddl = wide(format!("O:{sid}D:P(A;OICI;FA;;;{sid})"));
            let mut descriptor = ptr::null_mut();
            // SAFETY: the SDDL string is NUL-terminated and outlives the call.
            if unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    sddl.as_ptr(),
                    1,
                    &mut descriptor,
                    ptr::null_mut(),
                )
            } == 0
            {
                return Err(io::Error::last_os_error());
            }
            let attributes = SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: descriptor,
                bInheritHandle: 0,
            };
            let result = (|| {
                for _ in 0..16 {
                    let mut bytes = [0u8; 6];
                    getrandom::fill(&mut bytes).map_err(io::Error::other)?;
                    let name: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
                    let path = root.join(format!("rdd-{name}"));
                    let path_wide = wide(path.as_os_str());
                    // SAFETY: both pointers are valid for the duration of the call.
                    if unsafe { CreateDirectoryW(path_wide.as_ptr(), &attributes) } != 0 {
                        return Ok(Self(path));
                    }
                    let error = io::Error::last_os_error();
                    if error.kind() != io::ErrorKind::AlreadyExists {
                        return Err(error);
                    }
                }
                Err(io::Error::other(
                    "could not name a private socket directory",
                ))
            })();
            // SAFETY: the descriptor was allocated by the conversion above.
            unsafe { LocalFree(descriptor as _) };
            result
        }

        pub(in crate::agent::codex_live) fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Directory {
        fn drop(&mut self) {
            // Windows keeps a directory while any process still has it open,
            // which can outlast the processes that used its sockets by a
            // moment.
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
            while std::fs::remove_dir_all(&self.0).is_err()
                && self.0.exists()
                && std::time::Instant::now() < deadline
            {
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
        }
    }

    fn wide(text: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
        text.as_ref().encode_wide().chain(Some(0)).collect()
    }

    fn current_user_sid() -> io::Result<String> {
        let mut token = ptr::null_mut();
        // SAFETY: the pseudo-handle of the current process needs no closing.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the token handle is owned from here on.
        let _token = unsafe { OwnedHandle::from_raw_handle(token) };
        let mut length = 0;
        // SAFETY: the first call only reports the required length.
        unsafe { GetTokenInformation(token, TokenUser, ptr::null_mut(), 0, &mut length) };
        // TOKEN_USER contains pointers, so keep the buffer pointer-aligned.
        let mut user = vec![0usize; (length as usize).div_ceil(std::mem::size_of::<usize>())];
        // SAFETY: the buffer holds at least `length` bytes.
        if unsafe {
            GetTokenInformation(
                token,
                TokenUser,
                user.as_mut_ptr().cast(),
                length,
                &mut length,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the buffer now holds a TOKEN_USER whose SID points into it.
        let sid = unsafe { (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid };
        let mut text = ptr::null_mut();
        // SAFETY: `sid` is valid while `user` lives.
        if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut length = 0;
        // SAFETY: the conversion returns a NUL-terminated string.
        while unsafe { *text.add(length) } != 0 {
            length += 1;
        }
        // SAFETY: `length` characters precede the terminator.
        let sid = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, length) });
        // SAFETY: the string was allocated by the conversion above.
        unsafe { LocalFree(text as _) };
        Ok(sid)
    }

    /// Wait until any socket is readable (`true`) or writable (`false`).
    pub(super) fn poll(sockets: &[(RawSocket, bool)]) -> io::Result<()> {
        let mut fds: Vec<WSAPOLLFD> = sockets
            .iter()
            .map(|&(fd, read)| WSAPOLLFD {
                fd: fd as _,
                events: if read { POLLRDNORM } else { POLLWRNORM },
                revents: 0,
            })
            .collect();
        // SAFETY: the array holds live sockets for the duration of the call.
        if unsafe { WSAPoll(fds.as_mut_ptr(), fds.len() as u32, super::WAIT_MS) } == SOCKET_ERROR {
            // SAFETY: reads this thread's last Winsock error.
            return Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_private_directory_binds_connects_and_cleans_up() {
        let directory = directory().unwrap();
        let path = directory.path().join("control.sock");
        let listener = Listener::bind(&path).unwrap();
        listener.set_nonblocking(true).unwrap();
        // Nothing is waiting yet.
        let early = listener.accept().map(|_| ()).unwrap_err();
        assert_eq!(early.kind(), io::ErrorKind::WouldBlock);
        let stream = Stream::connect(&path).unwrap();
        let (accepted, _) = listener.accept().unwrap();
        {
            use std::io::Write;
            writeln!(&stream, "ping").unwrap();
        }
        accepted.set_nonblocking(true).unwrap();
        wait_for_read(&accepted, &accepted, &listener).unwrap();
        wait_for_write(&stream).unwrap();
        let mut line = String::new();
        accepted.set_nonblocking(false).unwrap();
        io::BufRead::read_line(&mut io::BufReader::new(&accepted), &mut line).unwrap();
        assert_eq!(line, "ping\n");
        drop((stream, accepted, listener));
        let root = directory.path().to_owned();
        drop(directory);
        assert!(!root.exists());
    }

    #[test]
    fn a_missing_socket_is_not_found_or_refused() {
        let directory = directory().unwrap();
        let error = Stream::connect(directory.path().join("server.sock")).unwrap_err();
        assert!(
            matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ),
            "{error:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn long_temp_paths_get_a_private_directory_that_can_bind() {
        use std::os::unix::fs::PermissionsExt;
        let scratch = tempfile::tempdir().unwrap();
        let long = scratch.path().join("a folder with 유니코드 ".repeat(8));
        std::fs::create_dir(&long).unwrap();
        let directory = directory_in(&long).unwrap();
        assert!(!directory.path().starts_with(&long));
        assert_eq!(
            std::fs::metadata(directory.path())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        let path = directory.path().join("control.sock");
        let listener = Listener::bind(&path).unwrap();
        let stream = Stream::connect(&path).unwrap();
        assert!(listener.accept().is_ok());
        drop((stream, listener));
        drop(directory);
        assert!(!path.exists());
        assert!(std::fs::read_dir(long).unwrap().next().is_none());
    }

    #[cfg(windows)]
    #[test]
    fn a_windows_directory_admits_only_its_owner() {
        let directory = directory().unwrap();
        // `icacls` prints the protected DACL; it must name exactly one entry
        // and no inherited ones.
        let output = std::process::Command::new("icacls")
            .arg(directory.path())
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&output.stdout);
        let entries = text
            .lines()
            .filter(|line| line.contains(":(") || line.contains("(OI)"))
            .count();
        assert_eq!(entries, 1, "{text}");
        assert!(!text.contains("(I)"), "{text}");
    }

    #[cfg(windows)]
    #[test]
    fn over_long_windows_paths_are_refused_with_a_reason() {
        let scratch = tempfile::tempdir().unwrap();
        let long = scratch.path().join("a folder with 유니코드 ".repeat(6));
        std::fs::create_dir(&long).unwrap();
        let error = directory_in(&long).map(|_| ()).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }
}
