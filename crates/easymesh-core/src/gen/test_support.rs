//! What the tests of the generation steps share.

use glam::{vec3, Vec3};

use super::seed::find_ground_for_node;
use super::*;
use crate::bsp::{Bsp, MapBuilder};
use crate::collision::{SolidOptions, World};
use crate::nav::{Dir, NavLadder};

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
        let ladders = build_ladders(&world, &bsp.entities, opts);
        let mut sampler = Sampler::new(&world, opts, seeds, ladder_ends(&ladders));
        while sampler.step() {}
        let mut nodes = sampler.into_nodes();
        let mut areas = AreaStore::default();
        build_areas(&mut nodes, &mut areas, &world, opts);
        connect_generated_areas(&nodes, &mut areas, &world, opts);
        mark_player_clip_areas(&mut areas, &world, opts);
        mark_jump_areas(&mut areas, &world, opts);
        merge_generated_areas(&mut nodes, &mut areas, opts);
        Generated {
            world,
            nodes,
            areas,
            ladders,
        }
    }

    /// The steps after merging, in the engine's order.
    pub fn refine(&mut self, opts: &GenOptions) {
        let Generated {
            world,
            nodes,
            areas,
            ladders,
        } = self;
        split_areas_under_overhangs(nodes, areas, world, opts);
        assert_links_consistent(areas);
        square_up_areas(nodes, areas, world, opts);
        assert_links_consistent(areas);
        mark_stair_areas(areas, world, opts);
        stitch_and_remove_jump_areas(areas, world, opts);
        assert_links_consistent(areas);
        handle_obstacle_top_areas(nodes, areas, world, opts);
        assert_links_consistent(areas);
        fix_up_generated_areas(nodes, areas, world, opts);
        assert_links_consistent(areas);
        connect_ladders(ladders, areas, world, opts);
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
