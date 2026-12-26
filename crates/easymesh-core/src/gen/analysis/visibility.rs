//! Which areas can be seen from which.

use super::Tick;
use crate::bsp::Bsp;
use crate::collision::World;
use crate::gen::{GenError, GenOptions};
use crate::nav::NavMesh;

/// Fills in `visible` and `inherit_visibility_from` of every area.
///
/// To be filled in by a later task; it changes nothing for now.
pub(super) fn compute_visibility(
    mesh: &mut NavMesh,
    _world: &World,
    _bsp: &Bsp,
    _opts: &GenOptions,
    tick: Tick,
) -> Result<(), GenError> {
    tick(mesh.areas.len())
}
