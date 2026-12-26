//! Workshop addons for Garry's Mod: a `.gma` file holding a header, a list of
//! files and then their contents, end to end. Older workshop downloads, often
//! named `.bin`, are the same thing packed as a classic `.lzma` stream.
//!
//! The format is not defined in the SDK. This follows its publicly documented
//! layout (versions 1 to 3) and is not yet verified against real files. The
//! checksums are not read.

use std::collections::btree_map::{self, BTreeMap};
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Take, Write};
use std::path::{Path, PathBuf};

use lzma_rs::error::Error as LzmaError;

use super::{check_size, list_index, ContentError, ContentPath, Source};

const MAGIC: &[u8; 4] = b"GMAD";

/// The newest format version there is.
const LATEST_VERSION: u8 = 3;

/// Longest string in the header or the file list, without its NUL. It ends the
/// search for a missing NUL early.
const MAX_STRING: usize = 4096;

/// Longest description, without its NUL. It holds the author's own text, so
/// real addons' run long. It is skipped, not kept: this only bounds the scan.
const MAX_DESCRIPTION: usize = 1024 * 1024;

/// What one archive may make this source allocate or read.
struct Limits {
    /// Files listed, including those left out of the index. It bounds the time
    /// spent on the list; real addons have some thousands.
    entries: usize,
    /// Total length of the indexed paths, so that long names cannot make the
    /// index huge. A million real paths would come to about this.
    index_bytes: usize,
    /// The header and file list together. It bounds the reading done for an
    /// archive whose list never ends.
    list_bytes: u64,
    /// What an LZMA-packed archive may unpack to, all of which is kept in
    /// memory. The workshop's own uploads are far smaller.
    unpacked_bytes: u64,
}

const LIMITS: Limits = Limits {
    entries: 1_000_000,
    index_bytes: 64 * 1024 * 1024,
    list_bytes: 256 * 1024 * 1024,
    unpacked_bytes: 1024 * 1024 * 1024,
};

/// The classic `.lzma` header (5 property bytes and a 64-bit unpacked size) and
/// the first byte of the stream, which is always zero.
const LZMA_START: usize = 14;

/// The unpacked size of an LZMA stream that does not say.
const UNKNOWN_SIZE: u64 = u64::MAX;

const NOT_AN_ADDON: &str = "it is not an addon";

/// A workshop addon. Its file list is read once; data is read when it is asked
/// for, and no file is kept open in between. An LZMA-packed addon is the
/// exception: it is held in memory unpacked.
pub struct GmaSource {
    name: String,
    title: String,
    data: Data,
    entries: BTreeMap<ContentPath, Entry>,
}

/// Where the bytes of the (unpacked) archive are.
enum Data {
    File(PathBuf),
    Memory(Vec<u8>),
}

/// Where a file's contents are. Whether that is inside the archive has not been
/// checked.
struct Entry {
    offset: u64,
    size: u64,
}

/// What the header and file list say.
struct Index {
    title: String,
    entries: BTreeMap<ContentPath, Entry>,
}

/// Why an archive cannot be used.
enum OpenError {
    Io(io::Error),
    Corrupt(&'static str),
    TooLarge,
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

impl GmaSource {
    /// Reads the header and file list of an addon, unpacking it first if it is
    /// LZMA-packed.
    ///
    /// Files whose names are not content paths are left out. If a name appears
    /// twice, the first file is used.
    pub fn open(file: &Path) -> Result<GmaSource, ContentError> {
        let file_name = file.file_name().unwrap_or_default();
        GmaSource::open_as(file, format!("addon {}", file_name.to_string_lossy()))
    }

    /// [`GmaSource::open`], with a name for the source to go by.
    pub(crate) fn open_as(file: &Path, name: String) -> Result<GmaSource, ContentError> {
        GmaSource::open_with(file, name, &LIMITS)
    }

    fn open_with(file: &Path, name: String, limits: &Limits) -> Result<GmaSource, ContentError> {
        match load(file, limits) {
            Ok((data, Index { title, entries })) => Ok(GmaSource {
                name,
                title,
                data,
                entries,
            }),
            Err(OpenError::Io(error)) => Err(ContentError::Io(error)),
            Err(OpenError::Corrupt(what)) => Err(ContentError::Corrupt {
                source_name: name,
                what,
            }),
            Err(OpenError::TooLarge) => Err(ContentError::TooLarge {
                source_name: name,
                path: "the unpacked archive".to_owned(),
            }),
        }
    }

    /// The addon's title, as its header gives it.
    pub fn title(&self) -> &str {
        &self.title
    }

    fn corrupt(&self, what: &'static str) -> ContentError {
        ContentError::Corrupt {
            source_name: self.name.clone(),
            what,
        }
    }
}

impl Source for GmaSource {
    fn name(&self) -> &str {
        &self.name
    }

    fn contains(&self, path: &ContentPath) -> bool {
        self.entries.contains_key(path)
    }

    fn read_limited(&self, path: &ContentPath, max: u64) -> Result<Option<Vec<u8>>, ContentError> {
        const PAST_END: &str = "a file's data runs past the end of the archive";
        let Some(&Entry { offset, size }) = self.entries.get(path) else {
            return Ok(None);
        };
        check_size(&self.name, path, size, max)?;
        // Saturated offsets are past the end of anything.
        let end = offset.saturating_add(size);
        let contents = match &self.data {
            Data::File(file) => {
                let mut file = File::open(file)?;
                // Checked before anything of the claimed size is allocated.
                if end > file.metadata()?.len() {
                    return Err(self.corrupt(PAST_END));
                }
                let mut contents = vec![0; size as usize];
                file.seek(SeekFrom::Start(offset))?;
                file.read_exact(&mut contents)?;
                contents
            }
            Data::Memory(bytes) => {
                if end > bytes.len() as u64 {
                    return Err(self.corrupt(PAST_END));
                }
                bytes[offset as usize..end as usize].to_vec()
            }
        };
        Ok(Some(contents))
    }

    fn size(&self, path: &ContentPath) -> Option<u64> {
        self.entries.get(path).map(|entry| entry.size)
    }

    fn list(&self, prefix: &str, extension: &str) -> Result<Vec<ContentPath>, ContentError> {
        Ok(list_index(self.entries.keys(), prefix, extension))
    }
}

/// Whether an addon can be read in place, rather than having to be unpacked
/// into memory first.
pub(crate) fn is_plain_addon(file: &Path) -> io::Result<bool> {
    has_magic(&mut File::open(file)?)
}

/// Takes the first bytes of a file and says whether they are an addon's.
fn has_magic(file: &mut File) -> io::Result<bool> {
    let mut magic = Vec::with_capacity(MAGIC.len());
    file.take(MAGIC.len() as u64).read_to_end(&mut magic)?;
    Ok(magic == MAGIC)
}

/// Indexes an archive, reading no more of a plain one than its header and file
/// list.
fn load(path: &Path, limits: &Limits) -> Result<(Data, Index), OpenError> {
    let mut file = File::open(path)?;
    let is_plain = has_magic(&mut file)?;
    file.seek(SeekFrom::Start(0))?;
    if is_plain {
        let index = parse(BufReader::new(file), limits)?;
        return Ok((Data::File(path.to_path_buf()), index));
    }
    let bytes = unpack(file, limits.unpacked_bytes)?;
    if !bytes.starts_with(MAGIC) {
        return Err("it unpacks to something other than an addon".into());
    }
    let index = parse(bytes.as_slice(), limits)?;
    Ok((Data::Memory(bytes), index))
}

/// Keeps what is written to it, up to `cap` bytes.
struct Capped {
    bytes: Vec<u8>,
    cap: u64,
    overflowed: bool,
}

impl Write for Capped {
    fn write(&mut self, more: &[u8]) -> io::Result<usize> {
        if more.len() as u64 > self.cap - self.bytes.len() as u64 {
            self.overflowed = true;
            return Err(io::Error::other("the output is too large"));
        }
        self.bytes.extend_from_slice(more);
        Ok(more.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Unpacks a classic `.lzma` stream of at most `cap` bytes.
fn unpack(mut file: File, cap: u64) -> Result<Vec<u8>, OpenError> {
    let mut start = [0; LZMA_START];
    file.read_exact(&mut start)
        .map_err(|error| match error.kind() {
            io::ErrorKind::UnexpectedEof => OpenError::Corrupt(NOT_AN_ADDON),
            _ => OpenError::Io(error),
        })?;
    // Other files are unlikely to pass for LZMA here, and so to be reported as
    // too large for what happens to be where the size would be.
    let [properties, d0, d1, d2, d3, size @ .., first] = start;
    if properties >= 9 * 5 * 5 || first != 0 {
        return Err(NOT_AN_ADDON.into());
    }
    let size = u64::from_le_bytes(size);
    if size != UNKNOWN_SIZE && size > cap {
        return Err(OpenError::TooLarge);
    }
    // The decoder holds a window of the output as large as the dictionary. One
    // larger than the output may be is never needed.
    let dictionary = u32::from_le_bytes([d0, d1, d2, d3]);
    let dictionary = u64::from(dictionary).min(cap) as u32;
    start[1..5].copy_from_slice(&dictionary.to_le_bytes());

    let mut input = start.as_slice().chain(BufReader::new(file));
    let mut out = Capped {
        bytes: Vec::new(),
        cap,
        overflowed: false,
    };
    let result = lzma_rs::lzma_decompress(&mut input, &mut out);
    if out.overflowed {
        return Err(OpenError::TooLarge);
    }
    match result {
        Ok(()) => {
            out.bytes.shrink_to_fit();
            Ok(out.bytes)
        }
        Err(LzmaError::IoError(error) | LzmaError::HeaderTooShort(error))
            if error.kind() != io::ErrorKind::UnexpectedEof =>
        {
            Err(OpenError::Io(error))
        }
        Err(_) => Err("the compressed data is damaged".into()),
    }
}

/// Takes the parts of the header and file list off the front of a reader,
/// which is left at the first byte of the data.
struct Scanner<R> {
    reader: Take<R>,
    limit: u64,
}

impl<R: BufRead> Scanner<R> {
    fn new(reader: R, limit: u64) -> Scanner<R> {
        Scanner {
            reader: reader.take(limit),
            limit,
        }
    }

    /// How many bytes have been taken.
    fn position(&self) -> u64 {
        self.limit - self.reader.limit()
    }

    /// Why the reader has no more to give.
    fn short(&self) -> OpenError {
        if self.reader.limit() == 0 {
            "the file list is too long".into()
        } else {
            "the file list is cut short".into()
        }
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], OpenError> {
        let mut bytes = [0; N];
        match self.reader.read_exact(&mut bytes) {
            Ok(()) => Ok(bytes),
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Err(self.short()),
            Err(error) => Err(error.into()),
        }
    }

    /// A NUL-terminated string of at most `max` bytes, without the NUL.
    fn string(&mut self, max: usize) -> Result<Vec<u8>, OpenError> {
        let mut string = Vec::new();
        let longest = max as u64 + 1;
        (&mut self.reader)
            .take(longest)
            .read_until(0, &mut string)?;
        if string.pop() == Some(0) {
            return Ok(string);
        }
        if self.reader.limit() == 0 {
            return Err(self.short());
        }
        Err("a string is unterminated or too long".into())
    }
}

fn parse(reader: impl BufRead, limits: &Limits) -> Result<Index, OpenError> {
    let mut scan = Scanner::new(reader, limits.list_bytes);
    if scan.array()? != *MAGIC {
        return Err(NOT_AN_ADDON.into());
    }
    let [version] = scan.array()?;
    if !(1..=LATEST_VERSION).contains(&version) {
        return Err("the addon format version is not 1, 2 or 3".into());
    }
    // The author's Steam id and a timestamp.
    scan.array::<16>()?;
    if version > 1 {
        // Required content, ended by an empty string.
        while !scan.string(MAX_STRING)?.is_empty() {}
    }
    let title = String::from_utf8_lossy(&scan.string(MAX_STRING)?).into_owned();
    scan.string(MAX_DESCRIPTION)?; // Description.
    scan.string(MAX_STRING)?; // Author.
    scan.array::<4>()?; // Addon version.

    let mut entries = BTreeMap::new();
    let mut count = 0;
    let mut index_bytes = 0;
    // Where the next file's data starts, counted from the end of the list.
    let mut offset = 0_u64;
    while u32::from_le_bytes(scan.array()?) != 0 {
        count += 1;
        if count > limits.entries {
            return Err("the file list has too many entries".into());
        }
        let name = scan.string(MAX_STRING)?;
        let size = i64::from_le_bytes(scan.array()?);
        // Without its size, no later file could be found.
        let size = u64::try_from(size).map_err(|_| "a file has a negative size")?;
        scan.array::<4>()?; // Checksum.

        if let Some(path) = ContentPath::new(&String::from_utf8_lossy(&name)) {
            if let btree_map::Entry::Vacant(slot) = entries.entry(path) {
                index_bytes += slot.key().as_str().len();
                if index_bytes > limits.index_bytes {
                    return Err("the file names are too long in total".into());
                }
                slot.insert(Entry { offset, size });
            }
        }
        offset = offset.saturating_add(size);
    }

    let data_start = scan.position();
    for entry in entries.values_mut() {
        entry.offset = entry.offset.saturating_add(data_start);
    }
    Ok(Index { title, entries })
}

/// Writes a version 3 addon holding `files` as (path, contents). Checksums are
/// left zero. Paths are written as given.
#[cfg(any(test, feature = "test-support"))]
pub fn write_gma(file: &Path, title: &str, files: &[(&str, &[u8])]) {
    write_gma_with(file, title, files, LATEST_VERSION, false);
}

/// [`write_gma`], in a given format version and, with `lzma`, packed as an
/// LZMA stream that states its unpacked size.
#[cfg(any(test, feature = "test-support"))]
pub fn write_gma_with(file: &Path, title: &str, files: &[(&str, &[u8])], version: u8, lzma: bool) {
    use lzma_rs::compress::{Options, UnpackedSize};

    assert!(
        (1..=LATEST_VERSION).contains(&version),
        "no such GMA version"
    );
    let mut bytes = MAGIC.to_vec();
    bytes.push(version);
    bytes.extend([0; 16]); // Steam id and timestamp.
    if version > 1 {
        bytes.push(0); // No required content.
    }
    for string in [title, "description", "author"] {
        bytes.extend_from_slice(string.as_bytes());
        bytes.push(0);
    }
    bytes.extend(1_i32.to_le_bytes()); // Addon version.
    for (number, (path, contents)) in (1_u32..).zip(files) {
        bytes.extend(number.to_le_bytes());
        bytes.extend_from_slice(path.as_bytes());
        bytes.push(0);
        bytes.extend((contents.len() as i64).to_le_bytes());
        bytes.extend(0_u32.to_le_bytes()); // CRC
    }
    bytes.extend(0_u32.to_le_bytes());
    for (_, contents) in files {
        bytes.extend_from_slice(contents);
    }

    if lzma {
        let options = Options {
            unpacked_size: UnpackedSize::WriteToHeader(Some(bytes.len() as u64)),
        };
        let mut packed = Vec::new();
        lzma_rs::lzma_compress_with_options(&mut bytes.as_slice(), &mut packed, &options).unwrap();
        bytes = packed;
    }
    std::fs::write(file, bytes).unwrap();
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::super::MAX_CONTENT_FILE;
    use super::*;

    const FILES: &[(&str, &[u8])] = &[
        ("maps/b.bsp", b"second map"),
        ("maps/a.bsp", b"first map"),
        ("models/props/deep/barrel.mdl", b"barrel"),
        ("data/empty.txt", b""),
        ("readme.txt", b"last"),
    ];

    fn path(raw: &str) -> ContentPath {
        ContentPath::new(raw).unwrap()
    }

    /// The bytes of an archive of `files`.
    fn archive(files: &[(&str, &[u8])], version: u8, lzma: bool) -> Vec<u8> {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.gma");
        write_gma_with(&file, "Title", files, version, lzma);
        fs::read(file).unwrap()
    }

    /// A source and the directory that holds its file.
    struct Opened {
        source: GmaSource,
        _dir: tempfile::TempDir,
    }

    impl std::ops::Deref for Opened {
        type Target = GmaSource;
        fn deref(&self) -> &GmaSource {
            &self.source
        }
    }

    fn open_limited(bytes: &[u8], limits: &Limits) -> Result<Opened, ContentError> {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.gma");
        fs::write(&file, bytes).unwrap();
        let source = GmaSource::open_with(&file, "test".to_owned(), limits)?;
        Ok(Opened { source, _dir: dir })
    }

    fn open_bytes(bytes: &[u8]) -> Result<Opened, ContentError> {
        open_limited(bytes, &LIMITS)
    }

    /// Why `bytes` cannot be opened.
    fn open_error(bytes: &[u8], limits: &Limits) -> &'static str {
        match open_limited(bytes, limits) {
            Err(ContentError::Corrupt { what, .. }) => what,
            Err(other) => panic!("unexpected: {other:?}"),
            Ok(_) => panic!("opened"),
        }
    }

    fn assert_reads(source: &GmaSource, files: &[(&str, &[u8])]) {
        for (name, bytes) in files {
            assert!(source.contains(&path(name)), "{name}");
            let read = source.read(&path(name)).unwrap().unwrap();
            assert_eq!(read, *bytes, "{name}");
        }
    }

    /// An archive up to the start of its file list.
    fn header() -> Vec<u8> {
        let mut bytes = b"GMAD\x03".to_vec();
        bytes.extend([0; 16]);
        bytes.extend(b"\0t\0d\0a\0");
        bytes.extend(1_i32.to_le_bytes());
        bytes
    }

    /// One record of the file list.
    fn record(name: &str, size: i64) -> Vec<u8> {
        let mut bytes = 1_u32.to_le_bytes().to_vec();
        bytes.extend(name.as_bytes());
        bytes.push(0);
        bytes.extend(size.to_le_bytes());
        bytes.extend([0; 4]);
        bytes
    }

    /// An archive with these records and this data.
    fn hand_built(records: &[(&str, i64)], data: &[u8]) -> Vec<u8> {
        let mut bytes = header();
        for &(name, size) in records {
            bytes.extend(record(name, size));
        }
        bytes.extend([0; 4]);
        bytes.extend_from_slice(data);
        bytes
    }

    #[test]
    fn files_read_back_with_title() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("123456789.gma");
        write_gma(&file, "My \u{e9} addon", FILES);
        assert_eq!(fs::read(&file).unwrap()[..5], *b"GMAD\x03");
        let source = GmaSource::open(&file).unwrap();
        assert_eq!(source.name(), "addon 123456789.gma");
        assert_eq!(source.title(), "My \u{e9} addon");
        assert_reads(&source, FILES);
        assert!(!source.contains(&path("maps/c.bsp")));
        assert!(source.read(&path("maps/c.bsp")).unwrap().is_none());
    }

    #[test]
    fn versions_1_to_3_are_accepted() {
        for version in 1..=3 {
            let source = open_bytes(&archive(FILES, version, false)).unwrap();
            assert_eq!(source.title(), "Title", "version {version}");
            assert_reads(&source, FILES);
        }
        for version in [0, 4, 255] {
            let mut bytes = archive(FILES, 3, false);
            bytes[4] = version;
            assert_eq!(
                open_error(&bytes, &LIMITS),
                "the addon format version is not 1, 2 or 3"
            );
        }
    }

    #[test]
    fn the_documented_layout_is_read() {
        let mut bytes = b"GMAD\x02".to_vec();
        bytes.extend(76_561_198_000_000_000_u64.to_le_bytes());
        bytes.extend(1_700_000_000_u64.to_le_bytes());
        bytes.extend(b"Counter-Strike\0Half-Life 2\0\0");
        bytes.extend(b"Title\0{\"type\": \"map\"}\0Author\0");
        bytes.extend(1_i32.to_le_bytes());
        for (number, name, size) in [(1_u32, "a.txt", 2_i64), (2, "b.txt", 3)] {
            bytes.extend(number.to_le_bytes());
            bytes.extend(name.as_bytes());
            bytes.push(0);
            bytes.extend(size.to_le_bytes());
            bytes.extend(0xDEAD_BEEF_u32.to_le_bytes());
        }
        bytes.extend(0_u32.to_le_bytes());
        bytes.extend(b"aabbb");
        let source = open_bytes(&bytes).unwrap();
        assert_eq!(source.title(), "Title");
        assert_reads(&source, &[("a.txt", b"aa"), ("b.txt", b"bbb")]);
    }

    #[test]
    fn lookup_ignores_case_and_lists_maps() {
        let files: &[(&str, &[u8])] = &[
            ("Maps\\B.BSP", b"b"),
            ("maps/a.bsp", b"a"),
            ("maps/a.nav", b"nav"),
            ("maps/sub/c.bsp", b"c"),
        ];
        let source = open_bytes(&archive(files, 3, false)).unwrap();
        assert_eq!(source.read(&path("MAPS/b.bsp")).unwrap().unwrap(), b"b");
        let expected = [path("maps/a.bsp"), path("maps/b.bsp")];
        assert_eq!(source.list("maps/", "bsp").unwrap(), expected);
        assert!(source.list("../maps", "bsp").unwrap().is_empty());
        assert_eq!(source.size(&path("maps/a.nav")), Some(3));
        assert_eq!(source.size(&path("maps/b.nav")), None);
    }

    #[test]
    fn unsafe_and_repeated_names_are_skipped_without_moving_later_data() {
        let files: &[(&str, &[u8])] = &[
            ("../outside.txt", b"outside"),
            ("good.txt", b"first"),
            ("c:/drive.txt", b"drive"),
            ("GOOD.txt", b"second"),
            ("maps/a.bsp", b"map"),
        ];
        let source = open_bytes(&archive(files, 3, false)).unwrap();
        assert_eq!(source.entries.len(), 2);
        assert_reads(&source, &[("good.txt", b"first"), ("maps/a.bsp", b"map")]);
    }

    #[test]
    fn data_is_read_only_when_asked_for() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.gma");
        let big = vec![7; 4 * 1024 * 1024];
        write_gma(&file, "t", &[("big.bin", &big), ("small.txt", b"small")]);

        // Parsing takes the header and list, and not a byte of the data.
        let bytes = fs::read(&file).unwrap();
        let mut rest = bytes.as_slice();
        assert!(parse(&mut rest, &LIMITS).is_ok());
        assert_eq!(rest.len(), big.len() + 5);

        let source = GmaSource::open(&file).unwrap();
        assert!(matches!(source.data, Data::File(_)));
        // What is read is what the file holds now: nothing was kept.
        let mut changed = bytes;
        let at = changed.len() - 5;
        changed[at..].copy_from_slice(b"later");
        fs::write(&file, &changed).unwrap();
        assert_eq!(source.read(&path("small.txt")).unwrap().unwrap(), b"later");
        fs::remove_file(&file).unwrap();
        let result = source.read(&path("small.txt"));
        assert!(matches!(result, Err(ContentError::Io(_))), "{result:?}");
    }

    /// `bytes` as an LZMA stream that does not state its unpacked size.
    fn pack_without_size(mut bytes: &[u8]) -> Vec<u8> {
        let mut packed = Vec::new();
        lzma_rs::lzma_compress(&mut bytes, &mut packed).unwrap();
        assert_eq!(packed[5..13], [0xff; 8]);
        packed
    }

    #[test]
    fn lzma_wrapped_archive_reads_back() {
        let known = archive(FILES, 3, true);
        assert_ne!(known[..4], *MAGIC);
        let unknown = pack_without_size(&archive(FILES, 3, false));
        // Workshop files state dictionaries of many megabytes.
        let mut large_dictionary = known.clone();
        large_dictionary[1..5].copy_from_slice(&u32::MAX.to_le_bytes());
        for packed in [known, unknown, large_dictionary] {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("old.bin");
            fs::write(&file, packed).unwrap();
            let source = GmaSource::open(&file).unwrap();
            fs::remove_file(&file).unwrap();
            assert_eq!(source.name(), "addon old.bin");
            assert_eq!(source.title(), "Title");
            assert_reads(&source, FILES);
        }
    }

    #[test]
    fn an_lzma_archive_that_unpacks_to_too_much_is_too_large() {
        let plain = archive(FILES, 3, false);
        let length = plain.len() as u64;
        let known = archive(FILES, 3, true);
        let unknown = pack_without_size(&plain);
        // More than one dictionary's worth, so it overflows part way through.
        let long = vec![b'x'; 20_000];
        let mut long = pack_without_size(&archive(&[("a", &long)], 3, false));
        long[1..5].copy_from_slice(&4096_u32.to_le_bytes());
        let capped = |unpacked_bytes| Limits {
            unpacked_bytes,
            ..LIMITS
        };
        for packed in [&known, &unknown] {
            assert!(open_limited(packed, &capped(length)).is_ok());
        }
        for (packed, cap) in [(known, length - 1), (unknown, length - 1), (long, 10_000)] {
            let result = open_limited(&packed, &capped(cap)).map(drop).err();
            assert!(
                matches!(result, Some(ContentError::TooLarge { .. })),
                "{result:?}"
            );
        }
        // A size beyond the cap is refused on the header's word.
        let mut claims = archive(FILES, 3, true);
        claims[5..13].copy_from_slice(&(LIMITS.unpacked_bytes + 1).to_le_bytes());
        claims.truncate(LZMA_START);
        assert!(matches!(
            open_bytes(&claims).map(drop).err(),
            Some(ContentError::TooLarge { .. })
        ));
    }

    #[test]
    fn negative_or_oversized_entry_is_corrupt() {
        for size in [-1, i64::MIN] {
            let bytes = hand_built(&[("a.txt", size)], b"data");
            assert_eq!(open_error(&bytes, &LIMITS), "a file has a negative size");
        }

        // An oversized file is too large; what follows it is past the end.
        for size in [MAX_CONTENT_FILE as i64 + 1, i64::MAX] {
            let records = [("ok", 2), ("huge", size), ("more", i64::MAX), ("after", 2)];
            let source = open_bytes(&hand_built(&records, b"okdata")).unwrap();
            assert_reads(&source, &[("ok", b"ok")]);
            let result = source.read(&path("huge"));
            assert!(
                matches!(&result, Err(ContentError::TooLarge { path, .. }) if path == "huge"),
                "{result:?}"
            );
            let result = source.read(&path("after"));
            assert!(
                matches!(result, Err(ContentError::Corrupt { .. })),
                "{result:?}"
            );
        }
    }

    /// The file is gone, which would show if it were opened again.
    #[test]
    fn entry_over_the_limit_is_refused_without_opening_the_archive() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.gma");
        write_gma(&file, "title", &[("a.txt", b"hello")]);
        let source = GmaSource::open(&file).unwrap();
        fs::remove_file(&file).unwrap();
        let read = |max| source.read_limited(&path("a.txt"), max).unwrap_err();
        assert!(matches!(read(4), ContentError::TooLarge { .. }));
        assert!(matches!(read(5), ContentError::Io(_)));
    }

    #[test]
    fn entry_data_past_the_end_is_corrupt_for_that_file() {
        let bytes = hand_built(&[("a", 2), ("b", 3)], b"aabb");
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.gma");
        fs::write(&file, &bytes).unwrap();
        let on_disk = GmaSource::open(&file).unwrap();
        let mut packed = Vec::new();
        lzma_rs::lzma_compress(&mut bytes.as_slice(), &mut packed).unwrap();
        let in_memory = open_bytes(&packed).unwrap();
        for source in [&on_disk, &*in_memory] {
            assert_reads(source, &[("a", b"aa")]);
            let result = source.read(&path("b"));
            assert!(
                matches!(result, Err(ContentError::Corrupt { .. })),
                "{result:?}"
            );
        }
    }

    #[test]
    fn not_an_addon_is_corrupt() {
        let text: &[u8] = b"This is plainly not a workshop addon of any kind.";
        for bytes in [b"".as_slice(), b"GMA", text, &[0; 64], &[0xff; 64]] {
            open_error(bytes, &LIMITS);
        }
        let other = pack_without_size(b"packed, but not an addon");
        assert_eq!(
            open_error(&other, &LIMITS),
            "it unpacks to something other than an addon"
        );
        let missing = GmaSource::open(Path::new("no such file.gma"));
        assert!(matches!(missing, Err(ContentError::Io(_))));
    }

    #[test]
    fn an_unterminated_string_is_corrupt_not_a_scan_to_the_end() {
        const WHAT: &str = "a string is unterminated or too long";
        let start = &header()[..21];
        // Far more follows than a string may hold.
        let mut bytes = start.to_vec();
        bytes.resize(1024 * 1024, b'a');
        let mut rest = bytes.as_slice();
        assert!(matches!(
            parse(&mut rest, &LIMITS),
            Err(OpenError::Corrupt(WHAT))
        ));
        assert_eq!(bytes.len() - rest.len(), start.len() + MAX_STRING + 1);

        let named = |n: usize| hand_built(&[(&"a".repeat(n), 0)], b"");
        assert!(open_bytes(&named(MAX_STRING)).is_ok());
        assert_eq!(open_error(&named(MAX_STRING + 1), &LIMITS), WHAT);
    }

    #[test]
    fn a_description_may_be_long_but_not_without_limit() {
        let described = |length: usize| {
            let plain = hand_built(&[("a.txt", 5)], b"hello");
            // `d` and its NUL, the description, follow the title.
            assert_eq!(plain[24..26], *b"d\0");
            let description = vec![b'd'; length];
            [&plain[..24], &description, &plain[25..]].concat()
        };
        for length in [100_000, MAX_DESCRIPTION] {
            let source = open_bytes(&described(length)).unwrap();
            assert_reads(&source, &[("a.txt", b"hello")]);
        }
        assert_eq!(
            open_error(&described(MAX_DESCRIPTION + 1), &LIMITS),
            "a string is unterminated or too long"
        );
    }

    #[test]
    fn a_list_with_too_many_entries_is_refused_at_once() {
        // Cut short after the third record, which is never reached.
        let mut bytes = header();
        for name in ["a", "a", "a"] {
            bytes.extend(record(name, 0));
        }
        let two = Limits {
            entries: 2,
            ..LIMITS
        };
        let three = Limits {
            entries: 3,
            ..LIMITS
        };
        assert_eq!(
            open_error(&bytes, &two),
            "the file list has too many entries"
        );
        assert_eq!(open_error(&bytes, &three), "the file list is cut short");
        assert_eq!(LIMITS.entries, 1_000_000);
    }

    #[test]
    fn the_total_length_of_the_names_is_capped() {
        // Skipped names and repeats take no room in the index.
        let records = [("abc", 0), ("abc", 0), ("../long name", 0), ("de", 0)];
        let bytes = hand_built(&records, b"");
        let capped = |index_bytes| Limits {
            index_bytes,
            ..LIMITS
        };
        assert!(open_limited(&bytes, &capped(5)).is_ok());
        assert_eq!(
            open_error(&bytes, &capped(4)),
            "the file names are too long in total"
        );
        assert_eq!(LIMITS.index_bytes, 64 * 1024 * 1024);
    }

    #[test]
    fn the_header_and_list_together_are_capped() {
        let bytes = hand_built(&[("a.txt", 0)], b"");
        let capped = |list_bytes| Limits {
            list_bytes,
            ..LIMITS
        };
        assert!(open_limited(&bytes, &capped(bytes.len() as u64)).is_ok());
        for n in 4..bytes.len() as u64 {
            assert_eq!(open_error(&bytes, &capped(n)), "the file list is too long");
        }
    }

    /// Reads everything in `bytes`, if it can be opened. For damaged archives,
    /// where only a panic is wrong.
    fn read_all(bytes: &[u8]) {
        // Damage can make a stream unpack to no end; a low cap keeps that quick.
        let limits = Limits {
            unpacked_bytes: 64 * 1024,
            ..LIMITS
        };
        if let Ok(source) = open_limited(bytes, &limits) {
            for name in source.entries.keys() {
                let _ = source.read(name);
            }
        }
    }

    fn samples() -> [Vec<u8>; 4] {
        [
            archive(FILES, 1, false),
            archive(FILES, 3, false),
            archive(FILES, 3, true),
            pack_without_size(&archive(FILES, 3, false)),
        ]
    }

    #[test]
    fn every_truncation_is_handled() {
        for bytes in samples() {
            for n in 0..bytes.len() {
                read_all(&bytes[..n]);
            }
        }
    }

    #[test]
    fn damaged_archives_never_panic() {
        for bytes in samples() {
            for i in 0..bytes.len() {
                for flip in [0x01, 0x80, 0xff] {
                    let mut bad = bytes.clone();
                    bad[i] ^= flip;
                    read_all(&bad);
                }
            }
        }
    }
}
