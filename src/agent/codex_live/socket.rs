use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::SocketAddr;
pub(super) use std::os::unix::net::{UnixListener as Listener, UnixStream as Stream};
use std::path::Path;
use tempfile::TempDir;

/// The bridge needs a pathname that every process can represent and reach.
pub(super) fn directory() -> io::Result<TempDir> {
    directory_in(&std::env::temp_dir())
}

fn directory_in(root: &Path) -> io::Result<TempDir> {
    match make_directory(root) {
        // Custom temporary paths (and some macOS paths) can be longer than
        // a Unix socket's address. Keep the fallback private too.
        Err(error) if error.kind() == io::ErrorKind::InvalidInput && root != Path::new("/tmp") => {
            make_directory(Path::new("/tmp"))
        }
        result => result,
    }
}

fn make_directory(root: &Path) -> io::Result<TempDir> {
    let directory = tempfile::Builder::new()
        .prefix("rdd-")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in(std::path::absolute(root)?)?;
    let longest = directory.path().join("control.sock");
    SocketAddr::from_pathname(&longest)?;
    if longest.to_str().is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "codex-live needs a Unicode socket path",
        ));
    }
    Ok(directory)
}

pub(super) fn wait_for_read(tui: &Stream, server: &Stream, control: &Listener) -> io::Result<()> {
    let mut fds = [
        poll_fd(tui, libc::POLLIN),
        poll_fd(server, libc::POLLIN),
        poll_fd(control, libc::POLLIN),
    ];
    poll(&mut fds)
}

pub(super) fn wait_for_write(stream: &Stream) -> io::Result<()> {
    poll(&mut [poll_fd(stream, libc::POLLOUT)])
}

fn poll_fd(socket: &impl AsRawFd, events: libc::c_short) -> libc::pollfd {
    libc::pollfd {
        fd: socket.as_raw_fd(),
        events,
        revents: 0,
    }
}

fn poll(fds: &mut [libc::pollfd]) -> io::Result<()> {
    // The slice contains live descriptors and remains valid for the call.
    if unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, 40) } < 0 {
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_temp_paths_get_a_private_directory_that_can_bind() {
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
}
