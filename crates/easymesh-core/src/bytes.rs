//! Little-endian reads from bytes that may be too short.

use glam::Vec3;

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

/// The three little-endian `f32`s at `offset`, if `data` is long enough. They
/// may be anything, including not finite.
pub(crate) fn vec3_at(data: &[u8], offset: usize) -> Option<Vec3> {
    let field: &[u8; 12] = data.get(offset..)?.first_chunk()?;
    let axis = |i: usize| Some(f32::from_bits(u32_at(field, i * 4)?));
    Some(Vec3::new(axis(0)?, axis(1)?, axis(2)?))
}
