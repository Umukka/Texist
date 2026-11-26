use texist::{
    backends::{
        AdaptiveSumTreeRope2D, AnchoredRopeFenwick2D, FixedSumTreeRope2D, RopeBst1D, RopeBst2D,
        RopeFenwick2D,
    },
    model::{
        BoundsSpan, CursorAt, CursorMutAt, EditTextCursor, PositionError, ReadTextCursor,
        ReadTextSpan, SeekTextCursor, TextCursor,
        anchor::{AnchorAffinity, AnchorDeleteBehaviour, CreateAnchor, PositionResolution},
        unit::{ByteUnit, CharUnit, Utf16Unit},
    },
};

#[test]
fn slot_cursors_keep_unicode_prefixes_across_pieces_and_slots() {
    macro_rules! check {
        ($rope:ty) => {{
            let source = "a🙂\nβé".repeat(32);
            let mut rope = <$rope>::with_chunk_size(source.as_str(), ByteUnit::size(7));
            let mut cursor = rope.cursor_at(CharUnit::position(1)).unwrap();
            assert_eq!(
                cursor.seek(Utf16Unit::position(2)),
                Err(PositionError::InvalidSplit)
            );
            assert_eq!(cursor.byte_position(), ByteUnit::position(1));
            cursor.seek(CharUnit::position(150)).unwrap();
            cursor.seek(CharUnit::position(2)).unwrap();
            assert_eq!(cursor.position::<Utf16Unit>(), Utf16Unit::position(3));
            let mut out = String::from(">");
            cursor.try_read_to(CharUnit::position(6), &mut out).unwrap();
            assert_eq!(out, ">\nβéa");
            cursor.try_read_to(CharUnit::position(1), &mut out).unwrap();
            assert_eq!(out, ">\nβéa🙂\nβéa");
            drop(cursor);

            let mut cursor = rope.cursor_mut_at(CharUnit::position(1)).unwrap();
            let paste = "🙂".repeat(2048);
            cursor.try_insert(&paste).unwrap();
            assert_eq!(cursor.byte_position(), ByteUnit::position(8193));
            assert_eq!(
                &*cursor.try_replace(ByteUnit::offset(-8192), "").unwrap(),
                paste
            );
            assert_eq!(cursor.byte_position(), ByteUnit::position(1));
            assert_eq!(
                rope.read_span(BoundsSpan::new(
                    CharUnit::position(0),
                    CharUnit::position(160)
                )),
                source
            );
        }};
    }
    check!(RopeFenwick2D);
    check!(FixedSumTreeRope2D);
}

#[test]
fn bst_cursor_reuses_its_leaf_and_recovers_after_a_split() {
    macro_rules! check {
        ($rope:ty) => {{
            let mut rope = <$rope>::from_text("a🙂");
            let mut cursor = rope.cursor_mut_at(Utf16Unit::position(3)).unwrap();
            assert_eq!(
                cursor.seek(Utf16Unit::position(2)),
                Err(PositionError::InvalidSplit)
            );
            assert!(cursor.try_replace(ByteUnit::offset(-2), "").is_err());
            assert_eq!(cursor.byte_position(), ByteUnit::position(5));
            assert_eq!(
                &*cursor.try_replace(ByteUnit::offset(-4), "é").unwrap(),
                "🙂"
            );
            assert_eq!(cursor.piece(), ("aé", ByteUnit::position(0)));
            let paste = "x".repeat(3000);
            cursor.try_insert(&paste).unwrap();
            cursor.try_insert("!").unwrap();
            assert_eq!(cursor.byte_position(), ByteUnit::position(3004));
            assert_eq!(
                &*cursor.try_replace(ByteUnit::offset(-3001), "").unwrap(),
                format!("{paste}!")
            );
            assert_eq!(cursor.byte_position(), ByteUnit::position(3));
            assert_eq!(
                rope.read_span(BoundsSpan::new(
                    CharUnit::position(0),
                    CharUnit::position(2)
                )),
                "aé"
            );
        }};
    }
    check!(RopeBst1D);
    check!(RopeBst2D);
}

#[test]
fn bst_cursor_preserves_collapse_and_insert_affinity_at_cuts() {
    let mut rope = RopeBst2D::from_text("aβ🙂");
    let covered = rope.create_anchor(
        CharUnit::position(1),
        AnchorAffinity::After,
        AnchorDeleteBehaviour::Collapse,
    );
    let end = rope.create_anchor(
        CharUnit::position(3),
        AnchorAffinity::After,
        AnchorDeleteBehaviour::Collapse,
    );
    let mut cursor = rope.cursor_mut_at(ByteUnit::position(0)).unwrap();
    assert_eq!(
        &*cursor.try_replace(ByteUnit::offset(3), "é").unwrap(),
        "aβ"
    );
    cursor.seek(CharUnit::position(2)).unwrap();
    cursor.try_insert("!").unwrap();
    assert_eq!(cursor.byte_position(), ByteUnit::position(7));
    assert_eq!(rope.resolve_position(covered), ByteUnit::position(2));
    assert_eq!(rope.resolve_position(end), ByteUnit::position(7));
}

#[test]
fn anchored_cursor_edits_use_the_normal_anchor_rules() {
    let mut rope = AnchoredRopeFenwick2D::with_chunk_size("abcdefghijkl", ByteUnit::size(4));
    let anchor = rope.create_anchor(
        ByteUnit::position(9),
        AnchorAffinity::Before,
        AnchorDeleteBehaviour::Collapse,
    );
    let mut cursor = rope.cursor_mut_at(ByteUnit::position(2)).unwrap();
    assert_eq!(
        &*cursor.try_replace(ByteUnit::offset(8), "🙂").unwrap(),
        "cdefghij"
    );
    assert_eq!(cursor.byte_position(), ByteUnit::position(6));
    cursor.try_insert("!").unwrap();
    assert_eq!(rope.resolve_position(anchor), ByteUnit::position(2));
    assert_eq!(
        rope.read_span(BoundsSpan::new(
            ByteUnit::position(0),
            ByteUnit::position(9)
        )),
        "ab🙂!kl"
    );
}

#[test]
fn adaptive_cursor_reuses_a_leaf_and_recovers_after_a_split() {
    let mut rope = AdaptiveSumTreeRope2D::from_text("a🙂b");
    let mut cursor = rope.cursor_mut_at(CharUnit::position(2)).unwrap();
    assert!(cursor.try_replace(ByteUnit::offset(-2), "x").is_err());
    assert_eq!(cursor.byte_position(), ByteUnit::position(5));
    assert_eq!(
        &*cursor.try_replace(ByteUnit::offset(-4), "é").unwrap(),
        "🙂"
    );
    assert_eq!(cursor.byte_position(), ByteUnit::position(3));
    cursor.try_insert(&"x".repeat(5000)).unwrap();
    assert_eq!(cursor.byte_position(), ByteUnit::position(5003));
    cursor.seek(CharUnit::position(1)).unwrap();
    assert_eq!(cursor.byte_position(), ByteUnit::position(1));
    assert_eq!(
        &*cursor.try_replace(ByteUnit::offset(5002), "").unwrap(),
        format!("é{}", "x".repeat(5000))
    );
    assert_eq!(
        rope.read_span(BoundsSpan::new(
            CharUnit::position(0),
            CharUnit::position(2)
        )),
        "ab"
    );
}
