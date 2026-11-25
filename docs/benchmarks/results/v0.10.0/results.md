# Texist 0.10.0 benchmark results

The November 25, 2026 run covers all three benchmark suites. It includes 160
Criterion timing measurements and 124 heap profiles with setup and operation
phases. Editor-session workloads use a 60-row viewport. Standalone rope
workloads use Unicode scalar coordinates. [Methodology and reproduction](../../methodology.md)

Timing tables show Criterion point estimates. Use the accompanying intervals
when comparing close results. Setup is measured separately from replay.
The tables use the current benchmark label `texist_anchored_sumtree` for
the Anchored SumTree measurements collected before the label changed.
[Full timing results with confidence intervals](timing.csv) · [Full heap results](memory.csv)

## Combined editor sessions

Milliseconds per replay of text edits, anchor maintenance, and viewport preparation.

| Case | Rope BST | Anchored SumTree | editor-core 0.4.1 |
| --- | ---: | ---: | ---: |
| Coding small (801 lines, 400 anchors) | 1.124 | 1.358 | 5.175 |
| Structural medium (10k lines, 10k anchors) | 9.772 | 16.864 | 32.346 |
| Navigation large (100k lines, 100k anchors) | 2.644 | 3.534 | 31.174 |
| Coding medium, persistent reuse | 1.106 | 1.210 | 7.439 |
| Coding medium, no reuse | 5.345 | 8.229 | 55.279 |
| Coding medium, frame-local reuse | 2.946 | 3.820 | 21.446 |
| Frame/edit ratio 1 | 1.070 | 0.915 | 3.405 |
| Frame/edit ratio 2 | 0.964 | 0.799 | 3.012 |
| Frame/edit ratio 5 | 0.920 | 0.624 | 3.698 |
| Frame/edit ratio 10 | 0.735 | 0.623 | 2.920 |
| Frame/edit ratio 30 | 1.504 | 0.816 | 2.948 |
| Navigation, 100 anchors | 2.351 | 3.138 | 26.515 |
| Navigation, 1,000 anchors | 2.707 | 4.398 | 24.211 |
| Navigation, 10,000 anchors | 2.967 | 3.957 | 22.690 |

Rope BST had the lowest point estimate in nine cases. Anchored SumTree led
all five frame/edit ratio cases. Both Texist lanes had lower point estimates
than editor-core in all 14 replays.

## Anchor-only editor sessions

Milliseconds per replay of anchor maintenance and viewport preparation with supplied row starts.

| Case | Anchor BST | Chunked APL | editor-core 0.4.1 |
| --- | ---: | ---: | ---: |
| Coding small (801 lines, 400 anchors) | 0.304 | 0.256 | 0.365 |
| Structural medium (10k lines, 10k anchors) | 11.913 | 4.777 | 3.626 |
| Navigation large (100k lines, 100k anchors) | 0.396 | 0.308 | 5.396 |
| Coding medium, persistent reuse | 0.376 | 0.276 | 0.733 |
| Coding medium, no reuse | 1.731 | 1.211 | 1.314 |
| Coding medium, frame-local reuse | 0.719 | 0.436 | 0.811 |
| Frame/edit ratio 1 | 0.291 | 0.216 | 0.832 |
| Frame/edit ratio 2 | 0.339 | 0.246 | 0.662 |
| Frame/edit ratio 5 | 0.338 | 0.299 | 0.796 |
| Frame/edit ratio 10 | 0.382 | 0.294 | 0.773 |
| Frame/edit ratio 30 | 0.512 | 0.483 | 0.948 |
| Navigation, 100 anchors | 0.346 | 0.286 | 0.330 |
| Navigation, 1,000 anchors | 0.241 | 0.473 | 0.337 |
| Navigation, 10,000 anchors | 0.441 | 0.223 | 0.788 |

Chunked APL had the lowest point estimate in 12 cases. Editor-core led
structural medium, and Anchor BST led the 1,000-anchor navigation case.

## Standalone rope

Milliseconds per edit replay, 32 row windows, or 64 owned range reads.

| Workload | Rope BST | SumTree Rope | editor-core LineIndex | Ropey 1.6.1 |
| --- | ---: | ---: | ---: | ---: |
| Coding small · edit replay | 0.362 | 0.166 | 0.646 | 0.250 |
| Coding small · row starts | 0.112 | 0.133 | 1.887 | 0.731 |
| Coding small · range reads | 0.030 | 0.033 | 0.068 | 0.049 |
| Coding medium · edit replay | 0.624 | 0.329 | 0.477 | 0.489 |
| Structural medium · edit replay | 2.648 | 2.000 | 2.873 | 2.802 |
| Structural medium · row starts | 0.124 | 0.137 | 1.238 | 0.541 |
| Structural medium · range reads | 0.019 | 0.026 | 0.043 | 0.042 |
| Navigation large · edit replay | 0.234 | 0.183 | 0.160 | 0.152 |
| Navigation large · row starts | 0.084 | 0.096 | 1.276 | 0.538 |
| Navigation large · range reads | 0.033 | 0.027 | 0.049 | 0.043 |

SumTree Rope had the lowest point estimate in three edit replays, and Ropey
led navigation large. Rope BST led all three bulk row-start workloads and two
of the three range-read workloads.

## Session setup and feature resolution

Microseconds per setup or full uncached feature-resolution pass.

### Combined

| Workload | Rope BST | Anchored SumTree | editor-core 0.4.1 |
| --- | ---: | ---: | ---: |
| Coding small setup | 93.673 | 65.594 | 17.265 |
| Structural medium setup | 2328.600 | 1552.900 | 776.750 |
| Navigation large setup | 29193.000 | 25541.000 | 5946.400 |
| Navigation large feature resolution | 4.307 | 18.891 | 0.052 |

### Anchor only

| Workload | Anchor BST | Chunked APL | editor-core 0.4.1 |
| --- | ---: | ---: | ---: |
| Coding small setup | 25.982 | 21.823 | 1.082 |
| Structural medium setup | 1240.000 | 873.310 | 331.220 |
| Navigation large setup | 22303.000 | 8345.900 | 4135.800 |
| Navigation large feature resolution | 5.462 | 2.736 | 0.051 |

## BST boundary cursors

Microseconds for 256 queries, including cursor construction.

| Backend | Fixture | Local jitter | Monotone | Scattered |
| --- | --- | ---: | ---: | ---: |
| Anchor BST | Structural medium | 10.333 | 5.038 | 73.568 |
| Anchor BST | Navigation large | 59.595 | 12.114 | 141.670 |
| Rope BST | Structural medium | 28.859 | 10.900 | 234.060 |
| Rope BST | Navigation large | 48.962 | 14.803 | 120.540 |

## Heap memory

The navigation-large fixture contains 100,000 lines and retains 100,000
anchors in the session suites. The table shows requested heap on the
benchmark thread. Live and peak values are in MiB. The operation peak includes
state retained from setup. [All setup and operation measurements in bytes](memory.csv)

| Workload | Backend | Setup live | Operation live | Operation peak | Operation allocations (MiB) | Allocation calls |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Combined replay | Rope BST | 44.215 | 44.221 | 44.221 | 0.012 | 138 |
| Combined replay | Anchored SumTree | 11.266 | 11.577 | 11.581 | 0.532 | 478 |
| Combined replay | editor-core 0.4.1 | 5.078 | 5.113 | 5.113 | 0.034 | 37 |
| Anchor-only replay | Anchor BST | 13.842 | 13.843 | 13.843 | 0.000 | 2 |
| Anchor-only replay | Chunked APL | 7.243 | 7.244 | 7.244 | 0.000 | 2 |
| Anchor-only replay | editor-core 0.4.1 | 2.386 | 2.386 | 2.386 | 0.000 | 2 |
| Standalone edit replay | Rope BST | 2.904 | 3.418 | 3.418 | 0.639 | 380 |
| Standalone edit replay | SumTree Rope | 2.482 | 2.685 | 2.699 | 0.571 | 143 |
| Standalone edit replay | editor-core LineIndex | 2.692 | 2.727 | 2.727 | 0.034 | 35 |
| Standalone edit replay | Ropey 1.6.1 | 2.692 | 2.727 | 2.727 | 0.034 | 35 |

## Hardware counters

The November 25 Linux `perf stat` run covers 172 backend/workload
combinations, with a one-second Criterion measurement target and ten
samples per case. The CSV includes measured iteration counts and
per-iteration estimates for cycles, instructions, cache references,
cache misses, branches, and branch misses. [Full hardware counter results](perf.csv)

The table shows how many workloads each backend led on cache misses and
branch misses. Compare backends within the same workload. Each estimate
divides a whole-process counter total by Criterion's measured iteration
count, so it includes startup, warm-up, and any per-iteration setup.
The hardware-counter matrix covers five feature-resolution fixtures.
BST cursor workloads are in the timing tables. [Profiling methodology](../../methodology.md#per-iteration-counters-for-one-case)

| Operation group | Workloads | Fewest cache misses | Fewest branch misses |
| --- | ---: | --- | --- |
| Standalone edit replay | 4 | SumTree Rope (3), editor-core LineIndex (1) | SumTree Rope (3), editor-core LineIndex (1) |
| Standalone row starts | 3 | SumTree Rope (2), Rope BST (1) | SumTree Rope (2), Rope BST (1) |
| Standalone range reads | 3 | Rope BST (3) | Rope BST (3) |
| Combined-session replay | 14 | Anchored SumTree (8), editor-core (5), Rope BST (1) | Anchored SumTree (9), Rope BST (5) |
| Combined-session setup | 3 | editor-core (3) | editor-core (3) |
| Combined feature resolution | 5 | editor-core (5) | editor-core (5) |
| Anchor-only replay | 14 | editor-core (6), Anchor BST (5), Chunked APL (3) | Anchor BST (7), editor-core (4), Chunked APL (3) |
| Anchor-only setup | 3 | editor-core (3) | editor-core (3) |
| Anchor-only feature resolution | 5 | editor-core (5) | editor-core (5) |
