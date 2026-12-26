//! Where in the map the areas of a mesh are.

use glam::Vec3;

use crate::gen::MAX_COORD;

/// Buckets of areas by position. The order within a cell is that of the mesh, as
/// when the engine has loaded it from a file.
pub(super) struct Grid {
    min: [f32; 2],
    pub size: [usize; 2],
    /// Row by row.
    pub cells: Vec<Vec<u32>>,
    /// The first cell that each area is in.
    first: Vec<[usize; 2]>,
}

impl Grid {
    pub const CELL_SIZE: f32 = 300.0;

    /// `boxes` are the lowest and the highest corner of each area, along X and Y.
    pub fn new(boxes: &[(Vec3, Vec3)]) -> Grid {
        let min = boxes.iter().fold(Vec3::INFINITY, |min, b| min.min(b.0));
        let max = boxes.iter().fold(Vec3::NEG_INFINITY, |max, b| max.max(b.1));
        let limit = MAX_COORD;
        let min = [min.x, min.y].map(|v| v.clamp(-limit, limit));
        let max = [max.x, max.y].map(|v| v.clamp(-limit, limit));
        let size = [0, 1].map(|i| ((max[i] - min[i]) / Self::CELL_SIZE) as usize + 1);
        let mut grid = Grid {
            min,
            size,
            cells: vec![Vec::new(); size[0] * size[1]],
            first: Vec::with_capacity(boxes.len()),
        };
        for (i, &(nw, se)) in boxes.iter().enumerate() {
            let (first, last) = (grid.cell_at(nw), grid.cell_at(se));
            for row in first[1]..=last[1] {
                for column in first[0]..=last[0] {
                    grid.cells[column + row * size[0]].push(i as u32);
                }
            }
            grid.first.push(first);
        }
        grid
    }

    /// The column and row of the cell at `pos`, or of the nearest one.
    pub fn cell_at(&self, pos: Vec3) -> [usize; 2] {
        // The conversion turns negative numbers and NaN into 0.
        let index = |v: f32, i: usize| {
            (((v - self.min[i]) / Self::CELL_SIZE) as usize).min(self.size[i] - 1)
        };
        [index(pos.x, 0), index(pos.y, 1)]
    }

    /// The areas in the cells up to `reach` around `pos`, each once, in the order
    /// the engine comes across them.
    pub fn around(&self, pos: Vec3, reach: f32) -> impl Iterator<Item = u32> + '_ {
        let origin = self.cell_at(pos);
        let shift = (reach / Self::CELL_SIZE).ceil() as usize;
        let start = origin.map(|at| at.saturating_sub(shift));
        let end = [0, 1].map(|i| (origin[i] + shift).min(self.size[i] - 1));
        let cells = (start[0]..=end[0]).flat_map(move |x| (start[1]..=end[1]).map(move |y| [x, y]));
        cells.flat_map(move |[x, y]| {
            let cell = self.cells[x + y * self.size[0]].iter().copied();
            // An area in several cells counts where it is met first.
            cell.filter(move |&area| {
                let first = self.first[area as usize];
                [first[0].max(start[0]), first[1].max(start[1])] == [x, y]
            })
        })
    }
}
