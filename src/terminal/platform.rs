#[cfg(unix)]
use std::io;

#[cfg(unix)]
pub struct Mode;

#[cfg(unix)]
impl Mode {
    pub fn enter() -> io::Result<Self> {
        crossterm::terminal::enable_raw_mode()?;
        Ok(Self)
    }
}

#[cfg(unix)]
impl Drop for Mode {
    fn drop(&mut self) {
        let _ = crossterm::terminal::disable_raw_mode();
    }
}

#[cfg(unix)]
pub fn foreground() -> bool {
    // A background job must leave the foreground shell's terminal mode alone.
    let foreground = unsafe { libc::tcgetpgrp(libc::STDIN_FILENO) };
    foreground == -1 || foreground == unsafe { libc::getpgrp() }
}

#[cfg(unix)]
pub fn size() -> io::Result<(u16, u16)> {
    let mut size = std::mem::MaybeUninit::<libc::winsize>::uninit();
    // The kernel fills winsize on success. Query the same stream we render to.
    if unsafe { libc::ioctl(libc::STDERR_FILENO, libc::TIOCGWINSZ, size.as_mut_ptr()) } == -1 {
        return Err(io::Error::last_os_error());
    }
    let size = unsafe { size.assume_init() };
    Ok((size.ws_col, size.ws_row))
}

#[cfg(windows)]
mod windows {
    use std::{io, mem::MaybeUninit};

    use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Console::{
        CONSOLE_MODE, CONSOLE_SCREEN_BUFFER_INFO, ENABLE_ECHO_INPUT, ENABLE_LINE_INPUT,
        ENABLE_PROCESSED_INPUT, ENABLE_PROCESSED_OUTPUT, ENABLE_VIRTUAL_TERMINAL_PROCESSING,
        ENABLE_WINDOW_INPUT, GetConsoleMode, GetConsoleScreenBufferInfo, GetStdHandle,
        STD_ERROR_HANDLE, STD_HANDLE, STD_INPUT_HANDLE, SetConsoleMode,
    };

    pub struct Mode {
        _input: ConsoleMode,
        _output: ConsoleMode,
    }

    impl Mode {
        pub fn enter() -> io::Result<Self> {
            let input = ConsoleMode::read(STD_INPUT_HANDLE)?;
            let output = ConsoleMode::read(STD_ERROR_HANDLE)?;
            output.set(
                output.original | ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING,
            )?;
            input.set(
                (input.original | ENABLE_WINDOW_INPUT)
                    & !(ENABLE_ECHO_INPUT | ENABLE_LINE_INPUT | ENABLE_PROCESSED_INPUT),
            )?;
            Ok(Self {
                _input: input,
                _output: output,
            })
        }
    }

    // Restore each handle independently, including if the second mode change fails.
    struct ConsoleMode {
        handle: HANDLE,
        original: CONSOLE_MODE,
    }

    impl ConsoleMode {
        fn read(stream: STD_HANDLE) -> io::Result<Self> {
            let handle = handle(stream)?;
            let mut original = 0;
            if unsafe { GetConsoleMode(handle, &mut original) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Self { handle, original })
        }

        fn set(&self, mode: CONSOLE_MODE) -> io::Result<()> {
            if unsafe { SetConsoleMode(self.handle, mode) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }
    }

    impl Drop for ConsoleMode {
        fn drop(&mut self) {
            let _ = self.set(self.original);
        }
    }

    pub fn foreground() -> bool {
        true
    }

    pub fn size() -> io::Result<(u16, u16)> {
        let output = handle(STD_ERROR_HANDLE)?;
        let mut info = MaybeUninit::<CONSOLE_SCREEN_BUFFER_INFO>::uninit();
        if unsafe { GetConsoleScreenBufferInfo(output, info.as_mut_ptr()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let window = unsafe { info.assume_init() }.srWindow;
        Ok((
            (window.Right - window.Left + 1) as u16,
            (window.Bottom - window.Top + 1) as u16,
        ))
    }

    fn handle(stream: STD_HANDLE) -> io::Result<HANDLE> {
        let handle = unsafe { GetStdHandle(stream) };
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        Ok(handle)
    }
}

#[cfg(windows)]
pub use windows::*;
