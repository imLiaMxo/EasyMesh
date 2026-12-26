//! Works out what the areas of a finished mesh are good for, as `nav_generate`
//! and `nav_analyze` do.

mod encounter;
mod grid;
mod hiding;
mod parallel;
mod query;
mod row;
mod visibility;

use super::{checkpoint, GenControl, GenError, GenOptions, Phase};
use crate::bsp::{Bsp, VisData};
use crate::collision::World;
use crate::nav::NavMesh;

use encounter::compute_spot_encounters;
use hiding::{compute_hiding_spots, compute_sniper_spots};
use visibility::compute_visibility;

/// Called by a step with the number of areas it has done so far, which never goes
/// down: several times a second, however long an area takes, and once with all of
/// them at its end. A step has to pass an error on, since that is how it is
/// cancelled.
type Tick<'a> = &'a mut dyn FnMut(usize) -> Result<(), GenError>;

type Step<'a> = &'a mut dyn FnMut(&mut NavMesh, Tick) -> Result<(), GenError>;

/// Runs the steps that `opts` asks for, in the engine's order.
///
/// The engine has one more, for how soon each team can reach an area. Outside
/// Counter-Strike it only writes 0, which is what `NavArea::new` gives.
///
/// If visibility is computed, this gives what use the map's own data was for it.
pub(crate) fn analyze(
    mesh: &mut NavMesh,
    world: &World,
    bsp: &Bsp,
    opts: &GenOptions,
    ctl: &mut dyn GenControl,
) -> Result<Option<VisData>, GenError> {
    let wanted = &opts.analysis;
    let mut vis_data = None;
    let steps: [(bool, Step); 4] = [
        (wanted.hiding_spots, &mut |mesh, tick| {
            compute_hiding_spots(mesh, world, opts, tick)
        }),
        (wanted.encounter_spots, &mut |mesh, tick| {
            compute_spot_encounters(mesh, world, opts, tick)
        }),
        (wanted.sniper_spots, &mut |mesh, tick| {
            compute_sniper_spots(mesh, world, opts, tick)
        }),
        (wanted.visibility, &mut |mesh, tick| {
            vis_data = Some(compute_visibility(mesh, world, bsp, opts, tick)?);
            Ok(())
        }),
    ];
    let areas = mesh.areas.len();
    let total = areas * steps.iter().filter(|(is_on, _)| *is_on).count();
    checkpoint(ctl, Phase::Analyzing, 0, Some(total))?;
    let enabled = steps.into_iter().filter(|(is_on, _)| *is_on);
    for (i, (_, step)) in enabled.enumerate() {
        let mut tick =
            |done: usize| checkpoint(ctl, Phase::Analyzing, i * areas + done, Some(total));
        step(mesh, &mut tick)?;
    }
    mesh.analyzed = analyzed_flag(opts);
    Ok(vis_data)
}

/// Whether the mesh counts as analyzed after the steps that `opts` asks for.
///
/// The engine says so after every analysis. Even its quickest one, which leaves
/// out encounters and sniper spots, finds hiding spots and what is visible, so
/// without either of those there is analysis left to do, and the engine is right
/// to warn about it when it loads the mesh.
fn analyzed_flag(opts: &GenOptions) -> bool {
    opts.analysis.hiding_spots && opts.analysis.visibility
}
