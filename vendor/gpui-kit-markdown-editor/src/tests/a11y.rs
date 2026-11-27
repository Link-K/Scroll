use super::*;
use crate::a11y::AccessibleDocument;
use crate::inline::ATOM_CHAR;
use crate::state::byte_to_utf16;

#[test]
fn accessible_text_drops_atoms_and_round_trips_leaf_offsets() {
    let model = model("# Title\n\ntext ![i](x.png)\n\n- a\n\n```\ncode\n```\n\n---");
    let doc = model.doc();
    let a11y = AccessibleDocument::new(doc);
    assert_eq!(a11y.text().as_ref(), "Title\ntext \na\ncode");

    for leaf in doc.leaves() {
        let Some(text) = doc.leaf_text(*leaf) else {
            continue;
        };
        if text.contains(ATOM_CHAR) {
            continue;
        }
        for offset in text
            .char_indices()
            .map(|(offset, _)| offset)
            .chain(std::iter::once(text.len()))
        {
            let position = BlockPosition::new(*leaf, offset);
            let document_offset = a11y.offset_of(position).unwrap();
            let back = a11y.position_at(document_offset);
            assert_eq!(back.block, *leaf);
            assert_eq!(back.offset, offset);
        }
    }
}

#[test]
fn text_selection_maps_across_leaves_in_utf16() {
    let model = model("abc\n\ndef");
    let ids: Vec<_> = model.document().leaves().map(|leaf| leaf.id()).collect();
    let a11y = AccessibleDocument::new(model.doc());
    let selection = BlockSelection::Text {
        anchor: BlockPosition::new(ids[0], 1),
        head: BlockPosition::new(ids[1], 2),
    };
    let (range, reversed) = a11y.byte_range(&selection).unwrap();
    assert_eq!(range, 1..6);
    assert!(!reversed);
    assert_eq!(
        byte_to_utf16(a11y.text(), range.start)..byte_to_utf16(a11y.text(), range.end),
        1..6
    );

    let blocks = BlockSelection::Blocks {
        anchor: ids[0],
        head: ids[1],
    };
    assert_eq!(a11y.byte_range(&blocks).unwrap().0, 0..7);
}

#[test]
fn newline_offsets_belong_to_the_previous_leaf() {
    let model = model("abc\n\ndef");
    let ids: Vec<_> = model.document().leaves().map(|leaf| leaf.id()).collect();
    let a11y = AccessibleDocument::new(model.doc());
    assert_eq!(a11y.offset_of(BlockPosition::new(ids[0], 3)), Some(3));
    let at_newline = a11y.position_at(3);
    assert_eq!((at_newline.block, at_newline.offset), (ids[0], 3));
    let after_newline = a11y.position_at(4);
    assert_eq!((after_newline.block, after_newline.offset), (ids[1], 0));
}
