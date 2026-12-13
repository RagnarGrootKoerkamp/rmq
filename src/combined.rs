use mem_dbg::{MemDbg, MemSize};
use sux::{
    bits::{BitFieldVec, BitFieldVecU},
    traits::{SliceByValue, SliceByValueMut, TryIntoUnaligned},
};

use crate::{
    base::{RMQ, TwoArgMin}, cartesian_tree::convert_to_minheap, data::RMQValue, sparse_table::{IndexST, OwningOffsetSparseTable, ValueSparseTable}, sparse_table_blocks::StridedIndexAffixMasksSparseTable,
};


const SB: usize = 32;
const SB2: usize = SB*SB;
// Queries longer than this use upper_st for their full B2 blocks
const UPPER_THRESHOLD: usize = 1 << 20;

#[derive(MemSize, MemDbg)]
pub struct Combined<'a, T, const B1: usize, const B2: usize> {
    data: &'a [T],
    upper_st: ValueSparseTable<'a, T>,
    lower_st: StridedIndexAffixMasksSparseTable<'a, T, B1>,
    super_block_ids: Vec<u64>,
    // One 2*SB-bit cartesian tree identifier per block
    block_ids0: Vec<u64>,
    block_ids1: Vec<u64>,
    // Offset of each block's leftmost minimum from the block start
    block_min_offsets: Vec<u8>,
}

impl<'a, T: RMQValue, const B1: usize, const B2: usize> RMQ<'a, T> for Combined<'a, T, B1, B2> {
    fn new(data: &'a [T]) -> Self
    where
        Self: Sized,
    {
        const { assert!(SB <= 32, "identifiers are u64 (2*SB bits), so SB must be <= 32") };
        // super_block_rmq covers queries within two adjacent super blocks. The shortest
        // query it cannot answer, from the last element of super block s to the first of
        // s + 2, has length SB2 + 2. lower_st answers without scanning only when l and r
        // are in different B1 blocks, which holds for every such query iff B1 < SB2 + 2.
        debug_assert!(
            B1 < SB2 + 2,
            "B1 = {B1} lets a query beyond super_block_rmq's reach fall in one lower_st block (needs B1 <= {})",
            SB2 + 1
        );
        // A query longer than UPPER_THRESHOLD spans at least one full B2 block
        debug_assert!(
            2 * B2 <= UPPER_THRESHOLD,
            "B2 = {B2} lets a query above the threshold have no full B2 block (needs B2 <= {})",
            UPPER_THRESHOLD / 2
        );

        let n = data.len();
        let leftmost_min = |range: std::ops::Range<usize>| {
            let mut idx = range.start;
            for j in range.start + 1..range.end {
                idx = data.argmin(idx, j);
            }
            idx
        };

        // Aligned blocks, plus each block's minimum for the super block trees
        let mut block_ids0 = Vec::with_capacity(n.div_ceil(SB));
        let mut block_mins = Vec::with_capacity(n.div_ceil(SB));
        let mut block_min_offsets = Vec::with_capacity(n.div_ceil(SB));
        for i in (0..n).step_by(SB) {
            let end = (i + SB).min(n);
            block_ids0.push(convert_to_minheap(&data[i..end], SB));
            let min = leftmost_min(i..end);
            block_mins.push(data[min]);
            block_min_offsets.push((min - i) as u8);
        }

        // Blocks shifted by SB/2: block k starts at k*SB - SB/2. Block 0 would start
        // before the array and is never queried, so it stays 0.
        let mut block_ids1 = vec![0u64; (n + SB / 2).div_ceil(SB)];
        for i in (SB - SB / 2..n).step_by(SB) {
            let end = (i + SB).min(n);
            block_ids1[(i + SB / 2) / SB] = convert_to_minheap(&data[i..end], SB);
        }

        // One tree over the (up to) SB block minima of each super block; a partial
        // last super block is padded with +inf by convert_to_minheap
        let super_block_ids: Vec<u64> = block_mins
            .chunks(SB)
            .map(|mins| convert_to_minheap(mins, SB))
            .collect();

        // Leftmost minimum position of each B2-sized block
        let upper_argmins: Vec<usize> = (0..n)
            .step_by(B2)
            .map(|i| leftmost_min(i..(i + B2).min(n)))
            .collect();

        Self {
            data,
            upper_st: ValueSparseTable::new(data, &upper_argmins),
            lower_st: StridedIndexAffixMasksSparseTable::new(data),
            super_block_ids,
            block_ids0,
            block_ids1,
            block_min_offsets,
        }
    }

    // Queries [l, r]
    fn rmq(&self, l: usize, r: usize) -> usize {
        if r - l + 1 <= UPPER_THRESHOLD {
            return self.lower_rmq(l, r);
        }

        // Overquery: include the partial edge blocks. If their minimum lies in [l, r]
        // it is the answer, as the covered range contains [l, r]
        let over = self.upper_st.rmq(l / B2, r / B2);
        if l <= over && over <= r {
            return over;
        }

        // Full B2 blocks lb..=rb from upper_st, the partial edges from the lower levels
        let lb = l / B2 + 1;
        let rb = r / B2 - 1;
        debug_assert!(lb <= rb);
        let left = self.lower_rmq(l, lb * B2 - 1);
        let middle = self.upper_st.rmq(lb, rb);
        let right = self.lower_rmq((rb + 1) * B2, r);
        self.data.argmin(left, self.data.argmin(middle, right))
    }
}

impl<'a, T: RMQValue, const B1: usize, const B2: usize> Combined<'a, T, B1, B2> {
    // Leftmost minimum of block[l..=r], with l and r relative to the block start
    #[inline]
    fn in_block(&self, block_ids: &Vec<u64>, block: usize, l: usize, r: usize) -> usize {
        let id = unsafe { block_ids.get_value_unchecked(block) } as u64;
        block * SB + crate::cartesian_tree::rmq_on_minheap(id, SB, l, r)
    }
    fn small_block_rmq(&self, lblock: usize, rblock: usize, l: usize, r: usize) -> usize {
        if lblock == rblock {
            self.in_block(&self.block_ids0, lblock, l - lblock * SB, r - lblock * SB)
        } else {
            debug_assert!((l + SB / 2) / SB == (r + SB / 2) / SB);
            self.in_block(
                &self.block_ids1,
                (l + SB / 2) / SB,
                (l + SB / 2) % SB,
                (r + SB / 2) % SB,
            ) - SB / 2
        }
    }

    // Leftmost minimum of [l, r] without upper_st
    #[inline]
    fn lower_rmq(&self, l: usize, r: usize) -> usize {
        let lblock = l / SB;
        let rblock = r / SB;
        if lblock == rblock || (l + SB / 2) / SB == (r + SB / 2) / SB {
            self.small_block_rmq(lblock, rblock, l, r)
        } else if r / SB2 - l / SB2 <= 1 {
            self.super_block_rmq(lblock, rblock, l, r)
        } else {
            // l and r are in different B1 blocks (debug_assert in new), so no scan
            self.lower_st.rmq(l, r)
        }
    }

    // Leftmost minimum of the full blocks bl..=br, which must lie in one super block
    #[inline]
    fn full_blocks_min(&self, bl: usize, br: usize) -> usize {
        let s = bl / SB;
        debug_assert!(bl <= br && br / SB == s);
        let id = unsafe { *self.super_block_ids.get_unchecked(s) };
        let block = s * SB + crate::cartesian_tree::rmq_on_minheap(id, SB, bl % SB, br % SB);
        // SAFETY: block is in bl..=br, all of which exist
        block * SB + unsafe { *self.block_min_offsets.get_unchecked(block) } as usize
    }

    // Leftmost minimum of [l, r] for lblock < rblock, with the blocks in the same
    // super block or in two adjacent ones
    fn super_block_rmq(&self, lblock: usize, rblock: usize, l: usize, r: usize) -> usize {
        // lblock and rblock are block indices, so a super block spans SB of them
        let s_lblock = lblock / SB;
        let s_rblock = rblock / SB;
        debug_assert!(lblock < rblock && s_rblock - s_lblock <= 1);

        let data = self.data;
        let mut best = self.in_block(&self.block_ids0, lblock, l % SB, SB - 1);

        if s_lblock == s_rblock {
            if lblock + 1 < rblock {
                best = data.argmin(best, self.full_blocks_min(lblock + 1, rblock - 1));
            }
        } else {
            // Rest of the left super block, then the start of the right one
            let boundary = s_rblock * SB;
            if lblock + 1 < boundary {
                best = data.argmin(best, self.full_blocks_min(lblock + 1, boundary - 1));
            }
            if boundary < rblock {
                best = data.argmin(best, self.full_blocks_min(boundary, rblock - 1));
            }
        }

        data.argmin(best, self.in_block(&self.block_ids0, rblock, 0, r % SB))
    }
}

crate::rmq_family! {
    pub CombinedFamily<const B1: usize, const B2: usize> => Combined where T: RMQValue
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::naive::NaiveRMQ;
    use rand::{RngExt, SeedableRng, rngs::Xoshiro256PlusPlus};

    type C = CombinedFamily<512, 4096>;
    crate::rmq_conformance!(conformance, C);

    // Long enough for queries above UPPER_THRESHOLD, with and without ties
    #[test]
    fn above_threshold() {
        let mut rng = Xoshiro256PlusPlus::seed_from_u64(7);
        let n = 3 * UPPER_THRESHOLD + 123;
        for distinct in [3, u32::MAX] {
            let data: Vec<u32> = (0..n).map(|_| rng.random_range(0..distinct)).collect();
            let naive = NaiveRMQ::new(&data);
            let rmq = Combined::<u32, 512, 4096>::new(&data);
            for _ in 0..200 {
                let len = rng.random_range(UPPER_THRESHOLD - 2..n);
                let l = rng.random_range(0..n - len + 1);
                let r = l + len - 1;
                assert_eq!(rmq.rmq(l, r), naive.rmq(l, r), "rmq({l}, {r})");
            }
        }
    }
}
