# Boundary Subdivision Tree backends

`RopeBst1D` and `RopeBst2D` store UTF-8 text and retain anchors at stable
tree boundaries. Construct either rope with `from_text`. Both support
byte, Unicode scalar, and UTF-16 offsets. Use the 2D alias for row and
line lookup.

`StructuralAnchorBst1D` tracks byte anchors over external text. Initialize it
with `with_size` and apply structural edits whenever the text changes.
`StructuralAnchorBst2D` also tracks line breaks. Initialize it with
`with_root(StructuralSegment2D::from(text))`. Pass replacement LF offsets
through `StructuralEditModel` when applying an edit.

Anchors and pair endpoints can share a position. The backend retains the
boundary while it has live references. Use the model traits to create and
resolve handles, and to destroy anchors or pairs once the editor releases
them. The BST backend also provides boundary navigation for callers that
need to move among retained positions.

`AnchorBst` is the generic backend for custom segment types. Start with a
concrete alias unless your application needs custom segment storage or
summaries. See the [base BST documentation](../data-structures/bst.md) for
how subdivisions and boundary identities work.
