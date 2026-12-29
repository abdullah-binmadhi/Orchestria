use crossterm::event::{
    DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use std::io::stdout;

/// Puts the terminal into TUI mode and restores it on drop, so every exit path (including early `?`
/// returns from the event loop) leaves the shell usable.
///
/// On Unix, also redirects OS stderr (fd 2) to `<app_data_dir>/tui-stderr.log` while the alternate
/// screen is active so third-party libraries (Soulseek peer logs, ALSA/PipeWire/cpal drivers) can
/// never corrupt the rendered TUI canvas, and cleanly restores the original stderr on drop.
pub(super) struct TerminalGuard {
    #[cfg(unix)]
    saved_stderr_fd: Option<i32>,
}

#[cfg(unix)]
extern "C" {
    fn dup(oldfd: i32) -> i32;
    fn dup2(oldfd: i32, newfd: i32) -> i32;
    fn close(fd: i32) -> i32;
}

impl TerminalGuard {
    pub(super) fn enter() -> std::io::Result<Self> {
        // Silence Soulseek's built-in logger onto disk before entering raw TUI mode.
        let _ = crate::harvest::soulseek::native::init_quiet_soulseek_logger();

        enable_raw_mode()?;
        if let Err(e) = execute!(
            stdout(),
            EnterAlternateScreen,
            EnableBracketedPaste,
            EnableMouseCapture
        ) {
            let _ = disable_raw_mode();
            return Err(e);
        }

        #[cfg(unix)]
        let saved_stderr_fd = {
            use std::os::unix::io::AsRawFd;
            let log_dir = crate::harvest::slskd::SlskdClient::app_data_dir();
            let _ = std::fs::create_dir_all(&log_dir);
            let log_path = log_dir.join("tui-stderr.log");
            match std::fs::OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&log_path)
            {
                Ok(file) => unsafe {
                    let saved = dup(2);
                    if saved >= 0 {
                        if dup2(file.as_raw_fd(), 2) >= 0 {
                            Some(saved)
                        } else {
                            let _ = close(saved);
                            None
                        }
                    } else {
                        None
                    }
                },
                Err(_) => None,
            }
        };

        Ok(TerminalGuard {
            #[cfg(unix)]
            saved_stderr_fd,
        })
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(
            stdout(),
            LeaveAlternateScreen,
            DisableBracketedPaste,
            DisableMouseCapture,
            crossterm::cursor::Show
        );
        #[cfg(unix)]
        if let Some(saved) = self.saved_stderr_fd.take() {
            unsafe {
                let _ = dup2(saved, 2);
                let _ = close(saved);
            }
        }
    }
}
