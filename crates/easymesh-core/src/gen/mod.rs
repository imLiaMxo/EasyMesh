//! Builds a navigation mesh by exploring a map, as `nav_generate` does.

pub mod area;
pub mod build;
pub mod connect;
pub mod node;
pub mod options;
pub mod sample;
pub mod seed;

use glam::{vec3, Vec3};

pub use area::{Area, AreaStore};
pub use build::build_areas;
pub use connect::{
    connect_generated_areas, mark_jump_areas, mark_player_clip_areas, merge_generated_areas,
};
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
    use super::AreaStore;
    use crate::bsp::{Bsp, MapBuilder};
    use crate::collision::{SolidOptions, World};
    use crate::nav::Dir;

    pub fn load(map: MapBuilder) -> (Bsp, World) {
        let bsp = Bsp::parse(&map.build()).expect("built map parses");
        let world = World::from_bsp(&bsp, &SolidOptions::default());
        (bsp, world)
    }

    /// `incoming` holds exactly the links that are not returned.
    pub fn assert_links_consistent(s: &AreaStore) {
        let ids = s.ids();
        for &a in &ids {
            for d in Dir::ALL {
                let (out, back) = (d as usize, d.opposite() as usize);
                for list in [&s.get(a).connect[out], &s.get(a).incoming[out]] {
                    let mut unique = list.clone();
                    unique.sort_unstable();
                    unique.dedup();
                    assert_eq!(unique.len(), list.len(), "repeats in {list:?}");
                    assert!(list.iter().all(|id| *id != a && ids.contains(id)));
                }
                for &b in &ids {
                    let one_way =
                        s.get(a).connect[out].contains(&b) && !s.get(b).connect[back].contains(&a);
                    let listed = s.get(b).incoming[back].contains(&a);
                    assert_eq!(one_way, listed, "{a} -> {b} {d:?}");
                }
            }
        }
    }
}
