//! Traces that search the index along the sweep, against ones that try
//! everything in the box around it.

use std::collections::HashSet;

use glam::vec3;

use super::tests::Lcg;
use super::*;
use crate::bsp::{BspPlane, MapBuilder};
use crate::props::box_to_brush;
use crate::testmaps::{self, real_map};

impl World {
    /// `trace_hull` as it was before the index could search along a sweep. Also
    /// returns what it tried.
    fn trace_hull_by_box(&self, sweep: &Case) -> (Trace, Candidates) {
        let &Case {
            start,
            end,
            hull: (mins, maxs),
            mask,
            filter,
        } = sweep;
        let (low, high) = box_around_sweep(start, end, mins, maxs);
        let wanted = |id| self.blocks(id as usize, mask, filter);
        let candidates = self.index.candidates(low, high, wanted);
        let trace = self.trace_candidates(&candidates, start, end, mins, maxs);
        (trace, candidates)
    }

    /// What `trace_hull` tries, if it searches along the sweep.
    fn candidates_along(&self, sweep: &Case) -> Option<Candidates> {
        let &Case {
            start,
            end,
            hull: (mins, maxs),
            mask,
            filter,
        } = sweep;
        let along = Sweep::new(start, end, mins, maxs)?;
        let (low, high) = box_around_sweep(start, end, mins, maxs);
        let wanted = |id| self.blocks(id as usize, mask, filter);
        Some(self.index.candidates_along(&along, low, high, wanted))
    }
}

/// One call of `trace_hull`.
#[derive(Clone, Copy, Debug)]
struct Case {
    start: Vec3,
    end: Vec3,
    hull: (Vec3, Vec3),
    mask: u32,
    filter: TraceFilter,
}

/// A point, the boxes that generation moves or tests for room, and a lopsided
/// one.
const HULLS: [(Vec3, Vec3); 9] = [
    (Vec3::ZERO, Vec3::ZERO),
    (vec3(-0.45, -0.45, 0.0), vec3(0.45, 0.45, 55.0)),
    (vec3(-16.0, -16.0, 0.0), vec3(16.0, 16.0, 71.0)),
    (vec3(-16.0, -16.0, 0.0), vec3(16.0, 16.0, 55.0)),
    (vec3(-10.0, -10.0, -10.0), vec3(10.0, 10.0, 10.0)),
    (vec3(-0.5, -0.5, -0.5), vec3(0.5, 0.5, 0.5)),
    (vec3(-12.5, -25.0, 0.0), vec3(12.5, 25.0, 1.0)),
    (Vec3::ZERO, vec3(25.0, 25.0, 0.0)),
    (vec3(-3.0, 0.0, -40.0), vec3(1.0, 30.0, 0.5)),
];

/// The ones that generation and analysis use, and all there is.
const MASKS: [u32; 7] = [
    MASK_NPCSOLID_BRUSHONLY,
    MASK_NPCSOLID,
    MASK_PLAYERSOLID_BRUSHONLY,
    MASK_PLAYERSOLID,
    CONTENTS_SOLID | CONTENTS_MOVEABLE | CONTENTS_PLAYERCLIP,
    // What visibility goes by; 0x40 blocks sight.
    CONTENTS_SOLID | CONTENTS_MOVEABLE | CONTENTS_MONSTER | 0x40,
    u32::MAX,
];

const FILTERS: [TraceFilter; 4] = [
    TraceFilter::None,
    TraceFilter::WalkThru(WALK_THRU_EVERYTHING),
    TraceFilter::WalkThru(WALK_THRU_FUNC_DOORS),
    TraceFilter::Ground,
];

/// Every field, so that -0 is not 0 and NaN is itself.
fn bits(trace: &Trace) -> [u32; 13] {
    let &Trace {
        fraction,
        endpos,
        normal,
        start_solid,
        all_solid,
        contents,
        surface_flags,
        on_displacement,
        entity,
    } = trace;
    [
        fraction.to_bits(),
        endpos.x.to_bits(),
        endpos.y.to_bits(),
        endpos.z.to_bits(),
        normal.x.to_bits(),
        normal.y.to_bits(),
        normal.z.to_bits(),
        start_solid.into(),
        all_solid.into(),
        contents,
        surface_flags,
        on_displacement.into(),
        entity.map_or(u32::MAX, |e| e + 1),
    ]
}

/// What a set of traces came to.
#[derive(Default)]
struct Tally {
    traces: usize,
    /// How many searched along the sweep.
    along: usize,
    /// What all traces tried before, and what they try now.
    tried_by_box: usize,
    tried: usize,
    /// Whether they hit, started solid and stayed solid, and were stopped by a
    /// displacement or an entity.
    outcomes: HashSet<[bool; 5]>,
    /// Whether lines hit, and started solid.
    answers: HashSet<(bool, bool)>,
}

impl Tally {
    fn check(&mut self, world: &World, case: &Case) {
        let &Case {
            start,
            end,
            hull: (mins, maxs),
            mask,
            filter,
        } = case;
        let (expected, all) = world.trace_hull_by_box(case);
        let found = world.trace_hull(start, end, mins, maxs, mask, filter);
        assert_eq!(bits(&found), bits(&expected), "{case:?}");

        let hits = world.hull_hits(start, end, mins, maxs, mask, filter);
        assert_eq!(hits, expected.fraction < 1.0, "{case:?}");

        // The two ways to ask only whether a line is free.
        let (line, _) = world.trace_hull_by_box(&Case {
            hull: (Vec3::ZERO, Vec3::ZERO),
            ..*case
        });
        let hits = line.fraction < 1.0;
        let answers = [
            world.line_hits(start, end, mask, filter),
            world.line_blocked(start, end, mask, filter),
        ];
        assert_eq!(answers, [hits, hits || line.start_solid], "{case:?}");
        self.answers.insert((hits, line.start_solid));

        // Whatever brush stops the line is among those near it.
        let stops = |brush: &Brush| {
            let mut alone = Trace::miss(end);
            brush.sweep(start, end, Vec3::ZERO, Vec3::ZERO, &mut alone);
            alone.fraction.to_bits() == line.fraction.to_bits()
        };
        if hits && !line.on_displacement {
            let brush = world.find_brush_along(start, end, mask, filter, stops);
            assert!(brush.is_some(), "{case:?}");
        }

        self.traces += 1;
        self.tried_by_box += all.as_slice().len();
        self.outcomes.insert([
            found.fraction < 1.0,
            found.start_solid,
            found.all_solid,
            found.on_displacement,
            found.entity.is_some(),
        ]);
        let Some(along) = world.candidates_along(case) else {
            self.tried += all.as_slice().len();
            return;
        };
        self.along += 1;
        self.tried += along.as_slice().len();
        // Equal traces only show that nothing decisive was left out. This shows
        // that nothing was that could decide any trace.
        let mut kept = along.as_slice().iter().copied().peekable();
        for &id in all.as_slice() {
            if kept.next_if_eq(&id).is_some() {
                continue;
            }
            let mut only = Candidates::default();
            only.push(id);
            let alone = world.trace_candidates(&only, start, end, mins, maxs);
            assert_eq!(bits(&alone), bits(&Trace::miss(end)), "{id} in {case:?}");
        }
        assert_eq!(kept.next(), None, "{case:?} tries more than before");
    }

    /// Checks `count` traces of all kinds in and around `world`.
    fn run(&mut self, world: &World, count: usize, random: &mut Lcg) {
        let (low, high) = world.bounds();
        let (low, high) = (low - 40.0, high + 40.0);
        for i in 0..count {
            let hull = HULLS[random.below(HULLS.len())];
            let start = match i % 4 {
                // Whole numbers, as on the grid of the generator, so that boxes
                // touch what they pass and hit several things at once.
                0 => random.point(low, high).round(),
                1 => random.solid_point(world),
                2 => random.corner_point(world, hull),
                _ => random.point(low, high),
            };
            let length = 2.0_f32.powf(random.between(0.0, 13.0));
            let sideways = random.point(Vec3::NEG_ONE, Vec3::ONE);
            let axis = random.below(3);
            let end = match i / 4 % 8 {
                0 => random.point(low, high),
                1 => random.point(low, high).round(),
                2 => random.corner_point(world, hull),
                // Past a corner, along the line to it.
                3 => start + (random.corner_point(world, hull) - start) * 1.5,
                4 => start + Vec3::AXES[axis] * length * sideways.x.signum(),
                // Level with an axis, and at 45 degrees in every way.
                5 => start + (sideways - Vec3::AXES[axis] * sideways[axis]) * length,
                6 => start + sideways.signum() * length.round(),
                _ => start + sideways * (length / 16.0) * (i / 32 % 2) as f32,
            };
            self.check(
                world,
                &Case {
                    start,
                    end,
                    hull,
                    mask: MASKS[random.below(MASKS.len())],
                    filter: FILTERS[random.below(FILTERS.len())],
                },
            );
        }
    }
}

impl Lcg {
    fn below(&mut self, count: usize) -> usize {
        (self.between(0.0, count as f32) as usize).min(count - 1)
    }

    /// The box around any solid.
    fn solid(&mut self, world: &World) -> (Vec3, Vec3) {
        let count = world.brushes.len() + world.triangles.len();
        match world.primitive(self.below(count)) {
            Primitive::Brush(b) => (b.brush.mins, b.brush.maxs),
            Primitive::Triangle(t) => {
                let [a, b, c] = world.meshes[t.mesh as usize].triangles()[t.triangle as usize];
                (a.min(b).min(c), a.max(b).max(c))
            }
        }
    }

    /// Somewhere in the box around any solid.
    fn solid_point(&mut self, world: &World) -> Vec3 {
        let (mins, maxs) = self.solid(world);
        self.point(mins, maxs)
    }

    /// Where a box is next to a corner of a solid: exactly touching it, or as far
    /// from it or into it as makes a difference to one of the tests.
    fn corner_point(&mut self, world: &World, hull: (Vec3, Vec3)) -> Vec3 {
        const OFFSETS: [f32; 9] = [
            0.0,
            DIST_EPSILON,
            DIST_EPSILON * 0.99,
            DIST_EPSILON * 1.01,
            DIST_EPSILON * 2.0,
            0.001,
            INDEX_PADDING,
            INDEX_PADDING + DIST_EPSILON,
            1.0,
        ];
        let (mins, maxs) = self.solid(world);
        Vec3::from_array(std::array::from_fn(|axis| {
            let offset = OFFSETS[self.below(OFFSETS.len())] * [1.0, -1.0][self.below(2)];
            let faces = [mins[axis] - hull.1[axis], maxs[axis] - hull.0[axis]];
            faces[self.below(2)] + offset
        }))
    }
}

/// Every kind of solid: boxes, wedges and tetrahedra with and without sides along
/// the axes, turned boxes with the bevels of a prop, terrain, and entities that
/// some of the filters pass through.
fn mixed_world() -> World {
    let mut random = Lcg(11);
    let mut map = MapBuilder::new();
    for (mins, maxs) in random.boxes(120, 900.0) {
        map = map.solid_box(mins.round(), maxs.round());
    }
    for _ in 0..40 {
        // A sharp wedge. Its planes go on far past its edge.
        let at = random.point(Vec3::splat(-900.0), Vec3::splat(900.0));
        let steep = vec3(random.between(-0.4, 0.4), 0.2, 1.0).normalize();
        let planes = [
            steep,
            -steep.with_y(-steep.y),
            Vec3::NEG_Y,
            Vec3::X,
            Vec3::NEG_X,
        ]
        .map(|n| (n.normalize(), n.normalize().dot(at) + 20.0));
        map = map.brush(&planes, CONTENTS_SOLID);
        let at = random.point(Vec3::splat(-900.0), Vec3::splat(900.0));
        let planes = [
            Vec3::ONE,
            vec3(1.0, -1.0, -1.0),
            vec3(-1.0, 1.0, -1.0),
            vec3(-1.0, -1.0, 1.0),
        ]
        .map(|n| (n.normalize(), n.normalize().dot(at) + 25.0));
        map = map.brush(&planes, CONTENTS_GRATE);
    }
    for (i, (low, size)) in [(-900.0, 512.0), (0.0, 128.0), (200.0, 700.0)]
        .into_iter()
        .enumerate()
    {
        let corners = [(0.0, 0.0), (0.0, 1.0), (1.0, 1.0), (1.0, 0.0)]
            .map(|(x, y)| vec3(low + x * size, low + y * size, 40.0 * i as f32));
        let heights: Vec<f32> = (0..81).map(|_| random.between(-60.0, 60.0)).collect();
        map = map.displacement(corners, 3, &heights);
    }
    let classes = [
        "func_wall",
        "func_door",
        "func_brush",
        "func_breakable",
        "prop_door",
    ];
    for (i, (mins, maxs)) in random.boxes(50, 900.0).into_iter().enumerate() {
        let class = classes[i % classes.len()];
        // Every third is see-through.
        let render_mode = if i % 3 == 0 { "2" } else { "0" };
        let pairs = [("classname", class), ("rendermode", render_mode)];
        map = map.brush_entity(&pairs, &[(mins, maxs, CONTENTS_SOLID)]);
    }

    let mut bsp = Bsp::parse(&map.build()).unwrap();
    for (mins, maxs) in random.boxes(60, 100.0) {
        let at = Placement {
            origin: random.point(Vec3::splat(-800.0), Vec3::splat(800.0)),
            angles: random.point(Vec3::splat(-180.0), Vec3::splat(180.0)),
            scale: 1.0,
        };
        let brush = box_to_brush(mins, maxs, &at, CONTENTS_SOLID).unwrap();
        let first = bsp.brush_sides.len();
        for side in &brush.sides {
            bsp.brush_sides.push(BspBrushSide {
                plane: bsp.planes.len() as u32,
                surface_flags: side.surface_flags,
                bevel: side.bevel,
            });
            bsp.planes.push(BspPlane {
                normal: side.normal,
                dist: side.dist,
            });
        }
        bsp.models[0].brushes.push(bsp.brushes.len() as u32);
        bsp.brushes.push(crate::bsp::BspBrush {
            sides: first..bsp.brush_sides.len(),
            contents: brush.contents,
        });
    }
    World::from_bsp(&bsp, &SolidOptions::default())
}

fn loose_brushes(world: &World) -> usize {
    let is_loose = |b: &&SolidBrush| {
        let (mins, maxs) = (b.brush.mins, b.brush.maxs);
        !b.brush
            .has_sides_within(mins - INDEX_PADDING, maxs + INDEX_PADDING)
    };
    world.brushes.iter().filter(is_loose).count()
}

/// The hull moves diagonally past a corner of an octahedron that is cut off by
/// bevels a little outside its real sides, as those of props are. The box in the
/// index ends at the bevels, and rounding puts the way of the hull just past it,
/// so this is only found because the search along the way leaves a margin.
#[test]
fn a_brush_just_beside_the_way_is_tried() {
    let mut bsp = Bsp::parse(&MapBuilder::new().build()).unwrap();
    let first = bsp.brush_sides.len();
    let mut add_side = |normal: Vec3, dist: f32, bevel: bool| {
        bsp.brush_sides.push(BspBrushSide {
            plane: bsp.planes.len() as u32,
            surface_flags: 0,
            bevel,
        });
        bsp.planes.push(BspPlane { normal, dist });
    };
    let root = 3.0_f32.sqrt();
    for x in [1.0, -1.0] {
        for y in [1.0, -1.0] {
            for z in [1.0, -1.0] {
                add_side(vec3(x, y, z) / root, 8.0 / root, false);
            }
        }
    }
    for axis in Vec3::AXES {
        add_side(axis, 8.06, true);
        add_side(-axis, 8.06, true);
    }
    bsp.models[0].brushes.push(bsp.brushes.len() as u32);
    bsp.brushes.push(crate::bsp::BspBrush {
        sides: first..bsp.brush_sides.len(),
        contents: CONTENTS_SOLID,
    });
    let world = World::from_bsp(&bsp, &SolidOptions::default());

    let case = Case {
        start: vec3(24.59075, -25.97125, -50.0),
        end: vec3(23.59075, 74.02875, 50.0),
        hull: (Vec3::splat(-16.0), Vec3::splat(16.0)),
        mask: CONTENTS_SOLID,
        filter: TraceFilter::None,
    };
    Tally::default().check(&world, &case);
    let (mins, maxs) = case.hull;
    let trace = world.trace_hull(case.start, case.end, mins, maxs, case.mask, case.filter);
    assert_eq!((trace.fraction, trace.normal), (0.499_498_37, Vec3::X));
}

#[test]
fn traces_of_the_test_maps_are_the_same_as_by_box() {
    let maps = [
        testmaps::flat_room(),
        testmaps::two_levels(40.0),
        testmaps::ramp_room(0.8),
        testmaps::low_ceiling(60.0),
        testmaps::staircase(8, 16.0, 20.0),
        testmaps::fence(50.0, 4.0),
        testmaps::ladder_room(128.0),
    ];
    for (i, map) in maps.into_iter().enumerate() {
        let bsp = Bsp::parse(&map.build()).unwrap();
        let world = World::from_bsp(&bsp, &SolidOptions::default());
        let mut tally = Tally::default();
        tally.run(&world, 30_000, &mut Lcg(i as u32));
        assert!(tally.along > tally.traces / 4, "{}", tally.along);
    }
}

#[test]
fn traces_among_every_kind_of_solid_are_the_same_as_by_box() {
    let world = mixed_world();
    // The wedges and tetrahedra, and nothing else.
    assert_eq!(loose_brushes(&world), 80);
    let mut tally = Tally::default();
    tally.run(&world, 100_000, &mut Lcg(5));
    // Misses, and hits and starts inside of every kind.
    for outcome in [
        [false, false, false, false, false],
        [false, true, false, false, false],
        [true, false, false, false, false],
        [true, true, false, false, false],
        [true, true, true, false, false],
        [true, false, false, true, false],
        [true, true, true, true, false],
        [true, false, false, false, true],
        [true, true, true, false, true],
    ] {
        assert!(tally.outcomes.contains(&outcome), "no {outcome:?}");
    }
}

#[test]
fn traces_of_a_real_map_are_the_same_as_by_box() {
    let Some(bytes) = real_map() else { return };
    let bsp = Bsp::parse(&bytes).unwrap();
    let world = World::from_bsp(&bsp, &SolidOptions::default());
    let mut tally = Tally::default();
    tally.run(&world, 50_000, &mut Lcg(1));
    println!(
        "{} traces, {} along the sweep; {} candidates by box, {} now; {} of {} brushes loose",
        tally.traces,
        tally.along,
        tally.tried_by_box,
        tally.tried,
        loose_brushes(&world),
        world.brushes.len(),
    );
    assert_eq!(tally.answers.len(), 4);
    // What all of this is for.
    assert!(tally.tried * 4 < tally.tried_by_box);
}

#[test]
fn traces_with_odd_numbers_are_the_same_as_by_box() {
    let world = mixed_world();
    let mut tally = Tally::default();
    let odd = [
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::MAX,
        f32::MIN,
        1e20,
        3e6,
        -2e5,
        1e-40,
        -0.0,
    ];
    for (i, &number) in odd.iter().enumerate() {
        for place in 0..4 * 7 {
            let mut points = [
                vec3(-700.0, 10.0, 30.0),
                vec3(650.0, 420.0, -90.0),
                HULLS[i % HULLS.len()].0,
                HULLS[i % HULLS.len()].1,
            ];
            // One, two or all three of the coordinates.
            for axis in (0..3).filter(|axis| (place % 7 + 1) >> axis & 1 == 1) {
                points[place / 7][axis] = number;
            }
            let [start, end, mins, maxs] = points;
            for filter in FILTERS {
                let hull = (mins, maxs);
                let mask = MASK_NPCSOLID;
                let case = Case {
                    start,
                    end,
                    hull,
                    mask,
                    filter,
                };
                tally.check(&world, &case);
            }
        }
    }
    assert!(tally.along > 0 && tally.along < tally.traces);
}
