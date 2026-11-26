# Texist 0.11.0 benchmark results

The November 26, 2026 measurements cover anchor-only editor sessions, combined
sessions, and standalone ropes. The report includes 274 timing
measurements, 420 heap phase measurements, and 290 hardware-counter
cases. See the [methodology](../../methodology.md) for reproduction commands
and workload details.

The full timing matrix and hardware counters were captured before the counting
allocator became unconditional in benchmark binaries. The Fixed SumTree and
Rope Fenwick paste-read timings use the optimized read path with allocation
recording disabled. Heap profiles were collected
separately with counting enabled. The session harness resolves stale
cached positions on demand, and the steady-state trace scrolls to the
edited function before each sampled frame.

[Timing intervals](timing.csv) · [Heap profiles](memory.csv) ·
[Hardware counters](perf.csv)

## Timing overview

Tables show Criterion point estimates except where noted. The CSV includes
confidence intervals for Criterion measurements.
Replay times exclude setup. Small differences can fall within measurement
uncertainty.

### Anchor-only editor sessions

Milliseconds per replay.

| Case | Anchor BST | Anchor Fenwick | Adaptive SumTree | Fixed SumTree | editor-core |
| --- | --- | --- | --- | --- | --- |
| Coding small | 0.481 | 0.438 | 1.803 | 0.468 | 0.632 |
| Structural medium | 4.019 | 2.033 | 5.198 | 3.063 | 9.917 |
| Steady state | 0.738 | 0.562 | 1.373 | 0.708 | 9.224 |
| Navigation large | 0.445 | 0.485 | 0.821 | 0.467 | 19.108 |
| Coding medium, persistent reuse | 0.341 | 0.288 | 1.482 | 0.327 | 0.798 |

Lowest estimates across 15 replays: Anchor Fenwick (10), editor-core (2), Anchor BST (2), Fixed SumTree (1).

### Combined editor sessions

Milliseconds per replay.

| Case | Rope BST | Anchored Fenwick | Anchored adaptive SumTree | Anchored fixed SumTree | editor-core |
| --- | --- | --- | --- | --- | --- |
| Coding small | 1.286 | 2.006 | 1.629 | 1.669 | 7.983 |
| Structural medium | 10.330 | 13.618 | 11.066 | 12.702 | 31.813 |
| Steady state | 2.199 | 2.544 | 3.424 | 3.031 | 14.761 |
| Navigation large | 4.295 | 4.764 | 4.933 | 3.093 | 53.369 |
| Coding medium, persistent reuse | 1.932 | 1.723 | 1.248 | 1.665 | 7.587 |

Lowest estimates across 15 replays: Rope BST (8), Anchored adaptive SumTree (5), Anchored fixed SumTree (2).

### Standalone ropes

Milliseconds per replay.

| Case | Rope BST | Adaptive SumTree | Fixed SumTree | Rope Fenwick | editor-core LineIndex | Ropey |
| --- | --- | --- | --- | --- | --- | --- |
| Coding small | 0.479 | 0.251 | 0.348 | 0.425 | 0.365 | 0.330 |
| Structural medium | 3.044 | 2.387 | 2.063 | 2.346 | 3.366 | 3.013 |
| Navigation large | 0.257 | 0.176 | 0.122 | 0.128 | 0.153 | 0.142 |
| Coding medium, persistent reuse | 0.617 | 0.307 | 0.334 | 0.299 | 0.386 | 0.432 |

Lowest estimates across 4 replays: Fixed SumTree (2), Adaptive SumTree (1), Rope Fenwick (1).

Lowest row starts estimates: Rope BST (2), Adaptive SumTree (1).

Lowest range reads estimates: Adaptive SumTree (3).

#### Reads after a large paste

Microseconds per 64 short reads near the end of the same Unicode text.
Loading and pasting happen before timing. For Fixed SumTree and Rope Fenwick,
the comparison document was loaded through `LoadFromReader`.

| Backend | Loaded document | After paste | After paste / loaded |
| --- | --- | --- | --- |
| Rope BST | 18.16 | 22.99 | 1.27× |
| Adaptive SumTree (paired medians) | 12.30 | 12.09 | 0.98× |
| Fixed SumTree | 24.41 | 23.02 | 0.94× |
| Rope Fenwick | 15.97 | 18.26 | 1.14× |
| editor-core LineIndex | 31.32 | 34.77 | 1.11× |
| Ropey | 29.17 | 30.91 | 1.06× |

The Adaptive SumTree row reports medians from 30 paired samples with
alternating measurement order. The ratio is the median of the paired ratios.
Both builds produced 97 leaves with identical contents, boundaries, and
node indices. With byte coordinates, the same ranges took 5.17 µs from text
and 5.18 µs after the paste (1.00× median paired ratio). The paired timing
loop did not estimate confidence intervals.

## Heap memory

The navigation-large fixture contains 100,000 lines. The editor sessions
retain 100,000 anchors at setup. The operation starts with setup's live
allocations. Byte counts in the table are converted to MiB.

| Workload | Backend | Setup live | Operation live | Operation peak | Operation allocations | Calls |
| --- | --- | --- | --- | --- | --- | --- |
| Combined replay | Rope BST | 44.172 | 44.178 | 44.178 | 0.012 | 138 |
| Combined replay | Anchored Fenwick | 9.334 | 9.431 | 9.438 | 0.413 | 109 |
| Combined replay | Anchored adaptive SumTree | 11.223 | 11.535 | 11.539 | 0.532 | 478 |
| Combined replay | Anchored fixed SumTree | 9.334 | 9.431 | 9.438 | 0.413 | 109 |
| Combined replay | editor-core | 5.078 | 5.113 | 5.113 | 0.034 | 37 |
| Anchor-only replay | Anchor BST | 13.800 | 13.800 | 13.800 | 0.000 | 2 |
| Anchor-only replay | Anchor Fenwick | 7.308 | 7.309 | 7.309 | 0.000 | 2 |
| Anchor-only replay | Adaptive SumTree | 8.674 | 9.768 | 9.769 | 1.102 | 409 |
| Anchor-only replay | Fixed SumTree | 7.308 | 7.309 | 7.309 | 0.000 | 2 |
| Anchor-only replay | editor-core | 2.386 | 2.386 | 2.386 | 0.000 | 2 |
| Standalone edit replay | Rope BST | 2.904 | 3.418 | 3.418 | 0.639 | 380 |
| Standalone edit replay | Adaptive SumTree | 2.482 | 2.685 | 2.699 | 0.571 | 143 |
| Standalone edit replay | Fixed SumTree | 2.423 | 2.520 | 2.527 | 0.413 | 107 |
| Standalone edit replay | Rope Fenwick | 2.423 | 2.520 | 2.528 | 0.413 | 107 |
| Standalone edit replay | editor-core LineIndex | 2.692 | 2.727 | 2.727 | 0.034 | 35 |
| Standalone edit replay | Ropey | 2.692 | 2.727 | 2.727 | 0.034 | 35 |

## Hardware counters

The 290 measured cases include both steady-state editor sessions.
The paste tail reads were measured for timing only. Counters include
cycles, instructions, cache references and misses, branches, and branch
misses. The estimates divide whole-process counters by Criterion's measured
iteration count and include startup, warm-up, and benchmark setup.
