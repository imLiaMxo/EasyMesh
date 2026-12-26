//! Questions about the areas of a finished mesh.

use std::collections::HashMap;

use crate::gen::Area;
use crate::nav::{Dir, NavArea, NavMesh};

/// The shapes of a mesh's areas, in the order they have there. The other
/// functions take and give positions in that order rather than ids.
pub(super) struct Shapes {
    pub areas: Vec<Area>,
    positions: HashMap<u32, usize>,
}

impl Shapes {
    pub fn new(mesh: &NavMesh) -> Shapes {
        let ids = mesh.areas.iter().map(|area| area.id);
        Shapes {
            areas: mesh.areas.iter().map(shape).collect(),
            positions: ids.zip(0..).collect(),
        }
    }

    /// The areas on one side of `area`, in the order of its links.
    pub fn neighbours<'a>(
        &'a self,
        area: &'a NavArea,
        dir: Dir,
    ) -> impl Iterator<Item = usize> + 'a {
        let links = area.connections[dir as usize].iter();
        links.filter_map(|id| self.positions.get(id).copied())
    }
}

/// The part of an area that the generator's geometry works with. It has no links.
fn shape(area: &NavArea) -> Area {
    Area {
        id: area.id,
        attributes: area.attributes,
        nw: area.nw,
        se: area.se,
        ne_z: area.ne_z,
        sw_z: area.sw_z,
        connect: Default::default(),
        incoming: Default::default(),
        ladders_up: Vec::new(),
        ladders_down: Vec::new(),
        corner_nodes: [None; 4],
    }
}

/// Meshes made by hand, and maps to go with them.
#[cfg(test)]
pub(super) mod test_support {
    use glam::vec3;

    use crate::bsp::MapBuilder;
    use crate::gen::test_support::Random;
    use crate::nav::{Dir, NavArea, NavMesh};

    /// Flat areas at z = 0, each from its west, north, east and south edge. Their
    /// ids count from 1.
    pub fn mesh(rectangles: &[[f32; 4]]) -> NavMesh {
        let area = |(id, &[west, north, east, south]): (u32, &[f32; 4])| {
            let (nw, se) = (vec3(west, north, 0.0), vec3(east, south, 0.0));
            NavArea::new(id, nw, se, 0.0, 0.0)
        };
        NavMesh {
            bsp_size: 0,
            analyzed: false,
            places: Vec::new(),
            areas: (1..).zip(rectangles).map(area).collect(),
            ladders: Vec::new(),
        }
    }

    /// Links `from` to `to`, by id, but not back.
    pub fn link_one_way(mesh: &mut NavMesh, from: u32, dir: Dir, to: u32) {
        mesh.areas[from as usize - 1].connections[dir as usize].push(to);
    }

    pub fn link(mesh: &mut NavMesh, from: u32, dir: Dir, to: u32) {
        link_one_way(mesh, from, dir, to);
        link_one_way(mesh, to, dir.opposite(), from);
    }

    /// Square areas in rows of `columns`, `size` wide, from the origin to the
    /// south-east. A quarter of the links between neighbours are missing.
    pub fn grid(columns: u32, rows: u32, size: f32) -> NavMesh {
        let square = |i: u32| {
            let (x, y) = ((i % columns) as f32 * size, (i / columns) as f32 * size);
            [x, y, x + size, y + size]
        };
        let squares: Vec<_> = (0..columns * rows).map(square).collect();
        let mut mesh = mesh(&squares);
        let mut random = Random(1);
        for id in 1..=columns * rows {
            if id % columns != 0 && random.below(4) > 0 {
                link(&mut mesh, id, Dir::East, id + 1);
            }
            if id + columns <= columns * rows && random.below(4) > 0 {
                link(&mut mesh, id, Dir::South, id + columns);
            }
        }
        mesh
    }

    /// Ground under all meshes in the tests, with nothing on it.
    pub fn ground() -> MapBuilder {
        MapBuilder::new().solid_box(vec3(-100.0, -100.0, -16.0), vec3(4100.0, 4100.0, 0.0))
    }

    /// `ground` with a pillar every 100, except on some straight lines.
    pub fn forest(size: i32) -> MapBuilder {
        let spots = (0..size).flat_map(|x| (0..size).map(move |y| (x, y)));
        let trees = spots.filter(|(x, y)| x % 7 != 0 && y % 9 != 0 && (x + y) % 11 != 0);
        trees.fold(ground(), |map, (x, y)| {
            let middle = vec3(x as f32, y as f32, 0.0) * 100.0;
            map.solid_box(
                middle - vec3(30.0, 30.0, 0.0),
                middle + vec3(30.0, 30.0, 200.0),
            )
        })
    }
}
