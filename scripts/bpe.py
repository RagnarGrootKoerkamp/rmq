"""Bits-per-element cost of RMQ structures.

Usage: python scripts/bpe.py value_bits n block_size   (numbers like 1e7 are accepted)
"""
import math
import sys


def bits(x):
    """Bits needed to store values in [0, x)."""
    return max(1, math.ceil(math.log2(x)))


def packed_value_sparse_table(v, n, b):
    """Sparse table over the n/b block minima, each entry bit-packing (value, index into A)."""
    m = math.ceil(n / b)
    levels = int(math.log2(m)) + 1
    entry_bits = v + bits(n)
    return levels * m * entry_bits / n


def value_sparse_table(v, n, b):
    """Sparse table over the n/b block minima, each entry a u64: value in the high 32 bits, slot in the low 32."""
    m = math.ceil(n / b)
    if v > 32:
        raise ValueError(f"ValueSparseTable stores values in 32 bits, got {v}")
    if m > 1 << 32:
        raise ValueError(f"ValueSparseTable stores slots in 32 bits, got {m} slots")
    levels = int(math.log2(m)) + 1
    return levels * m * 64 / n


def owning_offset_sparse_table(v, n, b):
    """Offset sparse table over a copy of the n/b block minima, plus each minimum's packed position in A.

    Per block: v-bit value + bits(n)-bit position + one k-bit offset for each level k in 1..k_max.
    """
    m = math.ceil(n / b)
    k_max = int(math.log2(m))
    offset_bits = sum(range(1, k_max + 1))
    return m * (v + bits(n) + offset_bits) / n


def owning_offset_alt(v, n, b):
    """Like OwningOffsetSparseTable, but without the value copy, and each minimum's position
    stored as a bits(b)-bit offset inside its block instead of a bits(n)-bit position in A.
    """
    m = math.ceil(n / b)
    k_max = int(math.log2(m))
    offset_bits = sum(range(1, k_max + 1))
    return m * (bits(b) + offset_bits) / n


def block_minima_u32(v, n, b):
    """Array of the n/b block minima: each block's minimum value and its position in A,
    stored unpacked in 32 bits each.
    """
    if v > 32:
        raise ValueError(f"values are stored in 32 bits, got {v}")
    if n > 1 << 32:
        raise ValueError(f"positions are stored in 32 bits, got n={n}")
    m = math.ceil(n / b)
    return m * (32 + 32) / n


STRUCTURES = {
    "OwningOffsetSparseTable": owning_offset_sparse_table,
    "OwningOffsetAlt": owning_offset_alt,
    "BlockMinimaU32": block_minima_u32,
    "ValueSparseTable": value_sparse_table,
    "PackedValueSparseTable": packed_value_sparse_table,
}


if __name__ == "__main__":
    if len(sys.argv) != 4:
        sys.exit("usage: python scripts/bpe.py value_bits n block_size")
    v, n, b = (int(float(a)) for a in sys.argv[1:])
    print(f"value_bits={v} n={n} block_size={b}")
    for name, f in STRUCTURES.items():
        try:
            print(f"{name:<24}{f(v, n, b):.3f}")
        except ValueError as e:
            print(f"{name:<24}error: {e}")
