//! A static tree of boxes that finds what a trace may touch.

use std::ops::Range;

use glam::Vec3;

use super::disp::OVERLAP_SLOP;
use super::DIST_EPSILON;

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
    /// See `Index::new`.
    tight: bool,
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
    /// Whether every box below is.
    tight: bool,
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

/// The way a box takes from `start` to `end`, prepared for asking whether it
/// comes near other boxes on the way.
///
/// # Why leaving out what it does not come near changes no trace
///
/// A trace tries its candidates in ascending order, and one that is neither hit
/// nor makes the trace start solid leaves no mark on it. So a candidate may be
/// left out if its exact test would find nothing. A sweep of `trace_hull` finds
/// something in a solid only in one of two ways:
///
/// - It hits at a fraction `f` from 0 to 1. The exact tests take `f` from the
///   side, or separating direction, that the box gets past last, and drop the
///   hit if the box has left through another by then. So at `f` the box is on
///   the inner side of all of them, except that they count it as inside from
///   `DIST_EPSILON` away, and for triangles until `OVERLAP_SLOP` after it left.
/// - It starts inside. Then the same holds at `f` = 0, without the exceptions.
///
/// If the six directions of the axes are among those tested, this says that the
/// moving box, at `f`, is no further than that from the box around the solid.
/// They always are for triangles, and for brushes the index is told, as `tight`.
/// `touches` asks whether there is any such `f`. It finds the part of the way
/// during which the boxes overlap along each axis, makes that longer at both
/// ends by at least the allowance above, and looks for a moment that all three
/// share. Rounding is allowed for too: with numbers up to `m`, each of the few
/// steps that lead to a distance is off by at most `m` / 2^24, in the exact
/// tests as in this one, and `ROUNDING` is 64 times that. An error in `f` itself
/// does not matter, as the reasoning holds for the `f` that was computed.
///
/// Whatever this does not cover is searched for with the box around the whole
/// way alone: solids that are not tight, because the planes of a slanted brush
/// without such sides can stop a box that is far from it, and sweeps for which
/// there is no `Sweep`. Those are the ones that go nowhere, as when a place is
/// tested for room, and the ones with a number that is huge, infinite or NaN.
pub(super) struct Sweep {
    /// Where the box's upper and lower corners start.
    upper: Vec3,
    lower: Vec3,
    /// One over the way along each axis; 0 if it hardly moves along it.
    inverse: Vec3,
    /// How much longer the overlap is taken to be at either end, as a fraction
    /// of the way. Infinite if it hardly moves along the axis: then the box
    /// around the way says all there is to say.
    slack: Vec3,
}

/// For numbers whose sizes add up to 1, how far off a distance may be.
const ROUNDING: f32 = 1.0 / (1 << 18) as f32;

/// The sizes of the numbers that make up a sweep may add up to this much. It is
/// far more than a map can have, and keeps the allowance for rounding small.
const MAX_SIZE: f32 = (1 << 20) as f32;

/// Unless a sweep goes this far along two axes, the box around it is hardly
/// larger than what it passes through. This only decides which way of searching
/// is faster.
const MIN_DIAGONAL: f32 = 32.0;

impl Sweep {
    /// `None` if the box around the whole way has to do, or does as well.
    pub fn new(start: Vec3, end: Vec3, mins: Vec3, maxs: Vec3) -> Option<Sweep> {
        let delta = end - start;
        let distance = delta.abs();
        let long = distance.cmpge(Vec3::splat(MIN_DIAGONAL));
        if long.bitmask().count_ones() < 2 {
            return None;
        }
        // The sum is NaN if any of them is, unlike a maximum.
        let size: f32 = [start, end, mins, maxs]
            .iter()
            .map(|v| v.abs().element_sum())
            .sum();
        if size.is_nan() || size > MAX_SIZE {
            return None;
        }
        // One DIST_EPSILON is what the exact tests allow, the other is to spare.
        let margin = 2.0 * DIST_EPSILON + size * ROUNDING;
        let moves = distance.cmpgt(Vec3::splat(margin));
        let inverse = Vec3::select(moves, delta.recip(), Vec3::ZERO);
        let slack = inverse.abs() * margin + OVERLAP_SLOP;
        Some(Sweep {
            upper: start + maxs,
            lower: start + mins,
            inverse,
            slack: Vec3::select(moves, slack, Vec3::INFINITY),
        })
    }

    /// Whether the moving box may come near the box `mins..maxs`, given that the
    /// box around its whole way does.
    fn touches(&self, mins: Vec3, maxs: Vec3) -> bool {
        let a = (mins - self.upper) * self.inverse;
        let b = (maxs - self.lower) * self.inverse;
        let enter = (a.min(b) - self.slack).max_element().max(0.0);
        let leave = (a.max(b) + self.slack).min_element().min(1.0);
        enter <= leave
    }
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
    ///
    /// `is_tight` tells of an id whether what is in the box is only ever hit
    /// where the moving box touches it; see `Sweep`.
    pub fn new(boxes: &[(Vec3, Vec3)], is_tight: impl Fn(u32) -> bool) -> Index {
        let items = boxes
            .iter()
            .enumerate()
            .map(|(id, &(mins, maxs))| Item {
                mins,
                maxs,
                id: id as u32,
                tight: is_tight(id as u32),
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

    /// The wanted boxes that touch the box `mins..maxs`. They are sorted, so
    /// the shape of the tree does not show.
    pub fn candidates(&self, mins: Vec3, maxs: Vec3, wanted: impl Fn(u32) -> bool) -> Candidates {
        self.search(mins, maxs, |_, _| true, wanted)
    }

    /// Those of `candidates` that a moving box can touch on its way. `mins..maxs`
    /// is the box around the whole way.
    pub fn candidates_along(
        &self,
        sweep: &Sweep,
        mins: Vec3,
        maxs: Vec3,
        wanted: impl Fn(u32) -> bool,
    ) -> Candidates {
        self.search(mins, maxs, |a, b| sweep.touches(a, b), wanted)
    }

    /// Whether `test` is true for any of `candidates`, or of `candidates_along` if
    /// there is a `sweep`. They come in no particular order, up to the first for
    /// which it is.
    pub fn any(
        &self,
        sweep: Option<&Sweep>,
        mins: Vec3,
        maxs: Vec3,
        test: impl FnMut(u32) -> bool,
    ) -> bool {
        match sweep {
            Some(sweep) => self.visit(mins, maxs, |a, b| sweep.touches(a, b), test),
            None => self.visit(mins, maxs, |_, _| true, test),
        }
    }

    /// Those that `visit` finds and that are wanted, sorted.
    fn search(
        &self,
        mins: Vec3,
        maxs: Vec3,
        near: impl Fn(Vec3, Vec3) -> bool,
        wanted: impl Fn(u32) -> bool,
    ) -> Candidates {
        let mut found = Candidates::default();
        self.visit(mins, maxs, near, |id| {
            if wanted(id) {
                found.push(id);
            }
            false
        });
        found.sort();
        found
    }

    /// Calls `found` for the boxes that touch `mins..maxs` and, if they are tight,
    /// that `near` agrees to, until it returns true. Returns whether it did.
    /// `near` has to agree to every box around one that it agrees to.
    fn visit(
        &self,
        mins: Vec3,
        maxs: Vec3,
        near: impl Fn(Vec3, Vec3) -> bool,
        mut found: impl FnMut(u32) -> bool,
    ) -> bool {
        // Second children still to visit, at most one per level.
        let mut pending = [0; MAX_DEPTH];
        let mut pending_count = 0;
        let mut at = 0;
        while let Some(node) = self.nodes.get(at) {
            if overlap(node.mins, node.maxs, mins, maxs)
                && (!node.tight || near(node.mins, node.maxs))
            {
                match &node.children {
                    &Children::Split(second) => {
                        pending[pending_count] = second as usize;
                        pending_count += 1;
                        at += 1;
                        continue;
                    }
                    Children::Leaf(range) => {
                        for item in &self.items[range.start as usize..range.end as usize] {
                            if item.overlaps(mins, maxs)
                                && (!item.tight || near(item.mins, item.maxs))
                                && found(item.id)
                            {
                                return true;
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
        false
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
        let tight = items.iter().all(|i| i.tight);
        let node = self.nodes.len();
        if items.len() <= LEAF_SIZE {
            items.sort_unstable_by_key(|i| i.id);
            self.nodes.push(Node {
                mins,
                maxs,
                tight,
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
            tight,
            children: Children::Split(0),
        });
        let middle = range.start + half;
        self.build(range.start..middle);
        self.nodes[node].children = Children::Split(self.nodes.len() as u32);
        self.build(middle..range.end);
    }
}

impl Default for Candidates {
    fn default() -> Self {
        Candidates {
            inline: [0; INLINE_CANDIDATES],
            len: 0,
            spilled: Vec::new(),
        }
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

    pub fn push(&mut self, id: u32) {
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
        let index = Index::new(&boxes, |_| true);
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
        let index = Index::new(&[(Vec3::ZERO, Vec3::ONE); 500], |_| true);
        let expected: Vec<u32> = (0..500).collect();
        assert_eq!(found(&index, Vec3::ZERO, Vec3::ONE), expected);
    }

    #[test]
    fn empty_index_finds_nothing() {
        let index = Index::new(&[], |_| true);
        assert!(found(&index, Vec3::MIN, Vec3::MAX).is_empty());
    }

    /// 50 by 50 unit boxes, 2 apart, in the plane z = 0.
    fn grid(is_tight: impl Fn(u32) -> bool) -> Index {
        let boxes: Vec<_> = (0..2500)
            .map(|i| vec3((i % 50 * 2) as f32, (i / 50 * 2) as f32, 0.0))
            .map(|at| (at, at + 1.0))
            .collect();
        Index::new(&boxes, is_tight)
    }

    fn along(index: &Index, start: Vec3, end: Vec3, maxs: Vec3) -> Vec<u32> {
        let sweep = Sweep::new(start, end, Vec3::ZERO, maxs).unwrap();
        let (low, high) = (start.min(end), start.max(end) + maxs);
        let found = index.candidates_along(&sweep, low, high, |_| true);
        found.as_slice().to_vec()
    }

    #[test]
    fn a_sweep_finds_only_the_boxes_on_its_way() {
        let index = grid(|_| true);
        let diagonal: Vec<u32> = (0..50).map(|i| i * 51).collect();
        for (from, to) in [(0.5, 98.5), (98.5, 0.5)] {
            let (start, end) = (vec3(from, from, 0.5), vec3(to, to, 0.5));
            assert_eq!(along(&index, start, end, Vec3::ZERO), diagonal);
            // Now it reaches the ones next to those too, on both sides.
            let wide = along(&index, start, end, vec3(1.5, 1.5, 0.0));
            assert!((148..=150).contains(&wide.len()), "{}", wide.len());
            assert!(diagonal.iter().all(|id| wide.contains(id)));
        }
    }

    #[test]
    fn boxes_that_are_not_tight_are_found_all_along_the_box_around_a_sweep() {
        // In the corner furthest from the line.
        let index = grid(|id| id != 49);
        let found = along(&index, Vec3::ZERO, vec3(99., 99., 0.), Vec3::ZERO);
        assert!(found.contains(&49));
        assert_eq!(found.len(), 51);
    }

    #[test]
    fn sweeps_that_are_short_or_not_numbers_have_no_way() {
        let far = vec3(500., 500., 500.);
        let new = |start, end, size| Sweep::new(start, end, Vec3::ZERO, size).is_some();
        assert!(new(Vec3::ZERO, far, Vec3::ONE));
        assert!(!new(far, far, Vec3::ONE));
        assert!(!new(Vec3::ZERO, far * Vec3::X, Vec3::ONE));
        for odd in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::MAX, 1e7] {
            for axis in Vec3::AXES {
                let odd = Vec3::select(axis.cmpeq(Vec3::ONE), Vec3::splat(odd), far);
                assert!(!new(odd, Vec3::ZERO, Vec3::ONE), "{odd}");
                assert!(!new(Vec3::ZERO, odd, Vec3::ONE), "{odd}");
                assert!(!new(Vec3::ZERO, far, odd), "{odd}");
            }
        }
    }
}
