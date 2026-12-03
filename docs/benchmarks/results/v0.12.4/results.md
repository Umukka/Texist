# Texist 0.12.4 focused benchmark results

This report compares the 0.12.3 release commit `d8d357d` with the 0.12.4
fix commit `f238902`. It covers rightmost regex, whole-word search, and
transaction history on `AdaptiveSumTreeRope2D`. The follow-up rerun measures
the bounded retry and forward-scan fallback on the same regex fixtures.

[Timing CSV](timing.csv) · [Benchmark source](focused.rs)

## Initial results

Median elapsed time per operation across nine measured samples.

| Case | 0.12.3 | 0.12.4 fixes | Change |
| --- | ---: | ---: | ---: |
| Rightmost `a+` on 20,000 bytes | 1.445 s | 226.137 µs | 6,390.4× faster |
| Rightmost whole-word `a+` on 20,000 bytes | 1.454 s | 614.804 µs | 2,364.2× faster |
| Rightmost regex with repeated whole-word rejections | 7.486 ms | 83.138 ms | +1010.6% time |
| Whole-word search near EOF, LF-delimited source | 61.939 ms | 37.170 µs | 1,666.4× faster |
| Whole-word search near EOF, single English line | 69.551 ms | 35.148 µs | 1,978.8× faster |
| Whole-word search near EOF, multilingual line | 21.790 ms | 21.118 ms | -3.1% time |
| Whole-word search near EOF, compact JSON | 61.447 ms | 60.863 ms | -0.9% time |
| Build history record for 2,048 edits | 398.178 µs | 242.373 µs | -39.1% time |
| Undo and redo 2,048 edits | 949.761 µs | 941.226 µs | -0.9% time |

- On the dense overlap fixture, rightmost `a+` dropped from about 1.45 s
  to 226 µs. With whole-word filtering, it dropped to 615 µs.
- The rejected-end regex regressed from 7.49 ms to 83.1 ms, about 11.1×
  slower. Each rejected end sends the search back through another rightmost
  lookup. This fixture exercises that repeated work.
- Local whole-word search dropped below 38 µs on both English fixtures.
  The multilingual and compact JSON fixtures lack nearby restart points
  for the boundary window, so this run still needs to inspect distant text.
- The history correctness check reproduced the input-order replay hazard
  on the baseline. The transaction produces `XYb` from `ab`, while a
  manually recorded input-order redo produces `Yab`.
  `EditRecord::from_transaction` undoes to `ab` and redoes to `XYb`.
  The timing comparison uses correct replay order on both revisions.
  Undo plus redo took about 0.94–0.95 ms on both revisions. Record
  construction had a lower median on the fixed build, with overlapping
  minimum-to-maximum ranges across the two runs.

## Regex fallback rerun

The follow-up caps the rightmost lookup at two attempts. If whole-word
filtering rejects both candidates, the search walks the remaining
overlapping matches forward and retains the rightmost accepted match.
The table gives fresh medians for the same regex fixtures, built and
run on the same machine with the same sample protocol.

| Case | 0.12.3 rerun | 0.12.4 with fallback |
| --- | ---: | ---: |
| Rightmost `a+` on 20,000 bytes | 1.185 s | 204.394 µs |
| Rightmost whole-word `a+` on 20,000 bytes | 1.195 s | 552.051 µs |
| Rightmost regex with repeated whole-word rejections | 4.627 ms | 4.704 ms |

The repeated-rejection case returned to baseline timing on this run.
Its median was 4.705 ms with the fallback and 4.627 ms on 0.12.3, a 1.7%
difference with overlapping sample ranges. Both overlap cases retained the
speedup.

[Regex rerun timing CSV](regex-rerun.csv)

## Method

The December 3, 2026 runs used the locked dependencies, Rust 1.95.0, release builds,
and the `regex` Cargo feature. Runs were sequential on Linux x86-64, pinned
to logical CPU 2 of an AMD Ryzen 7 3700U with the `schedutil` governor.
The harness discards two warm-up samples and summarizes nine measured
samples per case. Each sample times a batch and divides elapsed time by
its operation count. Rope construction, fixture generation, and result
checks are outside the timed region. The CSV records the batch sizes and
the minimum, median, and maximum time per operation.

Whole-word searches cover only the six-byte `target` near the end of
1.15 to 1.19 MB of text. The fixtures have LF-delimited English lines,
one English line with spaces, one multilingual line without ASCII letters
or digits, and compact JSON fragments. The regex cases search the entire
fixture. The longest overlap fixture has 20,000 ASCII bytes. The rejected-end
fixture has 1,024 repetitions of `a ` followed by ` xz`. The regex
`a .*x` can match from many word boundaries, but its matches end inside
`xz` and fail the whole-word check.

The history fixture has 1,024 insert-and-replace pairs at shared positions.
The baseline record uses the manual builder in the correct application
order. The fix uses `EditRecord::from_transaction`. Record construction
includes record validation and destruction. Each timed replay operation
generates and applies the undo and redo edits for all 2,048 entries.

## Reproduce

From the repository root, copy the [benchmark source](focused.rs) into
`texist/examples/focused.rs` in a checkout of each revision. For the baseline
checkout, substitute the missing constructor with the equivalent manual
builder so the source compiles. The timed baseline already selects the
manual path.

```bash
sed -i 's/EditRecord::from_transaction(/manual_transaction_record(/g' texist/examples/focused.rs
cat >> texist/examples/focused.rs <<'RS'

fn manual_transaction_record(
    transaction: &TextTransaction<ByteUnit>,
    removed: &[Box<str>],
) -> Result<EditRecord, ()> {
    Ok(manual(transaction.edits().rev(), removed))
}
RS
```

Build the example in each checkout with its own target directory. Pass
`baseline` on `d8d357d` and `fixed` on `f238902`. Adjust the CPU number
for the local machine.

```bash
cargo +1.95.0 build --manifest-path texist/Cargo.toml --locked --release --features regex --example focused
taskset -c 2 texist/target/release/examples/focused baseline
taskset -c 2 texist/target/release/examples/focused fixed
```

For the fallback rerun, use the checkout containing the bounded retry and
forward-scan fallback, and pass `regex-only` after either mode. This runs
only the three regex cases.
