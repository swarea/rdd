//! The native processes a bridge starts, and the terminal they share.

use std::io::{self, Write};
use std::process::{Child, Command, ExitStatus};
#[cfg(unix)]
use std::time::Duration;

#[cfg(unix)]
const POLL: Duration = Duration::from_millis(12);

/// A started native process and everything it starts, ended when dropped
/// if it is still running.
///
/// On Unix, App Server leads a process group of its own, which the bridge
/// ends, and Linux adds a parent-death signal. Windows has no process
/// groups, and Codex's npm launcher is a batch file that starts Node, which
/// starts Codex, so each process starts suspended in a job of its own. The
/// job ends the whole tree on drop, and also when its last handle closes,
/// which happens however this process exits.
pub(super) struct Process {
    child: Child,
    /// App Server, as opposed to the TUI in the terminal.
    server: bool,
    #[cfg(windows)]
    job: windows::Job,
}

impl Process {
    /// Start App Server away from the terminal's interrupts.
    pub(super) fn server(command: Command) -> io::Result<Self> {
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            let mut command = command;
            #[cfg(target_os = "linux")]
            // SAFETY: prctl is async-signal-safe and touches only the child.
            unsafe {
                // If RDD is killed outright, the App Server it owns ends too.
                command.pre_exec(|| {
                    if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0 {
                        return Err(io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
            command.process_group(0);
            Self::start(command, true)
        }
        // A console of its own keeps Ctrl-C, Ctrl-Break, and closing the
        // window from reaching it; its job ends it.
        #[cfg(windows)]
        Self::start(
            command,
            true,
            windows_sys::Win32::System::Threading::CREATE_NO_WINDOW,
        )
    }

    /// Start the native TUI in this terminal.
    pub(super) fn tui(command: Command) -> io::Result<Self> {
        #[cfg(unix)]
        return Self::start(command, false);
        #[cfg(windows)]
        Self::start(command, false, 0)
    }

    #[cfg(unix)]
    fn start(mut command: Command, server: bool) -> io::Result<Self> {
        Ok(Self {
            child: command.spawn()?,
            server,
        })
    }

    #[cfg(windows)]
    fn start(mut command: Command, server: bool, flags: u32) -> io::Result<Self> {
        let (child, job) = windows::spawn(&mut command, flags)?;
        Ok(Self { child, server, job })
    }

    pub(super) fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        self.child.try_wait()
    }

    #[cfg(unix)]
    fn end(&mut self) {
        if self.server {
            // The App Server is the leader of a group created by this invocation.
            let group = -(self.child.id() as libc::pid_t);
            unsafe { libc::kill(group, libc::SIGTERM) };
            for _ in 0..20 {
                if self.child.try_wait().ok().flatten().is_some() {
                    return;
                }
                std::thread::sleep(POLL);
            }
            unsafe { libc::kill(group, libc::SIGKILL) };
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    #[cfg(windows)]
    fn end(&mut self) {
        self.job.end();
        let _ = self.child.wait();
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            self.end();
            if !self.server {
                let _ = io::stderr().write_all(b"\x1b[?2026l\x1b[?2004l\x1b[?1049l\x1b[?25h");
            }
        }
        // Anything an exited launcher left behind ends with its job here.
        #[cfg(windows)]
        self.job.end();
    }
}

#[cfg(windows)]
mod windows {
    use std::io;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command};
    use std::time::{Duration, Instant};

    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
    };
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_BREAKAWAY_OK,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicAccountingInformation,
        JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
        TerminateJobObject,
    };
    use windows_sys::Win32::System::Threading::{
        CREATE_SUSPENDED, OpenThread, ResumeThread, THREAD_SUSPEND_RESUME,
    };

    /// A job that ends its processes when ended or closed. Breakaway stays
    /// allowed, as Codex's own detached processes request it.
    pub(super) struct Job(OwnedHandle);

    impl Job {
        fn new() -> io::Result<Self> {
            // SAFETY: an unnamed job with default security. The handle is
            // not inheritable, so children cannot keep the job open.
            let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if handle.is_null() {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: the handle was just created and is owned from here on.
            let job = Self(unsafe { OwnedHandle::from_raw_handle(handle) });
            // SAFETY: a zeroed structure is a valid "no limits" value.
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
            limits.BasicLimitInformation.LimitFlags =
                JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_BREAKAWAY_OK;
            // SAFETY: the pointer and size describe `limits`.
            if unsafe {
                SetInformationJobObject(
                    job.handle(),
                    JobObjectExtendedLimitInformation,
                    (&raw const limits).cast(),
                    std::mem::size_of_val(&limits) as u32,
                )
            } == 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(job)
        }

        fn handle(&self) -> *mut std::ffi::c_void {
            self.0.as_raw_handle()
        }

        /// End every process in the job and wait briefly until they are
        /// gone, so files they held open can be removed.
        pub(super) fn end(&self) {
            // SAFETY: the job handle is live.
            unsafe { TerminateJobObject(self.handle(), 1) };
            let deadline = Instant::now() + Duration::from_secs(2);
            while Instant::now() < deadline {
                // SAFETY: a zeroed structure is valid output storage.
                let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION =
                    unsafe { std::mem::zeroed() };
                // SAFETY: the pointer and size describe `info`.
                let queried = unsafe {
                    QueryInformationJobObject(
                        self.handle(),
                        JobObjectBasicAccountingInformation,
                        (&raw mut info).cast(),
                        std::mem::size_of_val(&info) as u32,
                        std::ptr::null_mut(),
                    )
                } != 0;
                if !queried || info.ActiveProcesses == 0 {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }

    /// Start a process suspended, place it in a new job, and let it run,
    /// so nothing it starts can escape the job unnoticed.
    pub(super) fn spawn(command: &mut Command, flags: u32) -> io::Result<(Child, Job)> {
        let job = Job::new()?;
        command.creation_flags(flags | CREATE_SUSPENDED);
        let mut child = command.spawn()?;
        let started = (|| {
            // SAFETY: both handles are live; the child has not run yet.
            if unsafe { AssignProcessToJobObject(job.handle(), child.as_raw_handle()) } == 0 {
                return Err(io::Error::last_os_error());
            }
            resume(child.id())
        })();
        if let Err(error) = started {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
        Ok((child, job))
    }

    /// Resume the threads of a process created suspended.
    fn resume(pid: u32) -> io::Result<()> {
        // SAFETY: a snapshot of all threads, closed when dropped.
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the snapshot handle is owned from here on.
        let _snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot) };
        // SAFETY: a zeroed entry with its size set is valid input.
        let mut entry: THREADENTRY32 = unsafe { std::mem::zeroed() };
        entry.dwSize = std::mem::size_of::<THREADENTRY32>() as u32;
        let mut resumed = 0;
        // SAFETY: `entry` is valid storage of the declared size.
        let mut more = unsafe { Thread32First(snapshot, &mut entry) } != 0;
        while more {
            if entry.th32OwnerProcessID == pid {
                // SAFETY: opens one thread handle, closed below.
                let thread = unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID) };
                if !thread.is_null() {
                    // SAFETY: `thread` was opened with resume access.
                    if unsafe { ResumeThread(thread) } != u32::MAX {
                        resumed += 1;
                    }
                    unsafe { CloseHandle(thread) };
                }
            }
            // SAFETY: as above.
            more = unsafe { Thread32Next(snapshot, &mut entry) } != 0;
        }
        if resumed == 0 {
            return Err(io::Error::other("could not resume the started process"));
        }
        Ok(())
    }
}

/// The exit code to report for the native TUI.
pub(super) fn exit_code(status: ExitStatus) -> i32 {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        status
            .code()
            .unwrap_or_else(|| 128 + status.signal().unwrap_or(1))
    }
    #[cfg(windows)]
    {
        status.code().unwrap_or(1)
    }
}

/// Whether a process with this ID is running and can be inspected.
pub(super) fn alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        let Ok(pid) = libc::pid_t::try_from(pid) else {
            return false;
        };
        // A bridge runs as this user, so a process ID now owned by someone
        // else no longer names one.
        unsafe { libc::kill(pid, 0) == 0 }
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
        use windows_sys::Win32::System::Threading::{
            GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        // SAFETY: queries only; the handle is closed below.
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if process.is_null() {
            return false;
        }
        let mut code = 0;
        // SAFETY: `process` is a live handle opened above.
        let running =
            unsafe { GetExitCodeProcess(process, &mut code) } != 0 && code == STILL_ACTIVE as u32;
        unsafe { CloseHandle(process) };
        running
    }
}

/// The terminal state the native TUI found, restored when dropped in case
/// it could not restore it itself.
pub(super) struct Terminal {
    #[cfg(unix)]
    state: Option<libc::termios>,
    #[cfg(windows)]
    modes: Vec<(windows_sys::Win32::Foundation::HANDLE, u32)>,
}

impl Terminal {
    pub(super) fn capture() -> Self {
        #[cfg(unix)]
        {
            let mut state = std::mem::MaybeUninit::uninit();
            // stdin belongs to the same terminal as the native TUI.
            Self {
                state: unsafe {
                    (libc::tcgetattr(libc::STDIN_FILENO, state.as_mut_ptr()) == 0)
                        .then(|| state.assume_init())
                },
            }
        }
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Console::{
                GetConsoleMode, GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
            };
            let modes = [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE]
                .into_iter()
                .filter_map(|which| {
                    // SAFETY: standard handles belong to this process and
                    // stay open while it runs.
                    let handle = unsafe { GetStdHandle(which) };
                    let mut mode = 0;
                    (unsafe { GetConsoleMode(handle, &mut mode) } != 0).then_some((handle, mode))
                })
                .collect();
            Self { modes }
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(state) = &self.state {
            unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, state) };
        }
        #[cfg(windows)]
        for &(handle, mode) in &self.modes {
            // SAFETY: the handle was a console handle when captured.
            unsafe { windows_sys::Win32::System::Console::SetConsoleMode(handle, mode) };
        }
    }
}
