//! Brushes, brush models and displacements.

use std::ops::Range;

use glam::Vec3;

use super::lumps::*;
use super::BspError;

/// The points `p` with `normal · p == dist`.
#[derive(Debug, Clone)]
pub struct BspPlane {
    pub normal: Vec3,
    pub dist: f32,
}

#[derive(Debug, Clone)]
pub struct BspBrushSide {
    /// Index into `Bsp::planes`; the normal points out of the brush.
    pub plane: u32,
    pub surface_flags: u32,
    /// Added by the map compiler for box collision, not part of the shape.
    pub bevel: bool,
}

#[derive(Debug, Clone)]
pub struct BspBrush {
    /// Range of `Bsp::brush_sides`.
    pub sides: Range<usize>,
    pub contents: u32,
}

/// The world (model 0) or the brushes of one brush entity.
#[derive(Debug, Clone)]
pub struct BspModel {
    pub mins: Vec3,
    pub maxs: Vec3,
    pub origin: Vec3,
    /// Indices into `Bsp::brushes`, ascending and without duplicates.
    pub brushes: Vec<u32>,
}

#[derive(Debug, Clone)]
pub struct BspDisplacement {
    /// The surface is a grid of `2^power` by `2^power` cells.
    pub power: u32,
    pub contents: u32,
    pub surface_flags: u32,
    pub no_hull_collision: bool,
    /// `(2^power + 1)^2` world positions. Numbering the base face's corners
    /// from the start corner, rows advance from corner 0 to corner 1 and the
    /// vertices of a row run from the 0-1 edge to the 3-2 edge.
    pub verts: Vec<Vec3>,
}

/// The planes that divide the world into leaves, for finding the leaf at a point.
#[derive(Debug, Clone)]
pub(super) struct LeafTree {
    /// The root of the world's tree. A negative number `c` is leaf `-(c + 1)`,
    /// here and in `nodes`.
    head: i32,
    /// The number of a plane, and the children in front of it and behind it.
    nodes: Vec<(i32, [i32; 2])>,
    leaves: Vec<Leaf>,
}

/// A part of the world that one side of each plane on the way to it leaves.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Leaf {
    pub contents: u32,
    /// The part of the map's visibility data that it belongs to. `None` for a leaf
    /// in a wall or outside.
    pub cluster: Option<u16>,
    /// The part of the map between area portals that it belongs to. 0 for a leaf
    /// in a wall or outside.
    pub area: u16,
}

impl LeafTree {
    /// See `Bsp::leaf_at`.
    pub fn leaf_at(&self, planes: &[BspPlane], point: Vec3) -> Option<&Leaf> {
        let mut child = self.head;
        // No way down passes a node twice, unless the tree is corrupt.
        for _ in 0..self.nodes.len() {
            let (plane, children) = self.nodes.get(usize::try_from(child).ok()?)?;
            let plane = planes.get(usize::try_from(*plane).ok()?)?;
            let is_behind = plane.normal.dot(point) < plane.dist;
            child = children[usize::from(is_behind)];
            if child < 0 {
                // `!c` is `-(c + 1)` without the overflow.
                return self.leaves.get(!child as usize);
            }
        }
        None
    }

    pub fn leaves(&self) -> &[Leaf] {
        &self.leaves
    }

    /// Calls `reach` for the leaves on the way down. `sides` picks the sides of a
    /// plane to go on with, the one in front and the one behind. A plane that is
    /// not there lets both through. `enter` is asked before each step whether to
    /// take it; the first time that it says no, this ends and returns `false`.
    ///
    /// Only for a tree that was read from a map: reading the brushes of the world
    /// has made sure that no node is met twice.
    pub fn visit(
        &self,
        planes: &[BspPlane],
        mut enter: impl FnMut() -> bool,
        sides: impl Fn(&BspPlane) -> [bool; 2],
        mut reach: impl FnMut(&Leaf),
    ) -> bool {
        let mut pending = vec![self.head];
        while let Some(child) = pending.pop() {
            if !enter() {
                return false;
            }
            let Ok(node) = usize::try_from(child) else {
                if let Some(leaf) = self.leaves.get(!child as usize) {
                    reach(leaf);
                }
                continue;
            };
            let Some((plane, children)) = self.nodes.get(node) else {
                continue;
            };
            let plane = usize::try_from(*plane).ok().and_then(|i| planes.get(i));
            let chosen = plane.map_or([true; 2], &sides);
            for (&child, is_chosen) in children.iter().zip(chosen) {
                if is_chosen {
                    pending.push(child);
                }
            }
        }
        true
    }
}

/// Everything this module reads from a map.
pub(super) struct Geometry {
    pub planes: Vec<BspPlane>,
    pub brush_sides: Vec<BspBrushSide>,
    pub brushes: Vec<BspBrush>,
    pub models: Vec<BspModel>,
    pub leaf_tree: LeafTree,
    pub displacements: Vec<BspDisplacement>,
}

impl Geometry {
    pub fn read(lumps: &Lumps) -> Result<Self, BspError> {
        let planes = read_lump(lumps, LUMP_PLANES, PLANE_SIZE, MAX_PLANES, |r| {
            Ok(BspPlane {
                normal: r.vec3(0),
                dist: r.f32(12),
            })
        })?;
        let texinfo_flags = read_lump(lumps, LUMP_TEXINFO, TEXINFO_SIZE, MAX_TEXINFOS, |r| {
            Ok(r.u32(64))
        })?;
        let brush_sides = read_lump(
            lumps,
            LUMP_BRUSHSIDES,
            BRUSHSIDE_SIZE,
            MAX_BRUSHSIDES,
            |r| {
                let plane = r.u16(0);
                if usize::from(plane) >= planes.len() {
                    return Err(bad_index(LUMP_BRUSHSIDES));
                }
                Ok(BspBrushSide {
                    plane: plane.into(),
                    surface_flags: surface_flags(&texinfo_flags, r.i16(2), LUMP_BRUSHSIDES)?,
                    bevel: r.i16(6) != 0,
                })
            },
        )?;
        let brushes = read_lump(lumps, LUMP_BRUSHES, BRUSH_SIZE, MAX_BRUSHES, |r| {
            Ok(BspBrush {
                sides: range(r.u32(0), r.u32(4), brush_sides.len(), LUMP_BRUSHES)?,
                contents: r.u32(8),
            })
        })?;
        let (models, leaf_tree) = read_models(lumps, brushes.len(), MAX_MODEL_LEAFBRUSHES)?;
        let displacements = read_displacements(lumps, &texinfo_flags, MAX_DISP_GRID_VERTS)?;
        Ok(Geometry {
            planes,
            brush_sides,
            brushes,
            models,
            leaf_tree,
            displacements,
        })
    }
}

/// Fails if the models together have more than `max_leaf_brushes` entries to
/// read from the leaf brush lump, so their lists cannot be longer either.
fn read_models(
    lumps: &Lumps,
    brush_count: usize,
    max_leaf_brushes: usize,
) -> Result<(Vec<BspModel>, LeafTree), BspError> {
    // Leaves used to end with a cube of ambient light.
    let leaf_size = match lumps.lump_version(LUMP_LEAFS) {
        0 => LEAF_SIZE_WITH_AMBIENT,
        _ => LEAF_SIZE,
    };
    let nodes = read_lump(lumps, LUMP_NODES, NODE_SIZE, MAX_NODES, |r| {
        Ok((r.i32(0), [r.i32(4), r.i32(8)]))
    })?;
    // Models without their brushes, and the root of each one's tree.
    let models = read_lump(lumps, LUMP_MODELS, MODEL_SIZE, MAX_MODELS, |r| {
        let model = BspModel {
            mins: r.vec3(0),
            maxs: r.vec3(12),
            origin: r.vec3(24),
            brushes: Vec::new(),
        };
        Ok((model, r.i32(36)))
    })?;
    let mut leaves = Vec::new();
    let leaf_brushes = read_lump(lumps, LUMP_LEAFS, leaf_size, MAX_LEAFS, |r| {
        leaves.push(Leaf {
            contents: r.u32(0),
            cluster: u16::try_from(r.i16(4)).ok(),
            // The other bits are flags.
            area: r.u16(6) & 0x1ff,
        });
        Ok((r.u16(24).into(), r.u16(26).into()))
    })?;
    let mut tree = BrushTree {
        visits_left: nodes.len() + models.len(),
        nodes: nodes.iter().map(|&(_, children)| children).collect(),
        leaves: leaf_brushes,
        leaf_brushes: read_lump(
            lumps,
            LUMP_LEAFBRUSHES,
            LEAFBRUSH_SIZE,
            MAX_LEAFBRUSHES,
            |r| {
                let brush = r.u16(0);
                if usize::from(brush) >= brush_count {
                    return Err(bad_index(LUMP_LEAFBRUSHES));
                }
                Ok(brush.into())
            },
        )?,
        visited: Vec::new(),
        entries_left: max_leaf_brushes,
    };
    let leaf_tree = LeafTree {
        // Without models there is no world, and leaf 0 stands for no tree.
        head: models.first().map_or(-1, |&(_, head)| head),
        nodes,
        leaves,
    };
    let with_brushes = |(mut model, head): (BspModel, i32)| {
        model.brushes = tree.brushes_under(head)?;
        Ok(model)
    };
    let models = models.into_iter().map(with_brushes);
    Ok((models.collect::<Result<_, _>>()?, leaf_tree))
}

/// The node tree that sorts a map's brushes into leaves.
struct BrushTree {
    /// Two children each. A negative child `c` is leaf `-(c + 1)`.
    nodes: Vec<[i32; 2]>,
    /// First entry and entry count in `leaf_brushes`.
    leaves: Vec<(u32, u32)>,
    leaf_brushes: Vec<u32>,
    /// Nodes reached in the current walk. No two parents share a node, so
    /// reaching one twice means the tree is corrupt.
    visited: Vec<bool>,
    /// How many more nodes the walks for all models together may reach. In a
    /// compiled map every node belongs to one model, but a crafted one could
    /// have thousands of models that share a large tree. This keeps the number
    /// of leaves reached down too, as a tree has one more leaf than nodes.
    /// Leaves themselves may be shared, so their number is no limit.
    visits_left: usize,
    /// How many more leaf brush entries the walks may read. Leaves may be
    /// large and shared by any number of models.
    entries_left: usize,
}

impl BrushTree {
    /// Every brush in the leaves below `head`, ascending.
    fn brushes_under(&mut self, head: i32) -> Result<Vec<u32>, BspError> {
        self.visited.clear();
        self.visited.resize(self.nodes.len(), false);

        let mut leaf_entries = Vec::new();
        // Each entry keeps the lump that named it, for error reports.
        let mut pending = vec![(head, LUMP_MODELS)];
        while let Some((child, named_by)) = pending.pop() {
            if let Ok(node) = usize::try_from(child) {
                let children = *self.nodes.get(node).ok_or(bad_index(named_by))?;
                if std::mem::replace(&mut self.visited[node], true) {
                    return Err(bad_index(named_by));
                }
                self.visits_left = self
                    .visits_left
                    .checked_sub(1)
                    .ok_or(BspError::TooMany { lump: LUMP_MODELS })?;
                pending.extend(children.map(|c| (c, LUMP_NODES)));
            } else {
                // `!c` is `-(c + 1)` without the overflow.
                let leaf = !child as usize;
                let &(first, count) = self.leaves.get(leaf).ok_or(bad_index(named_by))?;
                leaf_entries.push(range(first, count, self.leaf_brushes.len(), LUMP_LEAFS)?);
            }
        }

        // Leaves may repeat or overlap, so read each entry only once.
        leaf_entries.sort_unstable_by_key(|entries| entries.start);
        let mut found = Vec::new();
        let mut read_to = 0;
        for entries in leaf_entries {
            if entries.end > read_to {
                let unread = entries.start.max(read_to)..entries.end;
                self.entries_left = self
                    .entries_left
                    .checked_sub(unread.len())
                    .ok_or(BspError::TooMany { lump: LUMP_MODELS })?;
                found.extend_from_slice(&self.leaf_brushes[unread]);
                read_to = entries.end;
            }
        }
        found.sort_unstable();
        found.dedup();
        found.shrink_to_fit();
        Ok(found)
    }
}

/// Lowest and highest grid power the map compiler produces.
pub(crate) const DISP_POWERS: std::ops::RangeInclusive<u32> = 2..=4;
/// Set when the "minimum tessellation" field holds collision flags instead.
const DISP_HAS_FLAGS: u32 = 0x8000_0000;
const DISP_NO_HULL_COLLISION: u32 = 0x4;

struct Face {
    first_edge: u32,
    edge_count: i16,
    texinfo: i16,
}

/// Fails if the grids have more than `max_grid_verts` vertices together.
fn read_displacements(
    lumps: &Lumps,
    texinfo_flags: &[u32],
    max_grid_verts: usize,
) -> Result<Vec<BspDisplacement>, BspError> {
    let vertexes = read_lump(lumps, LUMP_VERTEXES, VERTEX_SIZE, MAX_VERTEXES, |r| {
        Ok(r.vec3(0))
    })?;
    let edges = read_lump(lumps, LUMP_EDGES, EDGE_SIZE, MAX_EDGES, |r| {
        Ok([r.u16(0), r.u16(2)])
    })?;
    let surfedges = read_lump(lumps, LUMP_SURFEDGES, SURFEDGE_SIZE, MAX_SURFEDGES, |r| {
        Ok(r.i32(0))
    })?;
    let faces = read_lump(lumps, LUMP_FACES, FACE_SIZE, MAX_FACES, |r| {
        Ok(Face {
            first_edge: r.u32(4),
            edge_count: r.i16(8),
            texinfo: r.i16(10),
        })
    })?;
    let offsets = read_lump(
        lumps,
        LUMP_DISP_VERTS,
        DISP_VERT_SIZE,
        MAX_DISP_VERTS,
        |r| Ok(r.vec3(0) * r.f32(12)),
    )?;

    let corner = |surfedge: i32| {
        let edge = edges
            .get(surfedge.unsigned_abs() as usize)
            .ok_or(bad_index(LUMP_SURFEDGES))?;
        // A negative entry walks the edge backwards.
        let vertex = edge[usize::from(surfedge < 0)];
        vertexes
            .get(usize::from(vertex))
            .copied()
            .ok_or(bad_index(LUMP_EDGES))
    };

    let mut grid_verts_left = max_grid_verts;
    read_lump(lumps, LUMP_DISPINFO, DISPINFO_SIZE, MAX_DISPINFOS, |r| {
        let power = r.u32(20);
        if !DISP_POWERS.contains(&power) {
            return Err(bad_index(LUMP_DISPINFO));
        }
        let per_side = (1 << power) + 1;
        let vert_count = per_side * per_side;
        grid_verts_left =
            grid_verts_left
                .checked_sub(vert_count as usize)
                .ok_or(BspError::TooMany {
                    lump: LUMP_DISPINFO,
                })?;
        let offsets = &offsets[range(r.u32(12), vert_count, offsets.len(), LUMP_DISPINFO)?];

        let face = faces
            .get(usize::from(r.u16(36)))
            .ok_or(bad_index(LUMP_DISPINFO))?;
        // Only four-sided faces can carry a displacement.
        if face.edge_count != 4 {
            return Err(bad_index(LUMP_FACES));
        }
        let mut corners = [Vec3::ZERO; 4];
        let face_edges = range(face.first_edge, 4, surfedges.len(), LUMP_FACES)?;
        for (slot, &surfedge) in corners.iter_mut().zip(&surfedges[face_edges]) {
            *slot = corner(surfedge)?;
        }
        start_at_nearest(&mut corners, r.vec3(0));

        let flags = r.u32(24);
        Ok(BspDisplacement {
            power,
            contents: r.u32(32),
            surface_flags: surface_flags(texinfo_flags, face.texinfo, LUMP_FACES)?,
            no_hull_collision: flags & DISP_HAS_FLAGS != 0 && flags & DISP_NO_HULL_COLLISION != 0,
            verts: displaced_grid(&corners, per_side as usize, offsets),
        })
    })
}

/// Rotates `corners` so the one nearest `start` comes first.
fn start_at_nearest(corners: &mut [Vec3; 4], start: Vec3) {
    let mut nearest = 0;
    for i in 1..corners.len() {
        if corners[i].distance_squared(start) < corners[nearest].distance_squared(start) {
            nearest = i;
        }
    }
    corners.rotate_left(nearest);
}

/// Spreads a grid over the quad and moves each vertex by its offset. The order
/// of operations matches the engine's, so the rounding does too.
fn displaced_grid(corners: &[Vec3; 4], per_side: usize, offsets: &[Vec3]) -> Vec<Vec3> {
    let step = 1.0 / (per_side - 1) as f32;
    let left_step = (corners[1] - corners[0]) * step;
    let right_step = (corners[2] - corners[3]) * step;
    offsets
        .iter()
        .enumerate()
        .map(|(i, &offset)| {
            let (row, column) = ((i / per_side) as f32, (i % per_side) as f32);
            let left = left_step * row + corners[0];
            let right = right_step * row + corners[3];
            left + (right - left) * step * column + offset
        })
        .collect()
}

/// The flags of texinfo `index`; a negative index means the surface has none.
fn surface_flags(texinfo_flags: &[u32], index: i16, lump: usize) -> Result<u32, BspError> {
    match usize::try_from(index) {
        Ok(index) => texinfo_flags.get(index).copied().ok_or(bad_index(lump)),
        Err(_) => Ok(0),
    }
}

/// `first..first + count`, if that lies within `len` items.
fn range(first: u32, count: u32, len: usize, lump: usize) -> Result<Range<usize>, BspError> {
    first
        .checked_add(count)
        .filter(|&end| end as usize <= len)
        .map(|end| first as usize..end as usize)
        .ok_or(bad_index(lump))
}

fn bad_index(lump: usize) -> BspError {
    BspError::BadIndex { lump }
}

/// Reads every record of a lump. Fails if there are more than `max`.
fn read_lump<T>(
    lumps: &Lumps,
    lump: usize,
    record_size: usize,
    max: usize,
    read: impl FnMut(Record) -> Result<T, BspError>,
) -> Result<Vec<T>, BspError> {
    let data = lumps.lump(lump, max * record_size)?;
    let records = records(&data, record_size, lump)?;
    records.map(read).collect()
}

#[cfg(test)]
mod tests {
    use glam::{vec3, Vec3};

    use super::*;
    use crate::bsp::{Bsp, BspError, MapBuilder};
    use crate::bytes::u32_at;
    use crate::collision::{CONTENTS_GRATE, CONTENTS_SOLID, SURF_SKY, SURF_SKY2D};

    const QUAD: [Vec3; 4] = [
        vec3(0., 0., 0.),
        vec3(0., 128., 0.),
        vec3(128., 128., 0.),
        vec3(128., 0., 0.),
    ];

    /// `QUAD` as a power 2 displacement with one raised vertex.
    fn raised(vertex: usize) -> Vec<u8> {
        let mut heights = [0.0; 25];
        heights[vertex] = 40.0;
        MapBuilder::new().displacement(QUAD, 2, &heights).build()
    }

    fn entry(lump: usize) -> usize {
        8 + lump * 16
    }

    fn lump_start(file: &[u8], lump: usize) -> usize {
        u32_at(file, entry(lump)).unwrap() as usize
    }

    /// Overwrites part of a lump in place.
    fn patch(file: &mut [u8], lump: usize, at: usize, bytes: &[u8]) {
        let start = lump_start(file, lump) + at;
        file[start..start + bytes.len()].copy_from_slice(bytes);
    }

    /// Points a lump's directory entry at new contents.
    fn replace(file: &mut Vec<u8>, lump: usize, version: u32, data: &[u8]) {
        let fields = [file.len() as u32, data.len() as u32, version, 0];
        for (i, field) in fields.iter().enumerate() {
            let at = entry(lump) + i * 4;
            file[at..at + 4].copy_from_slice(&field.to_le_bytes());
        }
        file.extend_from_slice(data);
    }

    fn assert_bad_index(file: &[u8], expected: usize) {
        match Bsp::parse(file) {
            Err(BspError::BadIndex { lump }) => assert_eq!(lump, expected),
            other => panic!("expected a bad index in lump {expected}, got {other:?}"),
        }
    }

    #[test]
    fn box_becomes_six_sided_brush_in_model_zero() {
        let b = MapBuilder::new()
            .solid_box(vec3(-64., -64., -16.), vec3(64., 64., 0.))
            .build();
        let bsp = Bsp::parse(&b).unwrap();
        assert_eq!(bsp.brushes.len(), 1);
        assert_eq!(bsp.brushes[0].sides.len(), 6);
        assert_eq!(bsp.brushes[0].contents, CONTENTS_SOLID);
        assert_eq!(bsp.models[0].brushes, vec![0]);
        assert_eq!(bsp.models[0].mins, vec3(-64., -64., -16.));
        assert_eq!(bsp.models[0].maxs, vec3(64., 64., 0.));
        let sides = &bsp.brush_sides[bsp.brushes[0].sides.clone()];
        assert!(sides.iter().all(|s| !s.bevel));
        let top = sides
            .iter()
            .map(|s| &bsp.planes[s.plane as usize])
            .find(|p| p.normal.z > 0.9)
            .unwrap();
        assert_eq!(top.dist, 0.0);
    }

    #[test]
    fn brush_keeps_its_planes_and_bounds() {
        let slope = vec3(0.6, 0., 0.8);
        let planes = [
            (slope, 0.0),
            (Vec3::NEG_Z, 48.0),
            (Vec3::NEG_X, 0.0),
            (Vec3::Y, 8.0),
            (Vec3::NEG_Y, 8.0),
        ];
        let bsp = Bsp::parse(&MapBuilder::new().brush(&planes, CONTENTS_GRATE).build()).unwrap();
        assert_eq!(bsp.brushes[0].contents, CONTENTS_GRATE);
        let read: Vec<_> = bsp.brush_sides[bsp.brushes[0].sides.clone()]
            .iter()
            .map(|s| &bsp.planes[s.plane as usize])
            .map(|p| (p.normal, p.dist))
            .collect();
        assert_eq!(read, planes);
        let model = &bsp.models[0];
        assert!(model.mins.abs_diff_eq(vec3(0., -8., -48.), 1e-3));
        assert!(model.maxs.abs_diff_eq(vec3(64., 8., 0.), 1e-3));
    }

    #[test]
    fn brush_entity_gets_its_own_model() {
        let (mins, maxs) = (vec3(100., 0., 0.), vec3(108., 64., 96.));
        let b = MapBuilder::new()
            .solid_box(vec3(-64., -64., -16.), vec3(64., 64., 0.))
            .brush_entity(
                &[("classname", "func_door")],
                &[(mins, maxs, CONTENTS_SOLID)],
            )
            .build();
        let bsp = Bsp::parse(&b).unwrap();
        assert_eq!(bsp.models.len(), 2);
        assert_eq!(bsp.models[0].brushes, [0]);
        assert_eq!(bsp.models[1].brushes, [1]);
        assert_eq!((bsp.models[1].mins, bsp.models[1].maxs), (mins, maxs));
        assert_eq!(bsp.models[1].origin, Vec3::ZERO);
        let door = bsp.entities.iter().find(|e| e.classname() == "func_door");
        assert_eq!(door.unwrap().brush_model(), Some(1));
    }

    #[test]
    fn surface_flags_reach_the_sides() {
        let (mins, maxs) = (Vec3::ZERO, vec3(8., 8., 8.));
        let b = MapBuilder::new()
            .solid_box(mins, maxs)
            .box_with(mins, maxs, CONTENTS_SOLID, SURF_SKY)
            .build();
        let bsp = Bsp::parse(&b).unwrap();
        let flags = |brush: usize| {
            bsp.brush_sides[bsp.brushes[brush].sides.clone()]
                .iter()
                .map(|s| s.surface_flags)
                .collect::<Vec<_>>()
        };
        assert_eq!(flags(0), [0; 6]);
        assert_eq!(flags(1), [SURF_SKY; 6]);
    }

    #[test]
    fn side_without_texinfo_has_no_flags_and_bevels_are_marked() {
        let mut b = MapBuilder::new()
            .box_with(Vec3::ZERO, Vec3::ONE, CONTENTS_SOLID, SURF_SKY)
            .build();
        patch(&mut b, LUMP_BRUSHSIDES, 2, &(-1_i16).to_le_bytes());
        patch(&mut b, LUMP_BRUSHSIDES, 6, &1_i16.to_le_bytes());
        let bsp = Bsp::parse(&b).unwrap();
        assert_eq!(bsp.brush_sides[0].surface_flags, 0);
        assert!(bsp.brush_sides[0].bevel);
        assert_eq!(bsp.brush_sides[1].surface_flags, SURF_SKY);
        assert!(!bsp.brush_sides[1].bevel);
    }

    #[test]
    fn flat_displacement_has_expected_grid() {
        let b = MapBuilder::new().displacement(QUAD, 2, &[0.0; 25]).build();
        let d = &Bsp::parse(&b).unwrap().displacements[0];
        assert_eq!(d.power, 2);
        assert_eq!(d.contents, CONTENTS_SOLID);
        assert!(!d.no_hull_collision);
        assert_eq!(d.verts.len(), 25);
        assert!(d
            .verts
            .iter()
            .all(|v| v.z == 0.0 && (v.x / 32.0).fract() == 0.0 && (v.y / 32.0).fract() == 0.0));
        // Rows advance from corner 0 to corner 1, columns towards corner 3.
        assert_eq!(d.verts[0], QUAD[0]);
        assert_eq!(d.verts[4], QUAD[3]);
        assert_eq!(d.verts[20], QUAD[1]);
        assert_eq!(d.verts[24], QUAD[2]);
    }

    #[test]
    fn raised_displacement_vertex() {
        let d = &Bsp::parse(&raised(12)).unwrap().displacements[0];
        assert_eq!(d.verts[12], vec3(64., 64., 40.));
        assert_eq!(d.verts.iter().filter(|v| v.z != 0.0).count(), 1);
    }

    #[test]
    fn off_centre_raised_vertex_is_on_its_row_and_column() {
        // Row 1 of 4 towards (0,128), column 3 of 4 towards (128,0).
        let d = &Bsp::parse(&raised(8)).unwrap().displacements[0];
        assert_eq!(d.verts[8], vec3(96., 32., 40.));
    }

    #[test]
    fn displacement_starts_at_the_corner_nearest_its_start_position() {
        // The same face, listed from its third corner.
        let mut b = raised(8);
        let edges: Vec<u8> = [3_i32, 4, 1, 2]
            .iter()
            .flat_map(|e| e.to_le_bytes())
            .collect();
        replace(&mut b, LUMP_SURFEDGES, 0, &edges);
        let d = &Bsp::parse(&b).unwrap().displacements[0];
        assert_eq!(d.verts[8], vec3(96., 32., 40.));
    }

    #[test]
    fn negative_surfedges_run_backwards() {
        // The same corners in the opposite order, which swaps rows and columns.
        let mut b = raised(8);
        let edges: Vec<u8> = [-4_i32, -3, -2, -1]
            .iter()
            .flat_map(|e| e.to_le_bytes())
            .collect();
        replace(&mut b, LUMP_SURFEDGES, 0, &edges);
        let d = &Bsp::parse(&b).unwrap().displacements[0];
        assert_eq!(d.verts[8], vec3(32., 96., 40.));
    }

    #[test]
    fn displacement_surface_flags_come_from_its_face() {
        let mut b = raised(0);
        patch(&mut b, LUMP_TEXINFO, 64, &SURF_SKY2D.to_le_bytes());
        let d = &Bsp::parse(&b).unwrap().displacements[0];
        assert_eq!(d.surface_flags, SURF_SKY2D);
    }

    #[test]
    fn no_hull_collision_needs_the_marker_bit() {
        for (min_tess, expected) in [
            (0x8000_0004_u32, true),
            (0x8000_000e, true),
            (0x8000_000a, false),
            // An old map: a real tessellation level, not flags.
            (4, false),
        ] {
            let mut b = raised(0);
            patch(&mut b, LUMP_DISPINFO, 24, &min_tess.to_le_bytes());
            let d = &Bsp::parse(&b).unwrap().displacements[0];
            assert_eq!(d.no_hull_collision, expected, "{min_tess:#x}");
        }
    }

    #[test]
    fn several_displacements_use_their_own_faces_and_vertices() {
        let moved = QUAD.map(|c| c + vec3(512., 0., 64.));
        let b = MapBuilder::new()
            .displacement(QUAD, 2, &[1.0; 25])
            .displacement(moved, 3, &[2.0; 81])
            .build();
        let bsp = Bsp::parse(&b).unwrap();
        assert_eq!(bsp.displacements[0].verts[24], vec3(128., 128., 1.));
        assert_eq!(bsp.displacements[1].verts.len(), 81);
        assert_eq!(bsp.displacements[1].verts[80], vec3(640., 128., 66.));
    }

    #[test]
    fn out_of_range_plane_index_is_bad_index() {
        let mut b = MapBuilder::new().solid_box(Vec3::ZERO, Vec3::ONE).build();
        patch(&mut b, LUMP_BRUSHSIDES, 0, &u16::MAX.to_le_bytes());
        assert_bad_index(&b, LUMP_BRUSHSIDES);
    }

    #[test]
    fn every_other_index_is_checked() {
        let far = 0x7fff_u16.to_le_bytes();
        let far_edge = 0x7fff_ffff_u32.to_le_bytes();
        let lowest = i32::MIN.to_le_bytes();
        let minus_one = (-1_i32).to_le_bytes();
        let cases: &[(usize, usize, &[u8])] = &[
            (LUMP_BRUSHSIDES, 2, &far),
            (LUMP_BRUSHES, 0, &far_edge),
            (LUMP_BRUSHES, 0, &minus_one),
            (LUMP_BRUSHES, 4, &minus_one),
            (LUMP_LEAFBRUSHES, 0, &far),
            (LUMP_LEAFS, 24, &far),
            (LUMP_LEAFS, 26, &far),
            (LUMP_MODELS, 36, &far_edge),
            (LUMP_MODELS, 36, &lowest),
            (LUMP_DISPINFO, 12, &minus_one),
            (LUMP_DISPINFO, 20, &minus_one),
            (LUMP_DISPINFO, 20, &[0; 4]),
            (LUMP_DISPINFO, 36, &far),
            (LUMP_FACES, 4, &minus_one),
            (LUMP_FACES, 8, &[5, 0]),
            (LUMP_FACES, 10, &far),
            (LUMP_SURFEDGES, 0, &far_edge),
            (LUMP_SURFEDGES, 0, &lowest),
            (LUMP_EDGES, 4, &far),
        ];
        let map = MapBuilder::new()
            .solid_box(Vec3::ZERO, Vec3::ONE)
            .displacement(QUAD, 2, &[0.0; 25])
            .build();
        for &(lump, at, bytes) in cases {
            let mut b = map.clone();
            patch(&mut b, lump, at, bytes);
            assert_bad_index(&b, lump);
        }
    }

    #[test]
    fn partial_records_are_a_bad_lump_size() {
        let map = MapBuilder::new()
            .solid_box(Vec3::ZERO, Vec3::ONE)
            .displacement(QUAD, 2, &[0.0; 25])
            .build();
        for expected in [
            LUMP_PLANES,
            LUMP_VERTEXES,
            LUMP_NODES,
            LUMP_TEXINFO,
            LUMP_FACES,
            LUMP_LEAFS,
            LUMP_EDGES,
            LUMP_SURFEDGES,
            LUMP_MODELS,
            LUMP_LEAFBRUSHES,
            LUMP_BRUSHES,
            LUMP_BRUSHSIDES,
            LUMP_DISPINFO,
            LUMP_DISP_VERTS,
        ] {
            let mut b = map.clone();
            replace(&mut b, expected, 1, &[0; 1]);
            match Bsp::parse(&b) {
                Err(BspError::BadLumpSize { lump }) => assert_eq!(lump, expected),
                other => panic!("lump {expected}: {other:?}"),
            }
        }
    }

    /// A map with three world brushes under a real node tree.
    fn tree_map(children: &[[i32; 2]]) -> Vec<u8> {
        let mut b = MapBuilder::new()
            .solid_box(Vec3::ZERO, Vec3::ONE)
            .solid_box(Vec3::ZERO, Vec3::ONE)
            .solid_box(Vec3::ZERO, Vec3::ONE)
            .build();
        let mut nodes = Vec::new();
        for pair in children {
            let mut node = [0; 32];
            node[4..8].copy_from_slice(&pair[0].to_le_bytes());
            node[8..12].copy_from_slice(&pair[1].to_le_bytes());
            nodes.extend_from_slice(&node);
        }
        replace(&mut b, LUMP_NODES, 0, &nodes);
        let leaf_brushes: Vec<u8> = [2_u16, 1, 1, 0]
            .iter()
            .flat_map(|b| b.to_le_bytes())
            .collect();
        replace(&mut b, LUMP_LEAFBRUSHES, 0, &leaf_brushes);
        replace(&mut b, LUMP_LEAFS, 1, &leaves(32));
        patch(&mut b, LUMP_MODELS, 36, &0_i32.to_le_bytes());
        b
    }

    /// Leaves holding brushes {}, {2, 1} and {1, 0} in records of `size` bytes.
    fn leaves(size: usize) -> Vec<u8> {
        let mut out = Vec::new();
        for (first, count) in [(0_u16, 0_u16), (0, 2), (2, 2)] {
            let mut leaf = vec![0; size];
            leaf[24..26].copy_from_slice(&first.to_le_bytes());
            leaf[26..28].copy_from_slice(&count.to_le_bytes());
            out.extend(leaf);
        }
        out
    }

    #[test]
    fn model_brushes_come_from_every_leaf_under_its_node() {
        // Leaf 0 may appear any number of times.
        let bsp = Bsp::parse(&tree_map(&[[1, -1], [-1, 2], [-2, -3]])).unwrap();
        assert_eq!(bsp.models[0].brushes, [0, 1, 2]);
        let bsp = Bsp::parse(&tree_map(&[[-1, -3]])).unwrap();
        assert_eq!(bsp.models[0].brushes, [0, 1]);
    }

    fn contents_at(bsp: &Bsp, point: Vec3) -> Option<u32> {
        bsp.leaf_at(point).map(|leaf| leaf.contents)
    }

    #[test]
    fn rooms_of_a_sealed_map_are_areas_of_their_own() {
        let door = [(Vec3::ZERO, Vec3::ONE, CONTENTS_SOLID)];
        let rooms = [0.0, 100.0, -200.0].map(|x| (vec3(x, 0., 0.), vec3(x + 50., 50., 50.)));
        let map = MapBuilder::new().solid_box(Vec3::ZERO, Vec3::ONE);
        let map = map.brush_entity(&[("classname", "func_door")], &door);
        let map = rooms
            .iter()
            .fold(map, |map, room| map.sealed(room.0, room.1));
        let bsp = Bsp::parse(&map.build()).unwrap();
        assert_eq!(bsp.models[0].brushes, [0]);
        let leaf = |x| {
            let leaf = bsp.leaf_at(vec3(x, 25., 25.)).unwrap();
            (leaf.contents, leaf.area)
        };
        assert_eq!(
            [leaf(25.), leaf(125.), leaf(-175.)],
            [(0, 1), (0, 2), (0, 3)]
        );
        for x in [-300., -100., 75., 200.] {
            assert_eq!(leaf(x), (CONTENTS_SOLID, 0));
        }
    }

    #[test]
    fn a_point_is_in_the_leaf_that_the_planes_lead_to() {
        let (mins, maxs) = (vec3(-10., -20., -30.), vec3(10., 20., 30.));
        let door = [(Vec3::ZERO, Vec3::ONE, CONTENTS_SOLID)];
        let map = MapBuilder::new()
            .solid_box(vec3(-10., -20., -40.), vec3(10., 20., -30.))
            .brush_entity(&[("classname", "func_door")], &door)
            .sealed(mins, maxs);
        let bsp = Bsp::parse(&map.build()).unwrap();
        assert_eq!(bsp.models[0].brushes, [0]);
        assert_eq!(bsp.models[1].brushes, [1]);
        for point in [Vec3::ZERO, mins + 1.0, maxs - 1.0] {
            assert_eq!(contents_at(&bsp, point), Some(0), "{point}");
        }
        for axis in Vec3::AXES {
            for point in [axis * 31.0, axis * -31.0] {
                assert_eq!(contents_at(&bsp, point), Some(CONTENTS_SOLID), "{point}");
            }
        }
    }

    #[test]
    fn a_damaged_or_missing_tree_has_no_leaf_for_a_point() {
        let plain = MapBuilder::new().solid_box(Vec3::ZERO, Vec3::ONE).build();
        assert_eq!(contents_at(&Bsp::parse(&plain).unwrap(), Vec3::ZERO), None);

        let planes = [BspPlane {
            normal: Vec3::X,
            dist: 0.0,
        }];
        let leaf = |contents| Leaf {
            contents,
            cluster: None,
            area: 0,
        };
        let at = |head, nodes: &[(i32, [i32; 2])], point| {
            let tree = LeafTree {
                head,
                nodes: nodes.to_vec(),
                leaves: vec![leaf(7), leaf(8)],
            };
            tree.leaf_at(&planes, point).map(|leaf| leaf.contents)
        };
        // Leaf 0 in front, and leaf 1 behind node 1.
        let good = [(0, [-1, 1]), (0, [-1, -2])];
        assert_eq!(at(0, &good, Vec3::X), Some(7));
        assert_eq!(at(0, &good, Vec3::ZERO), Some(7));
        assert_eq!(at(0, &good, Vec3::NEG_X), Some(8));
        assert_eq!(at(0, &good, Vec3::NAN), Some(7));

        // Around in circles.
        assert_eq!(at(0, &[(0, [0, 0])], Vec3::X), None);
        assert_eq!(at(0, &[(0, [1, 1]), (0, [0, 0])], Vec3::X), None);
        // Nodes, leaves and planes that are not there.
        assert_eq!(at(5, &good, Vec3::X), None);
        assert_eq!(at(0, &[(0, [i32::MAX, 0])], Vec3::X), None);
        assert_eq!(at(0, &[(0, [-3, 0])], Vec3::X), None);
        assert_eq!(at(0, &[(0, [i32::MIN, 0])], Vec3::X), None);
        assert_eq!(at(0, &[(1, [-1, -1])], Vec3::X), None);
        assert_eq!(at(0, &[(-1, [-1, -1])], Vec3::X), None);
        // No tree.
        assert_eq!(at(0, &[], Vec3::X), None);
        assert_eq!(at(-1, &good, Vec3::X), None);
    }

    #[test]
    fn leaves_have_contents_a_cluster_and_an_area() {
        let mut b = tree_map(&[[-2, -3]]);
        let mut lump = leaves(32);
        lump[32..40].copy_from_slice(&[1, 2, 3, 4, 0x05, 0x01, 0xff, 0xff]);
        lump[64..72].copy_from_slice(&[0, 0, 0, 0, 0xff, 0xff, 0x07, 0xfe]);
        replace(&mut b, LUMP_LEAFS, 1, &lump);
        let tree = Bsp::parse(&b).unwrap().leaf_tree;
        let leaf = |contents, cluster, area| Leaf {
            contents,
            cluster,
            area,
        };
        assert_eq!(tree.leaves()[1], leaf(0x0403_0201, Some(0x105), 0x1ff));
        assert_eq!(tree.leaves()[2], leaf(0, None, 7));
    }

    #[test]
    fn leaves_with_ambient_light_are_longer() {
        let mut b = tree_map(&[[-2, -3]]);
        replace(&mut b, LUMP_LEAFS, 0, &leaves(56));
        assert_eq!(Bsp::parse(&b).unwrap().models[0].brushes, [0, 1, 2]);
    }

    #[test]
    fn broken_node_trees_are_bad_indices() {
        for children in [[0, -1], [1, -1], [-1, -4], [i32::MIN, -1]] {
            assert_bad_index(&tree_map(&[children]), LUMP_NODES);
        }
        assert_bad_index(&tree_map(&[[1, -1], [0, -1]]), LUMP_NODES);
    }

    /// Children of `count` nodes in a chain, each with a leaf from `leaf`.
    fn chain(count: i32, leaf: impl Fn(i32) -> i32) -> Vec<[i32; 2]> {
        (1..=count)
            .map(|next| [if next < count { next } else { -1 }, leaf(next)])
            .collect()
    }

    /// `leaf_count` leaves that all list the same 65,535 leaf brushes.
    fn with_full_leaves(mut b: Vec<u8>, leaf_count: usize) -> Vec<u8> {
        let mut leaf = [0; 32];
        leaf[26..28].copy_from_slice(&u16::MAX.to_le_bytes());
        replace(&mut b, LUMP_LEAFS, 1, &leaf.repeat(leaf_count));
        let entries = [2_u16, 1, 0].map(u16::to_le_bytes).concat();
        replace(&mut b, LUMP_LEAFBRUSHES, 0, &entries.repeat(21_845));
        b
    }

    // Collecting every leaf's list in full would take gigabytes here.
    #[test]
    fn many_nodes_may_share_a_full_leaf() {
        let b = with_full_leaves(tree_map(&chain(20_000, |_| -1)), 1);
        assert_eq!(Bsp::parse(&b).unwrap().models[0].brushes, [0, 1, 2]);
    }

    #[test]
    fn many_leaves_may_share_their_brush_entries() {
        let b = with_full_leaves(tree_map(&chain(20_000, |i| -i)), 20_000);
        assert_eq!(Bsp::parse(&b).unwrap().models[0].brushes, [0, 1, 2]);
    }

    #[test]
    fn partly_overlapping_leaves_lose_no_brushes() {
        let mut b = tree_map(&[[1, -1], [-2, -3]]);
        let mut leaves = Vec::new();
        // The second lies inside the first; the third runs past its end.
        for (first, count) in [(0_u16, 3_u16), (1, 1), (2, 2)] {
            let mut leaf = [0; 32];
            leaf[24..26].copy_from_slice(&first.to_le_bytes());
            leaf[26..28].copy_from_slice(&count.to_le_bytes());
            leaves.extend(leaf);
        }
        replace(&mut b, LUMP_LEAFS, 1, &leaves);
        assert_eq!(Bsp::parse(&b).unwrap().models[0].brushes, [0, 1, 2]);
    }

    /// Models and displacements have tests of their own below.
    #[test]
    fn every_lump_is_capped() {
        let map = MapBuilder::new()
            .solid_box(Vec3::ZERO, Vec3::ONE)
            .displacement(QUAD, 2, &[0.0; 25])
            .build();
        for (capped, size, max) in [
            (LUMP_ENTITIES, 1, 32 << 20),
            (LUMP_PLANES, PLANE_SIZE, 262_144),
            (LUMP_VERTEXES, VERTEX_SIZE, 262_144),
            (LUMP_NODES, NODE_SIZE, 262_144),
            (LUMP_TEXINFO, TEXINFO_SIZE, 131_072),
            (LUMP_FACES, FACE_SIZE, 262_144),
            (LUMP_LEAFS, LEAF_SIZE, 262_144),
            (LUMP_EDGES, EDGE_SIZE, 1_024_000),
            (LUMP_SURFEDGES, SURFEDGE_SIZE, 2_048_000),
            (LUMP_LEAFBRUSHES, LEAFBRUSH_SIZE, 262_144),
            (LUMP_BRUSHES, BRUSH_SIZE, 131_072),
            (LUMP_BRUSHSIDES, BRUSHSIDE_SIZE, 2_621_440),
            (LUMP_DISP_VERTS, DISP_VERT_SIZE, 37_879_808),
        ] {
            let assert_too_many = |file: &[u8]| match Bsp::parse(file) {
                Err(BspError::TooMany { lump }) => assert_eq!(lump, capped),
                Err(error) => panic!("lump {capped}: {error}"),
                Ok(_) => panic!("lump {capped}: accepted"),
            };
            let mut b = map.clone();
            // Refused for the size it claims, before it is unpacked.
            let mut claim = LZMA_ID.to_vec();
            claim.extend(((size * max + 1) as u32).to_le_bytes());
            replace(&mut b, capped, 1, &claim);
            assert_too_many(&b);

            // This one would need hundreds of megabytes.
            if capped == LUMP_DISP_VERTS {
                continue;
            }
            // As many as are allowed, then one more.
            let start = lump_start(&map, capped);
            let length = u32_at(&map, entry(capped) + 4).unwrap() as usize;
            let mut data = map[start..start + length].to_vec();
            for (count, allowed) in [(max, true), (max + 1, false)] {
                data.resize(count * size, 0);
                let mut b = map.clone();
                replace(&mut b, capped, 1, &data);
                if allowed {
                    assert!(Bsp::parse(&b).is_ok(), "lump {capped}");
                } else {
                    assert_too_many(&b);
                }
            }
        }
    }

    #[test]
    fn model_count_is_capped() {
        let mut b = MapBuilder::new().solid_box(Vec3::ZERO, Vec3::ONE).build();
        let start = lump_start(&b, LUMP_MODELS);
        let model = b[start..start + MODEL_SIZE].to_vec();
        replace(&mut b, LUMP_MODELS, 0, &model.repeat(4096));
        assert_eq!(Bsp::parse(&b).unwrap().models.len(), 4096);
        replace(&mut b, LUMP_MODELS, 0, &model.repeat(4097));
        assert!(matches!(
            Bsp::parse(&b),
            Err(BspError::TooMany { lump: LUMP_MODELS })
        ));
    }

    /// The limits on models and brushes would allow far more.
    #[test]
    fn brushes_of_all_models_together_are_capped() {
        const BRUSHES: usize = 32_768;
        let mut b = MapBuilder::new().solid_box(Vec3::ZERO, Vec3::ONE).build();
        let start = lump_start(&b, LUMP_MODELS);
        let model = b[start..start + MODEL_SIZE].to_vec();
        // Brushes without sides, all in the leaf that every model has.
        replace(&mut b, LUMP_BRUSHES, 0, &vec![0; BRUSHES * BRUSH_SIZE]);
        let entries: Vec<u8> = (0..BRUSHES as u16).flat_map(u16::to_le_bytes).collect();
        replace(&mut b, LUMP_LEAFBRUSHES, 0, &entries);
        patch(&mut b, LUMP_LEAFS, 26, &(BRUSHES as u16).to_le_bytes());

        replace(&mut b, LUMP_MODELS, 0, &model.repeat(32));
        let models = Bsp::parse(&b).unwrap().models;
        let total: usize = models.iter().map(|m| m.brushes.len()).sum();
        assert_eq!(total, 1_048_576);
        replace(&mut b, LUMP_MODELS, 0, &model.repeat(33));
        assert!(matches!(
            Bsp::parse(&b),
            Err(BspError::TooMany { lump: LUMP_MODELS })
        ));
    }

    /// Leaves 0 and 1 list 65,535 brush entries of their own each, and every
    /// one of `models` has both.
    fn two_full_leaves(models: usize) -> Vec<u8> {
        let mut b = shared_tree(&[[-1, -2]], models);
        let mut leaves = Vec::new();
        for first in [0, u16::MAX] {
            let mut leaf = [0; 32];
            leaf[24..26].copy_from_slice(&first.to_le_bytes());
            leaf[26..28].copy_from_slice(&u16::MAX.to_le_bytes());
            leaves.extend(leaf);
        }
        replace(&mut b, LUMP_LEAFS, 1, &leaves);
        let entries = [2_u16, 1, 0].map(u16::to_le_bytes).concat();
        replace(&mut b, LUMP_LEAFBRUSHES, 0, &entries.repeat(43_690));
        b
    }

    /// Each model ends up with three brushes, but reading its leaves is work
    /// all the same.
    #[test]
    fn leaf_brushes_read_for_all_models_together_are_capped() {
        assert!(matches!(
            Bsp::parse(&two_full_leaves(4096)),
            Err(BspError::TooMany { lump: LUMP_MODELS })
        ));
    }

    #[test]
    fn models_are_read_until_their_leaf_brushes_pass_the_limit() {
        let b = two_full_leaves(2);
        let read = |max| read_models(&Lumps::new(&b).unwrap(), 3, max).map(|m| m.0.len());
        assert_eq!(read(4 * 65_535).unwrap(), 2);
        assert!(matches!(
            read(4 * 65_535 - 1),
            Err(BspError::TooMany { lump: LUMP_MODELS })
        ));
    }

    #[test]
    fn displacement_count_is_capped() {
        let mut b = raised(0);
        let start = lump_start(&b, LUMP_DISPINFO);
        let info = b[start..start + DISPINFO_SIZE].to_vec();
        replace(&mut b, LUMP_DISPINFO, 0, &info.repeat(131_072));
        assert_eq!(Bsp::parse(&b).unwrap().displacements.len(), 131_072);
        replace(&mut b, LUMP_DISPINFO, 0, &info.repeat(131_073));
        assert!(matches!(
            Bsp::parse(&b),
            Err(BspError::TooMany {
                lump: LUMP_DISPINFO
            })
        ));
    }

    /// `count` copies of a displacement of this power, all using the same
    /// entries in the vertex lump.
    fn shared_grids(power: u32, count: usize) -> Vec<u8> {
        let verts = ((1 << power) + 1_usize).pow(2);
        let mut b = MapBuilder::new()
            .displacement(QUAD, power, &vec![0.0; verts])
            .build();
        let start = lump_start(&b, LUMP_DISPINFO);
        let info = b[start..start + DISPINFO_SIZE].to_vec();
        replace(&mut b, LUMP_DISPINFO, 0, &info.repeat(count));
        b
    }

    /// The limits on displacements and their vertices would allow far more.
    #[test]
    fn grids_of_all_displacements_together_are_capped() {
        assert_eq!(MAX_DISP_GRID_VERTS, 4_194_304);
        // 289 vertices each, so 47 below the limit and then 242 above it.
        let bsp = Bsp::parse(&shared_grids(4, 14_513)).unwrap();
        assert_eq!(bsp.displacements.len(), 14_513);
        for count in [14_514, 131_072] {
            assert!(matches!(
                Bsp::parse(&shared_grids(4, count)),
                Err(BspError::TooMany {
                    lump: LUMP_DISPINFO
                })
            ));
        }
    }

    #[test]
    fn displacements_are_read_until_their_grids_pass_the_limit() {
        let mut b = shared_grids(2, 4);
        let read = |b: &[u8], max| {
            let displacements = read_displacements(&Lumps::new(b).unwrap(), &[0], max);
            displacements.map(|d| d.len())
        };
        assert_eq!(read(&b, 100).unwrap(), 4);
        // The third no longer fits. Its vertices do not exist, which would be
        // reported if it were read any further.
        patch(&mut b, LUMP_DISPINFO, 2 * DISPINFO_SIZE + 12, &[0xff; 4]);
        assert!(matches!(
            read(&b, 74),
            Err(BspError::TooMany {
                lump: LUMP_DISPINFO
            })
        ));
        assert!(matches!(
            read(&b, 75),
            Err(BspError::BadIndex {
                lump: LUMP_DISPINFO
            })
        ));
    }

    /// `count` models that all have the tree of `tree_map(children)`.
    fn shared_tree(children: &[[i32; 2]], count: usize) -> Vec<u8> {
        let mut b = tree_map(children);
        let start = lump_start(&b, LUMP_MODELS);
        let model = b[start..start + MODEL_SIZE].to_vec();
        replace(&mut b, LUMP_MODELS, 0, &model.repeat(count));
        b
    }

    #[test]
    fn nodes_visited_by_all_models_together_are_capped() {
        // One visit more than there are nodes is allowed for every model.
        for (nodes, models, allowed) in [
            (2, 2, true),
            (3, 2, false),
            (1, 4096, true),
            (2, 3, false),
            (20_000, 1, true),
            (20_000, 4096, false),
        ] {
            let result = Bsp::parse(&shared_tree(&chain(nodes, |_| -2), models));
            match result {
                Ok(bsp) => {
                    assert!(allowed, "{nodes} nodes, {models} models");
                    assert!(bsp.models.iter().all(|m| m.brushes == [1, 2]));
                }
                Err(BspError::TooMany { lump: LUMP_MODELS }) => {
                    assert!(!allowed, "{nodes} nodes, {models} models");
                }
                Err(error) => panic!("{nodes} nodes, {models} models: {error}"),
            }
        }
    }

    /// As the map compiler writes them.
    #[test]
    fn models_with_trees_of_their_own_are_read_in_full() {
        let mut b = shared_tree(&[[1, -1], [-1, -2], [3, -3], [-1, -1], [-2, -3]], 3);
        for (model, head) in [0_i32, 2, 4].into_iter().enumerate() {
            let at = model * MODEL_SIZE + 36;
            patch(&mut b, LUMP_MODELS, at, &head.to_le_bytes());
        }
        let models = Bsp::parse(&b).unwrap().models;
        let brushes: Vec<_> = models.iter().map(|m| m.brushes.as_slice()).collect();
        assert_eq!(brushes, [&[1, 2][..], &[0, 1], &[0, 1, 2]]);
    }

    #[test]
    fn maps_with_many_brush_entities_are_read_in_full() {
        let mut map = MapBuilder::new().solid_box(Vec3::ZERO, Vec3::ONE);
        for _ in 0..50 {
            let cube = (Vec3::ZERO, Vec3::ONE, CONTENTS_SOLID);
            map = map.brush_entity(&[("classname", "func_wall")], &[cube, cube]);
        }
        let models = Bsp::parse(&map.build()).unwrap().models;
        assert_eq!(models.len(), 51);
        assert_eq!(models[50].brushes, [99, 100]);
    }
}
