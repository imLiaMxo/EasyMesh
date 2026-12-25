//! A static tree of boxes that finds what a trace may touch.

use std::ops::Range;

use glam::Vec3;

/// The most boxes in a leaf.
const LEAF_SIZE: usize = 8;

/// Halving the boxes at every level keeps even four billion of them within
/// this depth.
const MAX_DEPTH: usize = 32;

/// How many candidates fit before a trace needs memory from the heap.
const INLINE_CANDIDATES: usize = 64;

#[derive(Clone, Copy, Debug)]
struct Item {
    mins: Vec3,
    maxs: Vec3,
    /// Position in the list the index was built from.
    id: u32,
}

impl Item {
    fn overlaps(&self, mins: Vec3, maxs: Vec3) -> bool {
        overlap(self.mins, self.maxs, mins, maxs)
    }
}

#[derive(Clone, Debug)]
struct Node {
    mins: Vec3,
    maxs: Vec3,
    children: Children,
}

#[derive(Clone, Debug)]
enum Children {
    /// Range of `Index::items`.
    Leaf(Range<u32>),
    /// The first child is the next node; this is the second.
    Split(u32),
}

/// A bounding volume tree. The root, if there is one, is node 0.
#[derive(Clone, Debug)]
pub(super) struct Index {
    nodes: Vec<Node>,
    items: Vec<Item>,
}

/// Ids in ascending order.
pub(super) struct Candidates {
    inline: [u32; INLINE_CANDIDATES],
    len: usize,
    /// Holds all of them once there are too many for `inline`.
    spilled: Vec<u32>,
}

impl Index {
    /// Indexes boxes given as minimum and maximum corner. A box's id is its
    /// position in `boxes`.
    pub fn new(boxes: &[(Vec3, Vec3)]) -> Index {
        let items = boxes
            .iter()
            .enumerate()
            .map(|(id, &(mins, maxs))| Item {
                mins,
                maxs,
                id: id as u32,
            })
            .collect();
        let mut index = Index {
            nodes: Vec::new(),
            items,
        };
        if !boxes.is_empty() {
            index.build(0..boxes.len());
        }
        index
    }

    /// The box around all boxes, or `None` if there are none.
    pub fn bounds(&self) -> Option<(Vec3, Vec3)> {
        self.nodes.first().map(|root| (root.mins, root.maxs))
    }

    /// The wanted boxes that touch the box `mins..maxs`. They are sorted, so
    /// the shape of the tree does not show.
    pub fn candidates(&self, mins: Vec3, maxs: Vec3, wanted: impl Fn(u32) -> bool) -> Candidates {
        let mut found = Candidates {
            inline: [0; INLINE_CANDIDATES],
            len: 0,
            spilled: Vec::new(),
        };
        // Second children still to visit, at most one per level.
        let mut pending = [0; MAX_DEPTH];
        let mut pending_count = 0;
        let mut at = 0;
        while let Some(node) = self.nodes.get(at) {
            if overlap(node.mins, node.maxs, mins, maxs) {
                match &node.children {
                    &Children::Split(second) => {
                        pending[pending_count] = second as usize;
                        pending_count += 1;
                        at += 1;
                        continue;
                    }
                    Children::Leaf(range) => {
                        for item in &self.items[range.start as usize..range.end as usize] {
                            if item.overlaps(mins, maxs) && wanted(item.id) {
                                found.push(item.id);
                            }
                        }
                    }
                }
            }
            if pending_count == 0 {
                break;
            }
            pending_count -= 1;
            at = pending[pending_count];
        }
        found.sort();
        found
    }

    /// Adds the node for a range of `items`, which must not be empty, and
    /// everything below it.
    fn build(&mut self, range: Range<usize>) {
        let items = &mut self.items[range.clone()];
        let (mins, maxs) = items
            .iter()
            .fold((items[0].mins, items[0].maxs), |(mins, maxs), i| {
                (mins.min(i.mins), maxs.max(i.maxs))
            });
        let node = self.nodes.len();
        if items.len() <= LEAF_SIZE {
            items.sort_unstable_by_key(|i| i.id);
            self.nodes.push(Node {
                mins,
                maxs,
                children: Children::Leaf(range.start as u32..range.end as u32),
            });
            return;
        }

        let size = maxs - mins;
        let axis = (0..3).fold(0, |a, b| if size[b] > size[a] { b } else { a });
        // Twice the middle, which sorts the same.
        let key = |i: &Item| i.mins[axis] + i.maxs[axis];
        let half = items.len() / 2;
        items.select_nth_unstable_by(half, |a, b| key(a).total_cmp(&key(b)).then(a.id.cmp(&b.id)));

        self.nodes.push(Node {
            mins,
            maxs,
            children: Children::Split(0),
        });
        let middle = range.start + half;
        self.build(range.start..middle);
        self.nodes[node].children = Children::Split(self.nodes.len() as u32);
        self.build(middle..range.end);
    }
}

impl Candidates {
    pub fn as_slice(&self) -> &[u32] {
        if self.spilled.is_empty() {
            &self.inline[..self.len]
        } else {
            &self.spilled
        }
    }

    fn push(&mut self, id: u32) {
        if let Some(slot) = self.inline.get_mut(self.len) {
            *slot = id;
            self.len += 1;
        } else {
            if self.spilled.is_empty() {
                self.spilled.extend(self.inline);
            }
            self.spilled.push(id);
        }
    }

    fn sort(&mut self) {
        if self.spilled.is_empty() {
            self.inline[..self.len].sort_unstable();
        } else {
            self.spilled.sort_unstable();
        }
    }
}

/// Whether two boxes share a point; touching is enough.
fn overlap(a_mins: Vec3, a_maxs: Vec3, b_mins: Vec3, b_maxs: Vec3) -> bool {
    a_mins.cmple(b_maxs).all() && a_maxs.cmpge(b_mins).all()
}

#[cfg(test)]
mod tests {
    use glam::vec3;

    use super::*;

    fn found(index: &Index, mins: Vec3, maxs: Vec3) -> Vec<u32> {
        index.candidates(mins, maxs, |_| true).as_slice().to_vec()
    }

    /// Unit boxes at whole x positions, handed over in a scrambled order.
    fn row(count: u32) -> (Vec<(Vec3, Vec3)>, Index) {
        let place = |i: u32| (i * 7919 % count) as f32;
        let boxes: Vec<_> = (0..count)
            .map(|i| (vec3(place(i), 0., 0.), vec3(place(i) + 1.0, 1., 1.)))
            .collect();
        let index = Index::new(&boxes);
        (boxes, index)
    }

    #[test]
    fn finds_exactly_the_overlapping_boxes_in_order() {
        for count in [1, 8, 9, 100, 1000] {
            let (boxes, index) = row(count);
            for (from, to) in [(0.0, 0.0), (3.5, 5.5), (40.0, 60.0), (-9.0, 2000.0)] {
                let (mins, maxs) = (vec3(from, 0., 0.), vec3(to, 1., 1.));
                let expected: Vec<u32> = (0..count)
                    .filter(|&i| boxes[i as usize].0.x <= to && boxes[i as usize].1.x >= from)
                    .collect();
                assert_eq!(found(&index, mins, maxs), expected);
            }
        }
    }

    #[test]
    fn unwanted_boxes_are_filtered_out() {
        let (_, index) = row(100);
        let all = index.candidates(Vec3::ZERO, Vec3::splat(100.), |i| i % 10 == 0);
        assert_eq!(all.as_slice(), [0, 10, 20, 30, 40, 50, 60, 70, 80, 90]);
    }

    #[test]
    fn identical_boxes_can_be_indexed() {
        let index = Index::new(&[(Vec3::ZERO, Vec3::ONE); 500]);
        let expected: Vec<u32> = (0..500).collect();
        assert_eq!(found(&index, Vec3::ZERO, Vec3::ONE), expected);
    }

    #[test]
    fn empty_index_finds_nothing() {
        let index = Index::new(&[]);
        assert!(found(&index, Vec3::MIN, Vec3::MAX).is_empty());
        assert_eq!(index.bounds(), None);
    }
}
