# Texist

Texist is a Rust library for tracking anchors and ranges through text edits.
Use the Boundary Subdivision Tree (BST) rope to store UTF-8 text and anchors
together, or keep your text in a separate buffer with a structural BST or
Chunked APL. `SumTreeRope` provides standalone text storage.
`LeafAplSumTreeRope` stores packed anchors in each text leaf, with a 2 KiB leaf cap.

- [Crate guide and usage example](texist/README.md)
- [Benchmark results](#benchmarks)
- [How to reproduce the benchmarks](texist/BENCHMARKS.md)
- [Boundary Subdivision Tree design](texist/docs/bst.md)
- [Changelog](texist/CHANGELOG.md)
- [Apache-2.0 license](LICENSE)

## Benchmarks

These are results from the November 20, 2026 run for Texist 0.6.0.
Timing tables show Criterion point estimates per workload in milliseconds.
Counts of fastest cases use those estimates. See the
[benchmark guide](texist/BENCHMARKS.md) for the workloads and reproduction commands.

### Rope editor sessions

Replay includes edits, anchor maintenance, selections, fold and diagnostic
resolution, and viewport reads. Construction is measured separately.
The sessions shown use persistent reuse and a 60-line viewport.

| Session | Lines | Anchors | Rope BST | Leaf APL rope | editor-core 0.4.1 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Small coding | 801 | 400 | 1.283 | 1.368 | 7.544 |
| Medium coding | 10,000 | 1,000 | 2.184 | 1.377 | 8.034 |
| Structural editing | 10,000 | 10,000 | 13.183 | 20.036 | 38.198 |
| Large navigation | 100,000 | 100,000 | 4.143 | 4.559 | 56.316 |
| Large navigation | 100,000 | 10,000 | 3.065 | 4.485 | 28.462 |
| Large navigation | 100,000 | 1,000 | 3.947 | 4.422 | 29.723 |
| Large navigation | 100,000 | 100 | 3.393 | 4.142 | 30.169 |

Across all 14 cases, Rope BST had the lowest point estimate in eight and
Leaf APL in six. Editor-core took 2.59–13.59× as long as Rope BST and
1.91–12.35× as long as Leaf APL.

### Anchor-only sessions

Each backend receives the same row starts. Replay measures anchor
maintenance without text storage or line indexing.

| Session | Anchors | Anchor BST | Chunked APL | editor-core 0.4.1 |
| --- | ---: | ---: | ---: | ---: |
| Small coding | 400 | 0.479 | 0.453 | 0.567 |
| Medium coding | 1,000 | 0.368 | 0.313 | 0.883 |
| Structural editing | 10,000 | 8.145 | 6.555 | 6.172 |
| Large navigation | 100,000 | 0.514 | 0.512 | 21.920 |
| Large navigation | 10,000 | 0.399 | 0.346 | 1.012 |
| Large navigation | 1,000 | 0.440 | 0.388 | 0.425 |
| Large navigation | 100 | 0.390 | 0.372 | 0.305 |

Chunked APL had the lowest point estimate in 12 of 14 cases. Editor-core had
the lowest in the other two. At 100,000 anchors, editor-core took 42.83× as
long as Chunked APL on the navigation trace.

### Standalone rope

The rope-only suite uses no application anchors. Edit timings exclude construction.

| Workload | Lines | Rope BST | SumTreeRope | editor-core 0.4.1 | Ropey 1.6.1 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Local edits | 10,000 | 0.202 | 0.103 | 0.129 | 0.121 |
| Distributed edits | 10,000 | 0.513 | 0.195 | 0.333 | 0.315 |
| Row starts | 10,000 | 0.147 | 0.155 | 1.427 | 0.885 |
| Range reads | 10,000 | 0.039 | 0.033 | 0.072 | 0.054 |
| Local edits | 100,000 | 0.254 | 0.143 | 0.139 | 0.137 |
| Distributed edits | 100,000 | 0.824 | 0.570 | 0.555 | 0.494 |
| Row starts | 100,000 | 0.141 | 0.156 | 1.530 | 0.660 |
| Range reads | 100,000 | 0.034 | 0.027 | 0.039 | 0.031 |

SumTreeRope led four of the eight workloads by point estimate. Rope BST
led both row-start workloads, and Ropey led both edit workloads on the
100,000-line document.

### Heap memory

These selected 100,000-line profiles report requested heap memory on the
benchmark thread in MiB. Operation peak includes memory retained from setup.
Operation allocations sum the bytes requested during replay or edits, including
the full new size on reallocations.

| Workload | Backend | Setup peak | Operation peak | Operation allocations | Allocation calls |
| --- | --- | ---: | ---: | ---: | ---: |
| Rope navigation, 100k anchors | Rope BST | 44.215 | 44.221 | 0.012 | 138 |
| Rope navigation, 100k anchors | Leaf APL rope | 19.741 | 11.581 | 0.532 | 478 |
| Rope navigation, 100k anchors | editor-core | 5.078 | 5.113 | 0.034 | 37 |
| Anchor navigation, 100k anchors | Anchor BST | 13.842 | 13.843 | <0.001 | 2 |
| Anchor navigation, 100k anchors | Chunked APL | 7.243 | 7.244 | <0.001 | 2 |
| Anchor navigation, 100k anchors | editor-core | 2.386 | 2.386 | <0.001 | 2 |
| Distributed rope edits | Rope BST | 10.837 | 6.916 | 1.478 | 1,096 |
| Distributed rope edits | SumTreeRope | 9.718 | 5.358 | 1.421 | 693 |
| Distributed rope edits | editor-core | 5.499 | 5.634 | 0.135 | 138 |
| Distributed rope edits | Ropey | 5.499 | 5.634 | 0.135 | 138 |

In the 100,000-anchor rope navigation case, Leaf APL used about 74% less
peak heap during replay than Rope BST. Editor-core used the least peak heap
of the three. Rope BST requested fewer new bytes during replay than either
of the other two backends.
