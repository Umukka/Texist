# Texist 0.13.0 benchmark results

The December 6, 2026 run produced 328 Criterion timing intervals, 500 heap
phase measurements, and 2,101 latency rows across the combined editor,
anchor-only, and rope-only suites. The logs do not record the source commit,
machine configuration, or Cargo feature flags.

[Timing intervals](timing.csv) · [Heap profiles](memory.csv) ·
[Tail latency](latency.csv) · [Methodology and reproduction](../../methodology.md)

## Structural medium

The fixture contains 247,537 UTF-8 bytes and 10,000 lines. Session times are
Criterion point estimates. Peak heap refers to the operation phase, in
MiB. The combined p99 pools 18,000 action samples per backend and measures
individual actions in microseconds. Rope-only timing measures the edit
workload. Crop receives byte positions while the other ropes receive
Unicode scalar positions.

### Combined

| Backend | Time (ms) | Operation peak heap (MiB) | Action p99 (µs) |
| --- | ---: | ---: | ---: |
| Rope BST | 6.325 | 3.034 | 23.774 |
| Anchored Adaptive SumTree | 8.565 | 1.166 | 62.868 |
| Anchored Fenwick | 9.921 | 1.026 | 49.964 |
| Anchored Fixed SumTree | 14.698 | 1.026 | 27.462 |
| editor-core | 27.546 | 0.572 | 62.918 |


### Anchor-only

| Backend | Time (ms) | Operation peak heap (MiB) |
| --- | ---: | ---: |
| Fenwick | 1.484 | 0.683 |
| Anchor BST | 2.349 | 1.418 |
| Fixed SumTree | 2.429 | 0.683 |
| Adaptive SumTree | 4.291 | 1.125 |
| editor-core | 8.584 | 0.250 |
| AnchorPool | 244.570 | 0.453 |


### Rope-only

| Backend | Time (ms) | Operation peak heap (MiB) |
| --- | ---: | ---: |
| Crop | 1.090 | 0.334 |
| Fenwick | 1.387 | 0.383 |
| Rope BST | 2.059 | 0.330 |
| editor-core LineIndex | 2.317 | 0.323 |
| Ropey | 2.451 | 0.323 |
| Fixed SumTree | 2.770 | 0.383 |
| Adaptive SumTree | 3.203 | 0.375 |

Rope BST had the shortest combined session and lowest combined action p99
on this fixture. Anchored Fixed SumTree used roughly one third of Rope BST’s
operation peak heap and had the next lowest p99. Fenwick led the anchor-only
suite and was the fastest Texist rope on the rope-only edit workload.
Crop was fastest overall in the rope-only suite on this fixture.

## Text queries

Times are Criterion point estimates in microseconds on 4,096 repeated UTF-8 lines.

| Backend | Collect 4,096 exact matches | Rightmost exact match | First whole-word match |
| --- | ---: | ---: | ---: |
| Rope BST | 142.46 | 2.23 | 67.03 |
| Adaptive SumTree | 87.11 | 1.39 | 23.54 |
| Fixed SumTree | 93.00 | 1.27 | 51.64 |
| Fenwick | 123.00 | 1.79 | 42.06 |

Compared with the separate 0.12.3 run, exact collection was faster for
Adaptive and Fixed SumTree and slower for Rope BST and Fenwick. First
whole-word match took 23.54–67.03 µs, up from 7.19–9.96 µs. These are
differences between runs. The logs do not establish their cause.
[0.12.3 results](../v0.12.3/results.md)
