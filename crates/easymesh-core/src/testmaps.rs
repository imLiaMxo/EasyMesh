//! Small maps that tests share. Each gives a `MapBuilder`, so tests can add to
//! it.

use std::fs;
use std::io::{self, ErrorKind, Write};
use std::path::Path;

use glam::{vec3, Vec3};

use crate::bsp::MapBuilder;
use crate::collision::{CONTENTS_LADDER, CONTENTS_SOLID};
use crate::props::ConvexPiece;

/// The 64-bit FNV-1a hash, by which tests pin the files that are written.
pub fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// `dm_lockdown.bsp` from Valve's SDK repository, which is not part of this
/// one. `None`, with a note, if `scripts/fetch-reference.sh` has not been run.
///
/// # Panics
///
/// If the file is there but cannot be read, or if it is missing although the
/// environment variable `EASYMESH_REQUIRE_REAL_MAP` is set, as it is in CI.
pub fn real_map() -> Option<Vec<u8>> {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("this crate is two levels below the workspace root");
    let is_required = std::env::var_os("EASYMESH_REQUIRE_REAL_MAP").is_some();
    read_reference(
        &workspace.join(".reference/maps/dm_lockdown.bsp"),
        is_required,
    )
}

fn read_reference(path: &Path, is_required: bool) -> Option<Vec<u8>> {
    match fs::read(path) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == ErrorKind::NotFound => {
            assert!(
                !is_required,
                "{} is missing but EASYMESH_REQUIRE_REAL_MAP is set: run \
                 scripts/fetch-reference.sh",
                path.display()
            );
            // Unlike `eprintln`, this shows even if the test passes.
            let _ = writeln!(io::stderr(), "skipped: run scripts/fetch-reference.sh");
            None
        }
        Err(error) => panic!("{}: {error}", path.display()),
    }
}

/// A floor at z = 0 with walls 256 high, their inner faces at x and y = -200
/// and 200. It has no ceiling and no entities.
pub fn empty_room() -> MapBuilder {
    MapBuilder::new()
        .solid_box(vec3(-216.0, -216.0, -16.0), vec3(216.0, 216.0, 0.0))
        .solid_box(vec3(-216.0, -216.0, 0.0), vec3(-200.0, 216.0, 256.0))
        .solid_box(vec3(200.0, -216.0, 0.0), vec3(216.0, 216.0, 256.0))
        .solid_box(vec3(-200.0, -216.0, 0.0), vec3(200.0, -200.0, 256.0))
        .solid_box(vec3(-200.0, 200.0, 0.0), vec3(200.0, 216.0, 256.0))
}

/// `empty_room` with an `info_player_start` at (-100, 0, 1).
///
/// That is open floor in the maps below too, which add things over x >= 0 or
/// y >= 25.
pub fn flat_room() -> MapBuilder {
    empty_room().entity(&[("classname", "info_player_start"), ("origin", "-100 0 1")])
}

/// `flat_room` with a platform over x >= 0 whose top is at z = `step`.
pub fn two_levels(step: f32) -> MapBuilder {
    flat_room().solid_box(vec3(0.0, -200.0, 0.0), vec3(200.0, 200.0, step))
}

/// `flat_room` with a ramp over y >= 25 that rises toward +Y from the floor.
/// `normal_z` is the upward part of its surface normal.
pub fn ramp_room(normal_z: f32) -> MapBuilder {
    let slope = vec3(0.0, -(1.0 - normal_z * normal_z).sqrt(), normal_z);
    let sides = [
        (slope, slope.y * 25.0),
        (Vec3::NEG_Z, 0.0),
        (Vec3::Y, 200.0),
        (Vec3::X, 200.0),
        (Vec3::NEG_X, 200.0),
    ];
    flat_room().brush(&sides, CONTENTS_SOLID)
}

/// `flat_room` with a slab, 16 thick, over x >= 0 whose underside is at
/// z = `height`.
pub fn low_ceiling(height: f32) -> MapBuilder {
    flat_room().solid_box(vec3(0.0, -200.0, height), vec3(200.0, 200.0, height + 16.0))
}

/// `flat_room` with `steps` brush steps that rise toward +Y, `rise` each. The
/// first riser is at y = 25 and each step is `run` deep and spans x from -200
/// to 200. From y = 25 + `steps` * `run` to the wall at y = 200 is a landing at
/// the height of the last step.
///
/// # Panics
///
/// If `steps` * `run` is 175 or more, as that leaves no room for the landing.
pub fn staircase(steps: u32, rise: f32, run: f32) -> MapBuilder {
    let start_of = |step: u32| 25.0 + step as f32 * run;
    assert!(start_of(steps) < 200.0, "no room for the landing");
    (0..steps).fold(flat_room(), |map, step| {
        let south = if step + 1 == steps {
            200.0
        } else {
            start_of(step + 1)
        };
        let top = (step + 1) as f32 * rise;
        map.solid_box(vec3(-200.0, start_of(step), 0.0), vec3(200.0, south, top))
    })
}

/// `flat_room` with a wall `thickness` thick, centred on x = 0, from the floor
/// up to z = `height`. It spans y from -200 to 200, from wall to wall.
///
/// The sampler stands at x = 0 too, so this is not something between two
/// samples: it is stood on, or it cannot be crossed.
pub fn fence(height: f32, thickness: f32) -> MapBuilder {
    let half = thickness / 2.0;
    flat_room().solid_box(vec3(-half, -200.0, 0.0), vec3(half, 200.0, height))
}

/// `flat_room` with a platform over x >= 100 whose top is at z = `height`.
pub fn platform_room(height: f32) -> MapBuilder {
    flat_room().solid_box(vec3(100.0, -200.0, 0.0), vec3(200.0, 200.0, height))
}

/// `platform_room` with a ladder brush on the west face of the platform, from
/// the floor to its top. The brush spans x from 96 to 100 and y from -16 to 16,
/// and is not solid.
pub fn ladder_room(height: f32) -> MapBuilder {
    let (mins, maxs) = (vec3(96.0, -16.0, 0.0), vec3(100.0, 16.0, height));
    platform_room(height).box_with(mins, maxs, CONTENTS_LADDER, 0)
}

/// A box as a convex piece of a model's collision shape.
pub fn box_piece(min: Vec3, max: Vec3) -> ConvexPiece {
    let corner = |i: u16| {
        let axis = |bit: u16, a: f32, b: f32| if i & bit == 0 { a } else { b };
        vec3(
            axis(1, min.x, max.x),
            axis(2, min.y, max.y),
            axis(4, min.z, max.z),
        )
    };
    ConvexPiece {
        points: (0..8).map(corner).collect(),
        triangles: vec![
            [0, 2, 1],
            [1, 2, 3],
            [4, 5, 6],
            [5, 7, 6],
            [0, 1, 4],
            [1, 5, 4],
            [2, 6, 3],
            [3, 6, 7],
            [0, 4, 2],
            [2, 4, 6],
            [1, 3, 5],
            [3, 7, 5],
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_reference_is_skipped_unless_it_is_required() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing.bsp");
        assert_eq!(read_reference(&missing, false), None);
        let required = std::panic::catch_unwind(|| read_reference(&missing, true));
        let message = *required.unwrap_err().downcast::<String>().unwrap();
        assert!(message.contains("fetch-reference.sh"), "{message}");

        fs::write(&missing, b"map").unwrap();
        assert_eq!(read_reference(&missing, true).unwrap(), b"map");
    }
}
