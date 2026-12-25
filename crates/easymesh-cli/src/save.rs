//! Writes a file without losing the one that was there.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use anyhow::{bail, Context};
use time::OffsetDateTime;

/// Writes `bytes` to `path`. A file that is already there is kept under a name
/// with `now` in it, which is returned. If this fails, that file is put back.
pub fn save(path: &Path, bytes: &[u8], now: OffsetDateTime) -> anyhow::Result<Option<PathBuf>> {
    save_with(path, bytes, now, |from, to| fs::rename(from, to))
}

/// `save`, with the step that moves the new file into place as a parameter.
fn save_with(
    path: &Path,
    bytes: &[u8],
    now: OffsetDateTime,
    publish: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> anyhow::Result<Option<PathBuf>> {
    // Renaming would move a whole directory out of the way.
    if path.is_dir() {
        bail!("{} is a directory", path.display());
    }
    let backup = if exists(path)? {
        let backup = free_backup_name(path, now)?;
        fs::rename(path, &backup).with_context(|| format!("cannot back up {}", path.display()))?;
        Some(backup)
    } else {
        None
    };

    let tmp = with_suffix(path, ".tmp");
    let written = write_synced(&tmp, bytes).and_then(|()| publish(&tmp, path));
    let Err(error) = written else {
        return Ok(backup);
    };
    // There may be nothing to remove, and the first error is the one to report.
    let _ = fs::remove_file(&tmp);
    let mut what = format!("cannot write {}", path.display());
    if let Some(backup) = backup {
        if let Err(restore) = fs::rename(&backup, path) {
            what = format!(
                "{what} (the old file is left at {}: {restore})",
                backup.display()
            );
        }
    }
    Err(error).context(what)
}

/// Whether anything has this name, a link that leads nowhere included.
fn exists(path: &Path) -> anyhow::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error).with_context(|| format!("cannot check {}", path.display())),
    }
}

/// The first of `<path>.<now>.bak`, `<path>.<now>-2.bak`, ... that is not taken.
fn free_backup_name(path: &Path, now: OffsetDateTime) -> anyhow::Result<PathBuf> {
    let stamp = format!(
        "{:04}-{:02}-{:02}_{:02}{:02}",
        now.year(),
        u8::from(now.month()),
        now.day(),
        now.hour(),
        now.minute()
    );
    let mut name = with_suffix(path, &format!(".{stamp}.bak"));
    let mut number = 1;
    while exists(&name)? {
        number += 1;
        name = with_suffix(path, &format!(".{stamp}-{number}.bak"));
    }
    Ok(name)
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

fn write_synced(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = File::create(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-03-04 05:06:07 UTC.
    fn now() -> OffsetDateTime {
        OffsetDateTime::from_unix_timestamp(1_772_600_767).unwrap()
    }

    fn files(path: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(path)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_new_file_needs_no_backup() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.nav");
        assert_eq!(save(&path, b"new", now()).unwrap(), None);
        assert_eq!(fs::read(&path).unwrap(), b"new");
        assert_eq!(files(dir.path()), ["a.nav"]);
    }

    #[test]
    fn backups_in_the_same_minute_are_numbered() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.nav");
        fs::write(&path, b"1").unwrap();
        for (next, backup) in [
            (b"2", "a.nav.2026-03-04_0506.bak"),
            (b"3", "a.nav.2026-03-04_0506-2.bak"),
            (b"4", "a.nav.2026-03-04_0506-3.bak"),
        ] {
            let kept = save(&path, next, now()).unwrap();
            assert_eq!(kept, Some(dir.path().join(backup)));
        }
        let contents: Vec<Vec<u8>> = files(dir.path())
            .iter()
            .map(|name| fs::read(dir.path().join(name)).unwrap())
            .collect();
        // Sorted by name: the new file, then backups -2, -3 and the first.
        assert_eq!(contents, [b"4", b"2", b"3", b"1"]);
    }

    #[test]
    fn a_failed_write_restores_the_old_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.nav");
        fs::write(&path, b"old").unwrap();
        // The temporary file cannot be made where a directory is.
        fs::create_dir(dir.path().join("a.nav.tmp")).unwrap();
        let error = save(&path, b"new", now()).unwrap_err();
        assert!(format!("{error:#}").contains("a.nav"), "{error:#}");
        assert_eq!(fs::read(&path).unwrap(), b"old");
        assert_eq!(files(dir.path()), ["a.nav", "a.nav.tmp"]);
    }

    #[test]
    fn a_failed_rename_restores_the_old_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.nav");
        fs::write(&path, b"old").unwrap();
        let error = save_with(&path, b"new", now(), |from, _| {
            assert_eq!(fs::read(from).unwrap(), b"new");
            Err(io::Error::other("no room"))
        })
        .unwrap_err();
        assert!(format!("{error:#}").contains("no room"), "{error:#}");
        assert_eq!(fs::read(&path).unwrap(), b"old");
        assert_eq!(files(dir.path()), ["a.nav"]);
    }

    #[test]
    fn a_directory_is_left_where_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.nav");
        fs::create_dir(&path).unwrap();
        assert!(save(&path, b"new", now()).is_err());
        assert!(path.is_dir());
        assert_eq!(files(dir.path()), ["a.nav"]);
    }
}
