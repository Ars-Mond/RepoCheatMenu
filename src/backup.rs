//! Backups of the game's cosmetics save file (`MetaSave.es3` in the Unity persistent data folder).
//!
//! Backups are byte-for-byte copies stored in `cosmetic_backups/` next to the game executable (the process working directory).
//! Each is named `<save stem>_<YYYY-MM-DD>_<HH-MM-SS>.bkp` with the local time of the copy, so names sort chronologically.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use hudhook::windows::Win32::System::SystemInformation::GetLocalTime;

/// Directory with backup files.
const BACKUP_DIR: &str = "cosmetic_backups";
/// Extension of backup files.
const BACKUP_EXT: &str = "bkp";

/// Local date and time down to seconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Timestamp {
    year: u16,
    month: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
}

impl Timestamp {
    fn now() -> Self {
        // SAFETY: GetLocalTime has no preconditions.
        let time = unsafe { GetLocalTime() };
        Self {
            year: time.wYear,
            month: time.wMonth,
            day: time.wDay,
            hour: time.wHour,
            minute: time.wMinute,
            second: time.wSecond,
        }
    }
}

/// Builds the backup file name for a save with file stem `stem` copied at `time`; `attempt > 0` adds a counter for copies made within the same second.
fn backup_name(stem: &str, time: Timestamp, attempt: u32) -> String {
    let Timestamp {
        year,
        month,
        day,
        hour,
        minute,
        second,
    } = time;
    let counter = if attempt == 0 {
        String::new()
    } else {
        format!("_{attempt}")
    };
    format!(
        "{stem}_{year:04}-{month:02}-{day:02}_{hour:02}-{minute:02}-{second:02}{counter}.{BACKUP_EXT}"
    )
}

/// Whether `name` is a plain file name of a backup, which also rules out path separators and `..`.
fn is_backup_name(name: &str) -> bool {
    let path = Path::new(name);
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case(BACKUP_EXT))
        && path.file_name().and_then(|n| n.to_str()) == Some(name)
        && !name.contains(['/', '\\', ':'])
}

/// Copies `save` into the backup directory and returns the new backup's file name.
///
/// # Errors
///
/// Returns the I/O error if the save is missing or the copy fails.
pub(crate) fn create(save: &Path) -> io::Result<String> {
    create_in(Path::new(BACKUP_DIR), save, Timestamp::now())
}

fn create_in(dir: &Path, save: &Path, time: Timestamp) -> io::Result<String> {
    let stem = save
        .file_stem()
        .and_then(|stem| stem.to_str())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "save file has no name"))?;
    fs::create_dir_all(dir)?;
    for attempt in 0..100 {
        let name = backup_name(stem, time, attempt);
        let target = dir.join(&name);
        // `create_new` keeps an existing backup from being overwritten by a copy made in the same second.
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
        {
            Ok(mut file) => {
                let mut source = fs::File::open(save)?;
                if let Err(error) = io::copy(&mut source, &mut file) {
                    drop(file);
                    let _ = fs::remove_file(&target);
                    return Err(error);
                }
                return Ok(name);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "too many backups within one second",
    ))
}

/// Replaces `save` with the backup `name`, first backing up the current save if it exists.
///
/// Returns the name of the backup made from the current save, if any.
///
/// # Errors
///
/// Returns [`io::ErrorKind::InvalidInput`] for a name that is not a backup file, or the I/O error of a failed copy.
pub(crate) fn restore(save: &Path, name: &str) -> io::Result<Option<String>> {
    restore_in(Path::new(BACKUP_DIR), save, name, Timestamp::now())
}

fn restore_in(dir: &Path, save: &Path, name: &str, time: Timestamp) -> io::Result<Option<String>> {
    if !is_backup_name(name) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a backup file name",
        ));
    }
    let source = dir.join(name);
    if !source.is_file() {
        return Err(io::Error::new(io::ErrorKind::NotFound, "backup not found"));
    }
    let previous = if save.is_file() {
        Some(create_in(dir, save, time)?)
    } else {
        None
    };
    fs::copy(&source, save)?;
    Ok(previous)
}

/// Lists backup file names, newest first. A missing directory yields an empty list.
pub(crate) fn list() -> Vec<String> {
    list_in(Path::new(BACKUP_DIR))
}

fn list_in(dir: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| is_backup_name(name))
        .collect();
    // The timestamp follows the same stem in every name, so reverse lexicographic order is newest first.
    names.sort_unstable_by(|a, b| b.cmp(a));
    names
}

/// Absolute path of the backup directory.
fn dir_path() -> io::Result<PathBuf> {
    Ok(std::env::current_dir()?.join(BACKUP_DIR))
}

/// Opens the backup directory in Explorer, creating it first.
///
/// # Errors
///
/// Returns the I/O error if the directory cannot be created or Explorer cannot be started.
pub(crate) fn open_dir() -> io::Result<()> {
    let dir = dir_path()?;
    fs::create_dir_all(&dir)?;
    // Explorer reports a non-zero exit code even on success, so only the spawn result matters.
    Command::new("explorer.exe").arg(&dir).spawn().map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TIME: Timestamp = Timestamp {
        year: 2026,
        month: 11,
        day: 3,
        hour: 9,
        minute: 5,
        second: 7,
    };

    /// A fresh empty directory under the system temp dir, removed on drop.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "repo_cheat_menu_backup_{name}_{}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("temp dir is writable");
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn backup_names_hold_the_local_time() {
        assert_eq!(
            backup_name("MetaSave", TIME, 0),
            "MetaSave_2026-11-03_09-05-07.bkp"
        );
        assert_eq!(
            backup_name("MetaSave", TIME, 2),
            "MetaSave_2026-11-03_09-05-07_2.bkp"
        );
    }

    #[test]
    fn only_plain_backup_names_are_accepted() {
        assert!(is_backup_name("MetaSave_2026-11-03_09-05-07.bkp"));
        assert!(!is_backup_name("MetaSave.es3"));
        assert!(!is_backup_name("../MetaSave.bkp"));
        assert!(!is_backup_name("sub\\MetaSave.bkp"));
        assert!(!is_backup_name("C:MetaSave.bkp"));
    }

    #[test]
    fn create_list_and_restore() {
        let root = TempDir::new("cycle");
        let dir = root.0.join("backups");
        let save = root.0.join("MetaSave.es3");
        fs::write(&save, b"first").expect("write save");

        let first = create_in(&dir, &save, TIME).expect("first backup");
        let second = create_in(&dir, &save, TIME).expect("second backup in the same second");
        assert_ne!(first, second);
        assert_eq!(list_in(&dir), vec![second.clone(), first.clone()]);

        fs::write(&save, b"changed").expect("change save");
        let later = Timestamp { second: 8, ..TIME };
        let previous = restore_in(&dir, &save, &first, later).expect("restore");
        assert_eq!(fs::read(&save).expect("read save"), b"first");
        let previous = previous.expect("current save is backed up");
        assert_eq!(
            fs::read(dir.join(previous)).expect("read backup"),
            b"changed"
        );

        assert!(restore_in(&dir, &save, "../MetaSave.es3", later).is_err());
        assert!(restore_in(&dir, &save, "missing.bkp", later).is_err());
    }
}
