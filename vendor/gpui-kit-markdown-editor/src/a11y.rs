//! Plain-text projection used by the platform input handler and assistive
//! technology. Atoms are dropped; the remaining text is one line per leaf.

use std::{collections::HashMap, ops::Range};

use gpui::SharedString;

use super::{
    document::EditorDocument, id::BlockId, inline::ATOM_CHAR, position::BlockPosition,
    selection::BlockSelection,
};

struct Segment {
    block: BlockId,
    text: Range<usize>,
    leaf_len: usize,
    /// `(leaf byte offset, document byte offset)` boundaries, in leaf order.
    boundaries: Vec<(usize, usize)>,
}

/// The document's plain text plus the mappings needed by `EntityInputHandler`.
pub(crate) struct AccessibleDocument {
    text: SharedString,
    segments: Vec<Segment>,
    by_block: HashMap<BlockId, usize>,
    first: BlockPosition,
}

impl AccessibleDocument {
    pub(crate) fn new(doc: &EditorDocument) -> Self {
        let mut text = String::new();
        let mut segments = Vec::new();
        let mut by_block = HashMap::new();
        let mut has_text = false;

        for id in doc.leaves() {
            let Some(leaf) = doc.leaf_text(*id) else {
                let offset = text.len();
                let leaf_len = doc.leaf_len(*id).unwrap_or(0);
                by_block.insert(*id, segments.len());
                segments.push(Segment {
                    block: *id,
                    text: offset..offset,
                    leaf_len,
                    boundaries: vec![(0, offset), (leaf_len, offset)],
                });
                continue;
            };
            if has_text {
                text.push('\n');
            }
            let start = text.len();
            let mut boundaries = vec![(0, start)];
            let mut text_offset = start;
            for (leaf_offset, ch) in leaf.char_indices() {
                let leaf_end = leaf_offset + ch.len_utf8();
                if ch == ATOM_CHAR {
                    boundaries.push((leaf_end, text_offset));
                } else {
                    text.push(ch);
                    text_offset += ch.len_utf8();
                    boundaries.push((leaf_end, text_offset));
                }
            }
            if boundaries.last().map(|(leaf, _)| *leaf) != Some(leaf.len()) {
                boundaries.push((leaf.len(), text_offset));
            }
            by_block.insert(*id, segments.len());
            segments.push(Segment {
                block: *id,
                text: start..text.len(),
                leaf_len: leaf.len(),
                boundaries,
            });
            has_text = true;
        }

        Self {
            text: text.into(),
            segments,
            by_block,
            first: doc.first_caret(),
        }
    }

    pub(crate) fn text(&self) -> &SharedString {
        &self.text
    }

    /// Document byte offset of a caret position.
    pub(crate) fn offset_of(&self, position: BlockPosition) -> Option<usize> {
        let segment = self.segments.get(*self.by_block.get(&position.block)?)?;
        let offset = position.offset.min(segment.leaf_len);
        let mut result = segment.text.start;
        for (leaf, text) in &segment.boundaries {
            if *leaf > offset {
                break;
            }
            result = *text;
        }
        Some(result)
    }

    /// Nearest caret position for a document byte offset.
    pub(crate) fn position_at(&self, offset: usize) -> BlockPosition {
        let mut chosen = None;
        for segment in &self.segments {
            if segment.text.start <= offset
                && offset <= segment.text.end
                && (chosen.is_none()
                    || chosen.as_ref().is_some_and(|current: &&Segment| {
                        current.text.is_empty() && !segment.text.is_empty()
                    }))
            {
                chosen = Some(segment);
            }
        }
        let segment = chosen
            .or_else(|| {
                self.segments
                    .iter()
                    .rfind(|segment| segment.text.start <= offset)
            })
            .or_else(|| self.segments.first());
        let Some(segment) = segment else {
            return self.first;
        };
        let mut leaf = 0;
        for (leaf_offset, text_offset) in &segment.boundaries {
            if *text_offset > offset {
                break;
            }
            leaf = *leaf_offset;
        }
        BlockPosition::new(segment.block, leaf)
    }

    /// Ordered document byte range and direction for a selection.
    pub(crate) fn byte_range(&self, selection: &BlockSelection) -> Option<(Range<usize>, bool)> {
        match selection {
            BlockSelection::Text { anchor, head } => {
                let anchor = self.offset_of(*anchor)?;
                let head = self.offset_of(*head)?;
                Some((anchor.min(head)..anchor.max(head), head < anchor))
            }
            BlockSelection::Blocks { anchor, head } | BlockSelection::Cells { anchor, head } => {
                let anchor = *self.by_block.get(anchor)?;
                let head = *self.by_block.get(head)?;
                let (start, end, reversed) = if anchor <= head {
                    (anchor, head, false)
                } else {
                    (head, anchor, true)
                };
                Some((
                    self.segments[start].text.start..self.segments[end].text.end,
                    reversed,
                ))
            }
        }
    }
}
