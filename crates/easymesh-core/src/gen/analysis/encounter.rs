//! Which hiding spots come into view on the way through an area, and how soon a
//! team can be there.

use super::Tick;
use crate::bsp::Bsp;
use crate::collision::World;
use crate::gen::{GenError, GenOptions};
use crate::nav::NavMesh;

/// Fills in `encounters` of every area. The hiding spots are there already, but
/// not their sniper flags.
///
/// To be filled in by a later task; it changes nothing for now.
pub(super) fn compute_spot_encounters(
    mesh: &mut NavMesh,
    _world: &World,
    _bsp: &Bsp,
    _opts: &GenOptions,
    tick: Tick,
) -> Result<(), GenError> {
    tick(mesh.areas.len())
}

/// Fills in `earliest_occupy` of every area.
///
/// To be filled in by a later task; it changes nothing for now.
pub(super) fn compute_earliest_occupy_times(
    mesh: &mut NavMesh,
    _world: &World,
    _bsp: &Bsp,
    _opts: &GenOptions,
    tick: Tick,
) -> Result<(), GenError> {
    tick(mesh.areas.len())
}
