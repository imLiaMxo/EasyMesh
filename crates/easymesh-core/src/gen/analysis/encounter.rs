//! Which hiding spots come into view on the way through an area.

use std::cell::OnceCell;

use glam::Vec3;

use super::hiding::IN_COVER;
use super::parallel::{with_workers, Stop};
use super::query::Shapes;
use super::Tick;
use crate::collision::{TraceFilter, World, MASK_NPCSOLID_BRUSHONLY};
use crate::gen::{GenError, GenOptions};
use crate::nav::{Dir, NavMesh, SpotEncounter, SpotOrder};

/// The height of the eyes of someone who stands.
const EYE_HEIGHT: f32 = 62.0;

/// How far away a spot can be and still be noticed.
const SEE_RANGE: f32 = 2000.0;

/// The most spots that the file can hold for one encounter.
const MAX_SPOTS: usize = u8::MAX as usize;

/// A way into an area, or out of it.
#[derive(Clone, Copy)]
struct Door {
    dir: Dir,
    /// Position of the area on the other side.
    area: usize,
}

/// A hiding spot in cover. Others are out in the open and seen anyway.
#[derive(Clone, Copy)]
struct Spot {
    id: u32,
    pos: Vec3,
}

/// Fills in `encounters` of every area. The hiding spots are there already, but
/// not their sniper flags.
///
/// There is one for every pair of links of an area, in both directions, so their
/// number grows with the square of the number of links. The engine only does
/// this if `nav_quicksave` is off.
pub(super) fn compute_spot_encounters(
    mesh: &mut NavMesh,
    world: &World,
    opts: &GenOptions,
    tick: Tick,
) -> Result<(), GenError> {
    let areas = mesh.areas.len();
    tick(0)?;
    let shapes = Shapes::new(mesh);
    let search = Search {
        world,
        half_height: opts.hull.half_height,
        doors: doors(mesh, &shapes),
        shapes,
        spots: spots_in_cover(mesh),
    };
    // Every way into every area.
    let entries: Vec<(usize, usize)> = (0..)
        .zip(&search.doors)
        .flat_map(|(area, doors)| (0..doors.len()).map(move |door| (area, door)))
        .collect();
    // Areas before that of the next entry are done.
    let mut report = |done: usize| tick(entries.get(done).map_or(areas, |&(area, _)| area));
    let found = with_workers(opts.threads, |workers| {
        workers.map(entries.len(), &mut report, &|i, stop| {
            search.encounters_from(entries[i].0, entries[i].1, stop)
        })
    })?;
    for area in &mut mesh.areas {
        area.encounters.clear();
    }
    for ((area, _), encounters) in entries.into_iter().zip(found) {
        mesh.areas[area].encounters.extend(encounters);
    }
    tick(areas)
}

/// The links of every area, side by side.
fn doors(mesh: &NavMesh, shapes: &Shapes) -> Vec<Vec<Door>> {
    let doors_of = |area| {
        let on_side = |dir| {
            let areas = shapes.neighbours(area, dir);
            areas.map(move |area| Door { dir, area })
        };
        Dir::ALL.into_iter().flat_map(on_side).collect()
    };
    mesh.areas.iter().map(doors_of).collect()
}

fn spots_in_cover(mesh: &NavMesh) -> Vec<Spot> {
    let spots = mesh.areas.iter().flat_map(|area| &area.hiding_spots);
    let in_cover = spots.filter(|spot| spot.flags & IN_COVER != 0);
    let spot = in_cover.map(|spot| Spot {
        id: spot.id,
        pos: spot.pos,
    });
    spot.collect()
}

struct Search<'a> {
    world: &'a World,
    half_height: f32,
    shapes: Shapes,
    /// The links of every area, side by side.
    doors: Vec<Vec<Door>>,
    /// In the order of their ids.
    spots: Vec<Spot>,
}

impl Search<'_> {
    /// The encounters on the ways from one door of an area to each of the others.
    /// `None` if it was stopped.
    fn encounters_from(&self, area: usize, entry: usize, stop: Stop) -> Option<Vec<SpotEncounter>> {
        let doors = &self.doors[area];
        if doors.len() < 2 {
            return Some(Vec::new());
        }
        let from = doors[entry];
        let start = self.eye_in_door(area, from);
        let candidates: Vec<Candidate> = self
            .spots_near(area)
            .map(|&spot| Candidate {
                spot,
                seen_from_start: OnceCell::new(),
            })
            .collect();
        let others = doors.iter().enumerate().filter(|&(i, _)| i != entry);
        others
            .map(|(_, &to)| {
                let end = self.eye_in_door(area, to);
                Some(SpotEncounter {
                    from_area: self.shapes.areas[from.area].id,
                    from_dir: from.dir as u8,
                    to_area: self.shapes.areas[to.area].id,
                    to_dir: to.dir as u8,
                    spots: self.spots_along(start, end, &candidates, stop)?,
                })
            })
            .collect()
    }

    /// The spots in cover that could be in range from anywhere in the area.
    fn spots_near(&self, area: usize) -> impl Iterator<Item = &Spot> {
        // The slack makes up for rounding.
        const RANGE_SQ: f32 = SEE_RANGE * SEE_RANGE * 1.001;

        let area = &self.shapes.areas[area];
        self.spots.iter().filter(|spot| {
            let x = spot.pos.x - spot.pos.x.max(area.nw.x).min(area.se.x);
            let y = spot.pos.y - spot.pos.y.max(area.nw.y).min(area.se.y);
            x * x + y * y <= RANGE_SQ
        })
    }

    /// The eye of someone who is in the middle of a door of `area`, but at the
    /// height of the ground on the other side.
    fn eye_in_door(&self, area: usize, door: Door) -> Vec3 {
        let other = &self.shapes.areas[door.area];
        let (middle, _) = self.shapes.areas[area].portal_to(other, door.dir);
        middle.with_z(other.get_z(middle.x, middle.y) + EYE_HEIGHT)
    }

    /// The spots that come into view on the way from `start` to `end`, in that
    /// order. `None` if it was stopped.
    fn spots_along(
        &self,
        start: Vec3,
        end: Vec3,
        candidates: &[Candidate],
        stop: Stop,
    ) -> Option<Vec<SpotOrder>> {
        let way = Way::new(start, end);
        let mut found: Vec<(usize, u32)> = Vec::new();
        for candidate in candidates {
            if stop() {
                return None;
            }
            if let Some(stop) = self.first_noticed(&way, candidate) {
                found.push((stop, candidate.spot.id));
            }
        }
        // Those from the same stop stay in the order of their ids.
        found.sort_by_key(|&(stop, _)| stop);
        found.truncate(MAX_SPOTS);
        let order = |(stop, spot_id): (usize, u32)| SpotOrder {
            spot_id,
            // Rounded down.
            t: (255.0 * (way.stops[stop] / way.length)) as u8,
        };
        Some(found.into_iter().map(order).collect())
    }

    /// Where on the way a spot comes into view, if that is after the start and
    /// the spot is then to the side rather than ahead or behind.
    ///
    /// The engine goes from stop to stop until it sees the spot, and only then
    /// asks where it is. This gives the same answer with fewer traces: it finds
    /// the first stop with the spot in view and to the side, and then makes sure
    /// that it was not in view before.
    fn first_noticed(&self, way: &Way, candidate: &Candidate) -> Option<usize> {
        let spot = candidate.spot.pos;
        let sees = |stop: usize| self.sees(way.eye(stop), spot);
        let mut skipped = Vec::new();
        let first = (1..way.stops.len()).find(|&stop| {
            let is_beside = way.is_beside(stop, spot);
            if !is_beside {
                skipped.push(stop);
            }
            is_beside && sees(stop)
        })?;
        let from_start = || *candidate.seen_from_start.get_or_init(|| sees(0));
        let was_seen = from_start() || skipped.into_iter().any(sees);
        (!was_seen).then_some(first)
    }

    fn sees(&self, eye: Vec3, spot: Vec3) -> bool {
        if (spot + Vec3::Z * EYE_HEIGHT - eye).length_squared() > SEE_RANGE * SEE_RANGE {
            return false;
        }
        let target = spot + Vec3::Z * self.half_height;
        let mask = MASK_NPCSOLID_BRUSHONLY;
        let world = self.world;
        !world.line_hits(eye, target, mask, TraceFilter::None)
    }
}

struct Candidate {
    spot: Spot,
    /// All ways from the same door start at the same place.
    seen_from_start: OnceCell<bool>,
}

/// A straight line through an area.
struct Way {
    start: Vec3,
    /// Zero if the way has no length.
    dir: Vec3,
    length: f32,
    /// How far along the way one stops to look around, the end included.
    stops: Vec<f32>,
}

impl Way {
    const STEP: f32 = 25.0;

    fn new(start: Vec3, end: Vec3) -> Way {
        let length = (end - start).length();
        let mut stops = Vec::new();
        let mut along = 0.0;
        while along < length {
            stops.push(along);
            along += Self::STEP;
        }
        stops.push(length);
        Way {
            start,
            dir: normalized(end - start),
            length,
            stops,
        }
    }

    fn eye(&self, stop: usize) -> Vec3 {
        self.start + self.stops[stop] * self.dir
    }

    /// Whether a spot is more than 45 degrees off the way, both ahead and behind.
    fn is_beside(&self, stop: usize, spot: Vec3) -> bool {
        #[allow(clippy::approx_constant)] // The engine has no more digits.
        const COS_45: f32 = 0.7071;

        let to_spot = spot + Vec3::Z * EYE_HEIGHT - self.eye(stop);
        self.dir.dot(normalized(to_spot)).abs() < COS_45
    }
}

/// Zero for zero, as the engine has it.
fn normalized(v: Vec3) -> Vec3 {
    v * (1.0 / (v.length() + f32::EPSILON))
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use glam::vec3;

    use super::super::hiding::compute_hiding_spots;
    use super::super::query::test_support::{forest, grid, ground, link, mesh};
    use super::*;
    use crate::bsp::MapBuilder;
    use crate::gen::test_support::load;
    use crate::nav::HidingSpot;

    /// A way east through area 2, from x = 0 to 200 along y = 0. Area 4 is off to
    /// the side, without a link.
    fn corridor() -> NavMesh {
        let mut m = mesh(&[
            [-200.0, -50.0, 0.0, 50.0],
            [0.0, -50.0, 200.0, 50.0],
            [200.0, -50.0, 400.0, 50.0],
            [0.0, 100.0, 200.0, 2100.0],
        ]);
        link(&mut m, 1, Dir::East, 2);
        link(&mut m, 2, Dir::East, 3);
        m
    }

    /// Puts spots in area 4, with ids from 1, and finds the encounters.
    fn meet(spots: &[(f32, f32, u8)], map: MapBuilder) -> NavMesh {
        let mut m = corridor();
        let spot = |(id, &(x, y, flags)): (u32, &(f32, f32, u8))| HidingSpot {
            id,
            pos: vec3(x, y, 0.0),
            flags,
        };
        m.areas[3].hiding_spots = (1..).zip(spots).map(spot).collect();
        run(&mut m, map);
        m
    }

    fn run(mesh: &mut NavMesh, map: MapBuilder) {
        let (_, world) = load(map);
        let opts = GenOptions::default();
        compute_spot_encounters(mesh, &world, &opts, &mut |_| Ok(())).unwrap();
    }

    /// The spots on the way from one area to another through area 2.
    fn on_the_way(mesh: &NavMesh, from: u32, to: u32) -> Vec<(u32, u8)> {
        let mut ways = mesh.areas[1].encounters.iter();
        let way = ways.find(|e| (e.from_area, e.to_area) == (from, to));
        let spots = way.expect("there is such a way").spots.iter();
        spots.map(|order| (order.spot_id, order.t)).collect()
    }

    #[test]
    fn spots_behind_openings_are_met_in_the_order_of_the_way() {
        // A wall along y = 60 to 64 with openings at x = 35 to 55 and 150 to 170.
        let wall = [(-200.0, 35.0), (55.0, 150.0), (170.0, 400.0)];
        let map = wall.into_iter().fold(ground(), |map, (west, east)| {
            map.solid_box(vec3(west, 60.0, 0.0), vec3(east, 64.0, 200.0))
        });
        let spots = [
            (160.0, 160.0, IN_COVER),
            (45.0, 160.0, IN_COVER),
            // Not in cover.
            (45.0, 160.0, 8),
            // In the corridor, so in view from the start.
            (100.0, -40.0, IN_COVER),
        ];
        let m = meet(&spots, map);
        // From (x, 0) the line to (45, 160) goes through the wall at x + (45 - x)
        // * 60 / 160 and x + (45 - x) * 64 / 160. Of the stops at 0, 25, 50 the
        // first where both are from 35 to 55 is 50 (48.1 and 48). The line to (160,
        // 160) misses the first opening even from x = 0 (60 and 64), and is first
        // in the other one at x = 150 (153.75 and 154). Both spots are then almost
        // straight to the side. 255 * 50 / 200 = 63.75 and 255 * 150 / 200 =
        // 191.25.
        assert_eq!(on_the_way(&m, 1, 3), [(2, 63), (1, 191)]);
        // The other way, the first stops are x = 175 (169.4 and 169) and, for the
        // spot at 45, x = 50 again (63.75 and 63 from x = 75). That is after 25 and
        // 150: 31.875 and 191.25.
        assert_eq!(on_the_way(&m, 3, 1), [(1, 31), (2, 191)]);

        // One for each way, by the side that it starts from: 1 is east, 3 west.
        let ways = m.areas[1].encounters.iter();
        let ways: Vec<_> = ways
            .map(|e| (e.from_area, e.from_dir, e.to_area, e.to_dir))
            .collect();
        assert_eq!(ways, [(3, 1, 1, 3), (1, 3, 3, 1)]);
        // The other areas have one link or none.
        let others = [&m.areas[0], &m.areas[2], &m.areas[3]];
        assert!(others.iter().all(|area| area.encounters.is_empty()));
    }

    /// The first sight of a spot decides. If it is ahead then, within 45 degrees of
    /// the way, it is not listed, not even when it is beside the way later.
    #[test]
    fn a_spot_first_seen_ahead_is_never_met() {
        // A post on the line from (0, 0) to the spot, which crosses x = 10 to 14 at
        // y = 4 to 5.6. From the next stop, x = 25, the post is behind, and the
        // spot is 125 ahead and 60 to the side. At x = 100 that is 50 and 60.
        let spot = [(150.0, 60.0, IN_COVER)];
        let post = |map: MapBuilder| map.solid_box(vec3(10., 2., 0.), vec3(14., 8., 200.));
        let m = meet(&spot, post(ground()));
        assert_eq!(on_the_way(&m, 1, 3), []);
        // A wall along y = 29 to 31 hides it as long as it is ahead. The line from
        // (75, 0) gets there at x = 111 to 114, and that from (100, 0) at 124.
        // 255 * 100 / 200 = 127.5.
        let map = post(ground()).solid_box(vec3(60., 29., 0.), vec3(120., 31., 200.));
        assert_eq!(on_the_way(&meet(&spot, map), 1, 3), [(1, 127)]);
    }

    #[test]
    fn spots_are_noticed_up_to_2000_away() {
        // In range if it is within sqrt(2000^2 - 1999.9^2) = 20 along x, so only
        // at x = 100, halfway.
        let m = meet(&[(100.0, 1999.9, IN_COVER)], ground());
        assert_eq!(on_the_way(&m, 1, 3), [(1, 127)]);
        let m = meet(&[(100.0, 2000.1, IN_COVER)], ground());
        assert_eq!(on_the_way(&m, 1, 3), []);
    }

    #[test]
    fn a_way_has_at_most_255_spots() {
        let m = meet(&[(100.0, 1999.9, IN_COVER); 300], ground());
        let expected: Vec<_> = (1..=255).map(|id| (id, 127)).collect();
        assert_eq!(on_the_way(&m, 1, 3), expected);
    }

    #[test]
    fn a_door_is_as_high_as_the_other_side() {
        let mut m = corridor();
        // Rises from 0 at its west side to 40 at its east side.
        (m.areas[1].ne_z, m.areas[1].se.z) = (40.0, 40.0);
        m.areas[2].nw.z = 60.0;
        m.areas[2].sw_z = 60.0;
        let (_, world) = load(ground());
        let shapes = Shapes::new(&m);
        let search = Search {
            world: &world,
            half_height: 35.5,
            doors: doors(&m, &shapes),
            shapes,
            spots: Vec::new(),
        };
        let eyes: Vec<_> = search.doors[1]
            .iter()
            .map(|&door| search.eye_in_door(1, door))
            .collect();
        assert_eq!(eyes, [vec3(200.0, 0.0, 122.0), vec3(0.0, 0.0, 62.0)]);
    }

    #[test]
    fn a_way_without_length_meets_nothing() {
        // Two links to the same place: the way starts where it ends.
        let mut m = corridor();
        link(&mut m, 2, Dir::East, 3);
        m.areas[3].hiding_spots.push(HidingSpot {
            id: 1,
            pos: vec3(200.0, 160.0, 0.0),
            flags: IN_COVER,
        });
        run(&mut m, ground());
        assert_eq!(m.areas[1].encounters.len(), 3 * 2);
        assert_eq!(on_the_way(&m, 3, 3), []);
    }

    /// The engine's search, stop by stop.
    fn plain_spots(search: &Search, start: Vec3, end: Vec3) -> Vec<SpotOrder> {
        let way = Way::new(start, end);
        let (mut marked, mut order) = (vec![false; search.spots.len()], Vec::new());
        for (stop, &along) in way.stops.iter().enumerate() {
            for (spot, marked) in search.spots.iter().zip(&mut marked) {
                if *marked || !search.sees(way.eye(stop), spot.pos) {
                    continue;
                }
                *marked = true;
                if way.is_beside(stop, spot.pos) && along > 0.0 {
                    order.push(SpotOrder {
                        spot_id: spot.id,
                        t: (255.0 * (along / way.length)) as u8,
                    });
                }
            }
        }
        order
    }

    #[test]
    fn shortcuts_do_not_change_encounters() {
        let mut m = grid(18, 18, 100.0);
        let (_, world) = load(forest(20));
        let opts = GenOptions::default();
        compute_hiding_spots(&mut m, &world, &opts, &mut |_| Ok(())).unwrap();
        // Every spot counts, so that there is more to compare.
        let spots = m.areas.iter_mut().flat_map(|a| &mut a.hiding_spots);
        spots.for_each(|spot| spot.flags = IN_COVER);
        let shapes = Shapes::new(&m);
        let search = Search {
            world: &world,
            half_height: 35.5,
            doors: doors(&m, &shapes),
            shapes,
            spots: spots_in_cover(&m),
        };
        let mut met = 0;
        for area in (0..m.areas.len()).step_by(7) {
            for (i, &from) in search.doors[area].iter().enumerate() {
                let others = search.doors[area].iter().enumerate();
                let others = others.filter(|&(k, _)| k != i);
                let found = search.encounters_from(area, i, &mut || false).unwrap();
                assert_eq!(found.len(), others.clone().count());
                for ((_, &to), found) in others.zip(found) {
                    let (start, end) =
                        (search.eye_in_door(area, from), search.eye_in_door(area, to));
                    let expected = plain_spots(&search, start, end);
                    assert_eq!(found.spots, expected, "area {area}");
                    met += expected.len();
                }
            }
        }
        assert!(met > 100, "{met}");
    }

    /// It is asked once for each of the 2 spots.
    #[test]
    fn a_way_can_be_given_up() {
        let mut m = corridor();
        let spot = |id| HidingSpot {
            id,
            pos: vec3(100.0, 160.0, 0.0),
            flags: IN_COVER,
        };
        m.areas[3].hiding_spots = vec![spot(1), spot(2)];
        let (_, world) = load(ground());
        let shapes = Shapes::new(&m);
        let search = Search {
            world: &world,
            half_height: 35.5,
            doors: doors(&m, &shapes),
            shapes,
            spots: spots_in_cover(&m),
        };
        for allowed in 0..3 {
            let mut asked = 0;
            let mut stop = || {
                asked += 1;
                asked > allowed
            };
            let found = search.encounters_from(1, 0, &mut stop);
            assert_eq!(found.is_some(), allowed == 2);
            assert_eq!(asked, (allowed + 1).min(2));
        }
    }

    /// Run with `--release -- --ignored --nocapture`.
    #[test]
    #[ignore = "prints how long analysis takes"]
    fn time_of_encounters_in_large_meshes() {
        for (columns, rows) in [(60, 50), (160, 125)] {
            let mut m = grid(columns, rows, 25.0);
            let (_, world) = load(forest(40));
            let opts = GenOptions::default();
            compute_hiding_spots(&mut m, &world, &opts, &mut |_| Ok(())).unwrap();
            let start = Instant::now();
            compute_spot_encounters(&mut m, &world, &opts, &mut |_| Ok(())).unwrap();
            let time = start.elapsed();
            let ways = m.areas.iter().flat_map(|a| &a.encounters);
            let met: usize = ways.clone().map(|e| e.spots.len()).sum();
            println!(
                "{} areas, {} spots in cover, {} encounters with {met} spots: {time:?}",
                m.areas.len(),
                spots_in_cover(&m).len(),
                ways.count(),
            );
        }
    }
}
