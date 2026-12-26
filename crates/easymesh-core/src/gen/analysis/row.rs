//! What one area sees of all others.

/// The position of an area in the mesh, and its flags.
pub(super) type Entry = (u32, u8);

/// The flags of every area that one area has in its list, two bits each. Only
/// blocks of 32 areas with flags in them are kept, so this takes little memory
/// whether an area sees a few others or all of them.
#[derive(Clone, Default)]
pub(super) struct Row {
    /// Ascending.
    blocks: Vec<u32>,
    bits: Vec<u64>,
}

const AREAS_PER_BLOCK: u32 = 32;
/// What each pair of bits can hold.
const ALL_FLAGS: u8 = 0b11;
/// The lower bit of each pair.
const LOW_BITS: u64 = 0x5555_5555_5555_5555;

impl Row {
    /// How many areas have flags.
    pub fn len(&self) -> usize {
        self.bits
            .iter()
            .map(|&b| marks(b).count_ones() as usize)
            .sum()
    }

    /// How much memory the flags take.
    pub fn size(&self) -> usize {
        self.blocks.len() * Self::BLOCK_SIZE
    }

    /// One with these flags for the areas from 0 on.
    #[cfg(test)]
    pub fn from_flags(flags: impl IntoIterator<Item = u8>) -> Row {
        let mut row = Row::default();
        for (area, flags) in flags.into_iter().enumerate().filter(|(_, f)| *f != 0) {
            row.push(area as u32, flags);
        }
        row
    }

    /// How many bytes one block takes.
    pub const BLOCK_SIZE: usize = size_of::<u32>() + size_of::<u64>();

    /// Areas have to be added in ascending order.
    pub fn push(&mut self, area: u32, flags: u8) {
        let block = area / AREAS_PER_BLOCK;
        if self.blocks.last() != Some(&block) {
            self.blocks.push(block);
            self.bits.push(0);
        }
        if let Some(bits) = self.bits.last_mut() {
            *bits |= u64::from(flags) << (area % AREAS_PER_BLOCK * 2);
        }
    }

    /// The blocks that this or `other` has: the number of each, and the bits in
    /// both.
    fn zip<'a>(&'a self, other: &'a Row) -> impl Iterator<Item = (u32, u64, u64)> + 'a {
        let (mut mine, mut theirs) = (0, 0);
        std::iter::from_fn(move || {
            let heads = (self.blocks.get(mine), other.blocks.get(theirs));
            let block = match heads {
                (Some(&a), Some(&b)) => a.min(b),
                (Some(&only), None) | (None, Some(&only)) => only,
                (None, None) => return None,
            };
            let take = |row: &Row, at: &mut usize| {
                if row.blocks.get(*at) != Some(&block) {
                    return 0;
                }
                *at += 1;
                row.bits[*at - 1]
            };
            let a = take(self, &mut mine);
            Some((block, a, take(other, &mut theirs)))
        })
    }

    /// How many areas have other flags in `other`, or `None` if that is not below
    /// `limit`.
    pub fn count_differences(&self, other: &Row, limit: usize) -> Option<usize> {
        let mut count = 0;
        for (_, a, b) in self.zip(other) {
            count += marks(a ^ b).count_ones() as usize;
            if count >= limit {
                return None;
            }
        }
        (count < limit).then_some(count)
    }

    /// The areas with flags, ascending.
    pub fn entries(&self) -> Vec<Entry> {
        let blocks = self.blocks.iter().zip(&self.bits);
        blocks
            .flat_map(|(&block, &bits)| entries_in(block, bits, marks(bits)))
            .collect()
    }

    /// The areas whose flags are not those in `other`, ascending: those with
    /// flags here, then those with flags only in `other`.
    pub fn differences(&self, other: &Row) -> (Vec<Entry>, Vec<Entry>) {
        let (mut changed, mut gone) = (Vec::new(), Vec::new());
        for (block, a, b) in self.zip(other) {
            let differs = marks(a ^ b);
            changed.extend(entries_in(block, a, differs & marks(a)));
            gone.extend(entries_in(block, a, differs & !marks(a)));
        }
        (changed, gone)
    }
}

/// The lower bit of each pair that is not zero.
fn marks(bits: u64) -> u64 {
    (bits | bits >> 1) & LOW_BITS
}

/// The areas of a block that are in `marked`, with their flags in `bits`.
fn entries_in(block: u32, bits: u64, mut marked: u64) -> impl Iterator<Item = Entry> {
    std::iter::from_fn(move || {
        let at = (marked != 0).then(|| marked.trailing_zeros())?;
        marked &= marked - 1;
        let flags = (bits >> at) as u8 & ALL_FLAGS;
        Some((block * AREAS_PER_BLOCK + at / 2, flags))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_keep_and_compare_flags() {
        let a = Row::from_flags((0..200).map(|i| (i % 4) as u8));
        let b = Row::from_flags((0..150).map(|i| if i == 77 { 3 } else { (i % 4) as u8 }));
        assert_eq!(a.entries().len(), 150);
        assert_eq!(a.entries()[..4], [(1, 1), (2, 2), (3, 3), (5, 1)]);
        let (changed, gone) = b.differences(&a);
        assert_eq!(changed, [(77, 3)]);
        let expected = (150..200).filter(|i| i % 4 != 0).map(|i| (i, 0));
        assert_eq!(gone, expected.collect::<Vec<_>>());
        let count = 1 + gone.len();
        assert_eq!(a.count_differences(&b, count + 1), Some(count));
        assert_eq!(a.count_differences(&b, count), None);
    }
}
