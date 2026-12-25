//! The files packed inside a map: a zip archive in one of its lumps.

use std::collections::BTreeMap;
use std::path::Path;

use super::{ContentError, ContentPath, Source, MAX_CONTENT_FILE};
use crate::lzma;

const LOCAL_HEADER_ID: &[u8; 4] = b"PK\x03\x04";
const DIRECTORY_ENTRY_ID: &[u8; 4] = b"PK\x01\x02";
const END_RECORD_ID: &[u8; 4] = b"PK\x05\x06";

// Record sizes, without the names and other text that follow.
const LOCAL_HEADER_SIZE: usize = 30;
const DIRECTORY_ENTRY_SIZE: usize = 46;
const END_RECORD_SIZE: usize = 22;

/// The longest comment that can follow the end record, as its length is 16-bit.
const MAX_COMMENT_SIZE: usize = u16::MAX as usize;

const METHOD_STORED: u16 = 0;
const METHOD_LZMA: u16 = 14;

/// A zip archive held in memory. Its directory is read once; files are unpacked
/// when they are asked for.
///
/// Only what the engine itself writes and reads is supported: stored and LZMA
/// entries, without the 64-bit extensions.
pub struct ZipSource {
    name: String,
    bytes: Vec<u8>,
    entries: BTreeMap<ContentPath, Entry>,
}

/// What the central directory says about a file. Nothing here has been checked
/// against the archive.
struct Entry {
    method: u16,
    packed_size: u32,
    size: u32,
    header_offset: u32,
}

impl ZipSource {
    /// Reads the archive's directory. No bytes at all, as in a map without
    /// packed files, give a source that contains nothing.
    ///
    /// Entries whose names are not content paths, such as directories, are left
    /// out. If a name appears twice, the first entry is used.
    pub fn new(bytes: Vec<u8>, name: String) -> Result<ZipSource, ContentError> {
        let entries = if bytes.is_empty() {
            BTreeMap::new()
        } else {
            read_directory(&bytes).map_err(|what| ContentError::Corrupt {
                source_name: name.clone(),
                what,
            })?
        };
        Ok(ZipSource {
            name,
            bytes,
            entries,
        })
    }

    /// The contents of `entry`, whose size has been checked.
    fn unpack(&self, entry: &Entry) -> Result<Vec<u8>, &'static str> {
        let packed = self
            .packed(entry)
            .ok_or("a packed file is not where the directory says")?;
        match entry.method {
            METHOD_STORED if entry.packed_size == entry.size => Ok(packed.to_vec()),
            METHOD_STORED => Err("a stored file has two different sizes"),
            METHOD_LZMA => {
                unpack_lzma(packed, entry.size).ok_or("a packed file could not be decompressed")
            }
            _ => Err("a packed file uses an unknown compression method"),
        }
    }

    /// The bytes of `entry` as they are in the archive.
    fn packed(&self, entry: &Entry) -> Option<&[u8]> {
        let header = self.bytes.get(entry.header_offset as usize..)?;
        if !header.starts_with(LOCAL_HEADER_ID) {
            return None;
        }
        // The name and the extra field. The latter can differ in length from
        // the one in the directory.
        let text = usize::from(u16_at(header, 26)?) + usize::from(u16_at(header, 28)?);
        let data = header.get(LOCAL_HEADER_SIZE + text..)?;
        data.get(..entry.packed_size as usize)
    }
}

impl Source for ZipSource {
    fn name(&self) -> &str {
        &self.name
    }

    fn contains(&self, path: &ContentPath) -> bool {
        self.entries.contains_key(path)
    }

    fn read(&self, path: &ContentPath) -> Result<Option<Vec<u8>>, ContentError> {
        let Some(entry) = self.entries.get(path) else {
            return Ok(None);
        };
        if u64::from(entry.size) > MAX_CONTENT_FILE {
            return Err(ContentError::TooLarge {
                source_name: self.name.clone(),
                path: path.as_str().to_owned(),
            });
        }
        let contents = self.unpack(entry).map_err(|what| ContentError::Corrupt {
            source_name: self.name.clone(),
            what,
        })?;
        Ok(Some(contents))
    }

    fn list(&self, prefix: &str, extension: &str) -> Vec<ContentPath> {
        let trimmed = prefix.trim_matches(['/', '\\']);
        let directory = if trimmed.is_empty() {
            String::new()
        } else {
            match ContentPath::new(trimmed) {
                Some(directory) => format!("{}/", directory.as_str()),
                None => return Vec::new(),
            }
        };
        let is_listed = |path: &&ContentPath| {
            let Some(name) = path.as_str().strip_prefix(&directory) else {
                return false;
            };
            let found = Path::new(name).extension();
            !name.contains('/') && found.is_some_and(|e| e.eq_ignore_ascii_case(extension))
        };
        self.entries.keys().filter(is_listed).cloned().collect()
    }
}

/// Indexes the central directory of a zip archive, or says what is wrong.
fn read_directory(bytes: &[u8]) -> Result<BTreeMap<ContentPath, Entry>, &'static str> {
    let end = find_end_record(bytes).ok_or("the archive has no end record")?;
    let (count, mut directory) =
        directory_of(bytes, end).ok_or("the archive's directory is outside it")?;

    let mut entries = BTreeMap::new();
    for _ in 0..count {
        let (name, entry, rest) =
            split_entry(directory).ok_or("the archive's directory is damaged")?;
        directory = rest;
        // Entity text is decoded the same way, so names in it still match.
        if let Some(path) = ContentPath::new(&String::from_utf8_lossy(name)) {
            entries.entry(path).or_insert(entry);
        }
    }
    Ok(entries)
}

/// Where the end record starts. It is the last thing in the archive except for
/// a comment.
fn find_end_record(bytes: &[u8]) -> Option<usize> {
    let last = bytes.len().checked_sub(END_RECORD_SIZE)?;
    let first = last.saturating_sub(MAX_COMMENT_SIZE);
    (first..=last)
        .rev()
        .find(|&at| bytes[at..].starts_with(END_RECORD_ID))
}

/// The number of entries in the central directory, and its bytes.
fn directory_of(bytes: &[u8], end: usize) -> Option<(u16, &[u8])> {
    let (before, end_record) = bytes.split_at_checked(end)?;
    let count = u16_at(end_record, 10)?;
    let size = u32_at(end_record, 12)? as usize;
    let offset = u32_at(end_record, 16)? as usize;
    Some((count, before.get(offset..)?.get(..size)?))
}

/// The name and details of the first entry in `directory`, and what follows it.
fn split_entry(directory: &[u8]) -> Option<(&[u8], Entry, &[u8])> {
    let (record, rest) = directory.split_at_checked(DIRECTORY_ENTRY_SIZE)?;
    if !record.starts_with(DIRECTORY_ENTRY_ID) {
        return None;
    }
    let entry = Entry {
        method: u16_at(record, 10)?,
        packed_size: u32_at(record, 20)?,
        size: u32_at(record, 24)?,
        header_offset: u32_at(record, 42)?,
    };
    let (name, rest) = rest.split_at_checked(u16_at(record, 28)?.into())?;
    let (_extra, rest) = rest.split_at_checked(u16_at(record, 30)?.into())?;
    let (_comment, rest) = rest.split_at_checked(u16_at(record, 32)?.into())?;
    Some((name, entry, rest))
}

/// Unpacks an LZMA entry: two bytes of encoder version, the size of the
/// properties, the properties, then the stream. The unpacked size is only in
/// the directory, unlike in a compressed lump.
fn unpack_lzma(packed: &[u8], size: u32) -> Option<Vec<u8>> {
    if usize::from(u16_at(packed, 2)?) != lzma::PROPERTIES_SIZE {
        return None;
    }
    let (properties, stream) = packed.get(4..)?.split_first_chunk()?;
    lzma::decompress(properties, size, stream)
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    let field = bytes.get(at..)?.first_chunk()?;
    Some(u16::from_le_bytes(*field))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    let field = bytes.get(at..)?.first_chunk()?;
    Some(u32::from_le_bytes(*field))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bsp::{Bsp, MapBuilder};
    use crate::testmaps::real_map;

    // Offsets of fields in the central directory's records.
    const METHOD: usize = 10;
    const PACKED_SIZE: usize = 20;
    const SIZE: usize = 24;
    const HEADER_OFFSET: usize = 42;

    fn path(raw: &str) -> ContentPath {
        ContentPath::new(raw).unwrap()
    }

    /// An archive of stored files, as it comes out of a parsed map.
    fn archive(files: &[(&str, &[u8])]) -> Vec<u8> {
        let map = files.iter().fold(MapBuilder::new(), |map, (name, bytes)| {
            map.packed_file(name, bytes)
        });
        Bsp::parse(&map.build()).unwrap().pakfile
    }

    fn open(bytes: Vec<u8>) -> ZipSource {
        ZipSource::new(bytes, "map".to_owned()).unwrap()
    }

    fn read(zip: &ZipSource, name: &str) -> Vec<u8> {
        zip.read(&path(name)).unwrap().unwrap()
    }

    /// Where the central directory's record for `name` starts.
    fn record_of(archive: &[u8], name: &str) -> usize {
        let is_record = |at: &usize| {
            archive[*at..].starts_with(b"PK\x01\x02")
                && archive[at + 46..].starts_with(name.as_bytes())
        };
        (0..archive.len()).find(is_record).unwrap()
    }

    fn patch(archive: &mut [u8], at: usize, value: &[u8]) {
        archive[at..at + value.len()].copy_from_slice(value);
    }

    /// `data` as an LZMA entry's contents: version, size of the properties, the
    /// properties, the stream.
    fn lzma_payload(data: &[u8]) -> Vec<u8> {
        let mut lzma = Vec::new();
        lzma_rs::lzma_compress(&mut &data[..], &mut lzma).unwrap();
        let mut payload = vec![9, 38, 5, 0];
        payload.extend_from_slice(&lzma[..5]);
        payload.extend_from_slice(&lzma[13..]);
        payload
    }

    /// An archive with the LZMA entry `a.txt`, whose contents are `payload` and
    /// claim to unpack to `size` bytes, and the stored entry `b.txt`.
    fn with_lzma_entry(payload: &[u8], size: u32) -> Vec<u8> {
        let mut bytes = archive(&[("a.txt", payload), ("b.txt", b"other")]);
        let record = record_of(&bytes, "a.txt");
        patch(&mut bytes, record + METHOD, &14_u16.to_le_bytes());
        patch(&mut bytes, record + SIZE, &size.to_le_bytes());
        bytes
    }

    /// Reading `a.txt` says it is corrupt, and `b.txt` can still be read.
    fn assert_only_a_is_corrupt(bytes: Vec<u8>) {
        let zip = open(bytes);
        assert!(zip.contains(&path("a.txt")));
        let result = zip.read(&path("a.txt"));
        assert!(
            matches!(result, Err(ContentError::Corrupt { .. })),
            "{result:?}"
        );
        assert_eq!(read(&zip, "b.txt"), b"other");
    }

    #[test]
    fn stored_entry_reads_back() {
        let zip = open(archive(&[
            ("materials/x.vmt", b"hello"),
            ("empty.txt", b""),
        ]));
        assert_eq!(zip.name(), "map");
        assert_eq!(read(&zip, "materials/x.vmt"), b"hello");
        assert_eq!(read(&zip, "empty.txt"), b"");
        assert!(zip.contains(&path("materials/x.vmt")));
        assert!(!zip.contains(&path("materials/y.vmt")));
        assert!(zip.read(&path("materials/y.vmt")).unwrap().is_none());
    }

    #[test]
    fn lzma_entry_reads_back() {
        let text = b"hello hello hello hello";
        let zip = open(with_lzma_entry(&lzma_payload(text), text.len() as u32));
        assert_eq!(read(&zip, "a.txt"), text);
        assert_eq!(read(&zip, "b.txt"), b"other");
    }

    #[test]
    fn bad_lzma_entries_are_corrupt() {
        let good = lzma_payload(b"hello hello");
        let mut wrong_properties_size = good.clone();
        wrong_properties_size[2] = 6;
        let mut wrong_properties = good.clone();
        wrong_properties[4] = 0xff;
        for (payload, size) in [
            (&good[..], 500),
            (&good[..8], 11),
            (&good[..3], 11),
            (&[][..], 11),
            (&wrong_properties_size[..], 11),
            (&wrong_properties[..], 11),
        ] {
            assert_only_a_is_corrupt(with_lzma_entry(payload, size));
        }
    }

    #[test]
    fn names_are_matched_ignoring_case_and_slashes() {
        let zip = open(archive(&[("Models\\A.MDL", b"model")]));
        assert_eq!(read(&zip, "models/a.mdl"), b"model");
        assert_eq!(zip.list("models", "mdl"), [path("models/a.mdl")]);
    }

    #[test]
    fn empty_or_missing_pakfile_is_an_empty_source() {
        assert!(archive(&[]).is_empty());
        let no_files = [&b"PK\x05\x06"[..], &[0; 18]].concat();
        for bytes in [Vec::new(), no_files] {
            let zip = open(bytes);
            assert!(!zip.contains(&path("a.txt")));
            assert!(zip.read(&path("a.txt")).unwrap().is_none());
            assert!(zip.list("", "txt").is_empty());
        }
    }

    #[test]
    fn entry_pointing_outside_the_archive_is_corrupt_not_a_panic() {
        let good = archive(&[("a.txt", b"hello"), ("b.txt", b"other")]);
        let record = record_of(&good, "a.txt");
        // The third is inside the archive, but no local header is there.
        for offset in [0x7fff_ffff, u32::MAX, 1] {
            let mut bad = good.clone();
            patch(&mut bad, record + HEADER_OFFSET, &offset.to_le_bytes());
            assert_only_a_is_corrupt(bad);
        }
        for size in [good.len() as u32, u32::MAX] {
            let mut bad = good.clone();
            patch(&mut bad, record + PACKED_SIZE, &size.to_le_bytes());
            assert_only_a_is_corrupt(bad);
        }
    }

    #[test]
    fn stored_entry_with_two_different_sizes_is_corrupt() {
        let mut bytes = archive(&[("a.txt", b"hello"), ("b.txt", b"other")]);
        let record = record_of(&bytes, "a.txt");
        patch(&mut bytes, record + SIZE, &4_u32.to_le_bytes());
        assert_only_a_is_corrupt(bytes);
    }

    #[test]
    fn entry_claiming_a_huge_size_is_refused() {
        let payload = lzma_payload(b"hello");
        for size in [u32::MAX, MAX_CONTENT_FILE as u32 + 1] {
            let zip = open(with_lzma_entry(&payload, size));
            let result = zip.read(&path("a.txt"));
            assert!(
                matches!(&result, Err(ContentError::TooLarge { path, .. }) if path == "a.txt"),
                "{result:?}"
            );
            assert_eq!(read(&zip, "b.txt"), b"other");
        }
    }

    /// Reads everything in `bytes`, if it can be opened. For damaged archives,
    /// where only a panic is wrong.
    fn read_all(bytes: &[u8]) {
        if let Ok(zip) = ZipSource::new(bytes.to_vec(), "map".to_owned()) {
            for name in zip.entries.keys() {
                let _ = zip.read(name);
            }
        }
    }

    #[test]
    fn every_truncation_of_an_archive_is_handled() {
        let bytes = with_lzma_entry(&lzma_payload(b"hello hello"), 11);
        for n in 1..bytes.len() {
            let result = ZipSource::new(bytes[..n].to_vec(), "map".to_owned());
            assert!(
                matches!(result, Err(ContentError::Corrupt { .. })),
                "length {n}"
            );
        }
        // Cut from the front, so that the end record is found.
        for n in 0..bytes.len() {
            read_all(&bytes[n..]);
        }
    }

    #[test]
    fn damaged_archives_never_panic() {
        let bytes = with_lzma_entry(&lzma_payload(b"hello hello"), 11);
        for i in 0..bytes.len() {
            for flip in [0x01, 0x80, 0xff] {
                let mut bad = bytes.clone();
                bad[i] ^= flip;
                read_all(&bad);
            }
        }
    }

    #[test]
    fn directory_outside_the_archive_is_corrupt() {
        let good = archive(&[("a.txt", b"hello")]);
        let end = good.len() - 22;
        // One entry too many, then the directory's size and its offset.
        for (at, value) in [(10, 2), (12, 10), (12, u32::MAX), (16, 1), (16, u32::MAX)] {
            let mut bad = good.clone();
            patch(&mut bad, end + at, &value.to_le_bytes());
            let result = ZipSource::new(bad, "map".to_owned());
            assert!(matches!(result, Err(ContentError::Corrupt { .. })));
        }
    }

    #[test]
    fn unknown_compression_method_only_breaks_that_entry() {
        let mut bytes = archive(&[("a.txt", b"hello"), ("b.txt", b"other")]);
        let record = record_of(&bytes, "a.txt");
        patch(&mut bytes, record + METHOD, &8_u16.to_le_bytes());
        assert_only_a_is_corrupt(bytes);
    }

    #[test]
    fn a_comment_may_follow_the_end_record() {
        let mut bytes = archive(&[("a.txt", b"hello")]);
        let length = bytes.len() - 2;
        patch(&mut bytes, length, &u16::MAX.to_le_bytes());
        bytes.extend([b' '; u16::MAX as usize]);
        assert_eq!(read(&open(bytes.clone()), "a.txt"), b"hello");
        // No comment is longer, so nothing further back is searched.
        bytes.push(b' ');
        assert!(ZipSource::new(bytes, "map".to_owned()).is_err());
    }

    #[test]
    fn unusable_names_are_skipped_and_the_first_duplicate_wins() {
        let zip = open(archive(&[
            ("materials/", b""),
            ("../a.txt", b"outside"),
            ("a.txt", b"first"),
            ("A.TXT", b"second"),
        ]));
        assert_eq!(zip.entries.len(), 1);
        assert_eq!(read(&zip, "a.txt"), b"first");
    }

    #[test]
    fn list_gives_the_files_directly_inside_a_directory() {
        let zip = open(archive(&[
            ("maps/b.txt", b""),
            ("maps/A.TXT", b""),
            ("maps/c.vmt", b""),
            ("maps/txt", b""),
            ("maps/sub/d.txt", b""),
            ("maps2/e.txt", b""),
            ("root.txt", b""),
        ]));
        for prefix in ["maps", "Maps/", "\\MAPS\\"] {
            let expected = [path("maps/a.txt"), path("maps/b.txt")];
            assert_eq!(zip.list(prefix, "TXT"), expected, "{prefix}");
        }
        assert_eq!(zip.list("", "txt"), [path("root.txt")]);
        assert!(zip.list("map", "txt").is_empty());
        assert!(zip.list("maps/../maps", "txt").is_empty());
    }

    #[test]
    fn lockdown_pakfile_lists_and_reads() {
        let Some(bytes) = real_map() else { return };
        let zip = ZipSource::new(Bsp::parse(&bytes).unwrap().pakfile, "map".into()).unwrap();
        assert_eq!(zip.entries.len(), 595);
        let files = zip.list("materials/maps/dm_lockdown/tile", "vmt");
        assert!(!files.is_empty());
        let text = zip.read(&files[0]).unwrap().unwrap();
        assert!(text.starts_with(b"\"patch\""), "{}", text.escape_ascii());
        for name in zip.entries.keys() {
            assert!(zip.read(name).unwrap().is_some(), "{name:?}");
        }
    }
}
