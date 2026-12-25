//! The file header, the lump directory and the records inside lumps.

use std::borrow::Cow;
use std::io::Read;

use super::BspError;

pub(crate) const LUMP_ENTITIES: usize = 0;
pub(crate) const HEADER_LUMPS: usize = 64;
/// Ident, version, the lump directory and the map revision.
pub(crate) const HEADER_SIZE: usize = 8 + HEADER_LUMPS * LUMP_ENTRY_SIZE + 4;
/// Offset, length, version and uncompressed size.
const LUMP_ENTRY_SIZE: usize = 16;

pub(crate) const IDENT: &[u8; 4] = b"VBSP";
const MIN_VERSION: u32 = 19;
const MAX_VERSION: u32 = 21;

pub(crate) const LZMA_ID: &[u8; 4] = b"LZMA";
/// Id, actual size, compressed size and five property bytes.
const LZMA_HEADER_SIZE: usize = 17;
/// No real lump comes close; a larger claimed size is a corrupt file.
const MAX_LUMP_SIZE: u32 = 256 << 20;

/// A `.bsp` whose header and lump directory have been checked.
pub(crate) struct Lumps<'a> {
    pub version: u32,
    data: [&'a [u8]; HEADER_LUMPS],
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

        let mut data: [&[u8]; HEADER_LUMPS] = [&[]; HEADER_LUMPS];
        for (lump, slot) in data.iter_mut().enumerate() {
            let entry = 8 + lump * LUMP_ENTRY_SIZE;
            *slot = slice_of(bytes, entry).ok_or(BspError::Truncated { lump })?;
        }
        Ok(Lumps { version, data })
    }

    /// The contents of lump `lump`, decompressed if it was stored with LZMA.
    pub fn lump(&self, lump: usize) -> Result<Cow<'a, [u8]>, BspError> {
        let data = *self.data.get(lump).ok_or(BspError::BadIndex { lump })?;
        if !data.starts_with(LZMA_ID) {
            return Ok(Cow::Borrowed(data));
        }
        decompress(data)
            .map(Cow::Owned)
            .ok_or(BspError::Lzma { lump })
    }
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

/// Unpacks Source's LZMA wrapper around a lump.
fn decompress(data: &[u8]) -> Option<Vec<u8>> {
    let actual_size = u32_at(data, 4)?;
    if actual_size > MAX_LUMP_SIZE {
        return None;
    }
    let packed_size = u32_at(data, 8)? as usize;
    let properties = data.get(12..LZMA_HEADER_SIZE)?;
    let stream = data.get(LZMA_HEADER_SIZE..LZMA_HEADER_SIZE.checked_add(packed_size)?)?;

    // The classic .lzma header: the properties and a 64-bit unpacked size.
    let mut header = [0; 13];
    header[..5].copy_from_slice(properties);
    header[5..].copy_from_slice(&u64::from(actual_size).to_le_bytes());

    let mut out = Vec::new();
    lzma_rs::lzma_decompress(&mut header.as_slice().chain(stream), &mut out).ok()?;
    (out.len() == actual_size as usize).then_some(out)
}

/// The little-endian `u32` at `offset`, if `data` is long enough.
pub(crate) fn u32_at(data: &[u8], offset: usize) -> Option<u32> {
    let bytes = data.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_le_bytes(bytes.try_into().ok()?))
}

/// Splits a lump into records of `size` bytes each. `size` must not be zero.
// Only tests call this until the geometry lumps are read.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn records(
    data: &[u8],
    size: usize,
    lump: usize,
) -> Result<std::slice::ChunksExact<'_, u8>, BspError> {
    if !data.len().is_multiple_of(size) {
        return Err(BspError::BadLumpSize { lump });
    }
    Ok(data.chunks_exact(size))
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

    fn read(lump: &[u8]) -> Result<Vec<u8>, BspError> {
        let file = file_with(lump);
        let lumps = Lumps::new(&file)?;
        lumps.lump(0).map(Cow::into_owned)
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
            lzma_lump(MAX_LUMP_SIZE + 1, 11, &[0; 16]),
            packed(b"hello", 500),
        ] {
            assert!(matches!(read(&lump), Err(BspError::Lzma { lump: 0 })));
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
