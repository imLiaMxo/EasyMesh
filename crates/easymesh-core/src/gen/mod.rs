//! Builds a navigation mesh by exploring a map, as `nav_generate` does.

mod analysis;
pub mod area;
pub mod build;
mod cleanup;
pub mod connect;
pub mod fixup;
pub mod ladder;
pub mod node;
pub mod obstacle;
pub mod options;
pub mod refine;
pub mod sample;
pub mod seed;
mod seed_all;

use glam::{vec3, Vec3};

use crate::bsp::{Bsp, Entity, VisData};
use crate::collision::World;
use crate::nav::{NavError, NavLadder, NavMesh};

use analysis::analyze;
use cleanup::clean_tiny_areas;
use seed_all::seed_all_walkable;

pub use area::{Area, AreaStore};
pub use build::build_areas;
pub use connect::{
    connect_generated_areas, mark_jump_areas, mark_player_clip_areas, merge_generated_areas,
};
pub use fixup::{fix_up_generated_areas, post_process_cliff_areas};
pub use ladder::{build_ladders, connect_ladders, ladder_ends};
pub use node::{snap_to_grid, Node, NodeId, NodeStore};
pub use obstacle::handle_obstacle_top_areas;
pub use options::{AnalysisOptions, GenOptions, HullOptions};
pub use refine::{
    mark_stair_areas, split_areas_under_overhangs, square_up_areas, stitch_and_remove_jump_areas,
};
pub use sample::Sampler;
pub use seed::{find_seeds, Seed, SeedChoice};

/// The distance between neighbouring samples, along X and Y.
pub const GENERATION_STEP_SIZE: f32 = 25.0;

/// Half the width of the thin box that traces for ground and obstacles.
const NAV_TRACE_HALF_WIDTH: f32 = 0.45;

/// The engine's maps end this far from the origin, along each axis.
const MAX_COORD: f32 = 16384.0;

/// The height of a crouching player in Half-Life 2, which GMod's players share.
/// Some searches for ground go by this and not by the crouch height that
/// generation uses elsewhere.
const DUCK_HEIGHT: f32 = 36.0;

fn is_in_map(pos: Vec3) -> bool {
    pos.abs().cmple(Vec3::splat(MAX_COORD)).all()
}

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

/// What generation is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Exploring the map. `Progress::current` is the number of nodes so far.
    Sampling,
    /// Making areas out of the nodes. `Progress::current` is the number of
    /// passes that are done.
    CreatingAreas,
    /// Working out what the areas are good for, if [`GenOptions::analysis`] asks
    /// for any of it. `Progress::current` is the number of areas that are done,
    /// counted anew for each kind of analysis and added up.
    Analyzing,
    /// Checking the result.
    Finishing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    pub phase: Phase,
    pub current: u64,
    /// `None` if it cannot be known in advance.
    pub total: Option<u64>,
}

/// Follows generation and can stop it.
pub trait GenControl {
    fn progress(&mut self, _p: Progress) {}

    /// Asked after every call of `progress`, and now and then during the area
    /// passes that can take long.
    fn cancelled(&self) -> bool {
        false
    }
}

/// Never cancels, and ignores progress.
pub struct NoControl;

impl GenControl for NoControl {}

#[derive(Debug, thiserror::Error)]
pub enum GenError {
    /// See [`GenOptions::validate`].
    #[error("invalid options: {0}")]
    InvalidOptions(String),
    /// None of the spawns that generation looks for is in the map.
    #[error("the map has no spawn point to start from")]
    NoSpawn,
    /// `class` is that of the first spawn that was tried.
    #[error("no walkable ground was found under the map's spawn points (first tried: {class})")]
    SpawnWithoutGround { class: String },
    /// There is walkable ground to start from, but not enough for an area.
    #[error("nothing walkable was found from the map's spawn point")]
    NoAreas,
    /// Going on could use up all memory. No playable map comes close.
    #[error("the map produces more than {MAX_NODES} sample points")]
    TooLarge,
    /// The lists of what can be seen from where would use up all memory.
    #[error(
        "the visibility data of this map would take more than {MAX_VISIBILITY_MB} MB: use a \
         smaller view distance, or leave visibility out"
    )]
    TooMuchVisibility,
    #[error("cancelled")]
    Cancelled,
    /// The mesh would not be safe to load, which is a mistake in EasyMesh.
    #[error(transparent)]
    Invalid(#[from] NavError),
}

/// A pass gave up because it was asked to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stopped;

impl From<Stopped> for GenError {
    fn from(_: Stopped) -> GenError {
        GenError::Cancelled
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stats {
    pub nodes: usize,
    pub areas: usize,
    /// Links from one area to another; a link both ways counts twice.
    pub connections: usize,
    pub ladders: usize,
    /// How many areas [`GenOptions::clean_tiny_areas`] removed.
    pub removed_areas: usize,
    pub hiding_spots: usize,
    /// What use the map's own data was for visibility. `None` if visibility was
    /// not computed.
    pub vis_data: Option<VisData>,
    /// The class of the spawn that exploring started from. Empty if it could only
    /// start from other ground, by [`GenOptions::seed_all_walkable`].
    pub seed_class: String,
    /// The class is not `info_player_start`.
    pub seed_fallback: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GenOutput {
    pub mesh: NavMesh,
    pub stats: Stats,
}

/// The most nodes that are sampled.
const MAX_NODES: usize = 20_000_000;

/// The most memory that lists of visible areas take, in millions of bytes.
const MAX_VISIBILITY_MB: usize = 512;

/// How many sampling steps are taken between reports.
const STEPS_PER_REPORT: u32 = 1024;

/// A mesh in the making.
struct Draft {
    nodes: NodeStore,
    areas: AreaStore,
    ladders: Vec<NavLadder>,
}

/// A step from the nodes to the finished areas.
enum Pass {
    Quick(fn(&mut Draft, &World, &GenOptions)),
    /// Can take seconds on a large map, so it asks whether to stop.
    Slow(SlowPass),
}

type SlowPass =
    fn(&mut Draft, &World, &GenOptions, &mut dyn FnMut() -> bool) -> Result<(), Stopped>;

impl Pass {
    fn run(
        &self,
        draft: &mut Draft,
        world: &World,
        opts: &GenOptions,
        stop: &mut dyn FnMut() -> bool,
    ) -> Result<(), Stopped> {
        match self {
            Pass::Quick(pass) => pass(draft, world, opts),
            Pass::Slow(pass) => pass(draft, world, opts, stop)?,
        }
        Ok(())
    }
}

/// What turns nodes into the finished areas, in the engine's order.
///
/// `post_process_cliff_areas` is not here: the engine runs it only when asked
/// to by a console command of its own.
const PASSES: [Pass; 12] = [
    Pass::Slow(|d, world, opts, stop| build_areas(&mut d.nodes, &mut d.areas, world, opts, stop)),
    Pass::Quick(|d, world, opts| connect_generated_areas(&d.nodes, &mut d.areas, world, opts)),
    Pass::Quick(|d, world, opts| mark_player_clip_areas(&mut d.areas, world, opts)),
    Pass::Quick(|d, world, opts| mark_jump_areas(&mut d.areas, world, opts)),
    Pass::Slow(|d, _, opts, stop| merge_generated_areas(&mut d.nodes, &mut d.areas, opts, stop)),
    Pass::Slow(|d, _, opts, stop| {
        split_areas_under_overhangs(&mut d.nodes, &mut d.areas, opts, stop)
    }),
    Pass::Quick(|d, _, _| square_up_areas(&mut d.nodes, &mut d.areas)),
    Pass::Quick(|d, world, opts| mark_stair_areas(&mut d.areas, world, opts)),
    Pass::Quick(|d, world, opts| stitch_and_remove_jump_areas(&mut d.areas, world, opts)),
    Pass::Slow(|d, world, opts, stop| {
        handle_obstacle_top_areas(&d.nodes, &mut d.areas, world, opts, stop)
    }),
    Pass::Quick(|d, world, opts| fix_up_generated_areas(&d.nodes, &mut d.areas, world, opts)),
    Pass::Quick(|d, world, opts| connect_ladders(&mut d.ladders, &mut d.areas, world, opts)),
];

/// How many of `PASSES` run until the areas are merged.
#[cfg(test)]
const MERGED: usize = 5;

impl Draft {
    /// Finds the ladders and explores the map from `seeds`. `entities` are
    /// those that `world` was made from. Fails if there are more than `max_nodes`
    /// nodes to find, which is noticed when the next report is due.
    fn sample(
        world: &World,
        entities: &[Entity],
        opts: &GenOptions,
        seeds: Vec<Seed>,
        max_nodes: usize,
        ctl: &mut dyn GenControl,
    ) -> Result<Draft, GenError> {
        let ladders = build_ladders(world, entities, opts);
        let mut sampler = Sampler::new(world, opts, seeds, ladder_ends(&ladders));
        let mut report = |nodes: usize| {
            if nodes > max_nodes {
                return Err(GenError::TooLarge);
            }
            checkpoint(ctl, Phase::Sampling, nodes, None)
        };
        report(0)?;
        while (0..STEPS_PER_REPORT).all(|_| sampler.step()) {
            report(sampler.nodes().len())?;
        }
        let nodes = sampler.into_nodes();
        report(nodes.len())?;
        Ok(Draft {
            nodes,
            areas: AreaStore::default(),
            ladders,
        })
    }
}

/// Reports progress, then stops if that is wanted.
fn checkpoint(
    ctl: &mut dyn GenControl,
    phase: Phase,
    current: usize,
    total: Option<usize>,
) -> Result<(), GenError> {
    ctl.progress(Progress {
        phase,
        current: current as u64,
        total: total.map(|total| total as u64),
    });
    if ctl.cancelled() {
        return Err(GenError::Cancelled);
    }
    Ok(())
}

/// Generates the mesh of a map. `world` must have been made from `bsp`.
///
/// Fails with [`GenError::NoSpawn`], [`GenError::SpawnWithoutGround`] or
/// [`GenError::NoAreas`] rather than give a mesh without areas.
pub fn generate(
    bsp: &Bsp,
    world: &World,
    opts: &GenOptions,
    ctl: &mut dyn GenControl,
) -> Result<GenOutput, GenError> {
    generate_within(MAX_NODES, bsp, world, opts, ctl)
}

/// `generate` with another limit on the number of nodes.
fn generate_within(
    max_nodes: usize,
    bsp: &Bsp,
    world: &World,
    opts: &GenOptions,
    ctl: &mut dyn GenControl,
) -> Result<GenOutput, GenError> {
    opts.validate().map_err(GenError::InvalidOptions)?;
    let mut choice = find_seeds(world, &bsp.entities, opts);
    let mut problem = choice.problem(opts);
    if opts.seed_all_walkable {
        let mut stop = || ctl.cancelled();
        let more = seed_all_walkable(bsp, world, opts, &choice.seeds, &mut stop)?;
        if !more.is_empty() && problem.take().is_some() {
            (choice.class, choice.fallback) = (String::new(), false);
        }
        choice.seeds.extend(more);
    }
    if choice.seeds.is_empty() {
        return Err(problem.unwrap_or(GenError::NoAreas));
    }
    let mut draft = Draft::sample(world, &bsp.entities, opts, choice.seeds, max_nodes, ctl)?;
    for (done, pass) in PASSES.iter().enumerate() {
        checkpoint(ctl, Phase::CreatingAreas, done, Some(PASSES.len()))?;
        pass.run(&mut draft, world, opts, &mut || ctl.cancelled())?;
    }

    let mut mesh = NavMesh {
        bsp_size: bsp.file_size,
        analyzed: false,
        places: Vec::new(),
        areas: draft.areas.into_nav_areas(),
        ladders: draft.ladders,
    };
    // Only now, since ladders may have led somewhere even if the spawn did not.
    if mesh.areas.is_empty() {
        return Err(problem.unwrap_or(GenError::NoAreas));
    }
    let removed_areas = if opts.clean_tiny_areas {
        clean_tiny_areas(&mut mesh)
    } else {
        0
    };
    let vis_data = if opts.analysis.any() {
        analyze(&mut mesh, world, bsp, opts, ctl)?
    } else {
        None
    };
    checkpoint(ctl, Phase::Finishing, 0, None)?;
    mesh.validate()?;
    let links = mesh.areas.iter().flat_map(|area| &area.connections);
    let stats = Stats {
        nodes: draft.nodes.len(),
        areas: mesh.areas.len(),
        connections: links.map(Vec::len).sum(),
        ladders: mesh.ladders.len(),
        removed_areas,
        hiding_spots: mesh.areas.iter().map(|area| area.hiding_spots.len()).sum(),
        vis_data,
        seed_class: choice.class,
        seed_fallback: choice.fallback,
    };
    Ok(GenOutput { mesh, stats })
}

#[cfg(test)]
mod test_support;

#[cfg(test)]
mod tests {
    use super::test_support::load;
    use super::*;
    use crate::bsp::MapBuilder;
    use crate::testmaps::flat_room;

    #[test]
    fn sampling_stops_at_the_node_limit() {
        let (bsp, world) = load(flat_room());
        let run = |max_nodes| {
            let opts = GenOptions::default();
            generate_within(max_nodes, &bsp, &world, &opts, &mut NoControl)
        };
        assert_eq!(run(225).unwrap().stats.nodes, 225);
        assert!(matches!(run(224), Err(GenError::TooLarge)));
        assert_eq!(
            GenError::TooLarge.to_string(),
            "the map produces more than 20000000 sample points"
        );
    }

    /// Not after all of the map has been explored.
    #[test]
    fn a_map_that_is_too_large_is_given_up_early() {
        struct Last(u64);
        impl GenControl for Last {
            fn progress(&mut self, p: Progress) {
                self.0 = p.current;
            }
        }
        // 14,400 nodes.
        let floor = vec3(1500.0, 1500.0, 0.0);
        let map = MapBuilder::new()
            .solid_box(-floor - Vec3::Z, floor)
            .entity(&[("classname", "info_player_start"), ("origin", "0 0 1")]);
        let (bsp, world) = load(map);
        let mut last = Last(0);
        let result = generate_within(2000, &bsp, &world, &GenOptions::default(), &mut last);
        assert!(matches!(result, Err(GenError::TooLarge)));
        assert!((1..=2000).contains(&last.0), "{}", last.0);
    }
}
