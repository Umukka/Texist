# Texist 0.12.0 benchmark results

The November 30, 2026 run contains 333 timing measurements, 522 heap
phase measurements, and 349 hardware counter cases across the anchor-only,
combined, and standalone rope suites.

[Timing intervals](timing.csv) · [Heap profiles](memory.csv) ·
[Hardware counters](perf.csv) ·
[Methodology and reproduction](../../methodology.md)

## Editor replay timing

Tables show Criterion point estimates in milliseconds per replay, excluding
setup. Check the intervals in the CSV before drawing conclusions from small
differences. The CSV also includes setup, feature resolution, and boundary
navigation timings.

### Anchor-only sessions

| Case | Anchor BST | Anchor Fenwick | Adaptive SumTree | Fixed SumTree | Anchor Pool | editor-core |
| --- | --- | --- | --- | --- | --- | --- |
| Coding small | 0.467 | 0.409 | 1.855 | 0.833 | 7.258 | 0.586 |
| Structural medium | 4.265 | 3.111 | 5.222 | 3.409 | 747.480 | 6.584 |
| Steady state | 0.977 | 1.011 | 1.421 | 1.161 | 267.310 | 11.546 |
| Navigation large | 0.724 | 0.633 | 1.160 | 0.676 | 161.730 | 4.795 |
| Coding medium, persistent reuse | 0.236 | 0.248 | 1.228 | 0.300 | 8.816 | 0.602 |

Across 15 replays, Anchor Fenwick had the lowest estimate in eight, Anchor BST
in four, Fixed SumTree in two, and editor-core in one. The Anchor Pool was
slower on all replays. It scans live anchors on structural edits, but resolves
handles directly. On the structural medium fixture, its uncached feature
resolution estimate was 0.87 µs, versus 3.92 µs for Anchor Fenwick.

### Combined sessions

| Case | Rope BST | Anchored Fenwick | Anchored adaptive SumTree | Anchored fixed SumTree | editor-core |
| --- | --- | --- | --- | --- | --- |
| Coding small | 0.798 | 1.363 | 0.979 | 1.644 | 5.162 |
| Structural medium | 5.961 | 11.849 | 8.246 | 10.774 | 20.938 |
| Steady state | 1.458 | 3.254 | 1.682 | 2.923 | 8.425 |
| Navigation large | 3.176 | 5.739 | 3.476 | 3.117 | 26.635 |
| Coding medium, persistent reuse | 1.611 | 1.341 | 1.056 | 1.673 | 5.604 |

Rope BST had the lowest estimate in 10 of 15 replays. Anchored adaptive and
anchored fixed SumTree each led two, and Anchored Fenwick led one.

## Standalone rope timing

| Case | Rope BST | Adaptive SumTree | Fixed SumTree | Rope Fenwick | editor-core LineIndex | Ropey | Crop | Xi Rope |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Coding small | 0.502 | 0.143 | 0.188 | 0.182 | 0.343 | 0.266 | 0.143 | 2.956 |
| Structural medium | 3.475 | 2.735 | 1.771 | 1.498 | 2.806 | 2.287 | 1.499 | 29.424 |
| Steady state | 0.506 | 0.295 | 0.405 | 0.369 | 0.764 | 0.511 | 0.359 | 10.353 |
| Navigation large | 0.261 | 0.153 | 0.109 | 0.127 | 0.101 | 0.124 | 0.134 | 1.667 |
| Coding medium, persistent reuse | 0.376 | 0.147 | 0.186 | 0.251 | 0.283 | 0.281 | 0.179 | 5.602 |

Adaptive SumTree had the lowest estimate in two of five replays. Crop and
Adaptive SumTree were effectively tied on coding small, as were Rope Fenwick
and Crop on structural medium. editor-core LineIndex had the lowest estimate
on navigation large. Crop and Xi Rope receive byte coordinates, while the
other adapters receive scalar coordinates.

### Reads after loading and pasting

Microseconds per batch of 64 tail reads. Construction and insertion are
outside the measured operation.

| Backend | From reader | After paste |
| --- | --- | --- |
| Rope BST | 19.83 | 20.18 |
| Adaptive SumTree | 16.12 | 20.15 |
| Fixed SumTree | 15.02 | 20.29 |
| Rope Fenwick | 12.45 | 18.84 |

### Exact queries and snapshots

Queries collect 4,096 exact matches. The snapshot operation captures text,
edits the live rope, and reads three spans from the retained version.
Allocated KiB counts all allocation requests during the operation.

| Backend | Query µs | Snapshot µs | Query allocated KiB | Snapshot allocated KiB |
| --- | --- | --- | --- | --- |
| Rope BST | 464.80 | 2.59 | 64.05 | 4.08 |
| Adaptive SumTree | 402.52 | 2.51 | 64.05 | 4.07 |
| Fixed SumTree | 529.07 | 1.52 | 64.05 | 4.07 |
| Rope Fenwick | 551.09 | 2.17 | 64.05 | 4.07 |

## Heap profiles

The following table shows requested heap bytes in KiB for the structural
medium sessions. Operation peak includes the retained setup state. Operation
allocated is cumulative and can exceed the peak in workloads that repeatedly
allocate and free memory. These figures measure heap requests on the benchmark
thread.

| Suite | Backend | Setup live KiB | Operation peak KiB | Operation allocated KiB |
| --- | --- | --- | --- | --- |
| anchor-only | Anchor BST | 1450.4 | 1452.1 | 69.8 |
| anchor-only | Anchor Fenwick | 698.0 | 699.4 | 30.5 |
| anchor-only | Adaptive SumTree | 838.0 | 1151.5 | 475.1 |
| anchor-only | Fixed SumTree | 698.0 | 699.4 | 30.5 |
| anchor-only | Anchor Pool | 462.8 | 464.3 | 52.4 |
| anchor-only | editor-core | 254.3 | 255.5 | 2.2 |
| combined | Rope BST | 3100.0 | 3107.2 | 382.8 |
| combined | Anchored Fenwick | 904.9 | 1050.7 | 632.0 |
| combined | Anchored adaptive SumTree | 1094.8 | 1193.5 | 1074.6 |
| combined | Anchored fixed SumTree | 904.9 | 1050.7 | 632.0 |
| combined | editor-core | 528.3 | 586.0 | 85.2 |

Anchor Pool had the lowest operation peak among the Texist anchor-only
backends on this fixture (464.3 KiB), while Anchor Fenwick and Fixed SumTree
each peaked around 699.4 KiB. In the combined suite, Rope BST led this replay
in time and used about three times the peak heap of Anchored Fenwick or
Anchored Fixed SumTree. The heap CSV covers the other fixtures and the
standalone rope workloads.

## Hardware counters

| Suite | Replay | Setup | Feature resolution | Row starts | Range reads | Exact queries | Snapshots | Total |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Anchor-only | 90 | 18 | 30 | 0 | 0 | 0 | 0 | 138 |
| Combined | 75 | 15 | 25 | 0 | 0 | 0 | 0 | 115 |
| Standalone ropes | 40 | 0 | 0 | 24 | 24 | 4 | 4 | 96 |

Replay includes steady state. Feature resolution covers five fixtures per
backend. Boundary navigation and paste tail reads appear in the timing CSV.

The counter CSV reports cycles, instructions, cache references and misses,
and branches and branch misses. These estimates divide whole-process totals
by the measured Criterion iteration count. They include startup, warm-up,
and setup. In the snapshot case, for example, setup constructs a fresh rope
wrapper each iteration, so the counters describe that broader workload
while Criterion times capture, edit, and retained reads.
