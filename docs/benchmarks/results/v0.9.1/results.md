# Texist 0.9.1 benchmark results

The timing and heap results below are from the November 24, 2026 benchmark run
using the 0.9.1 release-candidate code. The SumTree benchmark lanes use the
line-aware models. Anchored SumTree uses its current display name in this
report. Timing tables show Criterion point
estimates in milliseconds. Each editor-session replay has 14 cases; the
standalone-rope suite has four edit cases and six query workloads. Replay
timings exclude construction, which is measured separately. The hardware
counter summary uses the supplied per-iteration report, restricted to the
current benchmark matrix. All comparisons use matching workloads, not
Criterion historical change percentages. Point-estimate rankings use unrounded values and may include results with
overlapping confidence intervals. See
[benchmark workloads and reproduction](../../methodology.md).

### Rope editor sessions

The replay includes edits, anchor maintenance, selections, fold and diagnostic
resolution, and viewport reads. The session uses persistent reuse unless its
case name specifies otherwise. Both combined Texist models are included.

| Case | Rope BST | Anchored SumTree | editor-core 0.4.1 |
| --- | ---: | ---: | ---: |
| Coding small (801 lines, 400 anchors) | 1.524 | 0.908 | 8.624 |
| Structural medium (10k lines, 10k anchors) | 17.050 | 15.034 | 41.203 |
| Navigation large (100k lines, 100k anchors) | 4.123 | 2.407 | 36.549 |
| Coding medium, persistent reuse | 0.948 | 0.959 | 4.317 |
| Coding medium, no reuse | 4.383 | 6.149 | 40.609 |
| Coding medium, frame-local reuse | 1.781 | 3.864 | 14.143 |
| Frame/edit ratio 1 | 0.721 | 0.826 | 2.730 |
| Frame/edit ratio 2 | 0.761 | 0.647 | 2.906 |
| Frame/edit ratio 5 | 0.822 | 0.685 | 2.766 |
| Frame/edit ratio 10 | 2.151 | 0.633 | 7.676 |
| Frame/edit ratio 30 | 0.839 | 0.738 | 2.843 |
| Navigation, 100 anchors | 1.822 | 3.792 | 16.899 |
| Navigation, 1,000 anchors | 1.868 | 2.250 | 22.782 |
| Navigation, 10,000 anchors | 1.863 | 3.466 | 17.324 |

Rope BST had the lower Texist point estimate in 7 cases; Anchored SumTree
was lower in 7. Both Texist backends had lower point estimates than
editor-core in all 14 replay cases. In the 100,000-anchor navigation case, Anchored SumTree was
about 15.2× faster than editor-core and 1.7× faster than Rope BST.

### Anchor-only sessions

The anchor suite measures anchor maintenance without text storage or line
indexing. Each backend receives the same row starts.

| Case | Anchor BST | Chunked APL | editor-core 0.4.1 |
| --- | ---: | ---: | ---: |
| Coding small (801 lines, 400 anchors) | 0.304 | 0.339 | 0.373 |
| Structural medium (10k lines, 10k anchors) | 6.785 | 5.333 | 4.541 |
| Navigation large (100k lines, 100k anchors) | 0.379 | 0.346 | 13.504 |
| Coding medium, persistent reuse | 0.256 | 0.178 | 0.573 |
| Coding medium, no reuse | 1.140 | 0.975 | 1.054 |
| Coding medium, frame-local reuse | 0.589 | 0.330 | 0.718 |
| Frame/edit ratio 1 | 0.239 | 0.261 | 0.637 |
| Frame/edit ratio 2 | 0.353 | 0.276 | 0.891 |
| Frame/edit ratio 5 | 0.396 | 0.301 | 0.828 |
| Frame/edit ratio 10 | 0.438 | 0.335 | 0.809 |
| Frame/edit ratio 30 | 0.597 | 0.521 | 1.046 |
| Navigation, 100 anchors | 0.362 | 0.383 | 0.354 |
| Navigation, 1,000 anchors | 0.401 | 0.395 | 0.395 |
| Navigation, 10,000 anchors | 0.390 | 0.464 | 0.983 |

Chunked APL had the lowest point estimate in 8 cases, Anchor BST in 3, and
editor-core in 3. On the 100,000-anchor navigation case, Chunked APL was about
39× faster than editor-core. Editor-core led structural medium and the two
lowest-density navigation cases.

### BST boundary cursor

These measurements time 256 nearest-boundary queries using one cursor, with
cursor construction included. Nearby and monotone queries reuse the current
bracket; scattered queries can fall back to a tree search after a bounded cut
traversal. The benchmark has no cursorless comparison, so these numbers characterize the cursor workloads
rather than a speedup over fresh lookups.

| Model and fixture | Local jitter | Monotone | Scattered |
| --- | ---: | ---: | ---: |
| Anchor BST, structural medium | 15.709 µs | 5.890 µs | 66.164 µs |
| Anchor BST, navigation large | 39.541 µs | 11.335 µs | 98.158 µs |
| Rope BST, structural medium | 44.216 µs | 18.953 µs | 159.190 µs |
| Rope BST, navigation large | 48.674 µs | 11.759 µs | 98.503 µs |

### Standalone rope

This suite measures text storage without application anchors. Edit timings
exclude construction. Edit rows replay the shared session's text edits only;
row-start rows issue 32 windows of 60 rows, and range-read rows issue 64 owned
range reads. The Ropey edit adapter also collects and returns removed text,
matching the Texist edit API.

| Workload | Rope BST | SumTree Rope | editor-core LineIndex | Ropey 1.6.1 |
| --- | ---: | ---: | ---: | ---: |
| Coding small — edit replay | 0.349 | 0.157 | 0.301 | 0.215 |
| Coding small — row starts | 0.061 | 0.083 | 1.163 | 0.398 |
| Coding small — range reads | 0.020 | 0.016 | 0.043 | 0.048 |
| Coding medium — edit replay | 0.334 | 0.224 | 0.365 | 0.232 |
| Structural medium — edit replay | 3.432 | 1.906 | 4.207 | 2.224 |
| Structural medium — row starts | 0.066 | 0.229 | 0.962 | 0.849 |
| Structural medium — range reads | 0.019 | 0.023 | 0.050 | 0.061 |
| Navigation large — edit replay | 0.196 | 0.111 | 0.106 | 0.109 |
| Navigation large — row starts | 0.070 | 0.086 | 1.663 | 0.842 |
| Navigation large — range reads | 0.027 | 0.036 | 0.054 | 0.036 |

With removed-text collection included for every backend, SumTree Rope had the
lowest edit point estimate in three cases; editor-core LineIndex led the large
document edit replay. SumTree Rope was lower than Ropey in nine of ten
workloads. Rope BST led all three row-start workloads and two of three
range-read workloads; SumTree Rope led the remaining range-read workload.
The row-start comparison measures the benchmarked bulk APIs, not isolated
row lookups.

### Heap memory

These selected profiles report requested heap memory on the benchmark thread
in MiB. Setup and operation are measured separately; operation peak is the
peak observed during the operation phase. Operation allocations include the
full new size on reallocations.

| Workload | Backend | Setup live | Operation live | Operation peak | Operation allocations | Allocation calls |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Rope navigation, 100k anchors | Rope BST | 44.21 | 44.22 | 44.22 | 0.012 | 138 |
| Rope navigation, 100k anchors | Anchored SumTree | 11.27 | 11.58 | 11.58 | 0.532 | 478 |
| Rope navigation, 100k anchors | editor-core | 5.08 | 5.11 | 5.11 | 0.034 | 37 |
| Anchor navigation, 100k anchors | Anchor BST | 13.84 | 13.84 | 13.84 | <0.001 | 2 |
| Anchor navigation, 100k anchors | Chunked APL | 7.24 | 7.24 | 7.24 | <0.001 | 2 |
| Anchor navigation, 100k anchors | editor-core | 2.39 | 2.39 | 2.39 | <0.001 | 2 |
| Standalone rope, navigation large | Rope BST | 2.90 | 3.42 | 3.42 | 0.639 | 380 |
| Standalone rope, navigation large | SumTree Rope | 2.48 | 2.68 | 2.70 | 0.571 | 143 |
| Standalone rope, navigation large | editor-core LineIndex | 2.69 | 2.73 | 2.73 | 0.034 | 35 |
| Standalone rope, navigation large | Ropey | 2.69 | 2.73 | 2.73 | 0.034 | 35 |

In 100,000-anchor navigation, Anchored SumTree's operation peak was about
74% lower than Rope BST's. Editor-core used the least heap among combined
rope models. SumTree Rope retained less heap than the other standalone rope
implementations in this fixture.

### Hardware counters

The Linux `perf stat` matrix profiles each operation and applicable model.
The table counts how often each model had the fewest cache misses or branch
misses across the listed workloads.

| Operation group | Workloads | Fewest cache misses | Fewest branch misses |
| --- | ---: | --- | --- |
| Standalone edit replay | 4 | SumTree Rope (3), editor-core LineIndex (1) | SumTree Rope (4) |
| Standalone row starts | 3 | Rope BST (1), SumTree Rope (2) | Rope BST (2), SumTree Rope (1) |
| Standalone range reads | 3 | Rope BST (3) | Rope BST (3) |
| Combined-session replay | 14 | Rope BST (2), Anchored SumTree (8), editor-core (4) | Rope BST (4), Anchored SumTree (10) |
| Combined-session setup | 3 | editor-core (3) | editor-core (3) |
| Rope feature resolution | 5 | editor-core (5) | editor-core (5) |
| Anchor-session replay | 14 | Anchor BST (1), Chunked APL (6), editor-core (7) | Anchor BST (7), Chunked APL (2), editor-core (5) |
| Anchor-session setup | 3 | editor-core (3) | editor-core (3) |
| Anchor feature resolution | 5 | editor-core (5) | editor-core (5) |

These are per-Criterion-iteration counts from the supplied whole-process
`perf stat` report. Of its 368 reports, 172 match the current matrix above;
legacy suite names and superseded standalone fixtures are excluded. Counts
include startup, warm-up, harness work, and setup; an iteration can also contain batches of edits or queries. Compare matching
workloads and interpret the counters with the timing measurements. See the
[benchmark guide](../../methodology.md) for commands and details.
