# Fenwick tree

Texist provides `FenwickIndex<S>` for fixed-size additive weights and
`FenwickTree<C>` to own chunks that provide those weights. The index stores a
boxed array of partial summaries. Entries are one-based, while the prefix at
zero is empty.
[Implementation](../../texist/src/fenwick/mod.rs)

## Summary requirements

`FenwickSummary` requires component-wise addition and subtraction. Addition
must be commutative and associative where the result fits, and subtraction
must remove a known contribution without producing negative values. This
supports summaries such as byte length plus line-break count.

These requirements differ from an ordered SumTree summary: Fenwick weights
can be combined in any grouping and order, while SumTree summaries preserve
sequence order.

## Operations

For `n` entries, construction takes `O(n)` time and stores `n + 1` summary
cells. Prefix queries and point updates take `O(log n)` time. Weighted lookup
uses binary lifting over the index and finds the entry containing a requested
coordinate under an additive projection of the summary.

The number of entries is fixed after construction. `FenwickTree<C>` keeps its
chunks in sequence order and updates the index when a chunk's summary changes.
Use a SumTree when ordered summaries or a changing tree shape are required.
