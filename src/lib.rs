extern crate rand;

pub mod base;
pub mod bbst;
pub mod benchmarking;
pub mod cartesian_tree;
pub mod combined;
pub mod data;
pub mod flrmq;
pub mod naive;
pub mod pixie;
pub mod rmq_tree;
pub mod sparse_table;
pub mod sparse_table2;
pub mod sparse_table_blocks;
#[cfg(any(test, feature = "testing"))]
pub mod testing;

pub use bbst::{BbST2Family, BbSTFamily};
pub use combined::CombinedFamily;
pub use flrmq::FLRMQFamily;
pub use naive::NaiveRMQFamily;
pub use pixie::HybridBTreeFamily;
pub use rmq_tree::{FanoutRMQTreeFamily, PackedRMQTreeFamily, RMQTreeFamily};
pub use sparse_table::{
    CustomOffsetSparseTableFamily, FanoutValueSparseTableFamily, FastValueSparseTableFamily,
    IndexSparseTableFamily, OffsetSparseTableFamily, OwningOffsetSparseTableFamily,
    PackedIndexSparseTableFamily, PackedValueSparseTableFamily, PositionOffsetSparseTableFamily,
    ValueSparseTableFamily,
};
pub use sparse_table_blocks::{
    BitBlocksSparseTableFamily, StridedIndexAffixMasksSparseTableFamily,
    StridedIndexMinHeapSparseTableFamily, StridedIndexSparseTableFamily,
};
pub use sparse_table2::{SparseTable3Family, SparseTableCartesianBlocksFamily};
