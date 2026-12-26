//! Explores the map one step at a time, leaving a node everywhere it can stand.

use glam::{vec3, Vec3};

use super::node::{snap_to_grid, NodeId, NodeStore};
use super::options::GenOptions;
use super::seed::Seed;
use super::{is_in_map, nav_trace_maxs, nav_trace_mins, GENERATION_STEP_SIZE};
use crate::collision::{
    Trace, TraceFilter, World, MASK_NPCSOLID_BRUSHONLY, SURF_SKY, SURF_SKY2D, WALK_THRU_EVERYTHING,
};
use crate::nav::{Corner, Dir, NavAttr};

/// Passes through what opens, breaks or can be switched off.
const WALK: TraceFilter = TraceFilter::WalkThru(WALK_THRU_EVERYTHING);

/// Two nodes whose heights differ by less than this are linked both ways.
const TWO_WAY_HEIGHT: f32 = 50.0;

/// What has to be got over on the way from one node to the next.
#[derive(Clone, Copy)]
struct Obstacle {
    /// Above the first node; 0 if there is nothing in the way.
    height: f32,
    /// Where it begins and ends, as distances from the first node.
    start: f32,
    end: f32,
}

impl Obstacle {
    const NONE: Obstacle = Obstacle {
        height: 0.0,
        start: 0.0,
        end: GENERATION_STEP_SIZE,
    };
}

/// A place next to a node that can be moved to.
struct Landing {
    pos: Vec3,
    normal: Vec3,
    on_displacement: bool,
    obstacle: Obstacle,
}

/// Walks a map depth first, as the engine does. The order decides the shape
/// and the numbers of the areas that are built from the nodes later.
pub struct Sampler<'a> {
    world: &'a World,
    opts: &'a GenOptions,
    seeds: Vec<Seed>,
    next_seed: usize,
    ladder_ends: Vec<(Vec3, Dir)>,
    /// The node being explored.
    current: Option<NodeId>,
    nodes: NodeStore,
}

impl<'a> Sampler<'a> {
    /// `ladder_ends` holds the bottom and then the top of each ladder, with
    /// the direction the ladder faces. They are searched for ground that the
    /// seeds do not lead to.
    pub fn new(
        world: &'a World,
        opts: &'a GenOptions,
        seeds: Vec<Seed>,
        ladder_ends: Vec<(Vec3, Dir)>,
    ) -> Self {
        Sampler {
            world,
            opts,
            seeds,
            next_seed: 0,
            ladder_ends,
            current: None,
            nodes: NodeStore::default(),
        }
    }

    /// Tries to move one step in one direction. `false` means that sampling
    /// is finished.
    pub fn step(&mut self) -> bool {
        loop {
            let start = self
                .current
                .or_else(|| self.start_from_seed())
                .or_else(|| self.start_from_ladder());
            let Some(current) = start else {
                return false;
            };
            self.current = start;

            let node = self.nodes.get(current);
            let unvisited = Dir::ALL.into_iter().find(|&d| node.visited & bit(d) == 0);
            if let Some(dir) = unvisited {
                self.explore(current, dir);
                return true;
            }
            self.current = node.parent;
        }
    }

    pub fn nodes(&self) -> &NodeStore {
        &self.nodes
    }

    pub fn into_nodes(self) -> NodeStore {
        self.nodes
    }

    /// `None` if the next seed has a node already, even if others follow it, as
    /// in the engine. With seeds all over the map most have one by the time it is
    /// their turn, so then those are passed over.
    fn start_from_seed(&mut self) -> Option<NodeId> {
        loop {
            let seed = *self.seeds.get(self.next_seed)?;
            self.next_seed += 1;
            if self.nodes.find(seed.pos).is_none() {
                return Some(self.nodes.add(seed.pos, seed.normal, None, false));
            }
            if !self.opts.seed_all_walkable {
                return None;
            }
        }
    }

    /// A new node near the first ladder end that has unknown ground around it.
    fn start_from_ladder(&mut self) -> Option<NodeId> {
        let (pos, normal) = self
            .ladder_ends
            .iter()
            .find_map(|&(end, facing)| self.search_ladder_end(end, facing))?;
        Some(self.nodes.add(pos, normal, None, false))
    }

    /// Looks in front of the ladder, then one step and then two steps from
    /// there in each direction.
    fn search_ladder_end(&self, end: Vec3, facing: Dir) -> Option<(Vec3, Vec3)> {
        // Keeps the check for walls clear of the ground.
        const ABOVE_GROUND: Vec3 = vec3(0.0, 0.0, 4.0);

        let center = moved(end, facing, self.opts.hull.half_width);
        let around = [GENERATION_STEP_SIZE, 2.0 * GENERATION_STEP_SIZE]
            .into_iter()
            .flat_map(|distance| Dir::ALL.map(|dir| moved(center, dir, distance)));
        std::iter::once(center).chain(around).find_map(|spot| {
            // From a little higher up, so that floors beside the end are below.
            let above = vec3(
                snap_to_grid(spot.x),
                snap_to_grid(spot.y),
                spot.z + GENERATION_STEP_SIZE,
            );
            let (height, normal) = get_ground_height(self.world, self.opts, above)?;
            let ground = vec3(above.x, above.y, height);
            let (from, to) = (center + ABOVE_GROUND, ground + ABOVE_GROUND);
            let path = trace(self.world, self.opts, from, to, TraceFilter::None);
            let clear = path.fraction == 1.0 && !path.start_solid;
            (clear && self.nodes.find(ground).is_none()).then_some((ground, normal))
        })
    }

    /// Moves from `current` toward `dir`, linking it to the node that is
    /// there or to a new one. Does nothing if there is no way.
    fn explore(&mut self, current: NodeId, dir: Dir) {
        let node = self.nodes.get_mut(current);
        node.visited |= bit(dir);
        let from = node.pos;
        if let Some(landing) = self.find_landing(from, dir) {
            self.add_node(current, dir, landing);
        }
    }

    fn find_landing(&self, from: Vec3, dir: Dir) -> Option<Landing> {
        let (world, opts) = (self.world, self.opts);
        let on_grid = vec3(snap_to_grid(from.x), snap_to_grid(from.y), from.z);
        let target = moved(on_grid, dir, GENERATION_STEP_SIZE);
        // EasyMesh's own guard, which the engine's generator does not have.
        // Valid maps have nothing out there, but a file can say anything, and
        // far enough out a step is lost to rounding.
        if !is_in_map(target) {
            return None;
        }

        let (walkable, walk) = trace_adjacent_node(world, opts, from, target, opts.hull.death_drop);
        let (pos, normal, mut obstacle) = if walkable {
            (walk.endpos, walk.normal, Obstacle::NONE)
        } else {
            self.climb(from, target)?
        };

        // After a climb this is still about what the walk ran into, not about
        // the ground that was climbed to. The engine does the same.
        if walk.surface_flags & (SURF_SKY | SURF_SKY2D) != 0 {
            return None;
        }
        if self.is_overlapped(pos) || self.is_under_displacement(pos) {
            return None;
        }

        // Ignore what can be walked over, and what is only the edge of higher
        // ground.
        let rise = pos.z - from.z;
        if obstacle.height < opts.hull.step_height || rise > obstacle.height - 2.0 {
            obstacle = Obstacle::NONE;
        }
        Some(Landing {
            pos,
            normal,
            on_displacement: walk.on_displacement,
            obstacle,
        })
    }

    /// Finds the lowest height from which it is possible to move over to
    /// `target`. Gives the ground there, its normal, and what was climbed.
    fn climb(&self, from: Vec3, target: Vec3) -> Option<(Vec3, Vec3, Obstacle)> {
        const STEP_SQUARED: f32 = GENERATION_STEP_SIZE * GENERATION_STEP_SIZE;
        let (world, opts) = (self.world, self.opts);
        let mut obstacle = Obstacle::NONE;
        let mut height = opts.hull.step_height;
        while height <= opts.hull.climb_up_height {
            let up = vec3(0.0, 0.0, height);
            let (start, end) = (from + up, target + up);
            let over = trace(world, opts, start, end, WALK);
            if !over.start_solid && over.fraction == 1.0 {
                let ground = stay_on_floor(world, opts, over.endpos, opts.hull.death_drop);
                let headroom = trace(world, opts, from, start, WALK);
                if !ground.0 || headroom.fraction < 1.0 {
                    return None;
                }
                obstacle.height = height;
                return Some((ground.1.endpos, ground.1.normal, obstacle));
            }

            // Measure what is in the way from both sides. The last values
            // before the way is free are those of its very top.
            let near = over.endpos - start;
            if near.length_squared() <= STEP_SQUARED {
                let back = trace(world, opts, end, start, WALK);
                let far = back.endpos - start;
                if !back.start_solid && back.fraction < 1.0 && far.length_squared() <= STEP_SQUARED
                {
                    obstacle.start = near.length();
                    obstacle.end = far.length();
                    if obstacle.end == 0.0 {
                        obstacle.end = GENERATION_STEP_SIZE;
                    }
                }
            }
            height += 1.0;
        }
        None
    }

    /// Whether none of the four spots diagonally next to `pos` has floor.
    fn is_overlapped(&self, pos: Vec3) -> bool {
        [(1.0, 1.0), (-1.0, 1.0), (1.0, -1.0), (-1.0, -1.0)]
            .into_iter()
            .all(|(x, y)| self.is_diagonal_overlapped(pos, x, y))
    }

    fn is_diagonal_overlapped(&self, pos: Vec3, x: f32, y: f32) -> bool {
        const HALF_SIZE: Vec3 = Vec3::splat(0.5);
        // The engine does not use its slope limit setting here.
        const MIN_NORMAL_Z: f32 = 0.7;

        let half_height = self.opts.hull.half_height;
        let sweep = |start, end| {
            let mask = MASK_NPCSOLID_BRUSHONLY;
            self.world
                .trace_hull(start, end, -HALF_SIZE, HALF_SIZE, mask, WALK)
        };
        let start = vec3(pos.x, pos.y, pos.z + half_height);
        let mut end = vec3(
            start.x + x * GENERATION_STEP_SIZE,
            start.y + y * GENERATION_STEP_SIZE,
            start.z,
        );
        let across = sweep(start, end);
        if across.start_solid || across.all_solid || across.fraction < 0.1 {
            return true;
        }
        // If the way across was cut short, this goes down at an angle.
        end.z -= half_height * 2.0;
        let down = sweep(across.endpos, end);
        down.start_solid || down.all_solid || down.fraction == 1.0 || down.normal.z < MIN_NORMAL_Z
    }

    /// Whether `pos` is hidden below a displacement. Those do not stop what
    /// comes from underneath, so go up and see if the way down is the same.
    fn is_under_displacement(&self, pos: Vec3) -> bool {
        let (world, opts) = (self.world, self.opts);
        if opts.displacement_test <= 0 {
            return false;
        }
        let top = vec3(pos.x, pos.y, pos.z + opts.displacement_test as f32);
        let up = trace(world, opts, pos, top, WALK);
        if up.fraction <= 0.0 {
            return false;
        }
        let down = trace(world, opts, up.endpos, pos, WALK);
        down.fraction < 1.0 && down.endpos.z > pos.z + opts.hull.step_height
    }

    fn add_node(&mut self, source: NodeId, dir: Dir, landing: Landing) {
        let Landing { pos, normal, .. } = landing;
        let id = self.nodes.find(pos).unwrap_or_else(|| {
            let on_displacement = landing.on_displacement;
            let new = self.nodes.add(pos, normal, Some(source), on_displacement);
            self.current = Some(new);
            new
        });
        self.connect(source, id, dir, landing.obstacle);

        // Spares looking the other way if the heights are about the same.
        let drop = self.nodes.get(source).pos.z - pos.z;
        if drop.abs() < TWO_WAY_HEIGHT {
            let Obstacle { height, start, end } = landing.obstacle;
            let back = Obstacle {
                height: if height > 0.0 {
                    (height + drop).max(0.0)
                } else {
                    height
                },
                start: GENERATION_STEP_SIZE - end,
                end: GENERATION_STEP_SIZE - start,
            };
            self.connect(id, source, dir.opposite(), back);
            self.nodes.get_mut(id).visited |= bit(dir.opposite());
        }

        // Known nodes are checked too: one that was started from has not been.
        self.check_crouch(id);
        let pos = self.nodes.get(id).pos;
        let by_cliff = |dir: &Dir| check_cliff(self.world, self.opts, pos, *dir, true);
        if Dir::ALL.iter().any(by_cliff) {
            self.nodes.get_mut(id).attributes |= NavAttr::CLIFF;
        }
    }

    fn connect(&mut self, from: NodeId, to: NodeId, dir: Dir, obstacle: Obstacle) {
        let (node, dir) = (self.nodes.get_mut(from), dir as usize);
        node.to[dir] = Some(to);
        node.obstacle_height[dir] = obstacle.height;
        node.obstacle_start[dir] = obstacle.start;
        node.obstacle_end[dir] = obstacle.end;
    }

    /// Looks for room to stand at each corner of the node.
    fn check_crouch(&mut self, id: NodeId) {
        let half_width = self.opts.hull.half_width;
        for (corner, x, y) in [
            (Corner::NorthWest, -half_width, -half_width),
            (Corner::NorthEast, half_width, -half_width),
            (Corner::SouthEast, half_width, half_width),
            (Corner::SouthWest, -half_width, half_width),
        ] {
            let outer = vec3(x, y, 0.0);
            let (mins, maxs) = (outer.min(Vec3::ZERO), outer.max(Vec3::ZERO));
            let room = self.find_room(self.nodes.get(id).pos, mins, maxs);

            let (node, corner) = (self.nodes.get_mut(id), corner as usize);
            node.ground_height_above[corner] = match room {
                Some((height, _)) => height,
                None => self.opts.hull.jump_crouch_height,
            };
            node.blocked[corner] |= room.is_none();
            if !matches!(room, Some((_, true))) {
                node.attributes = NavAttr::CROUCH;
                node.crouch[corner] = true;
            }
        }
    }

    /// The lowest height above `pos`, within a crouching jump, at which a
    /// crouching box fits, and whether a standing one fits there as well.
    fn find_room(&self, pos: Vec3, mins: Vec3, maxs: Vec3) -> Option<(f32, bool)> {
        let hull = &self.opts.hull;
        let fits = |at: Vec3, height: f32| {
            let maxs = vec3(maxs.x, maxs.y, height);
            let mask = MASK_NPCSOLID_BRUSHONLY;
            !self
                .world
                .trace_hull(at, at, mins, maxs, mask, WALK)
                .start_solid
        };
        let top = vec3(pos.x, pos.y, pos.z + hull.jump_crouch_height);
        let max_height = trace(self.world, self.opts, pos, top, WALK).endpos.z - pos.z;
        let mut height = 0.0;
        while height <= max_height {
            let at = vec3(pos.x, pos.y, pos.z + height);
            if fits(at, hull.crouch_height) {
                return Some((at.z - pos.z, fits(at, hull.height)));
            }
            height += 1.0;
        }
        None
    }
}

fn bit(dir: Dir) -> u8 {
    1 << dir as u8
}

pub(super) fn moved(pos: Vec3, dir: Dir, distance: f32) -> Vec3 {
    let mut moved = pos;
    match dir {
        Dir::North => moved.y -= distance,
        Dir::East => moved.x += distance,
        Dir::South => moved.y += distance,
        Dir::West => moved.x -= distance,
    }
    moved
}

/// Moves the thin box that generation traces with.
pub(super) fn trace(
    world: &World,
    opts: &GenOptions,
    start: Vec3,
    end: Vec3,
    filter: TraceFilter,
) -> Trace {
    let (mins, maxs) = (nav_trace_mins(), nav_trace_maxs(opts));
    world.trace_hull(start, end, mins, maxs, MASK_NPCSOLID_BRUSHONLY, filter)
}

/// Drops from `pos` to the floor. `false` if there is none within `z_limit`
/// or it is too steep. The trace is that of the drop.
pub(crate) fn stay_on_floor(
    world: &World,
    opts: &GenOptions,
    pos: Vec3,
    z_limit: f32,
) -> (bool, Trace) {
    let end = vec3(pos.x, pos.y, pos.z - z_limit);
    let drop = trace(world, opts, pos, end, WALK);
    let walkable = !drop.start_solid && drop.fraction < 1.0 && drop.normal.z >= opts.slope_limit;
    (walkable, drop)
}

/// Whether it is possible to walk from `start` to `end`, stepping up where
/// needed and ending on floor no more than `z_limit` below.
///
/// The trace is the last one that was made: if the walk succeeds, that is the
/// drop to the floor at `end`.
pub(crate) fn trace_adjacent_node(
    world: &World,
    opts: &GenOptions,
    start: Vec3,
    end: Vec3,
    z_limit: f32,
) -> (bool, Trace) {
    /// Moving less than this after a step up is no progress.
    const MIN_DISTANCE: f32 = 1.0;

    let (mut start, mut end, mut z_limit) = (start, end, z_limit);
    let mut stepped_up = false;
    loop {
        let forward = trace(world, opts, start, end, WALK);
        if forward.start_solid {
            return (false, forward);
        }
        let reached = forward.endpos;
        if end.x == reached.x && end.y == reached.y {
            return stay_on_floor(world, opts, reached, z_limit);
        }
        let progress = (start.truncate() - reached.truncate()).length_squared();
        if stepped_up && progress < MIN_DISTANCE * MIN_DISTANCE {
            return (false, forward);
        }
        let (walkable, floor) = stay_on_floor(world, opts, reached, z_limit);
        if !walkable {
            return (false, floor);
        }

        // Something is in the way, so step up and go on from there.
        let above = floor.endpos + vec3(0.0, 0.0, opts.hull.step_height);
        start = trace(world, opts, floor.endpos, above, WALK).endpos;
        end.z = start.z;
        // The engine applies the caller's limit only before the first step up.
        z_limit = opts.hull.death_drop;
        stepped_up = true;
    }
}

/// Whether going from `pos` toward `dir` leads over a cliff.
///
/// The engine has this switched off: it always answers no, so no node or area
/// is ever marked as being by a cliff.
pub(crate) fn check_cliff(
    _world: &World,
    _opts: &GenOptions,
    _pos: Vec3,
    _dir: Dir,
    _exhaustive: bool,
) -> bool {
    false
}

/// The height and normal of the highest ground below `pos`, or up to 100 above
/// it, that has half a player's height of room. If nothing is below, this is a
/// point far down.
///
/// `None` means that there is no such ground: everything there is solid, or no
/// surface up to 100 above has the room. Where the engine goes on
/// regardless, it does so with a height of 0 and a normal that points up.
pub(crate) fn get_ground_height(
    world: &World,
    opts: &GenOptions,
    pos: Vec3,
) -> Option<(f32, Vec3)> {
    const MAX_ABOVE: f32 = 100.0;
    let half_height = opts.hull.half_height;
    // The engine adds these as doubles and rounds once.
    let raised = |z: f32| (f64::from(z) + f64::from(half_height) + 1e-3) as f32;

    let mut to = vec3(pos.x, pos.y, pos.z - 10000.0);
    let mut from = vec3(pos.x, pos.y, raised(pos.z));
    while to.z - pos.z < MAX_ABOVE {
        let down = world.trace_line(from, to, MASK_NPCSOLID_BRUSHONLY, TraceFilter::Ground);
        let has_room = down.fraction == 1.0 || from.z - down.endpos.z >= half_height;
        if !down.start_solid && has_room {
            let normal = if down.normal == Vec3::ZERO {
                Vec3::Z
            } else {
                down.normal
            };
            return Some((down.endpos.z, normal));
        }
        to.z = if down.start_solid {
            from.z
        } else {
            down.endpos.z
        };
        let next = raised(to.z);
        // Coordinates too large to add to would repeat this forever.
        if down.start_solid && next == from.z {
            return None;
        }
        from.z = next;
    }
    None
}

#[cfg(test)]
mod tests {
    use glam::vec2;

    use super::*;
    use crate::bsp::MapBuilder;
    use crate::collision::CONTENTS_SOLID;
    use crate::gen::node::Node;
    use crate::gen::seed::{find_ground_for_node, find_seeds};
    use crate::gen::test_support::load;
    use crate::testmaps::{empty_room, flat_room, low_ceiling, ramp_room, two_levels};

    /// Samples from `seeds` and `ladder_ends` until nothing is left.
    fn explore(world: &World, seeds: Vec<Seed>, ladder_ends: Vec<(Vec3, Dir)>) -> NodeStore {
        let opts = GenOptions::default();
        let mut sampler = Sampler::new(world, &opts, seeds, ladder_ends);
        while sampler.step() {}
        sampler.into_nodes()
    }

    /// The map with the seed that its own spawn gives.
    fn load_with_seeds(map: MapBuilder) -> (World, Vec<Seed>) {
        let (bsp, world) = load(map);
        let seeds = find_seeds(&world, &bsp.entities, &GenOptions::default()).seeds;
        (world, seeds)
    }

    /// Samples from the map's own spawn.
    fn sample(map: MapBuilder) -> NodeStore {
        let (world, seeds) = load_with_seeds(map);
        explore(&world, seeds, Vec::new())
    }

    fn seed_at(world: &World, x: f32, y: f32) -> Seed {
        let ground = find_ground_for_node(world, &GenOptions::default(), vec3(x, y, 1.0));
        let (pos, normal) = ground.expect("the spot is not solid");
        Seed { pos, normal }
    }

    /// Every node, oldest first.
    fn all(nodes: &NodeStore) -> Vec<&Node> {
        (0..nodes.len() as u32)
            .map(|i| nodes.get(NodeId(i)))
            .collect()
    }

    fn node_at(nodes: &NodeStore, x: f32, y: f32, z: f32) -> &Node {
        nodes.get(nodes.find(vec3(x, y, z)).expect("a node is there"))
    }

    fn is_marked_crouch(node: &Node) -> bool {
        node.attributes.contains(NavAttr::CROUCH)
    }

    /// A room whose east wall has a gap 100 wide, and what lies beyond is left
    /// to the caller. The floor ends at x = 200, the outer face of the gap is
    /// at x = 216.
    fn room_with_a_gap() -> MapBuilder {
        [
            (vec3(-216., -216., -16.), vec3(200., 216., 0.)),
            (vec3(-216., -216., 0.), vec3(-200., 216., 256.)),
            (vec3(-200., -216., 0.), vec3(200., -200., 256.)),
            (vec3(-200., 200., 0.), vec3(200., 216., 256.)),
            (vec3(200., -216., 0.), vec3(216., -50., 256.)),
            (vec3(200., 50., 0.), vec3(216., 216., 256.)),
        ]
        .into_iter()
        .fold(MapBuilder::new(), |map, (mins, maxs)| {
            map.solid_box(mins, maxs)
        })
        .entity(&[("classname", "info_player_start"), ("origin", "0 0 1")])
    }

    /// The gap leads to another piece of floor.
    fn room_with_a_yard(surface_flags: u32) -> MapBuilder {
        let (mins, maxs) = (vec3(200., -100., -16.), vec3(400., 100., 0.));
        room_with_a_gap().box_with(mins, maxs, CONTENTS_SOLID, surface_flags)
    }

    const FLAT: [f32; 25] = [0.0; 25];

    /// The corners of a level displacement that faces up.
    fn quad(mins: Vec3, maxs: Vec3) -> [Vec3; 4] {
        [
            mins,
            vec3(mins.x, maxs.y, mins.z),
            maxs,
            vec3(maxs.x, mins.y, mins.z),
        ]
    }

    // From x = 175 the box is stopped by the wall at 199.52, short of the grid
    // position at 200. Stepping up gains nothing, and the wall is higher than
    // anything that can be climbed. That leaves 15 positions along each axis.
    #[test]
    fn flat_room_fills_the_grid_short_of_the_walls() {
        let n = sample(flat_room());
        assert_eq!(n.len(), 225);
        assert!(all(&n).iter().all(|n| {
            let p = n.pos;
            p.x.abs() <= 175.0
                && p.y.abs() <= 175.0
                && p.x % 25.0 == 0.0
                && p.y % 25.0 == 0.0
                && p.z.abs() < 0.1
                && n.normal == Vec3::Z
                && !n.on_displacement
                && n.attributes.is_empty()
        }));
    }

    #[test]
    fn nodes_beside_a_wall_have_no_link_into_it() {
        let n = sample(flat_room());
        let beside = node_at(&n, 175.0, 0.0, 0.0);
        assert_eq!(beside.to[Dir::East as usize], None);
        assert_eq!(beside.visited, 0b1111);
        let linked = |dir: Dir| beside.to[dir as usize].map(|id| n.get(id).pos.truncate());
        assert_eq!(linked(Dir::North), Some(vec2(175.0, -25.0)));
        assert_eq!(linked(Dir::South), Some(vec2(175.0, 25.0)));
        assert_eq!(linked(Dir::West), Some(vec2(150.0, 0.0)));
    }

    #[test]
    fn interior_nodes_are_linked_both_ways() {
        let n = sample(flat_room());
        let middle = n.find(Vec3::ZERO).unwrap();
        for (dir, x, y) in [
            (Dir::North, 0.0, -25.0),
            (Dir::East, 25.0, 0.0),
            (Dir::South, 0.0, 25.0),
            (Dir::West, -25.0, 0.0),
        ] {
            let there = n.get(middle).to[dir as usize].expect("linked");
            assert_eq!(n.get(there).pos.truncate(), vec2(x, y));
            assert_eq!(n.get(there).to[dir.opposite() as usize], Some(middle));
        }
        for node in all(&n) {
            assert_eq!(node.obstacle_height, [0.0; 4]);
        }
    }

    // Each new node is explored at once, trying north first, so the walk runs
    // to the north wall, then east along it, then back south by the east wall.
    #[test]
    fn first_node_is_the_seed_and_order_is_depth_first_north() {
        let n = sample(flat_room());
        let north = (0..=7).map(|i| (-100.0, -25.0 * i as f32));
        let east = (1..=11).map(|i| (-100.0 + 25.0 * i as f32, -175.0));
        let south = (1..=14).map(|i| (175.0, -175.0 + 25.0 * i as f32));
        let expected: Vec<_> = north.chain(east).chain(south).collect();
        let created: Vec<_> = all(&n).iter().map(|n| (n.pos.x, n.pos.y)).collect();
        assert_eq!(created[..expected.len()], expected);
        assert_eq!(n.get(NodeId(0)).parent, None);
        for i in 1..expected.len() as u32 {
            assert_eq!(n.get(NodeId(i)).parent, Some(NodeId(i - 1)));
        }
    }

    #[test]
    fn a_step_tries_one_direction() {
        let (_, world) = load(empty_room());
        let opts = GenOptions::default();
        let mut s = Sampler::new(&world, &opts, vec![seed_at(&world, 0.0, 0.0)], Vec::new());
        assert!(s.nodes().is_empty());
        // The seed itself and the node to its north, which need not look back.
        assert!(s.step());
        assert_eq!(s.nodes().len(), 2);
        assert_eq!(s.nodes().get(NodeId(0)).visited, bit(Dir::North));
        assert_eq!(s.nodes().get(NodeId(1)).visited, bit(Dir::South));
        assert!(s.step());
        assert_eq!(s.nodes().len(), 3);
    }

    #[test]
    fn without_seeds_the_first_step_is_the_last() {
        let (_, world) = load(empty_room());
        let opts = GenOptions::default();
        let mut s = Sampler::new(&world, &opts, Vec::new(), Vec::new());
        assert!(!s.step());
        assert!(s.nodes().is_empty());
    }

    #[test]
    fn sampling_is_deterministic() {
        let (world, seeds) = load_with_seeds(two_levels(100.0));
        let run = || explore(&world, seeds.clone(), Vec::new());
        let (a, b) = (run(), run());
        assert_eq!(a.len(), b.len());
        for (a, b) in all(&a).into_iter().zip(all(&b)) {
            assert_eq!((a.pos, a.normal), (b.pos, b.normal));
            assert_eq!((a.to, a.parent, a.visited), (b.to, b.parent, b.visited));
            assert_eq!(a.obstacle_height, b.obstacle_height);
            assert_eq!(a.obstacle_start, b.obstacle_start);
            assert_eq!(a.obstacle_end, b.obstacle_end);
            assert_eq!((a.covered, a.area), (b.covered, b.area));
            assert_eq!((a.crouch, a.blocked), (b.crouch, b.blocked));
            assert_eq!(a.attributes, b.attributes);
            assert_eq!(a.ground_height_above, b.ground_height_above);
            assert_eq!(a.on_displacement, b.on_displacement);
        }
    }

    #[test]
    fn a_seed_in_mid_air_is_explored_like_any_other() {
        let (_, world) = load(empty_room());
        let seed = Seed {
            pos: vec3(5000.0, 5000.0, -400.0),
            normal: Vec3::ZERO,
        };
        let n = explore(&world, vec![seed], Vec::new());
        assert_eq!(n.len(), 1);
        assert_eq!(n.get(NodeId(0)).pos, seed.pos);
        assert_eq!(n.get(NodeId(0)).visited, 0b1111);
    }

    // The engine tries only one seed at a time, and takes a seed that is
    // covered already for the end of the list.
    #[test]
    fn a_seed_that_is_covered_already_ends_sampling() {
        let (_, world) = load(two_levels(250.0));
        let floor = seed_at(&world, -100.0, 0.0);
        let covered = seed_at(&world, -50.0, 0.0);
        let on_top = Seed {
            pos: vec3(100.0, 0.0, 250.03),
            normal: Vec3::Z,
        };
        let reaches_top = |seeds| {
            let n = explore(&world, seeds, Vec::new());
            all(&n).iter().any(|n| n.pos.z > 200.0)
        };
        assert!(reaches_top(vec![floor, on_top]));
        assert!(!reaches_top(vec![floor, covered, on_top]));

        // With seeds everywhere this would leave out nearly all of them.
        let opts = GenOptions {
            seed_all_walkable: true,
            ..GenOptions::default()
        };
        let seeds = vec![floor, covered, covered, on_top];
        let mut sampler = Sampler::new(&world, &opts, seeds, Vec::new());
        while sampler.step() {}
        assert!(all(sampler.nodes()).iter().any(|n| n.pos.z > 200.0));
    }

    #[test]
    fn step_of_18_is_walked_up() {
        let n = sample(two_levels(18.0));
        assert_eq!(n.len(), 225);
        let edge = node_at(&n, -25.0, 0.0, 0.0);
        let up = edge.to[Dir::East as usize].expect("linked");
        assert!((n.get(up).pos.z - 18.0).abs() < 0.1);
        assert_eq!(n.get(up).to[Dir::West as usize], n.find(edge.pos));
        assert_eq!(edge.obstacle_height, [0.0; 4]);
    }

    #[test]
    fn ledge_of_100_is_reached_by_climbing() {
        let n = sample(two_levels(100.0));
        let edge = node_at(&n, -25.0, 0.0, 0.0);
        let up = edge.to[Dir::East as usize].expect("linked");
        assert!((n.get(up).pos.z - 100.0).abs() < 0.1);
        // The climb is no more than the difference in height.
        assert_eq!(edge.obstacle_height[Dir::East as usize], 0.0);
        // Dropping down again is a link of its own.
        assert_eq!(n.get(up).to[Dir::West as usize], n.find(edge.pos));
        assert!(all(&n).iter().any(|n| n.pos.x == 175.0 && n.pos.z > 99.0));
    }

    #[test]
    fn ledge_of_250_is_not_reached() {
        let n = sample(two_levels(250.0));
        // x from -175 to -25, y from -175 to 175.
        assert_eq!(n.len(), 7 * 15);
        assert!(all(&n).iter().all(|n| n.pos.z < 1.0));
    }

    // The platform is 8 x 15 nodes and the floor beside it 7 x 15. The walls
    // are 256 high, so from 56 up they can just be climbed. On a wall, only the
    // two nodes next to a corner of the room have floor diagonally next to
    // them, which makes four at the platform's two corners.
    #[test]
    fn climbs_of_up_to_200_are_made() {
        assert_eq!(sample(two_levels(55.0)).len(), 225);
        let n = sample(two_levels(56.0));
        assert_eq!(n.len(), 225 + 4);
        for (x, y) in [(175., 200.), (200., 175.), (175., -200.), (200., -175.)] {
            node_at(&n, x, y, 256.0);
        }
    }

    // Under a slab at 60 a fence of the same height leaves no way across. The
    // slab's top at 76 is low enough to climb to, but the slab itself is in the
    // way up. That leaves x from -175 to 0.
    #[test]
    fn a_climb_needs_headroom() {
        let map = flat_room()
            .solid_box(vec3(-200., -200., 60.), vec3(200., 200., 76.))
            .solid_box(vec3(10., -200., 0.), vec3(14., 200., 60.));
        let n = sample(map);
        assert_eq!(n.len(), 8 * 15);
        // The seed is only checked once a neighbour links to it.
        for node in all(&n) {
            assert!(is_marked_crouch(node) && node.crouch == [true; 4]);
        }
    }

    /// Checks the links between the nodes at x and x + 25 in every row, given
    /// what is in the way going east. Pairs are for the western and the eastern
    /// node; `felt` is where the obstacle begins and ends.
    fn assert_obstacle(n: &NodeStore, x: f32, z: (f32, f32), height: (f32, f32), felt: (f32, f32)) {
        for row in -7..=7 {
            let y = 25.0 * row as f32;
            let west = node_at(n, x, y, z.0);
            let east = node_at(n, x + 25.0, y, z.1);
            for (node, dir, height, start, end) in [
                (west, Dir::East, height.0, felt.0, felt.1),
                (east, Dir::West, height.1, 25.0 - felt.1, 25.0 - felt.0),
            ] {
                let d = dir as usize;
                assert!(node.to[d].is_some(), "{dir:?} at {y}");
                assert!(
                    (node.obstacle_height[d] - height).abs() < 1e-3,
                    "{dir:?} at {y}"
                );
                assert!((node.obstacle_start[d] - start).abs() < 1e-3);
                assert!((node.obstacle_end[d] - end).abs() < 1e-3);
            }
        }
    }

    // The box is 0.45 ahead of its position on either side and stops 1/32
    // short, so an obstacle from 10 to 14 is felt from 9.51875 to 14.48125.
    // Nodes are 1/32 above the floor, so climbing exactly its height is enough.
    const FELT: (f32, f32) = (9.51875, 14.48125);

    #[test]
    fn obstacles_between_two_nodes_are_remembered() {
        // The lower one is within a jump, but too high to walk over.
        for height in [30.0, 50.0] {
            let map = flat_room().solid_box(vec3(10., -200., 0.), vec3(14., 200., height));
            let n = sample(map);
            assert_eq!(n.len(), 225);
            assert_obstacle(&n, 0.0, (0.0, 0.0), (height, height), FELT);
        }
    }

    // A kerb from 6 to 18 with a narrower fence on it.
    #[test]
    fn an_obstacle_is_measured_at_its_top() {
        let map = flat_room()
            .solid_box(vec3(6., -200., 0.), vec3(18., 200., 30.))
            .solid_box(vec3(10., -200., 30.), vec3(14., 200., 60.));
        assert_obstacle(&sample(map), 0.0, (0.0, 0.0), (60.0, 60.0), FELT);
    }

    // The fence is 80 above the floor and 50 above the platform. It is 11 to 15
    // from the nodes at x = -25.
    #[test]
    fn an_obstacle_is_lower_seen_from_higher_ground() {
        let map = two_levels(30.0).solid_box(vec3(-14., -200., 0.), vec3(-10., 200., 80.));
        let felt = (FELT.0 + 1.0, FELT.1 + 1.0);
        assert_obstacle(&sample(map), -25.0, (0.0, 30.0), (80.0, 50.0), felt);
    }

    #[test]
    fn only_nodes_of_similar_height_are_linked_back_unseen() {
        /// The first node on the platform, as it is when it is added.
        fn first_up(step: f32) -> Node {
            let (world, seeds) = load_with_seeds(two_levels(step));
            let opts = GenOptions::default();
            let mut s = Sampler::new(&world, &opts, seeds, Vec::new());
            loop {
                assert!(s.step(), "the platform is reached");
                let newest = s.nodes().iter_newest_first().next().unwrap();
                if s.nodes().get(newest).pos.x == 0.0 {
                    return s.nodes().get(newest).clone();
                }
            }
        }
        let near = first_up(40.0);
        assert_eq!(near.visited, bit(Dir::West));
        assert_eq!(near.to[Dir::West as usize], near.parent);
        let far = first_up(60.0);
        assert_eq!((far.visited, far.to), (0, [None; 4]));
    }

    // At y = 100 the box's uphill edge is 75.45 along the ramp, which is 43.6
    // high there. From y = 175, 86.9 up, the wall tops at the ramp's two
    // corners can be climbed to, as in `climbs_of_up_to_200_are_made`.
    #[test]
    fn gentle_ramp_is_sampled_and_steep_ramp_is_not() {
        let gentle = sample(ramp_room(0.866));
        assert_eq!(gentle.len(), 225 + 4);
        let on_ramp = node_at(&gentle, 50.0, 100.0, 43.6);
        assert!((on_ramp.pos.z - 43.6).abs() < 0.1);
        assert!((on_ramp.normal.z - 0.866).abs() < 1e-3);
        // Only y from -175 to 0 is left, not even the foot at y = 25.
        let steep = sample(ramp_room(0.6));
        assert_eq!(steep.len(), 15 * 8);
        assert!(all(&steep).iter().all(|n| n.pos.y <= 0.0));
    }

    // A small wedge under the node at (100, 0). It is low enough to step onto
    // from every side, so only its slope keeps the node out.
    #[test]
    fn one_steep_spot_leaves_one_node_out() {
        let sides = |normal_z: f32| {
            let slope = vec3(-(1.0 - normal_z * normal_z).sqrt(), 0.0, normal_z);
            [
                (slope, slope.x * 95.0),
                (Vec3::NEG_Z, 0.0),
                (Vec3::X, 105.0),
                (Vec3::Y, 5.0),
                (Vec3::NEG_Y, 5.0),
            ]
        };
        let with_wedge = |normal_z| sample(flat_room().brush(&sides(normal_z), CONTENTS_SOLID));
        let steep = with_wedge(0.6);
        assert_eq!(steep.len(), 224);
        assert_eq!(steep.find(vec3(100.0, 0.0, 7.0)), None);
        assert_eq!(with_wedge(0.8).len(), 225);
    }

    // Beyond a kerb that has to be stepped over, the ground is 100 lower. The
    // limit of 50 only counts for the first drop, which is at the kerb.
    #[test]
    fn the_drop_limit_counts_before_the_first_step_up() {
        let reached = |kerb: bool, z_limit| {
            let mut map = MapBuilder::new()
                .solid_box(vec3(-50., -50., -116.), vec3(14., 50., 0.))
                .solid_box(vec3(14., -50., -116.), vec3(50., 50., -100.));
            if kerb {
                map = map.solid_box(vec3(10., -50., 0.), vec3(14., 50., 15.));
            }
            let (_, world) = load(map);
            let (start, end) = (vec3(0., 0., 0.03125), vec3(25., 0., 0.03125));
            let opts = GenOptions::default();
            let (walkable, last) = trace_adjacent_node(&world, &opts, start, end, z_limit);
            walkable.then_some(last.endpos.z.round())
        };
        assert_eq!(reached(false, 50.0), None);
        assert_eq!(reached(false, 150.0), Some(-100.0));
        assert_eq!(reached(true, 50.0), Some(-100.0));
    }

    // Room is looked for 16 to each side, so nodes a step away from the
    // ceiling's edge are clear of it.
    #[test]
    fn ceiling_at_60_marks_crouch_nodes() {
        let n = sample(low_ceiling(60.0));
        assert_eq!(n.len(), 225);
        assert!(all(&n)
            .iter()
            .all(|n| is_marked_crouch(n) == (n.pos.x >= 0.0)));
        assert_eq!(node_at(&n, 25., 0., 0.).crouch, [true; 4]);
        // The western corners only touch the slab, which counts as solid when
        // the box does not move.
        let edge = node_at(&n, 0., 0., 0.);
        assert_eq!(edge.crouch, [true; 4]);
        assert_eq!(edge.blocked, [false; 4]);
        assert_eq!(edge.ground_height_above, [0.0; 4]);
    }

    // The slab's top is 56 up, so it is climbed onto. Only the space under it
    // is out of reach.
    #[test]
    fn ceiling_at_40_blocks_sampling() {
        let n = sample(low_ceiling(40.0));
        let nodes = all(&n);
        assert!(!nodes.iter().any(|n| n.pos.x >= 0.0 && n.pos.z < 40.0));
        assert!(nodes
            .iter()
            .any(|n| n.pos.x == 100.0 && (n.pos.z - 56.0).abs() < 0.1));
    }

    // A crate 30 high beside the node: that corner's best ground is on top.
    #[test]
    fn corners_know_the_height_of_what_stands_there() {
        let map = flat_room().solid_box(vec3(5., 5., 0.), vec3(15., 15., 30.));
        let n = sample(map);
        let node = node_at(&n, 0., 0., 0.);
        assert!((29.0..=31.0).contains(&node.ground_height_above[Corner::SouthEast as usize]));
        assert_eq!(node.crouch, [false; 4]);
        assert_eq!(node.blocked, [false; 4]);

        // One that is too high to jump onto blocks its corner.
        let map = flat_room().solid_box(vec3(5., 5., 0.), vec3(15., 15., 90.));
        let n = sample(map);
        let node = node_at(&n, 0., 0., 0.);
        assert_eq!(node.ground_height_above, [0., 0., 64., 0.]);
        assert_eq!(node.blocked, [false, false, true, false]);
        assert_eq!(node.crouch, [false, false, true, false]);
        assert!(is_marked_crouch(node));
    }

    #[test]
    fn sky_surface_is_not_walked() {
        let beyond = |flags| {
            let n = sample(room_with_a_yard(flags));
            all(&n).iter().any(|n| n.pos.x > 200.0)
        };
        assert!(beyond(0));
        assert!(!beyond(SURF_SKY));
        assert!(!beyond(SURF_SKY2D));
    }

    #[test]
    fn door_is_walked_through_and_func_wall_is_not() {
        let plug = (vec3(200., -50., 0.), vec3(216., 50., 256.), CONTENTS_SOLID);
        let beyond = |class| {
            let map = room_with_a_yard(0).brush_entity(&[("classname", class)], &[plug]);
            all(&sample(map)).iter().any(|n| n.pos.x > 216.0)
        };
        assert!(beyond("func_door"));
        assert!(!beyond("func_wall"));
    }

    #[test]
    fn sampling_a_displacement_marks_nodes() {
        let yard = quad(vec3(200., -100., 0.), vec3(400., 100., 0.));
        let n = sample(room_with_a_gap().displacement(yard, 2, &FLAT));
        let nodes = all(&n);
        assert!(nodes.iter().any(|n| n.pos.x > 200.0));
        assert!(nodes
            .iter()
            .filter(|n| n.pos.x != 200.0)
            .all(|n| n.on_displacement == (n.pos.x > 200.0)));
    }

    // After a climb the engine still looks at what the failed walk hit last,
    // here the side of the platform, not at the ground it climbed to.
    #[test]
    fn a_climbed_node_takes_its_surface_from_the_failed_walk() {
        let cover = quad(vec3(0., -200., 104.), vec3(200., 200., 104.));
        let map = two_levels(100.0).displacement(cover, 2, &FLAT);
        let n = sample(map);
        let high: Vec<_> = all(&n)
            .into_iter()
            .filter(|n| n.pos.z > 103.0 && n.pos.z < 105.0)
            .collect();
        let climbed = |node: &&Node| node.parent.is_some_and(|p| n.get(p).pos.z < 1.0);
        let (climbed, walked): (Vec<_>, Vec<_>) = high.into_iter().partition(climbed);
        assert_eq!((climbed.len(), climbed[0].on_displacement), (1, false));
        assert!(walked.len() > 50 && walked.iter().all(|n| n.on_displacement));
    }

    #[test]
    fn ground_hidden_under_a_displacement_is_left_out() {
        let above = quad(vec3(0., -200., 100.), vec3(200., 200., 100.));
        let (world, seeds) = load_with_seeds(flat_room().displacement(above, 2, &FLAT));
        let under = |displacement_test| {
            let opts = GenOptions {
                displacement_test,
                ..GenOptions::default()
            };
            let mut s = Sampler::new(&world, &opts, seeds.clone(), Vec::new());
            while s.step() {}
            let n = s.into_nodes();
            n.find(vec3(100.0, 0.0, 0.0)).is_some()
        };
        assert!(!under(10000));
        assert!(under(0));
    }

    // Nodes on a beam 20 wide would have no floor diagonally next to them.
    #[test]
    fn a_narrow_beam_is_not_sampled() {
        let beam = |half_width: f32| {
            let (mins, maxs) = (vec3(-100., -half_width, -16.), vec3(100., half_width, 0.));
            let (_, world) = load(MapBuilder::new().solid_box(mins, maxs));
            explore(&world, vec![seed_at(&world, 0.0, 0.0)], Vec::new()).len()
        };
        // Only the seed, which is not checked.
        assert_eq!(beam(10.0), 1);
        assert!(beam(30.0) > 1);
    }

    #[test]
    fn ladder_ends_are_tried_after_the_seeds() {
        let (world, seeds) = load_with_seeds(two_levels(250.0));
        let ends = vec![
            (vec3(-5.0, 0.0, 0.0), Dir::West),
            (vec3(-5.0, 0.0, 250.0), Dir::West),
        ];
        let n = explore(&world, seeds, ends);
        let nodes = all(&n);
        let floor = 7 * 15;
        assert!(nodes[..floor].iter().all(|n| n.pos.z < 1.0));
        // The spot in front of the ladder drops to the floor, which is known,
        // and so does the one to the north. The one to the east is on top.
        let top = nodes[floor];
        assert_eq!(top.pos.truncate(), vec2(0.0, 0.0));
        assert!((top.pos.z - 250.0).abs() < 0.1);
        assert_eq!((top.normal, top.parent), (Vec3::Z, None));
        assert!(nodes.iter().any(|n| n.pos.x == 175.0 && n.pos.z > 249.0));
    }

    // The spots around the ladder that are west of the partition are known.
    // The first one that is not is a step to the east, behind the partition.
    // Unlike walking, this search is stopped by doors.
    #[test]
    fn ladder_ends_are_not_searched_through_walls_or_doors() {
        let partition = (vec3(4., -200., 0.), vec3(8., 200., 256.), CONTENTS_SOLID);
        let search = |class: Option<&str>| {
            let map = match class {
                Some(class) => empty_room().brush_entity(&[("classname", class)], &[partition]),
                None => empty_room(),
            };
            let (_, world) = load(map);
            let opts = GenOptions::default();
            let mut s = Sampler::new(&world, &opts, Vec::new(), Vec::new());
            for (x, y) in [(0., 0.), (0., -25.), (0., 25.), (-25., 0.)]
                .into_iter()
                .chain([(0., -50.), (0., 50.), (-50., 0.)])
            {
                let ground = seed_at(&world, x, y);
                s.nodes.add(ground.pos, ground.normal, None, false);
            }
            // The search is centred 16 in front of this, at x = -11.
            let found = s.search_ladder_end(vec3(5.0, 0.0, 1.0), Dir::West);
            found.map(|(pos, _)| pos.truncate())
        };
        assert_eq!(search(None), Some(vec2(25.0, 0.0)));
        assert_eq!(search(Some("func_wall")), None);
        assert_eq!(search(Some("func_door")), None);
    }

    #[test]
    fn a_ladder_end_alone_starts_sampling() {
        let (_, world) = load(empty_room());
        let end = (vec3(100.0, 0.0, 1.0), Dir::West);
        let n = explore(&world, Vec::new(), vec![end]);
        assert_eq!(n.len(), 225);
        // 16 in front of the ladder is x = 84, which snaps to 75.
        assert_eq!(n.get(NodeId(0)).pos.truncate(), vec2(75.0, 0.0));
    }

    fn ground(map: MapBuilder, pos: Vec3) -> Option<(f32, Vec3)> {
        get_ground_height(&load(map).1, &GenOptions::default(), pos)
    }

    #[test]
    fn ground_height_is_the_nearest_ground_with_headroom() {
        let near = |got: Option<(f32, Vec3)>, z: f32| {
            let (height, normal) = got.expect("there is ground");
            assert!((height - z).abs() < 0.1, "{height} is not {z}");
            assert_eq!(normal, Vec3::Z);
        };
        near(ground(empty_room(), vec3(50., 50., 80.)), 0.0);
        // From just inside the floor.
        near(ground(empty_room(), vec3(50., 50., -10.)), 0.0);
        // Up through a shelf that is too close, onto it.
        near(ground(low_ceiling(20.0), vec3(50., 50., 0.)), 36.0);
        // Over the void, a point far below.
        near(ground(empty_room(), vec3(900., 0., 0.)), -10000.0);
    }

    #[test]
    fn ground_height_gives_up_deep_inside_something() {
        let map = MapBuilder::new().solid_box(vec3(-50., -50., -10.), vec3(50., 50., 900.));
        assert_eq!(ground(map, Vec3::ZERO), None);
        // So far up that adding to the height changes nothing.
        let high = vec3(0.0, 0.0, 1e10);
        let map = MapBuilder::new().solid_box(vec3(-50., -50., -10.), vec3(50., 50., 1e11));
        assert_eq!(ground(map, high), None);
    }

    // The engine never takes a breakable for ground, not even one that cannot
    // be broken, though other traces are stopped by it.
    #[test]
    fn ground_height_ignores_every_breakable() {
        let lid = (vec3(0., 0., 50.), vec3(100., 100., 60.), CONTENTS_SOLID);
        let height = |class| {
            let map = empty_room().brush_entity(&[("classname", class)], &[lid]);
            ground(map, vec3(50., 50., 80.)).unwrap().0
        };
        assert!(height("func_breakable") < 1.0);
        assert!(height("func_door") < 1.0);
        assert!(height("func_wall") > 59.0);
    }
}
