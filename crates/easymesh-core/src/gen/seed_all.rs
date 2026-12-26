//! Seeds all walkable ground, for maps whose parts are not joined.
//!
//! This is EasyMesh's own opt-in fix; the engine has nothing like it.

use super::seed::Seed;
use super::{GenOptions, Stopped};
use crate::bsp::Bsp;
use crate::collision::World;

/// Finds places to start from all over the map, besides the `existing` seeds,
/// which are not repeated. Asks `stop` now and then whether to give up.
///
/// To be filled in by a later task; it finds nothing for now.
pub(crate) fn seed_all_walkable(
    _bsp: &Bsp,
    _world: &World,
    _opts: &GenOptions,
    _existing: &[Seed],
    _stop: &mut dyn FnMut() -> bool,
) -> Result<Vec<Seed>, Stopped> {
    Ok(Vec::new())
}
