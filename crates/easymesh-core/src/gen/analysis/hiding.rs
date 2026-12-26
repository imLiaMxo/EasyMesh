//! Where to hide, and where to snipe from.

use super::Tick;
use crate::bsp::Bsp;
use crate::collision::World;
use crate::gen::{GenError, GenOptions};
use crate::nav::NavMesh;

/// Fills in `hiding_spots` of every area.
///
/// To be filled in by a later task; it changes nothing for now.
pub(super) fn compute_hiding_spots(
    mesh: &mut NavMesh,
    _world: &World,
    _bsp: &Bsp,
    _opts: &GenOptions,
    tick: Tick,
) -> Result<(), GenError> {
    tick(mesh.areas.len())
}

/// Sets the sniper flags of the hiding spots that are there already.
///
/// To be filled in by a later task; it changes nothing for now.
pub(super) fn compute_sniper_spots(
    mesh: &mut NavMesh,
    _world: &World,
    _bsp: &Bsp,
    _opts: &GenOptions,
    tick: Tick,
) -> Result<(), GenError> {
    tick(mesh.areas.len())
}
