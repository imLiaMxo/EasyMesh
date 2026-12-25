//! Little-endian reads from bytes that may be too short.

/// The little-endian `u16` at `offset`, if `data` is long enough.
pub(crate) fn u16_at(data: &[u8], offset: usize) -> Option<u16> {
    let field = data.get(offset..)?.first_chunk()?;
    Some(u16::from_le_bytes(*field))
}

/// The little-endian `u32` at `offset`, if `data` is long enough.
pub(crate) fn u32_at(data: &[u8], offset: usize) -> Option<u32> {
    let field = data.get(offset..)?.first_chunk()?;
    Some(u32::from_le_bytes(*field))
}
