# Boundary Subdivision Tree

*Design and implementation specification for Texist 0.6.0*

## Abstract

A Boundary Subdivision Tree (BST) represents an editable sequence as a recursively
subdivided partition. Leaves own segments of the sequence. Every internal node
represents the cut between its left and right subtrees. A cut has an identity that
survives changes to its absolute coordinate and, when a subtree is relocated, its
storage index. Texist uses an implicit binary topology and maintains local
subtree summaries. An absolute cut coordinate comes from the local summaries
of the subtrees preceding the cut. Editing updates summaries along the modified
paths. Structural edits can also pay for moving occupied slots.
The same core supports a structural anchor model and a UTF-8 rope with anchors.

## 1. Scope and terminology

This document specifies the abstract representation, then describes Texist's
layout and algorithms. The generic tree is in [`src/bst/mod.rs`](../src/bst/mod.rs).
The ownership and edit policy for anchors is in
[`src/anchor/bst/mod.rs`](../src/anchor/bst/mod.rs). Structural and rope segments
supply different interpretations of the same tree.

| Term | Meaning |
| --- | --- |
| Sequence | The document content, or the structure that stands in for that content. |
| Segment | A contiguous portion of the sequence owned by one leaf. It can be empty. |
| Cut or boundary | The separation between the children of an internal node. |
| Coordinate | A numeric position in a chosen unit, measured from the document start. |
| Boundary handle | A tree-local reference to the identity of a cut. |
| Node index | A location in the implicit topology. It can change when a cut survives a structural edit. |
| Anchor | A model-owned identity associated with a cut and an affinity. Several anchors can share a cut. |

The tree supports three different changes. **Subdivision** adds a cut without
changing the sequence. **Coalescence** removes a cut without changing the
sequence. **Editing** changes the sequence and may also change its partition.
Keeping these operations distinct is essential because the last release of a
boundary handle must preserve content, whereas range deletion must remove it.

## 2. Abstract representation

Let the leaves in left-to-right order contain segments S₀, …, Sₗ₋₁. The
represented sequence is their ordered concatenation. Every internal node occurs
between two consecutive leaves in an in-order traversal. A tree with L leaves
therefore has L − 1 cuts. The subtree under any node describes one contiguous
portion of the sequence.

For example, the root cut A separates the first five bytes of an eight-byte
sequence from the rest. B splits the left subtree.

~~~text
                    A at 5
                   /      \
              B at 2      [5, 8)
              /    \
          [0, 2)   [2, 5)

In-order partition:  [0, 2) | B | [2, 5) | A | [5, 8)
~~~

Intervals are half-open when they denote content. A document of length N has
content indices in [0, N) and boundary coordinates in [0, N]. An empty leaf
occupies a tree slot but contributes no content. At the raw tree level,
different cuts can have the same numeric coordinate when the segment between
them has zero size in the requested unit. Their in-order relationship is still
well-defined.

### 2.1 Invariants at operation boundaries

1. **Reachability.** The root exists, including for an empty sequence. Every
   occupied node is reachable from it. Leaves have no children and internal
   nodes have exactly two occupied children.
2. **Ordered content.** The left and right subtrees concatenate in that order
   to form their parent's content. Leaves own segments and internal nodes own
   boundary identities.
3. **Local summary.** Each leaf's summary describes its segment. Each internal
   summary is the ordered composition of its children's summaries.
4. **Derived prefix.** The prefix describes all content before a subtree.
   It is derived from local summaries. The root has the empty prefix.
5. **Height.** A leaf has height zero. An internal node's height is one plus
   the larger child height. Texist also uses this distinction to select the
   active arm of the node's storage union.
6. **Identity.** Every internal node corresponds to one allocated boundary
   entry, and that entry points back to the node. Counts from 1 through 65,534
   identify live boundaries. `u16::MAX` identifies a storage cut, which anchor
   queries skip. Zero identifies a released cut pending deletion repair.
7. **Leaf weight.** Each leaf has at most `MAX_WEIGHT` canonical bytes. The
   structural anchor BSTs use `u32::MAX`; both rope aliases use 1,024 bytes.
   Construction and edits plan valid split offsets for oversized leaves and
   build a complete subtree from the resulting pieces. Final release keeps a
   storage cut if its two adjacent leaves would exceed the cap when merged.

The invariants apply on successful return. Mutations can temporarily create
holes or stale summaries while performing repair.

## 3. Summary algebra and coordinate units

Write M(v) for the summary of the subtree rooted at v, P(v) for the summary
preceding that subtree, ε for the empty summary, and ⊕ for ordered composition.
For children L and R of v:

~~~text
M(leaf) = summary(segment)
M(v)    = M(L) ⊕ M(R)
P(root) = ε
P(L)    = P(v)
P(R)    = P(v) ⊕ M(L)
~~~

A cut at v lies immediately before R. Its absolute summary is P(R), rather
than P(v), which denotes the start of the whole subtree. The document summary
is M(root).

Composition is associative with a two-sided empty identity and must preserve
operand order. This lets the tree change parentheses without changing the
summary of a sequence. A valid split into segments a and b must satisfy
`summary(original) = summary(a) ⊕ summary(b)`. Merging a and b in that order
must preserve both their concatenated content and that summary. The tree
relies on these laws when splitting a leaf without recomputing the local
summaries of its ancestors. Complete summary equivalence can also prove
that an edit leaves ancestor summaries unchanged. Equal byte lengths alone
are insufficient when the summary stores line or Unicode counts.

| Capability | Contract |
| --- | --- |
| `sumtree::Segment` | Declare the associated summary type and compute a summary from segment content. |
| `sumtree::Summary` | Provide the empty identity, ordered composition, and canonical size. `same_summary` can identify equivalent summaries. Also available as `bst::TextSummary`. |
| `sumtree::DeltaSummary` | Describe and apply summary changes for purely additive metadata. |
| `bst::TextSegment` | Extend `Segment` with text mutation, including valid byte splits and ordered merges. |
| `SizeIn<U>` | Report the size in unit U. For coordinate navigation, that size must be additive under composition. |
| `BytePosition<U>` | Convert a leaf-local coordinate in U to a legal byte split position. The leaf end is a valid split position. |
| `LineSummary`, `LineLookup<U>` | Count line breaks and find line starts or ends within a leaf in the requested unit. |

The structural models use byte coordinates. The rope additionally measures
Unicode scalar values and UTF-16 code units. The rope counts LF as a line
break and treats CR as ordinary content. All rope splits still occur at
valid UTF-8 boundaries. In particular, a UTF-16 coordinate between the two
code units of a supplementary scalar does not identify a legal split.

### 3.1 Lines and points

The 2D models count breaks. Summing row counts for each leaf would add a row
at every cut, even when a line crosses it. To find the leaf containing break
ordinal k, start at the root and compare k with the left child's break count.
If k is smaller, descend left. Otherwise subtract that count and descend
right. The leaf receives the remaining ordinal.

Row zero starts at document position zero. Row r > 0 starts immediately after
break r − 1. A row with a terminating break ends before its terminator. The
final row ends at the document length, and a trailing break produces a final
empty row. The model resolves row-relative coordinates using this lookup and
the prefix accumulated during descent. For example, leaves containing `ab`, `c\n`, and
`de` have a combined first line `abc`. Its end is byte 3 and the second
line starts at byte 4.

## 4. Physical representation and identity

The slab array stores optional nodes at one-based heap indices. The root is 1,
the children of i are 2i and 2i + 1, and the parent of a non-root index is
floor(i / 2). Removing the leading 1 from the binary index gives the path
from the root, with 0 for left and 1 for right. An index alone does not prove
that its slot is occupied.

A node stores the local summary, height, and either an owned segment or a
boundary handle. The separate slab pool maps each boundary handle to its
current index and reference count. To resolve a cut, derive the prefix before
the boundary node's right child. For index i, the contributor is
`(i >> i.trailing_zeros()) - 1`. A zero result denotes an empty prefix.
Otherwise the contributor is the left sibling of the closest node on the
path reached by taking a right branch. Its entire subtree immediately precedes
the target. Follow contributors back to the empty prefix and add their sizes
in the requested coordinate unit. For example, index 7 resolves through
contributors 6 and 2.

A handle is valid only in its originating tree and only while its reference
is live. Copying the Rust value does not retain it. The pool can reuse a
released slot. A stale or foreign handle is outside the operation contract.

Raw indices order nodes by depth first, then by position within a depth.
For in-order comparison, view the root as the interval [0, 1] and each child
as one half of its parent's interval. The midpoint of an index i at depth d
is (2i + 1) / 2^(d+1) − 1. For example, the midpoints of slots 2,
1, and 3 are 1/4, 1/2, and 3/4. Every midpoint in its left subtree lies before it
and every midpoint in its right subtree lies after it. Texist compares
`(2 * i + 1) << leading_zeros(i)` in a widened integer, which puts the same
midpoint ordering on a common scale without floating point or traversal.
This ordering distinguishes coincident cuts without reading their coordinates.

**Relocation.** Promoting a child into its parent's slot changes the path prefix
of every node in the promoted subtree. Every surviving moved boundary must
have its pool location updated. Source and destination slots can overlap.
Texist visits the branch opposite the promotion direction first to preserve
source slots needed by later moves. Discarded destination identities must have
no remaining owners or have been transferred before cleanup.

## 5. Read operations

| Operation | Contract |
| --- | --- |
| `resolve_boundary` | Return the coordinate of a live cut in U. |
| `compare_boundaries` | Return in-order topology order for two live cuts, even if their coordinates coincide. |
| `boundary_at_position` | Return an exact cut if the search finds one at the supplied coordinate. |
| `query_position`, `query_boundary` | Report the coordinate, an exact cut when present, and strictly preceding and following cuts. |
| `query_span` | Normalize the two input coordinates and query both ends, sharing their initial descent. Equal endpoints are queried once. |
| `segment_at_position` | Find the leaf owning a content unit and return its local offset in U. The document end is excluded. Equality with a cut descends right. |
| `visit_segments_in_span` | Visit intersecting leaves in text order for the normalized half-open span. The callback receives local byte ranges. Empty spans visit nothing. |
| `visit_boundaries_in_span` | Visit cuts in text order over a normalized half-open span, including the start and excluding the end. |

An absolute cut search compares its target to the current cut and descends
left on less, right on greater, or returns the cut on equality. On reaching
a leaf, it subtracts the leaf prefix to get the local coordinate. The query
that includes neighbors carries candidate cuts from the search path. To find
a topological predecessor or successor from a node, descend to the closest
internal cut on that side if present. Otherwise climb until leaving a child
on the opposite side. When forming strict coordinate neighbors, skip cuts
at the query coordinate. If no strict neighbor exists, report no handle and
the distance to the corresponding document endpoint. An explicit endpoint cut
can appear as the exact match.

Range traversal prunes subtrees outside the span. A fully included leaf can
be visited using its byte length. Only partial leaf endpoints need conversion
from the input coordinate unit.

For a narrow contained-pair query, a pair must have an endpoint in the
half-open window. The anchor layer walks the cuts in that window, checks
the opposite endpoint, and emits each qualifying pair once. Small registries
and whole-document containment use the pair pool's built-in iterator.
Enclosing queries can find pairs whose endpoints both lie outside the
window, so those queries still scan the live pair entries.

### 5.1 Relative navigation and boundary cursors

Relative operations take a live cut and a signed displacement in U. The
public path checks the target coordinate. A zero displacement uses the focus
directly, and document endpoint targets use the absolute path. For an
interior target, the search starts at the focus and tracks the target
relative to the current subtree's start.

~~~text
remaining = size(focus.left) + displacement

At the current subtree:
    If remaining equals the internal cut, return that cut.
    If the target lies strictly inside, descend within this subtree.
    If the target equals a subtree endpoint, climb to check for an ancestor cut.
    Otherwise climb to the parent.
    When climbing from the right child, add the parent's left subtree size.
~~~

A subtree edge can coincide with an ancestor boundary. In particular, a local
offset of zero at a leaf does not identify an interior split in this relative
search. The open-interval test lets the search distinguish that case from a
target genuinely inside the leaf.

`Bst::boundary_cursor` starts at a live cut and keeps the cuts bracketing the
last query. It walks neighboring cuts when the target leaves that interval and
returns the nearest position, using document edges as fallbacks. Each step
derives the next coordinate from the current coordinate and the intervening
leaf's local size.
An immutable tree borrow keeps the cursor's cached positions valid.

Callers can also resolve anchor endpoints into a caller-owned buffer for a
viewport pass, or visit consecutive row starts with shared descent. The anchor
buffer is a snapshot that callers refresh after an edit. Row traversal shares
leaf-local scanning across consecutive line breaks. Same-row point bounds
validate their columns against one row lookup and run intersection or union
in column coordinates. Extent endpoints sharing a base can resolve that
base once for the operation.

## 6. Subdivision

### 6.1 Single cut

**Inputs.** A coordinate within the document, including the endpoints, and
a unit that supports size and conversion to a legal byte split.

**Result.** One owned boundary reference. An exact cut is retained. Otherwise
the containing segment is split at the leaf-local coordinate. Its old slot
becomes the internal cut, and the two segments become its children. A split
at a segment endpoint can produce an empty child.

If the leaf prefix was P and the split yields a and b, the child prefixes
are P and P ⊕ summary(a). The former leaf's local summary is also the new
internal summary. Ancestor content and prefixes stay valid because the
sequence and the subtree's extent did not change. Ancestor heights are
refreshed until there is no further change.

### 6.2 Sorted batch

The batch accepts nondecreasing in-bounds coordinates and space for at least
one handle per input. It writes the first N output slots in input order. An
empty batch changes nothing. Equal coordinates routed to the same cut
produce a handle and a reference per occurrence.

The traversal partitions requests at existing cuts and reuses those cuts and
their handles. At each affected leaf it groups equal requests, converts the
distinct positions to local byte offsets, and reserves space for a complete
subtree. The new subtree uses the earliest slots in its portion of the implicit
topology. Its height depends on the number of distinct cuts. Duplicate requests
add references and output entries without affecting the shape.

The builder splits the original segment into its final pieces, summarizes
each leaf once, and combines summaries while assembling the internal nodes.
Rope segments scan successive coordinates in order and copy each final slice
once. The 1D structural segment derives piece lengths from consecutive
offsets. The 2D structural segment partitions its LF offsets in a single
pass. Custom segments can use the default balanced split implementation.

Existing cuts keep their topology. Batch creation does not rebalance the
tree as a whole. At the anchor layer,
`SortedAbsolutePositionBatch::from_sorted` checks the ordering and selects
this shared-descent path.

## 7. Coalescence and final release

Releasing a reference with other owners remaining changes only the count.
Final release must remove exactly that cut and preserve the represented
sequence, surviving identities, and their coordinates. Removing an internal
node and leaving both children unattached would violate the representation.
Dropping just a leaf would leave a one-child node.

Let A be the cut being removed. Let E be the rightmost leaf of A's left
subtree and F be the leftmost leaf of its right subtree. These are the only
two leaves adjacent to A. Merge E and F in that order and store the result
at F's slot. Refresh local summaries and heights from F up to, but excluding,
A. The earlier prefix follows from the resulting tree shape.

- If E was A's immediate left child, there are no cuts remaining on that
  side. Promote A's right subtree into A's slot.
- Otherwise E was the right child of the in-order predecessor cut B.
  Transfer B's identity to A's slot and promote B's old left child into B's
  former slot. The obsolete identity A is released when that overwritten
  location is discarded. Refresh the affected ancestors.

For the uniform example, the shape changes as follows.

~~~text
Before                         After
            A                              B
         /     \                        /     \
        B       C                      D       C
       / \     / \                            / \
      D   E   F   G                          EF  G
~~~

E was immediately after B and immediately before A. The combined EF segment
still starts immediately after B, and its end is still immediately before C.
Thus C's coordinate is unchanged even though its subtree now includes E.
The new root's summary describes the same full sequence. In an uneven tree,
E and F can be at different depths. Selecting the two fringe leaves by
in-order adjacency generalizes the same argument without assuming any
relationship between those depths.

The operation reduces both the leaf count and cut count by one. It replaces
exactly the adjacent pair E, F with their concatenation. The predecessor,
when present, keeps the same separation in the leaf order. Those properties
explain why every surviving cut retains its coordinate even when installation
changes its index.

### 7.1 Uneven example with explicit slots

The labels below give the slot and represented byte interval. The two
fringe leaves are at different depths.

~~~text
1: A at 7
├─ 2: B at 3
│  ├─ 4: [0, 3)
│  └─ 5: C at 5
│     ├─ 10: [3, 5)
│     └─ 11: E [5, 7)
└─ 3: F [7, 10)
~~~

Remove A. Merge E and F into [5, 10) at slot 3. Transfer C from slot 5
to slot 1 and promote slot 10 into slot 5. The final slots are:

~~~text
1: C at 5
├─ 2: B at 3
│  ├─ 4: [0, 3)
│  └─ 5: [3, 5)
└─ 3: EF [5, 10)
~~~

The local size at slot 2 shrinks from 7 to 5. At slot 3 it grows from 3
to 5, and its prefix moves from 7 to 5. The root still describes 10 bytes.
B still resolves to the prefix of slot 5, which is 3. C now resolves to
the prefix of slot 3, which is 5. This example exercises promotion within
the left subtree while moving the predecessor identity to the root.

## 8. Text edits

### 8.1 Insertion

Inside a leaf, insertion replaces the segment with the ordered concatenation
of its prefix, inserted segment, and suffix. Rope leaves do a single local edit
with `String::replace_range`, reusing their buffer when it has enough capacity.
The 1D structural segment updates its length directly. The 2D structural
segment edits its line offsets in place. Custom segments can use the default
split and merge implementation. At a cut,
inserting on the left appends to the left subtree's last leaf and moves the cut
after the insertion.
Inserting on the right prepends to the right subtree's first leaf and leaves
the cut before the insertion. Raw absolute insertion uses the right side on
an exact cut.

One descent identifies the exact cut or returns the target leaf and its local
coordinate. The anchor model uses that result to apply affinities and commits
the insertion at the known location.

After replacing the leaf, walk toward the root and refresh local summaries.
A subtree after the insertion keeps its own local summary. Its new absolute
position follows from the updated contributors.

### 8.2 Deletion

The model normalizes and resolves endpoints before editing. A nonempty
deletion removes content in [a, b). Its old coordinates remain the reference
for the reduction pass. Surviving content before a keeps its coordinate and
content at or after b shifts left by b − a in that coordinate unit.

The tree shares the descent for both endpoints until their paths diverge.
It identifies any existing cuts and validates leaf-local byte boundaries
before the anchor model removes any owners.

AnchorBst first selects interior anchors, `After` anchors at a, and `Before`
anchors at b. Selecting either endpoint of a pair destroys the pair and both
of its anchors, so an unrelated cut outside the deletion can also lose its
final reference. The model defers structural repair when it releases these
references. Surviving edge anchors share one cut at the post-deletion seam;
their individual affinities remain intact.

The tree marks repair paths for released cuts outside the strict interior.
It then reduces the tree using the old subtree intervals. A fully covered
subtree can be discarded if it does not contain the surviving seam. All
boundary entries dropped there must already have zero owners. Disjoint
subtrees with no pending repair are skipped. A partially covered leaf is split
at the two local byte endpoints and the retained prefix and suffix are merged.
This also handles a deletion wholly inside one leaf.

The internal node repair cases are:

| Cut state | Child subtrees remaining | Repair |
| --- | --- | --- |
| Live | Any | Keep the cut. Supply an empty leaf on each missing side. |
| Released | Neither | Remove the cut and subtree. |
| Released | One | Promote the surviving child. |
| Released | Both | Coalesce the adjacent fringe leaves and remove the cut. |

If the root vanishes, install an empty root leaf. During reduction, capture
each right child's original start before mutating the left child. That keeps
the remaining range checks in original document coordinates. The surviving
tree's prefixes follow from its repaired local summaries.

For example, suppose bytes [3, 7) are deleted. An `After` anchor at 3, any
anchor at 5, and a `Before` anchor at 7 are selected. A surviving `Before`
anchor at 3 and `After` anchor at 7 share the seam at 3 after the edit. A
surviving anchor at 9 resolves to 5. A selected pair can invalidate an
otherwise outside endpoint through the ownership rule above.

### 8.3 Replacement and snapshot batches

Replacing across cuts uses deletion followed by insertion at the lower
endpoint. Its length is checked before the mutation. Affinity at the seam is
applied again when the replacement is inserted. A batch resolves its input positions
against the original document before any edit can destroy their handles.
The shared replacement path sorts the resulting ranges and checks the bounds,
overlap rules, and intermediate lengths. Nonempty selections may touch and
duplicate empty insertions are accepted.

When every edit fits inside a leaf, the tree can share descent to convert
snapshot endpoints to leaf-local byte ranges. An edit may start at a cut if
all its anchors have `Before` affinity and the selection stays inside the
right-hand leaf. A leaf with one edit can use the same local replacement path. For multiple
edits in a leaf, the tree splits at the original byte endpoints from right
to left, keeping the unchanged pieces. It merges those pieces with the
replacements in document order. The tree recomputes local
summaries along edited paths, and shares the refresh of common ancestors.
Unedited subtrees keep their local summaries.

Mixed batches still proceed from right to left. Edits that can move or remove
cuts apply affinity and pair ownership rules individually. Between those
edits, leaf-local runs share planning and ancestor refreshes. Each run is
discovered against the current topology because removing a pair can also
remove a distant cut.

### 8.4 Anchor affinity and typed positions

Anchor affinity is a model property. On insertion at a shared cut, all
`Before` anchors stay before the inserted segment and all `After` anchors
move past it. A homogeneous group can choose one side of the existing cut.
A mixed group keeps the original cut for `Before` anchors, creates or retains
a cut after the insertion, and rebinds the `After` anchors to it. Generic
tree insertion only needs the selected branch.

The model's position and span types describe how to derive coordinates.
An absolute position is already resolved. An anchor resolves through its
current cut. An extent used as a position adds one displacement to a base.
Used as a span it denotes the base and displaced endpoint. An offset span
resolves its base once and adds both offsets. A bounds span resolves its two
endpoints. Span resolution preserves endpoint direction. Span size can
come directly from the displacement for an extent or from the difference
between offsets for an offset span. Neither calculation needs the base
coordinate. Anchor-relative creation can use the focus directly instead of
starting another absolute descent.

## 9. Cost model and implementation limits

Let h be current height, V the number of nodes visited by an operation,
A the number whose summaries it rewrites, R the number relocated, and G the
number of slots initialized when growing storage. These counts describe
tree work. Add the costs of segment allocation, split, merge, scanning,
summary clone and composition, and callbacks when they are material.

| Operation | Tree work |
| --- | --- |
| Resolve a live cut | One boundary pool lookup and at most O(h + 1) local summary reads. Each contributor consumes a right turn in the path. |
| Compare two live cuts | A fixed number of pool lookups and topology key operations. |
| Absolute descent or line-break selection | O(h + 1) node visits, plus leaf-specific work where applicable. |
| Neighbor query | A search plus neighbor walks. The walks may cross coincident cuts and storage cuts. |
| Relative search | One focus lookup and O(V) for the search. Numeric distance alone does not bound the number of visited nodes. |
| Single subdivision | A search, at most one split, up to O(h + 1) height work, and any storage growth G. |
| Sorted subdivision | Shared traversal through existing cuts, one new internal node per distinct new cut, one output per request, and growth G. |
| Final release | Fringe walks and, if the leaves fit together, a segment merge, ancestor repair, and relocation. |
| Insertion and range deletion | O(V + A + R) for node visits, summary writes, and relocation, counting repeat work and cleanup visits. Model ownership work is additional. A leaf-local insertion refreshes at most O(h + 1) nodes. |

Calling `rebalance_tree()` on the BST or anchor model repacks the entire
document into a complete shape in the same implicit topology. It preserves cut
handles and uses the earliest slots starting at the document root. Repacking
visits the occupied nodes a constant number of times and reuses the allocated
slab capacity for subsequent cuts. Callers choose when to pay this cost.

Installing storage cuts can trigger a complete repack to avoid allocating
disproportionately many vacant slots. Ordinary anchor creation can still make
a deep path. In an abstract full binary tree h can grow linearly in the number
of cuts, and indexing a path at depth
d requires an index of at least 2^d. The implementation allocates slab
storage through the required slot and initializes unused slots. Memory can
therefore grow much faster than the occupied node count when repeated splits
create a deep path. A nonzero `u32` limits index depth to at most 31 edges.
Practical memory limits can be reached much earlier. A new split must be
able to represent and allocate both child indices.

Coordinates and summary sizes have finite integer representations.
A boundary can hold at most 65,534 simultaneous references, counting both
standalone anchors and pair endpoints. Single and batch acquisitions check
that limit. Checked operations on the concrete BST, anchor, and rope types
return `EditError` for invalid positions, full reference counts, and other
input errors. The model traits retain their existing signatures. Checked
rope edits accept absolute coordinates. A checked batch validates coordinates,
sizes, and overlap before editing. If a cut-changing edit in the batch hits
a structural limit, edits to its right may already have been applied.

Custom segment and summary implementations can still panic. If a caller
catches a panic from a mutation in an unwind build, it should discard the
affected tree and its handles. Unwind builds check node and pool accesses
and node variants wherever an interrupted mutation could have invalidated
them. Builds with `panic = "abort"` can use the internal unchecked paths.

## 10. Validation and empirical scope

The BST tests in [`src/bst/mod.rs`](../src/bst/mod.rs) include a recursive
invariant checker for heights, subtree summaries, prefix sizes, boundary
locations, and in-order cut coordinates. The integration tests under
[`tests/`](../tests/) exercise the model and rope behavior, including
ownership and segment lifetime. These checks exercise implementation
properties alongside the local preservation arguments above.

The editor-session benchmarks measure the cost of using the BST through the
anchor and rope models. The rope target includes text edits and line indexing.
The anchor target uses supplied viewport row starts and compares the structural
BST, editor-core, and chunked APL. Chunked APL maintains local absolute
positions and derives chunk bases with a Fenwick index. [Benchmark protocol](../BENCHMARKS.md)

Replays include edit maintenance, deferred position resolution, and viewport
reuse. Setup and uncached feature resolution have their own measurements.
The dense navigation results show how the BST's edit cost compares with
models that update stored offsets, while the uncached measurements expose the
cost of reading BST contributor summaries. The anchor-density sweep keeps
the document and navigation schedule fixed as the number of retained anchors
changes. [Benchmark results](https://codeberg.org/umukka/Texist/src/branch/main/README.md#benchmarks)
