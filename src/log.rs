//! Minimal file logger.
//!
//! The mod runs inside the game process without a console, so diagnostics go to a text file next to the game executable.
//! Use the [`log_info!`](crate::log_info), [`log_warn!`](crate::log_warn) and [`log_error!`](crate::log_error) macros instead of calling [`write`] directly.

use std::fmt;
use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use hudhook::windows::Win32::System::SystemInformation::GetLocalTime;

static LOG_FILE: Mutex<Option<File>> = Mutex::new(None);

/// Severity of a log record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Level {
    Info,
    Warn,
    Error,
}

impl Level {
    fn tag(self) -> &'static str {
        match self {
            Level::Info => "INFO ",
            Level::Warn => "WARN ",
            Level::Error => "ERROR",
        }
    }
}

/// Creates (truncates) the log file at `path`.
///
/// Records written before this call or after a failed open are silently dropped.
pub(crate) fn init(path: impl AsRef<Path>) {
    let file = File::create(path).ok();
    *LOG_FILE.lock().unwrap_or_else(PoisonError::into_inner) = file;
}

/// Appends one timestamped record to the log file.
pub(crate) fn write(level: Level, args: fmt::Arguments<'_>) {
    let mut guard = LOG_FILE.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(file) = guard.as_mut() else {
        return;
    };

    // SAFETY: GetLocalTime has no preconditions and only fills the returned struct.
    let t = unsafe { GetLocalTime() };
    // A failed log write must never take the game down, so I/O errors are ignored.
    let _ = writeln!(
        file,
        "[{:02}:{:02}:{:02}.{:03}] {} {}",
        t.wHour,
        t.wMinute,
        t.wSecond,
        t.wMilliseconds,
        level.tag(),
        args
    );
    let _ = file.flush();
}

/// Logs an informational record with `format!` syntax.
#[macro_export]
macro_rules! log_info {
    ($($arg:tt)*) => { $crate::log::write($crate::log::Level::Info, format_args!($($arg)*)) };
}

/// Logs a warning with `format!` syntax.
#[macro_export]
macro_rules! log_warn {
    ($($arg:tt)*) => { $crate::log::write($crate::log::Level::Warn, format_args!($($arg)*)) };
}

/// Logs an error with `format!` syntax.
#[macro_export]
macro_rules! log_error {
    ($($arg:tt)*) => { $crate::log::write($crate::log::Level::Error, format_args!($($arg)*)) };
}
