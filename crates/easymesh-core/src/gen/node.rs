//! The places the sampler has stood on.

use std::collections::HashMap;

use glam::Vec3;

use super::GENERATION_STEP_SIZE;
use crate::nav::NavAttr;

/// Rounds a coordinate to the sampling grid, halves away from zero.
///
/// While generating, the engine's grid is the sampling step whatever
/// `nav_snap_to_grid` says.
pub fn snap_to_grid(v: f32) -> f32 {
    let half = GENERATION_STEP_SIZE * 0.5;
    let away = if v < 0.0 { v - half } else { v + half };
    // Both the sum and the division drop their fractions.
    GENERATION_STEP_SIZE * (away as i32 / GENERATION_STEP_SIZE as i32) as f32
}

/// A node's place in its `NodeStore`; lower numbers were added earlier.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NodeId(pub u32);

/// One sampled position. The `to` and `obstacle_` arrays are indexed by
/// `Dir`; `crouch`, `blocked` and `ground_height_above` by `Corner`.
#[derive(Clone, Debug)]
pub struct Node {
    pub pos: Vec3,
    pub normal: Vec3,
    pub to: [Option<NodeId>; 4],
    pub obstacle_height: [f32; 4],
    pub obstacle_start: [f32; 4],
    pub obstacle_end: [f32; 4],
    /// A bit for each `Dir` that has been explored.
    pub visited: u8,
    /// The node this one was reached from.
    pub parent: Option<NodeId>,
    pub covered: bool,
    pub area: Option<u32>,
    pub attributes: NavAttr,
    pub crouch: [bool; 4],
    pub blocked: [bool; 4],
    pub ground_height_above: [f32; 4],
    pub on_displacement: bool,
}

/// Every node, in the order they were added.
#[derive(Clone, Debug, Default)]
pub struct NodeStore {
    nodes: Vec<Node>,
    /// The nodes at each XY, oldest first. Only ever looked up by key, never
    /// iterated, so the map's order cannot reach the output.
    at_xy: HashMap<(u32, u32), Vec<NodeId>>,
}

/// The engine matches X and Y exactly. Adding zero turns -0 into 0.
fn xy_key(pos: Vec3) -> (u32, u32) {
    ((pos.x + 0.0).to_bits(), (pos.y + 0.0).to_bits())
}

impl NodeStore {
    /// `pos` is expected to be on the sampling grid.
    pub fn add(
        &mut self,
        pos: Vec3,
        normal: Vec3,
        parent: Option<NodeId>,
        on_displacement: bool,
    ) -> NodeId {
        let id = NodeId(self.nodes.len() as u32);
        self.nodes.push(Node {
            pos,
            normal,
            to: [None; 4],
            obstacle_height: [0.0; 4],
            obstacle_start: [0.0; 4],
            obstacle_end: [0.0; 4],
            visited: 0,
            parent,
            covered: false,
            area: None,
            attributes: NavAttr::empty(),
            crouch: [false; 4],
            blocked: [false; 4],
            ground_height_above: [0.0; 4],
            on_displacement,
        });
        self.at_xy.entry(xy_key(pos)).or_default().push(id);
        id
    }

    /// The newest node at this X and Y that is close to this height.
    pub fn find(&self, pos: Vec3) -> Option<NodeId> {
        let tolerance = 0.45 * GENERATION_STEP_SIZE;
        self.at_xy
            .get(&xy_key(pos))?
            .iter()
            .rev()
            .copied()
            .find(|&id| (self.get(id).pos.z - pos.z).abs() < tolerance)
    }

    pub fn get(&self, id: NodeId) -> &Node {
        &self.nodes[id.0 as usize]
    }

    pub fn get_mut(&mut self, id: NodeId) -> &mut Node {
        &mut self.nodes[id.0 as usize]
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// The order the engine walks its node list in.
    pub fn iter_newest_first(&self) -> impl Iterator<Item = NodeId> {
        (0..self.nodes.len() as u32).rev().map(NodeId)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::{vec3, Vec3};

    fn add(s: &mut NodeStore, x: f32, y: f32, z: f32) -> NodeId {
        s.add(vec3(x, y, z), Vec3::Z, None, false)
    }

    #[test]
    fn find_matches_within_z_tolerance_only() {
        let mut s = NodeStore::default();
        let a = add(&mut s, 25., 50., 0.);
        assert_eq!(s.find(vec3(25., 50., 11.0)), Some(a));
        assert_eq!(s.find(vec3(25., 50., 11.3)), None);
        assert_eq!(s.find(vec3(50., 50., 0.)), None);
    }

    #[test]
    fn find_needs_exactly_the_same_xy() {
        let mut s = NodeStore::default();
        add(&mut s, 25., 50., 0.);
        assert_eq!(s.find(vec3(25.5, 50., 0.)), None);
        let origin = add(&mut s, 0., 0., 0.);
        assert_eq!(s.find(vec3(-0.0, -0.0, 0.)), Some(origin));
    }

    #[test]
    fn stacked_nodes_at_one_xy_are_both_found() {
        let mut s = NodeStore::default();
        let low = add(&mut s, 25., 50., 0.);
        let high = add(&mut s, 25., 50., 128.);
        assert_eq!(s.find(vec3(25., 50., 1.)), Some(low));
        assert_eq!(s.find(vec3(25., 50., 127.)), Some(high));
        assert_eq!(s.find(vec3(25., 50., 64.)), None);
    }

    #[test]
    fn the_newest_of_two_close_nodes_is_found() {
        let mut s = NodeStore::default();
        add(&mut s, 25., 50., 0.);
        let newer = add(&mut s, 25., 50., 15.);
        assert_eq!(s.find(vec3(25., 50., 8.)), Some(newer));
    }

    #[test]
    fn iteration_is_newest_first() {
        let mut s = NodeStore::default();
        assert!(s.is_empty());
        let a = add(&mut s, 0., 0., 0.);
        let b = add(&mut s, 25., 0., 0.);
        let c = add(&mut s, 50., 0., 0.);
        assert_eq!((a, b, c), (NodeId(0), NodeId(1), NodeId(2)));
        assert_eq!(s.len(), 3);
        assert_eq!(s.iter_newest_first().collect::<Vec<_>>(), [c, b, a]);
    }

    #[test]
    fn a_new_node_is_unvisited_and_unconnected() {
        let mut s = NodeStore::default();
        let a = add(&mut s, 0., 0., 0.);
        let b = s.add(vec3(25., 0., 0.), Vec3::Z, Some(a), true);
        let n = s.get(b);
        assert_eq!((n.pos, n.normal), (vec3(25., 0., 0.), Vec3::Z));
        assert_eq!((n.parent, n.on_displacement), (Some(a), true));
        assert_eq!((n.to, n.area, n.visited), ([None; 4], None, 0));
        assert!(!n.covered && n.attributes.is_empty());
        assert_eq!((n.crouch, n.blocked), ([false; 4], [false; 4]));
        assert_eq!(n.obstacle_height, [0.0; 4]);
        assert_eq!((n.obstacle_start, n.obstacle_end), ([0.0; 4], [0.0; 4]));
        assert_eq!(n.ground_height_above, [0.0; 4]);
        s.get_mut(b).visited = 1;
        assert_eq!(s.get(b).visited, 1);
    }

    #[test]
    fn snapping_rounds_to_the_nearest_step_away_from_zero_at_halves() {
        let snapped = [0.0, 12.4, 12.5, 30.0, -12.4, -12.5, -40.0].map(snap_to_grid);
        assert_eq!(snapped, [0.0, 0.0, 25.0, 25.0, 0.0, -25.0, -50.0]);
    }
}
