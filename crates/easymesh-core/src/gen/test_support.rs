//! What the tests of the generation steps share.

use glam::{vec3, Vec3};

use super::seed::find_ground_for_node;
use super::*;
use crate::bsp::{Bsp, MapBuilder};
use crate::collision::{SolidOptions, World};
use crate::nav::{Dir, NavAttr, NavLadder};
use crate::testmaps::{
    empty_room, fence, flat_room, ladder_room, low_ceiling, platform_room, ramp_room, staircase,
    two_levels,
};

pub fn load(map: MapBuilder) -> (Bsp, World) {
    let bsp = Bsp::parse(&map.build()).expect("built map parses");
    let world = World::from_bsp(&bsp, &SolidOptions::default());
    (bsp, world)
}

/// `incoming` holds exactly the links that are not returned.
pub fn assert_links_consistent(s: &AreaStore) {
    let ids = s.ids();
    for &a in &ids {
        for d in Dir::ALL {
            let (out, back) = (d as usize, d.opposite() as usize);
            for list in [&s.get(a).connect[out], &s.get(a).incoming[out]] {
                let mut unique = list.clone();
                unique.sort_unstable();
                unique.dedup();
                assert_eq!(unique.len(), list.len(), "repeats in {list:?}");
                assert!(list.iter().all(|id| *id != a && ids.contains(id)));
            }
            for &b in &ids {
                let one_way =
                    s.get(a).connect[out].contains(&b) && !s.get(b).connect[back].contains(&a);
                let listed = s.get(b).incoming[back].contains(&a);
                assert_eq!(one_way, listed, "{a} -> {b} {d:?}");
            }
        }
    }
}

/// Runs some of `PASSES` that need no ladders.
pub fn run_passes(
    passes: &[Pass],
    world: &World,
    nodes: &mut NodeStore,
    areas: &mut AreaStore,
    opts: &GenOptions,
) {
    let mut draft = Draft {
        nodes: std::mem::take(nodes),
        areas: std::mem::take(areas),
        ladders: Vec::new(),
    };
    for pass in passes {
        pass.run(&mut draft, world, opts, &mut || false).unwrap();
    }
    (*nodes, *areas) = (draft.nodes, draft.areas);
}

/// A map with what has been made from it so far.
pub struct Generated {
    pub world: World,
    pub nodes: NodeStore,
    pub areas: AreaStore,
    pub ladders: Vec<NavLadder>,
}

impl Generated {
    /// Samples from the map's own spawn, or from `spots` if there are any, and
    /// goes on until the areas are merged.
    pub fn merged(map: MapBuilder, spots: &[Vec3], opts: &GenOptions) -> Generated {
        let (bsp, world) = load(map);
        let seed_at = |&spot: &Vec3| {
            let (pos, normal) = find_ground_for_node(&world, opts, spot).expect("ground");
            Seed { pos, normal }
        };
        let seeds = if spots.is_empty() {
            find_seeds(&world, &bsp.entities, opts).seeds
        } else {
            spots.iter().map(seed_at).collect()
        };
        let mut draft = Draft::sample(
            &world,
            &bsp.entities,
            opts,
            seeds,
            MAX_NODES,
            &mut NoControl,
        )
        .expect("nothing cancels");
        for pass in &PASSES[..MERGED] {
            pass.run(&mut draft, &world, opts, &mut || false).unwrap();
        }
        let Draft {
            nodes,
            areas,
            ladders,
        } = draft;
        Generated {
            world,
            nodes,
            areas,
            ladders,
        }
    }

    /// The passes after merging. The links are checked after each of them.
    pub fn refine(&mut self, opts: &GenOptions) {
        let mut draft = Draft {
            nodes: std::mem::take(&mut self.nodes),
            areas: std::mem::take(&mut self.areas),
            ladders: std::mem::take(&mut self.ladders),
        };
        for pass in &PASSES[MERGED..] {
            pass.run(&mut draft, &self.world, opts, &mut || false)
                .unwrap();
            assert_links_consistent(&draft.areas);
        }
        self.nodes = draft.nodes;
        self.areas = draft.areas;
        self.ladders = draft.ladders;
    }
}

pub fn refined_with(map: MapBuilder, spots: &[Vec3], opts: &GenOptions) -> AreaStore {
    let mut made = Generated::merged(map, spots, opts);
    made.refine(opts);
    made.areas
}

pub fn refined(map: MapBuilder) -> AreaStore {
    refined_with(map, &[], &GenOptions::default())
}

/// Whether links lead from one area to the other, over any number of others.
pub fn reaches(areas: &AreaStore, from: u32, to: u32) -> bool {
    let mut reached = vec![from];
    let mut next = 0;
    while let Some(&id) = reached.get(next) {
        next += 1;
        for &linked in areas.get(id).connect.iter().flatten() {
            if !reached.contains(&linked) {
                reached.push(linked);
            }
        }
    }
    reached.contains(&to)
}

pub const NONE: [Vec<u32>; 4] = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];

pub fn all(areas: &AreaStore) -> Vec<&Area> {
    areas.ids().into_iter().map(|id| areas.get(id)).collect()
}

/// West, north, east and south edge.
pub fn extent(a: &Area) -> [f32; 4] {
    [a.nw.x, a.nw.y, a.se.x, a.se.y]
}

/// Links on each side, from the north round.
pub fn links<const N: usize>(sides: [(Dir, &[u32]); N]) -> [Vec<u32>; 4] {
    let mut links = NONE;
    for (dir, ids) in sides {
        links[dir as usize] = ids.to_vec();
    }
    links
}

/// The side of `a` that `b` touches along more than a point.
pub fn touches(a: &Area, b: &Area, dir: Dir) -> bool {
    let share_x = a.nw.x < b.se.x && b.nw.x < a.se.x;
    let share_y = a.nw.y < b.se.y && b.nw.y < a.se.y;
    match dir {
        Dir::North => b.se.y == a.nw.y && share_x,
        Dir::East => b.nw.x == a.se.x && share_y,
        Dir::South => b.nw.y == a.se.y && share_x,
        Dir::West => b.se.x == a.nw.x && share_y,
    }
}

/// Areas made by hand on a grid of nodes, linked both ways, from (0, 0).
/// Positions are in cells.
pub struct Tiles {
    pub nodes: NodeStore,
    pub areas: AreaStore,
    columns: usize,
}

impl Tiles {
    /// Level ground, 3 cells each way.
    pub fn new() -> Tiles {
        Tiles::sized(3, 3, |_, _| 0.0)
    }

    pub fn sized(columns: usize, rows: usize, z: impl Fn(usize, usize) -> f32) -> Tiles {
        let mut nodes = NodeStore::default();
        let mut row_above: Option<Vec<NodeId>> = None;
        for y in 0..=rows {
            let mut row: Vec<NodeId> = Vec::new();
            for x in 0..=columns {
                let pos = vec3(25.0 * x as f32, 25.0 * y as f32, z(x, y));
                let id = nodes.add(pos, Vec3::Z, None, false);
                let mut link = |to: NodeId, dir: Dir| {
                    nodes.get_mut(id).to[dir as usize] = Some(to);
                    nodes.get_mut(to).to[dir.opposite() as usize] = Some(id);
                };
                if let Some(&west) = row.last() {
                    link(west, Dir::West);
                }
                if let Some(above) = &row_above {
                    link(above[x], Dir::North);
                }
                row.push(id);
            }
            row_above = Some(row);
        }
        Tiles {
            nodes,
            areas: AreaStore::default(),
            columns,
        }
    }

    pub fn node(&self, x: usize, y: usize) -> NodeId {
        NodeId((x + y * (self.columns + 1)) as u32)
    }

    /// Adds an area and links it both ways to those it touches.
    pub fn add(&mut self, [west, north, east, south]: [usize; 4]) -> u32 {
        let corners = [(west, north), (east, north), (east, south), (west, south)]
            .map(|(x, y)| self.node(x, y));
        let [nw, ne, se, sw] = corners.map(|node| self.nodes.get(node).pos);
        let id = self.areas.create(nw, ne, se, sw);
        self.areas.get_mut(id).corner_nodes = corners.map(Some);
        for other in self.areas.ids() {
            for dir in Dir::ALL {
                if touches(self.areas.get(id), self.areas.get(other), dir) {
                    self.areas.connect(id, other, dir);
                    self.areas.connect(other, id, dir.opposite());
                }
            }
        }
        id
    }

    pub fn with(tiles: &[[usize; 4]]) -> Tiles {
        let mut made = Tiles::new();
        for &tile in tiles {
            made.add(tile);
        }
        made
    }
}

/// Compares all there is to know about the areas and nodes.
pub fn assert_same_mesh(
    (nodes, areas): (&NodeStore, &AreaStore),
    (ref_nodes, ref_areas): (&NodeStore, &AreaStore),
    what: &str,
) {
    assert_eq!(areas.ids(), ref_areas.ids(), "{what}");
    // Unlike ==, the debug output tells -0 from 0.
    for id in areas.ids() {
        let (area, ref_area) = (areas.get(id), ref_areas.get(id));
        assert_eq!(format!("{area:?}"), format!("{ref_area:?}"), "{what}");
    }
    // This has the grid too.
    assert!(format!("{areas:?}") == format!("{ref_areas:?}"), "{what}");
    for id in nodes.iter_newest_first() {
        let (node, ref_node) = (nodes.get(id), ref_nodes.get(id));
        let state = (node.area, node.covered);
        assert_eq!(state, (ref_node.area, ref_node.covered), "{what}: {id:?}");
    }
}

pub fn max_area_size(area_max_size: i32) -> GenOptions {
    GenOptions {
        area_max_size,
        ..GenOptions::default()
    }
}

/// The maps of `testmaps`, by name.
pub fn shared_maps() -> Vec<(&'static str, MapBuilder)> {
    let start = [("classname", "info_player_start"), ("origin", "0 0 1")];
    vec![
        ("empty_room", empty_room().entity(&start)),
        ("flat_room", flat_room()),
        ("two_levels 18", two_levels(18.0)),
        ("two_levels 40", two_levels(40.0)),
        ("two_levels 100", two_levels(100.0)),
        ("ramp_room 0.9", ramp_room(0.9)),
        ("ramp_room 0.72", ramp_room(0.72)),
        ("low_ceiling 60", low_ceiling(60.0)),
        ("staircase", staircase(8, 8.0, 20.0)),
        ("fence 40", fence(40.0, 8.0)),
        ("fence 128", fence(128.0, 30.0)),
        ("platform_room", platform_room(100.0)),
        ("ladder_room", ladder_room(128.0)),
    ]
}

/// Numbers that look random but are the same every time.
pub struct Random(pub u64);

impl Random {
    /// A number from 0 up to but not including `end`.
    pub fn below(&mut self, end: u32) -> u32 {
        let next = self.0.wrapping_mul(6_364_136_223_846_793_005);
        self.0 = next.wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) % u64::from(end)) as u32
    }

    pub fn between(&mut self, low: i32, high: i32) -> f32 {
        (low + self.below((high - low + 1) as u32) as i32) as f32
    }

    pub fn pick(&mut self, choices: &[f32]) -> f32 {
        choices[self.below(choices.len() as u32) as usize]
    }
}

/// A floor with some of: bumps, pillars, platforms, low ceilings and
/// corridors. Half of the maps are bumpy, which gives many small areas that
/// are not quite coplanar.
pub fn random_map(random: &mut Random) -> MapBuilder {
    const TOP: f32 = 200.0;

    let (width, length) = (random.between(150, 350), random.between(150, 350));
    let start = vec3(width / 2.0, length / 2.0, 80.0);
    let origin = format!("{} {} {}", start.x, start.y, start.z);
    let mut map = MapBuilder::new()
        .solid_box(vec3(0.0, 0.0, -16.0), vec3(width, length, 0.0))
        .entity(&[("classname", "info_player_start"), ("origin", &origin)]);

    if random.below(2) == 0 {
        let bump = random.pick(&[4.0, 8.0, 16.0, 25.0, 40.0, 60.0]);
        let heights: Vec<f32> = (0..9 * 9)
            .map(|_| 1.0 + bump * random.below(1000) as f32 / 1000.0)
            .collect();
        let corners = [(0.0, 0.0), (0.0, length), (width, length), (width, 0.0)];
        map = map.displacement(corners.map(|(x, y)| vec3(x, y, 0.0)), 3, &heights);
    }

    let mut boxes = Vec::new();
    let mut add = |random: &mut Random, sizes: [i32; 2], bottom: f32, top: f32| {
        let x = random.between(0, width as i32);
        let y = random.between(0, length as i32);
        let [size_x, size_y] = [(); 2].map(|()| random.between(sizes[0], sizes[1]));
        boxes.push((vec3(x, y, bottom), vec3(x + size_x, y + size_y, top)));
    };
    if random.below(2) == 0 {
        for _ in 0..=random.below(6) {
            add(random, [8, 50], 0.0, TOP);
        }
    }
    if random.below(2) == 0 {
        for _ in 0..=random.below(4) {
            let any = random.between(1, 120);
            let top = random.pick(&[18.0, 40.0, 100.0, any]);
            add(random, [40, 150], 0.0, top);
        }
    }
    if random.below(2) == 0 {
        for _ in 0..=random.below(3) {
            let bottom = random.between(50, 90);
            add(random, [40, 150], bottom, TOP);
        }
    }
    if random.below(3) == 0 {
        let spacing = random.between(50, 90);
        let (from, to) = (random.between(0, 50), length - random.between(0, 50));
        let mut x = random.between(20, 60);
        while x < width {
            boxes.push((vec3(x, from, 0.0), vec3(x + 8.0, to, TOP)));
            x += spacing;
        }
    }

    // Nothing may stand where the player starts.
    let room = vec3(20.0, 20.0, TOP);
    for (mins, maxs) in boxes {
        let clear = mins.cmpge(start + room).any() || maxs.cmple(start - room).any();
        if clear {
            map = map.solid_box(mins, maxs);
        }
    }
    map
}

/// Makes some links one-way, which they rarely are between areas that fit.
pub fn remove_some_links(areas: &mut AreaStore, random: &mut Random) {
    for id in areas.ids() {
        let linked: Vec<u32> = areas.get(id).connect.iter().flatten().copied().collect();
        for other in linked {
            if random.below(10) == 0 {
                areas.disconnect(id, other);
            }
        }
    }
}

/// Changes some nodes in ways that keep areas apart but are rare in samples.
pub fn spoil_some_nodes(nodes: &mut NodeStore, random: &mut Random) {
    for _ in 0..=random.below(12) {
        let id = NodeId(random.below(nodes.len() as u32));
        let node = nodes.get_mut(id);
        let side = random.below(4) as usize;
        match random.below(6) {
            0 => node.to[side] = None,
            1 => node.blocked[side] = true,
            2 => node.obstacle_height[side] = random.pick(&[18.0, 30.0]),
            3 => node.attributes = NavAttr::CLIFF,
            4 => node.pos.z += random.pick(&[-6.0, -4.0, 4.0, 6.0]),
            _ => {
                node.crouch[side] = true;
                node.attributes |= NavAttr::CROUCH;
            }
        }
    }
}
