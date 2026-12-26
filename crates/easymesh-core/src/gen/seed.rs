//! Where exploring starts from.

use glam::{vec3, Vec3};

use super::node::snap_to_grid;
use super::options::GenOptions;
use super::{nav_trace_maxs, nav_trace_mins, GenError, DUCK_HEIGHT};
use crate::bsp::Entity;
use crate::collision::{Trace, TraceFilter, World, MASK_NPCSOLID_BRUSHONLY, WALK_THRU_EVERYTHING};

/// The spawn GMod starts from.
const PLAYER_START: &str = "info_player_start";

/// Tried in this order on maps without a `PLAYER_START`.
const FALLBACK_SPAWNS: [&str; 14] = [
    "info_player_deathmatch",
    "info_player_terrorist",
    "info_player_counterterrorist",
    "info_player_combine",
    "info_player_rebel",
    "gmod_player_start",
    "info_player_teamspawn",
    "info_player_allies",
    "info_player_axis",
    "info_player_human",
    "info_player_zombie",
    "info_player_undead",
    "info_survivor_position",
    "info_player_coop",
];

/// Whether players can start at this entity, in any game that maps are made for.
pub(super) fn is_spawn(entity: &Entity) -> bool {
    let mut classes = std::iter::once(PLAYER_START).chain(FALLBACK_SPAWNS);
    classes.any(|class| entity.classname().eq_ignore_ascii_case(class))
}

/// A position to start exploring from: on the grid, with the ground's normal.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Seed {
    pub pos: Vec3,
    pub normal: Vec3,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SeedChoice {
    /// Empty if there is no spawn or no ground could be found for it.
    pub seeds: Vec<Seed>,
    /// The class of the spawn that was used; empty if there was none.
    pub class: String,
    /// The class is not `info_player_start`.
    pub fallback: bool,
}

impl SeedChoice {
    /// Why nothing can be expected from these seeds, if so.
    ///
    /// A spawn over the void has a seed too, but one without ground; see
    /// `find_ground_for_node`.
    pub(crate) fn problem(&self, opts: &GenOptions) -> Option<GenError> {
        if self.class.is_empty() {
            return Some(GenError::NoSpawn);
        }
        let is_walkable = |seed: &Seed| seed.normal.z >= opts.slope_limit;
        (!self.seeds.iter().any(is_walkable)).then(|| GenError::SpawnWithoutGround {
            class: self.class.clone(),
        })
    }
}

/// Seeds from the first spawn of the first class that the map has.
pub fn find_seeds(world: &World, entities: &[Entity], opts: &GenOptions) -> SeedChoice {
    let fallbacks = if opts.spawn_fallback {
        &FALLBACK_SPAWNS[..]
    } else {
        &[]
    };
    let spawn = std::iter::once(PLAYER_START)
        .chain(fallbacks.iter().copied())
        .find_map(|class| {
            let entity = entities
                .iter()
                .find(|e| e.classname().eq_ignore_ascii_case(class))?;
            Some((class, entity))
        });
    let Some((class, entity)) = spawn else {
        return SeedChoice::default();
    };

    let origin = entity.vec3("origin").unwrap_or_default();
    let snapped = vec3(snap_to_grid(origin.x), snap_to_grid(origin.y), origin.z);
    let seed = find_ground_for_node(world, opts, snapped).map(|(pos, normal)| Seed {
        pos: vec3(snap_to_grid(pos.x), snap_to_grid(pos.y), pos.z),
        normal,
    });
    SeedChoice {
        seeds: seed.into_iter().collect(),
        class: class.to_owned(),
        fallback: class != PLAYER_START,
    }
}

/// Drops from `pos` to the ground, giving where it ends and the normal there.
/// `None` only if the whole drop is inside something solid: a drop that meets
/// nothing ends a death drop below `pos` with a zero normal.
pub(crate) fn find_ground_for_node(
    world: &World,
    opts: &GenOptions,
    pos: Vec3,
) -> Option<(Vec3, Vec3)> {
    let trace = trace_ground_for_node(world, opts, pos);
    (!trace.all_solid).then_some((trace.endpos, trace.normal))
}

/// The drop that `find_ground_for_node` makes.
pub(super) fn trace_ground_for_node(world: &World, opts: &GenOptions, pos: Vec3) -> Trace {
    let start = vec3(pos.x, pos.y, pos.z + DUCK_HEIGHT - 0.1);
    let end = vec3(pos.x, pos.y, pos.z - opts.hull.death_drop);
    world.trace_hull(
        start,
        end,
        nav_trace_mins(),
        nav_trace_maxs(opts),
        MASK_NPCSOLID_BRUSHONLY,
        TraceFilter::WalkThru(WALK_THRU_EVERYTHING),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bsp::MapBuilder;
    use crate::gen::options::GenOptions;
    use crate::gen::test_support::load;
    use crate::testmaps::empty_room;
    use glam::{vec3, Vec3};

    fn spawn(map: MapBuilder, class: &str, origin: &str) -> MapBuilder {
        map.entity(&[("classname", class), ("origin", origin)])
    }

    fn choose(map: MapBuilder, opts: &GenOptions) -> SeedChoice {
        let (bsp, world) = load(map);
        find_seeds(&world, &bsp.entities, opts)
    }

    #[test]
    fn seed_is_first_player_start_snapped_and_grounded() {
        let map = spawn(empty_room(), "info_player_terrorist", "0 0 1");
        let map = spawn(map, "info_player_start", "30 -40 1");
        let map = spawn(map, "info_player_start", "100 100 1");
        let c = choose(map, &GenOptions::default());
        assert_eq!(c.seeds.len(), 1);
        assert_eq!((c.seeds[0].pos.x, c.seeds[0].pos.y), (25.0, -50.0));
        assert!(c.seeds[0].pos.z.abs() < 0.1);
        assert_eq!(c.seeds[0].normal, Vec3::Z);
        assert_eq!(c.class, "info_player_start");
        assert!(!c.fallback);
    }

    #[test]
    fn falls_back_to_other_spawn_classes() {
        let map = spawn(empty_room(), "info_player_terrorist", "30 -40 1");
        let c = choose(map, &GenOptions::default());
        assert_eq!(c.seeds.len(), 1);
        assert_eq!(c.class, "info_player_terrorist");
        assert!(c.fallback);
    }

    #[test]
    fn fallback_order_is_by_class_not_by_position_in_the_map() {
        let map = spawn(empty_room(), "info_player_coop", "0 0 1");
        let map = spawn(map, "info_player_counterterrorist", "100 100 1");
        let map = spawn(map, "info_player_deathmatch", "50 50 1");
        let c = choose(map, &GenOptions::default());
        assert_eq!(c.class, "info_player_deathmatch");
        assert_eq!((c.seeds[0].pos.x, c.seeds[0].pos.y), (50.0, 50.0));
    }

    #[test]
    fn fallback_can_be_turned_off() {
        let map = spawn(empty_room(), "info_player_terrorist", "30 -40 1");
        let opts = GenOptions {
            spawn_fallback: false,
            ..GenOptions::default()
        };
        let c = choose(map, &opts);
        assert!(c.seeds.is_empty() && c.class.is_empty() && !c.fallback);
    }

    #[test]
    fn a_map_without_spawns_has_no_seeds() {
        let c = choose(empty_room(), &GenOptions::default());
        assert!(c.seeds.is_empty() && c.class.is_empty() && !c.fallback);
    }

    #[test]
    fn seed_inside_something_solid_is_dropped() {
        // Deep in the floor, so the whole drop is solid.
        let map =
            MapBuilder::new().solid_box(vec3(-100.0, -100.0, -1000.0), vec3(100.0, 100.0, 100.0));
        let map = spawn(map, "info_player_start", "0 0 0");
        let c = choose(map, &GenOptions::default());
        assert!(c.seeds.is_empty());
        assert_eq!(c.class, "info_player_start");
    }

    // `FindGroundForNode` only rejects a drop that is solid all the way, so a
    // drop that meets nothing gives a seed in mid-air with no normal.
    #[test]
    fn seed_over_the_void_is_kept_a_death_drop_down() {
        let map = spawn(empty_room(), "info_player_start", "5000 5000 0");
        let c = choose(map, &GenOptions::default());
        assert_eq!(c.seeds.len(), 1);
        assert_eq!(c.seeds[0].pos, vec3(5000.0, 5000.0, -400.0));
        assert_eq!(c.seeds[0].normal, Vec3::ZERO);
    }
}
