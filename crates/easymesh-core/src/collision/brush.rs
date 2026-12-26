//! Convex brushes and the sweep of a box against one.

use glam::Vec3;

use super::{Trace, DIST_EPSILON};

/// One bounding plane; the brush lies where `normal · p <= dist`.
#[derive(Clone, Debug)]
pub struct BrushSide {
    /// Unit length, pointing out of the brush.
    pub normal: Vec3,
    pub dist: f32,
    pub surface_flags: u32,
    /// Only there to keep boxes from catching on corners, not part of the shape.
    pub bevel: bool,
}

/// A convex solid.
#[derive(Clone, Debug)]
pub struct Brush {
    pub sides: Vec<BrushSide>,
    pub contents: u32,
    pub mins: Vec3,
    pub maxs: Vec3,
}

/// The outward directions a bevel may be needed in.
const AXES: [Vec3; 6] = [
    Vec3::X,
    Vec3::NEG_X,
    Vec3::Y,
    Vec3::NEG_Y,
    Vec3::Z,
    Vec3::NEG_Z,
];

/// How far outside a plane a corner may lie through rounding.
const CORNER_EPSILON: f32 = 0.03125;

/// Finding the corners of a brush takes time with the fourth power of its
/// sides, so above this many its extent is read off the axial sides.
const MAX_SIDES_FOR_CORNERS: usize = 64;

impl Brush {
    pub fn from_box(mins: Vec3, maxs: Vec3, contents: u32) -> Brush {
        let sides = AXES
            .into_iter()
            .map(|normal| BrushSide {
                normal,
                dist: support(mins, maxs, normal),
                surface_flags: 0,
                bevel: false,
            })
            .collect();
        Brush {
            sides,
            contents,
            mins,
            maxs,
        }
    }

    /// The solid enclosed by `planes`, given as outward unit normal and
    /// distance. If they enclose nothing, the brush has no sides, zero bounds
    /// and never blocks.
    ///
    /// Adds the axial bevels that are missing, but not the bevels a map
    /// compiler puts on slanted edges: brushes loaded from a map bring their
    /// own.
    pub fn from_planes(planes: &[(Vec3, f32)], contents: u32) -> Brush {
        let mut sides: Vec<_> = planes
            .iter()
            .map(|&(normal, dist)| BrushSide {
                normal,
                dist,
                surface_flags: 0,
                bevel: false,
            })
            .collect();
        let Some((mins, maxs)) = bounds(&sides) else {
            return Brush {
                sides: Vec::new(),
                contents,
                mins: Vec3::ZERO,
                maxs: Vec3::ZERO,
            };
        };
        for normal in AXES {
            let dist = support(mins, maxs, normal);
            let present = sides
                .iter()
                .any(|s| s.normal == normal && s.dist <= dist + CORNER_EPSILON);
            if !present {
                sides.push(BrushSide {
                    normal,
                    dist,
                    surface_flags: 0,
                    bevel: true,
                });
            }
        }
        Brush {
            sides,
            contents,
            mins,
            maxs,
        }
    }

    /// A brush made of a map file's sides, kept as they are. `None` if they
    /// enclose nothing, or if there are too many to work out what they enclose.
    pub(super) fn from_sides(sides: Vec<BrushSide>, contents: u32) -> Option<Brush> {
        let shape: Vec<_> = sides.iter().filter(|s| !s.bevel).cloned().collect();
        let (mins, maxs) = if shape.len() <= MAX_SIDES_FOR_CORNERS {
            bounds(&shape)?
        } else {
            axial_bounds(&sides)?
        };
        Some(Brush {
            sides,
            contents,
            mins,
            maxs,
        })
    }

    /// The brush shifted by `offset`, or `None` if that takes it out of the
    /// range of numbers.
    pub(crate) fn moved_by(mut self, offset: Vec3) -> Option<Brush> {
        for side in &mut self.sides {
            side.dist += side.normal.dot(offset);
        }
        self.mins += offset;
        self.maxs += offset;
        (self.mins.is_finite() && self.maxs.is_finite()).then_some(self)
    }

    /// Whether the brush has a side along each axis, in both directions, that is
    /// not outside the box `mins..maxs`. If not, moving boxes may be stopped far
    /// from it, by slanted planes that go on past its edges.
    pub(super) fn has_sides_within(&self, mins: Vec3, maxs: Vec3) -> bool {
        AXES.into_iter().all(|axis| {
            let limit = support(mins, maxs, axis);
            let mut sides = self.sides.iter();
            sides.any(|s| s.normal == axis && s.dist <= limit)
        })
    }

    /// Moves the box `mins..maxs` from `start` to `end` and records in `trace`
    /// where it hits this brush, unless `trace` already holds an earlier hit.
    /// `start_solid` and `all_solid` are only ever set, never cleared.
    ///
    /// A hit replaces the rest of the trace, so `entity` becomes `None`: a
    /// caller that knows the brush's entity fills it in afterwards.
    pub(crate) fn sweep(&self, start: Vec3, end: Vec3, mins: Vec3, maxs: Vec3, trace: &mut Trace) {
        if self.sides.is_empty() {
            return;
        }
        // The last side the box enters through, and the fraction where it does.
        let mut entered: Option<&BrushSide> = None;
        let mut enter = -1.0;
        let mut leave = 1.0_f32;
        let mut ends_inside = true;
        for side in &self.sides {
            // Move the plane out so that the box can be treated as a point.
            let dist = side.dist - support(maxs, mins, side.normal);
            let from = start.dot(side.normal) - dist;
            let to = end.dot(side.normal) - dist;
            if from > 0.0 {
                if to > 0.0 {
                    return;
                }
                let fraction = ((from - DIST_EPSILON) / (from - to)).max(0.0);
                if fraction > enter {
                    enter = fraction;
                    entered = Some(side);
                }
            } else if to > 0.0 {
                ends_inside = false;
                leave = leave.min((from + DIST_EPSILON) / (from - to));
            }
        }

        let mut hit = Trace {
            start_solid: trace.start_solid,
            all_solid: trace.all_solid,
            contents: self.contents,
            ..Trace::miss(end)
        };
        if let Some(side) = entered {
            if enter >= leave {
                return;
            }
            hit.fraction = enter;
            hit.normal = side.normal;
            hit.surface_flags = side.surface_flags;
        } else {
            // Not outside any plane at the start.
            trace.start_solid = true;
            if !ends_inside {
                return;
            }
            trace.all_solid = true;
            hit.start_solid = true;
            hit.all_solid = true;
            hit.fraction = 0.0;
        }
        if hit.fraction < trace.fraction {
            hit.endpos = start + (end - start) * hit.fraction;
            *trace = hit;
        }
    }
}

/// How far the box `mins..maxs` reaches along `direction`.
pub(super) fn support(mins: Vec3, maxs: Vec3, direction: Vec3) -> f32 {
    Vec3::select(direction.cmplt(Vec3::ZERO), mins, maxs).dot(direction)
}

/// Whether `sides` leave no way out to infinity, wherever they are. Usually takes
/// time with the square of their number, at worst with the cube.
pub(crate) fn encloses(sides: &[BrushSide]) -> bool {
    let mut parallel = true;
    for (i, a) in sides.iter().enumerate() {
        for (j, b) in sides.iter().enumerate().skip(i + 1) {
            let edge = a.normal.cross(b.normal);
            if is_open_along(sides, [i, j], edge) || is_open_along(sides, [i, j], -edge) {
                return false;
            }
            parallel &= edge == Vec3::ZERO;
        }
    }
    !parallel
}

/// The extent of the solid enclosed by `sides`, or `None` if they are open or
/// leave no room.
fn bounds(sides: &[BrushSide]) -> Option<(Vec3, Vec3)> {
    let mut mins = Vec3::INFINITY;
    let mut maxs = Vec3::NEG_INFINITY;
    for (i, a) in sides.iter().enumerate() {
        for (j, b) in sides.iter().enumerate().skip(i + 1) {
            let edge = a.normal.cross(b.normal);
            if is_open_along(sides, [i, j], edge) || is_open_along(sides, [i, j], -edge) {
                return None;
            }
            for c in &sides[j + 1..] {
                let Some(corner) = intersection(a, b, c) else {
                    continue;
                };
                let inside = |s: &BrushSide| s.normal.dot(corner) <= s.dist + CORNER_EPSILON;
                if sides.iter().all(inside) {
                    mins = mins.min(corner);
                    maxs = maxs.max(corner);
                }
            }
        }
    }
    mins.cmplt(maxs).all().then_some((mins, maxs))
}

/// The extent that the sides facing along the axes leave, or `None` if one of
/// the six directions has no such side or they leave no room.
fn axial_bounds(sides: &[BrushSide]) -> Option<(Vec3, Vec3)> {
    let reach = |normal: Vec3| {
        let facing = sides.iter().filter(|s| s.normal == normal);
        facing.map(|s| s.dist).reduce(f32::min)
    };
    let maxs = Vec3::new(reach(Vec3::X)?, reach(Vec3::Y)?, reach(Vec3::Z)?);
    let mins = -Vec3::new(
        reach(Vec3::NEG_X)?,
        reach(Vec3::NEG_Y)?,
        reach(Vec3::NEG_Z)?,
    );
    mins.cmplt(maxs).all().then_some((mins, maxs))
}

/// Whether nothing stops a line along the edge between the sides `pair`. A
/// solid that has corners is unbounded only if that is so for one of its edges.
fn is_open_along(sides: &[BrushSide], pair: [usize; 2], edge: Vec3) -> bool {
    let length = edge.length();
    if length < 1e-4 {
        // All but parallel: the direction would be rounding noise.
        return false;
    }
    let direction = edge / length;
    sides
        .iter()
        .enumerate()
        .all(|(i, s)| pair.contains(&i) || s.normal.dot(direction) <= 1e-5)
}

/// The point that three planes share, if there is exactly one.
fn intersection(a: &BrushSide, b: &BrushSide, c: &BrushSide) -> Option<Vec3> {
    let bc = b.normal.cross(c.normal);
    let determinant = a.normal.dot(bc);
    if determinant.abs() < 1e-6 {
        return None;
    }
    let ca = c.normal.cross(a.normal);
    let ab = a.normal.cross(b.normal);
    Some((bc * a.dist + ca * b.dist + ab * c.dist) / determinant)
}

#[cfg(test)]
mod tests {
    use std::f32::consts::FRAC_1_SQRT_2;

    use glam::vec3;

    use super::*;
    use crate::collision::{CONTENTS_GRATE, CONTENTS_SOLID};

    const MINS: Vec3 = vec3(-0.45, -0.45, 0.0);
    const MAXS: Vec3 = vec3(0.45, 0.45, 55.0);
    /// A 32-wide box.
    const WIDE_MINS: Vec3 = vec3(-16., -16., 0.);
    const WIDE_MAXS: Vec3 = vec3(16., 16., 72.);

    fn floor() -> Brush {
        Brush::from_box(vec3(-64., -64., -16.), vec3(64., 64., 0.), CONTENTS_SOLID)
    }

    /// A square pillar turned 45 degrees, its corners at `center ± 64√2` on x and y.
    fn diamond(center: Vec3) -> Brush {
        let planes = [
            vec3(FRAC_1_SQRT_2, FRAC_1_SQRT_2, 0.),
            vec3(FRAC_1_SQRT_2, -FRAC_1_SQRT_2, 0.),
            vec3(-FRAC_1_SQRT_2, FRAC_1_SQRT_2, 0.),
            vec3(-FRAC_1_SQRT_2, -FRAC_1_SQRT_2, 0.),
            Vec3::Z,
            Vec3::NEG_Z,
        ]
        .map(|n| (n, 64.0 + n.dot(center)));
        Brush::from_planes(&planes, CONTENTS_SOLID)
    }
    const DIAMOND_CORNER: f32 = 64.0 * std::f32::consts::SQRT_2;

    fn sweep(brush: &Brush, start: Vec3, end: Vec3, mins: Vec3, maxs: Vec3) -> Trace {
        let mut trace = Trace::miss(end);
        brush.sweep(start, end, mins, maxs, &mut trace);
        trace
    }

    fn assert_close(a: Vec3, b: Vec3, tolerance: f32) {
        assert!(a.abs_diff_eq(b, tolerance), "{a} is not close to {b}");
    }

    #[test]
    fn drop_onto_floor_stops_just_above_it() {
        let t = sweep(&floor(), vec3(0., 0., 50.), vec3(0., 0., -100.), MINS, MAXS);
        assert!(!t.start_solid && !t.all_solid);
        assert_eq!(t.normal, Vec3::Z);
        assert_eq!(t.contents, CONTENTS_SOLID);
        assert!((t.endpos.z - DIST_EPSILON).abs() < 1e-3, "{}", t.endpos.z);
        assert!((t.fraction - (50.0 - DIST_EPSILON) / 150.0).abs() < 1e-6);
    }

    #[test]
    fn sweep_that_misses_is_untouched() {
        let end = vec3(200., 0., -100.);
        let t = sweep(&floor(), vec3(200., 0., 50.), end, MINS, MAXS);
        assert_eq!(t, Trace::miss(end));
    }

    #[test]
    fn start_inside_is_start_solid_and_all_solid() {
        let start = vec3(0., 0., -8.);
        let t = sweep(&floor(), start, vec3(0., 0., -9.), MINS, MAXS);
        assert!(t.start_solid && t.all_solid);
        assert_eq!(t.fraction, 0.0);
        assert_eq!(t.endpos, start);
        assert_eq!(t.contents, CONTENTS_SOLID);
    }

    #[test]
    fn start_inside_ending_outside_is_start_solid_only() {
        let end = vec3(0., 0., 200.);
        let t = sweep(&floor(), vec3(0., 0., -8.), end, MINS, MAXS);
        let expected = Trace {
            start_solid: true,
            ..Trace::miss(end)
        };
        assert_eq!(t, expected);
    }

    #[test]
    fn box_half_width_counts() {
        let wall = Brush::from_box(vec3(100., -64., 0.), vec3(116., 64., 128.), CONTENTS_SOLID);
        let (start, end) = (vec3(0., 0., 1.), vec3(200., 0., 1.));
        let t = sweep(&wall, start, end, WIDE_MINS, WIDE_MAXS);
        assert!((t.endpos.x - (84.0 - DIST_EPSILON)).abs() < 1e-2);
        assert_eq!(t.normal, Vec3::NEG_X);
    }

    #[test]
    fn box_height_counts_under_a_ceiling() {
        let ceiling = Brush::from_box(vec3(-64., -64., 100.), vec3(64., 64., 116.), 1);
        let t = sweep(&ceiling, Vec3::ZERO, vec3(0., 0., 100.), MINS, MAXS);
        assert!((t.endpos.z - (45.0 - DIST_EPSILON)).abs() < 1e-3);
        assert_eq!(t.normal, Vec3::NEG_Z);
    }

    #[test]
    fn ramp_reports_its_slope() {
        let n = vec3(0., -0.5, 0.866_025_4); // 30 degrees
        let ramp = Brush::from_planes(
            &[
                (n, 0.0),
                (Vec3::NEG_Z, 64.0),
                (Vec3::X, 64.0),
                (Vec3::NEG_X, 64.0),
                (Vec3::Y, 128.0),
                (Vec3::NEG_Y, 0.0),
            ],
            CONTENTS_SOLID,
        );
        let t = sweep(&ramp, vec3(0., 64., 200.), vec3(0., 64., -64.), MINS, MAXS);
        assert_eq!(t.normal, n);
        // The uphill edge of the box touches first.
        let height = (64.45 * 0.5 + DIST_EPSILON) / 0.866_025_4;
        assert!((t.endpos.z - height).abs() < 1e-3, "{}", t.endpos.z);
    }

    #[test]
    fn bevels_stop_a_box_snagging_on_a_diagonal_corner() {
        let brush = diamond(Vec3::ZERO);
        let slide = |x: f32| {
            let (start, end) = (vec3(x, -200., 0.), vec3(x, 200., 0.));
            sweep(&brush, start, end, WIDE_MINS, WIDE_MAXS)
        };
        assert_eq!(slide(DIAMOND_CORNER + 16.0 + 1.0).fraction, 1.0);
        let hit = slide(DIAMOND_CORNER + 16.0 - 8.0);
        assert!(hit.fraction < 1.0 && !hit.start_solid);
        assert_eq!(hit.normal, vec3(FRAC_1_SQRT_2, -FRAC_1_SQRT_2, 0.));
    }

    #[test]
    fn hitting_a_bevel_reports_its_normal() {
        let (start, end) = (vec3(200., 0., 0.), Vec3::ZERO);
        let t = sweep(&diamond(Vec3::ZERO), start, end, WIDE_MINS, WIDE_MAXS);
        assert_eq!(t.normal, Vec3::X);
        assert!((t.endpos.x - (DIAMOND_CORNER + 16.0 + DIST_EPSILON)).abs() < 1e-3);
    }

    #[test]
    fn zero_length_sweep_is_a_position_test() {
        let at = |z: f32| sweep(&floor(), vec3(0., 0., z), vec3(0., 0., z), MINS, MAXS);
        assert!(at(-8.0).start_solid && at(-8.0).all_solid);
        assert_eq!(at(1.0), Trace::miss(vec3(0., 0., 1.)));
        // Touching counts as inside.
        assert!(at(0.0).start_solid);
    }

    #[test]
    fn resting_box_slides_along_the_floor() {
        let (start, end) = (vec3(0., 0., DIST_EPSILON), vec3(32., 0., DIST_EPSILON));
        assert_eq!(sweep(&floor(), start, end, MINS, MAXS), Trace::miss(end));
    }

    #[test]
    fn start_closer_than_the_epsilon_hits_at_zero() {
        let start = vec3(0., 0., 0.01);
        let t = sweep(&floor(), start, vec3(0., 0., -10.), MINS, MAXS);
        assert_eq!((t.fraction, t.endpos, t.normal), (0.0, start, Vec3::Z));
        assert!(!t.start_solid);
    }

    #[test]
    fn earliest_hit_wins_in_either_order() {
        let mut near = floor();
        near.sides.iter_mut().for_each(|s| s.surface_flags = 7);
        let far = Brush::from_box(vec3(-64., -64., -64.), vec3(64., 64., -32.), CONTENTS_GRATE);
        let (start, end) = (vec3(0., 0., 50.), vec3(0., 0., -100.));
        let both = |first: &Brush, second: &Brush| {
            let mut t = Trace::miss(end);
            first.sweep(start, end, MINS, MAXS, &mut t);
            second.sweep(start, end, MINS, MAXS, &mut t);
            t
        };
        let expected = sweep(&near, start, end, MINS, MAXS);
        assert_eq!(expected.surface_flags, 7);
        assert_eq!(both(&near, &far), expected);
        assert_eq!(both(&far, &near), expected);
    }

    #[test]
    fn start_solid_survives_a_hit_on_another_brush() {
        let ceiling = Brush::from_box(vec3(-64., -64., 100.), vec3(64., 64., 116.), 1);
        let (start, end) = (vec3(0., 0., -8.), vec3(0., 0., 100.));
        let mut t = Trace::miss(end);
        floor().sweep(start, end, MINS, MAXS, &mut t);
        ceiling.sweep(start, end, MINS, MAXS, &mut t);
        assert!(t.start_solid && !t.all_solid);
        assert_eq!(t.normal, Vec3::NEG_Z);
    }

    #[test]
    fn box_has_six_plain_sides() {
        let brush = floor();
        assert_eq!(brush.sides.len(), 6);
        assert!(brush.sides.iter().all(|s| !s.bevel));
        assert_eq!(brush.mins, vec3(-64., -64., -16.));
        assert_eq!(brush.maxs, vec3(64., 64., 0.));
    }

    #[test]
    fn planes_gain_only_the_missing_axial_bevels() {
        let brush = diamond(Vec3::ZERO);
        let corner = vec3(DIAMOND_CORNER, DIAMOND_CORNER, 64.);
        assert_close(brush.mins, -corner, 1e-3);
        assert_close(brush.maxs, corner, 1e-3);
        let bevels: Vec<_> = brush.sides.iter().filter(|s| s.bevel).collect();
        let normals: Vec<_> = bevels.iter().map(|s| s.normal).collect();
        assert_eq!(normals, [Vec3::X, Vec3::NEG_X, Vec3::Y, Vec3::NEG_Y]);
        assert!(bevels
            .iter()
            .all(|s| (s.dist - DIAMOND_CORNER).abs() < 1e-3));
    }

    #[test]
    fn axial_side_clear_of_the_shape_does_not_replace_the_bevel() {
        let mut planes: Vec<_> = diamond(Vec3::ZERO)
            .sides
            .iter()
            .filter(|s| !s.bevel)
            .map(|s| (s.normal, s.dist))
            .collect();
        planes.push((Vec3::X, 500.0));
        let brush = Brush::from_planes(&planes, CONTENTS_SOLID);
        assert!(brush
            .sides
            .iter()
            .any(|s| s.normal == Vec3::X && s.dist < 100.0));
    }

    #[test]
    fn bounds_hold_far_from_the_origin() {
        let center = vec3(15_000., -14_000., 9_000.);
        let brush = diamond(center);
        let corner = vec3(DIAMOND_CORNER, DIAMOND_CORNER, 64.);
        assert_close(brush.mins, center - corner, 0.05);
        assert_close(brush.maxs, center + corner, 0.05);
    }

    #[test]
    fn nearly_duplicate_planes_still_enclose_a_solid() {
        let mut planes: Vec<_> = floor().sides.iter().map(|s| (s.normal, s.dist)).collect();
        planes.push((vec3(1., 1e-7, 1e-7), 64.0));
        let brush = Brush::from_planes(&planes, CONTENTS_SOLID);
        assert_close(brush.mins, floor().mins, 1e-3);
        assert_close(brush.maxs, floor().maxs, 1e-3);
    }

    #[test]
    fn planes_that_enclose_nothing_never_block() {
        let open_box = [
            (Vec3::X, 64.0),
            (Vec3::NEG_X, 64.0),
            (Vec3::Y, 64.0),
            (Vec3::NEG_Y, 64.0),
            (Vec3::Z, 0.0),
        ];
        let corner = [(Vec3::X, 0.0), (Vec3::Y, 0.0), (Vec3::Z, 0.0)];
        let contradictory = [
            (Vec3::X, 64.0),
            (Vec3::NEG_X, 64.0),
            (Vec3::Y, 64.0),
            (Vec3::NEG_Y, 64.0),
            (Vec3::Z, 0.0),
            (Vec3::NEG_Z, -10.0),
        ];
        let cases: [&[(Vec3, f32)]; 5] = [&[], &corner[..1], &corner, &open_box, &contradictory];
        for planes in cases {
            let brush = Brush::from_planes(planes, CONTENTS_SOLID);
            assert_eq!((brush.mins, brush.maxs), (Vec3::ZERO, Vec3::ZERO));
            let (start, end) = (vec3(-1., -1., 50.), vec3(-1., -1., -100.));
            assert_eq!(sweep(&brush, start, end, MINS, MAXS), Trace::miss(end));
        }
    }

    /// An upright prism with `count` slanted walls around the z axis.
    fn prism(count: usize) -> Vec<BrushSide> {
        let wall = |i| {
            let angle = (i as f32 + 0.5) / count as f32 * std::f32::consts::TAU;
            (vec3(angle.cos(), angle.sin(), 0.), 64.0)
        };
        let caps = [(Vec3::Z, 32.0), (Vec3::NEG_Z, 0.0)];
        let planes = (0..count).map(wall).chain(caps);
        let side = |(normal, dist)| BrushSide {
            normal,
            dist,
            surface_flags: 0,
            bevel: false,
        };
        planes.map(side).collect()
    }

    #[test]
    fn only_closed_shapes_enclose() {
        for closed in [floor().sides, diamond(Vec3::ZERO).sides, prism(500)] {
            assert!(encloses(&closed));
        }
        for missing in 0..6 {
            let mut sides = floor().sides;
            sides.remove(missing);
            assert!(!encloses(&sides), "without side {missing}");
        }
        assert!(!encloses(&prism(5)[..5]));
        assert!(!encloses(&floor().sides[..2]));
        assert!(!encloses(&[]));
    }

    #[test]
    fn many_sided_brush_takes_its_extent_from_the_axial_bevels() {
        assert!(Brush::from_sides(prism(500), 1).is_none());
        let mut sides = prism(500);
        for normal in [Vec3::X, Vec3::NEG_X, Vec3::Y, Vec3::NEG_Y] {
            sides.push(BrushSide {
                normal,
                dist: 65.0,
                surface_flags: 0,
                bevel: true,
            });
        }
        let brush = Brush::from_sides(sides, 1).unwrap();
        assert_eq!(brush.sides.len(), 506);
        assert_eq!(brush.mins, vec3(-65., -65., 0.));
        assert_eq!(brush.maxs, vec3(65., 65., 32.));
    }

    #[test]
    fn extent_of_few_sides_ignores_loose_bevels() {
        let mut sides = prism(6);
        sides.push(BrushSide {
            normal: Vec3::X,
            dist: 500.0,
            surface_flags: 0,
            bevel: true,
        });
        let brush = Brush::from_sides(sides, 1).unwrap();
        assert!(brush.maxs.x < 75.0);
    }

    #[test]
    fn moved_brush_keeps_its_shape() {
        let offset = vec3(100., -20., 7.);
        let moved = diamond(Vec3::ZERO).moved_by(offset).unwrap();
        let expected = diamond(offset);
        assert_close(moved.mins, expected.mins, 1e-3);
        assert_close(moved.maxs, expected.maxs, 1e-3);
        for (a, b) in moved.sides.iter().zip(&expected.sides) {
            assert!(a.normal == b.normal && (a.dist - b.dist).abs() < 1e-3);
        }
        assert!(floor().moved_by(Vec3::splat(f32::MAX) * 2.0).is_none());
    }
}
