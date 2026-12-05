# Changelog

Version history for Texist.

## 0.13.0

- Added `GraphemeUnit` to read, resolve, and edit text in extended grapheme
  clusters across rope chunks. [Coordinate guide](docs/guides/coordinates.md)
- Replaced `MoveAnchor` with `MoveAnchorTo` for target positions and
  `MoveAnchorBy` for relative moves. The checked methods report invalid
  handles or positions, and relative moves clamp at document edges.
  [Anchor guide](docs/guides/anchors.md#move-an-anchor)
- Use `texist::sumtree::bst` for imports that previously used `texist::bst`.

## 0.12.4

- Added `EditRecord::from_transaction` to preserve replay order when
  transaction edits share a byte position.
- Accelerated rightmost regex search for overlapping matches. Whole-word
  searches fall back to a forward scan when repeated candidates fail their
  boundary checks.
- Limited whole-word search to nearby text when it can establish Unicode
  word boundaries from local context.
- Added [focused benchmarks](docs/benchmarks/results/v0.12.4/results.md)
  for history replay, rightmost regex, and whole-word search.

## 0.12.3

- Accelerated exact text searches and rightmost exact matches. Whole-word
  queries check candidate endpoints against Unicode boundaries, case folding
  has an ASCII path, and repeated regex queries reuse the last compiled
  expression per thread.
- Added text query benchmarks for rightmost matches, whole-word search,
  case folding, and repeated regex searches.
- Added editor session tail latency profiles with p90, p95, and p99 for
  individual actions and viewport frames.
- Removed Xi Rope from the benchmark code and perf runner.
- Added fallible `EditRecordBuilder::build()` to reject overlapping source
  ranges and unrepresentable redo or undo byte coordinates. `freeze()` now
  performs the same validation and panics if the record is invalid.
- Fixed undo for edit records with multiple edits at the same byte position.

## 0.12.2

- Replaced the shared snapshot chunk directory with a persistent balanced text
  tree. Snapshot capture still shares the root in constant time, while reads
  seek through subtree summaries and edits share untouched subtrees.

## 0.12.1

- Switched the anchor-only pools to unyk’s contiguous `VecPool` storage.

## 0.12.0

- Added `AnchorPool1D` and `AnchorPool2D`, slab-backed anchor-only models
  with absolute byte positions. The 2D variant indexes LF byte offsets.
- Added `MoveAnchor` for Fenwick, Fixed SumTree, and Adaptive SumTree
  anchor models and ropes with anchors.
- Removed `OffsetSpan` and `OffsetSpanBatch`.
  Use `Extent` for a span from a base, or `BoundsSpan` over two extents for two
  displaced endpoints. Use `SpanSliceBatch` to pass a collection of spans.
- Removed backend-owned anchor pairs and pair queries. Track ranges with
  two independent anchors in a `BoundsSpan`.
- Added exact text search and transactional replace-all across rope leaf
  boundaries. Rope snapshots support search as well.
- Added whole-word search and opt-in case folding and regex search through
  the `case-fold` and `regex` Cargo features.
- Added opt-in, copy-on-write text snapshot wrappers for standalone and
  anchored ropes. Anchor operations stay on the live rope.
- Added owned text transactions with independent replacements, builder-time
  overlap validation, and pre-commit document validation through `EditText`.
- Added read and mutation cursors to Fenwick and Fixed SumTree ropes,
  including their anchored variants. BST ropes and standalone Adaptive
  SumTree ropes also have a mutation cursor that reuses the current leaf.
- Standardized rope cursor creation, navigation, reading, and editing through
  shared traits in `texist::model`.
- Anchor creation, including batch creation, takes an immutable
  `AnchorDeleteBehaviour`. Pass `Destroy` for the existing behaviour.
  `Collapse` keeps covered anchors at the deletion seam and uses their
  affinity to choose a side of replacement text.
- Added Crop and Xi Rope to the standalone rope benchmark suite.

## 0.11.0

- Import concrete rope and anchor types directly from `texist::backends`.
  The former crate-root `rope` and `anchor` modules were removed.
- Renamed the `FromTextReader` trait to `LoadFromReader`. Use its
  `try_from_reader` method to load UTF-8 text.
- Renamed the chunked anchor index to `AnchorFenwick` and made it generic
  over chunk payloads. `AnchorFenwick1D` uses byte lengths, and
  `AnchorFenwick2D` stores LF offsets in each chunk.
- Structural edits and batches carry replacement-local LF byte offsets.
  Both 2D anchor backends use `StructuralEditModel` for line-aware edits.
  The 1D backends ignore the LF offsets.
- Added `RopeFenwick1D` and `RopeFenwick2D` for UTF-8 text in fixed-identity
  Fenwick chunks. `AnchoredRopeFenwick1D` and `AnchoredRopeFenwick2D` also
  support anchors. The 2D variants index lines.
- Renamed the adaptive binary index to `sumtree::AdaptiveSumTree`. The
  adaptive backends are `AdaptiveSumTreeRope`, `AdaptiveSumTreeAnchor1D`,
  and `AnchoredAdaptiveSumTreeRope`.
- Added fixed-depth SumTree backends for text, external anchors, and text
  with anchors. Both 1D and line-aware 2D variants are available.
- Moved the Boundary Subdivision Tree to `sumtree::bst` and shared binary
  topology with the other sum trees. Text and anchor adapters use
  `backends::BackendEditError`.
- Grouped BST implementations under `backends::sumtree::bst` and moved the
  Fenwick-backed implementations under `backends::fenwick`. Standardized the
  index and rope model names on `Fenwick`.
- Added bounded text pieces and anchor pages within each Fenwick slot.
  Local splits preserve anchor handles.

## 0.10.0

- Import rope and anchor models and their supporting types directly from
  `texist::rope` and `texist::anchor`, respectively.
- Made `SumTreeRope<S>` generic over its text segment. Use `SumTreeRope2D`
  for the previous line-aware API or `SumTreeRope1D` for a rope without line
  metadata.
- Renamed `LeafAplSumTreeRope` to `AnchoredSumTreeRope<R>`. Use
  `AnchoredSumTreeRope2D` for the previous line-aware API or
  `AnchoredSumTreeRope1D` for anchors and text without line metadata.
- All four aliases support byte, Unicode scalar, and UTF-16 coordinates.
- Added repository-level [documentation](docs/README.md) and
  [executable examples](texist/examples/README.md), and moved benchmark scripts and
  versioned reports out of the crate directory.

## 0.9.1

- Optimized SumTree replacement to preserve topology when leaf counts match,
  retain cached summaries during reconstruction, and prefer local subtree
  compaction over rebuilding the entire tree.
- Added adaptive cursor traversal to SumTree and BST, with tree-search
  fallback for distant queries; the BST budget includes invisible storage cuts.
- Reduced SumTree prefix and ancestor-refresh work, including early termination
  when counts and summaries remain equivalent.
- Added in-place paths for eligible SumTree rope batches, reusing resolved
  ranges, text buffers, and inserted-text metadata where possible.
- Added anchor-aware in-place batch editing to Leaf APL, sharing relocation
  and summary updates within eligible leaves.
- Grouped eligible CAPL insertion batches by chunk to share anchor relocation
  and Fenwick updates; other edits retain the general path.
- Optimized shared Unicode measurement and line-break lookup, and removed
  redundant sorting from undo preparation.
- Refreshed README timing, heap, and hardware-counter results for the 0.9.1
  benchmark matrix. Comparisons use matching workloads within each report.

## 0.9.0

- Removed the inverse structural-edit helpers from `TextEdit` and
  `TextEditBatch`.
- Added `StructuralEditModel::try_apply_structural_batch_unchecked` for ordered,
  non-overlapping snapshot batches, avoiding the sort and overlap scan.
- Added record construction and inspection APIs plus linear and branching
  edit-history navigation. `EditRecordBuilder` incrementally assembles edits
  and shared inserted text. Histories return records to apply; document edits
  remain the caller's responsibility.
- Added insert, delete, and replace helpers to `EditText` and
  `StructuralEditModel`, alongside their canonical edit-application methods.
- Renamed span-oriented structural shortcuts to `delete_span` and
  `replace_span` (and CAPL's bounds helper to `try_replace_bounds`) so they do
  not shadow the new position-plus-offset edit methods.
- Changed text edit results to return deleted text as `Box<str>`.
- Added model capabilities for reading a complete document from `Read`, writing
  it to `Write`, counting LF-delimited lines, and reading or visiting line
  ranges. `TextLineIndex` maps an absolute position to its zero-based line.
  Batched line reads return one concatenated string plus byte ranges for each
  line; chunk iteration remains rope-specific.
- Removed the `VisitRowStarts` model trait and the deprecated offset aliases;
  use the canonical line-read and offset methods.
- Removed the redundant `try_get` defaults from `TextPositionBatch` and
  `TextSpanBatch`; indexed access uses `get`.
- Added `EditRecord::redo_edits` / `try_redo_edits` and
  `EditRecord::undo_edits` / `try_undo_edits`, which produce ordered
  byte-coordinate `TextEdit`s for replaying or reversing a record.
- Made per-edit storage private and removed raw insert-buffer and edit-slice
  accessors; records are assembled through `EditRecordBuilder`.
- Added a README example showing linear history recording and document undo/redo.

## 0.8.0

- Standardized `TextEdit` and `TextEditBatch` on position, signed offset, and
  content fields; edit positions now accept any model-supported `TextPosition`.
  Checked and strict apply methods return the text removed by each edit, with
  batch results in input order. Added model-independent `StructuralEdit` and
  `StructuralEditBatch` values for anchor-only models, plus conversions and
  inverse structural-edit helpers. Renamed the application capability trait
  to `StructuralEditModel` to distinguish it from the edit value. Removed the
  rope insert, delete, replace, and batch-replace convenience methods from the
  public API; use `TextEdit` and `TextEditBatch` with `EditText` instead.

## 0.7.2

- Added README examples to help choose between `RopeBst2D` and `SumTreeRope`,
  and documented the project's long-term goals.
- Updated the standalone-rope benchmark matrix to use four distinct shared
  edit fixtures and six query workloads; refreshed the README results from the
  aligned run on shipped 0.7.2.

## 0.7.1

- Updated benchmark reports with the latest timing, memory, and hardware-counter
  results.
- Changed five internal BST and SumTree invariant checks to `debug_assert!`.

## 0.7.0

- Removed BST-specific delta propagation (`DeltaSegment` and the delta-root
  constructors). `DeltaSummary` remains available to SumTree and leaf APL.
- Moved oversized-leaf tracking into edit-local scratch storage instead of
  retaining a queue in every BST.
- Changed BST's unsafe unchecked node and union accessors to use debug-only
  invariant assertions and unchecked storage access.
- Removed repeated bounds checks after typed positions and spans are resolved,
  and replaced guaranteed-success SumTree lookups with in-bounds traversal paths.
- Added BST boundary-navigation workloads that use a cursor for repeated local,
  monotone, and scattered nearest-boundary queries. Added a SumTree coordinate
  cursor and use it to find end leaves in multi-chunk range reads.
- Removed explicit whole-tree BST rebalancing and trailing-slab release APIs,
  together with their benchmark scheduling and configuration.

## 0.6.1

- Added unit-scoped `position`, `offset`, and `size` constructors to `ByteUnit`,
  `CharUnit`, and `Utf16Unit` for concise construction of typed coordinates.
- Made BST slab access independent of the panic strategy. Replaced the generic
  `LiveSlots` machinery with private access methods on `Bst` and `AnchorBst`,
  and removed panic-configuration-dependent checked and unchecked paths.
- Added single-model Linux hardware-counter profiling for each benchmark suite.
- Added all-suite launchers for Bash, Fish, and PowerShell/Windows Command
  Prompt that run timing and memory profiles. Criterion SVG plots and HTML
  reports are written under `target/criterion/`.
- Added an exact-case profiler that normalizes hardware counters by Criterion's
  measured iteration count, with documented setup and harness overhead.
- Added a matrix runner for per-operation perf counters across every applicable
  backend in all benchmark suites, with an optional single-suite selection.
- Renamed benchmark targets to `editor-session-rope-only`,
  `editor-session-anchor-only`, and `editor-session-combined`.

## 0.6.0

- Replaced `anchor::fenwick::Chunked<M>` and `ChunkModel` with
  `anchor::capl::ChunkedApl` (CAPL). CAPL stores pair ownership on each
  endpoint and uses one document-wide pair pool.
- Removed standalone `anchor::apl::Apl`. Use CAPL for packed anchors over
  text stored elsewhere.
- Added `rope::leaf_apl::LeafAplSumTreeRope`, which stores packed anchors in
  each text leaf and caps leaves at 2 KiB. Public handles point directly to
  packed entries and survive leaf splits and merges. Added it to
  `editor-session-rope`.
- Rope types are now imported from their implementation modules. Update
  imports to `rope::bst::{RopeBst1D, RopeBst2D}` and
  `rope::sumtree_rope::SumTreeRope`.
- Removed `AnchoredSumTree<A>` and `ChunkedAplSumTreeRope`. Use
  `LeafAplSumTreeRope` for text with packed anchors.
- Import `TextMetadata` from `rope::text` and BST rope segments and their summaries from
  `rope::bst::segment`.
- Added typed utilities to shift absolute positions, measure distances,
  collapse and normalize bounds, build extents, and convert point columns to
  signed offsets with `Point::checked_as_extent`. Span lengths handle the
  full coordinate range. `Point::end` rejects columns that do not fit in a
  signed offset.
- Deprecated `AbsolutePosition::offset` and `TextOffset::offset` in favor of
  `AbsolutePosition::offset_from` and `TextOffset::checked_sub`. The checked
  APIs return `None` for out-of-range results.
- Replaced owned position and span batch wrappers with `PositionSliceBatch`
  and `SpanSliceBatch`. `SortedAbsolutePositionBatch::from_sorted` also
  takes a slice. Position and span types no longer prescribe a batch type.
  Structural offset edits accept any compatible position batch.
- Shared model operations that accept input have checked `try_*` methods.
  The plain names are the strict forms. Reads, resolution, handle operations,
  batch creation, and edits return errors for their own failure modes.
- Sorted batches validate order at construction. Callers who have already
  established order and length can use `from_sorted_unchecked`.
- Replaced `StructuralSpanEdit::collapse_span` and `batch_collapse_spans`
  with checked `try_replace_span` and `try_batch_replace_spans` and their
  strict forms.
- Use `TextSize<U>` for model lengths, anchor distances, and point columns.
  Anchor model constructors use typed byte lengths.
- `TextEdit` now selects text with a position and signed offset.
  `TextEditBatch` shares one offset across snapshot positions. Use `replace`
  or `batch_replace` for explicit bounds.
- Made checked edit error enums exhaustive.
- Added opt-in heap allocation profiling for all three benchmark targets.

## 0.5.0

- Added `SumTreeRope` for standalone UTF-8 text storage and
  `AnchoredSumTree<A>` for pairing it with a byte-coordinate anchor model.
  `ChunkedAplSumTreeRope` pairs it with `Chunked<Apl>`.
- Added `TextLength`, `VisitRowStarts`, and `EditText` to `model`. Checked
  edits take a `TextEdit` or `TextEditBatch` and return errors specific to the
  operation. Batches use the original document's coordinates.
- Made `StructuralSpanEdit` fallible. APL and Chunked APL implement it and
  leave the model unchanged on error. For structural BST span edits, use
  its concrete `replace` and `batch_replace` methods.
- Added the generic `sumtree::SumTree`. Custom BST segments now implement
  their associated summary type and `summary` method in `sumtree::Segment`.
  Splitting and mutation remain in `bst::TextSegment`. Existing imports of
  `bst::TextSummary` remain valid as an alias for `sumtree::Summary`.
- Added the `rope-only` benchmark against editor-core and Ropey, and included
  the sum tree pairing in `editor-session-rope`.

## 0.4.0

- Added a const-generic `MAX_WEIGHT` byte limit to `Bst`, `AnchorBst`, and
  `BstBoundaryCursor`. Both rope aliases cap leaves at 1,024 bytes. The
  structural anchor aliases keep the default of `u32::MAX`.
- The BST plans valid split offsets before splitting oversized leaves and owns
  the resulting storage cuts. Anchor queries skip these cuts. The final anchor
  release leaves a storage cut in place when merging its neighbors would exceed
  the cap.
- Widened boundary reference counts to support up to 65,534 live references per
  cut. The remaining counts represent storage cuts and deferred deletion.
- Where the const parameter cannot be inferred, use constructors such as
  `Bst::<_>::with_root(segment)` to select the default cap.

## 0.3.1

- Skipped position resolution for released direct-anchor cuts already known to
  lie strictly inside a BST deletion.
- Accumulated the byte prefix during checked BST coordinate lookup.
- Skipped the second Fenwick search for chunked replacements that end inside
  their starting chunk.

## 0.3.0

- Removed the public `BstSession` and `BstSessionMut` types and their constructors.
  Pass the boundary handle to `Bst` methods for resolution, relative queries,
  subdivision, insertion, and reference management.
- Added `Bst::boundary_cursor(boundary)` for repeated nearby queries.
  `AnchorBst::boundary_cursor(anchor)` delegates to it.
- Renamed the public rope type aliases `RopeBST1D` and `RopeBST2D` to
  `RopeBst1D` and `RopeBst2D`.
- Reused the located leaf and byte range in checked rope replacements. BST
  rope and structural anchor edits reuse node locations during mixed-affinity
  insertion and leaf-local runs in mixed replacement batches.
- Reused the loaded left child during BST descent and read sibling nodes from
  one slab when refreshing summaries or heights.
- Stored the fixed-size chunked anchor Fenwick index in a contiguous
  `Box<[u32]>` with one-based indexing.
- Stored singleton anchor groups inline in the rope and structural BST models.
- Computed 2D rope leaf summaries in one pass over UTF-8 text, including line
  breaks and trailing-row lengths.
- Propagated additive summary deltas through the 1D structural BST for
  leaf-local edits and batches. Its delta type is now `i64` to cover the full
  `u32` document range, and `mutate_with_delta` reports the applied change
  after saturation. `Bst::with_delta_root` and `AnchorBst::with_delta_root`
  use the existing `DeltaSegment` and `DeltaSummary` bounds.
- Applied same-leaf rope batches into one pre-sized string and computed the
  final length directly for same-leaf 1D structural batches.
- Resolved scalar positions at the end of a rope leaf in one traversal.

## 0.2.0

- Replaced per-node absolute prefixes with local subtree summaries. Leaf edits
  refresh their ancestor path, and batches share that work across edited leaves.
  Uncached boundary resolution follows the preceding subtrees that contribute to
  its position. Row and range traversals carry offsets as they descend.
- Absolute insertions reuse the first tree descent to locate the edit.
  Deletions validate and locate both endpoints in one shared descent. Moving
  boundary cursors advance by the size of the leaf between adjacent cuts.
- Single-leaf edits reuse the rope's string buffer or update structural lengths
  and line offsets directly. Batches group edits by leaf and share ancestor
  summary updates.
- Sorted subdivision builds final leaves once and installs complete subtrees
  at affected leaves. Duplicate requests share cuts and keep their own
  references.
- Added checked `try_*` methods on the concrete BST, anchor, and rope types.
  They return `EditError` for invalid inputs and structural limits. Deletions
  check the surviving boundary's reference count before removing text, anchors,
  or pairs. Existing model trait signatures are unchanged.
- Removed the BST poison flag and repair guard. Unwind builds check topology
  accesses where an interrupted mutation could leave gaps. Discard the tree
  and its handles if you catch a panic during mutation. Abort builds can use
  unchecked internal accesses.
- Removed `resolve_anchor_frame`. Resolve positions in a caller-owned loop and
  reuse the resulting offsets while they remain valid.
- Added the flat `anchor::apl::Apl` model with packed absolute positions,
  stable handles, per-anchor affinity, owned pairs, and batch edits.
- Added `anchor::fenwick::Chunked<M>` with fixed-identity child models, a
  `SlabArray` Fenwick index, and cross-chunk anchor pairs. The wrapper applies
  its own affinity rules at chunk seams. APL implements the public
  `ChunkModel` contract.
- Replaced the isolated workflow benchmark with `editor-session-rope` and
  `editor-session-anchor`. The session targets share traces, cache policies,
  frame-to-edit ratios, and anchor density sweeps. The anchor target measures
  anchor maintenance and queries without text storage or line indexing and
  includes chunked APL. Published results include replay, setup, and uncached
  feature resolution measurements. [Benchmark results](docs/benchmarks/results/README.md)

## 0.1.0

Initial release.

- Added the Boundary Subdivision Tree with stable boundary handles, cached
  summaries, sorted subdivision, and sessions for operations near a retained
  boundary. Callers can repack the whole tree with `rebalance_tree()`.
- Added structural models for byte positions and optional line information.
  Anchors and owned pairs track edits with per-anchor affinity.
- Added UTF-8 ropes with integrated anchors and byte, Unicode scalar, and
  UTF-16 coordinates. The 2D rope supports line and column lookup.
- Added typed positions and spans for absolute, anchor-relative, and row-based
  operations, including intersection, union, and size queries.
- Added snapshot batch replacement, sorted anchor creation, moving boundary
  cursors for selection snapping, and viewport helpers for resolving anchor
  endpoints and consecutive row starts.
- Added the [BST specification](docs/data-structures/bst.md) and reproducible
  [benchmarks](docs/benchmarks/methodology.md) against editor-core.
