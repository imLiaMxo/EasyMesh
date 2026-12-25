//! Builds a navigation mesh by exploring a map, as `nav_generate` does.

pub mod area;
pub mod build;
pub mod connect;
pub mod fixup;
pub mod ladder;
pub mod node;
pub mod obstacle;
pub mod options;
pub mod refine;
pub mod sample;
pub mod seed;

use glam::{vec3, Vec3};

pub use area::{Area, AreaStore};
pub use build::build_areas;
pub use connect::{
    connect_generated_areas, mark_jump_areas, mark_player_clip_areas, merge_generated_areas,
};
pub use fixup::{fix_up_generated_areas, post_process_cliff_areas};
pub use ladder::{build_ladders, connect_ladders, ladder_ends};
pub use node::{snap_to_grid, Node, NodeId, NodeStore};
pub use obstacle::handle_obstacle_top_areas;
pub use options::{GenOptions, HullOptions};
pub use refine::{
    mark_stair_areas, split_areas_under_overhangs, square_up_areas, stitch_and_remove_jump_areas,
};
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
mod test_support;
