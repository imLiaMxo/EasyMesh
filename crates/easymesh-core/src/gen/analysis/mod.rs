//! Works out what the areas of a finished mesh are good for, as `nav_analyze`
//! does.

mod encounter;
mod hiding;
mod parallel;
mod query;
mod visibility;

use super::{checkpoint, GenControl, GenError, GenOptions, Phase};
use crate::bsp::Bsp;
use crate::collision::World;
use crate::nav::NavMesh;

/// Called by a step with the number of areas it has done so far: at least every
/// 256 areas, and once with all of them at its end. A step has to pass an error
/// on, since that is how it is cancelled.
type Tick<'a> = &'a mut dyn FnMut(usize) -> Result<(), GenError>;

type Step = fn(&mut NavMesh, &World, &Bsp, &GenOptions, Tick) -> Result<(), GenError>;

/// Runs the steps that `opts` asks for, in the engine's order.
pub(crate) fn analyze(
    mesh: &mut NavMesh,
    world: &World,
    bsp: &Bsp,
    opts: &GenOptions,
    ctl: &mut dyn GenControl,
) -> Result<(), GenError> {
    let wanted = &opts.analysis;
    let steps: [(bool, Step); 5] = [
        (wanted.hiding_spots, hiding::compute_hiding_spots),
        (wanted.encounter_spots, encounter::compute_spot_encounters),
        (wanted.sniper_spots, hiding::compute_sniper_spots),
        (wanted.visibility, visibility::compute_visibility),
        (
            wanted.occupy_times,
            encounter::compute_earliest_occupy_times,
        ),
    ];
    let areas = mesh.areas.len();
    let total = areas * steps.iter().filter(|(is_on, _)| *is_on).count();
    checkpoint(ctl, Phase::Analyzing, 0, Some(total))?;
    let enabled = steps.iter().filter(|(is_on, _)| *is_on);
    for (i, (_, step)) in enabled.enumerate() {
        let mut tick =
            |done: usize| checkpoint(ctl, Phase::Analyzing, i * areas + done, Some(total));
        step(mesh, world, bsp, opts, &mut tick)?;
    }
    mesh.analyzed = analyzed_flag(opts);
    Ok(())
}

/// Whether the mesh counts as analyzed after the steps that `opts` asks for.
///
/// The engine says so after every analysis. Even its quickest one, which leaves
/// out encounters and sniper spots, finds hiding spots and what is visible, so
/// without either of those there is analysis left to do, and the engine is right
/// to warn about it when it loads the mesh. Occupy times do not count: outside
/// Counter-Strike they say nothing.
fn analyzed_flag(opts: &GenOptions) -> bool {
    opts.analysis.hiding_spots && opts.analysis.visibility
}
