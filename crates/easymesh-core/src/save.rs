//! Replaces a file without losing the one that was there.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, ErrorKind, Write};
use std::path::{Path, PathBuf};

/// What [`save_replacing`] did besides writing the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Saved {
    /// Where the file that was there before is now, if there was one.
    pub backup: Option<PathBuf>,
}

/// Writes `bytes` to `path`, keeping a file that is already there as
/// `<path>.<stamp>.bak`, or `-2`, `-3` and so on after the stamp if that name is
/// taken. `stamp` is the time as text, such as `2026-12-25_1430`, and becomes
/// part of a file name.
///
/// The new file is written in full under another name first, then renamed to
/// `path`. Until then the old file stays where it is, so being interrupted
/// leaves one or the other at `path`.
///
/// The exception is when the old file cannot be hard-linked, as on FAT and
/// exFAT. Then an empty file takes the backup's name, the old file is renamed
/// over it, and then the new one is renamed to `path`. Being killed after the
/// first step can leave the empty `.bak` file, with the old file still at
/// `path`. Being killed after the second leaves nothing at `path`, and the old
/// file in the backup.
///
/// If this fails, `path` is as it was before, with one exception, also only
/// when the old file cannot be hard-linked: if the new file cannot be renamed
/// to `path` and then the old one cannot be renamed back, nothing is at `path`,
/// and the old file is in the backup that the error names. No file that was
/// there already is overwritten or removed, whatever its name. The errors say
/// which path they are about.
pub fn save_replacing(path: &Path, bytes: &[u8], stamp: &str) -> io::Result<Saved> {
    save_replacing_with(path, &|out| out.write_all(bytes), stamp)
}

/// [`save_replacing`] for contents that need not be in memory all at once, as a
/// mesh with visibility can be large. If `write` fails, so does this, before
/// anything has happened to `path`.
pub fn save_replacing_with(path: &Path, write: Contents, stamp: &str) -> io::Result<Saved> {
    let steps = Steps {
        write: &write_synced,
        link: &|from, to| fs::hard_link(from, to),
        rename: &|from, to| fs::rename(from, to),
    };
    save_with(path, write, stamp, &steps)
}

/// Writes what is to be saved.
pub type Contents<'a> = &'a dyn Fn(&mut dyn Write) -> io::Result<()>;

/// The steps that tests make fail.
struct Steps<'a> {
    /// Takes the file, as Windows can neither rename nor remove an open one.
    write: &'a dyn Fn(File, Contents) -> io::Result<()>,
    link: &'a dyn Fn(&Path, &Path) -> io::Result<()>,
    rename: &'a dyn Fn(&Path, &Path) -> io::Result<()>,
}

/// Where the old file went.
enum Backup {
    /// It has this name too.
    Linked(PathBuf),
    /// It only has this name.
    Moved(PathBuf),
}

fn save_with(path: &Path, contents: Contents, stamp: &str, steps: &Steps) -> io::Result<Saved> {
    // A fallback for the backup would move a whole directory out of the way.
    if path.is_dir() {
        let what = format!("{} is a directory", path.display());
        return Err(io::Error::new(ErrorKind::IsADirectory, what));
    }
    // Asked again for the backup, but a path that makes no sense is found first.
    exists(path)?;
    let cannot_write = |error| in_context(error, format!("cannot write {}", path.display()));

    let (tmp, file) = create_tmp(path).map_err(cannot_write)?;
    // Only from here on is there a file at `tmp` that is ours to remove. If that
    // fails too, the first error is the one to report.
    let discard_tmp = || {
        let _ = fs::remove_file(&tmp);
    };
    if let Err(error) = (steps.write)(file, contents) {
        discard_tmp();
        return Err(cannot_write(error));
    }
    let backup = back_up(path, stamp, steps).inspect_err(|_| discard_tmp())?;
    if let Err(error) = (steps.rename)(&tmp, path) {
        discard_tmp();
        let mut what = format!("cannot write {}", path.display());
        match backup {
            Some(Backup::Linked(backup)) => {
                let _ = fs::remove_file(backup);
            }
            Some(Backup::Moved(backup)) => {
                if let Err(restore) = (steps.rename)(&backup, path) {
                    let left = backup.display();
                    what += &format!(" (the old file is left at {left}: {restore})");
                }
            }
            None => {}
        }
        return Err(in_context(error, what));
    }
    let backup = backup.map(|(Backup::Linked(name) | Backup::Moved(name))| name);
    Ok(Saved { backup })
}

/// Whether anything has this name, a link that leads nowhere included.
fn exists(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => {
            let what = format!("cannot check {}", path.display());
            Err(in_context(error, what))
        }
    }
}

/// Creates the first of `<path>.tmp`, `<path>.tmp-2`, ... that is not taken.
fn create_tmp(path: &Path) -> io::Result<(PathBuf, File)> {
    first_free(|number| {
        let tmp = with_suffix(path, &format!(".tmp{}", numbered(number)));
        let file = create_new(&tmp)?;
        Ok((tmp, file))
    })
}

/// Gives the file at `path` a second name, or moves it if that is not possible.
/// `None` if there is none.
fn back_up(path: &Path, stamp: &str, steps: &Steps) -> io::Result<Option<Backup>> {
    if !exists(path)? {
        return Ok(None);
    }
    let name = |number| with_suffix(path, &format!(".{stamp}{}.bak", numbered(number)));
    let linked = first_free(|number| {
        (steps.link)(path, &name(number))?;
        Ok(Backup::Linked(name(number)))
    });
    // Whatever kept it from being linked, moving it may still work.
    let backup = linked.or_else(|_| {
        // Taking the name first makes sure that nothing else is replaced.
        let backup = first_free(|number| create_new(&name(number)).map(|_| name(number)))?;
        if let Err(error) = (steps.rename)(path, &backup) {
            let _ = fs::remove_file(&backup);
            return Err(error);
        }
        Ok(Backup::Moved(backup))
    });
    backup
        .map(Some)
        .map_err(|error| in_context(error, format!("cannot back up {}", path.display())))
}

/// Calls `take` with 1, 2, ... until it does not say that the name is taken.
fn first_free<T>(take: impl Fn(u32) -> io::Result<T>) -> io::Result<T> {
    let mut number = 1;
    loop {
        match take(number) {
            Err(error) if error.kind() == ErrorKind::AlreadyExists && number < u32::MAX => {
                number += 1;
            }
            result => return result,
        }
    }
}

/// What tells the names with this number from the others: nothing for the first.
fn numbered(number: u32) -> String {
    if number == 1 {
        String::new()
    } else {
        format!("-{number}")
    }
}

/// Fails if anything has this name, and does not follow links.
fn create_new(path: &Path) -> io::Result<File> {
    OpenOptions::new().write(true).create_new(true).open(path)
}

fn write_synced(file: File, contents: Contents) -> io::Result<()> {
    let mut out = BufWriter::new(file);
    contents(&mut out)?;
    out.into_inner()?.sync_all()
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

fn in_context(error: io::Error, what: String) -> io::Error {
    io::Error::new(error.kind(), format!("{what}: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    const STAMP: &str = "2026-03-04_0506";
    const BACKUP: &str = "a.nav.2026-03-04_0506.bak";
    const BACKUP_2: &str = "a.nav.2026-03-04_0506-2.bak";

    /// A directory with these files, and the path of `a.nav` in it.
    fn dir_with(files: &[(&str, &str)]) -> (TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        for (name, text) in files {
            fs::write(dir.path().join(name), text).unwrap();
        }
        let path = dir.path().join("a.nav");
        (dir, path)
    }

    /// The names and contents of what is in a directory, by name.
    fn contents(dir: &TempDir) -> Vec<(String, String)> {
        let mut found: Vec<(String, String)> = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                let name = entry.file_name().into_string().unwrap();
                (name, fs::read_to_string(entry.path()).unwrap())
            })
            .collect();
        found.sort();
        found
    }

    fn owned(files: &[(&str, &str)]) -> Vec<(String, String)> {
        let own = |&(name, text): &(&str, &str)| (name.to_owned(), text.to_owned());
        files.iter().map(own).collect()
    }

    const NEW: Contents = &|out| out.write_all(b"new");

    const REAL: Steps = Steps {
        write: &write_synced,
        link: &|from, to| fs::hard_link(from, to),
        rename: &|from, to| fs::rename(from, to),
    };

    /// As on a filesystem without hard links.
    fn no_links(_: &Path, _: &Path) -> io::Result<()> {
        Err(ErrorKind::Unsupported.into())
    }

    /// Lets the old file be moved away and back, but nothing new take its place.
    fn no_publishing(from: &Path, to: &Path) -> io::Result<()> {
        if from.to_str().unwrap().contains("a.nav.tmp") {
            return Err(io::Error::other("no room"));
        }
        fs::rename(from, to)
    }

    #[test]
    fn a_new_file_needs_no_backup() {
        let (dir, path) = dir_with(&[]);
        let saved = save_replacing(&path, b"new", STAMP).unwrap();
        assert_eq!(saved, Saved { backup: None });
        assert_eq!(contents(&dir), owned(&[("a.nav", "new")]));
    }

    #[test]
    fn backups_with_the_same_stamp_are_numbered() {
        for link in [REAL.link, &no_links] {
            let steps = Steps { link, ..REAL };
            let (dir, path) = dir_with(&[("a.nav", "1")]);
            let third = "a.nav.2026-03-04_0506-3.bak";
            for (next, backup) in [("2", BACKUP), ("3", BACKUP_2), ("4", third)] {
                let saved =
                    save_with(&path, &|out| out.write_all(next.as_bytes()), STAMP, &steps).unwrap();
                assert_eq!(saved.backup, Some(dir.path().join(backup)));
            }
            let expected = [("a.nav", "4"), (BACKUP_2, "2"), (third, "3"), (BACKUP, "1")];
            assert_eq!(contents(&dir), owned(&expected));
        }
    }

    /// Something else can take the name after it was found to be free, so only
    /// taking it tells. Here it appears as late as that can be.
    #[test]
    fn a_backup_name_taken_at_the_last_moment_is_not_overwritten() {
        let (dir, path) = dir_with(&[("a.nav", "old")]);
        let first = dir.path().join(BACKUP);
        let link = |from: &Path, to: &Path| {
            if to == first {
                fs::write(to, "theirs").unwrap();
            }
            fs::hard_link(from, to)
        };
        let steps = Steps {
            link: &link,
            ..REAL
        };
        let saved = save_with(&path, NEW, STAMP, &steps).unwrap();
        assert_eq!(saved.backup, Some(dir.path().join(BACKUP_2)));
        let expected = [("a.nav", "new"), (BACKUP_2, "old"), (BACKUP, "theirs")];
        assert_eq!(contents(&dir), owned(&expected));
    }

    #[test]
    fn a_file_with_the_name_of_the_tmp_file_is_left_alone() {
        let theirs = ("a.nav.tmp", "theirs");
        let (dir, path) = dir_with(&[("a.nav", "old"), theirs]);
        let steps = Steps {
            rename: &no_publishing,
            ..REAL
        };
        save_with(&path, NEW, STAMP, &steps).unwrap_err();
        assert_eq!(contents(&dir), owned(&[("a.nav", "old"), theirs]));

        save_replacing(&path, b"new", STAMP).unwrap();
        let expected = [("a.nav", "new"), (BACKUP, "old"), theirs];
        assert_eq!(contents(&dir), owned(&expected));
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_with_the_name_of_the_tmp_file_is_left_alone() {
        let (dir, path) = dir_with(&[("target", "theirs")]);
        let link = dir.path().join("a.nav.tmp");
        std::os::unix::fs::symlink("target", &link).unwrap();
        save_replacing(&path, b"new", STAMP).unwrap();
        assert_eq!(fs::read_link(&link).unwrap(), Path::new("target"));
        let expected = [
            ("a.nav", "new"),
            ("a.nav.tmp", "theirs"),
            ("target", "theirs"),
        ];
        assert_eq!(contents(&dir), owned(&expected));
    }

    /// The new file is complete before anything happens to the old one.
    #[test]
    fn the_old_file_is_in_place_until_the_new_one_is() {
        let (dir, path) = dir_with(&[("a.nav", "old")]);
        let rename = |from: &Path, to: &Path| {
            assert_eq!(fs::read(from).unwrap(), b"new");
            let expected = [("a.nav", "old"), (BACKUP, "old"), ("a.nav.tmp", "new")];
            assert_eq!(contents(&dir), owned(&expected));
            fs::rename(from, to)
        };
        let steps = Steps {
            rename: &rename,
            ..REAL
        };
        save_with(&path, NEW, STAMP, &steps).unwrap();
        assert_eq!(contents(&dir), owned(&[("a.nav", "new"), (BACKUP, "old")]));
    }

    #[test]
    fn a_failed_write_changes_nothing() {
        let write = |file: File, _: Contents| {
            write_synced(file, &|out| out.write_all(b"ne"))?;
            Err(io::Error::other("no room"))
        };
        for before in [&[("a.nav", "old")][..], &[]] {
            let (dir, path) = dir_with(before);
            let steps = Steps {
                write: &write,
                ..REAL
            };
            let error = save_with(&path, NEW, STAMP, &steps).unwrap_err();
            let expected = format!("cannot write {}: no room", path.display());
            assert_eq!(error.to_string(), expected);
            assert_eq!(contents(&dir), owned(before));
        }
    }

    #[test]
    fn a_failed_backup_changes_nothing() {
        let (dir, path) = dir_with(&[("a.nav", "old")]);
        let steps = Steps {
            link: &no_links,
            rename: &|_, _| Err(io::Error::other("no room")),
            ..REAL
        };
        let error = save_with(&path, NEW, STAMP, &steps).unwrap_err();
        let expected = format!("cannot back up {}: no room", path.display());
        assert_eq!(error.to_string(), expected);
        assert_eq!(contents(&dir), owned(&[("a.nav", "old")]));
    }

    #[test]
    fn a_failed_rename_changes_nothing() {
        for link in [REAL.link, &no_links] {
            let (dir, path) = dir_with(&[("a.nav", "old")]);
            let steps = Steps {
                link,
                rename: &no_publishing,
                ..REAL
            };
            let error = save_with(&path, NEW, STAMP, &steps).unwrap_err();
            let expected = format!("cannot write {}: no room", path.display());
            assert_eq!(error.to_string(), expected);
            assert_eq!(contents(&dir), owned(&[("a.nav", "old")]));
        }
    }

    /// Then at least the error says where it is.
    #[test]
    fn an_old_file_that_cannot_be_put_back_is_kept() {
        let (dir, path) = dir_with(&[("a.nav", "old")]);
        let rename = |from: &Path, to: &Path| {
            if to == path {
                return Err(io::Error::other("no room"));
            }
            fs::rename(from, to)
        };
        let steps = Steps {
            link: &no_links,
            rename: &rename,
            ..REAL
        };
        let error = save_with(&path, NEW, STAMP, &steps).unwrap_err();
        assert!(error.to_string().contains(BACKUP), "{error}");
        assert_eq!(contents(&dir), owned(&[(BACKUP, "old")]));
    }

    #[test]
    fn a_directory_is_left_where_it_is() {
        let (dir, path) = dir_with(&[]);
        fs::create_dir(&path).unwrap();
        let error = save_replacing(&path, b"new", STAMP).unwrap_err();
        let expected = format!("{} is a directory", path.display());
        assert_eq!(error.to_string(), expected);
        assert!(path.is_dir());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
