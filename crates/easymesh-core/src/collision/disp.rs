//! Displacement surfaces and the sweep of a box against their triangles.

use glam::Vec3;

use super::brush::support;
use super::{Trace, DIST_EPSILON};
use crate::bsp::{BspDisplacement, DISP_POWERS};

/// The triangles of one displacement.
#[derive(Clone, Debug)]
pub struct DispMesh {
    pub contents: u32,
    pub surface_flags: u32,
    pub mins: Vec3,
    pub maxs: Vec3,
    /// Counter-clockwise seen from the side that blocks.
    triangles: Vec<[Vec3; 3]>,
}

/// Triangles thinner than this are left out: rounding decides which way they
/// face, and no box fits through the gap.
const MIN_THICKNESS: f32 = 0.01;

/// How much later than the end of the overlap, as a fraction of the sweep, a
/// hit still counts. Without it a box with no thickness would hit nothing,
/// because it enters and leaves at the same moment.
pub(super) const OVERLAP_SLOP: f32 = 0.001;

impl DispMesh {
    /// `None` if boxes pass through the displacement, either because the map
    /// says so or because it has no area. Also `None` if its power is not one
    /// that maps can have, or does not go with the number of vertices.
    pub fn from_bsp(d: &BspDisplacement) -> Option<DispMesh> {
        if d.no_hull_collision {
            return None;
        }
        if !DISP_POWERS.contains(&d.power) {
            return None;
        }
        let per_side = (1 << d.power) + 1;
        if d.verts.len() != per_side * per_side {
            return None;
        }
        let mut triangles = Vec::with_capacity(2 << (2 * d.power));
        for row in 0..per_side - 1 {
            for column in 0..per_side - 1 {
                let corner = row * per_side + column;
                let [near, right, up, far] =
                    [0, 1, per_side, per_side + 1].map(|i| d.verts[corner + i]);
                // Neighbouring cells are cut along opposite diagonals.
                let cell = if corner.is_multiple_of(2) {
                    [[near, far, up], [near, right, far]]
                } else {
                    [[near, right, up], [right, far, up]]
                };
                triangles.extend(cell.into_iter().filter(has_area));
            }
        }

        let mut corners = triangles.iter().flatten().copied();
        let first = corners.next()?;
        let (mins, maxs) =
            corners.fold((first, first), |(mins, maxs), v| (mins.min(v), maxs.max(v)));
        Some(DispMesh {
            contents: d.contents,
            surface_flags: d.surface_flags,
            mins,
            maxs,
            triangles,
        })
    }

    pub(crate) fn triangles(&self) -> &[[Vec3; 3]] {
        &self.triangles
    }

    /// Like `sweep_box_triangle` for the triangle at `index`, and fills in the
    /// contents and surface flags of a hit.
    pub(crate) fn sweep(
        &self,
        index: usize,
        start: Vec3,
        end: Vec3,
        mins: Vec3,
        maxs: Vec3,
        trace: &mut Trace,
    ) -> bool {
        let hit = sweep_box_triangle(&self.triangles[index], start, end, mins, maxs, trace);
        if hit {
            trace.contents = self.contents;
            trace.surface_flags = self.surface_flags;
        }
        hit
    }
}

/// Whether the triangle is thick enough to tell which way it faces. False if a
/// coordinate is not a number.
fn has_area(tri: &[Vec3; 3]) -> bool {
    let [a, b, c] = *tri;
    let longest = (b - a).length().max((c - b).length()).max((a - c).length());
    (b - a).cross(c - a).length() > MIN_THICKNESS * longest
}

/// The part of a sweep during which the box and the triangle overlap, narrowed
/// one separating direction at a time.
struct Overlap {
    /// Where the box comes within DIST_EPSILON of the triangle, and the
    /// direction that kept them apart until then. Below 0 if it starts closer
    /// than that; `None` while no direction has kept them apart at the start.
    enter: Option<(f32, Vec3)>,
    leave: f32,
}

impl Overlap {
    /// Takes in a unit `direction` from the triangle to the box, along which they
    /// are `from` apart at the start and `to` at the end. False if it keeps them
    /// apart all along. Of directions that let the box in at the same moment,
    /// the first one counts.
    fn narrow(&mut self, direction: Vec3, from: f32, to: f32) -> bool {
        if from >= 0.0 && to <= 0.0 {
            // Touching without moving along this direction enters at once.
            let fraction = if from > to {
                (from - DIST_EPSILON) / (from - to)
            } else {
                0.0
            };
            if self.enter.is_none_or(|(enter, _)| fraction > enter) {
                self.enter = Some((fraction, direction));
            }
        } else if to > 0.0 {
            if from > 0.0 {
                return false;
            }
            self.leave = self.leave.min((from + DIST_EPSILON) / (from - to));
        }
        true
    }
}

/// Moves the box `mins..maxs` from `start` to `end` and records in `trace` where
/// it hits the front of `tri`, unless `trace` already holds an earlier hit.
/// Returns whether it did.
///
/// Only the front blocks a moving box. If the box starts behind the triangle or
/// already overlaps it, the whole sweep ignores this triangle, whichever way it
/// goes: no hit, and no solid flags. Other triangles can still stop it.
///
/// If `start` equals `end`, this tests the position instead: a box that overlaps
/// the triangle, from either side, sets `start_solid` and `all_solid`, and is
/// recorded as a hit at fraction 0 without a normal. Resting exactly against
/// the face is not overlapping.
///
/// As in the engine, the normal of a hit is the direction of first contact: the
/// way the triangle faces only if the face was touched first, else the way a
/// side of the box faces, or at right angles to the two edges that met. A box
/// that comes down on a ridge therefore gets a normal that points straight up.
/// Of displacement triangles hit at the same fraction, the one whose normal
/// opposes the movement most counts. A hit replaces the rest of the trace, so
/// `entity` becomes `None`, and `contents` and `surface_flags` zero.
pub(crate) fn sweep_box_triangle(
    tri: &[Vec3; 3],
    start: Vec3,
    end: Vec3,
    mins: Vec3,
    maxs: Vec3,
    trace: &mut Trace,
) -> bool {
    let delta = end - start;
    let moving = delta != Vec3::ZERO;
    // Relative to the box's position, which keeps rounding small.
    let [a, b, c] = tri.map(|v| v - start);
    let Some(normal) = (b - a).cross(c - a).try_normalize() else {
        return false;
    };
    // Moving out of the front. The engine lets nearly parallel movement count.
    let approach = normal.dot(delta);
    if approach > DIST_EPSILON {
        return false;
    }

    // How far the box is clear of the triangle along `direction` at the start.
    let clearance = |direction: Vec3| {
        let reach = a.dot(direction).max(b.dot(direction)).max(c.dot(direction));
        support(maxs, mins, direction) - reach
    };

    let mut overlap = Overlap {
        enter: None,
        leave: 1.0,
    };
    // The order of the directions is the engine's; it decides between equals.
    for axis in [2, 1, 0] {
        let side = Vec3::AXES[axis];
        let (low, high) = (
            a[axis].min(b[axis]).min(c[axis]),
            a[axis].max(b[axis]).max(c[axis]),
        );
        let (above, below) = (mins[axis] - high, low - maxs[axis]);
        if !overlap.narrow(-side, below, below - delta[axis])
            || !overlap.narrow(side, above, above + delta[axis])
        {
            return false;
        }
    }

    for axis in Vec3::AXES {
        for (from, to, opposite) in [(c, a, b), (b, c, a), (a, b, c)] {
            // Both triangles at a shared edge must see it run the same way.
            let (from, to) = if from.to_array() < to.to_array() {
                (from, to)
            } else {
                (to, from)
            };
            // Parallel to the axis: the box's own sides cover this one.
            let Some(across) = (to - from).cross(axis).try_normalize() else {
                continue;
            };
            // Point away from the triangle.
            let outward = if across.dot(opposite - from) > 0.0 {
                -across
            } else {
                across
            };
            let clear = clearance(outward);
            if !overlap.narrow(outward, clear, clear + outward.dot(delta)) {
                return false;
            }
        }
    }

    let front = clearance(normal);
    let behind = clearance(-normal);
    if behind >= 0.0 && front < 0.0 || !moving && front >= 0.0 {
        return false;
    }
    if !overlap.narrow(normal, front, front + approach)
        || !overlap.narrow(-normal, behind, behind - approach)
    {
        return false;
    }

    let (fraction, normal) = if moving {
        let Some((enter, direction)) = overlap.enter else {
            return false;
        };
        let enter = enter.max(0.0);
        if enter >= overlap.leave + OVERLAP_SLOP {
            return false;
        }
        (enter, direction)
    } else {
        // Nothing keeps them apart.
        trace.start_solid = true;
        trace.all_solid = true;
        (0.0, Vec3::ZERO)
    };
    let wins_tie = fraction == trace.fraction
        && trace.on_displacement
        && normal.dot(delta) < trace.normal.dot(delta);
    if fraction >= trace.fraction && !wins_tie {
        return false;
    }
    *trace = Trace {
        fraction,
        endpos: start + delta * fraction,
        normal,
        start_solid: trace.start_solid,
        all_solid: trace.all_solid,
        on_displacement: true,
        ..Trace::miss(end)
    };
    true
}

#[cfg(test)]
mod tests {
    use std::f32::consts::FRAC_1_SQRT_2;

    use glam::vec3;

    use super::*;
    use crate::bsp::{Bsp, MapBuilder};
    use crate::collision::{CONTENTS_SOLID, SURF_SKY};

    const MINS: Vec3 = vec3(-0.45, -0.45, 0.0);
    const MAXS: Vec3 = vec3(0.45, 0.45, 55.0);
    /// A 32-wide box.
    const WIDE_MINS: Vec3 = vec3(-16., -16., 0.);
    const WIDE_MAXS: Vec3 = vec3(16., 16., 72.);

    /// 128 x 128 units in cells of 32; the vertex in row `r` and column `c` is
    /// at `(32c, 32r)`.
    fn terrain(heights: [f32; 25]) -> BspDisplacement {
        let corners = [
            vec3(0., 0., 0.),
            vec3(0., 128., 0.),
            vec3(128., 128., 0.),
            vec3(128., 0., 0.),
        ];
        let map = MapBuilder::new().displacement(corners, 2, &heights).build();
        Bsp::parse(&map).unwrap().displacements.remove(0)
    }

    fn flat() -> DispMesh {
        DispMesh::from_bsp(&terrain([0.0; 25])).unwrap()
    }

    /// Flat but for the vertex in the middle.
    fn hill(height: f32) -> DispMesh {
        let mut heights = [0.0; 25];
        heights[12] = height;
        DispMesh::from_bsp(&terrain(heights)).unwrap()
    }

    /// A 45 degree roof whose ridge is 32 up and runs along y at x = 64.
    fn ridge() -> DispMesh {
        let heights = std::array::from_fn(|i| if i % 5 == 2 { 32.0 } else { 0.0 });
        DispMesh::from_bsp(&terrain(heights)).unwrap()
    }

    fn sweep(mesh: &DispMesh, start: Vec3, end: Vec3, mins: Vec3, maxs: Vec3) -> Trace {
        let mut trace = Trace::miss(end);
        for i in 0..mesh.triangles().len() {
            let before = trace;
            let hit = mesh.sweep(i, start, end, mins, maxs, &mut trace);
            assert!(trace.fraction <= before.fraction);
            assert!(hit || trace.fraction == before.fraction);
        }
        trace
    }

    /// Drops a box from 100 above `(x, y, 0)` to 50 below it.
    fn drop_at(mesh: &DispMesh, x: f32, y: f32, mins: Vec3, maxs: Vec3) -> Trace {
        sweep(mesh, vec3(x, y, 100.), vec3(x, y, -50.), mins, maxs)
    }

    fn normal(tri: &[Vec3; 3]) -> Vec3 {
        (tri[1] - tri[0]).cross(tri[2] - tri[0]).normalize()
    }

    fn assert_close(a: Vec3, b: Vec3, tolerance: f32) {
        assert!(a.abs_diff_eq(b, tolerance), "{a} is not close to {b}");
    }

    #[test]
    fn mesh_has_two_triangles_per_cell() {
        assert_eq!(flat().triangles().len(), 32);
    }

    #[test]
    fn mesh_faces_up_and_fills_its_bounds() {
        let mesh = flat();
        assert!(mesh.triangles().iter().all(|t| normal(t) == Vec3::Z));
        let area: f32 = mesh
            .triangles()
            .iter()
            .map(|t| (t[1] - t[0]).cross(t[2] - t[0]).z / 2.0)
            .sum();
        assert_eq!(area, 128.0 * 128.0);
        assert_eq!(hill(40.0).mins, Vec3::ZERO);
        assert_eq!(hill(40.0).maxs, vec3(128., 128., 40.));
    }

    #[test]
    fn diagonals_alternate_like_a_checkerboard() {
        let mesh = flat();
        let has_edge = |a: Vec3, b: Vec3| {
            let mut tris = mesh.triangles().iter();
            tris.any(|t| t.contains(&a) && t.contains(&b))
        };
        for row in 0..4 {
            for column in 0..4 {
                let corner = vec3(column as f32, row as f32, 0.) * 32.0;
                let rising = has_edge(corner, corner + vec3(32., 32., 0.));
                let falling = has_edge(corner + Vec3::X * 32.0, corner + Vec3::Y * 32.0);
                assert_eq!(rising, (row + column) % 2 == 0);
                assert_eq!(falling, !rising);
            }
        }
    }

    #[test]
    fn triangles_without_area_are_left_out() {
        let mut d = terrain([0.0; 25]);
        // Collapses one of the two triangles that meet in this corner's cell.
        d.verts[1] = d.verts[0];
        // Cell 0 loses one, cell 1 only changes shape.
        assert_eq!(DispMesh::from_bsp(&d).unwrap().triangles().len(), 31);
        d.verts.fill(Vec3::ONE);
        assert!(DispMesh::from_bsp(&d).is_none());
        d.verts.fill(Vec3::NAN);
        assert!(DispMesh::from_bsp(&d).is_none());
    }

    #[test]
    fn a_power_that_does_not_go_with_the_vertices_is_no_mesh() {
        let valid = terrain([0.0; 25]);
        for (power, count) in [(2, 24), (2, 26), (2, 0), (3, 25), (1, 25), (40, 25)] {
            let mut d = valid.clone();
            d.power = power;
            d.verts.resize(count, Vec3::ZERO);
            assert!(DispMesh::from_bsp(&d).is_none(), "{power} {count}");
        }
        // The right number for powers that maps cannot have.
        for power in [0, 1, 5] {
            let side = (1 << power) + 1;
            let at = |i: usize| vec3((i % side) as f32, (i / side) as f32, 0.0) * 32.0;
            let mut d = valid.clone();
            d.power = power;
            d.verts = (0..side * side).map(at).collect();
            assert!(DispMesh::from_bsp(&d).is_none(), "{power}");
        }
    }

    #[test]
    fn no_hull_collision_displacement_is_skipped() {
        let mut d = terrain([0.0; 25]);
        d.no_hull_collision = true;
        assert!(DispMesh::from_bsp(&d).is_none());
    }

    #[test]
    fn drop_onto_flat_displacement() {
        let mesh = flat();
        let (start, end) = (vec3(40., 40., 50.), vec3(40., 40., -50.));
        let mut t = Trace::miss(end);
        for tri in mesh.triangles() {
            sweep_box_triangle(tri, start, end, MINS, MAXS, &mut t);
        }
        assert!((t.endpos.z - DIST_EPSILON).abs() < 1e-3);
        assert!((t.fraction - (50.0 - DIST_EPSILON) / 100.0).abs() < 1e-6);
        assert!(t.normal.z > 0.999);
        assert!(t.on_displacement && !t.start_solid && !t.all_solid);
    }

    #[test]
    fn hit_carries_the_contents_and_flags_of_the_mesh() {
        let mut d = terrain([0.0; 25]);
        d.surface_flags = SURF_SKY;
        let t = drop_at(&DispMesh::from_bsp(&d).unwrap(), 40., 40., MINS, MAXS);
        assert_eq!((t.contents, t.surface_flags), (CONTENTS_SOLID, SURF_SKY));
    }

    #[test]
    fn drop_onto_a_seam_or_grid_vertex_hits() {
        let mesh = flat();
        // On a diagonal, on a cell border, on two vertices, on the outer border.
        let spots = [(10., 10.), (32., 16.), (64., 64.), (32., 64.), (0., 50.)];
        for (x, y) in spots {
            for (mins, maxs) in [
                (MINS, MAXS),
                (WIDE_MINS, WIDE_MAXS),
                (Vec3::ZERO, Vec3::ZERO),
            ] {
                let t = drop_at(&mesh, x, y, mins, maxs);
                assert_eq!(t.normal, Vec3::Z, "({x}, {y}) {mins}");
                assert!((t.endpos.z - DIST_EPSILON).abs() < 1e-3);
            }
        }
    }

    #[test]
    fn hill_slope_is_reported() {
        let mesh = hill(32.0);
        for (x, y) in [(84., 64.), (44., 64.), (64., 84.), (64., 44.)] {
            let t = drop_at(&mesh, x, y, MINS, MAXS);
            assert!((t.normal.z - FRAC_1_SQRT_2).abs() < 1e-3, "{}", t.normal);
            // The uphill edge of the box touches first; the box ends
            // DIST_EPSILON clear of the slope, measured at right angles to it.
            let height = 32.0 - (20.0 - 0.45) + DIST_EPSILON / FRAC_1_SQRT_2;
            assert!((t.endpos.z - height).abs() < 1e-3, "{}", t.endpos.z);
        }
    }

    #[test]
    fn sideways_sweep_hits_a_hill() {
        let (start, end) = (vec3(4., 64., 10.), vec3(124., 64., 10.));
        let t = sweep(&hill(40.0), start, end, MINS, MAXS);
        assert!(t.fraction < 1.0);
        // The slope is 10 high at x = 40.
        let clearance = DIST_EPSILON / t.normal.x.abs();
        assert!((t.endpos.x - (40.0 - 0.45 - clearance)).abs() < 1e-3);
        assert!(t.normal.z > 0.0 && t.normal.x < 0.0);
    }

    #[test]
    fn wide_box_rests_on_a_ridge() {
        let mesh = ridge();
        let t = drop_at(&mesh, 64., 64., WIDE_MINS, WIDE_MAXS);
        assert!((t.endpos.z - (32.0 + DIST_EPSILON)).abs() < 1e-3);
        // The bottom of the box touches first, not the slope of a face.
        assert_eq!(t.normal, Vec3::Z);
    }

    #[test]
    fn wide_box_rests_on_a_peak() {
        let t = drop_at(&hill(32.0), 60., 68., WIDE_MINS, WIDE_MAXS);
        assert!((t.endpos.z - (32.0 + DIST_EPSILON)).abs() < 1e-3);
        assert_eq!(t.normal, Vec3::Z);
    }

    #[test]
    fn slanted_edge_stops_a_box_edge() {
        // The wall's top edge crosses the leading bottom edge of the box.
        let tri = [
            vec3(0., -50., 0.),
            vec3(0., 50., -100.),
            vec3(0., 50., 100.),
        ];
        assert_eq!(normal(&tri), Vec3::X);
        let (start, end) = (vec3(0., -10., 100.), vec3(-1., -10., -100.));
        let (mins, maxs) = (vec3(-4., -4., -4.), vec3(4., 4., 4.));
        let mut t = Trace::miss(end);
        assert!(sweep_box_triangle(&tri, start, end, mins, maxs, &mut t));
        // The edge climbs at 45 degrees and passes z = 44 at y = -6.
        let height = 44.0 + 4.0 + DIST_EPSILON * std::f32::consts::SQRT_2;
        assert!((t.endpos.z - height).abs() < 1e-3, "{}", t.endpos.z);
        // At right angles to both edges, away from the triangle.
        let expected = vec3(0., -FRAC_1_SQRT_2, FRAC_1_SQRT_2);
        assert_close(t.normal, expected, 1e-6);
    }

    #[test]
    fn sweep_past_the_edge_misses() {
        let mesh = flat();
        for x in [200., 128.46] {
            let t = drop_at(&mesh, x, 200., MINS, MAXS);
            assert_eq!(t, Trace::miss(vec3(x, 200., -50.)));
        }
        assert_eq!(drop_at(&mesh, 128.46, 64., MINS, MAXS).fraction, 1.0);
        assert!(drop_at(&mesh, 128.40, 64., MINS, MAXS).fraction < 1.0);
    }

    #[test]
    fn sweep_from_underneath_passes_through() {
        for mesh in [flat(), hill(32.0)] {
            let end = vec3(70., 60., 100.);
            let from_below = |z| sweep(&mesh, vec3(70., 60., z), end, MINS, MAXS);
            // From well below, touching, and already through the surface.
            for z in [-100., -55., -20.] {
                assert_eq!(from_below(z), Trace::miss(end));
            }
        }
    }

    #[test]
    fn starting_in_or_behind_the_surface_is_not_solid() {
        let mesh = flat();
        for z in [-100., -55., -20.] {
            for step in [Vec3::NEG_Z, Vec3::X, vec3(1., 0., -1.)] {
                let start = vec3(40., 40., z);
                let end = start + step * 20.0;
                let t = sweep(&mesh, start, end, MINS, MAXS);
                assert_eq!(t, Trace::miss(end), "{z} {step}");
            }
        }
    }

    #[test]
    fn box_behind_a_slope_is_not_caught_by_its_extent() {
        // Inside the bounds of the slope but under it.
        let (start, end) = (vec3(60., 64., 0.), vec3(60., 64., -30.));
        let maxs = vec3(0.45, 0.45, 4.0);
        assert_eq!(sweep(&hill(32.0), start, end, MINS, maxs), Trace::miss(end));
    }

    #[test]
    fn moving_sweep_ignores_only_the_triangles_it_starts_across() {
        let lower = |z: f32| {
            let mut d = terrain([0.0; 25]);
            d.verts.iter_mut().for_each(|v| v.z += z);
            DispMesh::from_bsp(&d).unwrap()
        };
        // Starts across the upper surface and drops onto the lower one.
        let (start, end) = (vec3(40., 40., -20.), vec3(40., 40., -100.));
        let mut t = sweep(&flat(), start, end, MINS, MAXS);
        assert_eq!(t, Trace::miss(end));
        for i in 0..32 {
            lower(-60.0).sweep(i, start, end, MINS, MAXS, &mut t);
        }
        assert!((t.endpos.z - (-60.0 + DIST_EPSILON)).abs() < 1e-3);
        assert!(!t.start_solid && !t.all_solid && t.on_displacement);
    }

    /// The position test for a box at `at`.
    fn stand(mesh: &DispMesh, at: Vec3, mins: Vec3, maxs: Vec3) -> Trace {
        sweep(mesh, at, at, mins, maxs)
    }

    #[test]
    fn position_test_finds_a_box_embedded_in_a_hill() {
        let mut d = terrain(std::array::from_fn(|i| if i == 12 { 32.0 } else { 0.0 }));
        d.surface_flags = SURF_SKY;
        let mesh = DispMesh::from_bsp(&d).unwrap();
        let at = vec3(60., 64., 10.);
        let expected = Trace {
            fraction: 0.0,
            start_solid: true,
            all_solid: true,
            contents: CONTENTS_SOLID,
            surface_flags: SURF_SKY,
            on_displacement: true,
            ..Trace::miss(at)
        };
        assert_eq!(stand(&mesh, at, MINS, MAXS), expected);
    }

    #[test]
    fn position_test_on_flat_terrain() {
        // Clear above and below; exact contact with a face is clear too.
        for z in [10., DIST_EPSILON, 0., -55., -80.] {
            let at = vec3(40., 40., z);
            assert_eq!(stand(&flat(), at, MINS, MAXS), Trace::miss(at), "{z}");
        }
        for z in [-0.01, -20., -54.99] {
            let t = stand(&flat(), vec3(40., 40., z), MINS, MAXS);
            assert!(t.start_solid && t.all_solid, "{z}");
        }
    }

    #[test]
    fn position_test_checks_the_headroom_under_a_displacement() {
        let mut facing_up = terrain([0.0; 25]);
        facing_up.verts.iter_mut().for_each(|v| v.z = 60.0);
        let mut facing_down = facing_up.clone();
        // Swapping rows and columns turns the surface over.
        for (i, v) in facing_down.verts.iter_mut().enumerate() {
            *v = facing_up.verts[i % 5 * 5 + i / 5];
        }
        for d in [facing_up, facing_down] {
            let ceiling = DispMesh::from_bsp(&d).unwrap();
            let at = vec3(40., 40., 0.);
            let standing = |height| stand(&ceiling, at, MINS, vec3(0.45, 0.45, height));
            assert!(standing(71.0).start_solid && standing(71.0).all_solid);
            assert_eq!(standing(55.0), Trace::miss(at));
        }
    }

    #[test]
    fn position_test_keeps_an_earlier_hit() {
        let at = vec3(40., 40., -20.);
        let earlier = Trace {
            fraction: 0.0,
            contents: 8,
            entity: Some(3),
            ..Trace::miss(at)
        };
        let mut t = earlier;
        for i in 0..32 {
            assert!(!flat().sweep(i, at, at, MINS, MAXS, &mut t));
        }
        let expected = Trace {
            start_solid: true,
            all_solid: true,
            ..earlier
        };
        assert_eq!(t, expected);
    }

    #[test]
    fn crease_reports_the_flat_side() {
        // A plateau that falls away at 45 degrees, towards either side.
        for heights in [[32., 32., 32., 0., 0.], [0., 0., 32., 32., 32.]] {
            let d = terrain(std::array::from_fn(|i| heights[i % 5]));
            let t = drop_at(&DispMesh::from_bsp(&d).unwrap(), 64., 50., MINS, MAXS);
            assert_eq!(t.normal.z, 1.0, "{heights:?}");
            assert!((t.endpos.z - (32.0 + DIST_EPSILON)).abs() < 1e-3);
        }
    }

    #[test]
    fn triangle_order_does_not_change_the_ground() {
        let mut mesh = DispMesh::from_bsp(&terrain(std::array::from_fn(|i| {
            [0., 32., 32., 16., 0., 0., 16.][i * i % 7]
        })))
        .unwrap();
        let drops = |mesh: &DispMesh| -> Vec<(f32, f32)> {
            let spots = (0..=32).flat_map(|x| (0..=32).map(move |y| (x, y)));
            spots
                .map(|(x, y)| {
                    let t = drop_at(mesh, x as f32 * 4.0, y as f32 * 4.0, MINS, MAXS);
                    (t.fraction, t.normal.z)
                })
                .collect()
        };
        let expected = drops(&mesh);
        for stride in [31, 7, 13] {
            // Coprime with the 32 triangles, so this visits each once.
            mesh.triangles = (0..32)
                .map(|i| mesh.triangles[(i * stride + 5) % 32])
                .collect();
            for (a, b) in drops(&mesh).into_iter().zip(&expected) {
                assert_eq!(a.0, b.0);
                assert!((a.1 - b.1).abs() < 1e-6, "{a:?} {b:?}");
            }
        }
    }

    #[test]
    fn sloped_crease_reports_its_edge_in_either_order() {
        let (top, low) = (vec3(64., 64., 29.25), vec3(96., 96., 14.5));
        let gentle = [top, vec3(96., 64., 15.75), low];
        let steep = [top, low, vec3(64., 96., -24.)];
        let start = vec3(85.000824, 84.98931, 100.);
        let end = start - Vec3::Z * 150.0;
        for tris in [[gentle, steep], [steep, gentle]] {
            let mut t = Trace::miss(end);
            for tri in &tris {
                sweep_box_triangle(tri, start, end, MINS, MAXS, &mut t);
            }
            // The side of the box that runs along y crosses the shared edge,
            // which falls 14.75 over 32 in x.
            let expected = vec3(14.75, 0., 32.).normalize();
            assert_close(t.normal, expected, 1e-6);
        }
    }

    #[test]
    fn closest_opposing_direction_wins_between_hits_at_zero() {
        // Within the epsilon of both the flat part and the 45 degree ramp.
        let heights = [0., 0., 0., 32., 64.];
        let mut mesh = DispMesh::from_bsp(&terrain(std::array::from_fn(|i| heights[i % 5])));
        let mesh = mesh.as_mut().unwrap();
        let start = vec3(64.01 - 0.45, 50., 0.02);
        for _ in 0..2 {
            let t = sweep(mesh, start, start - Vec3::Z * 10.0, MINS, MAXS);
            assert_eq!((t.fraction, t.normal), (0.0, Vec3::Z));
            mesh.triangles.reverse();
        }
    }

    #[test]
    fn input_that_is_not_finite_gives_a_finite_fraction() {
        let mesh = hill(32.0);
        let (start, end) = (vec3(60., 64., 100.), vec3(60., 64., -50.));
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            for bad in [Vec3::splat(bad), vec3(bad, 0., 0.), vec3(0., 0., bad)] {
                let cases = [
                    (start + bad, end, MINS, MAXS),
                    (start, end + bad, MINS, MAXS),
                    (start + bad, end + bad, MINS, MAXS),
                    (start, end, MINS + bad, MAXS),
                    (start, end, MINS, MAXS + bad),
                    (start, start, MINS + bad, MAXS + bad),
                ];
                for (start, end, mins, maxs) in cases {
                    let mut t = Trace::miss(end);
                    for i in 0..32 {
                        mesh.sweep(i, start, end, mins, maxs, &mut t);
                    }
                    assert!(
                        (0.0..=1.0).contains(&t.fraction),
                        "{start} {end} {mins} {maxs}"
                    );
                }
            }
        }
    }

    #[test]
    fn tie_with_a_brush_hit_is_left_alone() {
        let (start, end) = (vec3(40., 40., 50.), vec3(40., 40., -50.));
        let brush = Trace {
            on_displacement: false,
            normal: Vec3::X,
            ..sweep(&flat(), start, end, MINS, MAXS)
        };
        let mut t = brush;
        for i in 0..32 {
            assert!(!flat().sweep(i, start, end, MINS, MAXS, &mut t));
        }
        assert_eq!(t, brush);
    }

    #[test]
    fn start_closer_than_the_epsilon_hits_at_zero() {
        for z in [0.01, 0.0] {
            let start = vec3(40., 40., z);
            let t = sweep(&flat(), start, start - Vec3::Z * 10.0, MINS, MAXS);
            assert_eq!((t.fraction, t.endpos, t.normal), (0.0, start, Vec3::Z));
            assert!(!t.start_solid);
        }
    }

    #[test]
    fn resting_box_can_slide_and_rise() {
        let start = drop_at(&flat(), 40., 40., MINS, MAXS).endpos;
        for step in [vec3(50., 20., 0.), Vec3::Z * 10.0] {
            let end = start + step;
            assert_eq!(sweep(&flat(), start, end, MINS, MAXS), Trace::miss(end));
        }
    }

    #[test]
    fn only_an_earlier_hit_replaces_the_trace() {
        let mesh = flat();
        let (start, end) = (vec3(40., 40., 50.), vec3(40., 40., -50.));
        let earlier = Trace {
            fraction: 0.25,
            endpos: vec3(40., 40., 25.),
            entity: Some(3),
            ..Trace::miss(end)
        };
        let mut t = earlier;
        for i in 0..32 {
            assert!(!mesh.sweep(i, start, end, MINS, MAXS, &mut t));
        }
        assert_eq!(t, earlier);

        let mut t = Trace {
            fraction: 0.75,
            start_solid: true,
            entity: Some(3),
            ..Trace::miss(end)
        };
        assert!((0..32).any(|i| mesh.sweep(i, start, end, MINS, MAXS, &mut t)));
        assert!(t.fraction < 0.5 && t.start_solid && !t.all_solid);
        assert_eq!(t.entity, None);
        assert!((t.endpos.z - DIST_EPSILON).abs() < 1e-3);
    }

    #[test]
    fn hits_hold_far_from_the_origin() {
        let offset = vec3(15_000., -14_000., 9_000.);
        let mut d = terrain([0.0; 25]);
        d.verts.iter_mut().for_each(|v| *v += offset);
        let mesh = DispMesh::from_bsp(&d).unwrap();
        let start = offset + vec3(40., 40., 50.);
        let t = sweep(&mesh, start, start - Vec3::Z * 100.0, MINS, MAXS);
        assert!((t.endpos.z - offset.z - DIST_EPSILON).abs() < 2e-3);
        assert_eq!(t.normal, Vec3::Z);
    }

    /// Whether the box `mins..maxs` and the triangle share a point, found by
    /// cutting the triangle down to the box.
    fn overlaps(tri: &[Vec3; 3], mins: Vec3, maxs: Vec3) -> bool {
        let mut shape = tri.to_vec();
        for axis in 0..3 {
            for (sign, limit) in [(1.0, maxs[axis]), (-1.0, -mins[axis])] {
                let depth = |p: Vec3| limit - sign * p[axis];
                let mut cut = Vec::new();
                for (i, &a) in shape.iter().enumerate() {
                    let b = shape[(i + 1) % shape.len()];
                    let (da, db) = (depth(a), depth(b));
                    if da >= 0.0 {
                        cut.push(a);
                    }
                    if (da >= 0.0) != (db >= 0.0) {
                        cut.push(a + (b - a) * (da / (da - db)));
                    }
                }
                shape = cut;
            }
        }
        !shape.is_empty()
    }

    /// Compares sweeps with stepping the box along and testing it in place.
    ///
    /// A sweep looks at one direction at a time and shifts every contact by
    /// DIST_EPSILON, so a hit may only be claimed where a box grown by that
    /// much (plus the slop, which is a share of the sweep's length) touches the
    /// triangle, and may only be denied if a box shrunk by it never does.
    /// ROUNDING covers f32 error at these coordinates, about 1e-5 per step.
    #[test]
    fn sweeps_agree_with_stepping_the_box_along() {
        const STEPS: usize = 1500;
        const ROUNDING: f32 = 1e-3;
        let mut state = 0x2545_f491_u32;
        // Xorshift; uniform in -1..1.
        let mut random = || {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (state >> 8) as f32 / (1 << 23) as f32 - 1.0
        };
        let mut point = |scale: f32| vec3(random(), random(), random()) * scale;
        let (mut hits, mut misses, mut from_behind, mut inside) = (0, 0, 0, 0);
        let mut embedded = 0;
        for case in 0..1000 {
            let tri = [point(48.0), point(48.0), point(48.0)];
            if (tri[1] - tri[0]).cross(tri[2] - tri[0]).length() < 50.0 {
                continue;
            }
            let (mins, maxs) = match case % 3 {
                0 => (MINS, MAXS),
                1 => (WIDE_MINS, WIDE_MAXS),
                _ => (Vec3::splat(-4.0), Vec3::splat(4.0)),
            };
            let start = point(120.0);
            let end = (tri[0] + tri[1] + tri[2]) / 3.0 * 2.0 - start + point(40.0);
            let touches = |fraction: f32, grow: f32| {
                let at = start + (end - start) * fraction;
                overlaps(&tri, at + mins - grow, at + maxs + grow)
            };
            for i in 0..=8 {
                let at = start + (end - start) * (i as f32 / 8.0);
                let mut t = Trace::miss(at);
                sweep_box_triangle(&tri, at, at, mins, maxs, &mut t);
                assert_eq!(t.start_solid, t.all_solid);
                // Rounding may decide either way at the boundary only.
                if t.start_solid {
                    assert!(overlaps(&tri, at + mins - ROUNDING, at + maxs + ROUNDING));
                } else {
                    assert!(!overlaps(&tri, at + mins + ROUNDING, at + maxs - ROUNDING));
                }
                embedded += usize::from(t.start_solid);
            }
            let steps = || (0..=STEPS).map(|i| i as f32 / STEPS as f32);

            let mut t = Trace::miss(end);
            let hit = sweep_box_triangle(&tri, start, end, mins, maxs, &mut t);
            assert_eq!(hit, t.fraction < 1.0, "case {case}");
            assert!(!t.start_solid && !t.all_solid);
            if normal(&tri).dot(end - start) > DIST_EPSILON {
                assert!(!hit, "case {case} hit from behind");
                from_behind += 1;
            } else if touches(0.0, 0.0) {
                // A box that only just dips in may count as touching.
                assert!(!hit || !touches(0.0, -ROUNDING), "case {case}");
                inside += 1;
            } else if hit {
                let grow = DIST_EPSILON + OVERLAP_SLOP * start.distance(end) + ROUNDING;
                assert!(touches(t.fraction, grow), "case {case} hit thin air");
                let blocked = steps()
                    .take_while(|&f| f <= t.fraction)
                    .any(|f| touches(f, -ROUNDING));
                assert!(!blocked, "case {case} hit too late");
                assert!(!touches(t.fraction, -ROUNDING), "case {case} ends inside");
                // The normal is a direction that still keeps them apart, by
                // DIST_EPSILON unless they started closer than that.
                assert!(t.normal.is_normalized() && t.normal.dot(end - start) <= 0.0);
                let reach = tri.map(|v| v.dot(t.normal)).into_iter();
                let gap = t.endpos.dot(t.normal) + support(maxs, mins, t.normal)
                    - reach.fold(f32::NEG_INFINITY, f32::max);
                assert!(gap <= DIST_EPSILON + ROUNDING, "case {case} gap {gap}");
                let least = if t.fraction > 0.0 { DIST_EPSILON } else { 0.0 };
                assert!(gap >= least - ROUNDING, "case {case} gap {gap}");
                hits += 1;
            } else {
                let shrink = -DIST_EPSILON - ROUNDING;
                assert!(!steps().any(|f| touches(f, shrink)), "case {case} missed");
                misses += 1;
            }
        }
        assert!(embedded > 200, "{embedded} embedded");
        assert!(
            hits > 100 && misses > 30 && from_behind > 200 && inside > 5,
            "{hits} hits, {misses} misses, {from_behind} from behind, {inside} inside"
        );
    }
}
