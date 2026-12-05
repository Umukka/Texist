# Unicode coordinates, rows, and viewports

Choose a unit at the boundary of each operation. Bytes match Rust string
indices, Unicode scalars match `str::chars()`, and UTF-16 units are useful
when an external protocol counts 16-bit code units.

The table uses `a👩🏽‍🔬c` and counts positions from zero. Both listed offsets
are valid boundaries for replacing the emoji.

| Unit | Before emoji | After emoji | End of text |
| --- | ---: | ---: | ---: |
| `ByteUnit` | 1 | 16 | 17 |
| `CharUnit` | 1 | 5 | 6 |
| `Utf16Unit` | 1 | 8 | 9 |
| `GraphemeUnit` | 1 | 2 | 3 |

A Unicode scalar can use multiple bytes or two UTF-16 units. An extended
grapheme cluster can contain several scalars, such as `e` followed by a
combining accent or the emoji sequence `👩🏽‍🔬`. Both count as one
`GraphemeUnit`. Display columns still depend on the application's shaping
and tab policy.

## Positions, offsets, and conversion

Use `ByteUnit::position(n)` for an absolute coordinate,
`ByteUnit::size(n)` for a length, and `ByteUnit::offset(n)` for a signed
displacement. The same constructors exist on the other units. Keep units
visible in types such as `AbsolutePosition<CharUnit>` at interfaces and
avoid reinterpreting the underlying integer across units.

Conversions require a model that implements the appropriate
`PositionResolution<P, U>`. For example, `AdaptiveSumTreeRope` can resolve a byte
position at a scalar boundary to a scalar or UTF-16 offset. A rope with
anchors can resolve a retained anchor in a requested supported unit. A split
inside a scalar's UTF-8 encoding or within a UTF-16 surrogate pair is invalid
for a text edit. [Unicode coordinates example](../../texist/examples/unicode_coordinates.rs)

## Grapheme positions

Ropes and text snapshots segment the whole document, including across
chunk boundaries. Grapheme lookups scan from the start to establish
segmentation context. A conversion into grapheme coordinates requires a
cluster boundary. If a byte position or anchor falls inside a cluster,
the conversion returns `PositionError::InvalidSplit`. This can happen to
an anchor after an edit joins adjacent text into a cluster.

Grapheme reads return an owned `GraphemeUnit`. Borrow its text with
`as_ref()`. The position, size, and offset types remain `Copy`. To select
an edit unit explicitly, use a typed offset such as `GraphemeUnit::offset(1)`
or call `EditText::<GraphemeUnit>::try_insert`.

Grapheme batches and transactions resolve every selection against the
original text. Inserting or removing text can resegment nearby clusters.
For example, inserting a combining mark after `e` can change the first
cluster without increasing the document's grapheme length.

Extended grapheme segmentation treats CRLF as one cluster. The LF-based
row API still includes CR in the row text. A line end at the LF of a CRLF
sequence lies inside that cluster and fails grapheme conversion.

## Lines and viewport data

A 2D rope provides `line_count` and `line_at`. Rows count from zero.
`Row` represents a whole line for a row read. On backends that resolve
point positions, `Point<U>` stores a row and a column measured in `U` from
the start of that row. Check backend capabilities for the position forms
and line operations you need.

For a viewport, pass a half-open row range to
`VisitTextLines::try_read_lines_into`. It appends the selected text to one
string and pushes byte ranges for the individual lines. The ranges index
the whole output buffer, even when it already contains text. Clear both
buffers before a new frame to reuse their allocation. Use each range to
slice the string for rendering. [Viewport example](../../texist/examples/viewport_rendering.rs) ·
[Line semantics](../semantics.md#lines)
