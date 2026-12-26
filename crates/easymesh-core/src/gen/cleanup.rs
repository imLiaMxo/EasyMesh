//! Removes tiny areas that nothing leads to.
//!
//! This is EasyMesh's own opt-in fix; the engine has nothing like it.

use std::collections::{HashMap, HashSet};

use crate::nav::{NavLadder, NavMesh};

/// Groups of areas that cover less than this together, in square units seen from
/// above, are removed. It is 16 sampling cells.
const MIN_GROUP_SIZE: f64 = 10_000.0;

/// Removes small groups of areas that are cut off from the rest, with every
/// reference to them, and gives the number of areas removed. The ids of the
/// others stay, and the largest group is always kept.
///
/// A connection joins two areas whichever way it leads, and a ladder joins all
/// the areas at its ends.
pub(crate) fn clean_tiny_areas(mesh: &mut NavMesh) -> usize {
    let group_of = find_groups(mesh);
    let mut sizes = vec![0.0; mesh.areas.len()];
    let mut lowest_ids = vec![u32::MAX; mesh.areas.len()];
    for (area, &group) in mesh.areas.iter().zip(&group_of) {
        let (width, length) = (area.se.x - area.nw.x, area.se.y - area.nw.y);
        sizes[group] += f64::from(width) * f64::from(length);
        lowest_ids[group] = lowest_ids[group].min(area.id);
    }
    let largest = (0..sizes.len()).max_by(|&a, &b| {
        let by_size = sizes[a].total_cmp(&sizes[b]);
        by_size.then(lowest_ids[b].cmp(&lowest_ids[a]))
    });

    let is_removed = |group: usize| sizes[group] < MIN_GROUP_SIZE && Some(group) != largest;
    let removed: HashSet<u32> = mesh
        .areas
        .iter()
        .zip(&group_of)
        .filter(|&(_, &group)| is_removed(group))
        .map(|(area, _)| area.id)
        .collect();
    if !removed.is_empty() {
        remove_areas(mesh, &removed);
    }
    removed.len()
}

/// Removes areas and whatever refers to them. A ladder goes if none of the areas
/// that it led to is left.
fn remove_areas(mesh: &mut NavMesh, removed: &HashSet<u32>) {
    let mut removed_ladders = HashSet::new();
    mesh.ladders.retain_mut(|ladder| {
        let led_somewhere = ends(ladder).iter().any(|&&mut id| id != 0);
        for id in ends(ladder) {
            if removed.contains(id) {
                *id = 0;
            }
        }
        let is_kept = !led_somewhere || ends(ladder).iter().any(|&&mut id| id != 0);
        if !is_kept {
            removed_ladders.insert(ladder.id);
        }
        is_kept
    });
    mesh.areas.retain_mut(|area| {
        for list in &mut area.connections {
            list.retain(|id| !removed.contains(id));
        }
        for list in [&mut area.ladders_up, &mut area.ladders_down] {
            list.retain(|id| !removed_ladders.contains(id));
        }
        !removed.contains(&area.id)
    });
}

/// The ids of the areas at the ends of a ladder; 0 where there is none.
fn ends(ladder: &mut NavLadder) -> [&mut u32; 5] {
    [
        &mut ladder.top_forward,
        &mut ladder.top_left,
        &mut ladder.top_right,
        &mut ladder.top_behind,
        &mut ladder.bottom_area,
    ]
}

/// A number for each area, in order, that it shares with the areas that it is
/// joined to, over any number of others. The numbers are below the number of
/// areas.
fn find_groups(mesh: &mut NavMesh) -> Vec<usize> {
    let ids = mesh.areas.iter().enumerate();
    let index_of: HashMap<u32, usize> = ids.map(|(i, area)| (area.id, i)).collect();
    let mut groups = Groups::new(mesh.areas.len());
    for (i, area) in mesh.areas.iter().enumerate() {
        for to in area.connections.iter().flatten() {
            if let Some(&to) = index_of.get(to) {
                groups.join(i, to);
            }
        }
    }
    for ladder in &mut mesh.ladders {
        let ends = ends(ladder);
        let mut areas = ends.iter().filter_map(|id| index_of.get(id));
        if let Some(&first) = areas.next() {
            areas.for_each(|&other| groups.join(first, other));
        }
    }
    (0..mesh.areas.len()).map(|i| groups.find(i)).collect()
}

/// Things that are joined one pair at a time.
struct Groups {
    /// Leads from each thing to the first one of its group, which leads to
    /// itself.
    toward_first: Vec<usize>,
}

impl Groups {
    fn new(count: usize) -> Groups {
        Groups {
            toward_first: (0..count).collect(),
        }
    }

    fn find(&mut self, mut i: usize) -> usize {
        while self.toward_first[i] != i {
            // Halves the way for the next search.
            self.toward_first[i] = self.toward_first[self.toward_first[i]];
            i = self.toward_first[i];
        }
        i
    }

    fn join(&mut self, a: usize, b: usize) {
        let (a, b) = (self.find(a), self.find(b));
        self.toward_first[a.max(b)] = a.min(b);
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::nav::{Dir, NavArea};
    use glam::vec3;

    /// A square area; its place does not matter here.
    fn area(id: u32, side: f32) -> NavArea {
        NavArea::new(id, vec3(0.0, 0.0, 0.0), vec3(side, side, 0.0), 0.0, 0.0)
    }

    fn ladder(id: u32, bottom_area: u32, top_forward: u32) -> NavLadder {
        NavLadder {
            id,
            width: 32.0,
            top: vec3(0.0, 0.0, 100.0),
            bottom: vec3(0.0, 0.0, 0.0),
            length: 100.0,
            dir: Dir::North,
            top_forward,
            top_left: 0,
            top_right: 0,
            top_behind: 0,
            bottom_area,
        }
    }

    /// `links` lead from one area to another, one way each.
    fn mesh(mut areas: Vec<NavArea>, links: &[(u32, u32)], ladders: Vec<NavLadder>) -> NavMesh {
        for &(from, to) in links {
            let from = areas.iter_mut().find(|a| a.id == from).unwrap();
            from.connections[Dir::East as usize].push(to);
        }
        NavMesh {
            bsp_size: 0,
            analyzed: false,
            places: Vec::new(),
            areas,
            ladders,
        }
    }

    fn ids(mesh: &NavMesh) -> Vec<u32> {
        mesh.areas.iter().map(|a| a.id).collect()
    }

    #[test]
    fn a_tiny_island_goes_and_the_rest_stays_as_it_is() {
        let main = mesh(vec![area(2, 200.0), area(9, 50.0)], &[(2, 9)], Vec::new());
        let mut m = main.clone();
        m.areas.insert(1, area(5, 25.0));
        m.areas.push(area(3, 25.0));
        m.areas[1].connections[0].push(3);
        assert_eq!(clean_tiny_areas(&mut m), 2);
        assert_eq!(m, main);
        m.validate().unwrap();
    }

    #[test]
    fn an_island_stays_from_the_limit_up() {
        let below = f32::from_bits(100.0_f32.to_bits() - 1);
        let mut m = mesh(
            vec![area(1, 500.0), area(2, 100.0), area(3, below)],
            &[],
            Vec::new(),
        );
        assert_eq!(clean_tiny_areas(&mut m), 1);
        assert_eq!(ids(&m), [1, 2]);
    }

    #[test]
    fn the_size_is_that_of_the_whole_group() {
        let areas = (1..=6).map(|id| area(id, if id == 1 { 500.0 } else { 50.0 }));
        // Four of 2500 are just enough; the fifth is on its own.
        let links = [(2, 3), (4, 3), (4, 5)];
        let mut m = mesh(areas.collect(), &links, Vec::new());
        assert_eq!(clean_tiny_areas(&mut m), 1);
        assert_eq!(ids(&m), [1, 2, 3, 4, 5]);
    }

    #[test]
    fn a_link_joins_whichever_way_it_leads() {
        for link in [(1, 2), (2, 1)] {
            let mut m = mesh(vec![area(1, 500.0), area(2, 25.0)], &[link], Vec::new());
            assert_eq!(clean_tiny_areas(&mut m), 0);
            assert_eq!(ids(&m), [1, 2]);
        }
    }

    #[test]
    fn the_largest_group_stays_even_if_it_is_tiny() {
        let mut m = mesh(vec![area(1, 25.0), area(2, 50.0)], &[], Vec::new());
        assert_eq!(clean_tiny_areas(&mut m), 1);
        assert_eq!(ids(&m), [2]);
        // Of equal ones, the one with the lowest id.
        let areas = vec![area(7, 25.0), area(4, 25.0), area(5, 25.0)];
        let mut m = mesh(areas, &[], Vec::new());
        assert_eq!(clean_tiny_areas(&mut m), 2);
        assert_eq!(ids(&m), [4]);
    }

    #[test]
    fn a_ladder_joins_all_of_its_ends() {
        let areas = || (1..=6).map(|id| area(id, if id == 1 { 500.0 } else { 25.0 }));
        let mut all_ends = ladder(1, 6, 2);
        all_ends.top_left = 3;
        all_ends.top_right = 4;
        all_ends.top_behind = 5;
        let mut m = mesh(areas().collect(), &[(1, 4)], vec![all_ends]);
        let before = m.clone();
        assert_eq!(clean_tiny_areas(&mut m), 0);
        assert_eq!(m, before);
    }

    #[test]
    fn ladders_of_removed_areas_go_with_every_mention_of_them() {
        // Ladder 1 leads from 1 to 2, ladder 2 only joins the islands 3 and 4,
        // and ladder 3 never led anywhere.
        let ladders = vec![ladder(1, 1, 2), ladder(2, 3, 4), ladder(3, 0, 0)];
        let areas = (1..=4).map(|id| area(id, if id == 1 { 500.0 } else { 25.0 }));
        let mut m = mesh(areas.collect(), &[], ladders.clone());
        // Although the ladder does not know of area 1.
        m.areas[0].ladders_up = vec![2, 1];
        m.areas[1].ladders_down = vec![1, 2];
        m.areas[2].ladders_up = vec![2];
        m.areas[3].ladders_down = vec![2];
        assert_eq!(clean_tiny_areas(&mut m), 2);
        assert_eq!(ids(&m), [1, 2]);
        assert_eq!(m.ladders, [ladders[0].clone(), ladders[2].clone()]);
        assert_eq!(m.areas[0].ladders_up, [1]);
        assert_eq!(m.areas[1].ladders_down, [1]);
        m.validate().unwrap();
    }

    #[test]
    fn a_hundred_thousand_areas_take_no_time() {
        const COUNT: u32 = 100_000;
        // A chain, linked in an order that is hard on careless searches.
        let areas = (1..=COUNT).map(|id| area(id, 25.0)).collect();
        let mut m = mesh(areas, &[], Vec::new());
        for from in 2..=COUNT {
            m.areas[from as usize - 1].connections[0].push(from - 1);
        }
        let start = Instant::now();
        assert_eq!(clean_tiny_areas(&mut m), 0);
        // None linked: all go but the first.
        for area in &mut m.areas {
            area.connections = Default::default();
        }
        assert_eq!(clean_tiny_areas(&mut m), COUNT as usize - 1);
        assert_eq!(ids(&m), [1]);
        assert!(start.elapsed() < Duration::from_secs(10));
    }
}
