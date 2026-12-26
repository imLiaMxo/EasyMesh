//! Turns collision shapes, placed in the world, into brushes that boxes can be
//! swept against.

use std::collections::btree_map::{BTreeMap, Entry};

use glam::{Mat3, Vec3};

use super::ConvexPiece;
use crate::collision::brush::{encloses, Brush, BrushSide};

/// Where a prop stands. A point of its model is scaled, then turned, then moved.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub origin: Vec3,
    /// Pitch, yaw and roll in degrees.
    pub angles: Vec3,
    pub scale: f32,
}

impl Placement {
    /// Whether something can stand there: the numbers are finite, not far
    /// outside any map, and do not shrink it to nothing.
    pub(crate) fn is_usable(&self) -> bool {
        usable(self.origin) && self.angles.is_finite() && self.scale.is_finite() && self.scale > 0.0
    }
}

/// What became of a convex piece.
#[derive(Clone, Debug)]
pub enum Hull {
    /// The shape that the piece's faces enclose. For a convex piece that is the
    /// piece. If it is damaged and not convex, faces that would cut parts off are
    /// left out, and the brush covers more than the piece.
    Exact(Brush),
    /// Only the axis-aligned box around the piece, which is too complicated or
    /// whose usable faces do not enclose it.
    Boxed(Brush),
}

impl Hull {
    pub fn into_brush(self) -> Brush {
        match self {
            Hull::Exact(brush) | Hull::Boxed(brush) => brush,
        }
    }
}

/// Maps reach 16,384 units from the origin, so anything beyond this is damaged.
/// Within it no calculation here overflows.
const MAX_COORDINATE: f32 = 1e6;

/// A piece is flat if its points are all this close to one plane. To that is
/// added the share of its coordinates that may be rounding.
const FLAT: f32 = 0.01;
const ROUNDING: f32 = 1e-6;

/// Triangles lower than this have no reliable direction. Nor do edges shorter
/// than this, or that leave less than the second number of a unit vector when
/// crossed with an axis.
const MIN_TRIANGLE_HEIGHT: f32 = 1e-3;
const MIN_CROSS: f32 = 1e-4;

/// Planes are the same if their normals differ by no more than one of the first
/// two, and what the one was made from is no farther from the other than the
/// last. How far a box reaches along two normals differs by their difference
/// times its size, so bevels, which exist to get that right, have to be closer.
const SAME_FACE_NORMAL: f32 = 1e-3;
const SAME_BEVEL_NORMAL: f32 = 1e-5;
const SAME_DISTANCE: f32 = 0.01;

/// How far points may lie outside a plane that is taken for a face or a bevel.
/// The plane is then moved out to the outermost point.
const OUTSIDE: f32 = 0.05;

/// Every trace that comes near a brush goes through all of its sides, so a piece
/// that needs more becomes a box. Triangles that are rejected as faces count too,
/// repeated ones every time, as each takes a look at all points.
pub(crate) const MAX_SIDES: usize = 512;
/// A convex solid with `MAX_SIDES` faces has at most 1,530 edges and 1,020
/// corners. These leave room for repeated points and points inside faces, and
/// limit how long a damaged file can keep the edge bevels busy.
pub(crate) const MAX_EDGES: usize = 2_000;
const MAX_POINTS: usize = 4_096;

/// The corners of a box, numbered with one bit per axis, form these triangles.
const BOX_TRIANGLES: [[u16; 3]; 12] = [
    [1, 3, 5],
    [3, 7, 5],
    [0, 4, 2],
    [2, 4, 6],
    [2, 6, 3],
    [3, 6, 7],
    [0, 1, 4],
    [1, 5, 4],
    [4, 5, 6],
    [5, 7, 6],
    [0, 2, 1],
    [1, 2, 3],
];

/// The rotation that the engine makes of pitch, yaw and roll in degrees: roll
/// about x, then pitch about y, then yaw about z. Positive pitch looks down.
pub fn angle_matrix(angles: Vec3) -> Mat3 {
    let (sin_pitch, cos_pitch) = sin_cos_degrees(angles.x);
    let (sin_yaw, cos_yaw) = sin_cos_degrees(angles.y);
    let (sin_roll, cos_roll) = sin_cos_degrees(angles.z);
    // Each is where one axis of the model ends up.
    Mat3::from_cols(
        Vec3::new(cos_pitch * cos_yaw, cos_pitch * sin_yaw, -sin_pitch),
        Vec3::new(
            sin_pitch * (sin_roll * cos_yaw) - cos_roll * sin_yaw,
            sin_pitch * (sin_roll * sin_yaw) + cos_roll * cos_yaw,
            sin_roll * cos_pitch,
        ),
        Vec3::new(
            sin_pitch * (cos_roll * cos_yaw) + sin_roll * sin_yaw,
            sin_pitch * (cos_roll * sin_yaw) - sin_roll * cos_yaw,
            cos_roll * cos_pitch,
        ),
    )
}

/// The sine and cosine, the same on every machine.
///
/// The standard library's functions may differ in the last bit from one platform
/// to another, which could end up in the generated mesh. This only adds,
/// subtracts, multiplies and takes exact remainders, all in f64, and rounds once
/// at the end. Multiples of 90 degrees come out as exactly 0, 1 or -1.
fn sin_cos_degrees(degrees: f32) -> (f32, f32) {
    let within_turn = f64::from(degrees) % 360.0;
    let quarters = (within_turn / 90.0).round();
    let x = (within_turn - quarters * 90.0) * (std::f64::consts::PI / 180.0);
    // At most 45 degrees are left, for which the terms of the Taylor series that
    // are not here are too small to matter even in f64.
    let square = x * x;
    let series = |terms: [f64; 9]| terms.iter().rev().fold(0.0, |sum, t| sum * square + t);
    let sin = x * series(SINE_TERMS);
    let cos = series(COSINE_TERMS);
    let (sin, cos) = match (quarters as i32).rem_euclid(4) {
        0 => (sin, cos),
        1 => (cos, -sin),
        2 => (-sin, -cos),
        _ => (-cos, sin),
    };
    // Adding zero turns -0 into 0.
    (sin as f32 + 0.0, cos as f32 + 0.0)
}

/// One over the factorials of 1, 3, 5 and so on, with alternating signs.
const SINE_TERMS: [f64; 9] = [
    1.0,
    -1.0 / 6.0,
    1.0 / 120.0,
    -1.0 / 5_040.0,
    1.0 / 362_880.0,
    -1.0 / 39_916_800.0,
    1.0 / 6_227_020_800.0,
    -1.0 / 1_307_674_368_000.0,
    1.0 / 355_687_428_096_000.0,
];

/// One over the factorials of 0, 2, 4 and so on, with alternating signs.
const COSINE_TERMS: [f64; 9] = [
    1.0,
    -1.0 / 2.0,
    1.0 / 24.0,
    -1.0 / 720.0,
    1.0 / 40_320.0,
    -1.0 / 3_628_800.0,
    1.0 / 479_001_600.0,
    -1.0 / 87_178_291_200.0,
    1.0 / 20_922_789_888_000.0,
];

/// The brush for a piece of a model's collision shape. It has the bevels that
/// make a player-sized box stop where the shape itself would stop it, to within
/// about a hundredth of a unit. Where faces meet at so small an angle that they
/// are merged into one, it can be up to a tenth.
///
/// `None` if the piece is flat or if it, or its placement, is not usable. Points
/// and triangles need not be valid.
pub fn piece_to_brush(piece: &ConvexPiece, at: &Placement, contents: u32) -> Option<Hull> {
    hull(&piece.points, &piece.triangles, at, contents)
}

/// The brush for the box `mins..maxs` in a model's space. `None` if the box is
/// flat or inside out or if it, or its placement, is not usable.
pub fn box_to_brush(mins: Vec3, maxs: Vec3, at: &Placement, contents: u32) -> Option<Brush> {
    if !mins.cmplt(maxs).all() {
        return None;
    }
    let corner = |i: usize| {
        let upper = |axis: usize| i >> axis & 1 == 1;
        Vec3::from_array(std::array::from_fn(|axis| {
            if upper(axis) {
                maxs[axis]
            } else {
                mins[axis]
            }
        }))
    };
    let corners: [Vec3; 8] = std::array::from_fn(corner);
    hull(&corners, &BOX_TRIANGLES, at, contents).map(Hull::into_brush)
}

fn hull(points: &[Vec3], triangles: &[[u16; 3]], at: &Placement, contents: u32) -> Option<Hull> {
    if !at.is_usable() {
        return None;
    }
    // The brush is built around the prop's origin and then moved into place, so
    // that props far out in the map are not less precise.
    let rotation = angle_matrix(at.angles);
    let points: Vec<_> = points.iter().map(|&p| rotation * (p * at.scale)).collect();
    if !points.iter().copied().all(usable) || is_flat(&points) {
        return None;
    }
    let mins = points.iter().copied().fold(Vec3::INFINITY, Vec3::min);
    let maxs = points.iter().copied().fold(Vec3::NEG_INFINITY, Vec3::max);
    match sides_of(&points, triangles, mins, maxs) {
        Some(sides) => {
            let brush = Brush {
                sides,
                contents,
                mins,
                maxs,
            };
            brush.moved_by(at.origin).map(Hull::Exact)
        }
        None => {
            let brush = Brush::from_box(mins, maxs, contents);
            brush.moved_by(at.origin).map(Hull::Boxed)
        }
    }
}

/// Whether a position is a number that can be calculated with.
fn usable(p: Vec3) -> bool {
    p.abs().cmple(Vec3::splat(MAX_COORDINATE)).all()
}

/// Whether the points are all close to one plane, or there are none.
fn is_flat(points: &[Vec3]) -> bool {
    let Some(&a) = points.first() else {
        return true;
    };
    let largest = points.iter().fold(Vec3::ZERO, |m, p| m.max(p.abs()));
    let tolerance = FLAT + ROUNDING * largest.max_element();
    let farthest = |distance: &dyn Fn(Vec3) -> f32| {
        let mut best = (a, 0.0);
        for &p in points {
            let d = distance(p);
            if d > best.1 {
                best = (p, d);
            }
        }
        best
    };

    let (b, length) = farthest(&|p| p.distance(a));
    if length <= tolerance {
        return true;
    }
    let along = (b - a) / length;
    let (c, width) = farthest(&|p| (p - a).cross(along).length());
    if width <= tolerance {
        return true;
    }
    let normal = (c - a).cross(along) / width;
    let (_, thickness) = farthest(&|p| (p - a).dot(normal).abs());
    thickness <= tolerance
}

/// An edge of the solid, or a line across one of its faces.
struct Edge {
    ends: [Vec3; 2],
    /// The side that the first triangle with this edge is part of.
    side: usize,
    /// How many triangles after the first have this edge.
    others: usize,
    /// One of the others is part of another side.
    between_sides: bool,
}

impl Edge {
    /// Whether this is only where a flat face is cut into triangles.
    fn is_inside_face(&self) -> bool {
        self.others > 0 && !self.between_sides
    }
}

/// The faces, then the axial bevels, then the edge bevels of the solid. `None`
/// if the triangles do not form a convex solid or there are too many sides.
///
/// Every side touches the outermost point in its direction, so none cuts into
/// the solid, whatever the triangles are.
fn sides_of(
    points: &[Vec3],
    triangles: &[[u16; 3]],
    mins: Vec3,
    maxs: Vec3,
) -> Option<Vec<BrushSide>> {
    if points.len() > MAX_POINTS {
        return None;
    }
    let (mut sides, edges) = faces(points, triangles)?;
    let edges: Vec<_> = edges.iter().filter(|e| !e.is_inside_face()).collect();
    // The last of these takes by far the longest.
    if sides.len() < 4 || edges.len() > MAX_EDGES || !encloses(&sides) {
        return None;
    }

    for axis in Vec3::AXES {
        for (normal, dist) in [(axis, maxs.dot(axis)), (-axis, -mins.dot(axis))] {
            if !sides.iter().any(|s| s.normal == normal) {
                sides.push(side(normal, dist, true));
            }
        }
    }

    // With these, the sides include all the directions that the solid's sum with
    // a box can face in.
    for Edge { ends, .. } in edges {
        let along = ends[1] - ends[0];
        let length = along.length();
        if length < MIN_TRIANGLE_HEIGHT {
            continue;
        }
        for axis in Vec3::AXES {
            let cross = (along / length).cross(axis);
            let size = cross.length();
            if size < MIN_CROSS {
                continue;
            }
            for normal in [cross / size, -cross / size] {
                if find_same(&sides, normal, SAME_BEVEL_NORMAL, ends).is_some() {
                    continue;
                }
                if let Some(dist) = supporting(points, normal, ends[0]) {
                    sides.push(side(normal, dist, true));
                }
            }
        }
        if sides.len() > MAX_SIDES {
            return None;
        }
    }
    (sides.len() <= MAX_SIDES).then_some(sides)
}

/// A side for every different plane among the triangles, and the edges of the
/// triangles that are part of one. Both are in the order that they first appear
/// in. `None` if there are too many planes.
fn faces(points: &[Vec3], triangles: &[[u16; 3]]) -> Option<(Vec<BrushSide>, Vec<Edge>)> {
    let centroid = points.iter().sum::<Vec3>() / points.len() as f32;
    let mut sides = Vec::new();
    let mut rejected = 0;
    let mut edges: Vec<Edge> = Vec::new();
    let mut edge_of = BTreeMap::new();
    for triangle in triangles {
        if sides.len() + rejected > MAX_SIDES {
            return None;
        }
        let [Some(&a), Some(&b), Some(&c)] = triangle.map(|i| points.get(usize::from(i))) else {
            continue;
        };
        let cross = (b - a).cross(c - a);
        let doubled_area = cross.length();
        let longest = a.distance(b).max(b.distance(c)).max(c.distance(a));
        if doubled_area <= longest * MIN_TRIANGLE_HEIGHT {
            continue;
        }
        let mut normal = cross / doubled_area;
        if (centroid - a).dot(normal) > 0.0 {
            normal = -normal;
        }

        let index = if let Some(known) = find_same(&sides, normal, SAME_FACE_NORMAL, &[a, b, c]) {
            known
        } else if let Some(dist) = supporting(points, normal, a) {
            sides.push(side(normal, dist, false));
            sides.len() - 1
        } else {
            rejected += 1;
            continue;
        };

        let [i, j, k] = *triangle;
        for (from, to) in [(i, j), (j, k), (k, i)] {
            match edge_of.entry((from.min(to), from.max(to))) {
                Entry::Occupied(known) => {
                    let edge: &mut Edge = &mut edges[*known.get()];
                    edge.others += 1;
                    edge.between_sides |= edge.side != index;
                }
                Entry::Vacant(new) => {
                    new.insert(edges.len());
                    edges.push(Edge {
                        ends: [from, to].map(|i| points[usize::from(i)]),
                        side: index,
                        others: 0,
                        between_sides: false,
                    });
                }
            }
        }
    }
    Some((sides, edges))
}

fn side(normal: Vec3, dist: f32, bevel: bool) -> BrushSide {
    BrushSide {
        normal,
        dist,
        surface_flags: 0,
        bevel,
    }
}

/// The side that a plane with this normal through `corners` would repeat.
///
/// Comparing at the corners rather than at the origin keeps large faces that
/// meet at a very small angle apart.
fn find_same(
    sides: &[BrushSide],
    normal: Vec3,
    same_normal: f32,
    corners: &[Vec3],
) -> Option<usize> {
    sides.iter().position(|s| {
        s.normal.distance(normal) <= same_normal
            && corners
                .iter()
                .all(|c| (s.dist - s.normal.dot(*c)).abs() <= SAME_DISTANCE)
    })
}

/// How far the points reach along `normal`, or `None` if that is well outside
/// the plane through `on_plane`.
fn supporting(points: &[Vec3], normal: Vec3, on_plane: Vec3) -> Option<f32> {
    let reach = points.iter().map(|p| p.dot(normal));
    let dist = reach.fold(f32::NEG_INFINITY, f32::max);
    (dist - on_plane.dot(normal) <= OUTSIDE).then_some(dist)
}

#[cfg(test)]
mod tests {
    use std::f32::consts::FRAC_1_SQRT_2;
    use std::time::{Duration, Instant};

    use glam::{vec3, DMat3, DVec3};

    use super::*;
    use crate::collision::{Trace, CONTENTS_SOLID, DIST_EPSILON};
    use crate::props::phy::tests::{box_piece, real_collisions, tetrahedron};

    const HERE: Placement = Placement {
        origin: Vec3::ZERO,
        angles: Vec3::ZERO,
        scale: 1.0,
    };
    const WIDE: (Vec3, Vec3) = (vec3(-16., -16., 0.), vec3(16., 16., 72.));

    fn at(origin: Vec3, angles: Vec3, scale: f32) -> Placement {
        Placement {
            origin,
            angles,
            scale,
        }
    }

    fn turned(angles: Vec3) -> Placement {
        at(Vec3::ZERO, angles, 1.0)
    }

    #[track_caller]
    fn exact(piece: &ConvexPiece, at: &Placement) -> Brush {
        match piece_to_brush(piece, at, CONTENTS_SOLID) {
            Some(Hull::Exact(brush)) => brush,
            other => panic!("{other:?}"),
        }
    }

    #[track_caller]
    fn assert_boxed(piece: &ConvexPiece, at: &Placement, mins: Vec3, maxs: Vec3) {
        let Some(Hull::Boxed(brush)) = piece_to_brush(piece, at, 7) else {
            panic!("not boxed");
        };
        assert_eq!((brush.mins, brush.maxs, brush.contents), (mins, maxs, 7));
        let plain = Brush::from_box(mins, maxs, 7);
        assert_eq!(planes(&brush), planes(&plain));
    }

    fn planes(brush: &Brush) -> Vec<(Vec3, f32, bool)> {
        let plane = |s: &BrushSide| (s.normal, s.dist, s.bevel);
        brush.sides.iter().map(plane).collect()
    }

    fn sweep(brush: &Brush, start: Vec3, end: Vec3, (mins, maxs): (Vec3, Vec3)) -> Trace {
        let mut trace = Trace::miss(end);
        brush.sweep(start, end, mins, maxs, &mut trace);
        trace
    }

    fn is_inside(brush: &Brush, p: Vec3) -> bool {
        let tiny = Vec3::splat(0.001);
        sweep(brush, p, p, (-tiny, tiny)).start_solid
    }

    /// Fixed-seed pseudo-random numbers.
    struct Lcg(u32);

    impl Lcg {
        fn between(&mut self, low: f32, high: f32) -> f32 {
            self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            low + (high - low) * ((self.0 >> 8) as f32 / (1 << 24) as f32)
        }

        fn point(&mut self, reach: f32) -> Vec3 {
            Vec3::from_array(std::array::from_fn(|_| self.between(-reach, reach)))
        }

        /// A sweep towards the surroundings of `center`, and the box to move.
        fn sweep(&mut self, center: Vec3, reach: f32) -> (Vec3, Vec3, (Vec3, Vec3)) {
            let start = center + self.point(3.0 * reach);
            let through = center + self.point(1.2 * reach);
            let end = start + (through - start) * self.between(0.5, 2.5);
            let hull = match (self.0 >> 16) % 4 {
                0 => WIDE,
                1 => (Vec3::ZERO, Vec3::ZERO),
                2 => (vec3(-0.45, -0.45, 0.), vec3(0.45, 0.45, 55.)),
                _ => (vec3(-3., -20., -7.), vec3(11., 5., 2.)),
            };
            (start, end, hull)
        }
    }

    /// A solid to compare with, which shares no code with the brushes.
    struct Reference {
        points: Vec<DVec3>,
        axes: Vec<DVec3>,
    }

    impl Reference {
        fn new(piece: &ConvexPiece, at: &Placement) -> Reference {
            // The product of three plain rotations.
            let radians = at.angles.as_dvec3() * std::f64::consts::PI / 180.0;
            let rotation = DMat3::from_rotation_z(radians.y)
                * DMat3::from_rotation_y(radians.x)
                * DMat3::from_rotation_x(radians.z);
            let place =
                |p: &Vec3| at.origin.as_dvec3() + rotation * p.as_dvec3() * f64::from(at.scale);
            let points: Vec<_> = piece.points.iter().map(place).collect();

            let mut axes = DVec3::AXES.to_vec();
            for triangle in &piece.triangles {
                let [a, b, c] = triangle.map(|i| points[usize::from(i)]);
                axes.push((b - a).cross(c - a));
                for edge in [b - a, c - b, a - c] {
                    axes.extend(DVec3::AXES.map(|axis| edge.cross(axis)));
                }
            }
            let mut different: Vec<DVec3> = Vec::new();
            for axis in axes.iter().filter(|axis| axis.length() > 1e-6) {
                let axis = axis.normalize();
                if !different.iter().any(|d| d.dot(axis).abs() > 1.0 - 1e-14) {
                    different.push(axis);
                }
            }
            Reference {
                points,
                axes: different,
            }
        }

        /// The widest gap that any separating axis shows between the solid and
        /// the box at `p`; negative if they overlap.
        fn gap(&self, p: DVec3, (mins, maxs): (Vec3, Vec3)) -> f64 {
            let (mins, maxs) = (p + mins.as_dvec3(), p + maxs.as_dvec3());
            let (center, half) = ((mins + maxs) / 2.0, (maxs - mins) / 2.0);
            let gap = |axis: &DVec3| {
                let along = self.points.iter().map(|q| (*q - center).dot(*axis));
                let (low, high) = along.fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), d| {
                    (l.min(d), h.max(d))
                });
                let reach = half.dot(axis.abs());
                (low - reach).max(-high - reach)
            };
            self.axes.iter().map(gap).fold(f64::NEG_INFINITY, f64::max)
        }
    }

    /// The rounding of f32 at the few hundred units that these tests cover, for
    /// a plane through three rounded points and a position in a sweep.
    const ROUNDED: f64 = 2e-3;

    /// Compares sweeps with moving the box in small steps. Returns how many of
    /// them hit, missed and started inside.
    #[track_caller]
    fn compare(piece: &ConvexPiece, at: &Placement, seed: u32) -> [usize; 3] {
        compare_within(ROUNDED, piece, at, seed)
    }

    #[track_caller]
    fn compare_within(
        tolerance: f64,
        piece: &ConvexPiece,
        at: &Placement,
        seed: u32,
    ) -> [usize; 3] {
        const EPSILON: f64 = DIST_EPSILON as f64;
        const STEPS: u32 = 250;

        let brush = exact(piece, at);
        let reference = Reference::new(piece, at);
        let center = (brush.mins + brush.maxs) / 2.0;
        let reach = (brush.maxs - brush.mins).max_element() / 2.0;
        let mut random = Lcg(seed);
        let mut seen = [0; 3];
        for _ in 0..300 {
            let (start, end, hull) = random.sweep(center, reach);
            let found = sweep(&brush, start, end, hull);
            let gap_at = |t: f64| {
                let p = start.as_dvec3().lerp(end.as_dvec3(), t);
                reference.gap(p, hull)
            };
            let context = format!("{start} to {end} with {hull:?}: {found:?}");

            let at_start = gap_at(0.0);
            if found.start_solid {
                assert!(at_start <= tolerance, "{at_start}: {context}");
                seen[2] += 1;
                continue;
            }
            assert!(at_start >= -tolerance, "{at_start}: {context}");

            // On the way to where it stops, a box never comes closer than it is
            // there. If nothing stops it, it may touch but not overlap.
            let hit = found.fraction < 1.0;
            let least = if hit { at_start.min(EPSILON) } else { 0.0 };
            for step in 0..=STEPS {
                let t = f64::from(found.fraction) * f64::from(step) / f64::from(STEPS);
                let gap = gap_at(t);
                assert!(gap >= least - tolerance, "{gap} at {t}: {context}");
            }
            if hit {
                let gap = gap_at(f64::from(found.fraction));
                assert!((gap - least).abs() <= tolerance, "{gap}: {context}");
                let normal = found.normal.as_dvec3();
                assert!((normal.length() - 1.0).abs() < 1e-6, "{context}");
                seen[0] += 1;
            } else {
                seen[1] += 1;
            }
        }
        seen
    }

    /// The convex hull of points of which no four are in one plane. Its
    /// triangles face either way.
    fn hull_of(points: Vec<Vec3>) -> ConvexPiece {
        let mut triangles = Vec::new();
        let count = points.len();
        for i in 0..count {
            for j in i + 1..count {
                for k in j + 1..count {
                    let [a, b, c] = [i, j, k].map(|i| points[i].as_dvec3());
                    let normal = (b - a).cross(c - a);
                    let others = (0..count).filter(|n| ![i, j, k].contains(n));
                    let sides: Vec<_> = others
                        .map(|n| (points[n].as_dvec3() - a).dot(normal) > 0.0)
                        .collect();
                    if sides.iter().all(|s| *s == sides[0]) {
                        triangles.push([i, j, k].map(|i| i as u16));
                    }
                }
            }
        }
        ConvexPiece { points, triangles }
    }

    /// `rings` rings of `around` points on a ball, and its poles.
    fn ball(radius: f32, rings: u16, around: u16) -> ConvexPiece {
        let mut points = vec![vec3(0., 0., radius), vec3(0., 0., -radius)];
        let mut triangles = Vec::new();
        let point = |ring: u16, i: u16| 2 + ring * around + i % around;
        for ring in 0..rings {
            let down = f32::from(ring + 1) / f32::from(rings + 1) * std::f32::consts::PI;
            for i in 0..around {
                let turn = f32::from(i) / f32::from(around) * std::f32::consts::TAU;
                let flat = vec3(turn.cos(), turn.sin(), 0.0) * down.sin();
                points.push((flat + Vec3::Z * down.cos()) * radius);
                let (a, b) = (point(ring, i), point(ring, i + 1));
                if ring == 0 {
                    triangles.push([0, a, b]);
                }
                if ring + 1 < rings {
                    let (c, d) = (point(ring + 1, i), point(ring + 1, i + 1));
                    triangles.extend([[a, c, b], [b, c, d]]);
                } else {
                    triangles.push([1, b, a]);
                }
            }
        }
        ConvexPiece { points, triangles }
    }

    fn long_box() -> ConvexPiece {
        box_piece(vec3(0., -8., 0.), vec3(100., 8., 16.))
    }

    #[test]
    fn unrotated_box_piece_equals_from_box() {
        let (mins, maxs) = (vec3(-13.7, 2.1, -40.3), vec3(9.9, 50.6, -11.1));
        let origin = vec3(1003.3, -517.9, 64.2);
        let piece = box_piece(mins, maxs);
        let brush = exact(&piece, &at(origin, Vec3::ZERO, 1.0));
        let expected = Brush::from_box(mins + origin, maxs + origin, CONTENTS_SOLID);
        assert_eq!((brush.mins, brush.maxs), (expected.mins, expected.maxs));
        assert_eq!(brush.sides.len(), 6);
        assert!(brush.sides.iter().all(|s| !s.bevel && s.surface_flags == 0));

        let mut random = Lcg(1);
        let mut hits = 0;
        for _ in 0..500 {
            let (start, end, hull) = random.sweep((expected.mins + expected.maxs) / 2.0, 30.0);
            let found = sweep(&brush, start, end, hull);
            assert_eq!(found, sweep(&expected, start, end, hull));
            hits += usize::from(found.fraction < 1.0);
        }
        assert!((50..450).contains(&hits), "{hits}");
        let seen = compare(&piece, &at(origin, Vec3::ZERO, 1.0), 2);
        assert!(seen.iter().all(|n| *n > 5), "{seen:?}");
    }

    #[test]
    fn yaw_90_turns_x_into_y() {
        let brush = exact(&long_box(), &turned(vec3(0., 90., 0.)));
        assert_eq!(brush.mins, vec3(-8., 0., 0.));
        assert_eq!(brush.maxs, vec3(8., 100., 16.));
        assert_eq!(brush.sides.len(), 6);
        let across = |x: f32, y: f32| {
            let (start, end) = (vec3(x, y, 60.), vec3(x, y, -60.));
            sweep(&brush, start, end, (Vec3::ZERO, Vec3::ZERO)).fraction
        };
        assert!(across(0., 90.) < 1.0);
        assert_eq!(across(90., 0.), 1.0);
    }

    #[test]
    fn quarter_turns_are_exact() {
        let quarters = [0., 90., 180., 270., 360., -90., -180., -270., -360., 450.];
        for pitch in quarters {
            for yaw in quarters {
                for roll in quarters {
                    let matrix = angle_matrix(vec3(pitch, yaw, roll));
                    let entries = matrix.to_cols_array();
                    assert!(entries.iter().all(|e| [-1., 0., 1.].contains(e)));
                    assert_eq!(matrix.determinant(), 1.0);
                }
            }
        }
        assert_eq!(angle_matrix(Vec3::ZERO), Mat3::IDENTITY);
        assert_eq!(angle_matrix(vec3(0., -90., 0.)) * Vec3::X, Vec3::NEG_Y);
        assert_eq!(angle_matrix(vec3(0., 180., 0.)) * Vec3::X, Vec3::NEG_X);
    }

    #[test]
    fn sine_and_cosine_are_the_same_everywhere() {
        // Worked out with 60 digits and rounded to f32 once.
        let expected = [
            (0.0, 0x0000_0000, 0x3f80_0000),
            (30.0, 0x3f00_0000, 0x3f5d_b3d7),
            (45.0, 0x3f35_04f3, 0x3f35_04f3),
            (60.0, 0x3f5d_b3d7, 0x3f00_0000),
            (90.0, 0x3f80_0000, 0x0000_0000),
            (123.456, 0x3f55_954d, 0xbf0d_21c4),
            (-17.25, 0xbe97_d44c, 0x3f74_7c30),
            (359.9, 0xbae4_c714, 0x3f7f_ffe6),
            (720.5, 0x3c0e_f9be, 0x3f7f_fd81),
            (1e6, 0xbf7c_1c5c, 0x3e31_d0d4),
        ];
        for (degrees, sin, cos) in expected {
            let (found_sin, found_cos) = sin_cos_degrees(degrees);
            let found = (found_sin.to_bits(), found_cos.to_bits());
            assert_eq!(found, (sin, cos), "{degrees}: {found:08x?}");
        }

        for quarter in -40..=40 {
            let expected = match i32::rem_euclid(quarter, 4) {
                0 => (0.0, 1.0),
                1 => (1.0, 0.0),
                2 => (0.0, -1.0),
                _ => (-1.0, 0.0),
            };
            assert_eq!(sin_cos_degrees(quarter as f32 * 90.0), expected);
        }
    }

    #[test]
    fn sine_and_cosine_agree_with_the_platform() {
        let (mut most_ulps, mut most_apart) = (0, 0.0_f64);
        for i in (0..=36_000).filter(|i| i % 9_000 != 0) {
            let degrees = i as f32 / 100.0;
            let (sin, cos) = sin_cos_degrees(degrees);
            let (real_sin, real_cos) = f64::from(degrees).to_radians().sin_cos();
            for (found, real) in [(sin, real_sin), (cos, real_cos)] {
                let ulps = found.to_bits().abs_diff((real as f32).to_bits());
                assert!(ulps <= 1, "{degrees}: {found} is not {real}");
                most_ulps = most_ulps.max(ulps);
                most_apart = most_apart.max((f64::from(found) - real).abs());
            }
        }
        println!("at most {most_ulps} ulps and {most_apart:e} apart");
    }

    #[test]
    fn pitch_and_roll_follow_the_engine_convention() {
        assert_eq!(angle_matrix(vec3(90., 0., 0.)) * Vec3::X, Vec3::NEG_Z);
        assert_eq!(angle_matrix(vec3(0., 0., 90.)) * Vec3::Y, Vec3::Z);

        // Pitch 30, yaw 45, roll 60, worked out on paper from the engine's
        // formula: with h = sqrt(1/2) and q = sqrt(3), the sines are 1/2, h and
        // q/2 and the cosines q/2, h and 1/2.
        let (h, q) = (FRAC_1_SQRT_2, 3.0_f32.sqrt());
        let rows = [
            [q / 2. * h, (q / 4. - 0.5) * h, (0.25 + q / 2.) * h],
            [q / 2. * h, (q / 4. + 0.5) * h, (0.25 - q / 2.) * h],
            [-0.5, 0.75, q / 4.],
        ];
        let matrix = angle_matrix(vec3(30., 45., 60.));
        for (row, expected) in rows.iter().enumerate() {
            for (column, expected) in expected.iter().enumerate() {
                let found = matrix.col(column)[row];
                assert!((found - expected).abs() < 1e-6, "[{row}][{column}] {found}");
            }
        }
    }

    #[test]
    fn scale_and_origin_apply() {
        let origin = vec3(1000., -2000., 64.);
        let brush = exact(&long_box(), &at(origin, vec3(0., 90., 0.), 1.5));
        assert_eq!(brush.mins, origin + vec3(-12., 0., 0.));
        assert_eq!(brush.maxs, origin + vec3(12., 150., 24.));
        assert_eq!(brush.contents, CONTENTS_SOLID);
        let (start, end) = (origin + vec3(0., 50., 200.), origin + vec3(0., 50., 0.));
        let trace = sweep(&brush, start, end, WIDE);
        assert_eq!(trace.normal, Vec3::Z);
        assert!((trace.endpos.z - (64. + 24. + DIST_EPSILON)).abs() < 1e-3);
    }

    #[test]
    fn a_rotated_box_is_swept_exactly() {
        let piece = box_piece(Vec3::splat(-32.), Vec3::splat(32.));
        let yawed = turned(vec3(0., 45., 0.));
        let brush = exact(&piece, &yawed);
        let corner = 32.0 * std::f32::consts::SQRT_2;
        let slide = |x: f32| sweep(&brush, vec3(x, -200., 0.), vec3(x, 200., 0.), WIDE);
        assert_eq!(slide(corner + 16. + 1.).fraction, 1.0);
        assert!(slide(corner + 16. - 1.).fraction < 1.0);

        // Aimed at a face, the corner of the hull stops just short of it.
        let direction = vec3(FRAC_1_SQRT_2, FRAC_1_SQRT_2, 0.);
        let trace = sweep(&brush, direction * 200., Vec3::ZERO, WIDE);
        assert!(trace.normal.abs_diff_eq(direction, 1e-6));
        let clear = trace.endpos.dot(direction) - 32. - 16. * std::f32::consts::SQRT_2;
        assert!((clear - DIST_EPSILON).abs() < 1e-3, "{clear}");

        for (seed, at) in [
            yawed,
            turned(vec3(0., 17., 0.)),
            at(vec3(300., -200., 64.), vec3(25., -130., 70.), 0.75),
        ]
        .iter()
        .enumerate()
        {
            let seen = compare(&piece, at, seed as u32);
            assert!(seen.iter().all(|n| *n > 5), "{seen:?}");
        }
    }

    #[test]
    fn a_barely_tilted_box_is_swept_closely() {
        // Every edge bevel is almost a face or an axial bevel, but not the same.
        let piece = box_piece(Vec3::splat(-32.), Vec3::splat(32.));
        for (seed, tilt) in [0.05, 0.115, 0.3].into_iter().enumerate() {
            let at = turned(vec3(tilt, -tilt, tilt / 2.));
            let tolerance = f64::from(SAME_DISTANCE) + ROUNDED;
            let seen = compare_within(tolerance, &piece, &at, seed as u32);
            assert!(seen.iter().all(|n| *n > 5), "{seen:?}");
        }
    }

    #[test]
    fn a_tetrahedron_gets_edge_bevels() {
        let piece = tetrahedron([
            vec3(0., 0., 0.),
            vec3(100., 0., 0.),
            vec3(0., 100., 0.),
            vec3(0., 0., 100.),
        ]);
        let brush = exact(&piece, &HERE);
        assert_eq!(brush.sides.iter().filter(|s| !s.bevel).count(), 4);

        // Moving up past the edge from (100, 0, 0) to (0, 0, 100), the box is
        // clear of the edge but not of the slanted face if that is moved out
        // without a bevel.
        let normal = vec3(FRAC_1_SQRT_2, 0., FRAC_1_SQRT_2);
        let beside = |clear: f32| {
            let (low, high) = (vec3(-16., 0., -16.), vec3(16., 32., 16.));
            let place = vec3(50., -30., 50.) + normal * (16. * 2_f32.sqrt() + clear);
            sweep(&brush, place, place, (low, high)).start_solid
        };
        assert!(!beside(0.01));
        assert!(beside(-0.01));
        let has = |s: &&BrushSide| s.normal.abs_diff_eq(normal, 1e-6);
        assert!(brush.sides.iter().find(has).unwrap().bevel);

        let seen = compare(&piece, &HERE, 5);
        assert!(seen.iter().all(|n| *n > 5), "{seen:?}");
        let seen = compare(&piece, &turned(vec3(10., 20., 30.)), 6);
        assert!(seen.iter().all(|n| *n > 5), "{seen:?}");
    }

    #[test]
    fn irregular_hulls_are_swept_exactly() {
        for seed in 0..3 {
            let mut random = Lcg(seed);
            let piece = hull_of((0..12).map(|_| random.point(50.)).collect());
            let at = at(vec3(-250., 100., 30.), random.point(180.), 1.3);
            let seen = compare(&piece, &at, seed);
            assert!(seen[0] > 50 && seen[1] > 50 && seen[2] > 0, "{seen:?}");
        }
    }

    #[test]
    fn a_thin_wedge_is_swept_exactly() {
        // 64 long and rising by 1.
        let piece = ConvexPiece {
            points: vec![
                vec3(0., 0., 0.),
                vec3(64., 0., 0.),
                vec3(64., 0., 1.),
                vec3(0., 40., 0.),
                vec3(64., 40., 0.),
                vec3(64., 40., 1.),
            ],
            triangles: vec![
                [0, 1, 2],
                [3, 5, 4],
                [0, 3, 1],
                [1, 3, 4],
                [1, 4, 2],
                [2, 4, 5],
                [0, 2, 3],
                [2, 5, 3],
            ],
        };
        for (seed, at) in [HERE, turned(vec3(33., 21., -48.))].iter().enumerate() {
            let brush = exact(&piece, at);
            assert_eq!(brush.sides.iter().filter(|s| !s.bevel).count(), 5);
            let seen = compare(&piece, at, seed as u32);
            assert!(seen[0] > 5 && seen[1] > 5, "{seen:?}");
        }
    }

    #[test]
    fn sides_come_in_a_fixed_order() {
        let brush = exact(
            &box_piece(Vec3::splat(-10.), Vec3::splat(10.)),
            &turned(vec3(0., 45., 0.)),
        );
        let first: Vec<_> = brush.sides.iter().map(|s| (s.normal, s.bevel)).collect();
        // The faces on -z and +z are axial, so four bevels are left.
        assert!(first[..6].iter().all(|(_, bevel)| !bevel));
        let axial = [Vec3::X, Vec3::NEG_X, Vec3::Y, Vec3::NEG_Y].map(|n| (n, true));
        assert_eq!(first[6..], axial);

        let mut random = Lcg(3);
        let piece = hull_of((0..12).map(|_| random.point(50.)).collect());
        let brush = exact(&piece, &HERE);
        let faces = brush.sides.iter().position(|s| s.bevel).unwrap();
        assert_eq!(faces, piece.triangles.len());
        let axial = brush.sides[faces..faces + 6].iter().map(|s| s.normal);
        assert!(axial.eq(Vec3::AXES.iter().flat_map(|&a| [a, -a])));
        assert!(brush.sides[faces..].iter().all(|s| s.bevel));
        assert_eq!(planes(&brush), planes(&exact(&piece, &HERE)));
    }

    #[test]
    fn box_to_brush_is_the_box_in_its_place() {
        let (mins, maxs) = (vec3(0., -8., 0.), vec3(100., 8., 16.));
        let at = at(vec3(5., 6., 7.), vec3(12., 34., 56.), 0.5);
        let brush = box_to_brush(mins, maxs, &at, 3).unwrap();
        assert_eq!(brush.contents, 3);
        let same = exact(&box_piece(mins, maxs), &at);
        assert_eq!((brush.mins, brush.maxs), (same.mins, same.maxs));
        assert_eq!(brush.sides.len(), same.sides.len());

        let plain = box_to_brush(mins, maxs, &HERE, 3).unwrap();
        assert_eq!(planes(&plain), planes(&Brush::from_box(mins, maxs, 3)));

        assert!(box_to_brush(maxs, mins, &HERE, 3).is_none());
        assert!(box_to_brush(mins, vec3(100., -9., 16.), &HERE, 3).is_none());
        assert!(box_to_brush(mins, vec3(100., 8., 0.), &HERE, 3).is_none());
        for bad in [f32::NAN, f32::INFINITY, f32::MAX] {
            assert!(box_to_brush(mins, vec3(100., 8., bad), &HERE, 3).is_none());
            assert!(box_to_brush(vec3(-bad, -8., 0.), maxs, &HERE, 3).is_none());
        }
    }

    #[test]
    fn degenerate_pieces_give_none() {
        let good = [Vec3::ZERO, Vec3::X * 9., Vec3::Y * 9., Vec3::Z * 9.];
        let none = |points: &[Vec3]| {
            let triangles = vec![[0, 1, 2], [0, 3, 1], [1, 3, 2], [2, 3, 0]];
            let points = points.to_vec();
            let piece = ConvexPiece { points, triangles };
            piece_to_brush(&piece, &HERE, 1).is_none()
        };
        assert!(!none(&good));
        assert!(none(&[]));
        assert!(none(&good[..3]));
        // Repeated points, points on a line and points in a plane.
        assert!(none(&[good[1]; 4]));
        assert!(none(&[good[0], good[1], good[2], good[2]]));
        assert!(none(&[1., 2., 3., 4.].map(|x| vec3(x, 2. * x, -x))));
        assert!(none(&[good[0], good[1], good[2], vec3(9., 9., 0.005)]));
        // The same far out, where rounding leaves them less flat.
        let far = vec3(80_000.1, -90_000.2, 70_000.3);
        assert!(none(
            &[(0., 0.), (9., 0.), (0., 9.), (9., 9.)].map(|(x, y)| far + vec3(x, y, x + 0.7 * y))
        ));
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::MAX] {
            assert!(none(&[good[0], good[1], good[2], vec3(0., 0., bad)]));
        }

        let piece = tetrahedron(good);
        for bad in [f32::NAN, f32::INFINITY, f32::MAX] {
            for at in [
                at(vec3(0., bad, 0.), Vec3::ZERO, 1.0),
                at(Vec3::ZERO, Vec3::ZERO, bad),
            ] {
                assert!(piece_to_brush(&piece, &at, 1).is_none(), "{at:?}");
            }
        }
        for bad in [f32::NAN, f32::INFINITY] {
            assert!(piece_to_brush(&piece, &turned(vec3(0., bad, 0.)), 1).is_none());
        }
        for scale in [0.0, -1.0, 1e-6] {
            let at = at(Vec3::ZERO, Vec3::ZERO, scale);
            assert!(piece_to_brush(&piece, &at, 1).is_none());
        }
    }

    #[test]
    fn a_piece_with_too_many_sides_becomes_its_bounding_box() {
        let angles = vec3(10., 20., 30.);
        let brush = exact(&ball(50., 9, 24), &turned(angles));
        assert!((300..=MAX_SIDES).contains(&brush.sides.len()));

        // Few enough faces, but too many with their bevels, and too many faces.
        let near_limit = ball(50., 13, 34);
        let (sides, _) = faces(&near_limit.points, &near_limit.triangles).unwrap();
        assert!((450..=MAX_SIDES).contains(&sides.len()));
        for piece in [near_limit, ball(50., 60, 60)] {
            let origin = vec3(100., 200., 300.);
            let rotation = angle_matrix(angles);
            let placed = piece.points.iter().map(|p| rotation * (*p * 2.0));
            let (lo, hi) = placed.fold((Vec3::ZERO, Vec3::ZERO), |(lo, hi), p| {
                (lo.min(p), hi.max(p))
            });
            let at = at(origin, angles, 2.0);
            assert_boxed(&piece, &at, lo + origin, hi + origin);
        }
    }

    #[test]
    fn faces_that_are_not_a_convex_solid_give_the_box() {
        let (mins, maxs) = (Vec3::splat(-8.), Vec3::splat(8.));
        // One side open, no faces, and nothing but nonsense.
        let mut piece = box_piece(mins, maxs);
        piece.triangles.truncate(10);
        assert_boxed(&piece, &HERE, mins, maxs);
        for triangles in [vec![], vec![[0, 0, 0]; 9], vec![[7, 8, 60_000]; 9]] {
            let points = piece.points.clone();
            assert_boxed(&ConvexPiece { points, triangles }, &HERE, mins, maxs);
        }
    }

    #[test]
    fn a_face_that_cuts_the_piece_is_left_out() {
        let mut piece = box_piece(Vec3::splat(-8.), Vec3::splat(8.));
        let whole = planes(&exact(&piece, &HERE));
        piece.triangles.insert(0, [0, 3, 5]);
        assert_eq!(planes(&exact(&piece, &HERE)), whole);
    }

    #[test]
    fn slightly_bent_faces_keep_every_point_inside() {
        // The upper corners differ by less than the tolerance.
        let mut piece = box_piece(Vec3::splat(-8.), Vec3::splat(8.));
        piece.points[7].z += 0.04;
        let brush = exact(&piece, &HERE);
        for p in &piece.points {
            assert!(brush.sides.iter().all(|s| s.normal.dot(*p) <= s.dist));
        }
    }

    #[test]
    fn crafted_pieces_take_little_time() {
        let slowest = |piece: &ConvexPiece| {
            let start = Instant::now();
            piece_to_brush(piece, &HERE, 1).unwrap();
            start.elapsed()
        };
        let mut random = Lcg(9);
        let index = |random: &mut Lcg, end: f32| random.between(0., end) as u16;

        // As many points and triangles as a piece can have, all nonsense.
        let points: Vec<_> = (0..65_536).map(|_| random.point(50.)).collect();
        let triangles: Vec<_> = (0..32_767)
            .map(|_| [0; 3].map(|_| index(&mut random, 65_535.)))
            .collect();
        let most = ConvexPiece { points, triangles };

        // Few points, each triangle in a different plane.
        let mut few = most.clone();
        few.points.truncate(MAX_POINTS);
        for triangle in &mut few.triangles {
            *triangle = triangle.map(|i| i % MAX_POINTS as u16);
        }

        // Points spread over the faces of a box, so that there are six planes
        // but countless edges.
        let mut spread = box_piece(Vec3::splat(-50.), Vec3::splat(50.));
        for i in 0..MAX_POINTS - 8 {
            let mut p = random.point(50.);
            p[i % 3] = if i % 2 == 0 { 50. } else { -50. };
            spread.points.push(p);
        }
        for i in 0..32_000 {
            let place = |_| 8 + i % 6 + 6 * index(&mut random, 680.);
            spread.triangles.push([0; 3].map(place));
        }

        // Nearly as many sides as allowed, around as many points as allowed.
        let mut full = ball(50., 9, 24);
        while full.points.len() < MAX_POINTS {
            full.points.push(random.point(20.));
        }

        // Without the limits these two would be exact.
        assert_boxed(&spread, &HERE, Vec3::splat(-50.), Vec3::splat(50.));
        let mut more = box_piece(Vec3::splat(-50.), Vec3::splat(50.));
        more.points.resize(MAX_POINTS, Vec3::ZERO);
        exact(&more, &HERE);
        more.points.push(Vec3::ZERO);
        assert_boxed(&more, &HERE, Vec3::splat(-50.), Vec3::splat(50.));

        for piece in [most, few, spread, full] {
            let took = slowest(&piece);
            assert!(took < Duration::from_secs(5), "{took:?}");
        }
    }

    /// The faces of `piece` that are not slivers: a point in the middle and the
    /// outward normal.
    fn face_centers(piece: &ConvexPiece) -> Vec<(Vec3, Vec3)> {
        let centroid = piece.points.iter().sum::<Vec3>() / piece.points.len() as f32;
        let mut faces = Vec::new();
        for triangle in &piece.triangles {
            let [a, b, c] = triangle.map(|i| piece.points[usize::from(i)]);
            let cross = (b - a).cross(c - a);
            let longest = a.distance(b).max(b.distance(c)).max(c.distance(a));
            if cross.length() > 0.1 * longest {
                let normal = cross.normalize();
                let center = (a + b + c) / 3.0;
                let outward = normal * (center - centroid).dot(normal).signum();
                faces.push((center, outward));
            }
        }
        faces
    }

    #[test]
    fn pieces_of_a_real_map_all_convert() {
        let Some(collisions) = real_collisions() else {
            return;
        };
        let solids = collisions.iter().flat_map(|(_, c)| &c.solids);
        let (mut pieces, mut faces, mut most_sides) = (0, 0, 0);
        for piece in solids.flatten() {
            let brush = exact(piece, &HERE);
            for p in &piece.points {
                assert!(is_inside(&brush, *p), "{p} of piece {pieces}");
            }
            for (center, outward) in face_centers(piece) {
                assert!(is_inside(&brush, center), "{center} of piece {pieces}");
                let outside = center + outward * 0.1;
                assert!(!is_inside(&brush, outside), "{outside} of piece {pieces}");
                faces += 1;
            }
            pieces += 1;
            most_sides = most_sides.max(brush.sides.len());
        }
        println!("{pieces} pieces, {faces} faces, at most {most_sides} sides");
        assert!(pieces > 2_066 && faces > 6 * pieces);
    }
}
