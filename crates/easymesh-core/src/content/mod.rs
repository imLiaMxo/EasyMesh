//! Read-by-path access to game content, stacked from several sources.

use std::path::Path;
use std::sync::Arc;

use crate::bsp::Bsp;

mod dir;
mod gma;
mod kv;
mod vpk;
mod zip;

pub(crate) use dir::absent_as_none;
pub use dir::DirSource;
pub(crate) use gma::is_plain_addon;
pub use gma::GmaSource;
#[cfg(any(test, feature = "test-support"))]
pub use gma::{write_gma, write_gma_with};
pub(crate) use kv::MAX_KV_TEXT;
pub use kv::{parse_kv, Kv, KvValue};
pub use vpk::VpkSource;
#[cfg(any(test, feature = "test-support"))]
pub use vpk::{write_vpk, write_vpk_with_preload};
pub use zip::ZipSource;

/// Longest content path accepted, in bytes. Real Source paths stay well under
/// this; the cap keeps names from untrusted files small.
const MAX_PATH_BYTES: usize = 512;

/// Largest single content file a source will return, so that a damaged or
/// hostile entry cannot make the library allocate without bound.
pub const MAX_CONTENT_FILE: u64 = 256 * 1024 * 1024;

/// A normalised content path: lower-case (ASCII), `/` separators, no leading
/// `/`, and no empty, `.` or `..` components.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ContentPath(String);

impl ContentPath {
    /// Normalises a name from a map or archive. Returns `None` for anything
    /// that could mean something other than a file below a source's root:
    /// such names are refused, never repaired.
    pub fn new(raw: &str) -> Option<ContentPath> {
        let unified = raw.replace('\\', "/");
        let path = unified.trim_start_matches('/');
        // An empty path splits into one empty component, so it is refused too.
        let bad_part = |part: &str| matches!(part, "" | "." | "..");
        if path.len() > MAX_PATH_BYTES
            || path.contains(|c: char| c == ':' || c.is_control())
            || path.split('/').any(bad_part)
        {
            return None;
        }
        Some(ContentPath(path.to_ascii_lowercase()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The same path with the file name's extension replaced, or appended if
    /// it has none. `ext` is given without the dot and must be a plain
    /// extension, not part of a path.
    pub fn with_extension(&self, ext: &str) -> ContentPath {
        debug_assert!(!ext.contains(['/', '\\', ':']));
        let name_start = self.0.rfind('/').map_or(0, |slash| slash + 1);
        let stem_end = match self.0[name_start..].rfind('.') {
            // A leading dot starts a hidden file's name, not an extension.
            Some(dot) if dot > 0 => name_start + dot,
            _ => self.0.len(),
        };
        ContentPath(format!(
            "{}.{}",
            &self.0[..stem_end],
            ext.to_ascii_lowercase()
        ))
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ContentError {
    #[error("could not read game content: {0}")]
    Io(#[from] std::io::Error),
    #[error("{source_name} is corrupt: {what}")]
    Corrupt {
        source_name: String,
        what: &'static str,
    },
    #[error("{path} in {source_name} is too large")]
    TooLarge { source_name: String, path: String },
}

/// One place game content can be read from.
pub trait Source: Send + Sync {
    /// Short name for reports, such as `garrysmod_dir.vpk` or `map`.
    fn name(&self) -> &str;
    fn contains(&self, path: &ContentPath) -> bool;
    /// The file's bytes, or `Ok(None)` if this source does not have it. A file
    /// that says it has more than `max` bytes is refused as
    /// [`ContentError::TooLarge`] before any of it is allocated or unpacked.
    fn read_limited(&self, path: &ContentPath, max: u64) -> Result<Option<Vec<u8>>, ContentError>;
    /// [`Source::read_limited`], for files of up to [`MAX_CONTENT_FILE`].
    fn read(&self, path: &ContentPath) -> Result<Option<Vec<u8>>, ContentError> {
        self.read_limited(path, MAX_CONTENT_FILE)
    }
    /// The file's size in bytes, if this source has it and can say without
    /// reading it.
    fn size(&self, _path: &ContentPath) -> Option<u64> {
        None
    }
    /// Files directly inside the directory `prefix` (such as `maps/`) with the
    /// given extension (without the dot), sorted. A directory that is not there
    /// has none; one that is there but cannot be read is an error.
    fn list(&self, prefix: &str, extension: &str) -> Result<Vec<ContentPath>, ContentError>;
}

/// Refuses a file of `size` bytes if that is more than `max`.
fn check_size(source: &str, path: &ContentPath, size: u64, max: u64) -> Result<(), ContentError> {
    if size > max {
        return Err(ContentError::TooLarge {
            source_name: source.to_owned(),
            path: path.as_str().to_owned(),
        });
    }
    Ok(())
}

/// What a map can use: the files packed into it, which come first, and then
/// `rest`, whose sources are shared and not opened again. If the map's archive is damaged it is left out, and the second value
/// says so to the user.
pub fn map_search_path(bsp: &Bsp, rest: &SearchPath) -> (SearchPath, Option<String>) {
    let mut content = SearchPath::default();
    let warning = match ZipSource::new(bsp.pakfile.clone(), "map".to_owned()) {
        Ok(packed) => {
            content.sources.push(Arc::new(packed));
            None
        }
        Err(error) => Some(format!(
            "the files packed into the map could not be used: {error}"
        )),
    };
    content.sources.extend(rest.shared().cloned());
    (content, warning)
}

/// The directory that a [`Source::list`] prefix names: `Some(None)` for the
/// root, and `None` if no directory can have that name.
fn list_directory(prefix: &str) -> Option<Option<ContentPath>> {
    let trimmed = prefix.trim_matches(['/', '\\']);
    if trimmed.is_empty() {
        return Some(None);
    }
    ContentPath::new(trimmed).map(Some)
}

/// Whether [`Source::list`] asks for a file of this name.
fn has_extension(name: &str, extension: &str) -> bool {
    let found = Path::new(name).extension();
    found.is_some_and(|e| e.eq_ignore_ascii_case(extension))
}

/// [`Source::list`] for a source that holds an index of its files, given in
/// sorted order.
fn list_index<'a>(
    paths: impl Iterator<Item = &'a ContentPath>,
    prefix: &str,
    extension: &str,
) -> Vec<ContentPath> {
    let Some(directory) = list_directory(prefix) else {
        return Vec::new();
    };
    let directory = directory.map_or_else(String::new, |d| format!("{}/", d.as_str()));
    let is_listed = |path: &&ContentPath| {
        let name = path.as_str().strip_prefix(&directory);
        name.is_some_and(|n| !n.contains('/') && has_extension(n, extension))
    };
    paths.filter(is_listed).cloned().collect()
}

/// Sources in priority order. A clone shares the sources but not the order, so
/// adding to one does not affect the other.
#[derive(Clone, Default)]
pub struct SearchPath {
    sources: Vec<Arc<dyn Source>>,
}

impl SearchPath {
    /// Adds a source below those already present: earlier sources win. It is
    /// given as a `Box<dyn Source>` or an `Arc<dyn Source>`.
    pub fn push(&mut self, source: impl Into<Arc<dyn Source>>) {
        self.sources.push(source.into());
    }

    /// Adds a source so that `index` others come before it, or below all of them
    /// if there are fewer.
    pub fn insert(&mut self, index: usize, source: impl Into<Arc<dyn Source>>) {
        let index = index.min(self.sources.len());
        self.sources.insert(index, source.into());
    }

    /// The file's bytes and the name of the source that had it. A source that
    /// fails does not hide a later one; the first failure is returned only if
    /// no source can supply the file.
    ///
    /// Files that say they have more than `max` bytes are refused as in
    /// [`Source::read_limited`].
    pub fn read_limited(
        &self,
        path: &ContentPath,
        max: u64,
    ) -> Result<Option<(Vec<u8>, &str)>, ContentError> {
        let mut first_error = None;
        for source in &self.sources {
            match source.read_limited(path, max) {
                Ok(Some(bytes)) => return Ok(Some((bytes, source.name()))),
                Ok(None) => {}
                Err(error) => {
                    first_error.get_or_insert(error);
                }
            }
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(None),
        }
    }

    /// [`SearchPath::read_limited`], for files of up to [`MAX_CONTENT_FILE`].
    pub fn read(&self, path: &ContentPath) -> Result<Option<(Vec<u8>, &str)>, ContentError> {
        self.read_limited(path, MAX_CONTENT_FILE)
    }

    /// The name of the first source that contains the file, going by
    /// [`Source::contains`]. Nothing is read, so the file may turn out to be
    /// damaged there, and [`SearchPath::read`] then goes on to a later source.
    pub fn find(&self, path: &ContentPath) -> Option<&str> {
        self.sources
            .iter()
            .find(|source| source.contains(path))
            .map(|source| source.name())
    }

    pub fn sources(&self) -> impl Iterator<Item = &dyn Source> {
        self.sources.iter().map(|source| source.as_ref())
    }

    /// Like [`SearchPath::sources`], in a form that can go into another path.
    pub fn shared(&self) -> impl Iterator<Item = &Arc<dyn Source>> {
        self.sources.iter()
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::bsp::MapBuilder;

    fn path(raw: &str) -> ContentPath {
        ContentPath::new(raw).unwrap()
    }

    #[test]
    fn paths_are_normalised() {
        assert_eq!(
            path("Models\\Props\\Barrel.MDL").as_str(),
            "models/props/barrel.mdl"
        );
        assert_eq!(path("//\\maps/a.bsp").as_str(), "maps/a.bsp");
    }

    #[test]
    fn only_ascii_is_lower_cased() {
        assert_eq!(path("Maps/\u{c9}A.bsp").as_str(), "maps/\u{c9}a.bsp");
    }

    #[test]
    fn path_tricks_are_refused() {
        for bad in [
            "",
            "/",
            "\\\\",
            ".",
            "..",
            "../x",
            "a/..",
            "a/../b",
            "/../x",
            "..\\..\\x",
            "a/./b",
            "./a",
            "a//b",
            "a\\\\b",
            "a/",
            "c:/x",
            "c:x",
            "a/b:stream",
            "a\0b",
            "a\nb",
            "a\tb",
            "a\u{7f}b",
            "a\u{85}b",
        ] {
            assert!(ContentPath::new(bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn long_paths_are_refused() {
        assert!(ContentPath::new(&"a".repeat(512)).is_some());
        assert!(ContentPath::new(&"a".repeat(513)).is_none());
    }

    #[test]
    fn with_extension_replaces_or_appends() {
        assert_eq!(
            path("models/a.mdl").with_extension("phy").as_str(),
            "models/a.phy"
        );
        assert_eq!(
            path("models/a.dx90.vtx").with_extension("PHY").as_str(),
            "models/a.dx90.phy"
        );
        assert_eq!(
            path("models/a").with_extension("phy").as_str(),
            "models/a.phy"
        );
        assert_eq!(
            path("mod.v2/a").with_extension("phy").as_str(),
            "mod.v2/a.phy"
        );
        assert_eq!(path(".hidden").with_extension("x").as_str(), ".hidden.x");
    }

    /// A source that fails for every path.
    struct Broken(&'static str);

    fn broken(name: &'static str) -> Box<dyn Source> {
        Box::new(Broken(name))
    }

    impl Source for Broken {
        fn name(&self) -> &str {
            self.0
        }
        fn contains(&self, _: &ContentPath) -> bool {
            false
        }
        fn read_limited(&self, _: &ContentPath, _: u64) -> Result<Option<Vec<u8>>, ContentError> {
            Err(ContentError::Corrupt {
                source_name: self.0.to_string(),
                what: "test",
            })
        }
        fn list(&self, _: &str, _: &str) -> Result<Vec<ContentPath>, ContentError> {
            Ok(Vec::new())
        }
    }

    fn dir_with(file: &str, bytes: &[u8], name: &str) -> (tempfile::TempDir, Arc<dyn Source>) {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(file), bytes).unwrap();
        let source = DirSource::new(dir.path().to_path_buf(), name.to_string());
        (dir, Arc::new(source))
    }

    #[test]
    fn earlier_sources_win() {
        let (_a, first) = dir_with("x.txt", b"first", "first");
        let (_b, second) = dir_with("x.txt", b"second", "second");
        let mut search = SearchPath::default();
        search.push(first);
        search.push(second);

        let (bytes, name) = search.read(&path("x.txt")).unwrap().unwrap();
        assert_eq!((bytes.as_slice(), name), (&b"first"[..], "first"));
        assert_eq!(search.find(&path("x.txt")), Some("first"));
        assert_eq!(search.find(&path("y.txt")), None);
        assert!(search.read(&path("y.txt")).unwrap().is_none());
        let names: Vec<&str> = search.sources().map(|s| s.name()).collect();
        assert_eq!(names, ["first", "second"]);
    }

    #[test]
    fn a_broken_source_does_not_hide_a_later_good_one() {
        let (_dir, good) = dir_with("x.txt", b"good", "good");
        let mut search = SearchPath::default();
        search.push(broken("broken"));
        search.push(good);

        let (bytes, name) = search.read(&path("x.txt")).unwrap().unwrap();
        assert_eq!((bytes.as_slice(), name), (&b"good"[..], "good"));
    }

    #[test]
    fn the_first_error_is_reported_when_no_source_has_the_file() {
        let mut search = SearchPath::default();
        search.push(broken("one"));
        search.push(broken("two"));

        match search.read(&path("x.txt")) {
            Err(ContentError::Corrupt { source_name, .. }) => assert_eq!(source_name, "one"),
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn the_limit_reaches_every_source() {
        let (_a, first) = dir_with("x.txt", b"12345", "first");
        let (_b, second) = dir_with("x.txt", b"1234", "second");
        let mut search = SearchPath::default();
        search.push(first);
        search.push(second);

        let read = |max| search.read_limited(&path("x.txt"), max);
        assert_eq!(read(5).unwrap().unwrap().1, "first");
        assert_eq!(read(4).unwrap().unwrap().1, "second");
        assert!(
            matches!(read(3), Err(ContentError::TooLarge { source_name, .. }) if source_name == "first")
        );
    }

    fn names(search: &SearchPath) -> Vec<&str> {
        search.sources().map(|s| s.name()).collect()
    }

    #[test]
    fn extending_a_clone_leaves_the_original_unchanged() {
        let mut original = SearchPath::default();
        original.push(broken("one"));
        original.push(broken("two"));

        let mut copy = original.clone();
        copy.insert(1, broken("after the first"));
        copy.insert(99, broken("last"));
        for source in original.shared() {
            copy.push(source.clone());
        }
        assert_eq!(
            names(&copy),
            ["one", "after the first", "two", "last", "one", "two"]
        );
        assert_eq!(names(&original), ["one", "two"]);
        // They are the same sources, not opened again.
        let first = |path: &SearchPath| path.shared().next().unwrap().clone();
        assert!(Arc::ptr_eq(&first(&original), &first(&copy)));
    }

    #[test]
    fn maps_can_share_the_rest_of_their_search_paths() {
        let (_dir, game) = dir_with("game.txt", b"game", "game");
        let mut rest = SearchPath::default();
        rest.push(game);
        let resolve = |contents: &[u8]| {
            let map = MapBuilder::new().packed_file("a.txt", contents).build();
            map_search_path(&Bsp::parse(&map).unwrap(), &rest).0
        };
        let (first, second) = (resolve(b"first"), resolve(b"second"));
        let read = |search: &SearchPath, file| search.read(&path(file)).unwrap().unwrap().0;
        assert_eq!(read(&first, "a.txt"), b"first");
        assert_eq!(read(&second, "a.txt"), b"second");
        for search in [&first, &second] {
            assert_eq!(read(search, "game.txt"), b"game");
            assert_eq!(names(search), ["map", "game"]);
        }
        assert_eq!(names(&rest), ["game"]);
    }

    #[test]
    fn search_path_is_send_and_sync() {
        fn check<T: Send + Sync>() {}
        check::<SearchPath>();
    }

    #[test]
    fn the_map_s_own_files_come_first() {
        let packed = MapBuilder::new().packed_file("a.txt", b"map").build();
        let path = ContentPath::new("a.txt").unwrap();
        let read = |bsp: &Bsp, rest: &SearchPath| {
            let (content, warning) = map_search_path(bsp, rest);
            let found = content.read(&path).unwrap();
            (found.map(|(b, name)| (b, name.to_owned())), warning)
        };
        let game = || {
            let (dir, source) = dir_with("a.txt", b"game", "game");
            let mut rest = SearchPath::default();
            rest.push(source);
            (dir, rest)
        };

        let mut bsp = Bsp::parse(&packed).unwrap();
        let (_dir, rest) = game();
        let from_map = Some((b"map".to_vec(), "map".to_owned()));
        assert_eq!(read(&bsp, &rest), (from_map, None));

        // The packed files are not copied for it.
        let search = map_search_path(&bsp, &SearchPath::default());
        assert_eq!(Arc::strong_count(&bsp.pakfile), 2);
        drop(search);

        // Damage leaves the rest usable, and is reported.
        bsp.pakfile = b"PK but not an archive".as_slice().into();
        let (_dir, rest) = game();
        let (found, warning) = read(&bsp, &rest);
        let from_game = Some((b"game".to_vec(), "game".to_owned()));
        assert_eq!(found, from_game);
        assert!(warning.unwrap().contains("packed into the map"));

        // Having no packed files is not damage.
        let bsp = Bsp::parse(&MapBuilder::new().build()).unwrap();
        assert_eq!(read(&bsp, &SearchPath::default()), (None, None));
    }
}
