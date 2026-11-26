# Unicode coordinates, rows, and viewports

Choose a unit at the boundary of each operation. Bytes match Rust string
indices, Unicode scalars match `str::chars()`, and UTF-16 units are useful
when an external protocol counts 16-bit code units.

| Unit | Example positions around the emoji in `a🙂é` | Document length |
| --- | --- | ---: |
| `ByteUnit` | 1 through 5 | 7 |
| `CharUnit` | 1 through 2 | 3 |
| `Utf16Unit` | 1 through 3 | 4 |

A Unicode scalar can use multiple bytes or two UTF-16 units. Grapheme
clusters and display columns depend on segmentation, shaping, or tab policy
in the application. The coordinate types count units from the table.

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
