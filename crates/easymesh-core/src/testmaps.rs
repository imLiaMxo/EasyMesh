//! Small maps that tests share. Each gives a `MapBuilder`, so tests can add to
//! it.

use glam::{vec3, Vec3};

use crate::bsp::MapBuilder;
use crate::collision::CONTENTS_SOLID;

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
/// That is open floor in the maps below that add something over x >= 0. In
/// `ramp_room` it is the foot of the ramp, a fraction of a unit up.
pub fn flat_room() -> MapBuilder {
    empty_room().entity(&[("classname", "info_player_start"), ("origin", "-100 0 1")])
}

/// `flat_room` with a platform over x >= 0 whose top is at z = `step`.
pub fn two_levels(step: f32) -> MapBuilder {
    flat_room().solid_box(vec3(0.0, -200.0, 0.0), vec3(200.0, 200.0, step))
}

/// `flat_room` with a ramp over y >= 0 that rises toward +Y from the floor.
/// `normal_z` is the upward part of its surface normal.
pub fn ramp_room(normal_z: f32) -> MapBuilder {
    let slope = vec3(0.0, -(1.0 - normal_z * normal_z).sqrt(), normal_z);
    let sides = [
        (slope, 0.0),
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
