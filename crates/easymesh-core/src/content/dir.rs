//! A loose folder of content on disk.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use super::{ContentError, ContentPath, Source, MAX_CONTENT_FILE};

/// Content in a folder, matched ignoring ASCII case on any filesystem.
///
/// Only names found by listing a directory are ever opened, and each must
/// resolve to somewhere inside the root.
pub struct DirSource {
    name: String,
    /// Canonical, or `None` if there is no such folder.
    root: Option<PathBuf>,
    max_file: u64,
}

impl DirSource {
    /// Game folders are optional: a root that cannot be found gives a source
    /// that contains nothing.
    pub fn new(root: PathBuf, name: String) -> DirSource {
        DirSource::with_max_file(root, name, MAX_CONTENT_FILE)
    }

    fn with_max_file(root: PathBuf, name: String, max_file: u64) -> DirSource {
        DirSource {
            name,
            root: fs::canonicalize(root).ok(),
            max_file,
        }
    }

    /// Follows the components down from the root. `None` if one is missing or
    /// leads outside the root.
    fn resolve<'a>(
        &self,
        components: impl Iterator<Item = &'a str>,
    ) -> io::Result<Option<PathBuf>> {
        let Some(root) = &self.root else {
            return Ok(None);
        };
        let mut current = root.clone();
        for component in components {
            let Some(entry) = find_entry(&current, component)? else {
                return Ok(None);
            };
            let Some(next) = self.confine(&current.join(entry))? else {
                return Ok(None);
            };
            current = next;
        }
        Ok(Some(current))
    }

    /// The canonical form of `path`, if it exists and is inside the root.
    fn confine(&self, path: &Path) -> io::Result<Option<PathBuf>> {
        let Some(real) = absent_as_none(fs::canonicalize(path))? else {
            return Ok(None);
        };
        let inside = self.root.as_ref().is_some_and(|r| real.starts_with(r));
        Ok(inside.then_some(real))
    }

    /// The real file for a content path, with its size. Directories and special
    /// files are not content.
    fn file(&self, path: &ContentPath) -> io::Result<Option<(PathBuf, u64)>> {
        let Some(real) = self.resolve(path.as_str().split('/'))? else {
            return Ok(None);
        };
        let metadata = absent_as_none(fs::metadata(&real))?;
        Ok(metadata.filter(|m| m.is_file()).map(|m| (real, m.len())))
    }

    fn too_large(&self, path: &ContentPath) -> ContentError {
        ContentError::TooLarge {
            source_name: self.name.clone(),
            path: path.as_str().to_string(),
        }
    }
}

impl Source for DirSource {
    fn name(&self) -> &str {
        &self.name
    }

    fn contains(&self, path: &ContentPath) -> bool {
        matches!(self.file(path), Ok(Some(_)))
    }

    fn read(&self, path: &ContentPath) -> Result<Option<Vec<u8>>, ContentError> {
        let Some((real, length)) = self.file(path)? else {
            return Ok(None);
        };
        if length > self.max_file {
            return Err(self.too_large(path));
        }
        let Some(file) = absent_as_none(File::open(real))? else {
            return Ok(None);
        };
        // The file may have grown since its size was taken.
        let mut bytes = Vec::new();
        file.take(self.max_file + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > self.max_file {
            return Err(self.too_large(path));
        }
        Ok(Some(bytes))
    }

    fn list(&self, prefix: &str, extension: &str) -> Vec<ContentPath> {
        let trimmed = prefix.trim_matches(['/', '\\']);
        let directory = if trimmed.is_empty() {
            None
        } else {
            match ContentPath::new(trimmed) {
                Some(directory) => Some(directory),
                None => return Vec::new(),
            }
        };
        let components = directory.iter().flat_map(|d| d.as_str().split('/'));
        let Ok(Some(real)) = self.resolve(components) else {
            return Vec::new();
        };
        let Ok(entries) = fs::read_dir(real) else {
            return Vec::new();
        };
        let mut found: Vec<ContentPath> = entries
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name();
                let name = name.to_str()?;
                // A backslash is part of a name on Unix, not a separator.
                let matches = !name.contains('\\')
                    && Path::new(name)
                        .extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case(extension));
                if !matches || !self.confine(&entry.path()).ok()??.is_file() {
                    return None;
                }
                match &directory {
                    Some(d) => ContentPath::new(&format!("{}/{name}", d.as_str())),
                    None => ContentPath::new(name),
                }
            })
            .collect();
        found.sort();
        found.dedup();
        found
    }
}

/// The entry of `directory` whose name is `wanted` ignoring ASCII case: the
/// exact name if present, otherwise the first in sorted order. A cache of
/// directory names would go here.
fn find_entry(directory: &Path, wanted: &str) -> io::Result<Option<OsString>> {
    let Some(entries) = absent_as_none(fs::read_dir(directory))? else {
        return Ok(None);
    };
    let mut best: Option<OsString> = None;
    for entry in entries {
        let name = entry?.file_name();
        if !name
            .as_encoded_bytes()
            .eq_ignore_ascii_case(wanted.as_bytes())
        {
            continue;
        }
        if name == wanted {
            return Ok(Some(name));
        }
        if best.as_ref().is_none_or(|b| name < *b) {
            best = Some(name);
        }
    }
    Ok(best)
}

/// Turns "there is nothing at that path" into `None`, keeping real failures.
fn absent_as_none<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::*;

    fn path(raw: &str) -> ContentPath {
        ContentPath::new(raw).unwrap()
    }

    fn put(root: &Path, file: &str, bytes: &[u8]) {
        let file = root.join(file);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, bytes).unwrap();
    }

    fn source(root: &Path) -> DirSource {
        DirSource::new(root.to_path_buf(), "test".to_string())
    }

    fn names(list: &[ContentPath]) -> Vec<&str> {
        list.iter().map(ContentPath::as_str).collect()
    }

    #[test]
    fn dir_source_reads_ignoring_case() {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), "Models/Props/Barrel.mdl", b"barrel");
        let source = source(dir.path());
        let wanted = path("models/props/barrel.mdl");
        assert_eq!(source.read(&wanted).unwrap().unwrap(), b"barrel");
        assert!(source.contains(&wanted));
        assert_eq!(source.name(), "test");
    }

    #[test]
    fn dir_source_misses_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), "models/props/barrel.mdl", b"barrel");
        let source = source(dir.path());
        for miss in [
            "models/props/crate.mdl",
            "materials/x.vmt",
            "models/props",
            "models/props/barrel.mdl/x",
        ] {
            assert!(source.read(&path(miss)).unwrap().is_none(), "{miss}");
            assert!(!source.contains(&path(miss)), "{miss}");
        }
    }

    // Needs a filesystem that can hold names differing only in case.
    #[cfg(target_os = "linux")]
    #[test]
    fn dir_source_prefers_the_exact_case_then_sorted_order() {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), "A.txt", b"upper");
        put(dir.path(), "a.txt", b"lower");
        put(dir.path(), "B.TXT", b"first sorted");
        put(dir.path(), "B.txt", b"second sorted");
        let source = source(dir.path());
        assert_eq!(source.read(&path("a.txt")).unwrap().unwrap(), b"lower");
        assert_eq!(
            source.read(&path("b.txt")).unwrap().unwrap(),
            b"first sorted"
        );
        assert_eq!(names(&source.list("", "txt")), ["a.txt", "b.txt"]);
    }

    #[test]
    fn dir_source_lists_by_prefix_and_extension() {
        let dir = tempfile::tempdir().unwrap();
        for file in ["Maps/b.BSP", "Maps/a.bsp", "Maps/c.nav", "Maps/sub/d.bsp"] {
            put(dir.path(), file, b"x");
        }
        fs::create_dir(dir.path().join("Maps/folder.bsp")).unwrap();
        let source = source(dir.path());
        let expected = ["maps/a.bsp", "maps/b.bsp"];
        assert_eq!(names(&source.list("maps/", "bsp")), expected);
        assert_eq!(names(&source.list("MAPS", "BSP")), expected);
        assert!(source.list("sounds/", "wav").is_empty());
        assert!(source.list("../", "bsp").is_empty());
    }

    #[test]
    fn dir_source_with_a_missing_root_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        let source = source(&dir.path().join("not here"));
        assert!(source.read(&path("a.txt")).unwrap().is_none());
        assert!(!source.contains(&path("a.txt")));
        assert!(source.list("", "txt").is_empty());
    }

    #[test]
    fn dir_source_refuses_files_over_the_cap() {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), "four", b"1234");
        put(dir.path(), "five", b"12345");
        let source = DirSource::with_max_file(dir.path().to_path_buf(), "test".to_string(), 4);
        assert_eq!(source.read(&path("four")).unwrap().unwrap(), b"1234");
        match source.read(&path("five")) {
            Err(ContentError::TooLarge { source_name, path }) => {
                assert_eq!((source_name.as_str(), path.as_str()), ("test", "five"));
            }
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[cfg(unix)]
    #[test]
    fn dir_source_does_not_follow_a_symlink_out_of_its_root() {
        use std::os::unix::fs::symlink;

        let outside = tempfile::tempdir().unwrap();
        put(outside.path(), "secret.txt", b"secret");
        let dir = tempfile::tempdir().unwrap();
        symlink(outside.path(), dir.path().join("out")).unwrap();
        symlink(
            outside.path().join("secret.txt"),
            dir.path().join("secret.txt"),
        )
        .unwrap();
        let source = source(dir.path());
        for escape in ["out/secret.txt", "secret.txt"] {
            assert!(source.read(&path(escape)).unwrap().is_none(), "{escape}");
            assert!(!source.contains(&path(escape)), "{escape}");
        }
        assert!(source.list("out/", "txt").is_empty());
        assert!(source.list("", "txt").is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn dir_source_follows_a_symlink_that_stays_inside_its_root() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), "real/a.txt", b"a");
        symlink(dir.path().join("real"), dir.path().join("alias")).unwrap();
        // The root itself may be reached through a symlink.
        let elsewhere = tempfile::tempdir().unwrap();
        let link = elsewhere.path().join("root");
        symlink(dir.path(), &link).unwrap();
        let source = source(&link);
        assert_eq!(source.read(&path("alias/a.txt")).unwrap().unwrap(), b"a");
        assert_eq!(names(&source.list("alias", "txt")), ["alias/a.txt"]);
    }
}
