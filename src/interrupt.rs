use std::io;
#[cfg(unix)]
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

pub struct Interrupts {
    #[cfg(unix)]
    signal: Arc<AtomicUsize>,
}

impl Interrupts {
    pub fn new() -> io::Result<Self> {
        #[cfg(unix)]
        {
            use signal_hook::consts::{SIGHUP, SIGINT, SIGQUIT, SIGTERM};
            use signal_hook::flag;
            let signal = Arc::new(AtomicUsize::new(0));
            for number in [SIGHUP, SIGINT, SIGQUIT, SIGTERM] {
                flag::register_usize(number, Arc::clone(&signal), 128 + number as usize)?;
            }
            Ok(Self { signal })
        }
        #[cfg(windows)]
        {
            if unsafe {
                windows_sys::Win32::System::Console::SetConsoleCtrlHandler(
                    Some(on_console_interrupt),
                    1,
                )
            } == 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(Self {})
        }
    }

    pub fn status(&self) -> Option<u8> {
        #[cfg(unix)]
        let signal = self.signal.load(Ordering::Relaxed);
        #[cfg(windows)]
        let signal = WINDOWS_SIGNAL.load(Ordering::Relaxed);
        (signal != 0).then_some(signal as u8)
    }
}

#[cfg(windows)]
static WINDOWS_SIGNAL: AtomicUsize = AtomicUsize::new(0);

#[cfg(windows)]
unsafe extern "system" fn on_console_interrupt(event: u32) -> i32 {
    use windows_sys::Win32::System::Console::{CTRL_BREAK_EVENT, CTRL_C_EVENT};
    if matches!(event, CTRL_C_EVENT | CTRL_BREAK_EVENT) {
        WINDOWS_SIGNAL.store(130, Ordering::Relaxed);
        return 1;
    }
    0
}

#[cfg(windows)]
impl Drop for Interrupts {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::System::Console::SetConsoleCtrlHandler(
                Some(on_console_interrupt),
                0,
            )
        };
    }
}
