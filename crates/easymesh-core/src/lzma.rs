//! LZMA streams as Source stores them, in lumps and in packed files.

use std::io::Read;

/// The bytes that hold a stream's coding parameters and dictionary size.
pub(crate) const PROPERTIES_SIZE: usize = 5;

/// Unpacks a bare LZMA `stream`. `None` if it is damaged or does not unpack to
/// exactly `size` bytes. Memory use is limited by `size`, so callers that read
/// it from a file must check it first.
pub(crate) fn decompress(
    properties: &[u8; PROPERTIES_SIZE],
    size: u32,
    stream: &[u8],
) -> Option<Vec<u8>> {
    // The classic .lzma header: the properties and a 64-bit unpacked size.
    let mut header = [0; PROPERTIES_SIZE + 8];
    header[..PROPERTIES_SIZE].copy_from_slice(properties);
    header[PROPERTIES_SIZE..].copy_from_slice(&u64::from(size).to_le_bytes());

    let mut out = Vec::new();
    lzma_rs::lzma_decompress(&mut header.as_slice().chain(stream), &mut out).ok()?;
    (out.len() == size as usize).then_some(out)
}
