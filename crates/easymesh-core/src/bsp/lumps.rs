//! The file header, the lump directory and the records inside lumps.

use std::borrow::Cow;

use glam::Vec3;

use super::BspError;
use crate::bytes::u32_at;
use crate::lzma;

pub(crate) const LUMP_ENTITIES: usize = 0;
pub(crate) const LUMP_PLANES: usize = 1;
pub(crate) const LUMP_VERTEXES: usize = 3;
pub(crate) const LUMP_NODES: usize = 5;
pub(crate) const LUMP_TEXINFO: usize = 6;
pub(crate) const LUMP_FACES: usize = 7;
pub(crate) const LUMP_LEAFS: usize = 10;
pub(crate) const LUMP_EDGES: usize = 12;
pub(crate) const LUMP_SURFEDGES: usize = 13;
pub(crate) const LUMP_MODELS: usize = 14;
pub(crate) const LUMP_LEAFBRUSHES: usize = 17;
pub(crate) const LUMP_BRUSHES: usize = 18;
pub(crate) const LUMP_BRUSHSIDES: usize = 19;
pub(crate) const LUMP_DISPINFO: usize = 26;
pub(crate) const LUMP_DISP_VERTS: usize = 33;
pub(crate) const LUMP_GAME: usize = 35;
pub(crate) const LUMP_PAKFILE: usize = 40;

// Record sizes, including the padding the map compiler leaves in.
pub(crate) const PLANE_SIZE: usize = 20;
pub(crate) const VERTEX_SIZE: usize = 12;
pub(crate) const NODE_SIZE: usize = 32;
pub(crate) const TEXINFO_SIZE: usize = 72;
pub(crate) const FACE_SIZE: usize = 56;
/// Leaf lump version 1.
pub(crate) const LEAF_SIZE: usize = 32;
/// Leaf lump version 0, found in BSP version 19.
pub(crate) const LEAF_SIZE_WITH_AMBIENT: usize = 56;
pub(crate) const EDGE_SIZE: usize = 4;
pub(crate) const SURFEDGE_SIZE: usize = 4;
pub(crate) const MODEL_SIZE: usize = 48;
pub(crate) const LEAFBRUSH_SIZE: usize = 2;
pub(crate) const BRUSH_SIZE: usize = 12;
pub(crate) const BRUSHSIDE_SIZE: usize = 8;
pub(crate) const DISPINFO_SIZE: usize = 176;
pub(crate) const DISP_VERT_SIZE: usize = 20;

/// How many times the published SDK's limits a map may go to. Garry's Mod runs
/// its own fork of the engine and has raised several of them, and refusing a map
/// that it can load would be worse than using more memory.
pub(crate) const HEADROOM: usize = 4;

// The most records that are read from each lump: the SDK's limit with headroom.
// Without these, a small file could expand into any amount of output, as lumps
// can be compressed and records can share what they point at.
pub(crate) const MAX_PLANES: usize = 65_536 * HEADROOM;
pub(crate) const MAX_VERTEXES: usize = 65_536 * HEADROOM;
pub(crate) const MAX_NODES: usize = 65_536 * HEADROOM;
pub(crate) const MAX_TEXINFOS: usize = 32_768 * HEADROOM;
pub(crate) const MAX_FACES: usize = 65_536 * HEADROOM;
pub(crate) const MAX_LEAFS: usize = 65_536 * HEADROOM;
pub(crate) const MAX_EDGES: usize = 256_000 * HEADROOM;
pub(crate) const MAX_SURFEDGES: usize = 512_000 * HEADROOM;
pub(crate) const MAX_MODELS: usize = 1024 * HEADROOM;
pub(crate) const MAX_LEAFBRUSHES: usize = 65_536 * HEADROOM;
pub(crate) const MAX_BRUSHES: usize = 32_768 * HEADROOM;
pub(crate) const MAX_BRUSHSIDES: usize = 655_360 * HEADROOM;
pub(crate) const MAX_DISPINFOS: usize = 32_768 * HEADROOM;
/// As many as if every displacement had the highest power.
pub(crate) const MAX_DISP_VERTS: usize = 32_768 * 17 * 17 * HEADROOM;
/// Of the grids of all displacements together, about 14,500 of the highest power;
/// real maps have far fewer. Displacements can share their entries in the vertex
/// lump, so its limit does not keep this down, and every grid costs memory for
/// its triangles and their index too.
pub(crate) const MAX_DISP_GRID_VERTS: usize = 4_194_304;
/// Leaf brush entries read for all models together. Models can share leaves,
/// so the limits on models and leaf brushes do not keep this down.
pub(crate) const MAX_MODEL_LEAFBRUSHES: usize = 1_048_576;
/// Of text. The engine has no such limit, but no real map comes close.
pub(crate) const MAX_ENTITIES_SIZE: usize = 32 << 20;

pub(crate) const HEADER_LUMPS: usize = 64;
/// Ident, version, the lump directory and the map revision.
pub(crate) const HEADER_SIZE: usize = 8 + HEADER_LUMPS * LUMP_ENTRY_SIZE + 4;
/// Offset, length, version and uncompressed size.
const LUMP_ENTRY_SIZE: usize = 16;

/// The version that Left 4 Dead 2 shares with maps in the usual format.
const L4D2_VERSION: u32 = 21;
/// How many lumps have to look like Left 4 Dead 2's before a map counts as one.
/// Any map that can be played has more, and a few damaged entries do not get
/// there.
const MIN_L4D2_LUMPS: usize = 4;

pub(crate) const IDENT: &[u8; 4] = b"VBSP";
const MIN_VERSION: u32 = 19;
const MAX_VERSION: u32 = 21;

pub(crate) const LZMA_ID: &[u8; 4] = b"LZMA";
/// Id, actual size, compressed size and five property bytes.
const LZMA_HEADER_SIZE: usize = 17;

/// An entry in the game lump's own directory: id, flags, version, offset and
/// length.
pub(crate) const GAME_ENTRY_SIZE: usize = 16;
/// Set in the flags of a game lump entry whose contents are compressed.
pub(crate) const GAME_FLAG_COMPRESSED: u16 = 1;

const GAME_TRUNCATED: BspError = BspError::Truncated { lump: LUMP_GAME };

/// Where one part of the game lump is.
pub(crate) struct GameEntry {
    pub version: u16,
    compressed: bool,
    /// Unlike all else in a lump, this counts from the start of the file.
    start: usize,
    /// Of the contents before compression.
    length: usize,
    /// Where the part after this one starts.
    next: Option<usize>,
}

/// A `.bsp` whose header and lump directory have been checked.
pub(crate) struct Lumps<'a> {
    pub version: u32,
    file: &'a [u8],
    data: [&'a [u8]; HEADER_LUMPS],
    lump_versions: [u32; HEADER_LUMPS],
}

impl<'a> Lumps<'a> {
    pub fn new(bytes: &'a [u8]) -> Result<Self, BspError> {
        if !bytes.starts_with(IDENT) {
            return Err(BspError::NotBsp);
        }
        let version = u32_at(bytes, 4).ok_or(BspError::NotBsp)?;
        if !(MIN_VERSION..=MAX_VERSION).contains(&version) {
            return Err(BspError::UnsupportedVersion(version));
        }
        if bytes.len() < HEADER_SIZE {
            return Err(BspError::Truncated { lump: 0 });
        }

        if version == L4D2_VERSION && has_l4d2_directory(bytes) {
            return Err(BspError::UnsupportedFormat("Left 4 Dead 2 map format"));
        }

        let mut data: [&[u8]; HEADER_LUMPS] = [&[]; HEADER_LUMPS];
        let mut lump_versions = [0; HEADER_LUMPS];
        for lump in 0..HEADER_LUMPS {
            let entry = 8 + lump * LUMP_ENTRY_SIZE;
            data[lump] = slice_of(bytes, entry).ok_or(BspError::Truncated { lump })?;
            lump_versions[lump] = u32_at(bytes, entry + 8).ok_or(BspError::Truncated { lump })?;
        }
        Ok(Lumps {
            version,
            file: bytes,
            data,
            lump_versions,
        })
    }

    /// The format version of lump `lump`, which is separate from the map's.
    pub fn lump_version(&self, lump: usize) -> u32 {
        self.lump_versions[lump]
    }

    /// The contents of lump `lump` as they are in the file.
    pub fn raw(&self, lump: usize) -> &'a [u8] {
        self.data[lump]
    }

    /// The contents of lump `lump`, decompressed if it was stored with LZMA.
    /// Fails if they are longer than `max_size` bytes.
    pub fn lump(&self, lump: usize, max_size: usize) -> Result<Cow<'a, [u8]>, BspError> {
        let data = *self.data.get(lump).ok_or(BspError::BadIndex { lump })?;
        unpack(data, lump, max_size)
    }

    /// The directory entry of the part `id` of the game lump. `None` if there is
    /// no such part.
    pub fn game_entry(&self, id: &[u8; 4]) -> Result<Option<GameEntry>, BspError> {
        let data = self.raw(LUMP_GAME);
        if data.is_empty() {
            return Ok(None);
        }
        let count = u32_at(data, 0).ok_or(GAME_TRUNCATED)? as usize;
        let entries = data[4..].chunks_exact(GAME_ENTRY_SIZE);
        if count > entries.len() {
            return Err(GAME_TRUNCATED);
        }
        let mut entries = entries.take(count).map(Record);
        // The engine's tools use the first if there are several.
        let Some(entry) = entries.find(|entry| entry.0.starts_with(id)) else {
            return Ok(None);
        };
        Ok(Some(GameEntry {
            compressed: entry.u16(4) & GAME_FLAG_COMPRESSED != 0,
            version: entry.u16(6),
            start: entry.u32(8) as usize,
            length: entry.u32(12) as usize,
            next: entries.next().map(|next| next.u32(8) as usize),
        }))
    }

    /// The contents of a part of the game lump, decompressed if necessary.
    /// Fails if they are longer than `max_size` bytes.
    pub fn game_contents(
        &self,
        entry: &GameEntry,
        max_size: usize,
    ) -> Result<Cow<'a, [u8]>, BspError> {
        let start = entry.start;
        if entry.length == 0 {
            return Ok(Cow::Borrowed(&[]));
        }
        let end = if entry.compressed {
            // The length is that of the unpacked contents, so they end where
            // the next part starts. The entry that the engine's tools add to
            // mark the end may have no offset.
            entry
                .next
                .filter(|&next| next > start)
                .or_else(|| self.end_of(LUMP_GAME))
        } else {
            start.checked_add(entry.length)
        };
        let stored = end.and_then(|end| self.file.get(start..end));
        contents(
            stored.ok_or(GAME_TRUNCATED)?,
            entry.compressed,
            LUMP_GAME,
            max_size,
        )
    }

    /// Where in the file lump `lump` ends.
    fn end_of(&self, lump: usize) -> Option<usize> {
        let entry = 8 + lump * LUMP_ENTRY_SIZE;
        let offset = u32_at(self.file, entry)? as usize;
        offset.checked_add(self.data[lump].len())
    }
}

/// Whether the directory entries hold version, offset and length instead of
/// offset, length and version.
///
/// Read in the usual order, such an entry has its small version number as the
/// offset, which would put the lump inside the header. So this is the case if
/// no lump makes sense in the usual order and several do in the other.
fn has_l4d2_directory(bytes: &[u8]) -> bool {
    // Whether two neighbouring fields are the offset and length of a lump.
    let is_lump = |at: usize| {
        let (Some(offset), Some(length)) = (u32_at(bytes, at), u32_at(bytes, at + 4)) else {
            return false;
        };
        let end = u64::from(offset) + u64::from(length);
        length > 0 && offset as usize >= HEADER_SIZE && end <= bytes.len() as u64
    };
    let entries = || (0..HEADER_LUMPS).map(|lump| 8 + lump * LUMP_ENTRY_SIZE);
    !entries().any(is_lump) && entries().filter(|&at| is_lump(at + 4)).count() >= MIN_L4D2_LUMPS
}

/// The bytes named by the directory entry at `entry`.
fn slice_of(bytes: &[u8], entry: usize) -> Option<&[u8]> {
    let offset = u32_at(bytes, entry)? as usize;
    let length = u32_at(bytes, entry + 4)? as usize;
    if length == 0 {
        return Some(&[]);
    }
    bytes.get(offset..offset.checked_add(length)?)
}

/// What is `stored` for a whole lump, decompressed if it needs to be. Fails if
/// that is longer than `max_size` bytes.
pub(crate) fn unpack(
    stored: &[u8],
    lump: usize,
    max_size: usize,
) -> Result<Cow<'_, [u8]>, BspError> {
    contents(stored, stored.starts_with(LZMA_ID), lump, max_size)
}

/// What is `stored` for lump `lump` or a part of it, decompressed if it is
/// `packed`. Fails if that is longer than `max_size` bytes.
fn contents(
    stored: &[u8],
    packed: bool,
    lump: usize,
    max_size: usize,
) -> Result<Cow<'_, [u8]>, BspError> {
    let size = if !packed {
        stored.len()
    } else if stored.starts_with(LZMA_ID) {
        u32_at(stored, 4).ok_or(BspError::Lzma { lump })? as usize
    } else {
        return Err(BspError::Lzma { lump });
    };
    if size > max_size {
        return Err(BspError::TooMany { lump });
    }
    if !packed {
        return Ok(Cow::Borrowed(stored));
    }
    decompress(stored)
        .map(Cow::Owned)
        .ok_or(BspError::Lzma { lump })
}

/// Unpacks Source's LZMA wrapper around a lump. The result is never longer than
/// the size it claims.
fn decompress(data: &[u8]) -> Option<Vec<u8>> {
    let actual_size = u32_at(data, 4)?;
    let packed_size = u32_at(data, 8)? as usize;
    let properties = data.get(12..LZMA_HEADER_SIZE)?.try_into().ok()?;
    let stream = data.get(LZMA_HEADER_SIZE..LZMA_HEADER_SIZE.checked_add(packed_size)?)?;

    lzma::decompress(properties, actual_size, stream)
}

/// Splits a lump into records of `size` bytes each. `size` must not be zero.
pub(crate) fn records(
    data: &[u8],
    size: usize,
    lump: usize,
) -> Result<impl Iterator<Item = Record<'_>>, BspError> {
    if !data.len().is_multiple_of(size) {
        return Err(BspError::BadLumpSize { lump });
    }
    Ok(data.chunks_exact(size).map(Record))
}

/// One fixed-size record. The accessors take a byte offset, which must lie
/// within the size that was given to [`records`].
#[derive(Clone, Copy)]
pub(crate) struct Record<'a>(&'a [u8]);

impl Record<'_> {
    fn array<const N: usize>(self, at: usize) -> [u8; N] {
        std::array::from_fn(|i| self.0[at + i])
    }

    pub fn u8(self, at: usize) -> u8 {
        self.0[at]
    }

    pub fn u16(self, at: usize) -> u16 {
        u16::from_le_bytes(self.array(at))
    }

    pub fn i16(self, at: usize) -> i16 {
        i16::from_le_bytes(self.array(at))
    }

    pub fn u32(self, at: usize) -> u32 {
        u32::from_le_bytes(self.array(at))
    }

    pub fn i32(self, at: usize) -> i32 {
        i32::from_le_bytes(self.array(at))
    }

    pub fn f32(self, at: usize) -> f32 {
        f32::from_le_bytes(self.array(at))
    }

    pub fn vec3(self, at: usize) -> Vec3 {
        Vec3::new(self.f32(at), self.f32(at + 4), self.f32(at + 8))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file whose lump 0 holds `lump`.
    fn file_with(lump: &[u8]) -> Vec<u8> {
        let mut file = vec![0; HEADER_SIZE];
        file[..4].copy_from_slice(IDENT);
        file[4] = 20;
        file[8..12].copy_from_slice(&(HEADER_SIZE as u32).to_le_bytes());
        file[12..16].copy_from_slice(&(lump.len() as u32).to_le_bytes());
        file.extend_from_slice(lump);
        file
    }

    fn lzma_lump(actual_size: u32, packed_size: u32, rest: &[u8]) -> Vec<u8> {
        let mut lump = LZMA_ID.to_vec();
        lump.extend_from_slice(&actual_size.to_le_bytes());
        lump.extend_from_slice(&packed_size.to_le_bytes());
        lump.extend_from_slice(rest);
        lump
    }

    /// `text` compressed the way a repacked map stores it, claiming `actual_size`.
    fn packed(text: &[u8], actual_size: u32) -> Vec<u8> {
        let mut out = Vec::new();
        lzma_rs::lzma_compress(&mut &text[..], &mut out).unwrap();
        let mut rest = out[..5].to_vec();
        rest.extend_from_slice(&out[13..]);
        lzma_lump(actual_size, out.len() as u32 - 13, &rest)
    }

    fn read_up_to(max_size: usize, lump: &[u8]) -> Result<Vec<u8>, BspError> {
        let file = file_with(lump);
        let lumps = Lumps::new(&file)?;
        lumps.lump(0, max_size).map(Cow::into_owned)
    }

    fn read(lump: &[u8]) -> Result<Vec<u8>, BspError> {
        read_up_to(usize::MAX, lump)
    }

    #[test]
    fn unpacks_an_lzma_lump() {
        assert_eq!(read(&packed(b"hello hello", 11)).unwrap(), b"hello hello");
    }

    #[test]
    fn rejects_bad_lzma_lumps() {
        for lump in [
            b"LZMA".to_vec(),
            lzma_lump(4, u32::MAX, &[0; 16]),
            packed(b"hello", 500),
        ] {
            assert!(matches!(read(&lump), Err(BspError::Lzma { lump: 0 })));
        }
    }

    /// Nothing is wrong with these but their size.
    #[test]
    fn lumps_longer_than_the_limit_are_refused() {
        for lump in [b"hello hello".to_vec(), packed(b"hello hello", 11)] {
            assert_eq!(read_up_to(11, &lump).unwrap(), b"hello hello");
            let result = read_up_to(10, &lump);
            assert!(matches!(result, Err(BspError::TooMany { lump: 0 })));
        }
    }

    #[test]
    fn records_must_fill_the_lump() {
        assert_eq!(records(&[0; 24], 12, 1).unwrap().count(), 2);
        assert!(matches!(
            records(&[0; 25], 12, 1),
            Err(BspError::BadLumpSize { lump: 1 })
        ));
    }
}
