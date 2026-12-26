//! VPK archives, where Source games keep most of their content: a directory
//! file holding a tree of names, with the data either after the tree or in
//! numbered files beside it.
//!
//! The format is not defined in the SDK. This follows its publicly documented
//! layout (versions 1 and 2) and is not yet verified against real files.
//! Checksums and the version 2 sections after the data are not read.

use std::collections::btree_map::{self, BTreeMap};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use super::{check_size, list_index, ContentError, ContentPath, Source};
use crate::bytes::{u16_at, u32_at};

const SIGNATURE: u32 = 0x55AA_1234;

/// Signature, version and tree size.
const HEADER_SIZE_V1: usize = 12;
/// Version 2 adds the sizes of four sections that follow the tree.
const HEADER_SIZE_V2: usize = 28;

/// CRC, preload length, archive index, offset, length and terminator.
const ENTRY_SIZE: usize = 18;
const TERMINATOR: u16 = 0xFFFF;

/// The archive index of data that follows the tree in the directory file.
const IN_DIRECTORY_FILE: u16 = 0x7FFF;

/// How the name of a directory file with numbered archives ends.
const DIRECTORY_SUFFIX: &str = "_dir.vpk";

/// The tree is read into memory whole. Those of real games are up to some tens of
/// megabytes.
const MAX_TREE_SIZE: u32 = 128 * 1024 * 1024;

/// Files listed, including those left out of the index, whose entries take more
/// memory than in the tree. Real archives have up to a few hundred thousand.
const MAX_ENTRIES: usize = 1_000_000;

/// Total length of the indexed paths. In the tree, files share the names of their
/// directory and extension, so a small tree could make for a huge index. A million
/// real paths would come to about this.
const MAX_INDEX_PATH_BYTES: usize = 64 * 1024 * 1024;

/// Longest extension, directory or file name in the tree. A content path can
/// be no longer, and the cap ends the search for a missing NUL early.
const MAX_STRING: usize = 512;

/// A VPK archive. Its tree is read once; data is read when it is asked for,
/// and no file is kept open in between.
pub struct VpkSource {
    name: String,
    dir_file: PathBuf,
    /// What the numbered archives' names start with, if the directory file is
    /// named so that it can have any.
    archive_base: Option<String>,
    /// Where data kept in the directory file starts.
    data_start: u64,
    entries: BTreeMap<ContentPath, Entry>,
}

/// What the tree says about a file. Where the data is has not been checked.
struct Entry {
    /// The start of the file, kept in the tree itself.
    preload: Box<[u8]>,
    archive: u16,
    offset: u32,
    length: u32,
}

impl Entry {
    fn size(&self) -> u64 {
        self.preload.len() as u64 + u64::from(self.length)
    }
}

/// Why an archive's header or tree cannot be used.
enum OpenError {
    Io(io::Error),
    Corrupt(&'static str),
}

impl From<io::Error> for OpenError {
    fn from(error: io::Error) -> OpenError {
        OpenError::Io(error)
    }
}

impl From<&'static str> for OpenError {
    fn from(what: &'static str) -> OpenError {
        OpenError::Corrupt(what)
    }
}

impl VpkSource {
    /// Reads the header and tree of a `*_dir.vpk`. A VPK named otherwise is
    /// taken to be a single file, without numbered archives.
    ///
    /// Entries whose names are not content paths are left out. If a name
    /// appears twice, the first entry is used.
    pub fn open(dir_file: &Path) -> Result<VpkSource, ContentError> {
        let file_name = dir_file.file_name().unwrap_or_default();
        let name = file_name.to_string_lossy().into_owned();
        let (data_start, entries) = read_index(dir_file).map_err(|error| match error {
            OpenError::Io(error) => ContentError::Io(error),
            OpenError::Corrupt(what) => ContentError::Corrupt {
                source_name: name.clone(),
                what,
            },
        })?;
        let archive_base = file_name.to_str().and_then(archive_base).map(str::to_owned);
        Ok(VpkSource {
            name,
            dir_file: dir_file.to_path_buf(),
            archive_base,
            data_start,
            entries,
        })
    }

    fn corrupt(&self, what: &'static str) -> ContentError {
        ContentError::Corrupt {
            source_name: self.name.clone(),
            what,
        }
    }

    /// The file that holds the data of `entry`, and where in it the data starts.
    fn locate(&self, entry: &Entry) -> Result<(PathBuf, u64), ContentError> {
        let offset = u64::from(entry.offset);
        if entry.archive == IN_DIRECTORY_FILE {
            return Ok((self.dir_file.clone(), self.data_start + offset));
        }
        let Some(base) = &self.archive_base else {
            return Err(self.corrupt("a file is in a numbered archive, but there are none"));
        };
        let archive = archive_name(base, entry.archive);
        Ok((self.dir_file.with_file_name(archive), offset))
    }
}

impl Source for VpkSource {
    fn name(&self) -> &str {
        &self.name
    }

    fn contains(&self, path: &ContentPath) -> bool {
        self.entries.contains_key(path)
    }

    fn read_limited(&self, path: &ContentPath, max: u64) -> Result<Option<Vec<u8>>, ContentError> {
        let Some(entry) = self.entries.get(path) else {
            return Ok(None);
        };
        let size = entry.size();
        check_size(&self.name, path, size, max)?;
        let (data_file, start) = self.locate(entry)?;
        // A file that is all preload has no need of its archive.
        if entry.length == 0 {
            return Ok(Some(entry.preload.to_vec()));
        }
        // Says which of the files it is: often one of many is missing.
        let named = |error: io::Error| {
            let file = data_file.file_name().unwrap_or_default();
            io::Error::new(error.kind(), format!("{}: {error}", file.to_string_lossy()))
        };
        let mut file = File::open(&data_file).map_err(named)?;
        // Checked before anything of the claimed size is allocated.
        if start + u64::from(entry.length) > file.metadata().map_err(named)?.len() {
            return Err(self.corrupt("a file's data runs past the end of its archive"));
        }
        let mut contents = vec![0; size as usize];
        let (preload, data) = contents.split_at_mut(entry.preload.len());
        preload.copy_from_slice(&entry.preload);
        file.seek(SeekFrom::Start(start)).map_err(named)?;
        file.read_exact(data).map_err(named)?;
        Ok(Some(contents))
    }

    fn size(&self, path: &ContentPath) -> Option<u64> {
        self.entries.get(path).map(Entry::size)
    }

    fn list(&self, prefix: &str, extension: &str) -> Result<Vec<ContentPath>, ContentError> {
        Ok(list_index(self.entries.keys(), prefix, extension))
    }
}

/// The part of a directory file's name that its numbered archives share.
fn archive_base(file_name: &str) -> Option<&str> {
    let at = file_name.len().checked_sub(DIRECTORY_SUFFIX.len())?;
    let (base, suffix) = file_name.split_at_checked(at)?;
    suffix
        .eq_ignore_ascii_case(DIRECTORY_SUFFIX)
        .then_some(base)
}

fn archive_name(base: &str, index: u16) -> String {
    format!("{base}_{index:03}.vpk")
}

/// Reads no more of the directory file than its header and tree: what follows
/// can be hundreds of megabytes of data. Gives where that data starts, and the
/// index.
fn read_index(dir_file: &Path) -> Result<(u64, BTreeMap<ContentPath, Entry>), OpenError> {
    const SHORT_HEADER: &str = "the header is cut short";
    let mut file = File::open(dir_file)?;
    let file_size = file.metadata()?.len();

    let mut header = Vec::with_capacity(HEADER_SIZE_V2);
    (&mut file)
        .take(HEADER_SIZE_V1 as u64)
        .read_to_end(&mut header)?;
    if u32_at(&header, 0).ok_or(SHORT_HEADER)? != SIGNATURE {
        return Err("it is not a VPK directory".into());
    }
    let header_size = match u32_at(&header, 4).ok_or(SHORT_HEADER)? {
        1 => HEADER_SIZE_V1,
        2 => HEADER_SIZE_V2,
        _ => return Err("the VPK version is not 1 or 2".into()),
    };
    let tree_size = u32_at(&header, 8).ok_or(SHORT_HEADER)?;

    let data_start = header_size as u64 + u64::from(tree_size);
    if data_start > file_size {
        return Err("the tree runs past the end of the file".into());
    }
    if tree_size > MAX_TREE_SIZE {
        return Err("the tree is too large".into());
    }
    let mut tree = vec![0; tree_size as usize];
    file.seek(SeekFrom::Start(header_size as u64))?;
    file.read_exact(&mut tree)?;
    let entries = parse_tree(&tree, MAX_ENTRIES, MAX_INDEX_PATH_BYTES)?;
    Ok((data_start, entries))
}

/// Indexes a tree: names nested by extension, then directory, then file name,
/// each level ended by an empty name.
fn parse_tree(
    mut tree: &[u8],
    max_entries: usize,
    max_path_bytes: usize,
) -> Result<BTreeMap<ContentPath, Entry>, &'static str> {
    let mut entries = BTreeMap::new();
    let mut count = 0;
    let mut path_bytes = 0;
    loop {
        let extension = take_string(&mut tree)?;
        if extension.is_empty() {
            return Ok(entries);
        }
        loop {
            let directory = take_string(&mut tree)?;
            if directory.is_empty() {
                break;
            }
            loop {
                let file = take_string(&mut tree)?;
                if file.is_empty() {
                    break;
                }
                count += 1;
                if count > max_entries {
                    return Err("the tree has too many entries");
                }
                let entry = take_entry(&mut tree)?;
                if let Some(path) = content_path(directory, file, extension) {
                    if let btree_map::Entry::Vacant(slot) = entries.entry(path) {
                        path_bytes += slot.key().as_str().len();
                        if path_bytes > max_path_bytes {
                            return Err("the file names are too long in total");
                        }
                        slot.insert(entry);
                    }
                }
            }
        }
    }
}

/// Takes a NUL-terminated string off the front of `tree`.
fn take_string<'a>(tree: &mut &'a [u8]) -> Result<&'a [u8], &'static str> {
    let end = tree
        .iter()
        .take(MAX_STRING + 1)
        .position(|&byte| byte == 0)
        .ok_or("a name in the tree is unterminated or too long")?;
    let (string, rest) = tree.split_at(end);
    *tree = &rest[1..];
    Ok(string)
}

/// Takes an entry and its preload bytes off the front of `tree`.
fn take_entry(tree: &mut &[u8]) -> Result<Entry, &'static str> {
    const SHORT: &str = "the tree ends inside an entry";
    let (record, rest) = tree.split_at_checked(ENTRY_SIZE).ok_or(SHORT)?;
    if u16_at(record, 16) != Some(TERMINATOR) {
        return Err("a tree entry has no terminator");
    }
    let preload_length = u16_at(record, 4).ok_or(SHORT)?;
    let (preload, rest) = rest.split_at_checked(preload_length.into()).ok_or(SHORT)?;
    let entry = Entry {
        preload: preload.into(),
        archive: u16_at(record, 6).ok_or(SHORT)?,
        offset: u32_at(record, 8).ok_or(SHORT)?,
        length: u32_at(record, 12).ok_or(SHORT)?,
    };
    *tree = rest;
    Ok(entry)
}

/// Puts a file's path together from its three parts, any of which is a single
/// space if the file has no such part.
fn content_path(directory: &[u8], file: &[u8], extension: &[u8]) -> Option<ContentPath> {
    let part = |bytes: &'_ [u8]| -> String {
        match bytes {
            b" " => String::new(),
            // Entity text is decoded the same way, so names in it still match.
            _ => String::from_utf8_lossy(bytes).into_owned(),
        }
    };
    let (directory, file, extension) = (part(directory), part(file), part(extension));
    let mut path = String::new();
    if !directory.is_empty() {
        path = format!("{directory}/");
    }
    path.push_str(&file);
    if !extension.is_empty() {
        path.push('.');
        path.push_str(&extension);
    }
    ContentPath::new(&path)
}

/// Writes `<base>_dir.vpk` in `dir`, holding `files` as (path, contents). With
/// `split_at` of `Some(n)`, the data of every `n` files goes into the next of
/// `<base>_000.vpk`, `<base>_001.vpk` and so on; otherwise all of it follows
/// the tree. Checksums are left zero.
///
/// Paths are written as given, apart from being split into the tree's parts.
#[cfg(any(test, feature = "test-support"))]
pub fn write_vpk(
    dir: &Path,
    base: &str,
    version: u32,
    files: &[(&str, &[u8])],
    split_at: Option<usize>,
) {
    let files: Vec<_> = files
        .iter()
        .map(|&(path, bytes)| (path, bytes, 0))
        .collect();
    write_vpk_with_preload(dir, base, version, &files, split_at);
}

/// [`write_vpk`], with each file given as (path, contents, how many of its
/// first bytes to keep in the tree).
#[cfg(any(test, feature = "test-support"))]
pub fn write_vpk_with_preload(
    dir: &Path,
    base: &str,
    version: u32,
    files: &[(&str, &[u8], usize)],
    split_at: Option<usize>,
) {
    use std::fs;

    assert!(matches!(version, 1 | 2), "no such VPK version");
    // By extension, then directory: the nesting of the tree.
    let mut names: BTreeMap<String, BTreeMap<String, Vec<u8>>> = BTreeMap::new();
    let mut embedded = Vec::new();
    let mut archives = vec![Vec::new(); split_at.map_or(0, |n| files.len().div_ceil(n))];
    for (i, &(path, bytes, preload)) in files.iter().enumerate() {
        let path = path.replace('\\', "/");
        let (directory, file) = path.rsplit_once('/').unwrap_or((" ", &path));
        let (file, extension) = file.rsplit_once('.').unwrap_or((file, " "));
        let file = if file.is_empty() { " " } else { file };
        let (preload, data) = bytes.split_at(preload);
        let (archive, store) = match split_at {
            Some(n) => ((i / n) as u16, &mut archives[i / n]),
            None => (IN_DIRECTORY_FILE, &mut embedded),
        };

        let records = names.entry(extension.to_owned()).or_default();
        let record = records.entry(directory.to_owned()).or_default();
        record.extend_from_slice(file.as_bytes());
        record.push(0);
        record.extend(0_u32.to_le_bytes()); // CRC
        record.extend((preload.len() as u16).to_le_bytes());
        record.extend(archive.to_le_bytes());
        record.extend((store.len() as u32).to_le_bytes());
        record.extend((data.len() as u32).to_le_bytes());
        record.extend(TERMINATOR.to_le_bytes());
        record.extend_from_slice(preload);
        store.extend_from_slice(data);
    }

    let mut tree = Vec::new();
    for (extension, directories) in names {
        tree.extend_from_slice(extension.as_bytes());
        tree.push(0);
        for (directory, records) in directories {
            tree.extend_from_slice(directory.as_bytes());
            tree.push(0);
            tree.extend(records);
            tree.push(0);
        }
        tree.push(0);
    }
    tree.push(0);

    let mut header = vec![SIGNATURE, version, tree.len() as u32];
    if version == 2 {
        // The size of the data; there are no checksum or signature sections.
        header.extend([embedded.len() as u32, 0, 0, 0]);
    }
    let mut bytes: Vec<u8> = header.into_iter().flat_map(u32::to_le_bytes).collect();
    bytes.extend(tree);
    bytes.extend(embedded);
    fs::write(dir.join(format!("{base}{DIRECTORY_SUFFIX}")), bytes).unwrap();
    for (i, archive) in archives.iter().enumerate() {
        fs::write(dir.join(archive_name(base, i as u16)), archive).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use super::super::MAX_CONTENT_FILE;
    use super::*;

    const FILES: &[(&str, &[u8])] = &[
        ("gameinfo.txt", b"info"),
        ("maps/b.bsp", b"second map"),
        ("maps/a.bsp", b"first map"),
        ("models/props/deep/barrel.mdl", b"barrel"),
        ("scripts/empty.txt", b""),
    ];

    fn path(raw: &str) -> ContentPath {
        ContentPath::new(raw).unwrap()
    }

    fn open(dir: &Path) -> VpkSource {
        VpkSource::open(&dir.join("test_dir.vpk")).unwrap()
    }

    fn read(vpk: &VpkSource, name: &str) -> Vec<u8> {
        vpk.read(&path(name)).unwrap().unwrap()
    }

    /// A version 2 archive of `files` in a temporary directory.
    fn written(files: &[(&str, &[u8])], split_at: Option<usize>) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        write_vpk(dir.path(), "test", 2, files, split_at);
        dir
    }

    fn assert_corrupt(result: Result<Option<Vec<u8>>, ContentError>) {
        assert!(
            matches!(result, Err(ContentError::Corrupt { .. })),
            "{result:?}"
        );
    }

    /// Opens a directory file holding exactly `bytes`.
    fn open_bytes(bytes: &[u8]) -> Result<VpkSource, ContentError> {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("test_dir.vpk");
        fs::write(&file, bytes).unwrap();
        VpkSource::open(&file)
    }

    /// Why `bytes` cannot be opened.
    fn open_error(bytes: &[u8]) -> &'static str {
        match open_bytes(bytes) {
            Err(ContentError::Corrupt { what, .. }) => what,
            Err(other) => panic!("unexpected: {other:?}"),
            Ok(_) => panic!("opened"),
        }
    }

    /// A version 1 archive with this tree and no data.
    fn with_tree(tree: &[u8]) -> Vec<u8> {
        let mut bytes = [SIGNATURE, 1, tree.len() as u32]
            .map(u32::to_le_bytes)
            .concat();
        bytes.extend_from_slice(tree);
        bytes
    }

    /// One tree entry holding no data.
    fn blank_entry(terminator: u16) -> Vec<u8> {
        let mut entry = vec![0; 16];
        entry.extend(terminator.to_le_bytes());
        entry
    }

    /// Changes a field of the entry for the file `name` in the directory file,
    /// giving the path of that file.
    fn patch_entry(dir: &Path, name: &str, field: usize, value: &[u8]) -> PathBuf {
        let file = dir.join("test_dir.vpk");
        let mut bytes = fs::read(&file).unwrap();
        let needle = [name.as_bytes(), b"\0"].concat();
        let found = bytes.windows(needle.len()).position(|w| w == needle);
        let at = found.unwrap() + needle.len() + field;
        bytes[at..at + value.len()].copy_from_slice(value);
        fs::write(&file, bytes).unwrap();
        file
    }

    // Offsets of fields in a tree entry.
    const PRELOAD_LENGTH: usize = 4;
    const ARCHIVE: usize = 6;
    const OFFSET: usize = 8;
    const LENGTH: usize = 12;

    #[test]
    fn v1_and_v2_read_back() {
        for version in [1, 2] {
            let dir = tempfile::tempdir().unwrap();
            write_vpk(dir.path(), "test", version, FILES, None);
            let vpk = open(dir.path());
            assert_eq!(vpk.name(), "test_dir.vpk");
            for (name, bytes) in FILES {
                assert!(vpk.contains(&path(name)), "{name}");
                assert_eq!(read(&vpk, name), *bytes, "{name} in version {version}");
            }
            assert!(!vpk.contains(&path("maps/c.bsp")));
            assert!(vpk.read(&path("maps/c.bsp")).unwrap().is_none());
        }
    }

    #[test]
    fn data_in_the_directory_file_and_in_numbered_archives() {
        let split = written(FILES, Some(2));
        let archive = |n: &str| fs::read(split.path().join(n)).unwrap();
        assert_eq!(archive("test_000.vpk"), b"infosecond map");
        assert_eq!(archive("test_001.vpk"), b"first mapbarrel");
        assert_eq!(archive("test_002.vpk"), b"");
        let whole = written(FILES, None);
        assert!(!whole.path().join("test_000.vpk").exists());
        for dir in [split, whole] {
            let vpk = open(dir.path());
            for (name, bytes) in FILES {
                assert_eq!(read(&vpk, name), *bytes, "{name}");
            }
        }
    }

    #[test]
    fn preload_bytes_are_prepended() {
        for split_at in [None, Some(1)] {
            let dir = tempfile::tempdir().unwrap();
            let files: &[(&str, &[u8], usize)] = &[
                ("part.txt", b"hello world", 5),
                ("all.txt", b"all preload", 11),
                ("none.txt", b"no preload", 0),
            ];
            write_vpk_with_preload(dir.path(), "test", 2, files, split_at);
            let source = open(dir.path());
            assert_eq!(source.size(&path("all.txt")), Some(11));
            assert_eq!(source.size(&path("none.txt")), Some(10));
            assert_eq!(source.size(&path("other.txt")), None);
            // A file that is all preload needs no numbered archive.
            if split_at.is_some() {
                fs::remove_file(dir.path().join("test_001.vpk")).unwrap();
            }
            let vpk = open(dir.path());
            for (name, bytes, _) in files {
                assert_eq!(read(&vpk, name), *bytes, "{name}");
            }
        }
    }

    #[test]
    fn root_and_nameless_entries_use_a_space() {
        let files: &[(&str, &[u8])] = &[
            ("gameinfo.txt", b"root"),
            (".gitkeep", b"nameless at the root"),
            ("cfg/.gitkeep", b"nameless"),
            ("bin/tool", b"no extension"),
            ("LICENSE", b"neither"),
        ];
        let dir = written(files, None);
        let tree = fs::read(dir.path().join("test_dir.vpk")).unwrap();
        for marker in [
            &b"txt\0 \0gameinfo\0"[..],
            b"gitkeep\0 \0 \0",
            b" \0 \0LICENSE\0",
            b"\0bin\0tool\0",
        ] {
            assert!(
                tree.windows(marker.len()).any(|w| w == marker),
                "{marker:?}"
            );
        }
        let vpk = open(dir.path());
        for (name, bytes) in files {
            assert_eq!(read(&vpk, name), *bytes, "{name}");
        }
        assert_eq!(vpk.entries.len(), files.len());
    }

    #[test]
    fn lookup_ignores_case() {
        let dir = written(&[("Materials\\Brick/Wall.VMT", b"brick")], None);
        let vpk = open(dir.path());
        assert_eq!(read(&vpk, "materials/brick/wall.vmt"), b"brick");
        assert_eq!(read(&vpk, "MATERIALS/BRICK/WALL.VMT"), b"brick");
    }

    #[test]
    fn list_gives_the_files_directly_inside_a_directory() {
        let dir = written(FILES, None);
        let vpk = open(dir.path());
        let expected = [path("maps/a.bsp"), path("maps/b.bsp")];
        assert_eq!(vpk.list("maps/", "bsp").unwrap(), expected);
        assert_eq!(vpk.list("", "txt").unwrap(), [path("gameinfo.txt")]);
        assert!(vpk.list("models", "mdl").unwrap().is_empty());
        assert!(vpk.list("../maps", "bsp").unwrap().is_empty());
    }

    #[test]
    fn unsafe_and_repeated_names_are_skipped() {
        let dir = written(
            &[
                ("../outside.txt", b"outside"),
                ("a/../b.txt", b"sideways"),
                ("c:/drive.txt", b"drive"),
                ("good.txt", b"first"),
                ("GOOD.txt", b"second"),
                ("maps/a.bsp", b"map"),
            ],
            None,
        );
        let vpk = open(dir.path());
        assert_eq!(vpk.entries.len(), 2);
        assert_eq!(read(&vpk, "good.txt"), b"first");
        assert_eq!(read(&vpk, "maps/a.bsp"), b"map");
    }

    #[test]
    fn a_single_file_vpk_reads_only_its_own_data() {
        let dir = written(
            &[("a.txt", b"hello"), ("b.txt", b""), ("c.txt", b"x")],
            None,
        );
        let single = dir.path().join("addon.vpk");
        patch_entry(dir.path(), "b", ARCHIVE, &0_u16.to_le_bytes());
        let file = patch_entry(dir.path(), "c", ARCHIVE, &1_u16.to_le_bytes());
        fs::rename(file, &single).unwrap();
        // A numbered archive beside it is not part of it.
        fs::write(dir.path().join("addon_001.vpk"), b"x").unwrap();
        let vpk = VpkSource::open(&single).unwrap();
        assert_eq!(vpk.name(), "addon.vpk");
        assert_eq!(read(&vpk, "a.txt"), b"hello");
        assert_corrupt(vpk.read(&path("b.txt")));
        assert_corrupt(vpk.read(&path("c.txt")));
    }

    #[test]
    fn the_directory_suffix_is_matched_ignoring_case() {
        let dir = written(&[("a.txt", b"hello")], Some(1));
        let upper = dir.path().join("test_DIR.VPK");
        fs::rename(dir.path().join("test_dir.vpk"), &upper).unwrap();
        let vpk = VpkSource::open(&upper).unwrap();
        assert_eq!(read(&vpk, "a.txt"), b"hello");
    }

    #[test]
    fn numbered_archives_are_named_with_at_least_three_digits() {
        for (index, name) in [
            (0, "pak01_000.vpk"),
            (42, "pak01_042.vpk"),
            (999, "pak01_999.vpk"),
            (1000, "pak01_1000.vpk"),
            (u16::MAX, "pak01_65535.vpk"),
        ] {
            assert_eq!(archive_name("pak01", index), name);
        }
    }

    #[test]
    fn a_missing_numbered_archive_is_an_error_for_that_file_only() {
        let dir = written(&[("a.txt", b"hello"), ("b.txt", b"other")], Some(1));
        fs::remove_file(dir.path().join("test_000.vpk")).unwrap();
        let vpk = open(dir.path());
        assert!(vpk.contains(&path("a.txt")));
        let result = vpk.read(&path("a.txt"));
        let Err(ContentError::Io(error)) = result else {
            panic!("unexpected: {result:?}");
        };
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert!(error.to_string().starts_with("test_000.vpk: "), "{error}");
        assert_eq!(read(&vpk, "b.txt"), b"other");
    }

    #[test]
    fn entry_past_the_end_of_its_archive_is_corrupt() {
        for split_at in [None, Some(2)] {
            for (field, value) in [(OFFSET, 6_u32), (OFFSET, u32::MAX), (LENGTH, 11)] {
                let dir = written(&[("a.txt", b"hello"), ("b.txt", b"other")], split_at);
                patch_entry(dir.path(), "a", field, &value.to_le_bytes());
                let vpk = open(dir.path());
                assert_corrupt(vpk.read(&path("a.txt")));
                assert_eq!(read(&vpk, "b.txt"), b"other");
            }
        }
    }

    #[test]
    fn entry_claiming_a_huge_size_is_refused() {
        for size in [MAX_CONTENT_FILE as u32 + 1, u32::MAX] {
            let dir = written(&[("a.txt", b"hello"), ("b.txt", b"other")], None);
            patch_entry(dir.path(), "a", LENGTH, &size.to_le_bytes());
            let vpk = open(dir.path());
            let result = vpk.read(&path("a.txt"));
            assert!(
                matches!(&result, Err(ContentError::TooLarge { path, .. }) if path == "a.txt"),
                "{result:?}"
            );
            assert_eq!(read(&vpk, "b.txt"), b"other");
        }
    }

    /// The archive with its data is missing, which would show if it were opened.
    #[test]
    fn entry_over_the_limit_is_refused_without_opening_its_archive() {
        let dir = written(&[("a.txt", b"hello")], Some(1));
        fs::remove_file(dir.path().join("test_000.vpk")).unwrap();
        let vpk = open(dir.path());
        let read = |max| vpk.read_limited(&path("a.txt"), max).unwrap_err();
        assert!(matches!(read(4), ContentError::TooLarge { .. }));
        assert!(!matches!(read(5), ContentError::TooLarge { .. }));
    }

    #[test]
    fn bad_signature_or_version_is_corrupt() {
        let dir = written(&[("a.txt", b"hello")], None);
        let good = fs::read(dir.path().join("test_dir.vpk")).unwrap();
        for (at, value) in [(0, 0_u32), (4, 0), (4, 3), (4, 0x0002_0001)] {
            let mut bad = good.clone();
            bad[at..at + 4].copy_from_slice(&value.to_le_bytes());
            open_error(&bad);
        }
    }

    #[test]
    fn a_tree_larger_than_the_file_or_the_cap_is_corrupt() {
        let mut bytes = with_tree(b"\0");
        bytes[8..12].copy_from_slice(&2_u32.to_le_bytes());
        assert_eq!(open_error(&bytes), "the tree runs past the end of the file");

        // A sparse file that really is long enough to hold the claimed tree.
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("test_dir.vpk");
        bytes[8..12].copy_from_slice(&(MAX_TREE_SIZE + 1).to_le_bytes());
        fs::write(&file, &bytes).unwrap();
        let length = u64::from(MAX_TREE_SIZE) + 13;
        fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_len(length)
            .unwrap();
        let result = VpkSource::open(&file);
        assert!(matches!(
            result,
            Err(ContentError::Corrupt {
                what: "the tree is too large",
                ..
            })
        ));
    }

    #[test]
    fn a_tree_cut_short_is_corrupt_not_partly_indexed() {
        let tree = [&b"txt\0 \0a\0"[..], &blank_entry(0xFFFF), b"\0\0\0"].concat();
        assert!(open_bytes(&with_tree(&tree)).is_ok());
        for n in 0..tree.len() {
            open_error(&with_tree(&tree[..n]));
        }
    }

    #[test]
    fn a_bad_terminator_or_preload_length_is_corrupt() {
        let tree = [&b"txt\0 \0a\0"[..], &blank_entry(0xFFFE), b"\0\0\0"].concat();
        assert_eq!(
            open_error(&with_tree(&tree)),
            "a tree entry has no terminator"
        );

        let dir = written(&[("a.txt", b"hello")], None);
        let file = patch_entry(dir.path(), "a", PRELOAD_LENGTH, &u16::MAX.to_le_bytes());
        assert!(matches!(
            VpkSource::open(&file),
            Err(ContentError::Corrupt { .. })
        ));
    }

    #[test]
    fn an_unterminated_or_overlong_string_is_corrupt() {
        const WHAT: &str = "a name in the tree is unterminated or too long";
        assert_eq!(open_error(&with_tree(b"txt")), WHAT);
        let long = |n: usize| [&vec![b'a'; n][..], b"\0\0\0"].concat();
        assert!(open_bytes(&with_tree(&long(MAX_STRING))).is_ok());
        assert_eq!(open_error(&with_tree(&long(MAX_STRING + 1))), WHAT);
    }

    #[test]
    fn a_tree_claiming_millions_of_entries_is_refused_quickly() {
        let entry = [&b"a\0"[..], &blank_entry(0xFFFF)].concat();
        // Cut short after the third entry, which is never reached.
        let tree = [&b"txt\0 \0"[..], &entry, &entry, &entry].concat();
        let too_many = parse_tree(&tree, 2, MAX_INDEX_PATH_BYTES).err();
        assert_eq!(too_many, Some("the tree has too many entries"));
        let cut_short = parse_tree(&tree, 3, MAX_INDEX_PATH_BYTES).err();
        assert_ne!(cut_short, too_many);
        assert_eq!(MAX_ENTRIES, 1_000_000);
    }

    #[test]
    fn the_total_length_of_the_paths_is_capped() {
        // A name that is not a content path and a repeat take no room in the index.
        let names = [&b"a\0"[..], b"a:b\0", b"a\0", b"b\0"];
        let files = names.map(|name| [name, &blank_entry(0xFFFF)].concat());
        let tree = [b"txt\0maps\0", &files.concat()[..], b"\0\0\0"].concat();
        // Two of `maps/a.txt`.
        assert_eq!(parse_tree(&tree, 4, 20).ok().unwrap().len(), 2);
        assert_eq!(
            parse_tree(&tree, 4, 19).err(),
            Some("the file names are too long in total")
        );
        assert_eq!(MAX_INDEX_PATH_BYTES, 64 * 1024 * 1024);
        assert_eq!(MAX_TREE_SIZE, 128 * 1024 * 1024);
    }

    /// Reads everything in `bytes`, if it can be opened. For damaged archives,
    /// where only a panic is wrong.
    fn read_all(bytes: &[u8]) {
        if let Ok(vpk) = open_bytes(bytes) {
            for name in vpk.entries.keys() {
                let _ = vpk.read(name);
            }
        }
    }

    #[test]
    fn every_truncation_of_the_directory_file_is_handled() {
        for version in [1, 2] {
            let dir = tempfile::tempdir().unwrap();
            write_vpk(dir.path(), "test", version, FILES, None);
            let bytes = fs::read(dir.path().join("test_dir.vpk")).unwrap();
            for n in 0..bytes.len() {
                read_all(&bytes[..n]);
            }
        }
    }

    #[test]
    fn damaged_directory_files_never_panic() {
        let dir = written(&[("a.txt", b"hello"), ("m/b.txt", b"other")], None);
        let bytes = fs::read(dir.path().join("test_dir.vpk")).unwrap();
        for i in 0..bytes.len() {
            for flip in [0x01, 0x80, 0xff] {
                let mut bad = bytes.clone();
                bad[i] ^= flip;
                read_all(&bad);
            }
        }
    }
}
