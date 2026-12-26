//! Seeds all walkable ground, for maps whose parts are not joined.
//!
//! This is EasyMesh's own opt-in fix; the engine has nothing like it.

use std::collections::HashMap;

use glam::{vec2, vec3, Vec2, Vec3};

use super::node::snap_to_grid;
use super::seed::{trace_ground_for_node, Seed};
use super::{is_in_map, GenOptions, Stopped, MAX_COORD};
use crate::bsp::Bsp;
use crate::collision::brush::Brush;
use crate::collision::disp::DispMesh;
use crate::collision::{
    TraceFilter, World, CONTENTS_SOLID, MASK_NPCSOLID_BRUSHONLY, SURF_SKY, SURF_SKY2D,
    WALK_THRU_EVERYTHING,
};

/// How far apart the positions that are tried on a surface may be. Exploring
/// goes on from there, so this only has to be fine enough to hit every part.
const SPACING: f32 = 100.0;

/// The most positions that are tried in one map. If there are more, the spacing
/// is doubled until there are not.
const MAX_CANDIDATES: usize = 200_000;

/// The ground has to be this close to the surface that it was looked for on;
/// otherwise something covers the surface there.
const MAX_GROUND_OFFSET: f32 = 2.0;

/// How many positions are tried between questions whether to stop.
const TRIES_PER_CHECK: usize = 256;

/// Finds places to start from all over the map, besides the `existing` seeds,
/// which are not repeated. Asks `stop` now and then whether to give up.
///
/// Looks at the tops of the world's brushes and at displacements, wherever they
/// are flat enough to walk on, solid to the generator and not sky. Brushes that
/// belong to entities and props are not looked at: either their tops are reached
/// from the world, or not at all. A place too small to be hit by positions
/// [`SPACING`] apart can be missed.
///
/// The outside of a sealed map is left out, although the tops of its ceilings
/// could be walked on: there the map compiler makes the leaves of the map's tree
/// solid. In a map that leaks it does not, so everything outside is seeded too,
/// as it is in a map without a tree.
///
/// The seeds are ordered by Z, then Y, then X, whatever the order of the brushes.
pub(crate) fn seed_all_walkable(
    bsp: &Bsp,
    world: &World,
    opts: &GenOptions,
    existing: &[Seed],
    stop: &mut dyn FnMut() -> bool,
) -> Result<Vec<Seed>, Stopped> {
    seed_within(MAX_CANDIDATES, bsp, world, opts, existing, stop)
}

/// `seed_all_walkable` with another limit on the number of positions.
fn seed_within(
    max_candidates: usize,
    bsp: &Bsp,
    world: &World,
    opts: &GenOptions,
    existing: &[Seed],
    stop: &mut dyn FnMut() -> bool,
) -> Result<Vec<Seed>, Stopped> {
    let mut seeds = Vec::new();
    for (i, &surface) in find_candidates(max_candidates, world, opts, stop)?
        .iter()
        .enumerate()
    {
        if i % TRIES_PER_CHECK == 0 && stop() {
            return Err(Stopped);
        }
        let seed = find_seed(world, opts, surface);
        seeds.extend(seed.filter(|seed| !is_outside(bsp, opts, seed.pos)));
    }
    seeds.sort_by(|a, b| by_place(&a.pos, &b.pos));

    // By place on the grid, the height of the highest seed that was kept there.
    // Only looked up, so its order does not matter.
    let mut kept_at = HashMap::new();
    let key = |pos: Vec3| [pos.x, pos.y].map(|v| v as i32);
    seeds.retain(|seed| {
        let is_near = |z: f32| (seed.pos.z - z).abs() < opts.hull.step_height;
        // In mid-air there is nothing to repeat.
        let mut started = existing.iter().filter(|e| e.normal.z >= opts.slope_limit);
        let is_known = started.any(|e| key(e.pos) == key(seed.pos) && is_near(e.pos.z))
            || kept_at.get(&key(seed.pos)).is_some_and(|&z| is_near(z));
        if !is_known {
            kept_at.insert(key(seed.pos), seed.pos.z);
        }
        !is_known
    });
    Ok(seeds)
}

fn by_place(a: &Vec3, b: &Vec3) -> std::cmp::Ordering {
    let by_height = a.z.total_cmp(&b.z);
    by_height
        .then(a.y.total_cmp(&b.y))
        .then(a.x.total_cmp(&b.x))
}

/// The seed for a position on a surface, if one can stand there.
fn find_seed(world: &World, opts: &GenOptions, surface: Vec3) -> Option<Seed> {
    let ground = trace_ground_for_node(world, opts, surface);
    let (pos, normal) = (ground.endpos, ground.normal);
    let is_seed = !ground.all_solid
        && normal.z >= opts.slope_limit
        && !is_sky(ground.surface_flags)
        && (pos.z - surface.z).abs() <= MAX_GROUND_OFFSET
        && is_in_map(pos)
        && has_room(world, opts, pos, normal);
    is_seed.then_some(Seed { pos, normal })
}

/// Whether ground is outside a sealed map. The point that is looked up is well
/// above it, so that rounding cannot put it below the surface.
fn is_outside(bsp: &Bsp, opts: &GenOptions, ground: Vec3) -> bool {
    let middle = ground + Vec3::Z * opts.hull.half_height;
    let contents = bsp.leaf_contents_at(middle);
    contents.is_some_and(|contents| contents & CONTENTS_SOLID != 0)
}

/// Whether a crouching player fits on the ground at `pos`, which one that stands
/// needs as well. On a slope the box rests on its upper edge, and on uneven
/// ground on whatever it can step onto, so it may be above `pos`.
fn has_room(world: &World, opts: &GenOptions, pos: Vec3, normal: Vec3) -> bool {
    let hull = &opts.hull;
    let mins = vec3(-hull.half_width, -hull.half_width, 0.0);
    let maxs = vec3(hull.half_width, hull.half_width, hull.crouch_height);
    let fits = |height: f32| {
        let at = vec3(pos.x, pos.y, pos.z + height);
        let filter = TraceFilter::WalkThru(WALK_THRU_EVERYTHING);
        let trace = world.trace_hull(at, at, mins, maxs, MASK_NPCSOLID_BRUSHONLY, filter);
        !trace.start_solid
    };
    let lean = hull.half_width * (normal.x.abs() + normal.y.abs()) / normal.z;
    let mut height = 0.0;
    while height <= hull.step_height {
        if fits(lean + height) {
            return true;
        }
        height += 1.0;
    }
    false
}

fn is_sky(surface_flags: u32) -> bool {
    surface_flags & (SURF_SKY | SURF_SKY2D) != 0
}

/// Positions on every surface that can be walked on, without repeats and by
/// place. They are above each other where surfaces are.
fn find_candidates(
    max: usize,
    world: &World,
    opts: &GenOptions,
    stop: &mut dyn FnMut() -> bool,
) -> Result<Vec<Vec3>, Stopped> {
    let brushes: Vec<_> = world
        .brushes_with_contents(MASK_NPCSOLID_BRUSHONLY)
        .filter(|brush| has_walkable_side(brush, opts))
        .collect();
    let meshes: Vec<_> = world
        .displacements_with_contents(MASK_NPCSOLID_BRUSHONLY)
        .filter(|mesh| !is_sky(mesh.surface_flags))
        .collect();
    let count = |spacing: f32| -> usize {
        let brushes = brushes.iter().map(|b| Grid::over(b.mins, b.maxs, spacing));
        let meshes = meshes.iter().map(|m| Grid::over(m.mins, m.maxs, spacing));
        brushes.chain(meshes).map(|grid| grid.len()).sum()
    };
    let mut spacing = SPACING;
    // From the width of the map on, each surface has one position at most.
    while count(spacing) > max && spacing < 2.0 * MAX_COORD {
        spacing *= 2.0;
    }

    let mut found = Vec::new();
    for brush in brushes {
        if stop() {
            return Err(Stopped);
        }
        let grid = Grid::over(brush.mins, brush.maxs, spacing);
        let tops = grid.positions().filter_map(|at| {
            let z = walkable_top(brush, at, opts)?;
            Some(at.extend(z))
        });
        found.extend(tops);
    }
    for mesh in meshes {
        if stop() {
            return Err(Stopped);
        }
        add_displacement_tops(mesh, spacing, opts, &mut found);
    }
    found.sort_unstable_by(by_place);
    found.dedup();
    // More surfaces than positions, which takes a map made for it.
    let every = found.len().div_ceil(max.max(1)).max(1);
    Ok(found.into_iter().step_by(every).collect())
}

/// Positions on the sampling grid that are spread evenly over a box, seen from
/// above.
struct Grid {
    xs: Vec<f32>,
    ys: Vec<f32>,
}

impl Grid {
    /// The positions are at most `spacing` apart, give or take the rounding to
    /// the sampling grid. Every box has one, but for those outside the map.
    fn over(mins: Vec3, maxs: Vec3, spacing: f32) -> Grid {
        let along = |min: f32, max: f32| {
            let (min, max) = (min.max(-MAX_COORD), max.min(MAX_COORD));
            // At most the width of the map divided by `SPACING`.
            let count = ((max - min) / spacing).ceil() as usize;
            let step = (max - min) / count as f32;
            // Adding zero turns -0 into 0.
            let at = |i: usize| snap_to_grid(min + (i as f32 + 0.5) * step) + 0.0;
            (0..count).map(at).collect()
        };
        Grid {
            xs: along(mins.x, maxs.x),
            ys: along(mins.y, maxs.y),
        }
    }

    fn len(&self) -> usize {
        self.xs.len() * self.ys.len()
    }

    fn positions(&self) -> impl Iterator<Item = Vec2> + '_ {
        let row = |&y: &f32| self.xs.iter().map(move |&x| vec2(x, y));
        self.ys.iter().flat_map(row)
    }
}

/// Whether any side can be walked on, if nothing covers it.
fn has_walkable_side(brush: &Brush, opts: &GenOptions) -> bool {
    let mut sides = brush.sides.iter().filter(|side| !side.bevel);
    sides.any(|side| side.normal.z >= opts.slope_limit && !is_sky(side.surface_flags))
}

/// The height of the brush's top at a position. `None` if the brush is not
/// there, or if its top is too steep there or is sky.
fn walkable_top(brush: &Brush, at: Vec2, opts: &GenOptions) -> Option<f32> {
    /// Sides that go up or down less than this count as vertical.
    const MIN_SLOPE: f32 = 1e-4;
    /// How far outside a side still counts, to make up for rounding.
    const TOLERANCE: f32 = 0.03125;

    let mut top = None;
    let mut bottom = f32::NEG_INFINITY;
    for side in brush.sides.iter().filter(|side| !side.bevel) {
        let room = side.dist - side.normal.truncate().dot(at);
        if side.normal.z.abs() < MIN_SLOPE {
            if room < -TOLERANCE {
                return None;
            }
            continue;
        }
        let z = room / side.normal.z;
        if side.normal.z < 0.0 {
            bottom = bottom.max(z);
        } else if top.is_none_or(|(lowest, _)| z < lowest) {
            top = Some((z, side));
        }
    }
    let (z, side) = top?;
    let is_walkable = side.normal.z >= opts.slope_limit && !is_sky(side.surface_flags);
    (is_walkable && z + TOLERANCE >= bottom).then_some(z)
}

/// Adds the positions on a displacement that are flat enough. Where it is folded
/// over itself only the highest part counts, as the generator does not explore
/// what is below a displacement.
fn add_displacement_tops(mesh: &DispMesh, spacing: f32, opts: &GenOptions, found: &mut Vec<Vec3>) {
    let grid = Grid::over(mesh.mins, mesh.maxs, spacing);
    // The height and the upward part of the normal, at each position.
    let mut tops: Vec<Option<(f32, f32)>> = vec![None; grid.len()];
    for &[a, b, c] in mesh.triangles() {
        let Some(normal) = (b - a).cross(c - a).try_normalize() else {
            continue;
        };
        if normal.z <= 0.0 {
            continue;
        }
        let (mins, maxs) = (a.min(b).min(c), a.max(b).max(c));
        let range = |values: &[f32], min: f32, max: f32| {
            values.partition_point(|&v| v < min)..values.partition_point(|&v| v <= max)
        };
        for row in range(&grid.ys, mins.y, maxs.y) {
            for column in range(&grid.xs, mins.x, maxs.x) {
                let at = vec2(grid.xs[column], grid.ys[row]);
                // Seen from above, the corners go around counter-clockwise.
                let is_inside = [(a, b), (b, c), (c, a)].into_iter().all(|(from, to)| {
                    let (from, to) = (from.truncate(), to.truncate());
                    (to - from).perp_dot(at - from) >= 0.0
                });
                if !is_inside {
                    continue;
                }
                let z = a.z - normal.truncate().dot(at - a.truncate()) / normal.z;
                let top = &mut tops[row * grid.xs.len() + column];
                if top.is_none_or(|(highest, _)| z > highest) {
                    *top = Some((z, normal.z));
                }
            }
        }
    }
    for (at, top) in grid.positions().zip(tops) {
        if let Some((z, normal_z)) = top {
            if normal_z >= opts.slope_limit {
                found.push(at.extend(z));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bsp::MapBuilder;
    use crate::collision::CONTENTS_PLAYERCLIP;
    use crate::gen::test_support::load;
    use crate::testmaps::{empty_room, low_ceiling, ramp_room};

    fn seeds_within(max: usize, map: MapBuilder, existing: &[Seed]) -> Vec<Seed> {
        let (bsp, world) = load(map);
        let opts = GenOptions::default();
        seed_within(max, &bsp, &world, &opts, existing, &mut || false).unwrap()
    }

    fn seeds(map: MapBuilder) -> Vec<Seed> {
        seeds_within(MAX_CANDIDATES, map, &[])
    }

    /// A square floor around the middle whose top is at `z`.
    fn slab(half: f32, z: f32) -> MapBuilder {
        MapBuilder::new().solid_box(vec3(-half, -half, z - 16.0), vec3(half, half, z))
    }

    fn xy(seeds: &[Seed]) -> Vec<(f32, f32)> {
        seeds.iter().map(|s| (s.pos.x, s.pos.y)).collect()
    }

    /// The map's corners in the order that a displacement takes them.
    fn square(half: f32) -> [Vec3; 4] {
        let corners = [(-half, -half), (-half, half), (half, half), (half, -half)];
        corners.map(|(x, y)| vec3(x, y, 0.0))
    }

    #[test]
    fn a_floor_is_seeded_every_hundred_units_in_order() {
        let found = seeds(slab(150.0, 0.0));
        let row = |y: f32| [(-100.0, y), (0.0, y), (100.0, y)];
        assert_eq!(
            xy(&found),
            [row(-100.0), row(0.0), row(100.0)].concat(),
            "by Y, then X"
        );
        for seed in &found {
            assert!(seed.pos.z.abs() < 0.1 && seed.normal == Vec3::Z);
        }
    }

    #[test]
    fn a_small_ledge_gets_a_seed() {
        let ledge = MapBuilder::new().solid_box(vec3(30.0, 30.0, 0.0), vec3(66.0, 66.0, 50.0));
        assert_eq!(xy(&seeds(ledge)), [(50.0, 50.0)]);
    }

    #[test]
    fn seeds_do_not_depend_on_the_order_of_the_brushes() {
        // Two floors that share their tops, one inside the other, steps, and a
        // floor above.
        let boxes = [
            (vec3(-300.0, -300.0, -16.0), vec3(300.0, 300.0, 0.0)),
            (vec3(-150.0, -250.0, -32.0), vec3(250.0, 150.0, 0.0)),
            (vec3(0.0, 0.0, 0.0), vec3(200.0, 200.0, 12.0)),
            (vec3(0.0, 0.0, 0.0), vec3(100.0, 200.0, 24.0)),
            (vec3(-200.0, -200.0, 200.0), vec3(200.0, 200.0, 216.0)),
        ];
        let map = |order: &[usize]| {
            let add = |map: MapBuilder, &i: &usize| map.solid_box(boxes[i].0, boxes[i].1);
            order.iter().fold(MapBuilder::new(), add)
        };
        let first = seeds(map(&[0, 1, 2, 3, 4]));
        assert!(first.len() > 40);
        assert!(first.is_sorted_by(|a, b| by_place(&a.pos, &b.pos).is_lt()));
        for order in [[4, 3, 2, 1, 0], [2, 0, 4, 1, 3]] {
            assert_eq!(seeds(map(&order)), first);
        }
    }

    #[test]
    fn ground_that_is_known_already_is_not_repeated() {
        let known = |z: f32, normal: Vec3| Seed {
            pos: vec3(0.0, 0.0, z),
            normal,
        };
        let found = |existing| seeds_within(MAX_CANDIDATES, slab(50.0, 0.0), &[existing]).len();
        assert_eq!(found(known(0.0, Vec3::Z)), 0);
        assert_eq!(found(known(17.0, Vec3::Z)), 0);
        assert_eq!(found(known(19.0, Vec3::Z)), 1);
        // A spawn over the void has a seed that is not on any ground.
        assert_eq!(found(known(0.0, Vec3::ZERO)), 1);
    }

    #[test]
    fn floors_above_each_other_are_all_seeded() {
        let map = |gap: f32| {
            slab(50.0, 0.0).solid_box(vec3(-50.0, -50.0, gap), vec3(50.0, 50.0, gap + 2.0))
        };
        let heights = |gap| -> Vec<f32> {
            let found = seeds(map(gap));
            found.iter().map(|s| s.pos.z.round()).collect()
        };
        assert_eq!(heights(100.0), [0.0, 102.0]);
        // Room to crouch.
        assert_eq!(heights(56.0), [0.0, 58.0]);
        assert_eq!(heights(50.0), [52.0]);
        // Lower than where the search for ground starts.
        assert_eq!(heights(10.0), [12.0]);
    }

    #[test]
    fn covered_floor_and_low_places_are_not_seeded() {
        let map = low_ceiling(40.0);
        let found = seeds(map);
        assert!(found.iter().any(|s| s.pos.x < 0.0 && s.pos.z < 1.0));
        assert!(found.iter().all(|s| s.pos.x < 0.0 || s.pos.z > 50.0));
        // A block that stands on all of the floor.
        let block = slab(50.0, 0.0).solid_box(vec3(-50.0, -50.0, 0.0), vec3(50.0, 50.0, 300.0));
        let found = seeds(block);
        assert_eq!(found.len(), 1);
        assert!(found[0].pos.z > 299.0);
    }

    #[test]
    fn places_too_narrow_for_a_player_are_not_seeded() {
        // Walls on both sides of a gap that the thin box of the generator fits in.
        let gap = |half: f32| {
            let walls = [(-200.0, -half), (half, 200.0)];
            let add = |map: MapBuilder, (west, east): (f32, f32)| {
                map.solid_box(vec3(west, -50.0, 0.0), vec3(east, 50.0, 256.0))
            };
            let map = walls.into_iter().fold(slab(50.0, 0.0), add);
            let found = seeds(map);
            found.iter().filter(|s| s.pos.z < 1.0).count()
        };
        assert_eq!((gap(12.0), gap(17.0)), (0, 1));
    }

    #[test]
    fn only_slopes_that_can_be_walked_are_seeded() {
        let on_ramp = |normal_z| {
            let found = seeds(ramp_room(normal_z));
            let sloped = found.iter().filter(|s| s.normal.z < 0.99);
            sloped.filter(|s| s.normal.z >= 0.7).count()
        };
        assert!(on_ramp(0.95) > 0);
        assert!(on_ramp(0.71) > 0);
        assert_eq!(on_ramp(0.69), 0);
        let found = seeds(ramp_room(0.69));
        assert!(found.iter().all(|s| s.normal.z >= 0.7));
    }

    #[test]
    fn sky_and_what_is_not_solid_are_not_seeded() {
        let (mins, maxs) = (vec3(-50.0, -50.0, -16.0), vec3(50.0, 50.0, 0.0));
        let found =
            |contents, flags| seeds(MapBuilder::new().box_with(mins, maxs, contents, flags)).len();
        assert_eq!(found(CONTENTS_SOLID, 0), 1);
        assert_eq!(found(CONTENTS_SOLID, SURF_SKY), 0);
        assert_eq!(found(CONTENTS_SOLID, SURF_SKY2D), 0);
        assert_eq!(found(CONTENTS_PLAYERCLIP, 0), 0);
        // Sky right on top of a floor.
        let sky = slab(50.0, -1.0).box_with(mins, maxs, CONTENTS_SOLID, SURF_SKY);
        assert_eq!(seeds(sky).len(), 0);
    }

    #[test]
    fn brush_entities_are_not_scanned() {
        let cube = [(
            vec3(-50.0, -50.0, 0.0),
            vec3(50.0, 50.0, 50.0),
            CONTENTS_SOLID,
        )];
        let map = MapBuilder::new().brush_entity(&[("classname", "func_wall")], &cube);
        assert_eq!(seeds(map).len(), 0);
    }

    #[test]
    fn rough_displacements_are_seeded() {
        let bumps: Vec<f32> = (0..81).map(|i| ((i * 7) % 5) as f32 * 3.0).collect();
        let map = MapBuilder::new().displacement(square(300.0), 3, &bumps);
        let found = seeds(map);
        assert!(found.len() >= 30, "{} of 36", found.len());
        assert!(found.iter().all(|s| (-0.1..13.0).contains(&s.pos.z)));
    }

    #[test]
    fn too_many_positions_coarsen_the_grid() {
        // 20 by 20 at the usual spacing, then 10 by 10, 5 by 5, 3 by 3, ...
        let count = |max| seeds_within(max, slab(1000.0, 0.0), &[]).len();
        assert_eq!(count(400), 400);
        assert_eq!(count(399), 100);
        assert_eq!(count(99), 25);
        assert_eq!(count(24), 9);
        assert_eq!(count(1), 1);
        // Displacements count too.
        let mut map = slab(1000.0, 0.0);
        map = map.displacement(square(1000.0).map(|v| v + Vec3::Z * 200.0), 2, &[0.0; 25]);
        assert_eq!(seeds_within(799, map, &[]).len(), 200);
    }

    #[test]
    fn more_surfaces_than_positions_are_thinned_out() {
        let floors = (0..10).fold(MapBuilder::new(), |map, i| {
            let z = i as f32 * 200.0;
            map.solid_box(vec3(-50.0, -50.0, z), vec3(50.0, 50.0, z + 16.0))
        });
        let found = seeds_within(5, floors, &[]);
        let heights: Vec<f32> = found.iter().map(|s| s.pos.z.round()).collect();
        assert_eq!(heights, [16.0, 416.0, 816.0, 1216.0, 1616.0]);
    }

    #[test]
    fn gives_up_when_asked() {
        let (bsp, world) = load(slab(5000.0, 0.0));
        let opts = GenOptions::default();
        for allowed in [0, 1, 2, 20] {
            let mut asked = 0;
            let mut stop = || {
                asked += 1;
                asked > allowed
            };
            let result = seed_all_walkable(&bsp, &world, &opts, &[], &mut stop);
            assert_eq!(result, Err(Stopped));
            assert_eq!(asked, allowed + 1);
        }
    }

    #[test]
    fn surfaces_beyond_the_map_space_are_harmless() {
        let far = vec3(20_000.0, 0.0, 0.0);
        let map = slab(50.0, 0.0)
            .solid_box(far - 100.0, far + 100.0)
            .solid_box(vec3(-1e9, -1e9, -5000.0), vec3(1e9, 1e9, -4000.0));
        let found = seeds(map);
        assert!(found.len() > 50_000);
        assert!(found.iter().all(|s| is_in_map(s.pos)));
    }

    #[test]
    fn the_outside_of_a_sealed_map_is_not_seeded() {
        let roofed = || {
            let (mins, maxs) = (vec3(-216.0, -216.0, 256.0), vec3(216.0, 216.0, 272.0));
            empty_room().solid_box(mins, maxs)
        };
        let is_on_roof = |s: &Seed| s.pos.z > 200.0;
        let open = seeds(roofed());
        assert!(open.iter().any(is_on_roof));

        let inside = (vec3(-200.0, -200.0, 0.0), vec3(200.0, 200.0, 256.0));
        let sealed = seeds(roofed().sealed(inside.0, inside.1));
        assert!(!sealed.iter().any(is_on_roof));
        // The floor is as it was.
        let floor: Vec<_> = open.into_iter().filter(|s| !is_on_roof(s)).collect();
        assert!(floor.len() >= 9);
        assert_eq!(sealed, floor);
    }

    #[test]
    fn a_room_is_seeded_inside_and_on_its_walls_only() {
        let found = seeds(empty_room());
        assert!(found.iter().all(|s| s.pos.z < 0.1 || s.pos.z > 255.9));
        assert!(found.iter().filter(|s| s.pos.z < 0.1).count() >= 9);
    }
}
