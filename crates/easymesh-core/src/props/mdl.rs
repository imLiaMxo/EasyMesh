//! The header of a `.mdl` file, which has the boxes around a model.

use glam::Vec3;

use super::PropError;
use crate::bytes::{u32_at, vec3_at};

const ID: &[u8; 4] = b"IDST";

/// The versions that the engine branches Garry's Mod plays content from use.
const MIN_VERSION: i32 = 44;
const MAX_VERSION: i32 = 49;

// Offsets of the fields that are read.
const VERSION: usize = 4;
const CHECKSUM: usize = 8;
// Then come the name, the length of the file, and the positions of the eyes and
// of the light sample.
const HULL_MIN: usize = 104;
const HULL_MAX: usize = 116;
const VIEW_MIN: usize = 128;
const VIEW_MAX: usize = 140;
const FLAGS: usize = 152;

/// What the start of a `.mdl` file says about a model.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelHeader {
    pub version: i32,
    /// The model's `.phy` file has the same number if the two belong together.
    pub checksum: i32,
    /// The box that the model collides with if it has no shape of its own.
    pub hull_min: Vec3,
    pub hull_max: Vec3,
    /// The box that the model is drawn within. Often left at zero.
    pub view_min: Vec3,
    pub view_max: Vec3,
    pub flags: i32,
}

/// Reads the header of a `.mdl` file. The bounds are always finite, but the
/// file may give them the wrong way around.
pub fn read_model_header(bytes: &[u8]) -> Result<ModelHeader, PropError> {
    let id = bytes.get(..ID.len()).ok_or(PropError::Truncated)?;
    if id != ID {
        return Err(PropError::NotAModel);
    }
    let int = |at| u32_at(bytes, at).map(|value| value as i32);
    let version = int(VERSION).ok_or(PropError::Truncated)?;
    if !(MIN_VERSION..=MAX_VERSION).contains(&version) {
        return Err(PropError::UnsupportedModelVersion(version));
    }

    let vec3 = |at| vec3_at(bytes, at).ok_or(PropError::Truncated);
    let header = ModelHeader {
        version,
        checksum: int(CHECKSUM).ok_or(PropError::Truncated)?,
        hull_min: vec3(HULL_MIN)?,
        hull_max: vec3(HULL_MAX)?,
        view_min: vec3(VIEW_MIN)?,
        view_max: vec3(VIEW_MAX)?,
        flags: int(FLAGS).ok_or(PropError::Truncated)?,
    };
    let bounds = [
        header.hull_min,
        header.hull_max,
        header.view_min,
        header.view_max,
    ];
    if !bounds.iter().all(|corner| corner.is_finite()) {
        return Err(PropError::BadBounds);
    }
    Ok(header)
}

/// Writes the header of a version 48 model up to the last field that is read,
/// with a view box one unit larger than the hull on every side.
#[cfg(any(test, feature = "test-support"))]
pub fn write_mdl(hull_min: Vec3, hull_max: Vec3, checksum: i32) -> Vec<u8> {
    let mut bytes = b"IDST".to_vec();
    bytes.extend(48_i32.to_le_bytes());
    bytes.extend(checksum.to_le_bytes());
    let mut name = b"props/test.mdl".to_vec();
    name.resize(64, 0);
    bytes.extend(name);
    // The length of the file: everything before it, itself, and what follows.
    bytes.extend((76_i32 + 4 + 6 * 12 + 4).to_le_bytes());
    for vector in [
        Vec3::new(1.0, 2.0, 3.0), // Eyes.
        Vec3::new(4.0, 5.0, 6.0), // Light sample.
        hull_min,
        hull_max,
        hull_min - Vec3::ONE,
        hull_max + Vec3::ONE,
    ] {
        for axis in vector.to_array() {
            bytes.extend(axis.to_le_bytes());
        }
    }
    bytes.extend(0x10_i32.to_le_bytes()); // Made as a static prop.
    bytes
}

#[cfg(test)]
mod tests {
    use glam::vec3;

    use super::*;

    const MIN: Vec3 = vec3(-16.0, -12.5, 0.25);
    const MAX: Vec3 = vec3(17.0, 13.0, 72.0);

    fn sample() -> Vec<u8> {
        write_mdl(MIN, MAX, -559_038_737)
    }

    fn with(at: usize, value: [u8; 4]) -> Vec<u8> {
        let mut bytes = sample();
        bytes[at..at + 4].copy_from_slice(&value);
        bytes
    }

    #[test]
    fn model_header_reads_back() {
        let mut bytes = sample();
        let expected = ModelHeader {
            version: 48,
            checksum: -559_038_737,
            hull_min: MIN,
            hull_max: MAX,
            view_min: MIN - Vec3::ONE,
            view_max: MAX + Vec3::ONE,
            flags: 0x10,
        };
        assert_eq!(read_model_header(&bytes), Ok(expected.clone()));
        // The rest of the model follows.
        bytes.extend([0xee; 300]);
        assert_eq!(read_model_header(&bytes), Ok(expected));
    }

    #[test]
    fn wrong_id_or_version_is_refused() {
        for id in [*b"IDSQ", *b"idst", [0; 4]] {
            assert_eq!(read_model_header(&with(0, id)), Err(PropError::NotAModel));
        }
        for version in [i32::MIN, -48, 0, 37, 43, 50, i32::MAX] {
            assert_eq!(
                read_model_header(&with(4, version.to_le_bytes())),
                Err(PropError::UnsupportedModelVersion(version))
            );
        }
        for version in 44_i32..=49 {
            let header = read_model_header(&with(4, version.to_le_bytes())).unwrap();
            assert_eq!(header.version, version);
        }
    }

    #[test]
    fn bounds_that_are_not_finite_are_refused() {
        // The six numbers of the hull and the six of the view box.
        for at in (104..152).step_by(4) {
            for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
                assert_eq!(
                    read_model_header(&with(at, value.to_le_bytes())),
                    Err(PropError::BadBounds)
                );
            }
        }
    }

    #[test]
    fn every_truncation_of_a_model_is_truncated() {
        let bytes = sample();
        for n in 0..bytes.len() {
            let result = read_model_header(&bytes[..n]);
            assert_eq!(result, Err(PropError::Truncated), "length {n}");
        }
    }

    #[test]
    fn damaged_models_never_panic() {
        let good = sample();
        for i in 0..good.len() {
            for flip in [0x01, 0x80, 0xff] {
                let mut bad = good.clone();
                bad[i] ^= flip;
                let _ = read_model_header(&bad);
            }
        }
    }
}
