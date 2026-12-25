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

use crate::bsp::{Bsp, Entity};
use crate::collision::World;
use crate::nav::{NavError, NavLadder, NavMesh};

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

/// The engine's maps end this far from the origin, along each axis.
const MAX_COORD: f32 = 16384.0;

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
    /// There is no spawn, or no walkable ground could be found from it.
    #[error("no usable spawn point")]
    NoSeed,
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
    /// The class of the spawn that exploring started from.
    pub seed_class: String,
    /// The class is not `info_player_start`.
    pub seed_fallback: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GenOutput {
    pub mesh: NavMesh,
    pub stats: Stats,
}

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
    Pass::Slow(|d, world, opts, stop| {
        split_areas_under_overhangs(&mut d.nodes, &mut d.areas, world, opts, stop)
    }),
    Pass::Quick(|d, world, opts| square_up_areas(&mut d.nodes, &mut d.areas, world, opts)),
    Pass::Quick(|d, world, opts| mark_stair_areas(&mut d.areas, world, opts)),
    Pass::Quick(|d, world, opts| stitch_and_remove_jump_areas(&mut d.areas, world, opts)),
    Pass::Slow(|d, world, opts, stop| {
        handle_obstacle_top_areas(&d.nodes, &mut d.areas, world, opts, stop)
    }),
    Pass::Quick(|d, world, opts| fix_up_generated_areas(&d.nodes, &mut d.areas, world, opts)),
    Pass::Quick(|d, world, opts| connect_ladders(&mut d.ladders, &mut d.areas, world, opts)),
];

impl Draft {
    /// Finds the ladders and explores the map from `seeds`. `entities` are
    /// those that `world` was made from.
    fn sample(
        world: &World,
        entities: &[Entity],
        opts: &GenOptions,
        seeds: Vec<Seed>,
        ctl: &mut dyn GenControl,
    ) -> Result<Draft, GenError> {
        let ladders = build_ladders(world, entities, opts);
        let mut sampler = Sampler::new(world, opts, seeds, ladder_ends(&ladders));
        let mut report = |nodes: usize| checkpoint(ctl, Phase::Sampling, nodes, None);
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
/// Fails with [`GenError::NoSeed`] rather than give a mesh without areas.
pub fn generate(
    bsp: &Bsp,
    world: &World,
    opts: &GenOptions,
    ctl: &mut dyn GenControl,
) -> Result<GenOutput, GenError> {
    opts.validate().map_err(GenError::InvalidOptions)?;
    let choice = find_seeds(world, &bsp.entities, opts);
    if choice.seeds.is_empty() {
        return Err(GenError::NoSeed);
    }
    let mut draft = Draft::sample(world, &bsp.entities, opts, choice.seeds, ctl)?;
    for (done, pass) in PASSES.iter().enumerate() {
        checkpoint(ctl, Phase::CreatingAreas, done, Some(PASSES.len()))?;
        pass.run(&mut draft, world, opts, &mut || ctl.cancelled())?;
    }
    checkpoint(ctl, Phase::Finishing, 0, None)?;

    let mesh = NavMesh {
        bsp_size: bsp.file_size,
        analyzed: false,
        places: Vec::new(),
        areas: draft.areas.into_nav_areas(),
        ladders: draft.ladders,
    };
    // A spawn over the void is a seed too, but nothing can be sampled there.
    if mesh.areas.is_empty() {
        return Err(GenError::NoSeed);
    }
    mesh.validate()?;
    let links = mesh.areas.iter().flat_map(|area| &area.connections);
    let stats = Stats {
        nodes: draft.nodes.len(),
        areas: mesh.areas.len(),
        connections: links.map(Vec::len).sum(),
        ladders: mesh.ladders.len(),
        seed_class: choice.class,
        seed_fallback: choice.fallback,
    };
    Ok(GenOutput { mesh, stats })
}

#[cfg(test)]
mod test_support;
