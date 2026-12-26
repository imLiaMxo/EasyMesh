//! A loose folder of content on disk.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use super::{check_size, has_extension, list_directory, ContentError, ContentPath, Source};

/// Most directories whose listings are kept. Game folders and large addons have
/// some thousands.
const MAX_LISTINGS: usize = 65_536;

/// Content in a folder, matched ignoring ASCII case on any filesystem.
///
/// Only names found by listing a directory are ever opened, and each must
/// resolve to somewhere inside the root.
///
/// The names in a directory are read once, when they are first needed, and kept
/// for as long as the source is. Files that are added to it or renamed after that
/// are not seen until a new source is made.
pub struct DirSource {
    name: String,
    /// Canonical, or `None` if there is no such folder.
    root: Option<PathBuf>,
    /// By canonical path.
    listings: Mutex<HashMap<PathBuf, Arc<Listing>>>,
    max_listings: usize,
}

impl DirSource {
    /// Game folders are optional: a root that cannot be found gives a source
    /// that contains nothing.
    pub fn new(root: PathBuf, name: String) -> DirSource {
        DirSource {
            name,
            root: fs::canonicalize(root).ok(),
            listings: Mutex::default(),
            max_listings: MAX_LISTINGS,
        }
    }

    /// What is in a directory, given by its canonical path. `None` if there is no
    /// such directory, which is not remembered, and neither are errors.
    fn listing(&self, directory: &Path) -> io::Result<Option<Arc<Listing>>> {
        // The lock is not held while the disk is read, so that a slow directory
        // does not hold up lookups in others. Nothing can panic while it is held.
        let lock = || self.listings.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(known) = lock().get(directory) {
            return Ok(Some(Arc::clone(known)));
        }
        let Some(listing) = Listing::read(directory)? else {
            return Ok(None);
        };
        let listing = Arc::new(listing);
        let mut listings = lock();
        if listings.len() < self.max_listings {
            // Of two threads that read it at once, the first is right.
            let kept = listings.entry(directory.to_path_buf()).or_insert(listing);
            return Ok(Some(Arc::clone(kept)));
        }
        Ok(Some(listing))
    }

    /// Follows the components, which are in lower case, down from the root. `None`
    /// if one is missing or leads outside the root.
    fn resolve<'a>(
        &self,
        components: impl Iterator<Item = &'a str>,
    ) -> io::Result<Option<PathBuf>> {
        let Some(root) = &self.root else {
            return Ok(None);
        };
        let mut current = root.clone();
        for component in components {
            let Some(listing) = self.listing(&current)? else {
                return Ok(None);
            };
            let Some(entry) = listing.find(component) else {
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
}

impl Source for DirSource {
    fn name(&self) -> &str {
        &self.name
    }

    fn contains(&self, path: &ContentPath) -> bool {
        matches!(self.file(path), Ok(Some(_)))
    }

    fn read_limited(&self, path: &ContentPath, max: u64) -> Result<Option<Vec<u8>>, ContentError> {
        let Some((real, length)) = self.file(path)? else {
            return Ok(None);
        };
        check_size(&self.name, path, length, max)?;
        let Some(file) = absent_as_none(File::open(real))? else {
            return Ok(None);
        };
        // The file may have grown since its size was taken.
        let mut bytes = Vec::new();
        file.take(max.saturating_add(1)).read_to_end(&mut bytes)?;
        check_size(&self.name, path, bytes.len() as u64, max)?;
        Ok(Some(bytes))
    }

    fn size(&self, path: &ContentPath) -> Option<u64> {
        self.file(path).ok()?.map(|(_, length)| length)
    }

    /// Links that cannot be followed are left out, unless that leaves nothing: then
    /// the first of them is the error.
    fn list(&self, prefix: &str, extension: &str) -> Result<Vec<ContentPath>, ContentError> {
        let Some(directory) = list_directory(prefix) else {
            return Ok(Vec::new());
        };
        let components = directory.iter().flat_map(|d| d.as_str().split('/'));
        let Some(real) = self.resolve(components)? else {
            return Ok(Vec::new());
        };
        let Some(listing) = self.listing(&real)? else {
            return Ok(Vec::new());
        };
        let mut found = Vec::new();
        let mut first_error = None;
        for entry in &listing.entries {
            // A backslash is part of a name on Unix, not a separator.
            let is_wanted = |name: &&str| !name.contains('\\') && has_extension(name, extension);
            let Some(name) = entry.name.to_str().filter(is_wanted) else {
                continue;
            };
            // What is directly in a folder can only be elsewhere if it is a link.
            let is_file = entry.is_plain_file
                || match self.confine(&real.join(name)) {
                    Ok(target) => target.is_some_and(|t| t.is_file()),
                    Err(error) => {
                        first_error.get_or_insert(error);
                        false
                    }
                };
            if is_file {
                found.extend(match &directory {
                    Some(d) => ContentPath::new(&format!("{}/{name}", d.as_str())),
                    None => ContentPath::new(name),
                });
            }
        }
        if let Some(error) = first_error.filter(|_| found.is_empty()) {
            return Err(error.into());
        }
        found.sort();
        found.dedup();
        Ok(found)
    }
}

/// What was in a directory when it was first looked at.
struct Listing {
    entries: Vec<Listed>,
    /// The position in `entries` of the one that a name stands for, by that name
    /// in lower case (ASCII).
    by_name: HashMap<Box<[u8]>, usize>,
}

struct Listed {
    name: OsString,
    /// Is a file and not a link to one.
    is_plain_file: bool,
}

impl Listing {
    /// `None` if there is no such directory.
    fn read(directory: &Path) -> io::Result<Option<Listing>> {
        let Some(found) = absent_as_none(fs::read_dir(directory))? else {
            return Ok(None);
        };
        let mut entries = Vec::new();
        for entry in found {
            let entry = entry?;
            entries.push(Listed {
                name: entry.file_name(),
                is_plain_file: entry.file_type().is_ok_and(|kind| kind.is_file()),
            });
        }
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        let mut by_name = HashMap::with_capacity(entries.len());
        for (position, entry) in entries.iter().enumerate() {
            let name = entry.name.as_encoded_bytes();
            let lower = name.to_ascii_lowercase();
            // The name that is lower case already goes before the first in order.
            let is_exact = lower == name;
            let slot = by_name.entry(lower.into_boxed_slice()).or_insert(position);
            if is_exact {
                *slot = position;
            }
        }
        Ok(Some(Listing { entries, by_name }))
    }

    /// The entry whose name is `wanted`, which is in lower case, ignoring ASCII
    /// case: the exact name if present, otherwise the first in sorted order.
    fn find(&self, wanted: &str) -> Option<&OsStr> {
        let position = *self.by_name.get(wanted.as_bytes())?;
        Some(&self.entries[position].name)
    }
}

/// Turns "there is nothing at that path" into `None`, keeping real failures.
pub(crate) fn absent_as_none<T>(result: io::Result<T>) -> io::Result<Option<T>> {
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
        assert_eq!(names(&source.list("", "txt").unwrap()), ["a.txt", "b.txt"]);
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
        assert_eq!(names(&source.list("maps/", "bsp").unwrap()), expected);
        assert_eq!(names(&source.list("MAPS", "BSP").unwrap()), expected);
        assert!(source.list("sounds/", "wav").unwrap().is_empty());
        assert!(source.list("../", "bsp").unwrap().is_empty());
    }

    #[test]
    fn dir_source_with_a_missing_root_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        let source = source(&dir.path().join("not here"));
        assert!(source.read(&path("a.txt")).unwrap().is_none());
        assert!(!source.contains(&path("a.txt")));
        assert!(source.list("", "txt").unwrap().is_empty());
    }

    #[test]
    fn dir_source_refuses_files_over_the_cap() {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), "four", b"1234");
        put(dir.path(), "five", b"12345");
        let source = source(dir.path());
        let read = |name| source.read_limited(&path(name), 4);
        assert_eq!(read("four").unwrap().unwrap(), b"1234");
        match read("five") {
            Err(ContentError::TooLarge { source_name, path }) => {
                assert_eq!((source_name.as_str(), path.as_str()), ("test", "five"));
            }
            other => panic!("unexpected: {other:?}"),
        }
    }

    /// The file takes no space on disk but has a terabyte to read, which would
    /// show. Elsewhere such a file might really be given the space.
    #[cfg(target_os = "linux")]
    #[test]
    fn dir_source_refuses_by_size_without_reading() {
        const SIZE: u64 = 1 << 40;
        let dir = tempfile::tempdir().unwrap();
        let file = File::create(dir.path().join("huge")).unwrap();
        file.set_len(SIZE).unwrap();
        let result = source(dir.path()).read_limited(&path("huge"), SIZE - 1);
        assert!(matches!(result, Err(ContentError::TooLarge { .. })));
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
        assert!(source.list("out/", "txt").unwrap().is_empty());
        assert!(source.list("", "txt").unwrap().is_empty());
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
        assert_eq!(
            names(&source.list("alias", "txt").unwrap()),
            ["alias/a.txt"]
        );
    }

    /// What the file on disk is, found without any cache.
    fn uncached(root: &Path, wanted: &str) -> Option<Vec<u8>> {
        let mut current = root.to_path_buf();
        for part in wanted.split('/') {
            let mut names: Vec<_> = fs::read_dir(&current)
                .ok()?
                .map(|entry| entry.unwrap().file_name())
                .filter(|name| name.eq_ignore_ascii_case(part))
                .collect();
            names.sort_by_key(|name| (name != part, name.clone()));
            current.push(names.first()?);
        }
        fs::read(current).ok()
    }

    #[test]
    fn cached_lookups_give_the_same_answers_as_uncached_ones() {
        let dir = tempfile::tempdir().unwrap();
        for file in [
            "Models/Props/Barrel.mdl",
            "models2/A.TXT",
            "Models/Props/Deep/Er/x.Y",
            "Models/\u{c9}t\u{e9}.mdl",
            "top",
        ] {
            put(dir.path(), file, file.as_bytes());
        }
        if cfg!(target_os = "linux") {
            for file in [
                "mix/B.txt",
                "mix/b.TXT",
                "mix/b.txt",
                "mix/C.txt",
                "mix/C.TXT",
            ] {
                put(dir.path(), file, file.as_bytes());
            }
            put(dir.path(), "Twin/upper", b"");
            put(dir.path(), "twin/lower", b"");
        }
        let cached = source(dir.path());
        for _ in 0..3 {
            for wanted in [
                "models/props/barrel.mdl",
                "models/props/barrel.phy",
                "models/props/barrel.mdl/x",
                "models/props",
                "models/props/deep/er/x.y",
                "models/props/deep/missing/x.y",
                "models/\u{c9}t\u{e9}.mdl",
                "models/\u{e9}t\u{e9}.mdl",
                "twin/upper",
                "twin/lower",
                "models2/a.txt",
                "mix/b.txt",
                "mix/c.txt",
                "missing/x",
                "top",
            ] {
                let expected = uncached(dir.path(), wanted);
                let wanted = path(wanted);
                assert_eq!(cached.read(&wanted).unwrap(), expected, "{wanted:?}");
                assert_eq!(cached.contains(&wanted), expected.is_some(), "{wanted:?}");
                let size = expected.map(|bytes| bytes.len() as u64);
                assert_eq!(cached.size(&wanted), size, "{wanted:?}");
            }
        }
        assert!(!cached.listings.lock().unwrap().is_empty());
    }

    #[test]
    fn a_full_cache_takes_no_more_but_still_answers() {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), "A/B/c.txt", b"c");
        put(dir.path(), "D/e.txt", b"e");
        let mut source = source(dir.path());
        source.max_listings = 2;
        for _ in 0..2 {
            for file in ["a/b/c.txt", "d/e.txt"] {
                assert!(source.contains(&path(file)), "{file}");
            }
            assert_eq!(names(&source.list("d", "txt").unwrap()), ["d/e.txt"]);
            assert_eq!(source.listings.lock().unwrap().len(), 2);
        }
    }

    /// Uses links that lead only to themselves, which not even root can follow.
    #[cfg(unix)]
    #[test]
    fn a_folder_that_cannot_be_listed_is_an_error() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let loop_at = |name: &str| {
            let link = dir.path().join(name);
            symlink(&link, &link).unwrap();
        };
        loop_at("maps");
        let source = source(dir.path());
        assert!(matches!(
            source.list("maps/", "bsp"),
            Err(ContentError::Io(_))
        ));
        assert!(source.list("sound/", "wav").unwrap().is_empty());

        // One bad file does not hide the others, but is not passed over either
        // if there are no others.
        put(dir.path(), "a/good.bsp", b"");
        loop_at("a/bad.bsp");
        fs::create_dir(dir.path().join("b")).unwrap();
        loop_at("b/bad.bsp");
        let source = DirSource::new(dir.path().to_path_buf(), "test".to_owned());
        assert_eq!(names(&source.list("a", "bsp").unwrap()), ["a/good.bsp"]);
        assert!(source.list("b", "bsp").is_err());
        assert!(source.list("b", "nav").unwrap().is_empty());
    }
}
