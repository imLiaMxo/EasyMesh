//! Removes tiny areas that nothing leads to.
//!
//! This is EasyMesh's own opt-in fix; the engine has nothing like it.

use crate::nav::NavMesh;

/// Removes small groups of areas that are cut off from the rest, with every
/// reference to them, and gives the number of areas removed. The ids of the
/// others stay, and the largest group is always kept.
///
/// To be filled in by a later task; it removes nothing for now.
pub(crate) fn clean_tiny_areas(_mesh: &mut NavMesh) -> usize {
    0
}
