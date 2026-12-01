# Texist 0.12.3 benchmark results

The December 1, 2026 release report covers text query changes and the new
editor tail latency profile. It includes 12 query timing estimates, 8 query
heap phase measurements, 4 exact-query hardware counter cases, and 2,101
tail latency rows. The timing run used default features.

[Query timing intervals](timing.csv) · [Query heap profiles](memory.csv) ·
[Query hardware counters](perf.csv) · [Tail latency](latency.csv) ·
[Methodology and reproduction](../../methodology.md)

## Text queries

Criterion point estimates in microseconds on 4,096 repeated UTF-8 lines.

| Backend | Collect 4,096 exact matches | Rightmost exact match | First whole-word match |
| --- | ---: | ---: | ---: |
| Rope BST | 98.21 | 2.86 | 9.96 |
| Adaptive SumTree | 104.44 | 1.34 | 7.19 |
| Fixed SumTree | 178.73 | 1.37 | 7.65 |
| Fenwick | 97.64 | 1.32 | 7.89 |

Exact match collection was 3.0–5.6× faster across the four Texist ropes
compared with the [0.12.0 estimates](../v0.12.0/results.md). These are
separate runs. The rightmost search fixture has a match near EOF. Heap and
hardware measurements cover exact match collection. Case-fold and regex
benchmarks require their optional features.

## Tail latency

Structural medium combined editor, all actions pooled, in microseconds.
Each row contains 18,000 action samples from fresh replays. This mixes
different editor actions. The CSV also includes individual action types
and separate rebuilt and reused viewport frames.

| Backend | p50 | p90 | p95 | p99 |
| --- | ---: | ---: | ---: | ---: |
| Rope BST | 0.922 | 7.474 | 21.941 | 24.255 |
| Anchored adaptive SumTree | 0.772 | 10.160 | 19.547 | 21.611 |
| Anchored fixed SumTree | 1.192 | 12.614 | 26.581 | 29.276 |
| Anchored Fenwick | 1.183 | 11.813 | 25.598 | 28.233 |
| editor-core | 3.066 | 33.022 | 36.769 | 63.560 |

On the same fixture, Rope BST's rebuilt frame p99 was 11.211 µs versus
15.901 µs for Anchored Adaptive SumTree. Reused frame p99 was at most
0.260 µs across the five backends. Each frame category had 5,000 samples
per backend. The CSV marks groups with fewer than 100 samples as sparse.
