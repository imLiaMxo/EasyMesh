//! Builds a navigation mesh by exploring a map, as `nav_generate` does.

pub mod area;
pub mod build;
pub mod node;
pub mod options;
pub mod sample;
pub mod seed;

use glam::{vec3, Vec3};

pub use area::{Area, AreaStore};
pub use build::build_areas;
pub use node::{snap_to_grid, Node, NodeId, NodeStore};
pub use options::{GenOptions, HullOptions};
pub use sample::Sampler;
pub use seed::{find_seeds, Seed, SeedChoice};

/// The distance between neighbouring samples, along X and Y.
pub const GENERATION_STEP_SIZE: f32 = 25.0;

/// Half the width of the thin box that traces for ground and obstacles.
const NAV_TRACE_HALF_WIDTH: f32 = 0.45;

pub(crate) fn nav_trace_mins() -> Vec3 {
    vec3(-NAV_TRACE_HALF_WIDTH, -NAV_TRACE_HALF_WIDTH, 0.0)
}

pub(crate) fn nav_trace_maxs(opts: &GenOptions) -> Vec3 {
    vec3(
        NAV_TRACE_HALF_WIDTH,
        NAV_TRACE_HALF_WIDTH,
        opts.hull.crouch_height,
    )
}

#[cfg(test)]
mod test_support {
    use crate::bsp::{Bsp, MapBuilder};
    use crate::collision::{SolidOptions, World};

    pub fn load(map: MapBuilder) -> (Bsp, World) {
        let bsp = Bsp::parse(&map.build()).expect("built map parses");
        let world = World::from_bsp(&bsp, &SolidOptions::default());
        (bsp, world)
    }
}
